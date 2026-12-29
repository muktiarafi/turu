//! Turu: Android's process tabs whose engine can't start (no graphics API works, say). Such a
//! slot ends its process (`fatal_slot_init`, exit 88), and Android starts the service again
//! (`START_STICKY`), which would go on for good. So the failures in a row are counted in the data
//! folder's `crash/init-failures-c<N>.log` (a time a line, ms since 1970), and after
//! [`ATTEMPTS`] of them Android's own restart no longer starts the engine. A start someone asks
//! for (the shell's, which has a limit of its own, or a notification's button) always does.
//!
//! An engine that starts forgets them. So a slot that failed once and then came up is as healthy
//! as any other: it stays `START_STICKY`, and comes back when Android kills it later.
//!
//! The rules are here, apart from Android, so the host's tests run them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often in a row the engine may fail to start before Android's restarts leave it down: once,
/// and once more for a passing cause.
pub const ATTEMPTS: usize = 2;

/// Failures longer ago than this don't count: whatever it was may be over.
const WINDOW: Duration = Duration::from_secs(10 * 60);

fn file(crash_dir: &Path, slot: u32) -> PathBuf {
    crash_dir.join(format!("init-failures-c{slot}.log"))
}

/// Slot `slot`'s engine failed to start at `now` (ms since 1970).
pub fn note(crash_dir: &Path, slot: u32, now: u64) -> std::io::Result<()> {
    std::fs::create_dir_all(crash_dir)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file(crash_dir, slot))?;
    // One write: the process ends right after.
    file.write_all(format!("{now}\n").as_bytes())
}

/// Slot `slot`'s engine started, or its tab closed: its failures are forgotten.
pub fn clear(crash_dir: &Path, slot: u32) {
    match std::fs::remove_file(file(crash_dir, slot)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("Slot {slot}: couldn't forget its failed starts: {e}");
        }
        _ => {}
    }
}

/// Whether Android's own restart may start slot `slot`'s engine at `now` (ms since 1970).
#[must_use]
pub fn may_restart(crash_dir: &Path, slot: u32, now: u64) -> bool {
    let text = std::fs::read_to_string(file(crash_dir, slot)).unwrap_or_default();
    failures(&text, now) < ATTEMPTS
}

/// The failures in `text` that count at `now`: not the old ones, nor any later than now (a clock
/// set back).
fn failures(text: &str, now: u64) -> usize {
    let window = u64::try_from(WINDOW.as_millis()).unwrap_or(u64::MAX);
    text.lines()
        .filter_map(|line| line.trim().parse::<u64>().ok())
        .filter(|at| *at <= now && now - at < window)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1000;

    #[test]
    fn restarts_stop_after_failures_in_a_row() {
        let dir = tempfile::tempdir().unwrap();
        let crash = dir.path().join("crash");
        assert!(may_restart(&crash, 1, 0));
        note(&crash, 1, SECOND).unwrap();
        assert!(may_restart(&crash, 1, 5 * SECOND), "one more try");
        note(&crash, 1, 6 * SECOND).unwrap();
        assert!(!may_restart(&crash, 1, 10 * SECOND));
        assert!(may_restart(&crash, 2, 10 * SECOND), "each slot has its own");
        // Someone asked for a start, which failed too.
        note(&crash, 1, 60 * SECOND).unwrap();
        assert!(!may_restart(&crash, 1, 61 * SECOND));
    }

    #[test]
    fn a_start_that_worked_forgets_the_failures_before_it() {
        let dir = tempfile::tempdir().unwrap();
        note(dir.path(), 1, SECOND).unwrap();
        // The second try came up; Android kills it a moment later, with no window around.
        clear(dir.path(), 1);
        assert!(may_restart(dir.path(), 1, 5 * SECOND));
        // And what fails after that counts from the start.
        note(dir.path(), 1, 6 * SECOND).unwrap();
        assert!(may_restart(dir.path(), 1, 10 * SECOND));
        clear(dir.path(), 1);
        clear(dir.path(), 1);
    }

    #[test]
    fn old_failures_and_unreadable_lines_do_not_count() {
        let window = WINDOW.as_secs() * SECOND;
        assert_eq!(failures("1000\n2000\n", 3000), 2);
        assert_eq!(failures("1000\n2000\n", 1000 + window), 1);
        assert_eq!(failures("1000\n2000\n", 2000 + window), 0);
        // A clock set back.
        assert_eq!(failures("9000\n2000\n", 3000), 1);
        assert_eq!(failures("\nnot a time\n2000", 3000), 1);
    }
}
