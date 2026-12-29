//! Turu: Android's process tabs that a phone keeps killing while they do nothing. Android starts a
//! killed slot again (`START_STICKY`), and a phone's battery saver kills it again: an Infinix X6882
//! did that to a tab at the login screen every 10 minutes for a night, a crash report each time
//! (TURU-ANDROID-C). The hold after kills for memory (`memory_kills`) doesn't count those, as the
//! phone had memory to spare, and a held slot starts again anyway.
//!
//! So a slot keeps what it's doing in the data folder's `crash/doing-c<N>.log` ([`Doing`]), and its
//! kills at the login screen, with nothing running, are counted in `crash/idle-kills-c<N>.log` (a
//! kill's time a line, ms since 1970). After more than [`RESTARTS`] in [`WINDOW`] the slot is down
//! (a `down` line there): Android's own restart no longer starts the engine, however its process
//! ends next, until someone starts the tab, as opening Turu does. Nothing is lost. A tab in game,
//! busy, logging in or started to run something always comes back.
//!
//! The rules are here, apart from Android, so the host's tests run them.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// An idle slot comes back by itself after a kill at most this many times in [`WINDOW`].
pub const RESTARTS: usize = 3;
/// Longer than `memory_kills`' 30 minutes: four kills 10 minutes and 15 seconds apart take 31.
pub const WINDOW: Duration = Duration::from_secs(60 * 60);
/// A login at the start that hasn't got in game after this long isn't going to: the tab is idle.
const LOGIN_LIMIT: Duration = Duration::from_secs(5 * 60);

// `ApplicationExitInfo`'s reasons.
const REASON_SIGNALED: i32 = 2;
const REASON_EXCESSIVE_RESOURCE_USAGE: i32 = 9;
const REASON_OTHER: i32 = 13;
const REASON_FREEZER: i32 = 14;
const SIGKILL: i32 = 9;

/// What a slot is doing, as far as a kill's cost goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    /// It started at `since` (ms since 1970) with a login, and hasn't been in game yet.
    LoggingIn { since: u64 },
    /// It started with a login and a script or playlist to run, and hasn't been in game yet. The
    /// game may be out of reach for hours: a later start is what gets the run going again.
    ToRun,
    /// In game, or something runs or relogs (`turu::keep_awake`).
    Busy,
    /// At the login screen, with nothing running.
    Nothing,
}

impl Doing {
    /// What the slot does now, after `self`. `busy`: in game, or something runs.
    #[must_use]
    pub fn next(self, busy: bool) -> Self {
        match (self, busy) {
            (_, true) => Self::Busy,
            (Self::LoggingIn { .. } | Self::ToRun, false) => self,
            (Self::Busy | Self::Nothing, false) => Self::Nothing,
        }
    }

    fn to_text(self) -> String {
        match self {
            Self::LoggingIn { since } => format!("logging in {since}\n"),
            Self::ToRun => "to run\n".to_owned(),
            Self::Busy => "busy\n".to_owned(),
            Self::Nothing => "nothing\n".to_owned(),
        }
    }

    /// `None` for anything else, a line cut short too: then nobody knows what a kill cost.
    fn parse(text: &str) -> Option<Self> {
        match text.strip_suffix('\n')? {
            "to run" => Some(Self::ToRun),
            "busy" => Some(Self::Busy),
            "nothing" => Some(Self::Nothing),
            other => {
                let since = other.strip_prefix("logging in ")?.parse().ok()?;
                Some(Self::LoggingIn { since })
            }
        }
    }

    /// Whether a kill at `kill` (ms since 1970) ended nothing.
    fn idle_at(self, kill: u64) -> bool {
        match self {
            Self::LoggingIn { since } => kill.saturating_sub(since) > millis(LOGIN_LIMIT),
            Self::ToRun | Self::Busy => false,
            Self::Nothing => true,
        }
    }
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Whether a process's exit (Android's `ApplicationExitInfo` reason and status) was the phone's
/// doing: not a crash, nor a stop that Turu or the user asked for. Kills for memory are
/// `memory_kills`' to count.
#[must_use]
pub fn killed_by_phone(reason: i32, status: i32) -> bool {
    match reason {
        REASON_SIGNALED => status == SIGKILL,
        REASON_EXCESSIVE_RESOURCE_USAGE | REASON_OTHER | REASON_FREEZER => true,
        _ => false,
    }
}

fn kills_file(crash_dir: &Path, slot: u32) -> PathBuf {
    crash_dir.join(format!("idle-kills-c{slot}.log"))
}

/// (Not a `.txt`: those are crash reports, `crash_reports::list_in`.)
fn doing_file(crash_dir: &Path, slot: u32) -> PathBuf {
    crash_dir.join(format!("doing-c{slot}.log"))
}

/// Keeps what slot `slot` is doing, for its next start.
pub fn note_doing(crash_dir: &Path, slot: u32, doing: Doing) {
    let file = doing_file(crash_dir, slot);
    let written = std::fs::create_dir_all(crash_dir).and_then(|()| std::fs::write(&file, doing.to_text()));
    if let Err(e) = written {
        tracing::warn!("Slot {slot}: couldn't note what it's doing: {e}");
        // What it did before would be taken for what it does now.
        remove(&file, slot);
    }
}

/// Whether Android's own restart may start slot `slot`'s engine at `now`. `kill`: when the phone
/// killed its process, if that's how it last ended (not for memory). Times in ms since 1970. The
/// same kill seen at two starts counts once. A slot that's down stays so whatever ended it since: a
/// shell that Android froze keeps it bound, and Android makes its process again without an engine.
#[must_use]
pub fn may_restart(crash_dir: &Path, slot: u32, kill: Option<u64>, now: u64) -> bool {
    let doing = std::fs::read_to_string(doing_file(crash_dir, slot))
        .ok()
        .and_then(|text| Doing::parse(&text));
    if !doing.is_some_and(|doing| doing.idle_at(kill.unwrap_or(now))) {
        return true;
    }
    if is_down(crash_dir, slot) {
        return false;
    }
    let Some(kill) = kill else { return true };
    let mut kills = recent_kills(crash_dir, slot, now);
    if !kills.contains(&kill) && counts(kill, now) {
        kills.push(kill);
        let mut text: String = kills.iter().map(|at| format!("{at}\n")).collect();
        if kills.len() > RESTARTS {
            text.push_str(DOWN);
            text.push('\n');
        }
        if let Err(e) = std::fs::write(kills_file(crash_dir, slot), text) {
            tracing::warn!("Slot {slot}: couldn't count its kills while idle: {e}");
        }
    }
    kills.len() <= RESTARTS
}

/// Slot `slot`'s engine starts. One that [`may_restart`] left down was asked for: its kills are
/// forgotten, so it gets all its restarts again. Whether it was down.
pub fn started(crash_dir: &Path, slot: u32) -> bool {
    let down = is_down(crash_dir, slot);
    if down {
        remove(&kills_file(crash_dir, slot), slot);
    }
    down
}

/// Forgets slot `slot`'s kills and what it did: its tab closed, or a new one opens there.
pub fn clear(crash_dir: &Path, slot: u32) {
    remove(&kills_file(crash_dir, slot), slot);
    remove(&doing_file(crash_dir, slot), slot);
}

fn remove(file: &Path, slot: u32) {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("Slot {slot}: couldn't remove {}: {e}", file.display());
        }
        _ => {}
    }
}

/// The line of a slot that [`may_restart`] left down.
const DOWN: &str = "down";

fn is_down(crash_dir: &Path, slot: u32) -> bool {
    std::fs::read_to_string(kills_file(crash_dir, slot)).is_ok_and(|text| text.lines().any(|line| line == DOWN))
}

fn recent_kills(crash_dir: &Path, slot: u32, now: u64) -> Vec<u64> {
    std::fs::read_to_string(kills_file(crash_dir, slot))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .filter(|at| counts(*at, now))
        .collect()
}

/// Whether a kill at `at` counts at `now`: not an old one, nor one later than now (a clock set back).
fn counts(at: u64, now: u64) -> bool {
    at <= now && now - at < millis(WINDOW)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1000;
    const MINUTE: u64 = 60 * SECOND;
    const START: u64 = 1_000 * MINUTE;
    /// How far apart the X6882's kills were.
    const APART: u64 = 10 * MINUTE + 15 * SECOND;

    /// Kills slot 1 `count` times, [`APART`]: whether Android may start it again after each.
    fn kill_again_and_again(crash: &Path, count: u64) -> Vec<bool> {
        (0..count)
            .map(|n| START + n * APART)
            .map(|kill| may_restart(crash, 1, Some(kill), kill + SECOND))
            .collect()
    }

    #[test]
    fn an_idle_slot_killed_again_and_again_stays_down() {
        let dir = tempfile::tempdir().unwrap();
        let crash = dir.path().join("crash");
        note_doing(&crash, 1, Doing::Nothing);
        assert_eq!(kill_again_and_again(&crash, 4), [true, true, true, false]);
        // Its service made again, by a binding: the same kill, still down.
        let last = START + 3 * APART;
        assert!(!may_restart(&crash, 1, Some(last), last + MINUTE));
        assert_eq!(recent_kills(&crash, 1, last + MINUTE).len(), 4, "counted once");
        // Neither file is taken for a crash report ("Turu closed unexpectedly").
        assert!(crate::crash_reports::list_in(&crash).is_empty());
        note_doing(&crash, 2, Doing::Nothing);
        assert!(
            may_restart(&crash, 2, Some(last), last + SECOND),
            "each slot has its own"
        );
    }

    #[test]
    fn a_slot_with_something_to_come_back_for_always_does() {
        let dir = tempfile::tempdir().unwrap();
        note_doing(dir.path(), 1, Doing::Busy);
        assert_eq!(kill_again_and_again(dir.path(), 8), [true; 8]);
        // What it did isn't known: taken for busy.
        clear(dir.path(), 1);
        assert_eq!(kill_again_and_again(dir.path(), 8), [true; 8]);
        // "logging in 1700000000000", cut short.
        for unreadable in ["logging in soon\n", "logging in 17", "nothing"] {
            std::fs::write(doing_file(dir.path(), 1), unreadable).unwrap();
            assert_eq!(kill_again_and_again(dir.path(), 8), [true; 8], "{unreadable}");
        }
        // To run a script, but the game can't be reached all night.
        note_doing(dir.path(), 1, Doing::ToRun.next(false));
        assert_eq!(kill_again_and_again(dir.path(), 8), [true; 8]);
        // Idle, but not killed by the phone.
        note_doing(dir.path(), 1, Doing::Nothing);
        assert!(may_restart(dir.path(), 1, None, START));
    }

    #[test]
    fn a_login_that_never_got_in_game_is_idle() {
        let login = Doing::LoggingIn { since: START };
        assert!(!login.idle_at(START + MINUTE));
        assert!(login.idle_at(START + 10 * MINUTE));
        assert!(!login.idle_at(START - MINUTE), "a clock set back");
        assert_eq!(login.next(false), login);
        assert_eq!(login.next(true), Doing::Busy);
        assert_eq!(Doing::Busy.next(false), Doing::Nothing);
        assert_eq!(Doing::Nothing.next(true), Doing::Busy);
        assert_eq!(Doing::ToRun.next(true), Doing::Busy);
        for doing in [login, Doing::ToRun, Doing::Busy, Doing::Nothing] {
            assert_eq!(Doing::parse(&doing.to_text()), Some(doing));
        }
    }

    #[test]
    fn a_slot_left_down_stays_down_until_someone_starts_it() {
        let dir = tempfile::tempdir().unwrap();
        note_doing(dir.path(), 1, Doing::Nothing);
        assert_eq!(kill_again_and_again(dir.path(), 4), [true, true, true, false]);
        // Its process without an engine ended otherwise (for memory, say), soon or hours later.
        let last = START + 3 * APART;
        for later in [MINUTE, 50 * MINUTE, 10 * 60 * MINUTE] {
            assert!(!may_restart(dir.path(), 1, None, last + later));
            assert!(!may_restart(dir.path(), 1, Some(last + later), last + later + SECOND));
        }
        // Opened once the first kill is over an hour old: still all its restarts back.
        assert!(started(dir.path(), 1));
        assert!(!started(dir.path(), 1));
        assert!(recent_kills(dir.path(), 1, last + MINUTE).is_empty());
        assert!(may_restart(dir.path(), 1, None, last + 2 * MINUTE));
    }

    #[test]
    fn a_start_someone_asks_for_gives_the_restarts_back() {
        let dir = tempfile::tempdir().unwrap();
        note_doing(dir.path(), 1, Doing::Nothing);
        kill_again_and_again(dir.path(), 3);
        let now = START + 2 * APART + 2 * SECOND;
        assert!(!started(dir.path(), 1), "Android's own restart forgets nothing");
        let fourth = now + APART;
        assert!(!may_restart(dir.path(), 1, Some(fourth), fourth + SECOND));
        assert!(started(dir.path(), 1));
        let fifth = fourth + APART;
        assert!(may_restart(dir.path(), 1, Some(fifth), fifth + SECOND));
        assert_eq!(recent_kills(dir.path(), 1, fifth + SECOND), [fifth]);
    }

    #[test]
    fn kills_far_apart_do_not_add_up() {
        let dir = tempfile::tempdir().unwrap();
        note_doing(dir.path(), 1, Doing::Nothing);
        for n in 0..8 {
            let kill = START + n * 20 * MINUTE;
            assert!(may_restart(dir.path(), 1, Some(kill), kill + SECOND));
        }
    }

    #[test]
    fn tells_the_phones_kills_from_other_exits() {
        assert!(killed_by_phone(REASON_SIGNALED, SIGKILL));
        assert!(killed_by_phone(REASON_EXCESSIVE_RESOURCE_USAGE, 0));
        assert!(killed_by_phone(REASON_OTHER, 0));
        assert!(killed_by_phone(REASON_FREEZER, 0));
        // An abort, Turu's own exit, low memory, a crash, Force stop, an update.
        for (reason, status) in [(REASON_SIGNALED, 6), (1, 87), (3, 0), (4, 0), (5, 11), (10, 0), (16, 0)] {
            assert!(!killed_by_phone(reason, status), "reason {reason}, status {status}");
        }
    }
}
