//! Android Automatic OpenGL ES startup and mid-session native-crash fallback rules
//! (docs/GL_RENDERER_PROPOSAL.md, "Step 1").
//!
//! Automatic tries OpenGL ES first (`android/src/screen.rs`, `screen::gpu`). Two failure modes
//! promote Automatic to try Vulkan first (scoped to Turu's version so an upgrade gives OpenGL ES
//! a fresh try, and reset when the user chooses in Options > Application > Graphics):
//!
//! 1. **Startup crashes (`gl-starts.txt`)**: a start on OpenGL ES under Automatic writes a count
//!    before its first picture and removes the file once it survives 60 s and 300 pictures. After
//!    [`LIMIT`] unfinished starts in a row, Automatic tries Vulkan first.
//! 2. **Mid-session native crashes (`gl-runtime-crashes.txt` + `gl-active-c<slot>.txt`)**: drivers
//!    (Mali / PowerVR, Sentry TURU-ANDROID-V) can survive startup and crash natively (`SIGSEGV`,
//!    `ApplicationExitInfo.REASON_CRASH_NATIVE = 5`) minutes later. Once a slot finishes starting
//!    on OpenGL ES under Automatic (60 s and 300 pictures), it writes `gl-active-c<slot>.txt`
//!    containing `<version>`. On restart, if the slot had that marker and its last exit was
//!    `REASON_CRASH_NATIVE`, the crash is counted in `gl-runtime-crashes.txt` (regardless of
//!    whether another slot currently has an unfinished start in `gl-starts.txt`). Crashes within
//!    [`RUNTIME_MIN_GAP_MS`] count as one event (a simultaneous multi-slot driver reset); after
//!    [`LIMIT`] distinct crashes within [`RUNTIME_WINDOW_MS`], Automatic tries Vulkan first.
//!
//! The rules live here, apart from Android, so host unit tests run them.

use std::path::{Path, PathBuf};

/// In the data folder: `<starts that didn't finish> <Turu's version>`.
pub const STARTS_FILE: &str = "gl-starts.txt";
/// In the data folder: `<version>\n<count>\n<last_exit_time_ms>\n`.
pub const RUNTIME_CRASHES_FILE: &str = "gl-runtime-crashes.txt";
/// Prefix of per-slot active-GL marker files (`gl-active-c<slot>.txt`).
const ACTIVE_PREFIX: &str = "gl-active-c";
/// Unfinished starts in a row, or runtime native crashes in [`RUNTIME_WINDOW_MS`], before
/// Automatic tries Vulkan first.
pub const LIMIT: u32 = 2;
/// `ApplicationExitInfo.REASON_CRASH_NATIVE`.
pub const REASON_CRASH_NATIVE: i32 = 5;
/// Rolling window for runtime OpenGL ES native crashes (24 hours).
pub const RUNTIME_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// Minimum gap between two runtime native crashes to count as distinct events (5 seconds), so a
/// simultaneous multi-slot GPU driver reset counts as one event.
pub const RUNTIME_MIN_GAP_MS: i64 = 5 * 1000;

/// What [`check_at_start`] decided for Automatic graphics at a slot's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    /// Try Vulkan before OpenGL ES in this slot.
    pub vulkan_first: bool,
    /// Consecutive unfinished startup attempts on OpenGL ES for this version.
    pub unfinished: u32,
    /// Runtime OpenGL ES native crashes recorded for this version.
    pub runtime_crashes: u32,
}

/// Path to `gl-starts.txt` in `root`.
pub fn starts_file(root: &Path) -> PathBuf {
    root.join(STARTS_FILE)
}

/// Path to `gl-runtime-crashes.txt` in `root`.
pub fn runtime_crashes_file(root: &Path) -> PathBuf {
    root.join(RUNTIME_CRASHES_FILE)
}

/// Path to slot `slot`'s active-GL marker (`gl-active-c<slot>.txt`) in `root`.
pub fn active_gl_file(root: &Path, slot: u32) -> PathBuf {
    root.join(format!("{ACTIVE_PREFIX}{slot}.txt"))
}

/// Starts in a row that didn't finish, for `version` (another version's: none).
pub fn unfinished_in(root: &Path, version: &str) -> u32 {
    let text = std::fs::read_to_string(starts_file(root)).unwrap_or_default();
    let mut words = text.split_whitespace();
    let count = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    if words.next() == Some(version) { count } else { 0 }
}

/// Increments and persists the unfinished startup counter in `gl-starts.txt`, returning the new
/// count.
pub fn record_start_in(root: &Path, version: &str) -> u32 {
    let path = starts_file(root);
    let count = unfinished_in(root, version) + 1;
    if let Err(e) = write_atomic(&path, &format!("{count} {version}\n")) {
        tracing::warn!("Couldn't write {}: {e}", path.display());
    }
    count
}

/// Removes `gl-starts.txt` once a start on OpenGL ES has finished.
pub fn clear_starts_in(root: &Path) {
    remove_file(&starts_file(root));
}

/// Marks or clears slot `slot` as having finished starting on OpenGL ES under Automatic for
/// `version`.
pub fn set_active_gl(root: &Path, slot: u32, version: &str, active: bool) {
    let path = active_gl_file(root, slot);
    if active {
        if let Err(e) = write_atomic(&path, &format!("{version}\n")) {
            tracing::warn!("Couldn't write {}: {e}", path.display());
        }
    } else {
        remove_file(&path);
    }
}

/// Returns whether slot `slot` had an active-GL marker for `version`, and removes the marker file
/// so it is not re-consumed unless [`set_active_gl`] re-arms it.
pub fn take_active_gl(root: &Path, slot: u32, version: &str) -> bool {
    let path = active_gl_file(root, slot);
    let matched = std::fs::read_to_string(&path).is_ok_and(|text| text.trim() == version);
    remove_file(&path);
    matched
}

/// Reads `(count, last_exit_time_ms)` from `gl-runtime-crashes.txt` for `version`.
fn read_runtime_crashes(root: &Path, version: &str) -> (u32, i64) {
    let Ok(text) = std::fs::read_to_string(runtime_crashes_file(root)) else {
        return (0, 0);
    };
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some(version) {
        return (0, 0);
    }
    let count = lines.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let last_time_ms = lines.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (count, last_time_ms)
}

/// Persists `(count, last_exit_time_ms)` for `version` to `gl-runtime-crashes.txt`.
fn write_runtime_crashes(root: &Path, version: &str, count: u32, last_time_ms: i64) {
    let path = runtime_crashes_file(root);
    let contents = format!("{version}\n{count}\n{last_time_ms}\n");
    if let Err(e) = write_atomic(&path, &contents) {
        tracing::warn!("Couldn't write {}: {e}", path.display());
    }
}

/// Evaluates Automatic graphics startup and runtime native-crash state for `slot` at start.
///
/// `last_exit` is `(exit_time_ms, exit_reason)` from Android's `ApplicationExitInfo` (`(0, 0)`
/// when there is no record).
pub fn check_at_start(root: &Path, slot: u32, version: &str, last_exit: (i64, i32)) -> Decision {
    let unfinished = unfinished_in(root, version);
    let was_active_gl = take_active_gl(root, slot, version);
    let (mut runtime_count, last_time_ms) = read_runtime_crashes(root, version);
    let (exit_time_ms, exit_reason) = last_exit;

    if was_active_gl && exit_reason == REASON_CRASH_NATIVE && exit_time_ms > 0 && runtime_count < LIMIT {
        if runtime_count > 0 && last_time_ms > 0 && exit_time_ms >= last_time_ms {
            let elapsed_ms = exit_time_ms - last_time_ms;
            if elapsed_ms < RUNTIME_MIN_GAP_MS {
                // Simultaneous multi-slot or duplicate exit within 5 s: keep unchanged.
            } else if elapsed_ms <= RUNTIME_WINDOW_MS {
                runtime_count += 1;
                write_runtime_crashes(root, version, runtime_count, exit_time_ms);
            } else {
                // Previous runtime crash expired (> 24 hours ago): restart count at 1.
                runtime_count = 1;
                write_runtime_crashes(root, version, runtime_count, exit_time_ms);
            }
        } else {
            runtime_count = 1;
            write_runtime_crashes(root, version, runtime_count, exit_time_ms);
        }
    }

    let vulkan_first = unfinished >= LIMIT || runtime_count >= LIMIT;
    Decision {
        vulkan_first,
        unfinished,
        runtime_crashes: runtime_count,
    }
}

/// Clears startup, runtime crash, and all per-slot active-GL state in `root`.
pub fn reset_in(root: &Path) {
    remove_file(&starts_file(root));
    remove_file(&runtime_crashes_file(root));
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

fn write_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(path, contents)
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
    use super::*;

    const V1: &str = "0.5.0";
    const V2: &str = "0.5.1";
    const HOUR_MS: i64 = 60 * 60 * 1000;
    const BASE_MS: i64 = 1_700_000_000_000;

    #[test]
    fn startup_unfinished_promotes_after_limit_and_resets_on_version_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        assert_eq!(
            check_at_start(root, 1, V1, (0, 0)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );

        assert_eq!(record_start_in(root, V1), 1);
        assert_eq!(
            check_at_start(root, 1, V1, (0, 0)),
            Decision {
                vulkan_first: false,
                unfinished: 1,
                runtime_crashes: 0,
            }
        );

        assert_eq!(record_start_in(root, V1), 2);
        assert_eq!(
            check_at_start(root, 1, V1, (0, 0)),
            Decision {
                vulkan_first: true,
                unfinished: 2,
                runtime_crashes: 0,
            }
        );

        // Version upgrade gives OpenGL ES a fresh try.
        assert_eq!(
            check_at_start(root, 1, V2, (0, 0)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );
    }

    #[test]
    fn runtime_native_crashes_promote_to_vulkan_and_stick_for_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Slot 1 survived startup on OpenGL ES and crashed natively mid-session.
        set_active_gl(root, 1, V1, true);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 1,
            }
        );
        // Active marker was consumed, so a second check without re-arming does not double count.
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS + 60_000, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 1,
            }
        );

        // Slot 1 runs on OpenGL ES again and crashes natively 10 minutes later: promotes to Vulkan.
        set_active_gl(root, 1, V1, true);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS + 10 * 60_000, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: true,
                unfinished: 0,
                runtime_crashes: 2,
            }
        );

        // Subsequent starts on the same version stay on Vulkan first even without new crashes.
        assert_eq!(
            check_at_start(root, 2, V1, (0, 0)),
            Decision {
                vulkan_first: true,
                unfinished: 0,
                runtime_crashes: 2,
            }
        );
    }

    #[test]
    fn simultaneous_crashes_deduplicate_and_expired_window_restarts_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Two slots crash within 5 s (driver reset): counts as 1 crash, not 2.
        set_active_gl(root, 1, V1, true);
        set_active_gl(root, 2, V1, true);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 1,
            }
        );
        assert_eq!(
            check_at_start(root, 2, V1, (BASE_MS + 4_999, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 1,
            }
        );

        // A crash more than 24 hours later expires the old crash and restarts at 1.
        set_active_gl(root, 1, V1, true);
        let after_window = BASE_MS + 24 * HOUR_MS + 1;
        assert_eq!(
            check_at_start(root, 1, V1, (after_window, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 1,
            }
        );

        // A second crash 5 s later within the new window promotes to Vulkan.
        set_active_gl(root, 1, V1, true);
        assert_eq!(
            check_at_start(root, 1, V1, (after_window + RUNTIME_MIN_GAP_MS, REASON_CRASH_NATIVE),),
            Decision {
                vulkan_first: true,
                unfinished: 0,
                runtime_crashes: 2,
            }
        );
    }

    #[test]
    fn startup_crash_non_native_exit_inactive_slot_reset_and_version_bump() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Startup crash (without active_gl armed yet) must NOT be counted as a runtime crash.
        record_start_in(root, V1);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 1,
                runtime_crashes: 0,
            }
        );
        clear_starts_in(root);

        // Non-native exit reason (e.g. REASON_LOW_MEMORY = 3) is ignored.
        set_active_gl(root, 1, V1, true);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS + 10_000, 3)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );

        // Slot without active_gl marker (e.g. Vulkan / explicit GL / Protocol) is ignored.
        set_active_gl(root, 1, V1, false);
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS + 20_000, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );

        // Promote via 2 runtime crashes, then verify version bump clears fallback.
        set_active_gl(root, 1, V1, true);
        check_at_start(root, 1, V1, (BASE_MS + 30_000, REASON_CRASH_NATIVE));
        set_active_gl(root, 1, V1, true);
        let promoted = check_at_start(root, 1, V1, (BASE_MS + 40_000, REASON_CRASH_NATIVE));
        assert!(promoted.vulkan_first);
        assert_eq!(
            check_at_start(root, 1, V2, (0, 0)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );

        // reset_in clears startup, runtime crashes, and all gl-active-c*.txt files.
        record_start_in(root, V1);
        set_active_gl(root, 1, V1, true);
        set_active_gl(root, 3, V1, true);
        reset_in(root);
        assert!(!starts_file(root).exists());
        assert!(!runtime_crashes_file(root).exists());
        assert!(!active_gl_file(root, 1).exists());
        assert!(!active_gl_file(root, 3).exists());
        assert_eq!(
            check_at_start(root, 1, V1, (0, 0)),
            Decision {
                vulkan_first: false,
                unfinished: 0,
                runtime_crashes: 0,
            }
        );
    }

    #[test]
    fn multi_slot_runtime_crash_recorded_while_other_slot_starting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Slot 1 survived startup on OpenGL ES, while Slot 2 is still in its startup window.
        set_active_gl(root, 1, V1, true);
        assert_eq!(record_start_in(root, V1), 1);

        // If Slot 2 crashes natively during startup (no active_gl marker yet), it only sees
        // unfinished == 1 and is not counted as a runtime crash.
        assert_eq!(
            check_at_start(root, 2, V1, (BASE_MS, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 1,
                runtime_crashes: 0,
            }
        );

        // If Slot 1 crashes natively while Slot 2's start is unfinished, Slot 1's runtime crash
        // IS still recorded.
        assert_eq!(
            check_at_start(root, 1, V1, (BASE_MS, REASON_CRASH_NATIVE)),
            Decision {
                vulkan_first: false,
                unfinished: 1,
                runtime_crashes: 1,
            }
        );
    }
}
