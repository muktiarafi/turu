//! `bot.handlers`: functions the script runs while it makes bot calls (VibeSkua `Bot.Handlers`,
//! run by `ScriptInterface.RunScriptHandlers`).
//!
//! The functions are JavaScript closures, so they stay in the script; the engine keeps their
//! timing. After each bot call, [`HandlerRunner::take_due`] names the handlers that are due and
//! `__turu` returns the names. `bot/js/turu.ts` runs them and reports back with `handlers.finish`.
//!
//! Inside one bot call the engine may wait a long time (`kill.monster`, `wait.forMapLoad`, a
//! relogin). For those, the script runtime sets a [hook](with_hook) for the length of each call,
//! and the engine's sleeps on the script thread ([`Bot::sleep`], [`Bot::sleep_until`]) end when a
//! handler falls due, run it through the hook, and sleep on (docs/EVENT_WAITS_PROPOSAL.md, phase 5).

use super::{Args, ok};
use crate::Bot;
use crate::control::ClockTime;
use crate::error::{BotError, BotResult};
use parking_lot::Mutex;
use serde_json::Value;
use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

/// Runs the handlers that are due now (the script runtime's, which calls into JS). False when it
/// can't run any (the script has no `turu.ts`): the sleep then goes on without handlers.
pub(crate) type Hook<'a> = dyn FnMut() -> BotResult<bool> + 'a;

thread_local! {
    /// The hook of the bot call this thread is in, if any. Taken out while it runs.
    static HOOK: Cell<Option<NonNull<Hook<'static>>>> = const { Cell::new(None) };
}

/// Lets the engine's sleeps on this thread run due handlers through `hook` while `f` runs.
pub(crate) fn with_hook<R>(hook: &mut Hook<'_>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<NonNull<Hook<'static>>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HOOK.with(|h| h.set(self.0));
        }
    }
    let hook = NonNull::from(hook);
    // SAFETY: only the lifetime changes (same fat pointer). The pointer is in the cell only
    // while `f` runs (`Restore` puts the previous one back, also when unwinding), so it never
    // outlives `hook`; and `run_due` takes it out of the cell while calling it, so there is
    // never more than one `&mut` to it.
    let hook: NonNull<Hook<'static>> = unsafe { std::mem::transmute(hook) };
    let _restore = Restore(HOOK.with(|h| h.replace(Some(hook))));
    f()
}

/// Whether a bot call's hook is set on this thread: a sleep here may run handlers.
fn hooked() -> bool {
    HOOK.with(|h| h.get().is_some())
}

/// Runs the handlers due now through the hook, if this thread has one. A handler's own wait
/// finds none (it was taken out) unless the handler is in a bot call of its own, whose hook
/// `turu.ts` answers by queueing the due handlers behind the one running. False when no
/// handler can run here.
fn run_due() -> BotResult<bool> {
    let Some(mut hook) = HOOK.with(Cell::take) else {
        return Ok(false);
    };
    struct PutBack(NonNull<Hook<'static>>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            HOOK.with(|h| h.set(Some(self.0)));
        }
    }
    let _put_back = PutBack(hook);
    // SAFETY: the pointer came from `with_hook`, whose `f` is still running (we're inside it),
    // and it was taken out of the cell, so this is the only reference to the hook.
    let hook = unsafe { hook.as_mut() };
    hook()
}

impl Bot {
    /// When a sleep until `deadline` should end to run handlers: the next one due.
    fn handlers_wake(&self, deadline: ClockTime) -> ClockTime {
        match self.handlers.next_due() {
            Some(due) => deadline.min(due),
            None => deadline,
        }
    }

    /// `bot.sleep(ms)`: on the script thread, wakes early (and fails) when the script stops.
    /// Inside a script's bot call, the handlers that fall due run during it.
    // Turu: VibeSkua's handlers run on a 20 ms timer thread beside the script; Turu's are JS
    // closures on the script's one QuickJS thread, so they run here, between two polls of a wait.
    pub fn sleep(&self, ms: u64) -> BotResult<()> {
        let control = &self.control;
        if !hooked() {
            return control.sleep(Duration::from_millis(ms));
        }
        let deadline = control.now() + Duration::from_millis(ms);
        loop {
            let now = control.now();
            control.sleep(self.handlers_wake(deadline).since(now))?;
            if control.now() >= deadline {
                return Ok(());
            }
            if !run_due()? {
                return control.sleep(deadline.since(control.now()));
            }
        }
    }

    /// [`ScriptControl::sleep_until`](crate::control::ScriptControl::sleep_until), running the
    /// handlers that fall due during it as [`Bot::sleep`] does.
    pub fn sleep_until(
        &self,
        deadline: ClockTime,
        topics: crate::control::Topics,
        mark: &crate::control::Mark,
    ) -> BotResult<bool> {
        let control = &self.control;
        if !hooked() {
            return control.sleep_until(deadline, topics, mark);
        }
        loop {
            if control.sleep_until(self.handlers_wake(deadline), topics, mark)? {
                return Ok(true);
            }
            if control.now() >= deadline {
                return Ok(false);
            }
            if !run_due()? {
                return control.sleep_until(deadline, topics, mark);
            }
        }
    }
}

/// VibeSkua's timer runs the handlers every 20 ms, so a shorter interval wouldn't run any sooner.
const MIN_INTERVAL: Duration = Duration::from_millis(20);

struct Entry {
    name: String,
    interval: Duration,
    next: ClockTime,
    once: bool,
    running: bool,
}

#[derive(Default)]
pub struct HandlerRunner {
    entries: Mutex<Vec<Entry>>,
}

impl HandlerRunner {
    /// Adds a handler at `now` (the bot's clock), replacing the one with the same name.
    pub fn add(&self, name: &str, interval: Duration, once: bool, now: ClockTime) {
        let interval = interval.max(MIN_INTERVAL);
        let mut entries = self.entries.lock();
        entries.retain(|e| e.name != name);
        entries.push(Entry {
            name: name.to_owned(),
            interval,
            next: now + interval,
            once,
            running: false,
        });
    }

    /// Removes a handler; false when there was none.
    pub fn remove(&self, name: &str) -> bool {
        let mut entries = self.entries.lock();
        let before = entries.len();
        entries.retain(|e| e.name != name);
        entries.len() != before
    }

    pub fn clear(&self) {
        self.entries.lock().clear();
    }

    /// Names of the handlers due at `now`. Each is marked running until [`finish`](Self::finish),
    /// so a handler never runs inside its own run.
    pub fn take_due(&self, now: ClockTime) -> Vec<String> {
        self.entries
            .lock()
            .iter_mut()
            .filter(|e| !e.running && now >= e.next)
            .map(|e| {
                e.running = true;
                e.name.clone()
            })
            .collect()
    }

    /// When the next handler that isn't running falls due, or `None` without one. A script's
    /// `bot.sleep` ends then, so the handlers keep their interval while the script sleeps.
    pub fn next_due(&self) -> Option<ClockTime> {
        self.entries
            .lock()
            .iter()
            .filter(|e| !e.running)
            .map(|e| e.next)
            .min()
    }

    /// The script ran the handler. It is due again one interval after the run ended (VibeSkua's
    /// `LimitedRun` stamps the end too), or removed when it was added as `once`. Returns whether
    /// the handler is still registered. `now` is when the run ended, on the bot's clock.
    pub fn finish(&self, name: &str, now: ClockTime) -> bool {
        let mut entries = self.entries.lock();
        let Some(index) = entries.iter().position(|e| e.name == name) else {
            return false;
        };
        let entry = &mut entries[index];
        // A `once` entry that a run replaced (registered again under the same name) hasn't run yet.
        if entry.once && entry.running {
            entries.remove(index);
            return false;
        }
        entry.running = false;
        entry.next = now + entry.interval;
        true
    }
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    let handlers = &bot.handlers;
    match name {
        "add" => {
            let interval = Duration::from_millis(args.i64(1)?.max(0) as u64);
            handlers.add(
                args.str(0)?,
                interval,
                args.bool_or(2, false),
                bot.control.now(),
            );
            ok(())
        }
        "remove" => ok(handlers.remove(args.str(0)?)),
        "clear" => {
            handlers.clear();
            ok(())
        }
        "finish" => ok(handlers.finish(args.str(0)?, bot.control.now())),
        _ => Err(BotError::UnknownMethod(format!("handlers.{name}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_handler_is_due_once_per_interval() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        handlers.add("a", ms(100), false, t0);

        assert!(handlers.take_due(t0).is_empty());
        assert_eq!(handlers.take_due(t0 + ms(200)), ["a"]);
        // Running: not due again until it finishes.
        assert!(handlers.take_due(t0 + ms(200)).is_empty());

        assert!(handlers.finish("a", t0 + ms(200)));
        assert!(handlers.take_due(t0 + ms(250)).is_empty());
        assert_eq!(handlers.take_due(t0 + ms(400)), ["a"]);
    }

    #[test]
    fn next_due_skips_running_handlers() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        assert_eq!(handlers.next_due(), None);

        handlers.add("slow", Duration::from_secs(60), false, t0);
        handlers.add("fast", ms(20), false, t0);
        assert_eq!(handlers.next_due(), Some(t0 + ms(20)));

        // "fast" runs: the next one due is "slow".
        assert_eq!(handlers.take_due(t0 + ms(200)), ["fast"]);
        assert_eq!(handlers.next_due(), Some(t0 + Duration::from_secs(60)));
    }

    #[test]
    fn a_once_handler_is_removed_when_it_finishes() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        handlers.add("once", ms(20), true, t0);

        assert_eq!(handlers.take_due(t0 + ms(200)), ["once"]);
        assert!(!handlers.finish("once", t0 + ms(200)));
        assert!(handlers.take_due(t0 + ms(1200)).is_empty());
    }

    #[test]
    fn a_once_handler_that_was_registered_again_during_its_run_stays() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        handlers.add("once", ms(20), true, t0);
        assert_eq!(handlers.take_due(t0 + ms(200)), ["once"]);

        // The run registers the name again; that new registration hasn't run yet.
        handlers.add("once", ms(20), true, t0 + ms(200));
        assert!(handlers.finish("once", t0 + ms(200)));
        assert_eq!(handlers.take_due(t0 + ms(1200)), ["once"]);
    }

    #[test]
    fn adding_a_name_again_replaces_the_handler() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        handlers.add("a", Duration::from_secs(60), false, t0);
        handlers.add("a", ms(20), false, t0);

        assert_eq!(handlers.take_due(t0 + ms(200)), ["a"]);
        assert!(handlers.remove("a"));
        assert!(!handlers.remove("a"));
    }

    #[test]
    fn the_interval_has_a_floor() {
        let handlers = HandlerRunner::default();
        let t0 = ClockTime::default();
        handlers.add("fast", Duration::ZERO, false, t0);
        assert_eq!(handlers.take_due(t0 + ms(200)), ["fast"]);
        handlers.finish("fast", t0 + ms(200));

        // Due again one floor interval after the run, not at once.
        assert!(handlers.take_due(t0 + ms(200)).is_empty());
        assert_eq!(handlers.take_due(t0 + ms(220)), ["fast"]);
    }
}
