//! Turu: a window's surface and the window it's on, as one thing that the screen and the paints
//! still to come share (`android/src/screen.rs`; VibeSkua has one window for good). With the render
//! thread a paint can run late, or hang in the driver, while the window goes away or changes size:
//!
//! * the surface lives as long as any paint of it, and the window as long as the surface;
//! * a paint of a window that went away ([`WindowTarget::retire`]) draws and presents nothing;
//! * the surface is only configured, and only counts as let go, once no paint is left
//!   ([`WindowTarget::drained`]).
//!
//! Each window's surface has one of its own, so a paint stuck on the last one never holds up the
//! next, nor says anything about it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Debug)]
pub struct WindowTarget<S, W> {
    // Before `window`: dropped first.
    surface: S,
    window: W,
    retired: Retirer,
    lost: AtomicBool,
    paints: Arc<Paints>,
}

/// The paints not done yet. Apart from the target, which a paint lets go of before it counts as
/// done: once none is left, whoever waited has the surface to itself.
#[derive(Debug, Default)]
struct Paints {
    count: Mutex<usize>,
    done: Condvar,
}

impl Paints {
    fn count(&self) -> MutexGuard<'_, usize> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<S, W> WindowTarget<S, W> {
    pub fn new(surface: S, window: W) -> Arc<Self> {
        Arc::new(Self {
            surface,
            window,
            retired: Retirer::default(),
            lost: AtomicBool::new(false),
            paints: Arc::default(),
        })
    }

    pub fn surface(&self) -> &S {
        &self.surface
    }

    pub fn window(&self) -> &W {
        &self.window
    }

    /// A paint to come.
    pub fn paint(self: &Arc<Self>) -> PaintTicket<S, W> {
        *self.paints.count() += 1;
        PaintTicket {
            target: Some(self.clone()),
            paints: self.paints.clone(),
        }
    }

    /// The window goes away: no paint draws in it from now on.
    pub fn retire(&self) {
        self.retired.retire();
    }

    /// Whether the window is going away, or gone.
    pub fn retired(&self) -> bool {
        self.retired.0.load(Ordering::Acquire)
    }

    /// To retire it from another thread, which has nothing of the surface to let go of.
    pub fn retirer(&self) -> Retirer {
        self.retired.clone()
    }

    /// Waits up to `limit` for the paints handed out; whether none is left.
    #[must_use]
    pub fn drained(&self, limit: Duration) -> bool {
        let (count, _) = self
            .paints
            .done
            .wait_timeout_while(self.paints.count(), limit, |count| *count > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *count == 0
    }

    /// Whether a paint found the surface lost or out of date since the last time this was asked.
    pub fn take_lost(&self) -> bool {
        self.lost.swap(false, Ordering::AcqRel)
    }
}

/// Says that a [`WindowTarget`]'s window goes away ([`WindowTarget::retire`]).
#[derive(Clone, Debug, Default)]
pub struct Retirer(Arc<AtomicBool>);

impl Retirer {
    pub fn retire(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// One paint of a [`WindowTarget`], until it's done or dropped without running.
#[derive(Debug)]
pub struct PaintTicket<S, W> {
    /// Always there until the drop.
    target: Option<Arc<WindowTarget<S, W>>>,
    paints: Arc<Paints>,
}

impl<S, W> PaintTicket<S, W> {
    /// The surface to draw in; `None` once the window is going away. Asked again before presenting:
    /// a window can go while its picture is drawn.
    pub fn surface(&self) -> Option<&S> {
        let target = self.target.as_ref()?;
        (!target.retired()).then_some(&target.surface)
    }

    /// The surface has to be configured again.
    pub fn lost(&self) {
        if let Some(target) = &self.target {
            target.lost.store(true, Ordering::Release);
        }
    }
}

impl<S, W> Drop for PaintTicket<S, W> {
    fn drop(&mut self) {
        self.target = None;
        *self.paints.count() -= 1;
        self.paints.done.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    type Dropped = Arc<Mutex<Vec<&'static str>>>;

    struct Handle(&'static str, Dropped);

    impl Drop for Handle {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }

    fn target() -> (Arc<WindowTarget<Handle, Handle>>, Dropped) {
        let dropped = Dropped::default();
        let target = WindowTarget::new(Handle("surface", dropped.clone()), Handle("window", dropped.clone()));
        (target, dropped)
    }

    const SOON: Duration = Duration::from_millis(10);
    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn a_paint_keeps_the_surface_and_its_window() {
        let (target, dropped) = target();
        let paint = target.paint();
        // The activity goes to the background with the paint stuck in the driver.
        target.retire();
        assert!(!target.drained(SOON));
        drop(target);
        assert!(dropped.lock().unwrap().is_empty());
        assert!(paint.surface().is_none(), "nothing presents to it any more");
        drop(paint);
        assert_eq!(*dropped.lock().unwrap(), ["surface", "window"]);
    }

    #[test]
    fn nothing_is_configured_under_a_paint() {
        let (target, _) = target();
        assert!(target.drained(Duration::ZERO));
        let (acquired, has) = channel();
        let (release, released) = channel::<()>();
        let paint = target.paint();
        let painter = std::thread::spawn(move || {
            assert!(paint.surface().is_some());
            acquired.send(()).unwrap();
            released.recv().unwrap();
        });
        has.recv().unwrap();
        // A resize while the paint has the surface's texture.
        assert!(!target.drained(SOON));
        release.send(()).unwrap();
        let since = std::time::Instant::now();
        assert!(target.drained(LONG));
        assert!(since.elapsed() < LONG, "woken by the paint, not by the limit");
        assert_eq!(Arc::strong_count(&target), 1, "the paint let go of it first");
        painter.join().unwrap();
        // One that never ran (the render thread dropped it) counts as done too.
        drop(target.paint());
        assert!(target.drained(Duration::ZERO));
    }

    #[test]
    fn a_window_knows_only_its_own_paints() {
        let (old, _) = target();
        let stuck = old.paint();
        old.retire();
        let (new, _) = target();
        assert!(new.drained(Duration::ZERO));
        stuck.lost();
        assert!(!new.take_lost());
        assert!(new.paint().surface().is_some());
        new.paint().lost();
        assert!(new.take_lost());
        assert!(!new.take_lost());
    }
}
