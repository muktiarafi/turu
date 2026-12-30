//! How fast the game's server takes chat lines, and when the next one may go.
//!
//! Turu: VibeSkua sends chat as fast as a script asks; the server drops what comes too fast.
//! Measured on the live game (2026-12-30, zone chat): of two lines, the second is dropped under
//! about 750 ms after the first ("Please slow down. Last action was too soon!"); and the fifth
//! line is dropped 8 s after the first, but not 10 s after it ("Please do not flood chat with
//! messages."). So [`GAP`] and [`BURST`] in [`WINDOW`], each with a margin for the network.
//!
//! One [`Pace`] a bot, shared by everything that says something as its character: scripts, the
//! control API's `/call` and what a person says ([`crate::api::send`]). Zone, party, guild and
//! whispers count together: whether the server counts them apart isn't known. Lines typed in the
//! game's own window and raw `send.packet`s aren't counted.
//!
//! No lock is held while a line waits, so a paused script's line never keeps the others back.
//! Only a line on its way does ([`Slot`]): a busy player can take long to send it, and two that
//! waited for the player together would go out together.

use crate::control::ClockTime;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::time::Duration;

/// The least time between two lines.
pub const GAP: Duration = Duration::from_millis(900);
/// The most lines in any [`WINDOW`].
pub const BURST: usize = 4;
pub const WINDOW: Duration = Duration::from_millis(10_500);

/// When the last lines went out, and whether one is on its way.
#[derive(Debug, Default)]
pub struct Pace {
    lines: Mutex<Lines>,
}

#[derive(Debug, Default)]
struct Lines {
    /// Oldest first.
    sent: VecDeque<ClockTime>,
    on_its_way: bool,
}

/// Leave to send one line, now. No other line goes until it's dropped; it counts only once
/// [`Slot::sent`].
#[derive(Debug)]
pub struct Slot<'a> {
    pace: &'a Pace,
}

impl Pace {
    /// The slot for a line at `now`, or the least time until there may be one.
    pub fn take(&self, now: ClockTime) -> Result<Slot<'_>, Duration> {
        let mut lines = self.lines.lock();
        if lines.on_its_way {
            return Err(GAP);
        }
        let sent = &mut lines.sent;
        while sent.front().is_some_and(|at| now.since(*at) >= WINDOW) {
            sent.pop_front();
        }
        let left = |after: Duration, at: &ClockTime| after.saturating_sub(now.since(*at));
        let gap = sent.back().map_or(Duration::ZERO, |last| left(GAP, last));
        let window = sent
            .len()
            .checked_sub(BURST)
            .map_or(Duration::ZERO, |first| left(WINDOW, &sent[first]));
        let left = gap.max(window);
        if !left.is_zero() {
            return Err(left);
        }
        lines.on_its_way = true;
        Ok(Slot { pace: self })
    }
}

impl Slot<'_> {
    /// The line went out, by `now`.
    pub fn sent(self, now: ClockTime) {
        self.pace.lines.lock().sent.push_back(now);
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.pace.lines.lock().on_its_way = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> ClockTime {
        ClockTime::default() + Duration::from_millis(ms)
    }

    /// When each of `count` lines goes, said as soon as it may be.
    fn times(pace: &Pace, count: usize) -> Vec<u64> {
        let mut now = 0;
        (0..count)
            .map(|_| {
                loop {
                    match pace.take(at(now)) {
                        Ok(slot) => break slot.sent(at(now)),
                        Err(left) => now += u64::try_from(left.as_millis()).unwrap(),
                    }
                }
                now
            })
            .collect()
    }

    #[test]
    fn four_lines_go_quickly_and_the_fifth_waits_for_the_window() {
        assert_eq!(
            times(&Pace::default(), 9),
            [0, 900, 1800, 2700, 10_500, 11_400, 12_300, 13_200, 21_000]
        );
    }

    #[test]
    fn a_line_counts_from_when_it_went_out() {
        let pace = Pace::default();
        pace.take(at(0)).unwrap().sent(at(2000));
        assert_eq!(pace.take(at(2100)).unwrap_err(), Duration::from_millis(800));
        assert!(pace.take(at(2900)).is_ok());
    }

    /// However long the player takes to send it.
    #[test]
    fn a_line_on_its_way_holds_the_next_one() {
        let pace = Pace::default();
        let slow = pace.take(at(0)).unwrap();
        assert_eq!(pace.take(at(900)).unwrap_err(), GAP);
        assert_eq!(pace.take(at(20_000)).unwrap_err(), GAP);
        slow.sent(at(20_000));
        assert_eq!(
            pace.take(at(20_100)).unwrap_err(),
            GAP - Duration::from_millis(100)
        );
        assert!(pace.take(at(20_900)).is_ok());
    }

    #[test]
    fn a_slot_not_used_costs_nothing() {
        let pace = Pace::default();
        drop(pace.take(at(0)).unwrap());
        assert!(pace.take(at(0)).is_ok());
    }

    #[test]
    fn a_clock_read_before_another_threads_line_waits_its_gap() {
        let pace = Pace::default();
        pace.take(at(1000)).unwrap().sent(at(1000));
        assert_eq!(pace.take(at(990)).unwrap_err(), GAP);
    }
}
