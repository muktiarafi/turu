//! Cooling down on a hot phone (docs/THERMAL_PROPOSAL.md, M1), with no Android in it.
//!
//! [`Cooling`] turns the phone's thermal readings (Android's thermal status, the headroom
//! forecast) into a [`CoolingLevel`]: up at once, down one step at a time once that step's exit
//! condition has held for [`HOLD`] without a break. The Android shell runs it and sends the level
//! to the slot on screen, which draws more lightly while it's on.
//!
//! [`Episode`] is the slot's side: from the level the slot is told and Battery Saver, the levers it
//! holds (the render scale, frame interpolation), and the ones the user took back meanwhile (a
//! change of that setting during an episode wins until the episode ends).
//!
//! [`Switches`] are Options > Application's Cool Down When Hot and Draw Lightly in Battery Saver
//! (M2), and [`Notices`] the shell's note of when to tell the user ([`CoolingNotice`]).

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a level's exit condition must hold before it steps down.
pub const HOLD: Duration = Duration::from_secs(60);
/// Readings further apart than this (nothing on screen, the app in the background) start the hold
/// again: it must hold while watched.
pub const GAP: Duration = Duration::from_secs(15);

/// Android's `THERMAL_STATUS_LIGHT`, `_MODERATE` and `_SEVERE`.
const LIGHT: u32 = 1;
const MODERATE: u32 = 2;
const SEVERE: u32 = 3;

/// How much lighter the slot on screen draws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "snake_case"))]
#[serde(rename_all = "snake_case")]
#[repr(C)]
pub enum CoolingLevel {
    #[default]
    None,
    /// The render scale at least Balanced, no frame interpolation.
    Warm,
    /// The render scale at Fast, no frame interpolation.
    Hot,
}

impl CoolingLevel {
    /// The lowest Performance mode it draws at (0 off, 1 balanced, 2 fast).
    pub fn performance(self) -> u8 {
        self as u8
    }

    fn down(self) -> Self {
        match self {
            Self::Hot => Self::Warm,
            _ => Self::None,
        }
    }
}

/// The headroom (1.0: the phone reaches `SEVERE`) from which each level begins and below which it
/// may end. Guesses until M0's readings, or the phone's own thresholds on Android 15 and later.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// `Warm` ends below this.
    pub warm_exit: f32,
    /// `Warm` begins here; `Hot` ends below it.
    pub warm: f32,
    /// `Hot` begins here.
    pub hot: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            warm_exit: 0.75,
            warm: 0.85,
            hot: 0.95,
        }
    }
}

impl Thresholds {
    /// From the phone's own headroom at `LIGHT`, `MODERATE` and `SEVERE`
    /// (`PowerManager.getThermalHeadroomThresholds`, Android 15+); the guesses where they're missing
    /// or out of order.
    pub fn from_phone(light: Option<f32>, moderate: Option<f32>, severe: Option<f32>) -> Self {
        let guess = Self::default();
        let usable = |value: Option<f32>| value.filter(|v| v.is_finite() && *v > 0.0);
        let (Some(moderate), Some(severe)) = (usable(moderate), usable(severe)) else {
            return guess;
        };
        if moderate >= severe {
            return guess;
        }
        let warm_exit = usable(light)
            .filter(|light| *light < moderate)
            .unwrap_or(moderate * 0.9);
        // `SEVERE` itself: the forecast already looks 30 s ahead. (A share of it could fall below
        // `MODERATE`'s: the emulator's are 0.97 and 1.0.)
        Self {
            warm_exit,
            warm: moderate,
            hot: severe,
        }
    }
}

/// The phone's thermal readings at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// Android's thermal status (0 none to 6 shutdown); `None` before Android 10.
    pub status: Option<u32>,
    /// The headroom forecast; `None` when the phone gave none (`NaN`, before Android 11).
    pub headroom: Option<f32>,
}

impl Reading {
    /// A reading as Android gives it: a status below 0 and a `NaN` headroom are none.
    pub fn from_android(status: i32, headroom: f32) -> Self {
        Self {
            status: u32::try_from(status).ok(),
            headroom: Some(headroom).filter(|h| h.is_finite()),
        }
    }

    /// The level this reading asks for, going up.
    fn asks(&self, thresholds: &Thresholds) -> CoolingLevel {
        let status = self.status.unwrap_or(0);
        let headroom = self.headroom.unwrap_or(0.0);
        if status >= SEVERE || headroom >= thresholds.hot {
            CoolingLevel::Hot
        } else if status >= MODERATE || headroom >= thresholds.warm {
            CoolingLevel::Warm
        } else {
            CoolingLevel::None
        }
    }

    /// Whether `level` may step down: the status and the headroom are both below it (no headroom
    /// is no reason to stay).
    fn lets_go_of(&self, level: CoolingLevel, thresholds: &Thresholds) -> bool {
        let status = self.status.unwrap_or(0);
        let below = |line: f32| self.headroom.is_none_or(|h| h < line);
        match level {
            CoolingLevel::None => false,
            CoolingLevel::Warm => status <= LIGHT && below(thresholds.warm_exit),
            CoolingLevel::Hot => status <= MODERATE && below(thresholds.warm),
        }
    }
}

/// The cooling level from the phone's readings.
#[derive(Debug, Default)]
pub struct Cooling {
    pub thresholds: Thresholds,
    level: CoolingLevel,
    /// Since when the level's exit condition has held.
    letting_go: Option<Instant>,
    /// The last reading's time.
    last: Option<Instant>,
}

impl Cooling {
    pub fn new(thresholds: Thresholds) -> Self {
        Self {
            thresholds,
            ..Self::default()
        }
    }

    pub fn level(&self) -> CoolingLevel {
        self.level
    }

    /// The level after `reading` at `now`. Call it on each reading and on a clock (the readings
    /// come only on a change of status), so a level held long enough steps down.
    pub fn update(&mut self, now: Instant, reading: Reading) -> CoolingLevel {
        if self.last.is_some_and(|last| now.duration_since(last) > GAP) {
            self.letting_go = None;
        }
        self.last = Some(now);
        let asks = reading.asks(&self.thresholds);
        if asks > self.level {
            self.level = asks;
            self.letting_go = None;
        } else if reading.lets_go_of(self.level, &self.thresholds) {
            let since = *self.letting_go.get_or_insert(now);
            if now.duration_since(since) >= HOLD {
                self.level = self.level.down();
                // The next step down waits a whole hold of its own.
                self.letting_go = None;
            }
        } else {
            self.letting_go = None;
        }
        self.level
    }
}

/// A setting cooling lightens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lever {
    /// Performance mode's render scale.
    RenderScale,
    FrameInterpolation,
}

/// What an [`Episode::set`] changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Nothing.
    None,
    /// An episode began, or its level changed.
    Level,
    /// The episode ended: the levers still held go back to the user's settings
    /// (`restore_interpolation`: cooling still held frame interpolation).
    Ended { restore_interpolation: bool },
}

/// A slot's cooling episode: the level it draws at and the levers the user took back.
#[derive(Debug, Default)]
pub struct Episode {
    level: CoolingLevel,
    released_scale: bool,
    released_interpolation: bool,
}

impl Episode {
    pub const fn new() -> Self {
        Self {
            level: CoolingLevel::None,
            released_scale: false,
            released_interpolation: false,
        }
    }

    /// The level to draw at: the phone's, at least `Warm` while Battery Saver asks for it.
    pub fn set(&mut self, level: CoolingLevel, battery_saver: bool) -> Change {
        let level = if battery_saver {
            level.max(CoolingLevel::Warm)
        } else {
            level
        };
        if level == self.level {
            return Change::None;
        }
        self.level = level;
        if level == CoolingLevel::None {
            // Ended: what the user took back goes with it.
            let restore_interpolation = !self.released_interpolation;
            self.released_scale = false;
            self.released_interpolation = false;
            return Change::Ended { restore_interpolation };
        }
        Change::Level
    }

    /// The level drawn at (`None` outside an episode).
    pub fn level(&self) -> CoolingLevel {
        self.level
    }

    /// Whether an episode is on.
    pub fn active(&self) -> bool {
        self.level != CoolingLevel::None
    }

    /// The user changed `lever`'s setting: theirs until the episode ends. Whether cooling held it.
    pub fn release(&mut self, lever: Lever) -> bool {
        let held = self.holds(lever);
        if !self.active() {
            return false;
        }
        match lever {
            Lever::RenderScale => self.released_scale = true,
            Lever::FrameInterpolation => self.released_interpolation = true,
        }
        held
    }

    /// Whether cooling holds `lever` now.
    pub fn holds(&self, lever: Lever) -> bool {
        self.active()
            && match lever {
                Lever::RenderScale => !self.released_scale,
                Lever::FrameInterpolation => !self.released_interpolation,
            }
    }

    /// The lowest Performance mode cooling draws at now (0 when it doesn't hold the render scale).
    pub fn performance(&self) -> u8 {
        if self.holds(Lever::RenderScale) {
            self.level.performance()
        } else {
            0
        }
    }
}

/// Options > Application's two switches, on by default: each is off while its file is in the data
/// folder (read by the shell at each reading, and by Options).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    /// Cool Down When Hot.
    pub hot: bool,
    /// Draw Lightly in Battery Saver.
    pub battery_saver: bool,
}

/// One of the [`Switches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Hot,
    BatterySaver,
}

impl Switch {
    /// Its file in the data folder, there while it's off.
    pub fn off_file(self) -> &'static str {
        match self {
            Self::Hot => "turu-cooling-off.txt",
            Self::BatterySaver => "turu-battery-saver-off.txt",
        }
    }

    /// Its label in Options > Application.
    pub fn label(self) -> &'static str {
        match self {
            Self::Hot => "Cool Down When Hot",
            Self::BatterySaver => "Draw Lightly in Battery Saver",
        }
    }
}

impl Switches {
    /// The switches as saved in `root` (the data folder).
    pub fn read(root: &Path) -> Self {
        let on = |switch: Switch| !root.join(switch.off_file()).exists();
        Self {
            hot: on(Switch::Hot),
            battery_saver: on(Switch::BatterySaver),
        }
    }

    /// Saves `switch` in `root`: off writes its file, on removes it.
    pub fn save(root: &Path, switch: Switch, on: bool) -> std::io::Result<()> {
        let path = root.join(switch.off_file());
        if on {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            }
        } else {
            std::fs::write(&path, "off\n")
        }
    }

    /// The phone's level and Battery Saver as cooling takes them: nothing from a switch that's off.
    pub fn filter(self, level: CoolingLevel, battery_saver: bool) -> (CoolingLevel, bool) {
        (
            if self.hot { level } else { CoolingLevel::None },
            battery_saver && self.battery_saver,
        )
    }
}

/// What the shell tells the user as cooling begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoolingNotice {
    /// The phone is hot (each episode).
    Hot,
    /// Battery Saver is on (the first time only).
    BatterySaver,
}

impl CoolingNotice {
    pub fn title(self) -> &'static str {
        match self {
            Self::Hot => "The phone is hot",
            Self::BatterySaver => "Battery Saver is on",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Hot => "Turu is drawing more lightly until it cools. Your settings are unchanged.",
            Self::BatterySaver => "Turu is drawing more lightly while it's on. Your settings are unchanged.",
        }
    }

    /// The switch that turns it off, which its Options button finds.
    pub fn switch(self) -> Switch {
        match self {
            Self::Hot => Switch::Hot,
            Self::BatterySaver => Switch::BatterySaver,
        }
    }
}

/// The shell's note of the episode, for its notices: heat is told once until the phone cools (a
/// tab switch starts the slot's episode again, and Cool Down When Hot turned off and on again
/// doesn't tell it again), and Battery Saver only the first time ever (`told_saver`, kept by the
/// caller), as it may stay on for days. A notice whose cause ends (or is switched off) is withdrawn.
#[derive(Debug, Default)]
pub struct Notices {
    active: bool,
    told_hot: bool,
    /// The notice last shown, while its cause holds.
    shown: Option<CoolingNotice>,
}

/// What [`Notices::update`] says to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Nothing,
    Show(CoolingNotice),
    /// The notice shown no longer holds (its cause is over or switched off): it goes if still up.
    Withdraw,
}

impl Notices {
    pub const fn new() -> Self {
        Self {
            active: false,
            told_hot: false,
            shown: None,
        }
    }

    /// `phone`: the phone's level; `level` and `battery_saver`: as the slot is told them (after
    /// [`Switches::filter`]).
    pub fn update(&mut self, phone: CoolingLevel, level: CoolingLevel, battery_saver: bool, told_saver: bool) -> Told {
        if phone == CoolingLevel::None {
            self.told_hot = false;
        }
        let active = level != CoolingLevel::None || battery_saver;
        let began = active && !self.active;
        self.active = active;
        let gone = match self.shown {
            Some(CoolingNotice::Hot) => level == CoolingLevel::None,
            Some(CoolingNotice::BatterySaver) => !battery_saver,
            None => false,
        };
        if gone {
            self.shown = None;
        }
        if level != CoolingLevel::None && !self.told_hot {
            self.told_hot = true;
            self.shown = Some(CoolingNotice::Hot);
            return Told::Show(CoolingNotice::Hot);
        }
        if began && level == CoolingLevel::None && !told_saver {
            self.shown = Some(CoolingNotice::BatterySaver);
            return Told::Show(CoolingNotice::BatterySaver);
        }
        if gone { Told::Withdraw } else { Told::Nothing }
    }

    /// Whether an episode is on.
    pub fn active(&self) -> bool {
        self.active
    }
}

/// What cooling changes of a slot's drawing now, for Options' rows: the render scale (cooling's
/// Performance mode is above the user's), frame interpolation (the user's is on and cooling holds
/// it off), and why (Battery Saver, or the phone's heat).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lightens {
    pub render_scale: bool,
    pub interpolation: bool,
    pub battery_saver: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(status: u32, headroom: Option<f32>) -> Reading {
        Reading {
            status: Some(status),
            headroom,
        }
    }

    #[test]
    fn goes_up_at_once() {
        let mut cooling = Cooling::default();
        let t0 = Instant::now();
        assert_eq!(cooling.update(t0, reading(0, Some(0.4))), CoolingLevel::None);
        assert_eq!(cooling.update(t0, reading(2, Some(0.4))), CoolingLevel::Warm);
        assert_eq!(cooling.update(t0, reading(0, Some(0.96))), CoolingLevel::Hot);
        let mut cooling = Cooling::default();
        assert_eq!(cooling.update(t0, reading(3, None)), CoolingLevel::Hot);
    }

    /// Feeds `reading` every 5 s from `from` (exclusive) to `to` (inclusive), as the shell polls;
    /// the level after.
    fn feed(cooling: &mut Cooling, from: Instant, to: Instant, reading: Reading) -> CoolingLevel {
        let mut at = from;
        while at < to {
            at = (at + Duration::from_secs(5)).min(to);
            cooling.update(at, reading);
        }
        cooling.level()
    }

    #[test]
    fn steps_down_one_level_per_hold() {
        let mut cooling = Cooling::default();
        let t0 = Instant::now();
        cooling.update(t0, reading(3, None));
        let cool = reading(0, Some(0.3));
        let s = |secs| t0 + Duration::from_secs(secs);
        // The hold starts at the first cool reading (5 s).
        assert_eq!(feed(&mut cooling, t0, s(60), cool), CoolingLevel::Hot);
        assert_eq!(feed(&mut cooling, s(60), s(65), cool), CoolingLevel::Warm);
        // The next step waits a hold of its own.
        assert_eq!(feed(&mut cooling, s(65), s(125), cool), CoolingLevel::Warm);
        assert_eq!(feed(&mut cooling, s(125), s(130), cool), CoolingLevel::None);
    }

    #[test]
    fn a_reading_that_breaks_the_hold_starts_it_again() {
        let mut cooling = Cooling::default();
        let t0 = Instant::now();
        cooling.update(t0, reading(2, None));
        let cool = reading(0, Some(0.3));
        let s = |secs| t0 + Duration::from_secs(secs);
        feed(&mut cooling, t0, s(35), cool);
        // Still warm enough to stay: between the exit line and the entry line.
        assert_eq!(cooling.update(s(40), reading(0, Some(0.8))), CoolingLevel::Warm);
        // The hold starts again at 45 s.
        assert_eq!(feed(&mut cooling, s(40), s(100), cool), CoolingLevel::Warm);
        assert_eq!(feed(&mut cooling, s(100), s(105), cool), CoolingLevel::None);
    }

    #[test]
    fn a_gap_in_the_readings_starts_the_hold_again() {
        let mut cooling = Cooling::default();
        let t0 = Instant::now();
        cooling.update(t0, reading(2, None));
        let cool = reading(0, Some(0.3));
        cooling.update(t0 + Duration::from_secs(5), cool);
        // Back after two minutes away: the hold starts now.
        let back = t0 + Duration::from_secs(125);
        assert_eq!(cooling.update(back, cool), CoolingLevel::Warm);
        assert_eq!(
            feed(&mut cooling, back, back + HOLD - Duration::from_secs(5), cool),
            CoolingLevel::Warm
        );
        assert_eq!(feed(&mut cooling, back, back + HOLD, cool), CoolingLevel::None);
    }

    #[test]
    fn no_headroom_is_no_reason_to_stay() {
        let mut cooling = Cooling::default();
        let t0 = Instant::now();
        cooling.update(t0, reading(2, None));
        let no_headroom = Reading::from_android(1, f32::NAN);
        assert_eq!(no_headroom.headroom, None);
        cooling.update(t0, no_headroom);
        assert_eq!(feed(&mut cooling, t0, t0 + HOLD, no_headroom), CoolingLevel::None);
        // Nor before Android 10: no status either.
        let mut cooling = Cooling::default();
        cooling.update(t0, reading(0, Some(0.9)));
        let nothing = Reading::from_android(-1, f32::NAN);
        cooling.update(t0, nothing);
        assert_eq!(feed(&mut cooling, t0, t0 + HOLD, nothing), CoolingLevel::None);
    }

    #[test]
    fn the_phones_thresholds_replace_the_guesses() {
        let thresholds = Thresholds::from_phone(Some(0.6), Some(0.8), Some(1.0));
        assert_eq!(
            thresholds,
            Thresholds {
                warm_exit: 0.6,
                warm: 0.8,
                hot: 1.0
            }
        );
        // The emulator's (Android 16): the levels keep their order.
        let emulator = Thresholds::from_phone(Some(0.933), Some(0.967), Some(1.0));
        assert!(emulator.warm_exit < emulator.warm && emulator.warm < emulator.hot);
        assert_eq!(
            Thresholds::from_phone(None, Some(0.8), Some(f32::NAN)),
            Thresholds::default()
        );
        assert_eq!(
            Thresholds::from_phone(None, Some(1.0), Some(0.8)),
            Thresholds::default()
        );
        let without_light = Thresholds::from_phone(None, Some(0.8), Some(1.0));
        assert!((without_light.warm_exit - 0.72).abs() < 1e-6);
    }

    #[test]
    fn battery_saver_draws_at_least_warm() {
        let mut episode = Episode::default();
        assert_eq!(episode.set(CoolingLevel::None, true), Change::Level);
        assert_eq!(episode.level(), CoolingLevel::Warm);
        assert_eq!(episode.set(CoolingLevel::Hot, true), Change::Level);
        assert_eq!(episode.set(CoolingLevel::None, true), Change::Level);
        assert_eq!(episode.level(), CoolingLevel::Warm);
        assert_eq!(
            episode.set(CoolingLevel::None, false),
            Change::Ended {
                restore_interpolation: true
            }
        );
        assert!(!episode.active());
    }

    #[test]
    fn the_user_takes_a_lever_back_until_the_episode_ends() {
        let mut episode = Episode::default();
        episode.set(CoolingLevel::Hot, false);
        assert_eq!(episode.performance(), 2);
        assert!(episode.holds(Lever::FrameInterpolation));
        assert!(episode.release(Lever::RenderScale));
        assert_eq!(episode.performance(), 0);
        assert!(episode.holds(Lever::FrameInterpolation));
        // Released for the rest of the episode, whatever its level does.
        episode.set(CoolingLevel::Warm, false);
        assert_eq!(episode.performance(), 0);
        assert_eq!(
            episode.set(CoolingLevel::None, false),
            Change::Ended {
                restore_interpolation: true
            }
        );
        assert!(!episode.holds(Lever::FrameInterpolation));
        // A new episode holds both again.
        episode.set(CoolingLevel::Warm, false);
        assert_eq!(episode.performance(), 1);
        assert!(episode.holds(Lever::FrameInterpolation));
        // Interpolation taken back: the end leaves it as the user set it.
        episode.release(Lever::FrameInterpolation);
        assert_eq!(
            episode.set(CoolingLevel::None, false),
            Change::Ended {
                restore_interpolation: false
            }
        );
        // Outside an episode a user's change holds nothing back.
        let mut episode = Episode::default();
        assert!(!episode.release(Lever::RenderScale));
        episode.set(CoolingLevel::Warm, false);
        assert_eq!(episode.performance(), 1);
    }

    #[test]
    fn switches_filter_and_save() {
        let dir = std::env::temp_dir().join(format!("turu-cooling-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let on = Switches::read(&dir);
        assert_eq!(
            on,
            Switches {
                hot: true,
                battery_saver: true
            }
        );
        assert_eq!(on.filter(CoolingLevel::Hot, true), (CoolingLevel::Hot, true));
        Switches::save(&dir, Switch::Hot, false).unwrap();
        let off = Switches::read(&dir);
        assert_eq!(
            off,
            Switches {
                hot: false,
                battery_saver: true
            }
        );
        assert_eq!(off.filter(CoolingLevel::Hot, true), (CoolingLevel::None, true));
        Switches::save(&dir, Switch::BatterySaver, false).unwrap();
        assert_eq!(
            Switches::read(&dir).filter(CoolingLevel::Warm, true),
            (CoolingLevel::None, false)
        );
        Switches::save(&dir, Switch::Hot, true).unwrap();
        Switches::save(&dir, Switch::Hot, true).unwrap();
        Switches::save(&dir, Switch::BatterySaver, true).unwrap();
        assert_eq!(Switches::read(&dir), on);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn heat_is_told_once_until_the_phone_cools() {
        use CoolingLevel::{Hot, None, Warm};
        let mut notices = Notices::new();
        let mut update = |phone, level, saver, told| notices.update(phone, level, saver, told);
        assert_eq!(update(None, None, false, false), Told::Nothing);
        assert_eq!(update(Warm, Warm, false, false), Told::Show(CoolingNotice::Hot));
        // Hotter, cooler, a slot that comes on screen again: told already.
        assert_eq!(update(Hot, Hot, false, false), Told::Nothing);
        assert_eq!(update(Warm, Warm, false, false), Told::Nothing);
        // Cool Down When Hot off, then on again while the phone is still hot.
        assert_eq!(update(Warm, None, false, false), Told::Withdraw);
        assert_eq!(update(Warm, Warm, false, false), Told::Nothing);
        assert_eq!(update(None, None, false, false), Told::Nothing);
        assert!(!notices.active());
        assert_eq!(notices.update(Warm, Warm, false, false), Told::Show(CoolingNotice::Hot));
        assert_eq!(notices.update(None, None, false, false), Told::Withdraw);
    }

    #[test]
    fn battery_saver_is_told_the_first_time() {
        use CoolingLevel::{None, Warm};
        let mut notices = Notices::new();
        assert_eq!(
            notices.update(None, None, true, false),
            Told::Show(CoolingNotice::BatterySaver)
        );
        assert_eq!(notices.update(None, None, true, false), Told::Nothing);
        // Heat during Battery Saver's episode is still told.
        assert_eq!(notices.update(Warm, Warm, true, true), Told::Show(CoolingNotice::Hot));
        // The phone cools with Battery Saver still on: heat's notice goes, the episode doesn't.
        assert_eq!(notices.update(None, None, true, true), Told::Withdraw);
        assert!(notices.active());
        assert_eq!(notices.update(None, None, false, true), Told::Nothing);
        // Told before: Battery Saver alone says nothing again.
        assert_eq!(notices.update(None, None, true, true), Told::Nothing);
        // Heat with Cool Down When Hot off: nothing to tell.
        assert_eq!(notices.update(Warm, None, true, true), Told::Nothing);
        // Battery Saver's notice goes when it's off.
        let mut first = Notices::new();
        assert_eq!(
            first.update(None, None, true, false),
            Told::Show(CoolingNotice::BatterySaver)
        );
        assert_eq!(first.update(None, None, false, false), Told::Withdraw);
    }
}
