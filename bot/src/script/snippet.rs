//! Snippets as runs (docs/AQW_MCP_PROPOSAL.md, M3b): a snippet the engine writes for the agent
//! (`/hunt`'s) runs on a thread of its own under the agent's lease, with a deadline, and cleans up
//! after itself as a script does. Its end is kept as a [`turu_api_types::RunResult`]
//! (`Runs::result`, `GET /runs/result`).
//!
//! The Console's snippets keep running on the calling thread through [`super::run_snippet`],
//! with no deadline and no cleanup: a Console line that starts the skill timer or sets an option
//! leaves it so, as before.

use super::{RunError, mark_script_thread, runtime, transpile};
use crate::Bot;
use crate::control::ClockTime;
use crate::journal::{RunEnd, RunKind};
use crate::runs::{Holder, Run};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The most `bot.log` lines a result keeps (the last ones), and the longest each.
const KEPT_LOGS: usize = 100;
const LONGEST_LOG: usize = 300;

/// Reads what a run got once it ended (stopped or timed out included), off the script thread,
/// given the lines it logged: fills in the result's own part (`hunt`, ...).
pub type After = Box<dyn FnOnce(&Arc<Bot>, &[String], &mut turu_api_types::RunResult) + Send>;

/// A snippet to run as a run: see [`start`].
pub struct SnippetRun {
    /// TypeScript, as the Console takes it.
    pub source: String,
    /// What `/status` and the journal call it (`hunt`); `None` as a Console snippet.
    pub what: Option<String>,
    pub holder: Holder,
    /// How long it may run, on the bot's clock, before it is stopped (`timedOut`).
    pub deadline: Option<Duration>,
    pub after: Option<After>,
}

/// Starts `snippet` on a thread of its own and answers its run at once. Refused (nothing starts)
/// while a script, a snippet or Auto runs. It cleans up as a script does when it ends, whoever
/// holds it (the Console's snippets don't come here: [`super::run_snippet`]).
pub fn start(bot: &Arc<Bot>, snippet: SnippetRun) -> Result<Run, String> {
    // SeqCst with the script's and Auto's starts: each sets its flag, then reads the others'.
    if bot.scripts.snippet.swap(true, Ordering::SeqCst) {
        return Err("a snippet is already running".into());
    }
    if bot.scripts.running.load(Ordering::SeqCst) {
        bot.scripts.snippet.store(false, Ordering::Release);
        return Err("a script is running".into());
    }
    if bot.auto.running.load(Ordering::SeqCst) {
        bot.scripts.snippet.store(false, Ordering::Release);
        return Err("Auto Attack or Hunt is running".into());
    }
    bot.control.reset();
    let run = crate::runs::start(
        bot,
        crate::runs::Start {
            keeps_result: true,
            ..crate::runs::Start::new(RunKind::Snippet, snippet.what.as_deref(), snippet.holder)
        },
    )
    .unwrap_or_else(|| unreachable!("only a resume can be refused"));
    // Its end stops the skills, drops and quests: the agent's `/stop` leaves them to it.
    bot.agent_workers.forget_all();
    let thread_bot = bot.clone();
    let run_id = run.id;
    let participant = bot.control.participate_for_new_thread();
    let spawned = std::thread::Builder::new()
        .name("Snippet Thread".into())
        .spawn(move || {
            let _participant = participant.enter();
            body(&thread_bot, run_id, snippet);
        });
    if let Err(e) = spawned {
        let end = RunEnd::failed(&e.to_string());
        crate::runs::ended(bot, RunKind::Snippet, &end);
        bot.scripts.snippet.store(false, Ordering::Release);
        bot.runs
            .put_result(result_of(run.id, &end, None, Vec::new()));
        return Err(e.to_string());
    }
    Ok(run)
}

fn body(bot: &Arc<Bot>, run_id: u64, snippet: SnippetRun) {
    let SnippetRun {
        source,
        deadline,
        after,
        ..
    } = snippet;
    let logs: Arc<Mutex<Vec<String>>> = Arc::default();
    // A panic must not leave the bot held: the run, the flag and the result are settled below
    // whatever happened (the watchdog disarms itself as it's dropped).
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_guarded(bot, &source, deadline, &logs)
    }));
    mark_script_thread(false);
    let (end, value) =
        ran.unwrap_or_else(|_| (RunEnd::failed("the snippet's thread panicked"), None));
    match &end {
        RunEnd::TimedOut => bot.log("Snippet stopped: it ran past its deadline"),
        RunEnd::Failed(e) => bot.log(format!("Snippet failed: {e}")),
        _ => {}
    }
    super::clean_up_after_run(bot);
    let logs = std::mem::take(&mut *logs.lock());
    let mut record = result_of(run_id, &end, value, logs);
    if let Some(after) = after {
        let lines = record.logs.clone();
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            after(bot, &lines, &mut record);
        }));
        if read.is_err() {
            bot.log("Snippet: reading what it got failed");
        }
    }
    crate::runs::ended(bot, RunKind::Snippet, &end);
    // Just before the flag: a Stop that came while the result was read must not outlive the run.
    bot.control.reset();
    bot.scripts.snippet.store(false, Ordering::Release);
    // Last: whoever sees the result done finds the bot free for the next run (whoever sees the
    // run end first waits for the result: it was noted when the run started).
    bot.runs.put_result(record);
}

/// Runs the snippet under its deadline: how it ended, and its value.
fn run_guarded(
    bot: &Arc<Bot>,
    source: &str,
    deadline: Option<Duration>,
    logs: &Arc<Mutex<Vec<String>>>,
) -> (RunEnd, Option<runtime::SnippetValue>) {
    let watchdog = match deadline {
        Some(d) => match Watchdog::arm(bot, bot.control.now() + d) {
            Some(watchdog) => Some(watchdog),
            None => return (RunEnd::failed("couldn't start its deadline"), None),
        },
        None => None,
    };
    mark_script_thread(true);
    let sink = logs.clone();
    let result = transpile::transpile_snippet(source)
        .map_err(RunError::Failed)
        .and_then(|js| {
            runtime::run_snippet(bot, &js, Arc::new(move |line: &str| keep_log(&sink, line)))
        });
    mark_script_thread(false);
    // Disarmed before anything resets Stop, so a late firing can't stop the next run.
    let timed_out = watchdog.is_some_and(Watchdog::disarm);
    // A loop the Stop ended may return normally (the engine's waits do): still stopped.
    let stopped = bot.control.should_exit();
    match result {
        Ok(_) | Err(RunError::Stopped) if timed_out => (RunEnd::TimedOut, None),
        Ok(_) if stopped => (RunEnd::Stopped, None),
        Ok(value) => (RunEnd::Finished, Some(value)),
        Err(RunError::Stopped) => (RunEnd::Stopped, None),
        Err(RunError::Failed(e)) => (RunEnd::failed(&e), None),
    }
}

fn keep_log(logs: &Mutex<Vec<String>>, line: &str) {
    let mut line = line.to_owned();
    if line.len() > LONGEST_LOG {
        let mut cut = LONGEST_LOG;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push('…');
    }
    let mut logs = logs.lock();
    if logs.len() >= KEPT_LOGS {
        logs.remove(0);
    }
    logs.push(line);
}

fn result_of(
    run_id: u64,
    end: &RunEnd,
    value: Option<runtime::SnippetValue>,
    logs: Vec<String>,
) -> turu_api_types::RunResult {
    let (outcome, error) = match end {
        RunEnd::Finished => ("finished", None),
        RunEnd::Stopped | RunEnd::Relogin => ("stopped", None),
        RunEnd::TimedOut => ("timedOut", None),
        RunEnd::Failed(e) => ("failed", Some(e.clone())),
    };
    let (value, display) = value.map_or((None, None), |v| (v.json, Some(v.display)));
    turu_api_types::RunResult {
        run_id,
        kind: RunKind::Snippet.name().into(),
        done: true,
        outcome: outcome.into(),
        error,
        value,
        display,
        logs,
        ..Default::default()
    }
}

/// Stops the run at its deadline unless disarmed first. Stop is one flag per bot: once disarmed
/// it never fires, so it can't stop whatever runs next.
struct Watchdog {
    bot: Arc<Bot>,
    armed: Arc<AtomicBool>,
    /// Held while deciding to fire, and while disarming: they can't cross.
    fired: Arc<Mutex<bool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watchdog {
    /// `None` when its thread couldn't start.
    fn arm(bot: &Arc<Bot>, deadline: ClockTime) -> Option<Self> {
        let armed = Arc::new(AtomicBool::new(true));
        let fired = Arc::new(Mutex::new(false));
        // On a virtual clock (tests) it waits on that clock, as a participant.
        let participant = bot.control.participate_for_new_thread();
        let (thread_bot, thread_armed, thread_fired) = (bot.clone(), armed.clone(), fired.clone());
        let thread = std::thread::Builder::new()
            .name("Snippet Deadline".into())
            .spawn(move || {
                let _participant = participant.enter();
                let disarmed = || !thread_armed.load(Ordering::Acquire);
                // Not a script thread: Stop doesn't end this wait, only the deadline or a disarm.
                let _ = thread_bot.control.wait_until(Some(deadline), disarmed);
                let mut fired = thread_fired.lock();
                if thread_armed.load(Ordering::Acquire) {
                    *fired = true;
                    thread_bot.control.request_stop();
                }
            })
            .ok()?;
        Some(Self {
            bot: bot.clone(),
            armed,
            fired,
            thread: Some(thread),
        })
    }

    /// Disarms it and waits for its thread; true when it had fired.
    fn disarm(mut self) -> bool {
        self.disarm_now()
    }

    fn disarm_now(&mut self) -> bool {
        let fired = {
            let fired = self.fired.lock();
            self.armed.store(false, Ordering::Release);
            *fired
        };
        self.bot.control.notify();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        fired
    }
}

impl Drop for Watchdog {
    /// Dropped without [`Watchdog::disarm`] (a panic): disarmed all the same.
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.disarm_now();
        }
    }
}
