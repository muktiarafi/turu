//! Where Turu's UI sits around the game: the nav bar or rail, the tab strip, the display cutout,
//! and the rail hidden. The egui windows (`turu_egui`) lay themselves out by it, and the client's
//! link tells the shell from it where the game starts (Grid View); no egui here.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// turu.swf's stage.
pub const STAGE: (u32, u32) = (958, 550);

/// VibeSkua's top nav bar: the window shows the movie this far down.
pub const NAV_BAR_HEIGHT: u32 = 34;
/// The nav bar on a touch screen (`Host::is_touch`): its buttons are 40 points high.
pub const TOUCH_NAV_BAR_HEIGHT: u32 = 48;

/// The nav bar's height here: [`NAV_BAR_HEIGHT`], or [`TOUCH_NAV_BAR_HEIGHT`] on a touch screen.
pub fn nav_bar_height() -> u32 {
    if crate::host::host().is_touch() {
        TOUCH_NAV_BAR_HEIGHT
    } else {
        NAV_BAR_HEIGHT
    }
}
/// The tab strip above the nav bar, shown once there are two tabs, or from the first where it is
/// the window's title bar ([`window_controls`]).
pub const TAB_STRIP_HEIGHT: u32 = 30;
/// The tab strip on a touch screen.
pub const TOUCH_TAB_STRIP_HEIGHT: u32 = 40;

/// The tab strip's height here: [`TAB_STRIP_HEIGHT`], or [`TOUCH_TAB_STRIP_HEIGHT`] on a touch
/// screen.
pub fn tab_strip_height() -> u32 {
    if crate::host::host().is_touch() {
        TOUCH_TAB_STRIP_HEIGHT
    } else {
        TAB_STRIP_HEIGHT
    }
}

/// Where the window's close, minimize and zoom buttons end, in points from its left edge (as an
/// `f32`'s bits; `u32::MAX`: they aren't over Turu's UI).
static WINDOW_CONTROLS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The window's controls are over the tab strip, which is its title bar (macOS), and end at `end`;
/// `None`: the window has a title bar of its own, or none (full screen).
pub fn set_window_controls(end: Option<f32>) {
    let bits = end.map_or(u32::MAX, |end| end.max(0.0).to_bits());
    WINDOW_CONTROLS.store(bits, Ordering::Relaxed);
}

/// Where the window's controls end over the tab strip, in points; `None` where they aren't over it.
pub fn window_controls() -> Option<f32> {
    match WINDOW_CONTROLS.load(Ordering::Relaxed) {
        u32::MAX => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// Whether the nav bar is a rail down the left side instead of a bar across the top: on a
/// touch screen (Android, held sideways). The game is as tall as the screen allows, so a bar
/// above it would take its height; the rail sits in the room left and right of it instead.
pub fn nav_rail() -> bool {
    crate::host::host().is_touch()
}

/// The rail's width, without the display cutout's inset.
pub const RAIL_WIDTH: u32 = 64;

/// How far a display cutout (a punch-hole camera, the phone held sideways) reaches in from the
/// screen's left and right edges, in points (as `f32`s' bits). The rail grows by the left one so
/// its content stays clear of the camera; the tab strip keeps its tabs clear of both.
static CUTOUT_LEFT: AtomicU32 = AtomicU32::new(0);
static CUTOUT_RIGHT: AtomicU32 = AtomicU32::new(0);

/// The display cutout's left and right insets, in points: the frontend says, each frame.
pub fn set_cutout(left: f32, right: f32) {
    CUTOUT_LEFT.store(left.max(0.0).to_bits(), Ordering::Relaxed);
    CUTOUT_RIGHT.store(right.max(0.0).to_bits(), Ordering::Relaxed);
}

/// The display cutout's (left, right) insets, in points.
pub fn cutout() -> (f32, f32) {
    (
        f32::from_bits(CUTOUT_LEFT.load(Ordering::Relaxed)),
        f32::from_bits(CUTOUT_RIGHT.load(Ordering::Relaxed)),
    )
}

/// The display cutout on the rail's (left) side, in points.
pub fn rail_inset() -> f32 {
    cutout().0
}

/// Whether the rail is hidden (its logo, or Menu > Hide Side Bar): the game takes the whole
/// width, and a small handle at the left edge brings the rail back.
static RAIL_HIDDEN: AtomicBool = AtomicBool::new(false);

/// Whether the rail is hidden.
pub fn rail_hidden() -> bool {
    RAIL_HIDDEN.load(Ordering::Relaxed)
}

/// Hides or shows the rail.
pub fn set_rail_hidden(hidden: bool) {
    RAIL_HIDDEN.store(hidden, Ordering::Relaxed);
}

/// The width left of the movie: the rail with its inset, or nothing with a top bar or while the
/// rail is hidden.
pub fn left_width() -> u32 {
    if nav_rail() && !rail_hidden() {
        RAIL_WIDTH + rail_inset().ceil() as u32
    } else {
        0
    }
}

/// The height above the movie: the nav bar (unless it is a rail), and the tab strip when it
/// shows.
pub fn top_height() -> u32 {
    let bar = if nav_rail() { 0 } else { nav_bar_height() };
    if crate::turu::tab_strip_shown() {
        bar + tab_strip_height()
    } else {
        bar
    }
}

/// Performance mode's effective render scale for a game `area` (in pixels), flooring `requested`
/// so neither axis scales below [`STAGE`] (`958 × 550`) when `area` can hold it, and clamping to
/// `1.0` when `area` is already smaller than [`STAGE`] on either axis or `requested` is invalid.
#[must_use]
pub fn effective_render_scale(area: (u32, u32), requested: f64) -> f64 {
    if !requested.is_finite() || requested >= 1.0 || requested <= 0.0 || area.0 == 0 || area.1 == 0 {
        return 1.0;
    }
    let min_scale = (f64::from(STAGE.0) / f64::from(area.0))
        .max(f64::from(STAGE.1) / f64::from(area.1))
        .min(1.0);
    requested.max(min_scale)
}

/// Highest Performance mode level (`2` Fast at 70%, `1` Balanced at 85%, `0` none) that `area`
/// has headroom for without scaling below [`STAGE`].
#[must_use]
pub fn max_performance_level(area: (u32, u32)) -> u8 {
    if area.0 == 0 || area.1 == 0 {
        return 0;
    }
    let min_scale = (f64::from(STAGE.0) / f64::from(area.0)).max(f64::from(STAGE.1) / f64::from(area.1));
    if min_scale <= 0.70 {
        2
    } else if min_scale <= 0.85 {
        1
    } else {
        0
    }
}

static DRAWN_MOVIE: Mutex<Option<((u32, u32), f64)>> = Mutex::new(None);

/// Records the last drawn movie area (in pixels) and effective render scale for diagnostics.
pub fn set_drawn_movie(area: (u32, u32), scale: f64) {
    let value = if area.0 == 0 || area.1 == 0 {
        None
    } else {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        Some((area, scale))
    };
    *DRAWN_MOVIE.lock().unwrap_or_else(|e| e.into_inner()) = value;
}

/// The last drawn movie area (in pixels) and effective render scale, or `None` when not yet drawn.
#[must_use]
pub fn drawn_movie() -> Option<((u32, u32), f64)> {
    *DRAWN_MOVIE.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_render_scale_floors_at_stage_resolution() {
        // 1080p phone: full headroom for both Balanced (85%) and Fast (70%).
        assert_eq!(effective_render_scale((2220, 1080), 0.85), 0.85);
        assert_eq!(effective_render_scale((2220, 1080), 0.70), 0.70);
        assert_eq!(max_performance_level((2220, 1080)), 2);

        // 720p OPPO A1k (1560x720 minus 180 px rail): Balanced fits, Fast floors at 550/720.
        assert_eq!(effective_render_scale((1380, 720), 0.85), 0.85);
        let fast_720p = effective_render_scale((1380, 720), 0.70);
        assert_eq!(fast_720p, 550.0 / 720.0);
        assert_eq!((720.0 * fast_720p).round() as u32, STAGE.1);
        assert_eq!(max_performance_level((1380, 720)), 1);

        // 1366x768 laptop (minus 34 px top bar): Fast floors at 550/734.
        assert_eq!(effective_render_scale((1366, 734), 0.70), 550.0 / 734.0);
        assert_eq!(max_performance_level((1366, 734)), 1);

        // Small Grid View tile / split-screen: already smaller than STAGE, clamped to 1.0.
        for small in [(640, 360), (896, 540)] {
            assert_eq!(effective_render_scale(small, 0.85), 1.0, "area {small:?}");
            assert_eq!(effective_render_scale(small, 0.70), 1.0, "area {small:?}");
            assert_eq!(max_performance_level(small), 0, "area {small:?}");
        }
    }

    #[test]
    fn effective_render_scale_handles_invalid_and_zero_inputs() {
        assert_eq!(effective_render_scale((0, 0), 0.70), 1.0);
        assert_eq!(effective_render_scale((1380, 0), 0.70), 1.0);
        assert_eq!(effective_render_scale((0, 720), 0.70), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), f64::NAN), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), f64::INFINITY), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), 0.0), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), -0.5), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), 1.0), 1.0);
        assert_eq!(effective_render_scale((2220, 1080), 1.5), 1.0);
        assert_eq!(max_performance_level((0, 0)), 0);
        assert_eq!(max_performance_level((1380, 0)), 0);
        assert_eq!(max_performance_level((0, 720)), 0);
    }

    #[test]
    fn drawn_movie_round_trips_and_treats_zero_as_none() {
        set_drawn_movie((0, 0), 1.0);
        assert_eq!(drawn_movie(), None);

        let scale = 550.0 / 720.0;
        set_drawn_movie((1380, 720), scale);
        assert_eq!(drawn_movie(), Some(((1380, 720), scale)));

        set_drawn_movie((0, 720), 0.85);
        assert_eq!(drawn_movie(), None);

        set_drawn_movie((0, 0), 1.0);
    }
}
