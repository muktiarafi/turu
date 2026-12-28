//! Android's Automatic graphics: when OpenGL ES gives way to Vulkan
//! (docs/GL_RENDERER_PROPOSAL.md, "Step 1"). **Android doesn't use these rules now**
//! (`VULKAN_AFTER_CRASHES` in `android/src/gl_guard.rs`): Automatic stays on OpenGL ES whatever
//! crashed, and takes Vulkan only where OpenGL ES can't start. What follows is with them on.
//!
//! Automatic tries OpenGL ES first (`android/src/screen.rs`, `screen::gpu`), and Vulkan first once
//! OpenGL ES stopped Turu [`LIMIT`] times. That holds for Turu's version (an upgrade gives OpenGL ES
//! a fresh try) and until the user chooses in Options > Application > Graphics.
//!
//! Each slot marks that it draws with OpenGL ES under Automatic (`gl-active-c<slot>.txt`,
//! [`mark`]): from its first picture ([`Phase::Starting`]), then as one that started well, after
//! 60 s and 300 pictures ([`Phase::Running`]). The slot's next start reads the mark and how the
//! marked process ended ([`check_at_start`]): Android's record of it (`ApplicationExitInfo`) is one
//! newer than the newest there was when that process started, which the mark keeps.
//!
//! * **It crashed** ([`Exit::blames_gl`]): counted in `gl-runtime-crashes.txt`, for every slot (one
//!   GPU, one driver). [`LIMIT`] of them within [`CRASH_WINDOW_MS`] and Automatic tries Vulkan first.
//! * **It ended any other way** (the tab closed, Turu swiped away, a kill for memory): not OpenGL
//!   ES's doing, not counted. A slot that still runs isn't either: its mark is only read at its own
//!   next start.
//! * **No new record** (the phone went off): not counted.
//! * **Android 10 and older keep no records**: a start that didn't finish is counted in
//!   `gl-starts.txt`, which any slot that finishes starting clears; [`LIMIT`] in a row and Automatic
//!   tries Vulkan first. A closed tab takes its mark away itself ([`clear_mark`]).
//!
//! A native crash that isn't the driver's looks the same as one that is, and counts.
//!
//! A GPU whose Vulkan is worse than its OpenGL ES ([`vulkan_is_worse`]) keeps OpenGL ES first: the
//! slot that finds Vulkan due forgets the counts ([`forget_counts`]), as where Vulkan can't start.
//!
//! The rules live here, apart from Android, so host unit tests run them.

use std::path::{Path, PathBuf};
use std::time::Duration;
use turu_bot::shared_job::{self, Held};

/// In the data folder: `<starts that didn't finish> <Turu's version>`.
pub const STARTS_FILE: &str = "gl-starts.txt";
/// In the data folder: `<version>\n<count>\n<last_exit_time_ms>\n<slot>\n`.
pub const CRASHES_FILE: &str = "gl-runtime-crashes.txt";
/// Prefix of the slots' marks (`gl-active-c<slot>.txt`: `<version>\n<phase>\n<seen_ms>\n`).
const ACTIVE_PREFIX: &str = "gl-active-c";
/// In the data folder: `gl-guard.lock`, held while the counts change ([`lock`]).
const LOCK: &str = "gl-guard";
/// Crashes within [`CRASH_WINDOW_MS`], or unfinished starts in a row, before Automatic tries
/// Vulkan first.
pub const LIMIT: u32 = 2;
/// Crashes further apart than this don't add up (24 hours).
pub const CRASH_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// Crashes of two slots closer than this are one event: a driver reset takes every tab down.
pub const CRASH_MIN_GAP_MS: i64 = 5 * 1000;

/// `ApplicationExitInfo.REASON_EXIT_SELF`: the process ended itself, with a status.
const REASON_EXIT_SELF: i32 = 1;
/// `ApplicationExitInfo.REASON_SIGNALED`: a signal ended it (the status), which some phones say of
/// native crashes too.
const REASON_SIGNALED: i32 = 2;
/// `ApplicationExitInfo.REASON_CRASH_NATIVE`.
const REASON_CRASH_NATIVE: i32 = 5;
/// The signals of a native crash (`CrashReports.kt`, `NATIVE_CRASH_SIGNALS`): SIGILL, SIGTRAP,
/// SIGABRT, SIGBUS, SIGFPE, SIGSEGV and SIGSYS.
const CRASH_SIGNALS: [i32; 7] = [4, 5, 6, 7, 8, 11, 31];

/// The exit status of a slot that lost its GPU and ends to start again (`android/src/memory.rs`;
/// `CrashReports.kt` has it too).
pub const EXIT_GPU_LOST: i32 = 86;

/// How far a slot drawing with OpenGL ES got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// It drew its first picture.
    Starting,
    /// It drew for a while: the start finished.
    Running,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Phase::Starting => "starting",
            Phase::Running => "running",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Phase::Starting, Phase::Running].into_iter().find(|p| p.word() == word)
    }
}

/// How a slot's process last ended: Android's `ApplicationExitInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub time_ms: i64,
    pub reason: i32,
    pub status: i32,
}

impl Exit {
    /// Whether OpenGL ES may have ended a process that got as far as `phase`: a native crash, or a
    /// GPU lost while starting (one lost later mostly comes from memory or heat, which Vulkan
    /// doesn't help).
    pub fn blames_gl(self, phase: Phase) -> bool {
        match self.reason {
            REASON_CRASH_NATIVE => true,
            REASON_SIGNALED => CRASH_SIGNALS.contains(&self.status),
            REASON_EXIT_SELF => phase == Phase::Starting && self.status == EXIT_GPU_LOST,
            _ => false,
        }
    }
}

/// What Android tells a slot that starts about how its process ended before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastExit {
    /// Nothing: Android 10 and older keep no records.
    NotKept,
    /// Its newest record, if it has one.
    Newest(Option<Exit>),
}

impl LastExit {
    /// As `SlotService.kt` hands it over: a time of 0 is no record, one below 0 no records kept.
    pub fn new(time_ms: i64, reason: i32, status: i32) -> Self {
        match time_ms {
            ..0 => LastExit::NotKept,
            0 => LastExit::Newest(None),
            _ => LastExit::Newest(Some(Exit {
                time_ms,
                reason,
                status,
            })),
        }
    }

    /// The newest record's time (0: none), for the slot's [`mark`]: the marked process's own record
    /// will be newer. Told by the records alone, not the clock, which may be set back meanwhile.
    pub fn seen_ms(self) -> i64 {
        match self {
            LastExit::Newest(Some(exit)) => exit.time_ms,
            LastExit::NotKept | LastExit::Newest(None) => 0,
        }
    }
}

/// What [`check_at_start`] decided for Automatic graphics at a slot's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    /// Try Vulkan before OpenGL ES in this slot.
    pub vulkan_first: bool,
    /// Starts on OpenGL ES in a row that didn't finish, where Android keeps no records.
    pub unfinished: u32,
    /// Crashes on OpenGL ES that count.
    pub crashes: u32,
}

/// Path to `gl-starts.txt` in `root`.
pub fn starts_file(root: &Path) -> PathBuf {
    root.join(STARTS_FILE)
}

/// Path to `gl-runtime-crashes.txt` in `root`.
pub fn crashes_file(root: &Path) -> PathBuf {
    root.join(CRASHES_FILE)
}

/// Path to slot `slot`'s mark (`gl-active-c<slot>.txt`) in `root`.
pub fn active_file(root: &Path, slot: u32) -> PathBuf {
    root.join(format!("{ACTIVE_PREFIX}{slot}.txt"))
}

/// Marks slot `slot` as drawing with OpenGL ES under Automatic (`seen_ms`: [`LastExit::seen_ms`] at
/// its start). A start that finished ([`Phase::Running`]) ends the row of unfinished ones, but
/// takes back no choice of Vulkan made since it began.
pub fn mark(root: &Path, slot: u32, version: &str, phase: Phase, seen_ms: i64) {
    write(
        &active_file(root, slot),
        &format!("{version}\n{}\n{seen_ms}\n", phase.word()),
    );
    if phase == Phase::Running {
        let _lock = lock(root);
        if unfinished_in(root, version) < LIMIT {
            remove_file(&starts_file(root));
        }
    }
}

/// Takes slot `slot`'s mark away: it doesn't draw with OpenGL ES under Automatic, or its tab was
/// closed.
pub fn clear_mark(root: &Path, slot: u32) {
    remove_file(&active_file(root, slot));
}

/// Slot `slot`'s mark by `version` (its phase and `seen_ms`), which is removed: it counts once.
fn take_mark(root: &Path, slot: u32, version: &str) -> Option<(Phase, i64)> {
    let path = active_file(root, slot);
    let text = std::fs::read_to_string(&path).ok()?;
    remove_file(&path);
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some(version) {
        return None;
    }
    let phase = lines.next().and_then(Phase::from_word)?;
    Some((phase, lines.next()?.parse().ok()?))
}

/// Starts in a row that didn't finish, for `version` (another version's: none).
fn unfinished_in(root: &Path, version: &str) -> u32 {
    let text = std::fs::read_to_string(starts_file(root)).unwrap_or_default();
    let mut words = text.split_whitespace();
    let count = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    if words.next() == Some(version) { count } else { 0 }
}

/// The crashes counted, and the last one's time and slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Crashes {
    count: u32,
    last_ms: i64,
    slot: u32,
}

impl Crashes {
    /// Those of `version` (another version's: none).
    fn read(root: &Path, version: &str) -> Self {
        let text = std::fs::read_to_string(crashes_file(root)).unwrap_or_default();
        let mut lines = text.lines().map(str::trim);
        if lines.next() != Some(version) {
            return Self::default();
        }
        let mut number = || lines.next().and_then(|line| line.parse::<i64>().ok()).unwrap_or(0);
        Self {
            count: u32::try_from(number()).unwrap_or(0),
            last_ms: number(),
            slot: u32::try_from(number()).unwrap_or(0),
        }
    }

    /// With slot `slot`'s crash at `at_ms`. The slots start again in any order, so it may be
    /// older than the last one counted.
    fn with(self, slot: u32, at_ms: i64) -> Self {
        let first = Self {
            count: 1,
            last_ms: at_ms,
            slot,
        };
        if self.count == 0 {
            return first;
        }
        let apart = at_ms.saturating_sub(self.last_ms).saturating_abs();
        if apart < CRASH_MIN_GAP_MS && slot != self.slot {
            // One driver reset, seen by two slots.
            return self;
        }
        let newest = if at_ms >= self.last_ms { first } else { self };
        if apart > CRASH_WINDOW_MS {
            return Self { count: 1, ..newest };
        }
        Self {
            count: self.count + 1,
            ..newest
        }
    }

    fn write(self, root: &Path, version: &str) {
        let Self { count, last_ms, slot } = self;
        write(&crashes_file(root), &format!("{version}\n{count}\n{last_ms}\n{slot}\n"));
    }
}

/// At slot `slot`'s start under Automatic: counts how its last process ended, if that one drew
/// with OpenGL ES, and says whether to try Vulkan first.
pub fn check_at_start(root: &Path, slot: u32, version: &str, last_exit: LastExit) -> Decision {
    // Every slot starts at once when Turu opens again.
    let _lock = lock(root);
    let mut unfinished = unfinished_in(root, version);
    let mut crashes = Crashes::read(root, version);
    if let Some((phase, seen_ms)) = take_mark(root, slot, version) {
        // At a limit the choice is made: it stands until a new version or the user's choice.
        match last_exit {
            LastExit::Newest(Some(exit)) if exit.time_ms > seen_ms => {
                if exit.blames_gl(phase) && crashes.count < LIMIT {
                    crashes = crashes.with(slot, exit.time_ms);
                    crashes.write(root, version);
                }
            }
            LastExit::Newest(_) => {}
            LastExit::NotKept => {
                if phase == Phase::Starting && unfinished < LIMIT {
                    unfinished += 1;
                    write(&starts_file(root), &format!("{unfinished} {version}\n"));
                }
            }
        }
    }
    Decision {
        vulkan_first: unfinished >= LIMIT || crashes.count >= LIMIT,
        unfinished,
        crashes: crashes.count,
    }
}

/// Whether Vulkan is no way out for this GPU (its adapter's vendor and name), however often OpenGL
/// ES stopped Turu: PowerVR, whose Vulkan driver misdraws (docs/ANDROID.md, "Misdrawing") and on a
/// GE8320 crashed in the driver (Sentry TURU-ANDROID-H: 28 crashes in 7 minutes after 2 with
/// OpenGL ES; the one decoded was Vulkan's). Nothing counts Vulkan's crashes, so a phone sent there stays there.
pub fn vulkan_is_worse(vendor: u32, name: &str) -> bool {
    const VENDOR_IMGTEC: u32 = 0x1010;
    vendor == VENDOR_IMGTEC || name.to_ascii_lowercase().contains("powervr")
}

/// Whether Automatic tries Vulkan first from a slot's next start.
pub fn vulkan_first(root: &Path, version: &str) -> bool {
    unfinished_in(root, version) >= LIMIT || Crashes::read(root, version).count >= LIMIT
}

/// Forgets every crash and unfinished start in `root`, but not the slots' marks (another slot may
/// be drawing): OpenGL ES draws although Vulkan was due, and gets its tries again.
pub fn forget_counts(root: &Path) {
    let _lock = lock(root);
    remove_counts(root);
}

fn remove_counts(root: &Path) {
    remove_file(&starts_file(root));
    remove_file(&crashes_file(root));
}

/// Forgets every crash, unfinished start and mark in `root`: OpenGL ES gets its tries again.
pub fn reset_in(root: &Path) {
    let _lock = lock(root);
    remove_counts(root);
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(ACTIVE_PREFIX) && name.ends_with(".txt") {
            remove_file(&entry.path());
        }
    }
}

/// Held while the counts are read and written back: the slots share them. Without it after a second
/// (a slot Android froze holding it), as a slot's start mustn't wait for another's.
fn lock(root: &Path) -> Option<Held> {
    for _ in 0..100 {
        match shared_job::try_hold(root, LOCK) {
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Ok(held) => return held,
            Err(e) => {
                tracing::warn!("Couldn't lock OpenGL ES's crash counts: {e}");
                return None;
            }
        }
    }
    tracing::warn!("OpenGL ES's crash counts stayed locked for a second");
    None
}

/// Writes `path` whole (through a file of this process's own: several slots write here).
fn write(path: &Path, contents: &str) {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    if let Err(e) = std::fs::write(path, contents) {
        tracing::warn!("Couldn't write {}: {e}", path.display());
    }
}

fn remove_file(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("Couldn't remove {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::LastExit::NotKept;
    use super::*;

    const V1: &str = "0.5.0";
    const V2: &str = "0.5.1";
    const MINUTE: i64 = 60 * 1000;
    const HOUR: i64 = 60 * MINUTE;
    const T0: i64 = 1_700_000_000_000;

    /// `ApplicationExitInfo`'s reasons that never blame OpenGL ES, but for `EXIT_SELF`'s status.
    const LOW_MEMORY: i32 = 3;
    const ANR: i32 = 6;
    const USER_REQUESTED: i32 = 10;
    const USER_STOPPED: i32 = 11;
    const OTHER: i32 = 13;
    const PACKAGE_UPDATED: i32 = 16;

    fn exit(time_ms: i64, reason: i32, status: i32) -> LastExit {
        LastExit::Newest(Some(Exit {
            time_ms,
            reason,
            status,
        }))
    }

    fn crash(time_ms: i64) -> LastExit {
        exit(time_ms, REASON_CRASH_NATIVE, 11)
    }

    fn decision(vulkan_first: bool, unfinished: u32, crashes: u32) -> Decision {
        Decision {
            vulkan_first,
            unfinished,
            crashes,
        }
    }

    /// Slot `slot` starts with its newest record at `seen`, draws, ends as `last_exit` says and
    /// starts again.
    fn run(root: &Path, slot: u32, phase: Phase, seen: i64, last_exit: LastExit) -> Decision {
        mark(root, slot, V1, phase, seen);
        check_at_start(root, slot, V1, last_exit)
    }

    #[test]
    fn crashes_while_starting_or_running_add_up_and_stick_for_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(check_at_start(root, 1, V1, NotKept), decision(false, 0, 0));

        assert_eq!(run(root, 1, Phase::Starting, T0, crash(T0 + 1)), decision(false, 0, 1));
        // The mark was taken: the same exit isn't counted again.
        assert_eq!(check_at_start(root, 1, V1, crash(T0 + 1)), decision(false, 0, 1));
        let later = T0 + 10 * MINUTE;
        assert_eq!(
            run(root, 1, Phase::Running, later, crash(later + 1)),
            decision(true, 0, 2)
        );

        // Every slot, days later too, until a new version.
        assert_eq!(check_at_start(root, 2, V1, NotKept), decision(true, 0, 2));
        let days = T0 + 72 * HOUR;
        assert_eq!(
            run(root, 3, Phase::Running, days, crash(days + 1)),
            decision(true, 0, 2)
        );
        assert_eq!(check_at_start(root, 1, V2, NotKept), decision(false, 0, 0));
    }

    #[test]
    fn tabs_closed_early_and_kills_are_not_opengls() {
        let ends = [
            (REASON_EXIT_SELF, 0),
            (REASON_EXIT_SELF, 87),
            (REASON_SIGNALED, 9),
            (REASON_SIGNALED, 15),
            (LOW_MEMORY, 0),
            (ANR, 0),
            (USER_REQUESTED, 0),
            (USER_STOPPED, 0),
            (OTHER, 0),
            (PACKAGE_UPDATED, 0),
        ];
        for (reason, status) in ends {
            for phase in [Phase::Starting, Phase::Running] {
                let dir = tempfile::tempdir().unwrap();
                for n in 0..5 {
                    let at = T0 + n * MINUTE;
                    assert_eq!(
                        run(dir.path(), 1, phase, at, exit(at + 1, reason, status)),
                        decision(false, 0, 0),
                        "reason {reason}, status {status}, {phase:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn tabs_opened_together_are_not_unfinished_starts() {
        for last_exit in [
            NotKept,
            LastExit::Newest(None),
            exit(T0 - HOUR, REASON_EXIT_SELF, 0),
            crash(T0 - HOUR),
        ] {
            let dir = tempfile::tempdir().unwrap();
            for slot in 1..=9 {
                assert_eq!(check_at_start(dir.path(), slot, V1, last_exit), decision(false, 0, 0));
                mark(dir.path(), slot, V1, Phase::Starting, T0 + i64::from(slot));
            }
        }
    }

    #[test]
    fn a_tab_that_finishes_starting_hides_no_other_tabs_crash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(run(root, 2, Phase::Starting, T0, crash(T0 + 1)), decision(false, 0, 1));
        mark(root, 1, V1, Phase::Running, T0 + MINUTE);
        let later = T0 + 2 * MINUTE;
        assert_eq!(
            run(root, 2, Phase::Starting, later, crash(later + 1)),
            decision(true, 0, 2)
        );
    }

    #[test]
    fn what_blames_opengl_depends_on_how_far_it_got() {
        let blames = |reason, status, phase| {
            Exit {
                time_ms: T0,
                reason,
                status,
            }
            .blames_gl(phase)
        };
        for phase in [Phase::Starting, Phase::Running] {
            assert!(blames(REASON_CRASH_NATIVE, 0, phase));
            for signal in CRASH_SIGNALS {
                assert!(blames(REASON_SIGNALED, signal, phase));
            }
        }
        assert!(blames(REASON_EXIT_SELF, EXIT_GPU_LOST, Phase::Starting));
        assert!(!blames(REASON_EXIT_SELF, EXIT_GPU_LOST, Phase::Running));
    }

    #[test]
    fn without_a_record_unfinished_starts_in_a_row_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(run(root, 1, Phase::Starting, T0, NotKept), decision(false, 1, 0));
        // A closed tab takes its mark away.
        mark(root, 1, V1, Phase::Starting, T0);
        clear_mark(root, 1);
        assert_eq!(check_at_start(root, 1, V1, NotKept), decision(false, 1, 0));
        // A start that finished ends the row, however its process ends later.
        assert_eq!(run(root, 2, Phase::Running, T0, NotKept), decision(false, 0, 0));

        assert_eq!(run(root, 1, Phase::Starting, T0, NotKept), decision(false, 1, 0));
        assert_eq!(run(root, 1, Phase::Starting, T0, NotKept), decision(true, 2, 0));
        assert_eq!(check_at_start(root, 2, V1, NotKept), decision(true, 2, 0));
        assert_eq!(check_at_start(root, 2, V2, NotKept), decision(false, 0, 0));
    }

    #[test]
    fn a_phone_that_went_off_counts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // No record, or still the one there was at the start: that crash was counted, or wasn't
        // OpenGL ES's.
        for last_exit in [LastExit::Newest(None), crash(T0), crash(T0 - 1)] {
            for phase in [Phase::Starting, Phase::Running] {
                for slot in 1..=3 {
                    assert_eq!(
                        run(root, slot, phase, T0, last_exit),
                        decision(false, 0, 0),
                        "{last_exit:?}, {phase:?}"
                    );
                }
            }
        }
        assert_eq!(crash(T0).seen_ms(), T0);
        assert_eq!(LastExit::Newest(None).seen_ms(), 0);
        assert_eq!(NotKept.seen_ms(), 0);
        assert_eq!(LastExit::new(-1, 0, 0), NotKept);
        assert_eq!(LastExit::new(0, 0, 0), LastExit::Newest(None));
        assert_eq!(LastExit::new(T0, REASON_CRASH_NATIVE, 11), crash(T0));
    }

    #[test]
    fn a_start_that_finishes_takes_back_no_choice_of_vulkan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, 2, Phase::Starting, 0, NotKept);
        assert_eq!(run(root, 2, Phase::Starting, 0, NotKept), decision(true, 2, 0));
        mark(root, 1, V1, Phase::Running, 0);
        assert_eq!(check_at_start(root, 2, V1, NotKept), decision(true, 2, 0));
        // Nor does the count go on past the limit.
        assert_eq!(run(root, 3, Phase::Starting, 0, NotKept), decision(true, 2, 0));
    }

    #[test]
    fn slots_that_start_at_once_all_count() {
        for last_exit in [NotKept, crash(T0)] {
            for _ in 0..20 {
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path();
                let slots = [1, 2];
                for slot in slots {
                    mark(root, slot, V1, Phase::Starting, 0);
                }
                let together = std::sync::Barrier::new(slots.len());
                std::thread::scope(|scope| {
                    for slot in slots {
                        let together = &together;
                        // Two crashes a minute apart.
                        let last_exit = match last_exit {
                            NotKept => NotKept,
                            LastExit::Newest(_) => crash(T0 + i64::from(slot) * MINUTE),
                        };
                        scope.spawn(move || {
                            together.wait();
                            check_at_start(root, slot, V1, last_exit);
                        });
                    }
                });
                assert!(check_at_start(root, 3, V1, NotKept).vulkan_first, "{last_exit:?}");
            }
        }
    }

    #[test]
    fn one_driver_reset_counts_once_but_a_slots_crash_loop_adds_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(run(root, 1, Phase::Running, T0, crash(T0 + 100)), decision(false, 0, 1));
        // Another slot, 4.9 s apart, before it or after it.
        for at in [T0 + 5_000, T0 + 1] {
            assert_eq!(run(root, 2, Phase::Running, T0, crash(at)), decision(false, 0, 1));
        }
        // The same slot started again and crashed again.
        assert_eq!(
            run(root, 1, Phase::Starting, T0 + 2_000, crash(T0 + 3_000)),
            decision(true, 0, 2)
        );
    }

    #[test]
    fn crashes_a_day_apart_start_over_in_any_order() {
        let day = CRASH_WINDOW_MS;
        let one = Crashes::default().with(1, T0);
        let crashes = |count, last_ms, slot| Crashes { count, last_ms, slot };
        assert_eq!(one, crashes(1, T0, 1));
        assert_eq!(one.with(1, T0 + day), crashes(2, T0 + day, 1));
        assert_eq!(one.with(1, T0 + day + 1), crashes(1, T0 + day + 1, 1));
        // Slot 2 starts again after slot 1, but crashed before it.
        assert_eq!(one.with(2, T0 - HOUR), crashes(2, T0, 1));
        assert_eq!(one.with(2, T0 - day - 1), crashes(1, T0, 1));
    }

    #[test]
    fn powervr_never_falls_back_to_vulkan() {
        assert!(vulkan_is_worse(0x1010, "PowerVR Rogue GE8320"));
        assert!(vulkan_is_worse(0x1010, ""));
        assert!(vulkan_is_worse(0, "powervr b-series"));
        assert!(!vulkan_is_worse(0x5143, "Adreno (TM) 618"));
        assert!(!vulkan_is_worse(0x13b5, "Mali-G57"));
        assert!(!vulkan_is_worse(0x144d, "Samsung Xclipse 940"));
    }

    #[test]
    fn forgetting_the_counts_keeps_the_other_slots_marks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for slot in [1, 2] {
            run(root, slot, Phase::Running, T0, crash(T0 + i64::from(slot) * HOUR));
        }
        assert!(vulkan_first(root, V1));
        // Slot 3 draws with OpenGL ES already; slot 1 then finds Vulkan is worse.
        mark(root, 3, V1, Phase::Running, T0);
        forget_counts(root);
        assert!(!vulkan_first(root, V1));
        assert_eq!(check_at_start(root, 3, V1, crash(T0 + 3 * HOUR)), decision(false, 0, 1));
    }

    #[test]
    fn a_choice_in_options_forgets_everything() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, 1, Phase::Starting, T0, NotKept);
        run(root, 1, Phase::Starting, T0, crash(T0 + 1));
        mark(root, 1, V1, Phase::Starting, T0);
        mark(root, 3, V1, Phase::Running, T0);
        run(root, 2, Phase::Starting, T0, NotKept);
        assert!(starts_file(root).exists() && crashes_file(root).exists());
        assert!(!vulkan_first(root, V1));
        run(root, 2, Phase::Starting, T0, NotKept);
        assert!(vulkan_first(root, V1) && !vulkan_first(root, V2));
        reset_in(root);
        assert!(!vulkan_first(root, V1));
        let left: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["gl-guard.lock"]);
        assert_eq!(check_at_start(root, 1, V1, crash(T0 + 1)), decision(false, 0, 0));
    }

    #[test]
    fn files_of_an_older_build_or_garbage_count_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for text in ["", "0.5.0\n", "0.5.0\nstarting\n", "0.5.0\nrunning\nx\n"] {
            std::fs::write(active_file(root, 1), text).unwrap();
            assert_eq!(
                check_at_start(root, 1, V1, crash(T0)),
                decision(false, 0, 0),
                "{text:?}"
            );
            assert!(!active_file(root, 1).exists());
        }
        // An older build's crash (no slot) still counts.
        std::fs::write(crashes_file(root), format!("{V1}\n1\n{T0}\n")).unwrap();
        assert_eq!(
            run(root, 1, Phase::Running, T0 + HOUR, crash(T0 + HOUR + 1)),
            decision(true, 0, 2)
        );
    }
}
