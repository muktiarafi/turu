//! Plays a tape back to the bot offline (docs/REPLAY_TESTS_PROPOSAL.md, phase 2): a
//! [`ReplayHost`] answers the script's calls into Flash from the tape and delivers the game's
//! events and packets as they came, and fails where the script's actions stop matching the
//! tape's.
//!
//! Each call is one of three kinds ([`kind`]):
//!
//! - **Reads** ask the game something and change nothing. They answer state, not a count: the
//!   latest answer recorded for the same name and arguments at or before the tape's position,
//!   else the first one after it. Polling waits and background threads repeat reads as often as
//!   their timing makes them, so matching reads one for one would diverge at once. A `getMany`
//!   the tape never made is answered from its paths' own reads, or an object's holding them
//!   ([`ReplayHost::read`]), so the engine can batch reads a tape made one by one.
//! - **Sends** act on the game. Each must equal the next send recorded from the same thread. The
//!   script thread's sends move the position: between two of them it walks at the recorded pace
//!   (scaled), delivering the events and packets it passes, and stops before the next one until
//!   the script makes it.
//! - **Noise**: the background timer's levers and switches (`setLever`, `killLag`, ...) and the
//!   sends a tape's [`ReplayOptions::noise`] names. Any number, in either run, answered as reads.
//!
//! Anything not known to be a read or noise is a send, so a getter missing from the lists fails
//! loudly, naming itself, rather than an action passing unchecked.

use super::{Line, Tape};
use crate::Bot;
use crate::control::{ClockTime, ScriptControl};
use crate::host::{FlashArg, FlashHost, HostError};
use crate::player_packets::Direction;
use crate::script::ScriptStatus;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Callbacks that only read the game (docs/VIBESKUA_SPEC.md §2, turu.swf's `hostInfo` list).
const READS: &[&str] = &[
    "availableMonsters",
    "canUseSkill",
    "gender",
    "GetAuraIcon",
    "GetAuraSnapshots",
    "GetAurasValue",
    "GetMonsterAuraByID",
    "GetMonsterAuraByName",
    "GetPlayerAura",
    "HasAnyActiveAura",
    "getActiveModalMessage",
    "getArrayObject",
    "getAvatar",
    "getGameObject",
    "getGameObjectKey",
    "getGameObjectS",
    "getMany",
    "getMonsters",
    "getTargetMonster",
    "getUnmetPurchaseRequirements",
    "hasInventoryCategories",
    "hostInfo",
    "inventoryBagUsedSlots",
    "inventoryHasSpaceFor",
    "isFavoriteItem",
    "isKicked",
    "isLoggedIn",
    "isNull",
    "questStates",
    "selectArrayObjects",
    "selectArrayObjectsWhere",
    "snapshot",
];

/// Callbacks that switch the client's own behaviour, which the background timer re-applies as
/// often as its timing makes it: never checked.
const NOISE: &[&str] = &[
    "catchPackets",
    "disableDeathAd",
    "infiniteRange",
    "keepWalkSpeed",
    "killLag",
    "killLoginModals",
    "loadPolicyFile",
    "loadPolicyFiles",
    "magnetize",
    "modDisable",
    "modEnable",
    "rejectExcept",
    "resetConnectionState",
    "setBackgroundValues",
    "setFrameReport",
    "setLever",
    "setPacketCapture",
    "skipCutscenes",
    "untargetSelf",
];

/// Game functions (`callGameFunction`'s path, its last part) that only read, beyond those named
/// `is…`, `has…` and `can…`.
const READ_FUNCTIONS: &[&str] = &[
    "artLoaded",
    "getAchievement",
    "getCPByID",
    "getQuestValue",
    "getRep",
    "maximumQuestTurnIns",
];

/// What a call is to the replay (see the module's documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Read,
    Send,
    Noise,
}

/// What `name(args)` is, before a tape's own noise table.
pub fn kind(name: &str, args: &[Value]) -> Kind {
    if READS.contains(&name) {
        return Kind::Read;
    }
    if NOISE.contains(&name) {
        return Kind::Noise;
    }
    if matches!(name, "callGameFunction" | "callGameFunction0") {
        let function = args.first().and_then(Value::as_str).unwrap_or_default();
        let last = function.rsplit('.').next().unwrap_or(function);
        if READ_FUNCTIONS.contains(&last) || is_getter(last) {
            return Kind::Read;
        }
    }
    Kind::Send
}

fn is_getter(function: &str) -> bool {
    ["is", "has", "can"].iter().any(|prefix| {
        function
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
    })
}

/// How a send is named in [`ReplayOptions::noise`]: a game function by its path
/// (`world.rest`), a packet by its command (`packet:restRequest`, from `sendClientPacket` or
/// `sfc.sendString`), any other callback by its name.
pub fn label(name: &str, args: &[Value]) -> String {
    let first = args.first().and_then(Value::as_str).unwrap_or_default();
    match name {
        "callGameFunction" | "callGameFunction0" if first == "sfc.sendString" => {
            packet_label(args.get(1).and_then(Value::as_str).unwrap_or_default())
        }
        "callGameFunction" | "callGameFunction0" => first.to_owned(),
        "sendClientPacket" => packet_label(first),
        _ => name.to_owned(),
    }
}

fn packet_label(packet: &str) -> String {
    // `%xt%zm%restRequest%1%...`; a JSON packet names its command in `cmd`.
    let cmd = packet.split('%').nth(3).map(str::to_owned).or_else(|| {
        let value: Value = serde_json::from_str(packet).ok()?;
        let cmd = value.pointer("/b/o/cmd").or_else(|| value.get("cmd"))?;
        cmd.as_str().map(str::to_owned)
    });
    format!("packet:{}", cmd.unwrap_or_default())
}

/// How strictly, and how fast, a tape is played.
#[derive(Debug, Clone)]
pub struct ReplayOptions {
    /// A read the tape never answered fails the replay (else it answers `"null"`, counted in
    /// [`ReplayReport::missing_reads`]). Also refuses a tape with lines missing or cut short.
    pub strict: bool,
    /// The recorded delays between events, multiplied: 1.0 replays them as they came, 0.0 at
    /// once.
    pub delay_scale: f64,
    /// Sends ([`label`]s) that may come any number of times in either run (`world.rest`,
    /// `packet:restRequest`).
    pub noise: Vec<String>,
    /// The thread whose sends move the position: the script's.
    pub script_thread: String,
    /// How long past the recorded time the script may take to make its next send before the
    /// replay counts it as stuck.
    pub stall: Duration,
    /// Plays a tape the scrubber hasn't renamed the players in (a test's own recording). Never
    /// for a committed tape.
    pub allow_unscrubbed: bool,
    /// Plays the tape on a virtual clock ([`ScriptControl::set_virtual`]): the script's sleeps
    /// and waits, and the tape's delays, take no real time.
    pub virtual_clock: bool,
    /// Threads whose sends aren't checked, only answered and counted
    /// ([`ReplayReport::unchecked_sends`]): the skill timer by default, which casts whichever
    /// skill is off cooldown at its own pace, so which casts come and in what order depends on
    /// timing (decision 7, settled on the first combat tape).
    pub unchecked_threads: Vec<String>,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        Self {
            strict: true,
            delay_scale: 1.0,
            noise: Vec::new(),
            script_thread: "Script Thread".into(),
            stall: Duration::from_secs(10),
            allow_unscrubbed: false,
            virtual_clock: false,
            unchecked_threads: vec!["Skill Timer".into()],
        }
    }
}

/// How a replay that reached the tape's end went.
#[derive(Debug, Clone)]
pub struct ReplayReport {
    /// The script's sends matched.
    pub sends: usize,
    /// Other threads' sends matched.
    pub background_sends: usize,
    /// Sends from [`ReplayOptions::unchecked_threads`].
    pub unchecked_sends: usize,
    /// How long the replay took on the bot's clock (virtual time on a virtual clock).
    pub clock_time: Duration,
    /// Reads the tape had no answer for (each once), answered `"null"`: always empty in strict
    /// mode.
    pub missing_reads: Vec<String>,
    /// The script's status when it ended.
    pub status: ScriptStatus,
}

/// Why a replay failed: what was expected, what came, and what led to it.
#[derive(Debug, Clone)]
pub struct ReplayFailure {
    pub message: String,
}

impl std::fmt::Display for ReplayFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ReplayFailure {}

/// A [`FlashHost`] that plays a tape back (see the module's documentation).
pub struct ReplayHost {
    tape: Tape,
    options: ReplayOptions,
    /// Each read's (and noise's) recorded answers by [`key`]: the lines' indexes, in order.
    answers: HashMap<String, Vec<usize>>,
    /// Each `getMany` path's recorded `(result_key, line_index)` pairs, in tape order.
    many_paths: HashMap<String, Vec<(String, usize)>>,
    /// The script thread's sends, the lines' indexes.
    script_sends: Vec<usize>,
    /// Every other thread's sends.
    thread_sends: HashMap<String, Vec<usize>>,
    /// The unchecked threads' sends, by thread and callback name.
    unchecked: HashMap<(String, String), Vec<usize>>,
    /// When the script thread first called on the tape.
    first_script_t: u64,
    /// The tape has the socket's messages (the player reported them).
    socket: bool,
    state: Mutex<State>,
    /// Held while lines are taken and delivered, so they reach the bot in order.
    delivering: Mutex<()>,
    bot: Mutex<Weak<Bot>>,
    /// The bot's control: its clock paces the replay ([`ReplayHost::attach`]).
    control: Mutex<Option<Arc<ScriptControl>>>,
    /// Raised when the position moves to a send or the replay fails: the replay's thread looks
    /// again (it may wait on the clock for a line due by the old position).
    moved: AtomicU64,
}

struct State {
    /// Lines before this one have been passed (delivered, or visible to reads).
    pos: usize,
    /// Where the position stops: the script's next send, else the tape's end.
    limit: usize,
    /// The script's next send, in `script_sends`.
    next_send: usize,
    /// Each other thread's next send, in its list.
    thread_next: HashMap<String, usize>,
    /// When the position last moved to a send (on the bot's clock), and that line's time on the
    /// tape.
    anchor: (ClockTime, u64),
    /// When the replay was attached, on the bot's clock.
    started: ClockTime,
    /// The script has made its first call: the stall check starts then, not while it compiles.
    script_began: bool,
    /// Where the script's current segment starts: just after its last matched send.
    segment: usize,
    /// How many of its own recorded answers in the segment the script has read, by [`key`].
    consumed: HashMap<String, usize>,
    /// Server `acceptQuest` replies recorded after `limit` (in older tapes recorded before
    /// `quests::accept` waited for them), scheduled at their recorded timestamp so waiting for
    /// them doesn't deadlock behind the next script send.
    early_replies: Vec<(usize, u64)>,
    /// Line indexes already delivered via `early_replies`, skipped when `pass` reaches them.
    delivered_early: HashSet<usize>,
    background_sends: usize,
    unchecked_sends: usize,
    missing_reads: Vec<String>,
    failure: Option<String>,
}

impl ReplayHost {
    /// Reads the tape at `path` (see [`ReplayHost::new`]).
    pub fn open(path: &Path, options: ReplayOptions) -> Result<Arc<Self>, String> {
        let tape = super::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::new(tape, options)
    }

    /// Refuses a tape the scrubber hasn't marked (unless allowed), and in strict mode one with
    /// lines missing or cut short.
    pub fn new(tape: Tape, options: ReplayOptions) -> Result<Arc<Self>, String> {
        if !tape.header.scrubbed && !options.allow_unscrubbed {
            return Err(
                "the tape isn't scrubbed of player names: run `turu-tape scrub` on it first".into(),
            );
        }
        if options.strict && (!tape.is_complete() || tape.truncated) {
            return Err(format!(
                "the tape isn't whole (missing lines {:?}, end line {}, cut short {}): record it again",
                tape.missing,
                if tape.end.is_some() {
                    "present"
                } else {
                    "absent"
                },
                tape.truncated
            ));
        }
        let mut answers: HashMap<String, Vec<usize>> = HashMap::new();
        let mut many_paths: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        let mut script_sends = Vec::new();
        let mut thread_sends: HashMap<String, Vec<usize>> = HashMap::new();
        let mut socket = false;
        let mut unchecked: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (i, line) in tape.lines.iter().enumerate() {
            match line {
                Line::Call {
                    thread, name, args, ..
                } => match Self::kind_of(&options, name, args) {
                    Kind::Read | Kind::Noise => {
                        if name == "getMany"
                            && let Some(Value::Object(paths)) = args.first()
                        {
                            for (field, path) in paths {
                                if let Some(path) = path.as_str() {
                                    many_paths
                                        .entry(path.to_owned())
                                        .or_default()
                                        .push((field.clone(), i));
                                }
                            }
                        }
                        answers.entry(key(name, args)).or_default().push(i);
                    }
                    Kind::Send => {
                        let thread = thread.as_deref().unwrap_or_default();
                        if options.unchecked_threads.iter().any(|t| t == thread) {
                            answers.entry(key(name, args)).or_default().push(i);
                            unchecked
                                .entry((thread.to_owned(), name.clone()))
                                .or_default()
                                .push(i);
                        } else if thread == options.script_thread {
                            script_sends.push(i);
                        } else {
                            thread_sends.entry(thread.to_owned()).or_default().push(i);
                        }
                    }
                },
                Line::Sent { .. } | Line::Received { .. } => socket = true,
                Line::Event { .. } | Line::Note { .. } => {}
            }
        }
        let first_script_t = tape
            .lines
            .iter()
            .find(
                |l| matches!(l, Line::Call { thread: Some(t), .. } if *t == options.script_thread),
            )
            .map_or(0, line_t);
        let limit = script_sends.first().copied().unwrap_or(tape.lines.len());
        let start_t = tape.lines.first().map_or(0, line_t);
        Ok(Arc::new(Self {
            state: Mutex::new(State {
                pos: 0,
                limit,
                next_send: 0,
                thread_next: HashMap::new(),
                anchor: (ClockTime::default(), start_t),
                script_began: false,
                segment: 0,
                consumed: HashMap::new(),
                early_replies: Vec::new(),
                delivered_early: HashSet::new(),
                background_sends: 0,
                unchecked_sends: 0,
                missing_reads: Vec::new(),
                failure: None,
                started: ClockTime::default(),
            }),
            tape,
            options,
            answers,
            many_paths,
            script_sends,
            thread_sends,
            unchecked,
            first_script_t,
            socket,
            delivering: Mutex::new(()),
            bot: Mutex::new(Weak::new()),
            control: Mutex::new(None),
            moved: AtomicU64::new(0),
        }))
    }

    fn kind_of(options: &ReplayOptions, name: &str, args: &[Value]) -> Kind {
        match kind(name, args) {
            Kind::Send if options.noise.contains(&label(name, args)) => Kind::Noise,
            kind => kind,
        }
    }

    /// Makes this `bot`'s game: the tape's options (`ActionDelay`, ...) and host SWF, and the
    /// lines before its script started delivered. Then load the script and start it.
    pub fn attach(self: &Arc<Self>, bot: &Arc<Bot>) {
        if self.options.virtual_clock {
            bot.control.set_virtual();
        }
        *self.control.lock() = Some(bot.control.clone());
        self.state.lock().started = bot.control.now();
        if let Ok(options) = serde_json::from_value(self.tape.header.options.clone()) {
            *bot.options.write() = options;
        }
        *self.bot.lock() = Arc::downgrade(bot);
        bot.set_host(Some(self.clone()));
        bot.servers.set_fetcher(self.server_lists());
        self.write_cbo(bot);
        if self.host_info().is_some() {
            bot.flash.ask_host_info();
        }
        // What happened before the script started is the world it starts in.
        let started = self
            .tape
            .lines
            .iter()
            .position(|l| matches!(l, Line::Note { what, .. } if what == "scriptStarted"));
        if let Some(started) = started {
            let _order = self.delivering.lock();
            let lines = {
                let mut state = self.state.lock();
                let to = started.min(state.limit);
                let lines = self.pass(&mut state, to);
                state.anchor = (bot.control.now(), line_t(&self.tape.lines[started]));
                lines
            };
            self.deliver(bot, &lines);
        }
        let weak = Arc::downgrade(self);
        let control = bot.control.clone();
        // The replay's thread takes part in a virtual clock: the tape's delays pass on it.
        let participant = control.participate_for_new_thread();
        let spawned = std::thread::Builder::new()
            .name("Turu Replay".into())
            .spawn(move || {
                let _participant = participant.enter();
                while let Some(host) = weak.upgrade() {
                    let Some(bot) = host.bot.lock().upgrade() else {
                        return;
                    };
                    if !host.walk(&bot) {
                        return;
                    }
                    drop(bot);
                    // Until the next line is due, or the position moves (a send, a failure);
                    // at the position's stop, only the latter.
                    let seen = host.moved.load(Ordering::Acquire);
                    let due = host.next_due();
                    let moved = || host.moved.load(Ordering::Acquire) != seen;
                    if control.wait_until(due, moved).is_err() {
                        return;
                    }
                }
            });
        if let Err(e) = spawned {
            self.fail(format!("couldn't start the replay's thread: {e}"));
        }
    }

    /// Writes the CoreBots Options file the recorded script read (its first `cbo` note) into the
    /// bot's data folder, for the account the tape names: the script reads it from disk, which
    /// the tape doesn't see. Replaces the file there: replay to a test bot, not your own.
    fn write_cbo(&self, bot: &Bot) {
        let Some((username, lines)) = self.tape.lines.iter().find_map(|line| match line {
            Line::Note { what, detail, .. } if what == "cbo" => Some((
                detail["username"].as_str()?.to_owned(),
                detail["lines"].as_array().cloned(),
            )),
            _ => None,
        }) else {
            return;
        };
        let path = bot.paths.cbo_file(&username);
        let done = match lines {
            Some(lines) => {
                let text: String = lines
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|l| format!("{l}\n"))
                    .collect();
                path.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&path, text))
            }
            // The recorded account had none.
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        if let Err(e) = done {
            self.fail(format!("couldn't write {}: {e}", path.display()));
        }
    }

    /// The bot's server-list fetch (HTTP, which the tape doesn't see) answered from the tape's
    /// `servers` notes, in order, the last again once they run out: the list held when the
    /// recording opened, then each one fetched while it recorded. With none on the tape it fails,
    /// so the engine reads the game's own list (`serialCmd.servers`, which is on the tape). A
    /// replay never fetches.
    fn server_lists(
        &self,
    ) -> impl Fn() -> Result<Vec<crate::models::Server>, String> + Send + Sync + 'static {
        let lists: Vec<Result<Vec<crate::models::Server>, String>> = self
            .tape
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::Note { what, detail, .. } if what == "servers" => {
                    Some(match detail.get("servers") {
                        Some(list) => {
                            serde_json::from_value(list.clone()).map_err(|e| e.to_string())
                        }
                        None => Err(detail["error"].as_str().unwrap_or("failed").to_owned()),
                    })
                }
                _ => None,
            })
            .collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        move || {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match lists.get(i.min(lists.len().saturating_sub(1))) {
                Some(list) => list.clone(),
                None => Err("no server list on the tape".into()),
            }
        }
    }

    /// Waits for the script to end, at most `timeout`, then checks it reached the tape's end.
    /// Stops the script on a failure.
    pub fn wait(&self, bot: &Arc<Bot>, timeout: Duration) -> Result<ReplayReport, ReplayFailure> {
        let started = Instant::now();
        loop {
            if let Some(failure) = self.failure() {
                return Err(self.stop_with(bot, failure));
            }
            if !bot.scripts.is_running() {
                break;
            }
            if let Some(stuck) = self.stuck() {
                self.fail(stuck);
            } else if started.elapsed() > timeout {
                self.fail(format!("the script ran past the test's {timeout:?}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(failure) = self.failure() {
            return Err(self.failure_with_log(bot, failure));
        }
        let state = self.state.lock();
        if let Some(&next) = self.script_sends.get(state.next_send) {
            let message = format!(
                "the script ended ({:?}) before the tape: its send {} of {} never came\n  expected: {}",
                bot.scripts.status(),
                state.next_send + 1,
                self.script_sends.len(),
                render(&self.tape.lines[next]),
            );
            let message = self.context(&state, next, message);
            drop(state);
            return Err(self.failure_with_log(bot, message));
        }
        Ok(ReplayReport {
            sends: state.next_send,
            background_sends: state.background_sends,
            unchecked_sends: state.unchecked_sends,
            clock_time: self.now().since(state.started),
            missing_reads: state.missing_reads.clone(),
            status: bot.scripts.status(),
        })
    }

    /// The first failure, if the replay has failed.
    pub fn failure(&self) -> Option<String> {
        self.state.lock().failure.clone()
    }

    /// What `hostInfo` answered when it was recorded: its call's answer, else the recording's
    /// note.
    fn host_info(&self) -> Option<String> {
        self.tape.lines.iter().find_map(|line| match line {
            Line::Call {
                name,
                answer: Some(answer),
                ..
            } if name == "hostInfo" => Some(answer.clone()),
            Line::Note { what, detail, .. } if what == "hostInfo" && !detail.is_null() => {
                Some(detail.to_string())
            }
            _ => None,
        })
    }

    /// A message when the script is past the time it took on the tape to make its next send,
    /// and the stall's margin. That time isn't scaled: `ActionDelay` and the script's sleeps
    /// aren't.
    fn stuck(&self) -> Option<String> {
        let state = self.state.lock();
        if !state.script_began {
            return None;
        }
        let &next = self.script_sends.get(state.next_send)?;
        let (at, from) = state.anchor;
        let gap = line_t(&self.tape.lines[next]).saturating_sub(from);
        let due = at + Duration::from_millis(gap) + self.options.stall;
        if self.now() < due {
            return None;
        }
        let message = format!(
            "the script is stuck: its send {} of {} didn't come within {:?} of when it came on \
             the tape\n  expected: {}",
            state.next_send + 1,
            self.script_sends.len(),
            self.options.stall,
            render(&self.tape.lines[next]),
        );
        Some(self.context(&state, next, message))
    }

    fn stop_with(&self, bot: &Arc<Bot>, failure: String) -> ReplayFailure {
        crate::script::stop(bot);
        let until = Instant::now() + Duration::from_secs(5);
        while bot.scripts.is_running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.failure_with_log(bot, failure)
    }

    fn failure_with_log(&self, bot: &Bot, message: String) -> ReplayFailure {
        let log = bot.logs.script.text();
        let lines: Vec<&str> = log.lines().collect();
        let tail = &lines[lines.len().saturating_sub(20)..];
        let mut message = message;
        message.push_str("\nscript log (its end):\n");
        for line in tail {
            let _ = writeln!(message, "  {line}");
        }
        ReplayFailure { message }
    }

    /// Records the replay's first failure; every call fails from then on.
    fn fail(&self, message: String) {
        let mut state = self.state.lock();
        self.mark_failed(&mut state, message);
    }

    /// Records `message` as the failure (the first wins) and wakes the replay's thread to end.
    fn mark_failed(&self, state: &mut State, message: String) {
        state.failure.get_or_insert(message);
        self.moved_on();
    }

    /// The position moved, or the replay failed: the replay's thread looks again.
    fn moved_on(&self) {
        self.moved.fetch_add(1, Ordering::AcqRel);
        if let Some(control) = self.control.lock().as_ref() {
            control.notify();
        }
    }

    /// Now, on the bot's clock (zero before [`ReplayHost::attach`]).
    fn now(&self) -> ClockTime {
        self.control
            .lock()
            .as_ref()
            .map_or_else(ClockTime::default, |c| c.now())
    }

    /// When the line recorded at `t` comes in this replay.
    fn paced(&self, state: &State, t: u64) -> ClockTime {
        let (at, from) = state.anchor;
        let gap = t.saturating_sub(from) as f64 * self.options.delay_scale.max(0.0);
        at + Duration::from_secs_f64(gap / 1000.0)
    }

    /// When the next line comes: `None` at the position's stop (the script's next send) or the
    /// tape's end, unless an early `acceptQuest` reply is still pending.
    fn next_due(&self) -> Option<ClockTime> {
        let state = self.state.lock();
        let next_pos = (state.pos < state.limit)
            .then(|| self.paced(&state, line_t(&self.tape.lines[state.pos])));
        let next_early = state
            .early_replies
            .iter()
            .map(|&(_, t)| self.paced(&state, t))
            .min();
        match (next_pos, next_early) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Moves the position up to `to`, returning the lines to deliver.
    fn pass(&self, state: &mut State, to: usize) -> Vec<Line> {
        let from = state.pos.min(to);
        state.pos = state.pos.max(to);
        self.tape.lines[from..to]
            .iter()
            .enumerate()
            .filter_map(|(offset, l)| {
                let idx = from + offset;
                if state.delivered_early.remove(&idx) {
                    return None;
                }
                matches!(
                    l,
                    Line::Event { .. } | Line::Sent { .. } | Line::Received { .. }
                )
                .then(|| l.clone())
            })
            .collect()
    }

    /// Walks the position at the recorded pace up to where it stops, delivering what it passes.
    /// False once there is nothing more to walk: the replay failed or passed the tape's end.
    fn walk(&self, bot: &Arc<Bot>) -> bool {
        let _order = self.delivering.lock();
        let lines = {
            let mut state = self.state.lock();
            if state.failure.is_some() || state.pos >= self.tape.lines.len() {
                return false;
            }
            let now = self.now();
            let mut to = state.pos;
            while to < state.limit && self.paced(&state, line_t(&self.tape.lines[to])) <= now {
                to += 1;
            }
            let mut lines = self.pass(&mut state, to);
            let mut remaining = Vec::new();
            for (idx, t) in std::mem::take(&mut state.early_replies) {
                if idx < state.pos {
                    continue;
                }
                if self.paced(&state, t) <= now {
                    if state.delivered_early.insert(idx) {
                        lines.push(self.tape.lines[idx].clone());
                    }
                } else {
                    remaining.push((idx, t));
                }
            }
            state.early_replies = remaining;
            lines
        };
        self.deliver(bot, &lines);
        true
    }

    /// Older tapes recorded before `quests::accept` waited for the server's `cmd: "acceptQuest"`
    /// reply have that reply after the script's next send (`state.limit`). Schedule it (and any
    /// matching outgoing `acceptQuest` packet that also sits past `state.limit`) at its recorded
    /// timestamp so waiting for the reply doesn't starve behind `state.limit` or reorder `Sent`
    /// after `Received`. Returns whether anything was scheduled.
    fn schedule_early_accept_reply(
        &self,
        state: &mut State,
        send_idx: usize,
        args: &[Value],
    ) -> bool {
        if args.first().and_then(Value::as_str) != Some("world.acceptQuest") {
            return false;
        }
        let Some(quest_id) = crate::api::packets::num(args.get(1)) else {
            return false;
        };
        let send_t = line_t(&self.tape.lines[send_idx]);
        let limit = state.limit.min(self.tape.lines.len());
        let search_start = (send_idx + 1).min(limit);
        if self.tape.lines[search_start..limit]
            .iter()
            .any(|l| is_accept_reply(l, quest_id, self.socket))
        {
            return false;
        }
        let mut seen_sent = self.tape.lines[search_start..limit]
            .iter()
            .any(|l| is_accept_sent(l, quest_id, self.socket));
        let mut early_sent: Option<(usize, u64)> = None;
        for (offset, line) in self.tape.lines[limit..].iter().enumerate() {
            let t = line_t(line);
            if t.saturating_sub(send_t) > 10_000 {
                break;
            }
            // Don't cross another accept/abandon for this quest or a session boundary.
            if is_accept_boundary(line, quest_id, self.socket) {
                break;
            }
            if is_accept_sent(line, quest_id, self.socket) {
                if seen_sent {
                    // A second outgoing accept (e.g. `bReaccept` or raw packet): stop here so
                    // this attempt cannot steal its reply.
                    break;
                }
                seen_sent = true;
                early_sent = Some((limit + offset, t));
                continue;
            }
            if is_accept_reply(line, quest_id, self.socket) {
                let mut scheduled = false;
                if let Some((sent_idx, sent_t)) = early_sent
                    && !state.delivered_early.contains(&sent_idx)
                    && !state.early_replies.iter().any(|&(i, _)| i == sent_idx)
                {
                    state.early_replies.push((sent_idx, sent_t));
                    scheduled = true;
                }
                let idx = limit + offset;
                if !state.delivered_early.contains(&idx)
                    && !state.early_replies.iter().any(|&(i, _)| i == idx)
                {
                    state.early_replies.push((idx, t));
                    scheduled = true;
                }
                return scheduled;
            }
        }
        false
    }

    fn deliver(&self, bot: &Arc<Bot>, lines: &[Line]) {
        for line in lines {
            match line {
                Line::Event { name, args, .. } => bot.on_flash_call(name, args.clone()),
                Line::Sent { socket, text, .. } => {
                    bot.on_socket(*socket, Direction::Sent, &nul_ended(text));
                }
                Line::Received { socket, text, .. } => {
                    bot.on_socket(*socket, Direction::Received, &nul_ended(text));
                }
                Line::Call { .. } | Line::Note { .. } => {}
            }
        }
    }

    /// A read's (or noise's) answer: the latest recorded at or before the position, else the
    /// first after it.
    fn read(&self, name: &str, args: &[Value]) -> Result<String, HostError> {
        let key = key(name, args);
        let script = std::thread::current().name() == Some(self.options.script_thread.as_str());
        let mut state = self.state.lock();
        let at = state.pos;
        let Some(lines) = self.answers.get(&key) else {
            drop(state);
            if name == "hostInfo"
                && let Some(info) = self.host_info()
            {
                return Ok(info);
            }
            if name == "getMany"
                && let Some(answer) = self.derived_many(args, at)
            {
                return Ok(answer);
            }
            return self.missing(name, args, key);
        };
        if script && let Some(i) = self.own_answer(&mut state, &key, lines) {
            return answer_of(&self.tape.lines[i]);
        }
        drop(state);
        answer_of(&self.tape.lines[latest(lines, at)])
    }

    /// A `getMany` the tape never made, answered from the reads it did make: each path from the
    /// recorded `getGameObject` of that path or of an object holding it (the deepest one), by the
    /// reads' rule at position `at`. So the engine can batch reads an older tape made one by one
    /// (the skill timer's whole `dataLeaf`). `None` when any path has no such read.
    fn derived_many(&self, args: &[Value], at: usize) -> Option<String> {
        let Some(Value::Object(paths)) = args.first() else {
            return None;
        };
        let mut out = serde_json::Map::new();
        for (name, path) in paths {
            out.insert(name.clone(), self.derived_path(path.as_str()?, at)?);
        }
        Some(Value::Object(out).to_string())
    }

    /// `path`'s value from the recorded read of it or of an object holding it (via `getGameObject`
    /// or `getMany`). A field the object doesn't have, or a holder that wasn't an object then, is
    /// `null`, as `getMany` answers.
    fn derived_path(&self, path: &str, at: usize) -> Option<Value> {
        let parts: Vec<&str> = path.split('.').collect();
        if let Some(value) = (1..=parts.len()).rev().find_map(|n| {
            let holder = parts[..n].join(".");
            let mut value = self.recorded_holder(&holder, at)?;
            for part in &parts[n..] {
                value = value.get(part).cloned().unwrap_or(Value::Null);
            }
            Some(value)
        }) {
            return Some(value);
        }
        self.derived_compat_path(path, at)
    }

    /// The latest recorded value of `holder` at position `at`, from `getGameObject` or `getMany`.
    fn recorded_holder(&self, holder: &str, at: usize) -> Option<Value> {
        let from_obj = self
            .answers
            .get(&key("getGameObject", &[Value::from(holder)]))
            .map(|lines| latest(lines, at));
        let from_many = self.many_paths.get(holder).map(|entries| {
            let before = entries.partition_point(|&(_, i)| i < at);
            &entries[before.saturating_sub(1)]
        });
        let read_obj = |idx: usize| -> Option<Value> {
            let answer = answer_of(&self.tape.lines[idx]).ok()?;
            serde_json::from_str::<Value>(&answer).ok()
        };
        let read_many = |(field, idx): &(String, usize)| -> Option<Value> {
            let answer = answer_of(&self.tape.lines[*idx]).ok()?;
            let obj = serde_json::from_str::<Value>(&answer).ok()?;
            Some(obj.get(field).cloned().unwrap_or(Value::Null))
        };
        match (from_obj, from_many) {
            (Some(obj_idx), Some(many_entry)) => {
                if closer_to(obj_idx, many_entry.1, at) {
                    read_obj(obj_idx).or_else(|| read_many(many_entry))
                } else {
                    read_many(many_entry).or_else(|| read_obj(obj_idx))
                }
            }
            (Some(obj_idx), None) => read_obj(obj_idx),
            (None, Some(many_entry)) => read_many(many_entry),
            (None, None) => None,
        }
    }

    /// Compatibility fallbacks for paths folded into `getMany` after older tapes were recorded
    /// (e.g. Butler's `targetHp` and `class`).
    fn derived_compat_path(&self, path: &str, at: usize) -> Option<Value> {
        if let Some(field) = path
            .strip_prefix("world.myAvatar.target.dataLeaf.")
            .or_else(|| path.strip_prefix("world.myAvatar.target.objData."))
            .or_else(|| path.strip_prefix("world.myAvatar.target."))
            && !field.contains('.')
        {
            let target_idx = self
                .answers
                .get(&key("getTargetMonster", &[]))
                .map(|lines| latest(lines, at));
            let snap_idx = self
                .answers
                .get(&key("snapshot", &[Value::Bool(true)]))
                .map(|lines| latest(lines, at));
            let from_target = |idx: usize| -> Option<Value> {
                let answer = answer_of(&self.tape.lines[idx]).ok()?;
                let val = serde_json::from_str::<Value>(&answer).ok()?;
                Some(val.get(field).cloned().unwrap_or(Value::Null))
            };
            let from_snap = |idx: usize| -> Option<Value> {
                let answer = answer_of(&self.tape.lines[idx]).ok()?;
                let val = serde_json::from_str::<Value>(&answer).ok()?;
                Some(
                    val.get("target")
                        .and_then(|t| t.get(field))
                        .cloned()
                        .unwrap_or(Value::Null),
                )
            };
            let resolved = match (target_idx, snap_idx) {
                (Some(t), Some(s)) => {
                    if closer_to(t, s, at) {
                        from_target(t).or_else(|| from_snap(s))
                    } else {
                        from_snap(s).or_else(|| from_target(t))
                    }
                }
                (Some(t), None) => from_target(t),
                (None, Some(s)) => from_snap(s),
                (None, None) => None,
            };
            if resolved.is_some() {
                return resolved;
            }
            if path == "world.myAvatar.target.dataLeaf.intHP" && self.has_butler_many() {
                return Some(Value::Null);
            }
        }
        if path == "world.myAvatar.objData.strClassName" {
            let class_filter = serde_json::json!({ "bEquip": true, "sType": "Class" });
            if let Some(lines) = self.answers.get(&key(
                "selectArrayObjectsWhere",
                &[Value::from("world.myAvatar.items"), class_filter],
            )) && let Ok(answer) = answer_of(&self.tape.lines[latest(lines, at)])
                && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&answer)
            {
                return Some(
                    items
                        .first()
                        .and_then(|item| item.get("sName"))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
            }
            if self.has_butler_many() {
                return Some(Value::Null);
            }
        }
        None
    }

    /// Whether the tape recorded Butler's `getMany` broadcast (e.g. an older 8-key tape).
    fn has_butler_many(&self) -> bool {
        self.many_paths.contains_key("world.strMapName")
            && self.many_paths.contains_key("uoPref.bGoto")
    }

    /// The script's answer from its own reads in the current segment: between two of its sends
    /// the script is deterministic, so its reads are answered in the order it made them on the
    /// tape (a read just after a send sees what the send changed at once, such as the bank window
    /// `world.toggleBank` opens), then the last of them again. `None` when it made none there.
    fn own_answer(&self, state: &mut State, key: &str, lines: &[usize]) -> Option<usize> {
        let from = lines.partition_point(|&i| i < state.segment);
        let own: Vec<usize> = lines[from..]
            .iter()
            .copied()
            .take_while(|&i| i < state.limit)
            .filter(|&i| {
                matches!(&self.tape.lines[i], Line::Call { thread: Some(t), .. }
                    if *t == self.options.script_thread)
            })
            .collect();
        let consumed = state.consumed.entry(key.to_owned()).or_default();
        let i = *own.get(*consumed).or(own.last())?;
        *consumed = (*consumed + 1).min(own.len());
        Some(i)
    }

    fn missing(&self, name: &str, args: &[Value], key: String) -> Result<String, HostError> {
        if Self::kind_of(&self.options, name, args) == Kind::Noise {
            return Ok(String::new());
        }
        let mut state = self.state.lock();
        if self.options.strict {
            let message = format!(
                "a read the tape never answered: {}",
                render_call(None, name, args)
            );
            let pos = state.pos;
            let message = self.context(&state, pos, message);
            self.mark_failed(&mut state, message);
            return Err(HostError::Closed);
        }
        if !state.missing_reads.contains(&key) {
            state.missing_reads.push(key);
        }
        Ok("null".into())
    }

    /// A send: checked against the next one recorded from its thread.
    fn send(&self, name: &str, args: &[Value]) -> Result<String, HostError> {
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        if self.options.unchecked_threads.contains(&thread) {
            return self.unchecked_send(&thread, name, args);
        }
        let _order = self.delivering.lock();
        let mut state = self.state.lock();
        if thread != self.options.script_thread {
            let next = state.thread_next.get(&thread).copied().unwrap_or(0);
            let expected = self.thread_sends.get(&thread).and_then(|s| s.get(next));
            return match expected {
                Some(&i) if same_send(&self.tape.lines[i], name, args) => {
                    state.thread_next.insert(thread, next + 1);
                    state.background_sends += 1;
                    let scheduled = name == "callGameFunction"
                        && i < state.limit
                        && self.schedule_early_accept_reply(&mut state, i, args);
                    drop(state);
                    if scheduled {
                        self.moved_on();
                    }
                    answer_of(&self.tape.lines[i])
                }
                expected => {
                    let message =
                        mismatch(&thread, expected.map(|&i| &self.tape.lines[i]), name, args);
                    let pos = state.pos;
                    let message = self.context(&state, pos, message);
                    self.mark_failed(&mut state, message);
                    Err(HostError::Closed)
                }
            };
        }
        let expected = self.script_sends.get(state.next_send).copied();
        match expected {
            Some(i) if same_send(&self.tape.lines[i], name, args) => {
                // What came before the send on the tape reaches the bot first.
                let lines = self.pass(&mut state, i);
                state.pos = i + 1;
                state.next_send += 1;
                state.segment = i + 1;
                state.consumed.clear();
                state.limit = self
                    .script_sends
                    .get(state.next_send)
                    .copied()
                    .unwrap_or(self.tape.lines.len());
                state.anchor = (self.now(), line_t(&self.tape.lines[i]));
                if name == "callGameFunction" {
                    self.schedule_early_accept_reply(&mut state, i, args);
                }
                drop(state);
                self.moved_on();
                if let Some(bot) = self.bot.lock().upgrade() {
                    self.deliver(&bot, &lines);
                }
                answer_of(&self.tape.lines[i])
            }
            expected => {
                let at = expected.unwrap_or(self.tape.lines.len());
                let mut message =
                    mismatch(&thread, expected.map(|i| &self.tape.lines[i]), name, args);
                let _ = write!(
                    message,
                    "\n  (the script's send {} of {})",
                    state.next_send + 1,
                    self.script_sends.len()
                );
                let message = self.context(&state, at, message);
                self.mark_failed(&mut state, message);
                Err(HostError::Closed)
            }
        }
    }

    /// A send from an unchecked thread: the answer recorded for the same call, else the last one
    /// recorded for the callback from that thread, else nothing.
    fn unchecked_send(
        &self,
        thread: &str,
        name: &str,
        args: &[Value],
    ) -> Result<String, HostError> {
        let at = {
            let mut state = self.state.lock();
            state.unchecked_sends += 1;
            state.pos
        };
        if let Some(lines) = self.answers.get(&key(name, args)) {
            return answer_of(&self.tape.lines[latest(lines, at)]);
        }
        match self.unchecked.get(&(thread.to_owned(), name.to_owned())) {
            Some(lines) => answer_of(&self.tape.lines[latest(lines, at)]),
            None => Ok(String::new()),
        }
    }

    /// `message`, with where on the tape it happened and the ten lines before it.
    fn context(&self, state: &State, at: usize, message: String) -> String {
        let mut out = format!(
            "replay failed at tape line {} of {} (position {}):\n{message}\nthe tape before it:\n",
            at,
            self.tape.lines.len(),
            state.pos
        );
        let from = at.saturating_sub(10);
        for line in &self.tape.lines[from..at.min(self.tape.lines.len())] {
            let _ = writeln!(out, "  {}", render(line));
        }
        out
    }
}

impl FlashHost for ReplayHost {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        {
            let mut state = self.state.lock();
            if state.failure.is_some() {
                return Err(HostError::Closed);
            }
            if !state.script_began
                && std::thread::current().name() == Some(self.options.script_thread.as_str())
            {
                state.script_began = true;
                state.anchor = (self.now(), self.first_script_t);
            }
        }
        let args: Vec<Value> = args.iter().map(super::recorder::arg_json).collect();
        match Self::kind_of(&self.options, name, &args) {
            Kind::Read | Kind::Noise => self.read(name, &args),
            Kind::Send => self.send(name, &args),
        }
    }

    fn player_packets(&self) -> bool {
        self.socket
    }
}

/// A call's key among the recorded answers: its name and arguments, JSON text in them by
/// content ([`canonical`]).
fn key(name: &str, args: &[Value]) -> String {
    format!("{name}{}", Value::from(canonical(args)))
}

/// `args` with each `Value::Object` argument and each argument that is JSON text (an item handed
/// to `inventoryHasSpaceFor`) written again in one key order. The app is built with `serde_json`'s
/// `preserve_order` (Ruffle's dependencies turn it on) and the engine's tests without, so the
/// engine writes the same object with its keys in another order in each.
fn canonical(args: &[Value]) -> Vec<Value> {
    args.iter()
        .map(|arg| match arg {
            Value::String(text) if text.trim_start().starts_with(['{', '[']) => {
                match serde_json::from_str::<Value>(text) {
                    Ok(parsed) => Value::String(sorted(&parsed).to_string()),
                    Err(_) => arg.clone(),
                }
            }
            other => sorted(other),
        })
        .collect()
}

/// `value` with every object's keys in sorted order, whatever `serde_json` keeps.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted(&map[k])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn line_t(line: &Line) -> u64 {
    match line {
        Line::Call { t, .. }
        | Line::Event { t, .. }
        | Line::Sent { t, .. }
        | Line::Received { t, .. }
        | Line::Note { t, .. } => *t,
    }
}

/// Whether `line` is a quest-accept boundary (`world.acceptQuest` / `world.abandonQuest` for
/// `quest_id`, or a session logout / login).
fn is_accept_boundary(line: &Line, quest_id: i64, socket: bool) -> bool {
    match line {
        Line::Call { name, args, .. } if name == "callGameFunction" => {
            matches!(
                args.first().and_then(Value::as_str),
                Some("world.acceptQuest" | "world.abandonQuest")
            ) && args.get(1).and_then(|v| crate::api::packets::num(Some(v))) == Some(quest_id)
        }
        Line::Sent { text, .. } if socket => is_logout_packet(text),
        Line::Event { name, args, .. } if !socket && name == "packet" => args
            .first()
            .and_then(Value::as_str)
            .is_some_and(is_logout_packet),
        Line::Received { text, .. } if socket => text.starts_with("%xt%loginResponse%"),
        Line::Event { name, args, .. } if !socket && name == "pext" => args
            .first()
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("\"loginResponse\"")),
        _ => false,
    }
}

fn is_logout_packet(text: &str) -> bool {
    let mut parts = text.split('%').filter(|p| !p.is_empty());
    matches!(
        (parts.nth(2), parts.nth(1)),
        (Some("cmd"), Some("logout")) | (Some("eLO" | "eLO2" | "eSL" | "eSL2"), _)
    )
}

/// Whether `line` is an outgoing `%xt%zm%acceptQuest%...%<quest_id>%` packet on the active
/// channel (`Line::Sent` for socket tapes, `Event("packet")` otherwise).
fn is_accept_sent(line: &Line, quest_id: i64, socket: bool) -> bool {
    let text = match line {
        Line::Sent { text, .. } if socket => text.as_str(),
        Line::Event { name, args, .. } if !socket && name == "packet" => {
            args.first().and_then(Value::as_str).unwrap_or_default()
        }
        _ => return false,
    };
    let mut parts = text.split('%').filter(|p| !p.is_empty());
    parts.nth(2) == Some("acceptQuest")
        && parts.nth(1).and_then(|s| s.parse::<i64>().ok()) == Some(quest_id)
}

/// Whether `line` is a server `cmd: "acceptQuest"` reply for `quest_id` on the active channel
/// (`Line::Received` for socket tapes, `Event("pext")` otherwise).
fn is_accept_reply(line: &Line, quest_id: i64, socket: bool) -> bool {
    let data = match line {
        Line::Received { text, .. } if socket => serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v.pointer("/b/o").cloned()),
        Line::Event { name, args, .. } if !socket && name == "pext" => args
            .first()
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.pointer("/params/dataObj").cloned()),
        _ => None,
    };
    let Some(data) = data else {
        return false;
    };
    data.get("cmd").and_then(Value::as_str) == Some("acceptQuest")
        && crate::api::packets::num(data.get("QuestID")) == Some(quest_id)
}

/// A read's line for position `at`: the latest of `lines` (not empty) at or before it, else the
/// first after it.
fn latest(lines: &[usize], at: usize) -> usize {
    let before = lines.partition_point(|&i| i < at);
    lines[before.saturating_sub(1)]
}

/// Whether line `a` is preferred over line `b` at position `at` (same rule as [`latest`]).
fn closer_to(a: usize, b: usize, at: usize) -> bool {
    match (a < at, b < at) {
        (true, true) => a >= b,
        (true, false) => true,
        (false, true) => false,
        (false, false) => a <= b,
    }
}

fn answer_of(line: &Line) -> Result<String, HostError> {
    match line {
        Line::Call {
            answer: Some(answer),
            ..
        } => Ok(answer.clone()),
        // It failed when it was recorded.
        Line::Call { .. } => Err(HostError::Timeout),
        _ => Ok(String::new()),
    }
}

/// Whether `name(args)` is the send recorded on `line`. A redacted argument (a secret, a login
/// message, chat) matches anything.
fn same_send(line: &Line, name: &str, args: &[Value]) -> bool {
    let Line::Call {
        name: recorded,
        args: recorded_args,
        ..
    } = line
    else {
        return false;
    };
    recorded == name
        && recorded_args.len() == args.len()
        && canonical(recorded_args)
            .iter()
            .zip(canonical(args))
            .all(|(want, have)| *want == have || is_redacted(want))
}

/// A value redaction replaced: it matches anything in its place.
fn is_redacted(value: &Value) -> bool {
    use super::redact::{REDACTED, REDACTED_CHAT, REDACTED_LOGIN};
    value
        .as_str()
        .is_some_and(|v| [REDACTED, REDACTED_CHAT, REDACTED_LOGIN].contains(&v))
}

fn mismatch(thread: &str, expected: Option<&Line>, name: &str, args: &[Value]) -> String {
    let expected = expected.map_or_else(|| "nothing: the tape has no more".into(), render);
    format!(
        "a send that doesn't match the tape's\n  expected: {expected}\n  actual:   {}",
        render_call(Some(thread), name, args)
    )
}

fn render_call(thread: Option<&str>, name: &str, args: &[Value]) -> String {
    let args: Vec<String> = args.iter().map(show).collect();
    match thread {
        Some(thread) => format!("[{thread}] {name}({})", args.join(", ")),
        None => format!("{name}({})", args.join(", ")),
    }
}

/// An argument as a script would write it: whole numbers without `.0` (Flash's numbers are
/// doubles, so the tape has `4777.0`).
fn show(arg: &Value) -> String {
    match arg.as_f64() {
        Some(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", n as i64),
        _ => arg.to_string(),
    }
}

/// A tape line on one line, for failure messages.
fn render(line: &Line) -> String {
    let cut = |s: &str| -> String {
        let mut chars = s.chars();
        let head: String = chars.by_ref().take(160).collect();
        if chars.next().is_some() {
            format!("{head}…")
        } else {
            head
        }
    };
    match line {
        Line::Call {
            n,
            t,
            thread,
            name,
            args,
            answer,
            error,
            ..
        } => {
            let call = render_call(Some(thread.as_deref().unwrap_or("?")), name, args);
            let answer = answer.as_deref().map_or_else(
                || format!("failed: {}", error.as_deref().unwrap_or_default()),
                cut,
            );
            format!("#{n} {t}ms call {} -> {answer}", cut(&call))
        }
        Line::Event { n, t, name, args } => {
            format!(
                "#{n} {t}ms event {name} {}",
                cut(&Value::from(args.clone()).to_string())
            )
        }
        Line::Sent { n, t, text, .. } => format!("#{n} {t}ms out {}", cut(text)),
        Line::Received { n, t, text, .. } => format!("#{n} {t}ms in {}", cut(text)),
        Line::Note { n, t, what, .. } => format!("#{n} {t}ms note {what}"),
    }
}

fn nul_ended(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A whole tape of reads only: `(path, answer)` at lines 0, 1, ...
    fn reads(reads: &[(&str, &str)]) -> Tape {
        let lines = reads
            .iter()
            .enumerate()
            .map(|(n, (path, answer))| Line::Call {
                n: n as u64,
                t: n as u64,
                thread: Some("Script Thread".into()),
                name: "getGameObject".into(),
                args: vec![json!(path)],
                answer: Some((*answer).into()),
                error: None,
                run_ms: None,
            })
            .collect::<Vec<_>>();
        Tape {
            header: super::super::Header {
                format: super::super::FORMAT,
                turu: String::new(),
                started_unix_ms: 0,
                from_world: true,
                options: Value::Null,
                scrubbed: true,
            },
            end: Some(super::super::End {
                t: lines.len() as u64,
                lines: lines.len() as u64,
                dropped: 0,
                unanswered: Vec::new(),
            }),
            lines,
            missing: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn a_get_many_the_tape_never_made_is_answered_from_its_reads() {
        let tape = reads(&[
            (
                "world.myAvatar.dataLeaf",
                r#"{"intHP":800,"intHPMax":1000}"#,
            ),
            ("world.strFrame", r#""Enter""#),
            (
                "world.myAvatar.dataLeaf",
                r#"{"intHP":500,"intHPMax":1000}"#,
            ),
        ]);
        let host = ReplayHost::new(tape, ReplayOptions::default()).unwrap();
        let many = |paths: Value, at: usize| {
            host.derived_many(&[paths], at)
                .map(|a| serde_json::from_str::<Value>(&a).unwrap())
        };
        let vitals = json!({
            "hp": "world.myAvatar.dataLeaf.intHP",
            "mp": "world.myAvatar.dataLeaf.intMP",
            "cell": "world.strFrame",
        });
        // The latest read at or before the position; a field the object lacks is null.
        assert_eq!(
            many(vitals.clone(), 1),
            Some(json!({ "hp": 800, "mp": null, "cell": "Enter" }))
        );
        assert_eq!(many(vitals, 3).unwrap()["hp"], json!(500));
        // A path no read covers: not derived, so strict mode refuses the call.
        let rank = json!({ "rank": "world.myAvatar.objData.iRank", "cell": "world.strFrame" });
        assert_eq!(many(rank.clone(), 3), None);
        assert!(host.read("getMany", &[rank]).is_err());
        assert!(
            host.failure()
                .unwrap()
                .contains("a read the tape never answered")
        );
    }

    #[test]
    fn an_expanded_butler_get_many_replays_on_an_older_eight_key_tape() {
        let call = |n: u64, name: &str, args: Vec<Value>, answer: &str| Line::Call {
            n,
            t: n,
            thread: Some("Butler".into()),
            name: name.into(),
            args,
            answer: Some(answer.into()),
            error: None,
            run_ms: None,
        };
        let lines = vec![
            call(
                0,
                "getMany",
                vec![json!({
                    "map": "world.strMapName",
                    "loading": "world.mapLoadInProgress",
                    "screen": "mcConnDetail.stage.frameRate",
                    "title": "ui.mcInterface.areaList.title.t1.text",
                    "cell": "world.strFrame",
                    "pad": "world.strPad",
                    "server": "objServerInfo.sName",
                    "goto": "uoPref.bGoto",
                })],
                r#"{"map":"battleon","loading":false,"screen":null,"title":"Area: battleon-1","cell":"Enter","pad":"Spawn","server":"Twilly","goto":true}"#,
            ),
            call(1, "getTargetMonster", vec![], r#"{"intHP":450}"#),
            call(
                2,
                "selectArrayObjectsWhere",
                vec![
                    json!("world.myAvatar.items"),
                    json!({"bEquip": true, "sType": "Class"}),
                ],
                r#"[{"sName":"Void Highlord"}]"#,
            ),
        ];
        let tape = Tape {
            header: super::super::Header {
                format: super::super::FORMAT,
                turu: String::new(),
                started_unix_ms: 0,
                from_world: true,
                options: Value::Null,
                scrubbed: true,
            },
            end: Some(super::super::End {
                t: lines.len() as u64,
                lines: lines.len() as u64,
                dropped: 0,
                unanswered: Vec::new(),
            }),
            lines,
            missing: Vec::new(),
            truncated: false,
        };
        let host = ReplayHost::new(tape, ReplayOptions::default()).unwrap();
        let ten_keys = json!({
            "map": "world.strMapName",
            "loading": "world.mapLoadInProgress",
            "screen": "mcConnDetail.stage.frameRate",
            "title": "ui.mcInterface.areaList.title.t1.text",
            "cell": "world.strFrame",
            "pad": "world.strPad",
            "server": "objServerInfo.sName",
            "goto": "uoPref.bGoto",
            "class": "world.myAvatar.objData.strClassName",
            "targetHp": "world.myAvatar.target.dataLeaf.intHP",
        });
        let raw = host.read("getMany", &[ten_keys]).unwrap();
        let got: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(got["map"], json!("battleon"));
        assert_eq!(got["class"], json!("Void Highlord"));
        assert_eq!(got["targetHp"], json!(450));
    }

    #[test]
    fn reads_sends_and_noise() {
        assert_eq!(
            kind("getGameObject", &[json!("world.strMapName")]),
            Kind::Read
        );
        assert_eq!(kind("setLever", &[json!("x"), json!(true)]), Kind::Noise);
        assert_eq!(kind("buyItemByID", &[json!(1)]), Kind::Send);
        assert_eq!(
            kind(
                "callGameFunction",
                &[json!("world.isQuestInProgress"), json!(1)]
            ),
            Kind::Read
        );
        assert_eq!(
            kind(
                "callGameFunction0",
                &[json!("world.myAvatar.pMC.artLoaded")]
            ),
            Kind::Read
        );
        assert_eq!(
            kind("callGameFunction", &[json!("world.getMapItem"), json!(1)]),
            Kind::Send
        );
        assert_eq!(
            kind("callGameFunction", &[json!("world.island"), json!(1)]),
            Kind::Send,
            "`is` must start a word"
        );
        // An unknown callback is a send: it fails loudly if it was a getter.
        assert_eq!(kind("somethingNew", &[]), Kind::Send);
    }

    #[test]
    fn json_text_arguments_match_in_any_key_order() {
        let a = [
            json!(r#"{"ItemID":1,"sName":"Gear","x":{"b":1,"a":2}}"#),
            json!(1),
        ];
        let b = [
            json!(r#"{"x":{"a":2,"b":1},"sName":"Gear","ItemID":1}"#),
            json!(1),
        ];
        assert_eq!(
            key("inventoryHasSpaceFor", &a),
            key("inventoryHasSpaceFor", &b)
        );
        let c = [
            json!(r#"{"ItemID":2,"sName":"Gear","x":{"b":1,"a":2}}"#),
            json!(1),
        ];
        assert_ne!(
            key("inventoryHasSpaceFor", &a),
            key("inventoryHasSpaceFor", &c)
        );
        // Text that only looks like JSON stays as it is.
        assert_eq!(canonical(&[json!("{not json")]), [json!("{not json")]);
    }

    #[test]
    fn labels_name_game_functions_and_packet_commands() {
        assert_eq!(
            label("callGameFunction0", &[json!("world.rest")]),
            "world.rest"
        );
        assert_eq!(
            label(
                "sendClientPacket",
                &[json!("%xt%zm%restRequest%1%%"), json!("str")]
            ),
            "packet:restRequest"
        );
        assert_eq!(
            label(
                "callGameFunction",
                &[
                    json!("sfc.sendString"),
                    json!("%xt%zm%moveToCell%1%Enter%Spawn%")
                ]
            ),
            "packet:moveToCell"
        );
        assert_eq!(label("walkTo", &[json!(1), json!(2)]), "walkTo");
    }

    #[test]
    fn early_accept_lookahead_orders_sent_before_reply_filters_channel_and_stops_at_boundaries() {
        let send_accept = |n: u64, t: u64, id: i64| Line::Call {
            n,
            t,
            thread: Some("Script Thread".into()),
            name: "callGameFunction".into(),
            args: vec![json!("world.acceptQuest"), json!(id)],
            answer: Some("null".into()),
            error: None,
            run_ms: Some(0.0),
        };
        let next_send = |n: u64, t: u64| Line::Call {
            n,
            t,
            thread: Some("Script Thread".into()),
            name: "callGameFunction".into(),
            args: vec![json!("world.setSpawnPoint"), json!("r2"), json!("Left")],
            answer: Some("null".into()),
            error: None,
            run_ms: Some(0.0),
        };
        let pext_reply = |n: u64, t: u64, id: i64| {
            Line::Event {
            n,
            t,
            name: "pext".into(),
            args: vec![Value::String(
                json!({"params": {"type": "json", "dataObj": {"cmd": "acceptQuest", "QuestID": id, "bSuccess": 1}}})
                    .to_string(),
            )],
        }
        };
        let sock_sent = |n: u64, t: u64, id: i64| Line::Sent {
            n,
            t,
            socket: 1,
            text: format!("%xt%zm%acceptQuest%5%{id}%"),
        };
        let sock_reply = |n: u64, t: u64, id: i64| {
            Line::Received {
            n,
            t,
            socket: 1,
            text: json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "acceptQuest", "QuestID": id, "bSuccess": 1}}})
                .to_string(),
        }
        };
        let make_tape = |lines: Vec<Line>| Tape {
            header: super::super::Header {
                format: super::super::FORMAT,
                turu: String::new(),
                started_unix_ms: 0,
                from_world: true,
                options: Value::Null,
                scrubbed: true,
            },
            end: Some(super::super::End {
                t: 1000,
                lines: lines.len() as u64,
                dropped: 0,
                unanswered: Vec::new(),
            }),
            lines,
            missing: Vec::new(),
            truncated: false,
        };

        // 1. Socket tape: ignores `pext` lines and schedules `Sent` (idx 3) before `Received` (idx 4)
        // when both sit after `limit` (idx 2).
        let lines = vec![
            send_accept(0, 100, 4247),
            pext_reply(1, 105, 4247), // ignored on socket tape
            next_send(2, 110),        // limit = 2
            sock_sent(3, 115, 4247),
            sock_reply(4, 250, 4247),
        ];
        let host = ReplayHost::new(make_tape(lines), ReplayOptions::default()).unwrap();
        let mut state = host.state.lock();
        state.limit = 2;
        assert!(host.schedule_early_accept_reply(
            &mut state,
            0,
            &[json!("world.acceptQuest"), json!(4247)]
        ));
        assert_eq!(state.early_replies, vec![(3, 115), (4, 250)]);
        drop(state);

        // 2. Boundary: stops at `world.abandonQuest` and does not steal a later reply.
        let lines = vec![
            send_accept(0, 100, 4247),
            sock_sent(1, 105, 4247),
            next_send(2, 110),
            Line::Call {
                n: 3,
                t: 200,
                thread: Some("Script Thread".into()),
                name: "callGameFunction".into(),
                args: vec![json!("world.abandonQuest"), json!(4247)],
                answer: Some("null".into()),
                error: None,
                run_ms: Some(0.0),
            },
            sock_reply(4, 300, 4247),
        ];
        let host = ReplayHost::new(make_tape(lines), ReplayOptions::default()).unwrap();
        let mut state = host.state.lock();
        state.limit = 2;
        assert!(!host.schedule_early_accept_reply(
            &mut state,
            0,
            &[json!("world.acceptQuest"), json!(4247)]
        ));
        assert!(state.early_replies.is_empty());
    }
}
