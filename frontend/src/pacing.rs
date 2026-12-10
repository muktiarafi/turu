//! Mugetsu's pacing for frame interpolation (`ruffle_core::frame_interpolation`), shared by the
//! desktop window (`app.rs`) and Android's screen. With interpolation on, the screen is presented
//! on every refresh of the display: presenting waits for vsync, which paces this exactly (a timer
//! is ~1-2 ms late, a lot at 120 Hz and more). A new in-between picture is drawn on every n-th of
//! them, the most the thread can afford, so each stays up the same time; the others show the
//! last one again, which costs little. It needs at least 1.5 new pictures per SWF frame, else the
//! screen is drawn once per frame as without interpolation.
//!
//! The frontend tells it what SWF frames and draws cost ([`Pacing::record_frame`],
//! [`Pacing::record_draw`]) and the display's refresh interval; [`Pacing::plan`] after each pass
//! says whether to interpolate, and before each draw [`Pacing::new_picture_due`] whether to draw a
//! new picture or show the last one again.
//!
//! A process tab's client (`crate::client_screen`) presents nothing itself: the shell presents
//! its pictures on every refresh and tells it after each, and it asks [`Pacing::new_picture_due`]
//! then; the refreshes without a new picture show the last one again in the shell. Uncapped
//! (Mugetsu 2.0.0), each new picture goes out as soon as it's ready, at most [`fps_limit`]'s a
//! second ([`Pacing::new_uncapped_picture_due`]).

use std::time::{Duration, Instant};

/// With a render thread (Mugetsu 2.0.0's `ruffle_render_wgpu::render_thread`): the milliseconds
/// a second that thread may spend recording pictures, budgeted apart from the player's thread,
/// whose share it isn't (Mugetsu's `RENDER_THREAD_BUDGET_MS`).
const RENDER_THREAD_BUDGET_MS: f64 = 850.0;
/// EWMA weight for the fraction of due refresh pictures skipped under GPU/surface backpressure.
const SKIP_ALPHA: f64 = 0.08;
/// Skip-rate threshold above which a multi-in-flight client steps `draw_divisor` up to an even
/// rate the GPU can sustain.
const SKIP_STEP_UP: f64 = 0.15;
/// How long a faster `draw_divisor` must hold without stepping back up before its trial succeeds.
const TRIAL_WINDOW: Duration = Duration::from_secs(5);
/// Maximum backoff multiplier on the step-down hold duration after repeated failed trials.
const MAX_DOWN_HOLD_SCALE: f64 = 4.0;

pub struct Pacing {
    /// Recent averages of a draw's and a SWF frame's time on the player's thread (ms).
    draw_cost_ms: f64,
    frame_cost_ms: f64,
    /// With a render thread: the recent average of a picture's time on it (ms; 0 without one).
    thread_cost_ms: f64,
    /// A process tab's client: the recent average of a picture's whole way, from its draw to the
    /// GPU having finished it (ms; 0 elsewhere): with one picture under way at a time
    /// (`in_flight`), new ones can't come faster; with more it's only logged (see `plan`).
    pipeline_ms: f64,
    in_flight: u32,
    /// EWMA fraction of due refresh pictures skipped under GPU/surface backpressure.
    skip_rate: f64,
    /// Draw a new picture on every n-th refresh of the display.
    draw_divisor: u32,
    /// While interpolating: when the last new picture was due.
    picture_due: Instant,
    /// Since when `draw_divisor` would have gone up / down (it changes only if that lasts).
    divisor_up_since: Option<Instant>,
    divisor_down_since: Option<Instant>,
    /// When `draw_divisor` recently stepped down; stepping back up within [`TRIAL_WINDOW`] doubles
    /// `down_hold_scale` to stop boundary oscillation.
    trial_started: Option<Instant>,
    /// Multiplier on the step-down hold duration (`1.0` normally, doubled up to
    /// [`MAX_DOWN_HOLD_SCALE`] on failed trials, reset to `1.0` once a trial lasts [`TRIAL_WINDOW`]).
    down_hold_scale: f64,
    /// The display's refresh interval.
    refresh_interval: Duration,
    /// The new pictures per second aimed for, while interpolating.
    rate: f64,
}

impl Default for Pacing {
    fn default() -> Self {
        Self::new()
    }
}

impl Pacing {
    pub fn new() -> Self {
        Self {
            draw_cost_ms: 2.0,
            frame_cost_ms: 3.0,
            thread_cost_ms: 0.0,
            pipeline_ms: 0.0,
            in_flight: 1,
            skip_rate: 0.0,
            draw_divisor: 1,
            picture_due: Instant::now(),
            divisor_up_since: None,
            divisor_down_since: None,
            trial_started: None,
            down_hold_scale: 1.0,
            refresh_interval: Duration::from_secs_f64(1.0 / 60.0),
            rate: 0.0,
        }
    }

    #[must_use]
    pub fn refresh_interval(&self) -> Duration {
        self.refresh_interval
    }

    /// The display refreshes `millihertz` times a thousand seconds (24 to 360 Hz are believed).
    /// Returns whether that changed.
    pub fn set_refresh_rate(&mut self, millihertz: u32) -> bool {
        let interval = Duration::from_secs_f64(1000.0 / millihertz.clamp(24_000, 360_000) as f64);
        let changed = interval != self.refresh_interval;
        self.refresh_interval = interval;
        changed
    }

    /// The new pictures per second aimed for, while interpolating (for the perf log).
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// A tick that ran SWF frames took `frame_ms`. One-off slow frames, e.g. a room loading,
    /// count at most 3x the average (as draws do): one 300 ms frame made interpolation think every
    /// frame cost 30 ms and drop to once per frame for seconds.
    pub fn record_frame(&mut self, frame_ms: f64) {
        let cost = frame_ms.min(self.frame_cost_ms * 3.0);
        self.frame_cost_ms = self.frame_cost_ms * 0.9 + cost * 0.1;
    }

    /// What a tick's SWF frames recently took ([`Pacing::record_frame`]).
    #[must_use]
    pub fn frame_cost(&self) -> Duration {
        Duration::from_secs_f64(self.frame_cost_ms.max(0.0) / 1000.0)
    }

    /// Drawing the movie (only: presenting can include waiting for the refresh) took `movie_ms`;
    /// one-off slow draws, e.g. of new shapes, count at most 3x the average.
    pub fn record_draw(&mut self, movie_ms: f64) {
        let cost = movie_ms.min(self.draw_cost_ms * 3.0);
        self.draw_cost_ms = self.draw_cost_ms * 0.9 + cost * 0.1;
    }

    /// The recent average of a draw's time on the player's thread (ms; see `record_draw`).
    #[must_use]
    pub fn draw_cost_ms(&self) -> f64 {
        self.draw_cost_ms
    }

    /// With a render thread, a picture took `ms` on it (its own budget, see
    /// `RENDER_THREAD_BUDGET_MS`); one-off slow ones count at most 3x the average.
    pub fn record_thread(&mut self, ms: f64) {
        let ms = if self.thread_cost_ms > 0.0 {
            ms.min(self.thread_cost_ms * 3.0)
        } else {
            ms
        };
        self.thread_cost_ms = self.thread_cost_ms * 0.9 + ms * 0.1;
    }

    /// See `thread_cost_ms` (0 without a render thread).
    #[must_use]
    pub fn thread_cost_ms(&self) -> f64 {
        self.thread_cost_ms
    }

    /// See `pipeline_ms` (0 where nothing records it).
    #[must_use]
    pub fn pipeline_ms(&self) -> f64 {
        self.pipeline_ms
    }

    /// A process tab's client: a picture took `ms` from its draw until the GPU had finished it
    /// (see `pipeline_ms`); one-off slow ones count at most 3x the average.
    pub fn record_pipeline(&mut self, ms: f64) {
        let ms = if self.pipeline_ms > 0.0 {
            ms.min(self.pipeline_ms * 3.0)
        } else {
            ms
        };
        self.pipeline_ms = self.pipeline_ms * 0.9 + ms * 0.1;
    }

    /// A process tab's client: how many pictures may be under way at once (see `pipeline_ms`).
    pub fn set_in_flight(&mut self, pictures: u32) {
        self.in_flight = pictures.max(1);
    }

    /// Records whether a due refresh picture was drawn (`false`) or skipped because all in-flight
    /// slots or shared surfaces were busy (`true`).
    pub fn record_picture_slot(&mut self, skipped: bool) {
        let sample = if skipped { 1.0 } else { 0.0 };
        self.skip_rate += SKIP_ALPHA * (sample - self.skip_rate);
    }

    /// Clears the tracked refresh-picture skip rate (e.g. when leaving `Pace::Refresh`).
    pub fn clear_skips(&mut self) {
        self.skip_rate = 0.0;
    }

    /// While interpolating, for a draw that started at `started`: whether it draws a new
    /// in-between picture. One goes out on the first refresh after it's due, every n refreshes'
    /// time; the refreshes in between show the last one again. Timed, not counted: a long draw
    /// (e.g. 11 ms in Yulgar) makes presents miss refreshes.
    pub fn new_picture_due(&mut self, started: Instant) -> bool {
        let interval = self.refresh_interval * self.draw_divisor;
        let due = self.picture_due + interval;
        if started + self.refresh_interval / 2 >= due {
            // Keep the rhythm, unless it fell more than a picture behind.
            self.picture_due = if started < due + interval { due } else { started };
            true
        } else {
            false
        }
    }

    /// With interpolation on and the movie playing at `frame_rate`: whether to present on every
    /// refresh, drawing a new picture on every n-th (n is chosen here). False when not even 1.5
    /// new pictures per SWF frame fit: then draw once per frame, as without interpolation.
    pub fn plan(&mut self, now: Instant, frame_rate: f64) -> bool {
        // Draw on every refresh if the thread can afford it (keeping a third of its time spare),
        // else on every 2nd, 3rd, ... refresh: an even rate looks smoother than an uneven higher
        // one. Each change of rate is a visible change of rhythm, so it only steps to fewer
        // pictures after needing to for half a second, and back to more after 3 seconds of
        // clearly affording it; 1 second for a big step back (at least twice the pictures, or out
        // of drawing once per frame), as after a room has loaded.
        let refresh_hz = 1.0 / self.refresh_interval.as_secs_f64();
        let spare_ms = (650.0 - self.frame_cost_ms * frame_rate).max(100.0);
        // With a render thread, its share of a picture is budgeted apart, as in Mugetsu: charged
        // to the player's thread as well, battleon's 6 ms pictures got every 3rd refresh at
        // 165 Hz, where the two threads could afford every 2nd.
        let thread_cost_ms = self.thread_cost_ms;
        let divisor_for = |cost_ms: f64, thread_margin: f64| {
            let player = refresh_hz * cost_ms.max(0.5) / spare_ms;
            let thread = if thread_cost_ms > 0.0 {
                refresh_hz * (thread_cost_ms * thread_margin).max(0.5) / RENDER_THREAD_BUDGET_MS
            } else {
                0.0
            };
            player.max(thread).ceil().clamp(1.0, 16.0) as u32
        };
        // With one picture under way at a time, its whole way has to fit between two new ones,
        // with room for a late refresh. With more, there's no such floor, as in Mugetsu: pictures
        // wait for a free slot and as many get through as the GPU allows, unevenly (Yulgar beside
        // Mugetsu on one GPU: the floor took a client to one picture per frame, 24, where ~33
        // got through and Mugetsu kept interpolating at 30-35).
        let refresh_ms = self.refresh_interval.as_secs_f64() * 1000.0;
        let pipeline_divisor = |margin: f64| {
            if self.in_flight > 1 {
                return 1;
            }
            ((self.pipeline_ms * margin / refresh_ms).ceil() as u32).clamp(1, 16)
        };
        // A faster rate that held for the full trial window succeeded: reset step-down backoff.
        if let Some(started) = self.trial_started
            && now.duration_since(started) >= TRIAL_WINDOW
        {
            self.trial_started = None;
            self.down_hold_scale = 1.0;
        }
        // (No budget of the GPU's time, as in Mugetsu: what a picture takes the GPU depends on the
        // rate itself, a built-in GPU's clock falling with the load, so a budget drawn from it
        // stepped down and never came back: 10 ms a picture interpolating in battleon, 14 ms in
        // the same room at one picture per frame.)
        let mut needed = divisor_for(self.draw_cost_ms, 1.0).max(pipeline_divisor(1.15));
        if self.in_flight > 1 && self.skip_rate > SKIP_STEP_UP {
            needed = needed.max((self.draw_divisor + 1).min(16));
        }
        let lasted = |since: &mut Option<Instant>, wanted: bool, secs: f64| {
            if !wanted {
                *since = None;
                return false;
            }
            now.duration_since(*since.get_or_insert(now)).as_secs_f64() >= secs
        };
        let affordable = divisor_for(self.draw_cost_ms * 1.3, 1.3).max(pipeline_divisor(1.4));
        let once_per_frame = (self.refresh_interval * self.draw_divisor).as_secs_f64() * 1.5 > 1.0 / frame_rate;
        let big_step = once_per_frame || affordable * 2 <= self.draw_divisor;
        let down_hold = if big_step { 1.0 } else { 3.0 } * self.down_hold_scale;
        let step_up = lasted(&mut self.divisor_up_since, needed > self.draw_divisor, 0.5);
        let step_down = lasted(
            &mut self.divisor_down_since,
            affordable < self.draw_divisor && needed <= self.draw_divisor,
            down_hold,
        );
        if step_up || step_down {
            let old_divisor = self.draw_divisor;
            if needed > old_divisor {
                if self.trial_started.take().is_some() {
                    self.down_hold_scale = (self.down_hold_scale * 2.0).min(MAX_DOWN_HOLD_SCALE);
                }
            } else if needed < old_divisor {
                self.trial_started = Some(now);
            }
            self.draw_divisor = needed;
            self.skip_rate = 0.0;
            self.divisor_up_since = None;
            self.divisor_down_since = None;
        }
        let interval = self.refresh_interval * self.draw_divisor;
        self.rate = refresh_hz / self.draw_divisor as f64;
        // Not even 1.5 draws per SWF frame: draw once per frame, as without interpolation.
        interval.as_secs_f64() * 1.5 <= 1.0 / frame_rate
    }
}

impl Pacing {
    /// Uncapped, at most one new picture every `interval` (the FPS limit, else none), evenly by
    /// the clock: whether a draw that started at `started` draws a new one.
    pub fn new_uncapped_picture_due(&mut self, started: Instant, interval: Option<Duration>) -> bool {
        let Some(interval) = interval else {
            return true;
        };
        let due = self.picture_due + interval;
        if started + Duration::from_micros(300) >= due {
            // Keep the rhythm, unless it fell more than a picture behind.
            self.picture_due = if started < due + interval { due } else { started };
            true
        } else {
            false
        }
    }

    /// Uncapped with an FPS limit of one picture every `interval`: when the next is due.
    #[must_use]
    pub fn next_uncapped_picture(&self, interval: Duration) -> Instant {
        self.picture_due + interval
    }
}

/// Uncapped pacing's FPS limit in pictures a second (None: no limit), from Mugetsu's setting (0:
/// none, 1: the display's rate, else that many) and the display's refresh interval. "The
/// display's rate" is three under it: at the rate itself a variable-refresh monitor stops
/// following.
#[must_use]
pub fn fps_limit(setting: u32, refresh_interval: Duration) -> Option<f64> {
    let refresh_hz = 1.0 / refresh_interval.as_secs_f64();
    match setting {
        0 => None,
        1 => Some((refresh_hz - 3.0).max(refresh_hz * 0.9)),
        fps => Some(f64::from(fps)),
    }
}

/// Of a frame: the minimum headroom a draw that never fits before the next frame leaves before
/// `Player::tick` would start dropping game time ([`skip_draw`]).
const DEAR_DRAW_MARGIN: f64 = 0.25;

/// Headroom as a share of `draw_cost` for draws longer than their average (e.g. 20% jitter in a
/// busy room, plus EWMA lag), so multi-frame catch-up doesn't under-reserve when a draw spans 2+
/// frames.
const DEAR_DRAW_JITTER: f64 = 0.22;

/// Android's screen without frame interpolation (`Screen::behind`): whether to skip drawing the
/// game's new picture after a tick, so the game isn't made late. `time_til_next` is the player's
/// time to the movie's next frame as of the tick's start (`time_til_next_movie_frame`),
/// `elapsed_since_tick` the wall time since that tick began, `draw_cost` how long a new picture
/// recently held the engine thread, `frame` the movie's frame time, `frame_cost` what a single
/// SWF frame recently took ([`Pacing::frame_cost`]), and `max_frames` how many SWF frames
/// `Player::tick` may run on a catch-up tick (`Player::max_frames_per_tick`).
///
/// Passing `time_til_next` and `elapsed_since_tick` separately avoids prematurely saturating
/// `time_til_next - elapsed_since_tick` to zero when a tick is already overdue, so any overdue
/// debt is charged accurately against the catch-up budget.
///
/// A draw that fits in what a tick on time leaves of a frame (`frame - frame_cost`) is skipped
/// until it fits before the next frame (0.4.0-beta.5's rule: fewer hitches in a crowded room than
/// "half a frame left"). A dearer one never fits, so skipping it only waits: it's drawn, making
/// the next frame late, unless that would leave the game unable to catch up. With
/// `Player::set_skip_late_renders(true)` the next non-rendering tick may run up to `max_frames`
/// frames before `Player::tick` drops game time, so `skip_draw` picks the smallest catch-up frame
/// count `k` in `1..=max_frames.max(1)` that lets an on-time tick draw `draw_cost + headroom`
/// (with a `0.1 * frame` cushion for tick variance) — keeping 1-frame catch-up when 1 frame
/// suffices instead of accumulating multi-frame debt — and skips when
/// `time_til_next + k * frame < elapsed_since_tick + draw_cost + headroom`, where
/// `headroom = max(DEAR_DRAW_MARGIN * frame, DEAR_DRAW_JITTER * draw_cost)`.
///
/// Turu: 0.4.0-beta.5 skipped every draw that didn't fit, and a draw dearer than a frame never
/// does: only the screen's forced draws were left, 4 pictures a second in a crowded room with the
/// game at 30 (on the emulator in battleon-1 without the render thread, or with Safe Drawing; a
/// draw cost ~48 ms when rare and ~20 ms when drawn every frame, so it stayed there for minutes).
#[must_use]
pub fn skip_draw(
    time_til_next: Duration,
    elapsed_since_tick: Duration,
    draw_cost: Duration,
    frame: Duration,
    frame_cost: Duration,
    max_frames: u32,
) -> bool {
    if draw_cost <= frame.saturating_sub(frame_cost) {
        time_til_next < elapsed_since_tick.saturating_add(draw_cost)
    } else {
        let max_frames = max_frames.max(1);
        let headroom = frame.mul_f64(DEAR_DRAW_MARGIN).max(draw_cost.mul_f64(DEAR_DRAW_JITTER));
        let needed = draw_cost.saturating_add(headroom);
        let on_time_spare = frame.saturating_sub(frame_cost);
        let over = needed.saturating_add(frame.mul_f64(0.1)).saturating_sub(on_time_spare);
        let catchup_frames = if frame.is_zero() {
            1
        } else {
            ((over.as_secs_f64() / frame.as_secs_f64()).ceil() as u32).clamp(1, max_frames)
        };
        time_til_next.saturating_add(frame.saturating_mul(catchup_frames)) < elapsed_since_tick.saturating_add(needed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SimStats {
        pictures: f64,
        frames: f64,
        dropped: f64,
        peak_frames_per_tick: u32,
        settled_max_frames_per_tick: u32,
        settled_hitches_per_10s: f64,
    }

    /// A game at `fps` on Android's engine thread, as `run_loop_paced` and `Player::tick` (with
    /// `set_skip_late_renders(true)`) run it: up to `ruffle_core::skip_render_max_frames` frames
    /// of `run` ms a tick, dropping what's still owed past a frame after the tick, drawn as
    /// `Screen` draws it (at least every 250 ms) with `skip` deciding. Drives a real [`Pacing`]
    /// instance with per-SWF-frame cost (`(ran * run) / ran`) so [`Pacing::record_frame`] is
    /// exercised too.
    fn simulate_stats(
        fps: f64,
        skip: impl Fn(Duration, Duration, Duration, Duration, Duration, u32) -> bool,
        cost: impl Fn(f64) -> f64,
        start_cost: f64,
        run: f64,
    ) -> SimStats {
        const SECONDS: f64 = 60.0;
        const SETTLE_MS: f64 = 30_000.0;
        let frame = 1000.0 / fps;
        let ms = |ms: f64| Duration::from_secs_f64(ms.max(0.0) / 1000.0);
        let mut pacing = Pacing::new();
        let (mut now, mut tick_at, mut owed, mut cost_avg) = (0.0, 0.0, 0.0, start_cost);
        let (mut picture_at, mut pictures, mut frames, mut dropped) = (0.0, 0, 0, 0.0);
        let (mut peak_frames_per_tick, mut settled_max_frames_per_tick, mut settled_hitches) = (0u32, 0u32, 0u32);
        let mut last_frame_tick_at: Option<f64> = None;
        while now < SECONDS * 1000.0 {
            owed += now - tick_at;
            tick_at = now;
            let most = ruffle_core::skip_render_max_frames(frame, Some(run), 1);
            let mut ran = 0u32;
            for _ in 0..most {
                // A hair under a frame from rounding: the frame is due.
                if owed + 1e-6 < frame {
                    break;
                }
                owed -= frame;
                now += run;
                frames += 1;
                ran += 1;
            }
            if ran > 0 {
                if let Some(prev) = last_frame_tick_at.replace(now)
                    && now >= SETTLE_MS
                    && now - prev >= 1.5 * frame
                {
                    settled_hitches += 1;
                }
                let tick_ms = f64::from(ran) * run;
                pacing.record_frame(tick_ms / f64::from(ran));
                peak_frames_per_tick = peak_frames_per_tick.max(ran);
                if now >= SETTLE_MS {
                    settled_max_frames_per_tick = settled_max_frames_per_tick.max(ran);
                }
            }
            if owed + 1e-6 >= frame {
                dropped += owed;
                owed = 0.0;
            }
            let til = if owed <= 0.0 { frame } else { frame - owed };
            let elapsed = now - tick_at;
            let gap = now - picture_at;
            if gap >= 250.0 || !skip(ms(til), ms(elapsed), ms(cost_avg), ms(frame), pacing.frame_cost(), most) {
                let took = cost(gap);
                picture_at = now;
                now += took;
                let clamped = took.min(cost_avg * 3.0);
                cost_avg = (cost_avg * 3.0 + clamped) / 4.0;
                pictures += 1;
            }
            now = now.max(tick_at + til);
        }
        SimStats {
            pictures: pictures as f64 / SECONDS,
            frames: frames as f64 / SECONDS,
            dropped: dropped / SECONDS,
            peak_frames_per_tick,
            settled_max_frames_per_tick,
            settled_hitches_per_10s: f64::from(settled_hitches) / ((SECONDS * 1000.0 - SETTLE_MS) / 10_000.0),
        }
    }

    fn simulate_at(
        fps: f64,
        skip: impl Fn(Duration, Duration, Duration, Duration, Duration, u32) -> bool,
        cost: impl Fn(f64) -> f64,
        start_cost: f64,
        run: f64,
    ) -> (f64, f64, f64) {
        let stats = simulate_stats(fps, skip, cost, start_cost, run);
        (stats.pictures, stats.frames, stats.dropped)
    }

    fn simulate(
        skip: impl Fn(Duration, Duration, Duration, Duration, Duration, u32) -> bool,
        cost: impl Fn(f64) -> f64,
        start_cost: f64,
        run: f64,
    ) -> (f64, f64, f64) {
        simulate_at(30.0, skip, cost, start_cost, run)
    }

    /// battleon-1 on the emulator without the render thread: a draw is dearer the longer since
    /// the last (more has changed): ~20 ms at 30 pictures a second, 32 at 24, 42 at 16, 48 at 4.
    fn crowded(gap: f64) -> f64 {
        let points = [(33.3, 20.0), (41.7, 32.0), (62.5, 42.0), (250.0, 48.0)];
        if gap <= points[0].0 {
            return points[0].1;
        }
        for pair in points.windows(2) {
            let ((g0, c0), (g1, c1)) = (pair[0], pair[1]);
            if gap <= g1 {
                return c0 + (c1 - c0) * (gap - g0) / (g1 - g0);
            }
        }
        points[3].1
    }

    /// A slower real phone in a crowded room: ~62 ms when rare (250 ms gap) down to ~30 ms at
    /// 30 pictures a second.
    fn slow_phone_crowded(gap: f64) -> f64 {
        let points = [(33.3, 30.0), (50.0, 42.0), (100.0, 54.0), (250.0, 62.0)];
        if gap <= points[0].0 {
            return points[0].1;
        }
        for pair in points.windows(2) {
            let ((g0, c0), (g1, c1)) = (pair[0], pair[1]);
            if gap <= g1 {
                return c0 + (c1 - c0) * (gap - g0) / (g1 - g0);
            }
        }
        points[3].1
    }

    /// beta.5's rule, for comparison.
    fn beta5(til: Duration, elapsed: Duration, cost: Duration, _: Duration, _: Duration, _: u32) -> bool {
        til.saturating_sub(elapsed) < cost
    }

    /// The game's frames: ~1 ms on the emulator in battleon-1, ~3 ms with Safe Drawing, more on
    /// a slow phone.
    const RUNS: [f64; 4] = [1.0, 3.0, 8.0, 12.0];

    #[test]
    fn a_crowded_room_is_drawn_without_slowing_the_game() {
        for run in RUNS {
            let (pictures, frames, _) = simulate(beta5, crowded, 48.0, run);
            assert!(pictures < 5.0, "run {run}: beta.5 stays at the floor: {pictures}");
            assert!(frames > 29.5);

            let (pictures, frames, dropped) = simulate(skip_draw, crowded, 48.0, run);
            assert!(pictures > 15.0, "run {run}: {pictures} pictures/s");
            assert!(frames > 29.5, "run {run}: {frames} frames/s");
            assert!(dropped < 1.0, "run {run}: {dropped} ms/s dropped");
        }
    }

    #[test]
    fn crowded_room_escapes_floor_at_24_30_and_60_fps() {
        for fps in [24.0, 30.0] {
            for run in RUNS {
                let (pictures, frames, dropped) = simulate_at(fps, skip_draw, crowded, 48.0, run);
                assert!(pictures > 15.0, "fps {fps}, run {run}: {pictures} pictures/s");
                assert!(frames > fps - 0.5, "fps {fps}, run {run}: {frames} frames/s");
                assert!(dropped < 1.0, "fps {fps}, run {run}: {dropped} ms/s dropped");
            }
        }
        // Set FPS = 60: fast/medium run_frame (1-3 ms) gets 4 catch-up frames (66.7 ms window)
        // and escapes start_cost = 48 ms without dropping game time.
        for run in [1.0, 3.0] {
            let (pictures, frames, dropped) = simulate_at(60.0, skip_draw, crowded, 48.0, run);
            assert!(pictures > 15.0, "fps 60, run {run}: {pictures} pictures/s");
            assert!(frames > 59.5, "fps 60, run {run}: {frames} frames/s");
            assert!(dropped < 1.0, "fps 60, run {run}: {dropped} ms/s dropped");
        }
    }

    #[test]
    fn catchup_frames_stays_minimal_when_one_frame_suffices() {
        // 35-44 ms constant draws at 30 FPS (run = 2 ms) only need k = 1 catch-up frame, so ticks
        // stay at 1 frame per tick instead of accumulating multi-frame debt.
        for cost in [35.0, 40.0, 44.0] {
            let stats = simulate_stats(30.0, skip_draw, |_| cost, cost, 2.0);
            assert_eq!(
                stats.settled_max_frames_per_tick, 1,
                "{cost} ms at 30 FPS should stay at 1 frame/tick"
            );
            assert_eq!(
                stats.settled_hitches_per_10s, 0.0,
                "{cost} ms at 30 FPS should have no settled hitches"
            );
            assert!(stats.frames > 29.5, "{cost} ms: {} frames/s", stats.frames);
            assert!(stats.dropped < 1.0, "{cost} ms: {} ms/s dropped", stats.dropped);
        }
        // Crowded curve at 30 FPS settles to 20 ms draws: 1 frame/tick and near-zero hitches.
        let crowded_30 = simulate_stats(30.0, skip_draw, crowded, 48.0, 2.0);
        assert_eq!(crowded_30.settled_max_frames_per_tick, 1);
        assert!(
            crowded_30.settled_hitches_per_10s < 0.5,
            "crowded at 30 FPS had {} hitches/10s",
            crowded_30.settled_hitches_per_10s
        );
        // 55-75 ms constant draws at 30 FPS smoothly step up to k = 2 catch-up frames.
        for cost in [55.0, 65.0, 75.0] {
            let stats = simulate_stats(30.0, skip_draw, |_| cost, cost, 2.0);
            assert_eq!(
                stats.settled_max_frames_per_tick, 2,
                "{cost} ms at 30 FPS should step up to 2 frames/tick"
            );
            assert!(stats.pictures >= 9.5, "{cost} ms: {} pictures/s", stats.pictures);
            assert!(stats.frames > 29.5, "{cost} ms: {} frames/s", stats.frames);
            assert!(stats.dropped < 1.0, "{cost} ms: {} ms/s dropped", stats.dropped);
        }
        // 60 FPS crowded escapes 48 ms with k = 3..4 and drops back to k = 1 once settled at 20 ms.
        let crowded_60 = simulate_stats(60.0, skip_draw, crowded, 48.0, 1.0);
        assert!(
            crowded_60.peak_frames_per_tick >= 2,
            "60 FPS crowded should use multi-frame catch-up to escape 48 ms (peak {})",
            crowded_60.peak_frames_per_tick
        );
        assert_eq!(
            crowded_60.settled_max_frames_per_tick, 1,
            "60 FPS crowded should drop back to 1 frame/tick once settled at 20 ms"
        );
        assert!(
            crowded_60.pictures > 25.0,
            "60 FPS crowded: {} pictures/s",
            crowded_60.pictures
        );
        assert!(
            crowded_60.frames > 59.5,
            "60 FPS crowded: {} frames/s",
            crowded_60.frames
        );
        assert!(
            crowded_60.dropped < 1.0,
            "60 FPS crowded: {} ms/s dropped",
            crowded_60.dropped
        );
    }

    #[test]
    fn slower_phone_crowded_curve_escapes_floor() {
        for run in [1.0, 3.0, 8.0] {
            let (pictures, frames, dropped) = simulate(skip_draw, slow_phone_crowded, 62.0, run);
            assert!(pictures > 15.0, "run {run}: {pictures} pictures/s");
            assert!(frames > 29.5, "run {run}: {frames} frames/s");
            assert!(dropped < 1.0, "run {run}: {dropped} ms/s dropped");
        }
    }

    #[test]
    fn draws_dearer_than_a_frame_keep_the_game_at_full_speed() {
        for run in RUNS {
            // Up to where the dearest draws (20% over), with the frame, fit inside 2-frame
            // catch-up (3 * 33.33 = 100 ms) with headroom for EWMA lag.
            for cost in [20.0, 30.0, 34.0, 40.0, 45.0, 50.0, 60.0, 75.0]
                .into_iter()
                .filter(|cost| cost * 1.2 + run < 92.0)
            {
                // Each draw within 20% of its average, as a busy room's are.
                let draw = std::cell::Cell::new(0u32);
                let jittered = |_| {
                    draw.set(draw.get() + 1);
                    cost * (1.0 + 0.2 * f64::from(draw.get()).sin())
                };
                let (pictures, frames, dropped) = simulate(skip_draw, jittered, cost, run);
                assert!(pictures > 10.0, "run {run}, {cost} ms: {pictures} pictures/s");
                assert!(frames > 29.5, "run {run}, {cost} ms: {frames} frames/s");
                assert!(dropped < 1.0, "run {run}, {cost} ms: {dropped} ms/s dropped");
            }
        }
    }

    #[test]
    fn constant_draws_in_catchup_band_stay_above_floor() {
        for run in [1.0, 3.0, 8.0] {
            for cost in [50.0, 60.0, 75.0] {
                let (pictures, frames, dropped) = simulate(skip_draw, |_| cost, cost, run);
                assert!(pictures >= 9.5, "run {run}, {cost} ms: {pictures} pictures/s");
                assert!(frames > 29.5, "run {run}, {cost} ms: {frames} frames/s");
                assert!(dropped < 1.0, "run {run}, {cost} ms: {dropped} ms/s dropped");
            }
        }
    }

    #[test]
    fn extreme_draws_beyond_catchup_cap_fall_to_the_floor() {
        // 110 ms draws exceed the 2-frame catch-up window at 30 FPS (100 ms): only the screen's
        // forced draws every 250 ms remain.
        let (pictures, _, _) = simulate(skip_draw, |_| 110.0, 110.0, 1.0);
        let (before, _, _) = simulate(beta5, |_| 110.0, 110.0, 1.0);
        assert!(
            (pictures - before).abs() < 0.1 && pictures < 4.5,
            "{pictures} against {before}"
        );
    }

    #[test]
    fn overdue_tick_elapsed_is_not_undercounted() {
        let frame = Duration::from_secs_f64(1.0 / 30.0); // 33.33 ms
        let frame_cost = Duration::from_millis(8);
        let draw_cost = Duration::from_millis(55); // headroom = 12.1 ms -> draw + headroom = 67.1 ms
        // time_til_next = 6.7 ms, elapsed = 12 ms (overdue by 5.3 ms), max_frames = 2 (k = 2):
        // LHS = 6.7 + 66.67 = 73.37 ms; RHS = 12 + 67.1 = 79.1 ms -> must skip.
        // Premature saturating_sub(6.7, 12) = 0 would have checked 0 + 66.67 < 67.1 -> close,
        // and with elapsed = 12 ms vs 2 ms the difference is clear.
        assert!(skip_draw(
            Duration::from_micros(6_700),
            Duration::from_millis(12),
            draw_cost,
            frame,
            frame_cost,
            2,
        ));
        // Same parameters but tick was on time (elapsed = 2 ms):
        // LHS = 6.7 + 66.67 = 73.37 ms; RHS = 2 + 67.1 = 69.1 ms -> draws.
        assert!(!skip_draw(
            Duration::from_micros(6_700),
            Duration::from_millis(2),
            draw_cost,
            frame,
            frame_cost,
            2,
        ));
    }

    #[test]
    fn skip_draw_is_monotonic_in_elapsed_time() {
        for fps in [24.0, 30.0, 60.0] {
            let frame = Duration::from_secs_f64(1.0 / fps);
            for frame_cost_ms in [1, 2, 5, 10] {
                let frame_cost = Duration::from_millis(frame_cost_ms);
                for draw_cost_ms in [5, 15, 25, 35, 45, 60, 80] {
                    let draw_cost = Duration::from_millis(draw_cost_ms);
                    for til_ms in [0, 5, 10, 20, 33] {
                        let til = Duration::from_millis(til_ms);
                        for max_frames in 1..=4 {
                            let mut skipped = false;
                            for elapsed_ms in 0..=80 {
                                let elapsed = Duration::from_millis(elapsed_ms);
                                let now_skips = skip_draw(til, elapsed, draw_cost, frame, frame_cost, max_frames);
                                if skipped {
                                    assert!(
                                        now_skips,
                                        "skip_draw flipped true -> false at elapsed={elapsed_ms} ms \
                                         (fps={fps}, til={til_ms} ms, draw_cost={draw_cost_ms} ms, \
                                         frame_cost={frame_cost_ms} ms, max_frames={max_frames})"
                                    );
                                }
                                skipped |= now_skips;
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cheap_draws_interpolate_on_every_refresh() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(120_000);
        let now = Instant::now();
        assert!(pacing.plan(now, 24.0));
        assert_eq!(pacing.draw_divisor, 1);
        assert!((pacing.rate() - 120.0).abs() < 0.01);
    }

    #[test]
    fn costly_draws_step_down_only_after_half_a_second() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(120_000);
        for _ in 0..100 {
            pacing.record_draw(8.0);
        }
        let start = Instant::now();
        assert!(pacing.plan(start, 24.0));
        assert_eq!(pacing.draw_divisor, 1, "not yet: it has to last");
        assert!(pacing.plan(start + Duration::from_millis(600), 24.0));
        assert!(pacing.draw_divisor > 1);
    }

    #[test]
    fn too_few_pictures_per_frame_draw_once_per_frame() {
        let mut pacing = Pacing::new();
        // 30 Hz, a 24 fps movie: 1.25 pictures per frame.
        pacing.set_refresh_rate(30_000);
        assert!(!pacing.plan(Instant::now(), 24.0));
    }

    #[test]
    fn new_pictures_keep_their_rhythm() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(60_000);
        let start = pacing.picture_due;
        let refresh = pacing.refresh_interval();
        assert!(!pacing.new_picture_due(start), "the last one was just due");
        assert!(pacing.new_picture_due(start + refresh));
        assert!(!pacing.new_picture_due(start + refresh + refresh / 4));
        assert!(pacing.new_picture_due(start + refresh * 2));
    }

    #[test]
    fn uncapped_pictures_keep_the_limit() {
        let mut pacing = Pacing::new();
        let start = pacing.picture_due;
        assert!(pacing.new_uncapped_picture_due(start, None), "no limit: always");
        let interval = Duration::from_millis(10);
        assert!(!pacing.new_uncapped_picture_due(start + Duration::from_millis(5), Some(interval)));
        assert!(pacing.new_uncapped_picture_due(start + Duration::from_millis(10), Some(interval)));
        assert_eq!(
            pacing.next_uncapped_picture(interval),
            start + Duration::from_millis(20)
        );
        // Far behind: it starts again from now rather than catching up.
        let late = start + Duration::from_millis(100);
        assert!(pacing.new_uncapped_picture_due(late, Some(interval)));
        assert_eq!(pacing.next_uncapped_picture(interval), late + interval);
    }

    #[test]
    fn fps_limits() {
        let refresh = Duration::from_secs_f64(1.0 / 144.0);
        assert_eq!(fps_limit(0, refresh), None);
        assert!((fps_limit(1, refresh).unwrap() - 141.0).abs() < 0.01);
        assert_eq!(fps_limit(90, refresh), Some(90.0));
        // At 24 Hz, three under would be a big share: 90% of it instead.
        let slow = Duration::from_secs_f64(1.0 / 24.0);
        assert!((fps_limit(1, slow).unwrap() - 21.6).abs() < 0.01);
    }

    #[test]
    fn a_long_way_to_a_finished_picture_steps_down() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(120_000);
        // Cheap draws, but 8 ms from a draw to its finished picture: every refresh's 8.3 ms
        // leaves no room for a late one.
        for _ in 0..100 {
            pacing.record_draw(1.0);
            pacing.record_pipeline(8.0);
        }
        let start = Instant::now();
        pacing.plan(start, 30.0);
        assert!(pacing.plan(start + Duration::from_millis(600), 30.0));
        assert_eq!(pacing.draw_divisor, 2);
        // 2.5 ms fits: back to every refresh once it has lasted.
        for _ in 0..100 {
            pacing.record_pipeline(2.5);
        }
        pacing.plan(start + Duration::from_millis(700), 30.0);
        assert!(pacing.plan(start + Duration::from_millis(5000), 30.0));
        assert_eq!(pacing.draw_divisor, 1);
    }

    #[test]
    fn pictures_under_way_together_share_the_way() {
        // 165 Hz, 30 ms from a draw to its finished picture (battleon-2 on a Radeon 780M): one
        // at a time is not even 1.5 pictures per frame; with three at a time the way sets no floor
        // (as many get through as the GPU allows), so cheap draws aim for every refresh.
        let start = Instant::now();
        let run = |in_flight: u32| {
            let mut pacing = Pacing::new();
            pacing.set_refresh_rate(165_000);
            pacing.set_in_flight(in_flight);
            for _ in 0..100 {
                pacing.record_draw(1.0);
                pacing.record_pipeline(30.0);
            }
            pacing.plan(start, 24.0);
            let interpolates = pacing.plan(start + Duration::from_millis(600), 24.0);
            (interpolates, pacing.draw_divisor)
        };
        assert!(!run(1).0);
        assert_eq!(run(3), (true, 1));
    }

    #[test]
    fn a_crowded_room_left_for_a_lighter_one_interpolates_again() {
        // Yulgar with 20 players: 12 ms draws, once per frame; back in battleon, 5 ms draws
        // (drawn once per frame meanwhile, as they are while not interpolating): it comes back.
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(165_000);
        pacing.set_in_flight(3);
        for _ in 0..100 {
            pacing.record_frame(1.5);
            pacing.record_draw(12.0);
            pacing.record_pipeline(30.0);
        }
        let start = Instant::now();
        pacing.plan(start, 30.0);
        assert!(!pacing.plan(start + Duration::from_millis(600), 30.0));
        for _ in 0..100 {
            pacing.record_draw(5.0);
            pacing.record_pipeline(15.0);
        }
        pacing.plan(start + Duration::from_millis(700), 30.0);
        assert!(pacing.plan(start + Duration::from_millis(1800), 30.0));
        assert_eq!(pacing.draw_divisor, 2, "82.5 a second, as in battleon");
    }

    #[test]
    fn a_render_thread_has_a_budget_of_its_own() {
        // battleon at 165 Hz: the player's thread walks the stage in 2 ms, the render thread
        // records the picture in 6 ms. Charged to the player's thread, 6 ms with 30 frames a
        // second of 3 ms is every 3rd refresh; on its own budget, every 2nd.
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(165_000);
        for _ in 0..100 {
            pacing.record_frame(3.0);
            pacing.record_draw(2.0);
            pacing.record_thread(6.0);
        }
        let start = Instant::now();
        pacing.plan(start, 30.0);
        assert!(pacing.plan(start + Duration::from_millis(600), 30.0));
        assert_eq!(pacing.draw_divisor, 2);
    }

    #[test]
    fn a_way_too_long_for_interpolating_comes_back() {
        // At 60 Hz the step under every refresh is once per game frame.
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(60_000);
        for _ in 0..100 {
            pacing.record_draw(1.0);
            pacing.record_pipeline(20.0);
        }
        let start = Instant::now();
        pacing.plan(start, 30.0);
        assert!(!pacing.plan(start + Duration::from_millis(600), 30.0));
        // Still recorded once per frame meanwhile: short ways bring it back.
        for _ in 0..100 {
            pacing.record_pipeline(3.0);
        }
        pacing.plan(start + Duration::from_millis(700), 30.0);
        assert!(pacing.plan(start + Duration::from_millis(1800), 30.0));
        assert_eq!(pacing.draw_divisor, 1);
    }

    #[test]
    fn consistent_skipped_pictures_step_divisor_up_to_an_even_rate() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(120_000);
        pacing.set_in_flight(3);
        for _ in 0..100 {
            pacing.record_draw(1.0);
        }
        // ~33% of due refresh pictures skipped under GPU/surface backpressure.
        for i in 0..30 {
            pacing.record_picture_slot(i % 3 == 0);
        }
        let start = Instant::now();
        assert!(pacing.plan(start, 30.0));
        assert_eq!(pacing.draw_divisor, 1, "must persist for 0.5 s before stepping up");
        assert!(pacing.plan(start + Duration::from_millis(600), 30.0));
        assert_eq!(pacing.draw_divisor, 2);
        assert_eq!(pacing.skip_rate, 0.0);
    }

    #[test]
    fn failed_step_down_trial_backs_off_before_trying_again() {
        let mut pacing = Pacing::new();
        pacing.set_refresh_rate(60_000);
        pacing.set_in_flight(3);
        // Step up from divisor 1 (60 Hz) to 2 (once per frame at 30 FPS).
        for _ in 0..100 {
            pacing.record_frame(3.0);
            pacing.record_draw(12.0);
        }
        let start = Instant::now();
        pacing.plan(start, 30.0);
        assert!(!pacing.plan(start + Duration::from_millis(600), 30.0));
        assert_eq!(pacing.draw_divisor, 2);

        // Cheap draws bring it back to divisor 1 after the 1.0 s big-step hold.
        for _ in 0..100 {
            pacing.record_draw(1.0);
        }
        assert!(!pacing.plan(start + Duration::from_millis(700), 30.0));
        assert!(pacing.plan(start + Duration::from_millis(1800), 30.0));
        assert_eq!(pacing.draw_divisor, 1);

        // Failing within 5 s steps back up and doubles the hold scale to 2.0 (2.0 s big-step hold).
        for _ in 0..100 {
            pacing.record_draw(12.0);
        }
        pacing.plan(start + Duration::from_millis(2500), 30.0);
        assert!(!pacing.plan(start + Duration::from_millis(3100), 30.0));
        assert_eq!(pacing.draw_divisor, 2);

        // Cheap again: 1.1 s is no longer enough, 2.1 s steps down.
        for _ in 0..100 {
            pacing.record_draw(1.0);
        }
        assert!(!pacing.plan(start + Duration::from_millis(3200), 30.0));
        assert!(!pacing.plan(start + Duration::from_millis(4300), 30.0));
        assert_eq!(pacing.draw_divisor, 2);
        assert!(pacing.plan(start + Duration::from_millis(5300), 30.0));
        assert_eq!(pacing.draw_divisor, 1);

        // Holding stably for >= 5 s resets the backoff scale back to 1.0.
        assert!(pacing.plan(start + Duration::from_millis(10_400), 30.0));
        assert_eq!(pacing.down_hold_scale, 1.0);
    }
}
