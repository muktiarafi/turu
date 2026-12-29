//! What runs on the bot: each script, Console snippet and Auto run, with a number and who holds
//! it (docs/AQW_MCP_PROPOSAL.md, M1b, "the lease"). Every run start and end goes through here,
//! so the journal's `run` frames carry the run's number and holder, `/status` says what runs, and
//! the control API's agent scope can refuse to act while anything runs.
//!
//! **Holder.** Whoever starts a run says whose it is ([`started`]): the control API passes the
//! agent's for agent-token requests, everything else the user's. The user's own Stop (Script
//! Loader's, the web monitor's, Army Control's: `/script/stop` with the full token) also ends a
//! run the agent holds; the agent's `/stop` ends only its own.
//!
//! **Relogins.** An auto-relogin stops the script and starts it again once logged in. The run
//! is suspended meanwhile ([`ended`] with `RunEnd::Relogin`), and the relogin's restart resumes
//! it with the same number and holder (`begin` with `resume`, in the script's start itself), so a
//! watcher following one run sees it through. It ends instead if the relogin gives up
//! ([`relogin_gave_up`]), if another script starts meanwhile (the user took over), or if the user
//! stops the agent's script during the relogin ([`abandon_agents_suspended`]: the restart is then
//! skipped). A suspended run with no relogin left to resume it is ended ([`heal`]).

use crate::Bot;
use crate::control::ClockTime;
use crate::journal::{RunEnd, RunKind};
use parking_lot::Mutex;
use serde::Serialize;
use std::time::Duration;

/// Who started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Holder {
    User,
    Agent,
}

/// A run that started and hasn't ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// Counts up from 1 in this bot; kept across an auto-relogin.
    pub id: u64,
    #[serde(serialize_with = "kind_name")]
    pub kind: RunKind,
    pub holder: Holder,
    /// The script's file name, the Auto mode, or a snippet run's name (`hunt`); `None` for a
    /// Console snippet.
    pub what: Option<String>,
    /// The script's file, to resume only the same script after a relogin.
    #[serde(skip)]
    pub path: Option<std::path::PathBuf>,
    /// When it started, on the bot's clock (`ScriptControl::now`).
    #[serde(skip)]
    pub started: ClockTime,
    /// It began again after an auto-relogin.
    pub resumed: bool,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's serialize_with passes a reference"
)]
fn kind_name<S: serde::Serializer>(kind: &RunKind, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(kind.name())
}

/// How long an agent's run must last before its failure stops counting toward back-off.
pub const QUICK_FAILURE: Duration = Duration::from_secs(60);
/// The first back-off after a quick failure; each further one doubles, up to [`BACKOFF_MAX`].
pub const BACKOFF_FIRST: Duration = Duration::from_secs(30);
pub const BACKOFF_MAX: Duration = Duration::from_secs(600);

#[derive(Default)]
struct State {
    next_id: u64,
    /// Counts the changes of `active` and `suspended` ([`Runs::wait_changed`]).
    changes: u64,
    /// A script began, not counting the engine's own ([`Runs::ran_script`]).
    ran_script: bool,
    active: Vec<Run>,
    /// The script an auto-relogin stopped, to resume.
    suspended: Option<Run>,
    /// The user stopped the agent's script during the relogin: its restart is skipped.
    abandoned: bool,
    /// Relogins over and about to restart a script.
    restart_pending: u32,
    /// Agent runs that failed quickly, in a row.
    quick_failures: u32,
    /// No agent run starts before this.
    backoff_until: Option<ClockTime>,
}

/// How many [`turu_api_types::RunResult`]s are kept for each holder, the latest.
pub const KEPT_RESULTS: usize = 16;

/// A kept result and whose run it was: each holder keeps its own [`KEPT_RESULTS`], so the user's
/// jobs never push the agent's results out, and the agent reads only its own.
struct Kept {
    holder: Holder,
    result: turu_api_types::RunResult,
}

/// Keeps `result` for `holder`, dropping that holder's oldest when it has [`KEPT_RESULTS`].
fn keep(
    results: &mut std::collections::VecDeque<Kept>,
    holder: Holder,
    result: turu_api_types::RunResult,
) {
    if results.iter().filter(|k| k.holder == holder).count() >= KEPT_RESULTS
        && let Some(oldest) = results.iter().position(|k| k.holder == holder)
    {
        results.remove(oldest);
    }
    results.push_back(Kept { holder, result });
}

#[derive(Default)]
pub struct Runs {
    state: Mutex<State>,
    changed: parking_lot::Condvar,
    /// Held while an agent request that changes the game is handled: one at a time per bot.
    gate: Mutex<()>,
    /// How runs ended, the last [`KEPT_RESULTS`] of each holder: those started with typed fields
    /// (`/hunt`, `/enhance`) noted (not done) when each starts and filled in when it ends, the
    /// others' outcome added when they end ([`Runs::note_end`]).
    results: Mutex<std::collections::VecDeque<Kept>>,
    result_filled: parking_lot::Condvar,
}

impl Runs {
    /// A run of `kind` starts for `holder`: a new number, and the suspended run another script
    /// start replaced (it ends there). With `resume` (the relogin's restart), the suspended
    /// run with that number, for the same script, unless the user abandoned it: `None` if it
    /// isn't there any more (the start must not happen).
    pub fn begin(&self, start: Start<'_>, now: ClockTime) -> Option<(Run, Option<Run>)> {
        let mut state = self.state.lock();
        if let Some(id) = start.resume {
            let abandoned = state.abandoned;
            let matches = state
                .suspended
                .as_ref()
                .is_some_and(|s| s.id == id && s.path.as_deref() == start.path);
            if abandoned || !matches {
                return None;
            }
            let mut run = state.suspended.take()?;
            run.resumed = true;
            state.active.retain(|r| r.kind != start.kind);
            state.active.push(run.clone());
            self.note_change(&mut state);
            return Some((run, None));
        }
        state.active.retain(|r| r.kind != start.kind);
        let replaced = if start.kind == RunKind::Script {
            self.end_suspended(&mut state)
        } else {
            None
        };
        state.next_id += 1;
        let run = Run {
            id: state.next_id,
            kind: start.kind,
            holder: start.holder,
            what: start.what.map(str::to_owned),
            path: start.path.map(std::path::Path::to_path_buf),
            started: now,
            resumed: false,
        };
        if start.keeps_result {
            // Under the state's lock: no one reads the run before its result is noted.
            self.expect_result(&run);
        }
        state.active.push(run.clone());
        // (Of scripts, only the engine's own keep a result.)
        state.ran_script |= start.kind == RunKind::Script && !start.keeps_result;
        self.note_change(&mut state);
        Some((run, replaced))
    }

    /// Whether a script has begun in this bot, ended or not. The engine's own
    /// (`script::start_generated`) don't count.
    pub fn ran_script(&self) -> bool {
        self.state.lock().ran_script
    }

    /// Something else that a [`Runs::wait_changed`] watcher follows has changed (the Scheduler).
    pub(crate) fn touch(&self) {
        self.note_change(&mut self.state.lock());
    }

    fn note_change(&self, state: &mut State) {
        state.changes += 1;
        self.changed.notify_all();
    }

    /// Waits until a run or a playlist started or ended, or a run was suspended, since the change numbered `seen` (0 at
    /// first), at most `limit`; answers the latest change's number.
    pub fn wait_changed(&self, seen: u64, limit: Duration) -> u64 {
        let mut state = self.state.lock();
        self.changed
            .wait_while_for(&mut state, |state| state.changes == seen, limit);
        state.changes
    }

    /// Whether the relogin's restart could resume run `id` now (the same check
    /// [`Runs::begin`] makes, without taking it).
    pub fn can_resume(&self, id: u64, path: Option<&std::path::Path>) -> bool {
        let state = self.state.lock();
        !state.abandoned
            && state
                .suspended
                .as_ref()
                .is_some_and(|s| s.id == id && s.path.as_deref() == path)
    }

    /// A relogin is over and about to restart a script (`true`), or done with it (`false`).
    pub fn restart_pending(&self, pending: bool) {
        let mut state = self.state.lock();
        if pending {
            state.restart_pending += 1;
        } else {
            state.restart_pending = state.restart_pending.saturating_sub(1);
        }
    }

    /// A relogin starts: a Stop from an earlier one is forgotten.
    pub fn forget_abandoned(&self) {
        self.state.lock().abandoned = false;
    }

    /// Someone stopped the script during the relogin: its restart is skipped. Answers it once.
    pub fn take_abandoned(&self) -> bool {
        std::mem::take(&mut self.state.lock().abandoned)
    }

    /// [`Runs::take_abandoned`] without taking it.
    pub fn is_abandoned(&self) -> bool {
        self.state.lock().abandoned
    }

    /// The suspended run taken because it won't resume: it ends as stopped, its result noted
    /// while the state's lock is held, so a reader never finds it in neither.
    fn end_suspended(&self, state: &mut State) -> Option<Run> {
        let run = state.suspended.take()?;
        self.note_change(state);
        self.note_end(&run, &RunEnd::Stopped);
        Some(run)
    }

    /// A Stop of the suspended run (`/stop`): taken, and the relogin's restart skipped.
    fn stop_suspended(&self, id: u64) -> Option<Run> {
        let mut state = self.state.lock();
        if state.suspended.as_ref()?.id != id {
            return None;
        }
        state.abandoned = true;
        self.end_suspended(&mut state)
    }

    /// Script run `id` is stopped for good, also while an auto-relogin has it: held already, it's
    /// taken; still being stopped by the relogin (`stopping`), only its restart is skipped.
    fn stop_for_good(&self, id: u64, stopping: bool) -> Option<Run> {
        let mut state = self.state.lock();
        if state.suspended.as_ref().is_some_and(|s| s.id == id) {
            state.abandoned = true;
            return self.end_suspended(&mut state);
        }
        if stopping && state.active.iter().any(|r| r.id == id) {
            state.abandoned = true;
        }
        None
    }

    /// The run of `kind` ends; answers it (`None` if none was running). A [`RunEnd::Relogin`]
    /// suspends it instead, in the same step, so it's never in neither list. An agent run that
    /// failed within [`QUICK_FAILURE`] backs further agent starts off.
    pub fn end(&self, kind: RunKind, end: &RunEnd, now: ClockTime) -> Option<Run> {
        let mut state = self.state.lock();
        let at = state.active.iter().position(|r| r.kind == kind)?;
        let run = state.active.remove(at);
        self.note_change(&mut state);
        if *end == RunEnd::Relogin {
            state.suspended = Some(run.clone());
            return Some(run);
        }
        // Before the run leaves the list (the lock held): a reader never finds it in neither.
        self.note_end(&run, end);
        if run.holder == Holder::Agent {
            let quick = now.since(run.started) < QUICK_FAILURE;
            // A follow that lost its player ended as follows do, not as code that keeps failing:
            // it neither backs off nor clears a back-off.
            let lost = run.kind == RunKind::Snippet
                && run.what.as_deref() == Some("follow")
                && matches!(end, RunEnd::Failed(e) if e.contains(crate::routines::FOLLOW_LOST));
            if lost {
            } else if matches!(end, RunEnd::Failed(_)) && quick {
                let doublings = state.quick_failures.min(5);
                let wait = (BACKOFF_FIRST * 2u32.pow(doublings)).min(BACKOFF_MAX);
                state.quick_failures += 1;
                state.backoff_until = Some(now + wait);
            } else if !quick || matches!(end, RunEnd::Finished) {
                state.quick_failures = 0;
                state.backoff_until = None;
            }
        }
        Some(run)
    }

    /// The relogin gave up: the suspended run (`id`'s only, if given), which won't resume.
    pub fn abandon_suspended(&self, id: Option<u64>) -> Option<Run> {
        let mut state = self.state.lock();
        if id.is_some_and(|id| state.suspended.as_ref().is_some_and(|s| s.id != id)) {
            return None;
        }
        self.end_suspended(&mut state)
    }

    /// The user stops the agent's script during a relogin (`stopping`: while the relogin is
    /// stopping it, so it's still active): the suspended run, if the agent's, is taken, and the
    /// relogin's restart will be skipped.
    fn abandon_if_agents(&self, stopping: bool) -> Option<Run> {
        let mut state = self.state.lock();
        let agents_active = state
            .active
            .iter()
            .any(|r| r.kind == RunKind::Script && r.holder == Holder::Agent);
        if stopping && agents_active {
            state.abandoned = true;
            return None;
        }
        if state.suspended.as_ref()?.holder != Holder::Agent {
            return None;
        }
        state.abandoned = true;
        self.end_suspended(&mut state)
    }

    /// The suspended run when nothing can resume it any more: no relogin going, stopping or
    /// about to restart. Taken.
    fn take_stranded(&self, relogin_going: bool) -> Option<Run> {
        let mut state = self.state.lock();
        if relogin_going || state.restart_pending > 0 {
            return None;
        }
        self.end_suspended(&mut state)
    }

    /// Runs going now.
    pub fn active(&self) -> Vec<Run> {
        self.state.lock().active.clone()
    }

    /// The suspended run, if an auto-relogin holds one.
    pub fn suspended(&self) -> Option<Run> {
        self.state.lock().suspended.clone()
    }

    /// Runs going now, and the suspended one.
    pub fn all(&self) -> Vec<Run> {
        let state = self.state.lock();
        state
            .active
            .iter()
            .chain(state.suspended.as_ref())
            .cloned()
            .collect()
    }

    /// The active run of `kind`.
    pub fn of(&self, kind: RunKind) -> Option<Run> {
        self.state
            .lock()
            .active
            .iter()
            .find(|r| r.kind == kind)
            .cloned()
    }

    /// The agent's runs going now (the suspended one too).
    pub fn agents(&self) -> Vec<Run> {
        self.all()
            .into_iter()
            .filter(|r| r.holder == Holder::Agent)
            .collect()
    }

    /// How long until an agent run may start; `None` when it may now.
    pub fn backoff_left(&self, now: ClockTime) -> Option<Duration> {
        let until = self.state.lock().backoff_until?;
        let left = until.since(now);
        (!left.is_zero()).then_some(left)
    }

    /// One agent request that changes the game at a time.
    pub fn agent_gate(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.gate.lock()
    }

    /// Run `id` of `kind` started and will leave a result: [`Runs::result`] says it isn't done
    /// until [`Runs::put_result`] fills it in. Through [`Start::keeps_result`].
    fn expect_result(&self, run: &Run) {
        let mut results = self.results.lock();
        keep(
            &mut results,
            run.holder,
            turu_api_types::RunResult {
                run_id: run.id,
                kind: run.kind.name().into(),
                what: run.what.clone(),
                ..Default::default()
            },
        );
    }

    /// A run ended: its outcome, for a restarted `turu-mcp` (the agent's runs) or a program
    /// that started a user run and missed its `run` frame (a reconnect) to find by run ID,
    /// unless a result is already noted for it ([`Start::keeps_result`]: its runner fills that
    /// in). A suspended run hasn't ended.
    fn note_end(&self, run: &Run, end: &RunEnd) {
        let Some(outcome) = end.outcome() else {
            return;
        };
        let mut results = self.results.lock();
        if results.iter().any(|k| k.result.run_id == run.id) {
            return;
        }
        keep(
            &mut results,
            run.holder,
            turu_api_types::RunResult {
                run_id: run.id,
                kind: run.kind.name().into(),
                what: run.what.clone(),
                done: true,
                outcome: outcome.into(),
                error: match end {
                    RunEnd::Failed(e) => Some(e.clone()),
                    _ => None,
                },
                ..Default::default()
            },
        );
        drop(results);
        self.result_filled.notify_all();
    }

    /// A run's result, done (`done` is set here).
    pub fn put_result(&self, mut result: turu_api_types::RunResult) {
        result.done = true;
        let mut results = self.results.lock();
        match results
            .iter_mut()
            .find(|k| k.result.run_id == result.run_id)
        {
            Some(slot) => {
                if result.what.is_none() {
                    result.what = slot.result.what.take();
                }
                slot.result = result;
            }
            // Noted for no run (every run's end notes one first): kept as the user's, which the
            // agent can't read, since whose it was isn't known here.
            None => keep(&mut results, Holder::User, result),
        }
        drop(results);
        self.result_filled.notify_all();
    }

    /// Run `id`'s result, waiting up to `wait` (real time: it serves HTTP) for it to be done;
    /// `None` when no result is kept for it. With `only`, just that holder's runs: the agent
    /// reads its own, the user every one.
    pub fn result(
        &self,
        id: u64,
        wait: Duration,
        only: Option<Holder>,
    ) -> Option<turu_api_types::RunResult> {
        let find = |results: &std::collections::VecDeque<Kept>| {
            results
                .iter()
                .find(|k| k.result.run_id == id && only.is_none_or(|h| h == k.holder))
                .map(|k| k.result.clone())
        };
        let deadline = std::time::Instant::now() + wait;
        let mut results = self.results.lock();
        loop {
            let found = find(&results)?;
            if found.done {
                return Some(found);
            }
            if self
                .result_filled
                .wait_until(&mut results, deadline)
                .timed_out()
            {
                return find(&results);
            }
        }
    }
}

/// What starts: see [`Runs::begin`].
#[derive(Debug, Clone, Copy)]
pub struct Start<'a> {
    pub kind: RunKind,
    pub what: Option<&'a str>,
    pub path: Option<&'a std::path::Path>,
    pub holder: Holder,
    /// The relogin's restart of this suspended run.
    pub resume: Option<u64>,
    /// It leaves a [`turu_api_types::RunResult`] (`/hunt`, `/enhance`): noted, not done, before
    /// the run is seen anywhere.
    pub keeps_result: bool,
}

impl<'a> Start<'a> {
    pub fn new(kind: RunKind, what: Option<&'a str>, holder: Holder) -> Self {
        Self {
            kind,
            what,
            path: None,
            holder,
            resume: None,
            keeps_result: false,
        }
    }
}

/// A run starts for `holder`: numbered and in the journal.
pub fn started(bot: &Bot, kind: RunKind, what: Option<&str>, holder: Holder) -> Run {
    start(bot, Start::new(kind, what, holder))
        .unwrap_or_else(|| unreachable!("only a resume can be refused"))
}

/// [`started`] for any [`Start`]: `None` when a resume is refused (nothing started). A suspended
/// run another start replaced ends in the journal first.
pub fn start(bot: &Bot, start: Start<'_>) -> Option<Run> {
    let (run, replaced) = bot.runs.begin(start, bot.control.now())?;
    if let Some(replaced) = replaced {
        journal_end(bot, &replaced, &RunEnd::Stopped);
    }
    bot.journal.run_started(&run);
    // What the run's end stops is its own now: the agent's `/stop` leaves it to the run.
    bot.agent_workers.forget(run.kind, run.holder);
    Some(run)
}

/// A run ended (or was suspended, [`RunEnd::Relogin`]) in the journal; a run that ended leaves its
/// outcome for `/runs/result`, unless it keeps a fuller one of its own.
fn journal_end(bot: &Bot, run: &Run, end: &RunEnd) {
    // Before the journal's `ended`, so a watcher reading the result after it finds it.
    bot.runs.note_end(run, end);
    bot.journal.run_ended(run, end);
}

/// A run ends: in the journal, or, for a script an auto-relogin stopped, suspended to resume.
pub fn ended(bot: &Bot, kind: RunKind, end: &RunEnd) {
    if let Some(run) = bot.runs.end(kind, end, bot.control.now()) {
        journal_end(bot, &run, end);
    }
}

/// What the user's Stop Script ends besides the script (Script Loader's and `/script/stop`): a
/// snippet or Auto the agent holds, the agent's script an auto-relogin holds (the agent's running
/// script is the script, which `script::stop` ends), and the skill timer, drop grabber and quest
/// turn-ins the agent started (`agent::Workers`).
pub fn stop_agents_extra(bot: &Bot) {
    abandon_agents_suspended(bot);
    bot.agent_workers.stop(bot);
    for run in bot.runs.agents() {
        match run.kind {
            RunKind::Snippet => crate::script::stop_snippet(bot),
            RunKind::Auto => crate::auto::stop(bot),
            RunKind::Script | RunKind::Manual => {}
        }
    }
}

/// The auto-relogin gave up on restarting the script: its run ends there (`id`, the run that
/// relogin stopped; `None` for whichever is suspended).
pub fn relogin_gave_up(bot: &Bot, id: Option<u64>) {
    if let Some(run) = bot.runs.abandon_suspended(id) {
        journal_end(bot, &run, &RunEnd::Stopped);
    }
}

/// The user's Stop during an auto-relogin of the agent's script: it ends, and the relogin won't
/// start it again. The user's own script is left to the relogin, as before.
pub fn abandon_agents_suspended(bot: &Bot) {
    // From the moment the relogin is decided, before its thread has stopped the script.
    let stopping = bot.servers.is_auto_relogging()
        || bot
            .servers
            .stopping_for_relogin
            .load(std::sync::atomic::Ordering::Acquire);
    if let Some(run) = bot.runs.abandon_if_agents(stopping) {
        journal_end(bot, &run, &RunEnd::Stopped);
    }
}

/// Stop queue's part for script run `id` while an auto-relogin has it, or is about to: the
/// relogin goes on, but won't start it again. Whoever's run it is.
pub(crate) fn stop_for_good(bot: &Bot, id: u64) {
    let stopping = bot.servers.is_auto_relogging()
        || bot
            .servers
            .stopping_for_relogin
            .load(std::sync::atomic::Ordering::Acquire);
    if let Some(run) = bot.runs.stop_for_good(id, stopping) {
        journal_end(bot, &run, &RunEnd::Stopped);
    }
}

/// `/stop` of the suspended run `id`: it ends, and the relogin won't start it again.
pub fn stop_suspended(bot: &Bot, id: u64) {
    if let Some(run) = bot.runs.stop_suspended(id) {
        journal_end(bot, &run, &RunEnd::Stopped);
    }
}

/// Ends a suspended run nothing can resume any more (a relogin that ended without its restart
/// or give-up reaching it), so it can't hold the agent off for good.
pub fn heal(bot: &Bot) {
    let going = bot.servers.is_relogging()
        || bot
            .servers
            .stopping_for_relogin
            .load(std::sync::atomic::Ordering::Acquire);
    if let Some(run) = bot.runs.take_stranded(going) {
        journal_end(bot, &run, &RunEnd::Stopped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn at(seconds: u64) -> ClockTime {
        ClockTime::default() + Duration::from_secs(seconds)
    }

    fn begin(runs: &Runs, kind: RunKind, holder: Holder, now: ClockTime) -> (Run, Option<Run>) {
        runs.begin(Start::new(kind, None, holder), now).unwrap()
    }

    fn script<'a>(path: &'a str, holder: Holder, resume: Option<u64>) -> Start<'a> {
        Start {
            path: Some(Path::new(path)),
            resume,
            ..Start::new(RunKind::Script, Some(path), holder)
        }
    }

    #[test]
    fn user_runs_leave_results_the_agent_cant_read_or_push_out() {
        let runs = Runs::default();
        let (agent, _) = begin(&runs, RunKind::Auto, Holder::Agent, at(0));
        runs.end(RunKind::Auto, &RunEnd::Finished, at(1));
        let (job, _) = runs
            .begin(script("guild/jobs/Butler.ts", Holder::User, None), at(2))
            .unwrap();
        let failed = RunEnd::Failed("lost Moonfarer".into());
        runs.end(RunKind::Script, &failed, at(3));
        let read = runs.result(job.id, Duration::ZERO, None).unwrap();
        assert_eq!(
            (read.done, read.outcome.as_str(), read.error.as_deref()),
            (true, "failed", Some("lost Moonfarer"))
        );
        assert!(
            runs.result(job.id, Duration::ZERO, Some(Holder::Agent))
                .is_none()
        );
        // A suspended run hasn't ended; its stop as the relogin gives up has.
        let (suspended, _) = runs
            .begin(script("guild/jobs/Boss.ts", Holder::User, None), at(4))
            .unwrap();
        runs.end(RunKind::Script, &RunEnd::Relogin, at(5));
        assert!(runs.result(suspended.id, Duration::ZERO, None).is_none());
        runs.stop_suspended(suspended.id);
        let read = runs.result(suspended.id, Duration::ZERO, None).unwrap();
        assert_eq!(read.outcome, "stopped");
        // Many user jobs later the agent's result is still there.
        for n in 0..KEPT_RESULTS + 4 {
            begin(&runs, RunKind::Snippet, Holder::User, at(10 + n as u64));
            runs.end(RunKind::Snippet, &RunEnd::Finished, at(10 + n as u64));
        }
        let agents = runs.result(agent.id, Duration::ZERO, Some(Holder::Agent));
        assert_eq!(agents.map(|r| r.outcome), Some("finished".into()));
        assert!(
            runs.result(job.id, Duration::ZERO, None).is_none(),
            "the user's oldest went"
        );
        assert_eq!(runs.results.lock().len(), KEPT_RESULTS + 1);
    }

    #[test]
    fn a_watcher_hears_of_each_start_end_and_suspension() {
        let runs = Runs::default();
        let soon = Duration::ZERO;
        assert_eq!(runs.wait_changed(0, soon), 0);
        let (run, _) = runs
            .begin(script("Farm.ts", Holder::User, None), at(0))
            .unwrap();
        let started = runs.wait_changed(0, soon);
        assert_ne!(started, 0);
        assert_eq!(runs.wait_changed(started, soon), started);
        runs.end(RunKind::Script, &RunEnd::Relogin, at(1));
        let suspended = runs.wait_changed(started, soon);
        assert_ne!(suspended, started);
        runs.begin(script("Farm.ts", Holder::User, Some(run.id)), at(2))
            .unwrap();
        let resumed = runs.wait_changed(suspended, soon);
        assert_ne!(resumed, suspended);
        runs.end(RunKind::Script, &RunEnd::Relogin, at(3));
        let seen = runs.wait_changed(resumed, soon);
        runs.abandon_suspended(None).unwrap();
        // One waiting is woken.
        std::thread::scope(|s| {
            let runs = &runs;
            let seen = runs.wait_changed(seen, soon);
            let limit = Duration::from_secs(30);
            let since = std::time::Instant::now();
            let waiting = s.spawn(move || runs.wait_changed(seen, limit));
            std::thread::sleep(Duration::from_millis(100));
            begin(runs, RunKind::Auto, Holder::User, at(4));
            assert_ne!(waiting.join().unwrap(), seen);
            assert!(since.elapsed() < limit, "it wasn't woken");
        });
        let seen = runs.wait_changed(0, soon);
        runs.touch();
        assert_ne!(runs.wait_changed(seen, soon), seen);
    }

    #[test]
    fn the_engines_own_scripts_are_not_ones_that_ran() {
        let runs = Runs::default();
        begin(&runs, RunKind::Snippet, Holder::User, at(0));
        let own = Start {
            keeps_result: true,
            ..script("scripts/.agent/Enhance.ts", Holder::Agent, None)
        };
        runs.begin(own, at(1)).unwrap();
        runs.end(RunKind::Script, &RunEnd::Finished, at(2));
        assert!(!runs.ran_script());
        runs.begin(script("Farm.ts", Holder::User, None), at(3))
            .unwrap();
        runs.end(RunKind::Script, &RunEnd::Finished, at(4));
        assert!(runs.ran_script());
    }

    #[test]
    fn numbers_runs_and_marks_the_agents() {
        let runs = Runs::default();
        let (user, _) = begin(&runs, RunKind::Script, Holder::User, at(0));
        assert_eq!((user.id, user.holder), (1, Holder::User));
        runs.end(RunKind::Script, &RunEnd::Finished, at(1));
        let (agent, _) = begin(&runs, RunKind::Auto, Holder::Agent, at(2));
        assert_eq!((agent.id, agent.holder), (2, Holder::Agent));
        assert_eq!(runs.agents(), vec![agent]);
    }

    #[test]
    fn a_relogin_resumes_only_the_run_it_stopped_for_the_same_script() {
        let runs = Runs::default();
        let (run, _) = runs
            .begin(script("Farm.ts", Holder::Agent, None), at(0))
            .unwrap();
        runs.end(RunKind::Script, &RunEnd::Relogin, at(5)).unwrap();
        assert!(runs.active().is_empty());
        assert_eq!(
            runs.agents().len(),
            1,
            "the suspended run is still the agent's"
        );
        // Another script loaded meanwhile: no resume, nothing starts.
        assert!(
            runs.begin(script("Other.ts", Holder::User, Some(run.id)), at(6))
                .is_none()
        );
        // Another number: no resume.
        assert!(
            runs.begin(script("Farm.ts", Holder::User, Some(99)), at(7))
                .is_none()
        );
        assert!(runs.can_resume(run.id, Some(Path::new("Farm.ts"))));
        assert!(!runs.can_resume(run.id, Some(Path::new("Other.ts"))));
        let (again, replaced) = runs
            .begin(script("Farm.ts", Holder::User, Some(run.id)), at(30))
            .unwrap();
        assert_eq!(
            (again.id, again.holder, again.resumed, replaced),
            (run.id, Holder::Agent, true, None)
        );
        assert!(runs.suspended().is_none());
    }

    #[test]
    fn another_start_replaces_a_suspended_run() {
        let runs = Runs::default();
        let (run, _) = begin(&runs, RunKind::Script, Holder::Agent, at(0));
        runs.end(RunKind::Script, &RunEnd::Relogin, at(1));
        let (other, replaced) = begin(&runs, RunKind::Script, Holder::User, at(2));
        assert_eq!(replaced.map(|r| r.id), Some(run.id));
        assert_eq!(other.holder, Holder::User);
        assert!(runs.suspended().is_none());
        // Auto starting meanwhile leaves a suspended script alone.
        runs.end(RunKind::Script, &RunEnd::Relogin, at(3));
        let (_, replaced) = begin(&runs, RunKind::Auto, Holder::User, at(4));
        assert!(replaced.is_none() && runs.suspended().is_some());
    }

    #[test]
    fn the_users_stop_abandons_only_the_agents_script() {
        let runs = Runs::default();
        let (mine, _) = runs
            .begin(script("Mine.ts", Holder::User, None), at(0))
            .unwrap();
        runs.end(RunKind::Script, &RunEnd::Relogin, at(1));
        assert!(runs.abandon_if_agents(false).is_none());
        assert!(
            runs.can_resume(mine.id, Some(Path::new("Mine.ts"))),
            "the user's still restarts"
        );
        runs.abandon_suspended(None);
        // While the relogin is still stopping the agent's: marked, and its resume refused later.
        let (agents, _) = runs
            .begin(script("Farm.ts", Holder::Agent, None), at(2))
            .unwrap();
        assert!(runs.abandon_if_agents(true).is_none());
        runs.end(RunKind::Script, &RunEnd::Relogin, at(3));
        assert!(!runs.can_resume(agents.id, Some(Path::new("Farm.ts"))));
        assert!(
            runs.begin(script("Farm.ts", Holder::User, Some(agents.id)), at(4))
                .is_none()
        );
        runs.forget_abandoned();
    }

    #[test]
    fn a_relogin_gives_up_only_on_its_own_run() {
        let runs = Runs::default();
        let (run, _) = begin(&runs, RunKind::Script, Holder::User, at(0));
        runs.end(RunKind::Script, &RunEnd::Relogin, at(1));
        assert!(runs.abandon_suspended(Some(run.id + 1)).is_none());
        assert_eq!(
            runs.abandon_suspended(Some(run.id)).map(|r| r.id),
            Some(run.id)
        );
    }

    #[test]
    fn a_stranded_suspended_run_is_taken_only_when_no_relogin_can_resume_it() {
        let runs = Runs::default();
        begin(&runs, RunKind::Script, Holder::Agent, at(0));
        runs.end(RunKind::Script, &RunEnd::Relogin, at(1));
        assert!(runs.take_stranded(true).is_none());
        runs.restart_pending(true);
        runs.restart_pending(true);
        runs.restart_pending(false);
        assert!(
            runs.take_stranded(false).is_none(),
            "one restart still pending"
        );
        runs.restart_pending(false);
        assert!(runs.take_stranded(false).is_some());
    }

    #[test]
    fn quick_agent_failures_back_off_and_double() {
        let runs = Runs::default();
        for (round, wait) in [(0, 30), (1, 60), (2, 120)] {
            let start = at(round * 1000);
            begin(&runs, RunKind::Script, Holder::Agent, start);
            runs.end(
                RunKind::Script,
                &RunEnd::Failed("x".into()),
                start + Duration::from_secs(1),
            );
            let left = runs.backoff_left(start + Duration::from_secs(1)).unwrap();
            assert_eq!(left, Duration::from_secs(wait));
        }
        // A run that lasts resets it.
        begin(&runs, RunKind::Script, Holder::Agent, at(5000));
        runs.end(RunKind::Script, &RunEnd::Failed("x".into()), at(5100));
        assert_eq!(runs.backoff_left(at(5100)), None);
    }

    #[test]
    fn user_failures_dont_back_off() {
        let runs = Runs::default();
        begin(&runs, RunKind::Script, Holder::User, at(0));
        runs.end(RunKind::Script, &RunEnd::Failed("x".into()), at(1));
        assert_eq!(runs.backoff_left(at(1)), None);
    }

    #[test]
    fn back_off_stops_growing_at_its_cap() {
        let runs = Runs::default();
        for round in 0..10 {
            let start = at(round * 10_000);
            begin(&runs, RunKind::Script, Holder::Agent, start);
            runs.end(RunKind::Script, &RunEnd::Failed("x".into()), start);
        }
        assert_eq!(runs.backoff_left(at(90_000)), Some(BACKOFF_MAX));
    }
}
