//! How hot the phone is, measured (docs/THERMAL_PROPOSAL.md, M0), and the slot on screen drawing
//! more lightly while it's hot (M1).
//!
//! Each memory reading (`memory.rs`, a minute apart, in every slot) adds Android's thermal status,
//! Battery Saver, charging and the cooling level, so a slot's exit report shows how hot the phone
//! was on the way to the exit. While a slot is on screen the shell polls the thermal headroom
//! forecast (30 s ahead; 1.0 is where the phone reaches `SEVERE`) every 5 s and sends it with the
//! cooling level ([`shell_said`]); the reading sums up those polls since the one before: whether
//! they answer at that rate, or give `NaN` (unsupported, asked too often, or a sampler gone idle
//! between calls: unverified, which is why it's measured).
//!
//! The cooling level (`turu_frontend::cooling`, worked out by the shell) starts an episode: the
//! render scale at least the level's Performance mode ([`performance`]) and frame interpolation
//! off, neither saved, until the level is back to none; a setting the user changes meanwhile is
//! theirs until then ([`user_changed`]). While an episode is on the graphics tips don't count
//! (`screen.rs`), so a phone drawn lightly for heat isn't offered Performance mode for good.
//!
//! A process that sees `SEVERE` or worse sends one warning to Sentry ("The phone got hot"), at
//! most once a day per install (the day's marker in the data folder, `thermal-reported-<date>`,
//! made by the first slot to see it), so Sentry shows how often phones get hot, not only before
//! crashes.
//!
//! The readings come from Kotlin's `Thermal` through `TuruService`'s statics; on the engine thread.
//! The episode is read and changed from any thread (the user's settings come from Options).

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use turu_frontend::cooling::{Change, CoolingLevel, Episode, Lever, Lightens, Switch, Switches};

use crate::java::TuruService;

/// How often the status is read while the game is on screen.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// Android's `THERMAL_STATUS_SEVERE`: from here on, the phone throttles hard.
const SEVERE: i32 = 3;
/// The day's marker, `thermal-reported-<YYYY-MM-DD>` in the data folder (the local date): the
/// slot that makes it sends the day's warning.
const REPORTED_PREFIX: &str = "thermal-reported-";

/// The shell's headroom polls since the last reading.
#[derive(Default)]
struct Polls {
    last: Option<Instant>,
    count: u32,
    nan: u32,
    min: f32,
    max: f32,
    latest: Option<f32>,
}

impl Polls {
    fn add(&mut self, headroom: f32) {
        self.count += 1;
        if headroom.is_nan() {
            self.nan += 1;
            return;
        }
        if self.latest.is_none() || headroom < self.min {
            self.min = headroom;
        }
        if self.latest.is_none() || headroom > self.max {
            self.max = headroom;
        }
        self.latest = Some(headroom);
    }

    /// The polls since the last reading, as the reading writes them.
    fn summary(&self) -> String {
        if self.count == 0 {
            return "headroom not polled".to_owned();
        }
        let nan = if self.nan == 0 {
            String::new()
        } else {
            format!(", {} NaN", self.nan)
        };
        match self.latest {
            Some(latest) => format!(
                "headroom {latest:.2} ({:.2}-{:.2}, {} polls{nan})",
                self.min, self.max, self.count
            ),
            None => format!("headroom NaN ({} polls)", self.count),
        }
    }
}

struct State {
    /// When the process started measuring (its engine's start), for the warning's uptime.
    started: Instant,
    polls: Polls,
    /// The last day (`YYYY-MM-DD`) this process sent its warning or found it sent.
    reported: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        started: Instant::now(),
        polls: Polls::default(),
        reported: None,
    });
}

/// Each turn of the engine loop: reads the status every [`POLL_EVERY`] while the game is drawn
/// (`drawn`: the slot has a surface and isn't in Headless Mode), as a minute apart could miss a
/// short `SEVERE`.
pub fn tick(drawn: bool) {
    STATE.with_borrow_mut(|state| {
        let now = Instant::now();
        if !drawn
            || state
                .polls
                .last
                .is_some_and(|last| now.duration_since(last) < POLL_EVERY)
        {
            return;
        }
        state.polls.last = Some(now);
        if let Some(status) = status() {
            check_severe(state, status);
        }
    });
}

/// The slot's cooling episode, and the lowest Performance mode it draws at ([`performance`]).
static EPISODE: Mutex<Episode> = Mutex::new(Episode::new());
static PERFORMANCE: AtomicU8 = AtomicU8::new(0);
/// Whether an episode is on ([`cooling`], read each frame).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether the episode is Battery Saver's alone (the phone isn't hot), for Options' rows.
static BATTERY_SAVER: AtomicBool = AtomicBool::new(false);
/// The level and Battery Saver the shell said last, as Options' switches let them through: a
/// switch turned off here takes its part away at once ([`switch_off`]).
static SAID: Mutex<(CoolingLevel, bool)> = Mutex::new((CoolingLevel::None, false));

/// The shell's thermal message (`ToClient::Thermal`), on the engine thread: the cooling level, Battery
/// Saver, and the headroom it polled (thousandths).
pub fn shell_said(level: CoolingLevel, battery_saver: bool, headroom_milli: Option<u32>) {
    STATE.with_borrow_mut(|state| {
        state
            .polls
            .add(headroom_milli.map_or(f32::NAN, |milli| milli as f32 / 1000.0));
    });
    // A poll the shell sent as the slot was letting go of the screen: not drawn, nothing to lighten
    // ([`off_screen`] ended the episode).
    let drawn = crate::screen::SCREEN.with_borrow(|screen| {
        screen
            .as_ref()
            .is_some_and(crate::screen::Screen::has_surface)
    });
    if drawn {
        // The shell filtered it by Options' switches, but a switch turned off here since then
        // ([`switch_off`]) must not come back with this late message.
        let root = turu_bot::paths::Paths::new().root;
        let (level, battery_saver) = Switches::read(&root).filter(level, battery_saver);
        *SAID.lock().unwrap_or_else(|e| e.into_inner()) = (level, battery_saver);
        set_level(level, battery_saver);
    }
}

/// Options turned `switch` off, on the engine thread: its part of the episode ends now, not at the
/// shell's next poll (which leaves it out from then on). Turned on, the next poll brings it back.
pub fn switch_off(switch: Switch) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    match switch {
        Switch::Hot => said.0 = CoolingLevel::None,
        Switch::BatterySaver => said.1 = false,
    }
    let drawn = crate::screen::SCREEN.with_borrow(|screen| {
        screen
            .as_ref()
            .is_some_and(crate::screen::Screen::has_surface)
    });
    if drawn {
        set_level(said.0, said.1);
    }
}

/// The slot let go of the screen: nothing is drawn, so its episode ends (the shell says the level
/// again when it's back on screen).
pub fn off_screen() {
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = (CoolingLevel::None, false);
    set_level(CoolingLevel::None, false);
}

fn set_level(level: CoolingLevel, battery_saver: bool) {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    match episode.set(level, battery_saver) {
        Change::None => {}
        Change::Level => {
            tracing::info!(
                "Cooling: drawing at {:?} ({})",
                episode.level(),
                if battery_saver && level < CoolingLevel::Warm {
                    "Battery Saver is on"
                } else {
                    "the phone is hot"
                }
            );
            if episode.holds(Lever::FrameInterpolation) {
                ruffle_core::frame_interpolation::set_enabled(false);
            }
        }
        Change::Ended {
            restore_interpolation,
        } => {
            tracing::info!("Cooling: over, the settings as they were");
            if restore_interpolation {
                ruffle_core::frame_interpolation::set_enabled(crate::user_interpolation());
            }
        }
    }
    PERFORMANCE.store(episode.performance(), Ordering::Relaxed);
    ACTIVE.store(episode.active(), Ordering::Relaxed);
    BATTERY_SAVER.store(
        episode.active() && level == CoolingLevel::None,
        Ordering::Relaxed,
    );
}

/// The user changed `lever`'s setting (Options, the graphics tips): theirs for the rest of the
/// episode.
pub fn user_changed(lever: Lever) {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    release(&mut episode, lever);
}

/// The user turned frame interpolation on or off: released and set under the episode's lock, so an
/// episode starting meanwhile can't undo it, nor it the episode's.
pub fn user_set_interpolation(on: bool) {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    release(&mut episode, Lever::FrameInterpolation);
    ruffle_core::frame_interpolation::set_enabled(on);
}

fn release(episode: &mut Episode, lever: Lever) {
    if episode.release(lever) {
        tracing::info!("Cooling: {lever:?} is the user's again");
    }
    PERFORMANCE.store(episode.performance(), Ordering::Relaxed);
}

/// What cooling changes of the drawing now: the render scale where its Performance mode is above
/// the user's, frame interpolation where the user's is on and cooling holds it off.
pub fn lightens() -> Lightens {
    let episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    Lightens {
        render_scale: episode.performance() > crate::performance(),
        interpolation: episode.holds(Lever::FrameInterpolation) && crate::user_interpolation(),
        battery_saver: BATTERY_SAVER.load(Ordering::Relaxed),
    }
}

/// The lowest Performance mode cooling draws at now (0 off, 1 balanced, 2 fast).
pub fn performance() -> u8 {
    PERFORMANCE.load(Ordering::Relaxed)
}

/// Whether an episode is on (the slot draws more lightly, or would if the user hadn't taken back
/// the settings).
pub fn cooling() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// For a memory reading: the thermal status, the headroom polls since the last reading, charging
/// and Battery Saver. Starts the next polls' count.
pub fn reading() -> String {
    STATE.with_borrow_mut(|state| {
        let status = status();
        if let Some(status) = status {
            check_severe(state, status);
        }
        let headroom = state.polls.summary();
        state.polls = Polls {
            last: state.polls.last,
            ..Polls::default()
        };
        let charging = crate::notify::with_service(|env| TuruService::charging(env));
        let saver = crate::notify::with_service(|env| TuruService::power_save(env));
        let cooling = match EPISODE.lock().unwrap_or_else(|e| e.into_inner()).level() {
            CoolingLevel::None => "",
            CoolingLevel::Warm => ", cooling warm",
            CoolingLevel::Hot => ", cooling hot",
        };
        format!(
            "thermal {}, {headroom}{cooling}{}{}",
            status_name(status),
            match charging {
                Some(true) => ", charging",
                _ => "",
            },
            match saver {
                Some(true) => ", Battery Saver on",
                _ => "",
            },
        )
    })
}

/// Android's thermal status, `None` before Android 10 (or when the call failed).
fn status() -> Option<i32> {
    crate::notify::with_service(|env| TuruService::thermal_status(env))
        .filter(|status| *status >= 0)
}

/// `PowerManager.THERMAL_STATUS_*`'s name.
fn status_name(status: Option<i32>) -> &'static str {
    match status {
        None => "n/a",
        Some(0) => "none",
        Some(1) => "light",
        Some(2) => "moderate",
        Some(3) => "SEVERE",
        Some(4) => "CRITICAL",
        Some(5) => "EMERGENCY",
        Some(6) => "SHUTDOWN",
        Some(_) => "unknown",
    }
}

/// At `SEVERE` or worse: the day's warning to Sentry, once a day across the slots.
fn check_severe(state: &mut State, status: i32) {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if status < SEVERE || state.reported.as_deref() == Some(today.as_str()) {
        return;
    }
    tracing::warn!(
        "The phone is hot: thermal status {}",
        status_name(Some(status))
    );
    state.reported = Some(today.clone());
    if !claim_day(&today) {
        return;
    }
    let charging = crate::notify::with_service(|env| TuruService::charging(env)) == Some(true);
    let saver = crate::notify::with_service(|env| TuruService::power_save(env)) == Some(true);
    let on_screen = crate::screen::SCREEN.with_borrow(|screen| {
        screen
            .as_ref()
            .is_some_and(crate::screen::Screen::has_surface)
    });
    let summary = format!(
        "thermal status {}, {}, {}, up {} min{}{}",
        status_name(Some(status)),
        if on_screen { "on screen" } else { "off screen" },
        state.polls.summary(),
        state.started.elapsed().as_secs() / 60,
        if charging { ", charging" } else { "" },
        if saver { ", Battery Saver on" } else { "" },
    );
    crate::notify::with_service(|env| {
        let summary = env.new_string(&summary)?;
        TuruService::phone_hot(env, &summary)
    });
}

/// Makes the day's marker; true when this process made it (no other slot sent today's warning).
/// Other days' markers are removed.
fn claim_day(today: &str) -> bool {
    let root = turu_bot::paths::Paths::new().root;
    let marker = root.join(format!("{REPORTED_PREFIX}{today}"));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return false,
        // Without a marker, warn anyway: at worst a second warning that day.
        Err(e) => tracing::warn!("Couldn't make {}: {e}", marker.display()),
    }
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(REPORTED_PREFIX) && entry.path() != marker {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polls_sum_up_their_range_and_nan() {
        let mut polls = Polls::default();
        assert_eq!(polls.summary(), "headroom not polled");
        polls.add(f32::NAN);
        assert_eq!(polls.summary(), "headroom NaN (1 polls)");
        polls.add(0.6);
        polls.add(0.4);
        polls.add(0.5);
        assert_eq!(polls.summary(), "headroom 0.50 (0.40-0.60, 4 polls, 1 NaN)");
    }

    #[test]
    fn statuses_are_named() {
        assert_eq!(status_name(None), "n/a");
        assert_eq!(status_name(Some(2)), "moderate");
        assert_eq!(status_name(Some(3)), "SEVERE");
        assert_eq!(status_name(Some(9)), "unknown");
    }
}
