//! Turu: what a slot was asked to do with the shell's window (`android/src/window.rs`), apart from
//! what its engine has got to: that can be busy for seconds (a frame, its startup), while the shell
//! goes on and asks for something else. VibeSkua has one window for good.
//!
//! Requests come on one thread, each with a number; the engine carries them out in the same order,
//! and passes over an attach that something later replaced. So a window that was given back is never
//! drawn in, and a late detach never takes a newer window away.

#[derive(Debug)]
pub struct WindowRequests<W> {
    /// The window to draw in, with its request's number; none once it's to be let go.
    wanted: Option<(i32, W)>,
    /// The engine has a window, or is about to.
    held: bool,
}

impl<W> Default for WindowRequests<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W> WindowRequests<W> {
    pub const fn new() -> Self {
        Self {
            wanted: None,
            held: false,
        }
    }

    /// Request `number`: draw in `window` from now on.
    pub fn attach(&mut self, number: i32, window: W) {
        self.wanted = Some((number, window));
    }

    /// Let the window go. Whether that's done already: the engine hasn't got to it, and won't.
    #[must_use]
    pub fn detach(&mut self) -> bool {
        self.wanted = None;
        !self.held
    }

    /// The engine lets go of what it has ([`WindowRequests::detach`] asked).
    pub fn let_go(&mut self) {
        self.held = false;
    }

    /// The engine couldn't draw in attach request `number`'s window: it has none, and isn't to try
    /// that one again.
    pub fn failed(&mut self, number: i32) {
        self.held = false;
        self.wanted.take_if(|(wanted, _)| *wanted == number);
    }

    /// Takes the wanted window's request back, if there is one: this slot draws in none.
    pub fn take(&mut self) -> Option<i32> {
        self.wanted.take().map(|(number, _)| number)
    }
}

impl<W: Clone> WindowRequests<W> {
    /// The engine gets to attach request `number`: its window, which it has from now on. `None`
    /// when something later replaced it.
    pub fn begin(&mut self, number: i32) -> Option<W> {
        let (wanted, window) = self.wanted.as_ref()?;
        if *wanted != number {
            return None;
        }
        self.held = true;
        Some(window.clone())
    }

    /// The number of the attach request that stands, if one does.
    pub fn wanted(&self) -> Option<i32> {
        self.wanted.as_ref().map(|(number, _)| *number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_detach_before_the_engine_got_to_it_is_done_at_once() {
        // The tab is still starting up, and another is chosen.
        let mut requests = WindowRequests::new();
        assert!(requests.detach(), "nothing was ever attached");
        requests.attach(1, "one");
        assert!(requests.detach());
        assert_eq!(requests.begin(1), None, "given back meanwhile");
        requests.attach(2, "two");
        assert_eq!(requests.begin(2), Some("two"));
        assert!(!requests.detach(), "the engine has it: it must let go first");
        requests.let_go();
        assert!(requests.detach());
    }

    #[test]
    fn a_late_detach_leaves_a_newer_window_alone() {
        let mut requests = WindowRequests::new();
        requests.attach(1, "old");
        assert!(requests.begin(1).is_some());
        // The engine is busy: the shell doesn't wait for it, and comes back with a new window.
        assert!(!requests.detach());
        requests.attach(3, "new");
        // It gets to the detach, then to the attach.
        requests.let_go();
        assert_eq!(requests.wanted(), Some(3));
        assert_eq!(requests.begin(3), Some("new"));
    }

    #[test]
    fn a_window_it_could_not_draw_in_is_forgotten() {
        let mut requests = WindowRequests::new();
        requests.attach(1, "one");
        assert!(requests.begin(1).is_some());
        requests.failed(1);
        assert_eq!(requests.begin(1), None, "not tried twice");
        assert!(requests.detach(), "nothing to wait for");
        // A newer one came while it failed.
        requests.attach(2, "two");
        assert!(requests.begin(2).is_some());
        requests.attach(3, "three");
        requests.failed(2);
        assert_eq!(requests.begin(3), Some("three"));
    }

    #[test]
    fn only_the_last_window_is_drawn_in() {
        let mut requests = WindowRequests::new();
        requests.attach(1, "one");
        requests.attach(2, "two");
        assert_eq!(requests.begin(1), None);
        assert_eq!(requests.begin(2), Some("two"));
        // Again (the engine's start took it first, then its queue).
        assert_eq!(requests.begin(2), Some("two"));
        assert_eq!(requests.take(), Some(2));
        assert_eq!((requests.take(), requests.begin(2)), (None, None));
    }
}
