//! Background silent audio keep-alive policy and persistence for Android.
//!
//! Aggressive OEM background managers (Transsion's HiOS / XOS / itel OS, ColorOS, MIUI) often
//! freeze or kill active slot processes in the background even when a foreground service and
//! partial wake lock are held, unless `AudioFlinger` reports an active playback session for the
//! process. This module holds the host-testable policy, label, and data-folder persistence for
//! the near-zero-CPU `PowerSaving` silent audio keep-alive stream (`android/src/audio.rs`).

use std::path::Path;
use std::time::Duration;

/// Data-folder file storing the user's choice (`"on\n"` or `"off\n"`; absent means `Auto`).
const MODE_FILE: &str = "background-audio.txt";
/// Marker file written once an OEM background freeze is detected while a wake lock is held.
const FREEZE_SEEN_FILE: &str = "background-freeze-seen.txt";

/// A pause of at least this long, in the background with the wake lock held, means Android or the
/// phone maker's battery manager froze the process.
const FREEZE_WARN: Duration = Duration::from_secs(15);

/// User setting for the Android background silent audio keep-alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackgroundAudio {
    /// Automatically turns on for Transsion phones (Infinix, TECNO, itel) or after a background
    /// freeze is detected on any device.
    #[default]
    Auto,
    /// Always run the silent keep-alive off screen while active background work or relogin runs.
    On,
    /// Never run the silent keep-alive.
    Off,
}

impl BackgroundAudio {
    /// CLI flag / persistence representation (`"auto"`, `"on"`, `"off"`).
    #[must_use]
    pub fn arg(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Options > Application choice value (`""` for Automatic, `"on"`, `"off"`).
    #[must_use]
    pub fn option_value(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Parses a CLI flag, file value, or Options choice value (case-insensitive).
    #[must_use]
    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Some(Self::Auto),
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Reads the saved background audio mode from `root` (`Auto` if missing or invalid).
#[must_use]
pub fn load(root: &Path) -> BackgroundAudio {
    std::fs::read_to_string(root.join(MODE_FILE))
        .ok()
        .and_then(|text| BackgroundAudio::from_arg(&text))
        .unwrap_or(BackgroundAudio::Auto)
}

/// Persists `mode` in `root`: removes the file for `Auto`, writes `"on\n"` or `"off\n"` otherwise.
///
/// # Errors
/// Returns any filesystem error other than `NotFound` when removing `background-audio.txt`.
pub fn save(root: &Path, mode: BackgroundAudio) -> std::io::Result<()> {
    let path = root.join(MODE_FILE);
    match mode {
        BackgroundAudio::Auto => match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
        BackgroundAudio::On | BackgroundAudio::Off => {
            std::fs::create_dir_all(root)?;
            std::fs::write(&path, format!("{}\n", mode.arg()))
        }
    }
}

/// Whether this device has previously experienced an OEM background freeze while a wake lock was
/// held.
#[must_use]
pub fn freeze_seen(root: &Path) -> bool {
    root.join(FREEZE_SEEN_FILE).exists()
}

/// Records idempotently that an OEM background freeze was detected on this device.
pub fn note_freeze(root: &Path) {
    let path = root.join(FREEZE_SEEN_FILE);
    if path.exists() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(root).and_then(|()| std::fs::write(&path, "1\n")) {
        tracing::warn!("Couldn't record background freeze marker at {}: {e}", path.display());
    }
}

/// Whether `BackgroundAudio::Auto` arms the silent keep-alive on this device.
#[must_use]
pub fn auto_enabled(transsion_oem: bool, freeze_seen: bool) -> bool {
    transsion_oem || freeze_seen
}

/// Whether the silent audio keep-alive stream should be playing now. `mode` and `freeze_seen` read
/// files, so they're asked only where they count: an idle tab, or one while the app is on screen,
/// reads none, however often this runs.
#[must_use]
pub fn should_play_silent_audio(
    app_on_screen: bool,
    awake: bool,
    mode: impl FnOnce() -> BackgroundAudio,
    transsion_oem: impl FnOnce() -> bool,
    freeze_seen: impl FnOnce() -> bool,
) -> bool {
    if app_on_screen || !awake {
        return false;
    }
    match mode() {
        BackgroundAudio::On => true,
        BackgroundAudio::Off => false,
        BackgroundAudio::Auto => transsion_oem() || freeze_seen(),
    }
}

/// How long this process has been in the background with its wake lock held, without a break:
/// Android shouldn't pause it then, so a poll that took far longer than it should was a freeze.
/// A delay while the app is on screen, or before the lock is really held, isn't one. Times are
/// milliseconds since boot, sleep included.
#[derive(Debug, Default)]
pub struct BackgroundHold {
    on_screen: bool,
    lock_held: bool,
    since: Option<u64>,
    /// The longest stretch that ended in this poll (ms). The user opening Turu is what ends most
    /// freezes, and this process may hear of that before it looks at the clock again.
    ended: u64,
}

impl BackgroundHold {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            on_screen: false,
            lock_held: false,
            since: None,
            ended: 0,
        }
    }

    pub fn set_on_screen(&mut self, on_screen: bool, now: u64) {
        self.on_screen = on_screen;
        self.update(now);
    }

    /// The wake lock was really acquired or released.
    pub fn set_lock_held(&mut self, held: bool, now: u64) {
        self.lock_held = held;
        self.update(now);
    }

    fn update(&mut self, now: u64) {
        if self.lock_held && !self.on_screen {
            self.since.get_or_insert(now);
        } else if let Some(since) = self.since.take() {
            self.ended = self.ended.max(now.saturating_sub(since));
        }
    }

    /// A poll begins: only what comes from now on counts for it.
    pub fn begin_poll(&mut self, now: u64) {
        self.ended = 0;
        if let Some(since) = &mut self.since {
            *since = now;
        }
    }

    /// The longest stretch since the poll began.
    #[must_use]
    pub fn longest(&self, now: u64) -> Duration {
        let current = self.since.map_or(0, |since| now.saturating_sub(since));
        Duration::from_millis(self.ended.max(current))
    }
}

/// How long a poll of `poll` was paused, when that was a freeze: `stretch` is
/// [`BackgroundHold::longest`] over it.
#[must_use]
pub fn freeze(stretch: Duration, poll: Duration) -> Option<Duration> {
    let paused = stretch.saturating_sub(poll);
    (paused >= FREEZE_WARN).then_some(paused)
}

/// Label for the `Automatic` option chip/row in Options > Application.
#[must_use]
pub fn automatic_label(transsion_oem: bool, freeze_seen: bool) -> &'static str {
    if transsion_oem {
        "Automatic (On: Infinix/TECNO/itel)"
    } else if freeze_seen {
        "Automatic (On: background pause detected)"
    } else {
        "Automatic"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("turu-bg-audio-{name}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn from_arg_and_arg_round_trip() {
        assert_eq!(BackgroundAudio::from_arg(""), Some(BackgroundAudio::Auto));
        assert_eq!(BackgroundAudio::from_arg("auto"), Some(BackgroundAudio::Auto));
        assert_eq!(BackgroundAudio::from_arg("AUTO"), Some(BackgroundAudio::Auto));
        assert_eq!(BackgroundAudio::from_arg(" on \n"), Some(BackgroundAudio::On));
        assert_eq!(BackgroundAudio::from_arg("OFF"), Some(BackgroundAudio::Off));
        assert_eq!(BackgroundAudio::from_arg("maybe"), None);

        for mode in [BackgroundAudio::Auto, BackgroundAudio::On, BackgroundAudio::Off] {
            assert_eq!(BackgroundAudio::from_arg(mode.arg()), Some(mode));
            assert_eq!(BackgroundAudio::from_arg(mode.option_value()), Some(mode));
        }
        assert_eq!(BackgroundAudio::Auto.option_value(), "");
        assert_eq!(BackgroundAudio::On.option_value(), "on");
        assert_eq!(BackgroundAudio::Off.option_value(), "off");
    }

    #[test]
    fn persistence_round_trips_and_auto_removes_file() {
        let dir = temp_dir("persist");
        assert_eq!(load(&dir), BackgroundAudio::Auto);

        save(&dir, BackgroundAudio::On).expect("save On");
        assert_eq!(load(&dir), BackgroundAudio::On);
        assert!(dir.join(MODE_FILE).exists());

        save(&dir, BackgroundAudio::Off).expect("save Off");
        assert_eq!(load(&dir), BackgroundAudio::Off);

        save(&dir, BackgroundAudio::Auto).expect("save Auto");
        assert_eq!(load(&dir), BackgroundAudio::Auto);
        assert!(!dir.join(MODE_FILE).exists());

        // Saving Auto again when file is already absent is a no-op.
        save(&dir, BackgroundAudio::Auto).expect("save Auto when absent");

        // Invalid contents fall back to Auto.
        std::fs::write(dir.join(MODE_FILE), "bogus\n").expect("write invalid");
        assert_eq!(load(&dir), BackgroundAudio::Auto);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn freeze_marker_is_idempotent() {
        let dir = temp_dir("freeze");
        assert!(!freeze_seen(&dir));
        note_freeze(&dir);
        assert!(freeze_seen(&dir));
        note_freeze(&dir);
        assert!(freeze_seen(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn automatic_label_reflects_oem_and_freeze_state() {
        assert_eq!(automatic_label(false, false), "Automatic");
        assert_eq!(automatic_label(true, false), "Automatic (On: Infinix/TECNO/itel)");
        assert_eq!(automatic_label(true, true), "Automatic (On: Infinix/TECNO/itel)");
        assert_eq!(
            automatic_label(false, true),
            "Automatic (On: background pause detected)"
        );
    }

    #[test]
    fn should_play_silent_audio_matrix() {
        for mode in [BackgroundAudio::Auto, BackgroundAudio::On, BackgroundAudio::Off] {
            for (transsion, freeze) in [(false, false), (false, true), (true, false), (true, true)] {
                let got = should_play_silent_audio(false, true, || mode, || transsion, || freeze);
                let want = match mode {
                    BackgroundAudio::On => true,
                    BackgroundAudio::Off => false,
                    BackgroundAudio::Auto => transsion || freeze,
                };
                assert_eq!(got, want, "{mode:?}, transsion {transsion}, freeze {freeze}");
            }
        }
    }

    #[test]
    fn nothing_is_read_for_an_idle_or_visible_tab() {
        for (on_screen, awake) in [(true, true), (true, false), (false, false)] {
            assert!(!should_play_silent_audio(
                on_screen,
                awake,
                || unreachable!("read the mode"),
                || unreachable!("asked for the phone"),
                || unreachable!("looked for the marker"),
            ));
        }
        // The phone and the marker only where nothing else decides.
        for (mode, plays) in [(BackgroundAudio::On, true), (BackgroundAudio::Off, false)] {
            let got = should_play_silent_audio(
                false,
                true,
                || mode,
                || unreachable!("asked for the phone"),
                || unreachable!("looked for the marker"),
            );
            assert_eq!(got, plays);
        }
        assert!(should_play_silent_audio(
            false,
            true,
            || BackgroundAudio::Auto,
            || true,
            || unreachable!("looked for the marker"),
        ));
    }

    const POLL: Duration = Duration::from_secs(2);

    /// A poll from `from` to `now` (ms), with what happens in between: the freeze it shows.
    fn poll(
        hold: &mut BackgroundHold,
        from: u64,
        now: u64,
        meanwhile: impl FnOnce(&mut BackgroundHold),
    ) -> Option<u64> {
        hold.begin_poll(from);
        meanwhile(hold);
        freeze(hold.longest(now), POLL).map(|paused| paused.as_secs())
    }

    fn nothing(_: &mut BackgroundHold) {}

    fn in_background() -> BackgroundHold {
        let mut hold = BackgroundHold::new();
        hold.set_on_screen(false, 0);
        hold.set_lock_held(true, 0);
        hold
    }

    #[test]
    fn a_long_pause_in_the_background_is_a_freeze() {
        let mut hold = in_background();
        assert_eq!(poll(&mut hold, 10_000, 12_000, nothing), None);
        assert_eq!(poll(&mut hold, 12_000, 28_900, nothing), None);
        assert_eq!(poll(&mut hold, 30_000, 47_000, nothing), Some(15));
        // Only the poll counts, not how long it was in the background before.
        assert_eq!(poll(&mut hold, 100_000, 102_000, nothing), None);
        // Opening Turu ended it, heard of before the poll looked at the clock.
        let opened = |hold: &mut BackgroundHold| hold.set_on_screen(true, 160_000);
        assert_eq!(poll(&mut hold, 102_000, 160_001, opened), Some(56));
        assert_eq!(poll(&mut hold, 160_001, 190_000, nothing), None);
    }

    #[test]
    fn a_long_stretch_that_just_ended_does_not_hide_a_freeze() {
        let mut hold = in_background();
        // Ten minutes in the background, the lock let go of for a moment, then frozen for a minute
        // until Turu is opened.
        let frozen = |hold: &mut BackgroundHold| {
            hold.set_lock_held(false, 600_100);
            hold.set_lock_held(true, 600_200);
            hold.set_on_screen(true, 660_200);
        };
        assert_eq!(poll(&mut hold, 600_000, 660_201, frozen), Some(58));
        // The same just before the poll.
        let mut hold = in_background();
        hold.set_lock_held(false, 599_900);
        hold.set_lock_held(true, 599_950);
        let opened = |hold: &mut BackgroundHold| hold.set_on_screen(true, 660_000);
        assert_eq!(poll(&mut hold, 600_000, 660_001, opened), Some(58));
        assert_eq!(poll(&mut hold, 660_001, 662_001, nothing), None, "counted once");
    }

    #[test]
    fn a_delay_on_screen_or_without_the_lock_is_not_a_freeze() {
        let mut hold = in_background();
        hold.set_on_screen(true, 1_000);
        assert_eq!(poll(&mut hold, 1_000, 61_000, nothing), None);
        // On screen for most of the pause.
        let left = |hold: &mut BackgroundHold| hold.set_on_screen(false, 100_000);
        assert_eq!(poll(&mut hold, 61_000, 105_000, left), None);
        // Asked for, but not acquired until the main thread ran.
        let mut hold = BackgroundHold::new();
        assert_eq!(poll(&mut hold, 0, 60_000, nothing), None);
        let acquired = |hold: &mut BackgroundHold| hold.set_lock_held(true, 118_000);
        assert_eq!(poll(&mut hold, 60_000, 120_000, acquired), None);
        // Released.
        let released = |hold: &mut BackgroundHold| hold.set_lock_held(false, 121_000);
        assert_eq!(poll(&mut hold, 120_000, 180_000, released), None);
    }

    #[test]
    fn short_stretches_do_not_add_up() {
        let mut hold = in_background();
        let glances = |hold: &mut BackgroundHold| {
            for at in [10_000, 20_000] {
                hold.set_on_screen(true, at);
                hold.set_on_screen(false, at + 1);
            }
        };
        assert_eq!(poll(&mut hold, 0, 30_000, glances), None);
    }
}
