//! How hot the phone is, measured (docs/THERMAL_PROPOSAL.md, M0): nothing reacts to it yet.
//!
//! Each memory reading (`memory.rs`, a minute apart, in every slot) adds Android's thermal status,
//! Battery Saver and charging, so a slot's exit report shows how hot the phone was on the way to
//! the exit. The slot whose game is on screen also polls the thermal headroom forecast (30 s ahead;
//! 1.0 is where the phone reaches `SEVERE`) every [`POLL_EVERY`], and the reading sums up the polls
//! since the one before: whether the polls answer at that rate, or give `NaN` (unsupported, asked
//! too often, or a sampler gone idle between calls: unverified, which is why it's measured).
//!
//! A process that sees `SEVERE` or worse sends one warning to Sentry ("The phone got hot"), at
//! most once a day per install (the day's marker in the data folder, `thermal-reported-<date>`,
//! made by the first slot to see it), so Sentry shows how often phones get hot, not only before
//! crashes.
//!
//! The readings come from Kotlin's `Thermal` through `TuruService`'s statics; on the engine thread.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use crate::java::TuruService;

/// How often the headroom is polled while the game is on screen.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// Android's `THERMAL_STATUS_SEVERE`: from here on, the phone throttles hard.
const SEVERE: i32 = 3;
/// The day's marker, `thermal-reported-<YYYY-MM-DD>` in the data folder (the local date): the
/// slot that makes it sends the day's warning.
const REPORTED_PREFIX: &str = "thermal-reported-";

/// The headroom polls since the last reading.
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

/// Each turn of the engine loop: polls the headroom every [`POLL_EVERY`] while the game is drawn
/// (`drawn`: the slot has a surface and isn't in Headless Mode).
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
        if let Some(headroom) =
            crate::notify::with_service(|env| TuruService::thermal_headroom(env))
        {
            state.polls.add(headroom);
        }
        // The status too, while drawn: a minute apart could miss a short `SEVERE`.
        if let Some(status) = status() {
            check_severe(state, status);
        }
    });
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
        format!(
            "thermal {}, {headroom}{}{}",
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
    let summary = format!(
        "thermal status {}, {}, up {} min{}{}",
        status_name(Some(status)),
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
