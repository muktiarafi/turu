//! Host stand-ins for the Android reliability handover at f849008e9.
//! The commands in ANDROID_RELIABILITY_HANDOVER.md append the functions under review.

use std::ffi::OsString;
use std::path::PathBuf;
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

// The restart probe supplies one in-memory record. No account, files or game are needed.
mod slots {
    pub fn slot() -> Option<u32> {
        Some(1)
    }
}

mod tracing {
    pub use std::println as info;
    pub use std::println as warn;
}

fn saved_password(_: &str) -> Option<String> {
    None
}

fn read_record() -> Option<Record> {
    Some(Record {
        script: PathBuf::from("Current.ts"),
        storage: Some("CurrentSettings".to_owned()),
        ..Record::default()
    })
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

    for (original, run, flag, name, storage) in [
        (
            None,
            false,
            "--run-script",
            "Current.ts",
            Some("CurrentSettings"),
        ),
        (Some("First.ts"), false, "--load-script", "First.ts", None),
        (Some("First.ts"), true, "--run-script", "First.ts", None),
    ] {
        *STORAGE.lock().unwrap() = None;
        let mut args: Vec<OsString> = open_args(None, None, original.map(str::to_owned), run)
            .into_iter()
            .map(OsString::from)
            .collect();
        prepare(&mut args);
        assert_eq!(args, [OsString::from(flag), OsString::from(name)]);
        assert_eq!(STORAGE.lock().unwrap().as_deref(), storage);
        println!("Restored {args:?} with options {storage:?}");
    }
}
