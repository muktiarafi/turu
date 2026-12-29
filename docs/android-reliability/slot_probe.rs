//! Host stand-ins for the Android reliability handover at f849008e9.
//! The commands in ANDROID_RELIABILITY_HANDOVER.md append the functions under review.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

// The detach probe holds the engine queue until the caller has timed out.
struct Player;
struct Screen;
static ATTACHED: AtomicBool = AtomicBool::new(true);
static WINDOW: Mutex<Option<()>> = Mutex::new(Some(()));
static ENGINE_TX: OnceLock<Sender<EngineEvent>> = OnceLock::new();

enum EngineEvent {
    Run(Box<dyn FnOnce(&mut Player) + Send>),
}

impl Screen {
    fn detach(&mut self) {
        ATTACHED.store(false, Ordering::SeqCst);
    }
}

fn lock_window() -> std::sync::MutexGuard<'static, Option<()>> {
    WINDOW.lock().unwrap()
}

fn with_screen(f: impl FnOnce(&mut Screen)) {
    f(&mut Screen);
}

fn set_heard(_: &mut Player, _: bool) {}
fn set_touchable(_: &mut Player, _: bool) {}

mod turu {
    pub struct Bot {
        pub state: StateLock,
    }

    pub struct StateLock;
    pub struct State {
        pub hidden_tab: bool,
    }

    impl StateLock {
        pub fn lock(&self) -> State {
            State { hidden_tab: false }
        }
    }

    pub fn bot() -> Bot {
        Bot { state: StateLock }
    }
    pub fn is_protocol_tab() -> bool {
        false
    }
    pub fn set_tab_shown(_: bool) {}
}

mod thermal {
    pub fn off_screen() {}
}

mod perf_hint {
    pub fn off_screen() {}
}

mod memory {
    pub fn trim(_: &mut super::Player, _: &str) {}
}

fn main() {
    let (tx, rx) = channel();
    ENGINE_TX.set(tx).unwrap();
    assert!(!detach_surface(Duration::from_millis(10)));
    assert!(lock_window().is_none());
    assert!(ATTACHED.load(Ordering::SeqCst));
    let EngineEvent::Run(work) = rx.try_recv().unwrap();
    work(&mut Player);
    assert!(!ATTACHED.load(Ordering::SeqCst));
    println!("The queued detach ran after the caller reported failure");

    let count = Arc::new(AtomicUsize::new(0));
    let ticket = PendingPaint::new(&count);
    let begin = Instant::now();
    wait_for_paints(&count);
    assert_eq!(count.load(Ordering::Acquire), 1);
    println!(
        "The wait returned after {:?} with one pending paint",
        begin.elapsed()
    );
    drop(ticket);
    wait_for_paints(&count);
    assert_eq!(count.load(Ordering::Acquire), 0);
}
