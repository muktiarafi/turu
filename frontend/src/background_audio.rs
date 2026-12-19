//! Background silent audio keep-alive policy and persistence for Android.
//!
//! Aggressive OEM background managers (Transsion's HiOS / XOS / itel OS, ColorOS, MIUI) often
//! freeze or kill active slot processes in the background even when a foreground service and
//! partial wake lock are held, unless `AudioFlinger` reports an active playback session for the
//! process. This module holds the host-testable policy, label, and data-folder persistence for
//! the near-zero-CPU `PowerSaving` silent audio keep-alive stream (`android/src/audio.rs`).

use std::path::Path;

/// Data-folder file storing the user's choice (`"on\n"` or `"off\n"`; absent means `Auto`).
const MODE_FILE: &str = "background-audio.txt";
/// Marker file written once an OEM background freeze is detected while a wake lock is held.
const FREEZE_SEEN_FILE: &str = "background-freeze-seen.txt";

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

/// Inputs that determine whether the silent audio keep-alive stream should be active right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepAliveInputs {
    pub mode: BackgroundAudio,
    pub transsion_oem: bool,
    pub freeze_seen: bool,
    pub app_on_screen: bool,
    pub awake: bool,
}

/// Whether `BackgroundAudio::Auto` arms the silent keep-alive on this device.
#[must_use]
pub fn auto_enabled(transsion_oem: bool, freeze_seen: bool) -> bool {
    transsion_oem || freeze_seen
}

/// Whether the silent audio keep-alive stream should be playing now.
#[must_use]
pub fn should_play_silent_audio(inputs: KeepAliveInputs) -> bool {
    if inputs.app_on_screen || !inputs.awake {
        return false;
    }
    match inputs.mode {
        BackgroundAudio::On => true,
        BackgroundAudio::Off => false,
        BackgroundAudio::Auto => auto_enabled(inputs.transsion_oem, inputs.freeze_seen),
    }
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
            for transsion_oem in [false, true] {
                for freeze_seen in [false, true] {
                    for app_on_screen in [false, true] {
                        for awake in [false, true] {
                            let inputs = KeepAliveInputs {
                                mode,
                                transsion_oem,
                                freeze_seen,
                                app_on_screen,
                                awake,
                            };
                            let got = should_play_silent_audio(inputs);
                            let want = if app_on_screen || !awake {
                                false
                            } else {
                                match mode {
                                    BackgroundAudio::On => true,
                                    BackgroundAudio::Off => false,
                                    BackgroundAudio::Auto => transsion_oem || freeze_seen,
                                }
                            };
                            assert_eq!(got, want, "inputs: {inputs:?}");
                        }
                    }
                }
            }
        }
    }
}
