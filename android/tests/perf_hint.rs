// Host-only integration tests for `perf_hint`'s pure state machine (`lib.rs` is
// `#![cfg(target_os = "android")]`, so `#[path]` includes `src/perf_hint.rs` directly; on Android
// targets `src/perf_hint.rs` is checked as part of the library crate where `crate::screen` exists).
#![cfg(not(target_os = "android"))]

#[path = "../src/perf_hint.rs"]
mod perf_hint;

use perf_hint::{
    CloseReason, Controller, HintBackend, SessionGate, parse_stat_cpu, target_ns_for_fps,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
struct FakeState {
    supported: bool,
    fail_create: bool,
    next_id: u32,
    created: Vec<(u32, Vec<i32>, i64)>,
    updated: Vec<(u32, i64)>,
    reported: Vec<(u32, i64)>,
    closed: Vec<u32>,
}

#[derive(Clone)]
struct FakeBackend(Rc<RefCell<FakeState>>);

impl FakeBackend {
    fn new(supported: bool) -> Self {
        Self(Rc::new(RefCell::new(FakeState {
            supported,
            ..FakeState::default()
        })))
    }
}

impl HintBackend for FakeBackend {
    type Session = u32;

    fn is_supported(&self) -> bool {
        self.0.borrow().supported
    }

    fn create_session(&mut self, tids: &[i32], target_ns: i64) -> Option<Self::Session> {
        let mut state = self.0.borrow_mut();
        if state.fail_create {
            state.created.push((0, tids.to_vec(), target_ns));
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        state.created.push((id, tids.to_vec(), target_ns));
        Some(id)
    }

    fn update_target(&mut self, session: &mut Self::Session, target_ns: i64) -> i32 {
        self.0.borrow_mut().updated.push((*session, target_ns));
        0
    }

    fn report_actual(&mut self, session: &mut Self::Session, actual_ns: i64) -> i32 {
        self.0.borrow_mut().reported.push((*session, actual_ns));
        0
    }

    fn close_session(&mut self, session: Self::Session) {
        self.0.borrow_mut().closed.push(session);
    }
}

const ON_SCREEN: SessionGate = SessionGate {
    on_screen: true,
    headless: false,
    cooling: false,
};

#[test]
fn opens_session_on_screen_and_reports_drawn_and_skipped_frames() {
    let backend = FakeBackend::new(true);
    let mut ctrl = Controller::new(backend.clone(), true);

    ctrl.sync(ON_SCREEN, &[101, 202], 30.0);
    assert!(ctrl.is_open());
    assert_eq!(
        backend.0.borrow().created,
        vec![(1, vec![101, 202], 33_333_333)]
    );

    // Drawn frame: engine work = 4 ms + 12 ms = 16 ms, render thread = 19 ms -> report max (19 ms).
    ctrl.report_frame(
        Duration::from_millis(4),
        Some(Duration::from_millis(12)),
        Some(Duration::from_millis(19)),
        None,
    );
    // Skipped draw with running estimate: 3 ms + 35 ms = 38 ms (> 33.3 ms target).
    ctrl.report_frame(
        Duration::from_millis(3),
        None,
        None,
        Some(Duration::from_millis(35)),
    );
    // Skipped draw with no estimate: falls back to tick alone (3 ms).
    ctrl.report_frame(Duration::from_millis(3), None, None, None);

    assert_eq!(
        backend.0.borrow().reported,
        vec![(1, 19_000_000), (1, 38_000_000), (1, 3_000_000)]
    );
    let snapshot = ctrl.snapshot();
    assert!(snapshot.open);
    assert_eq!(snapshot.target_ns, 33_333_333);
    assert_eq!(snapshot.reports, 3);
    assert_eq!(snapshot.last_report_rc, Some(0));
    assert!(
        snapshot
            .summary()
            .contains("open (target 33.3 ms, 3 reports, last rc 0)")
    );

    drop(ctrl);
    assert_eq!(backend.0.borrow().closed, vec![1]);
}

#[test]
fn cooling_off_screen_and_headless_close_session_and_recover() {
    let backend = FakeBackend::new(true);
    let mut ctrl = Controller::new(backend.clone(), true);

    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());

    // Cooling wins over on-screen.
    ctrl.sync(
        SessionGate {
            cooling: true,
            ..ON_SCREEN
        },
        &[101],
        30.0,
    );
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.snapshot().close_reason, CloseReason::Cooling);
    assert_eq!(ctrl.snapshot().summary(), "closed (cooling)");
    assert_eq!(backend.0.borrow().closed, vec![1]);

    // Recover when cooling ends.
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());
    assert_eq!(backend.0.borrow().created.len(), 2);

    // Off-screen closes session.
    ctrl.sync(
        SessionGate {
            on_screen: false,
            ..ON_SCREEN
        },
        &[101],
        30.0,
    );
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.snapshot().close_reason, CloseReason::OffScreen);
    assert_eq!(ctrl.snapshot().summary(), "closed (off screen)");

    // Recover, then close on headless.
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());
    ctrl.sync(
        SessionGate {
            headless: true,
            ..ON_SCREEN
        },
        &[101],
        30.0,
    );
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.snapshot().close_reason, CloseReason::Headless);
    assert_eq!(ctrl.snapshot().summary(), "closed (headless)");

    // Recover, then disable via `--no-perf-hint`.
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());
    ctrl.set_enabled(false);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.snapshot().close_reason, CloseReason::Disabled);
    assert_eq!(ctrl.snapshot().summary(), "closed (--no-perf-hint)");

    // Stays closed while disabled, recovers once re-enabled.
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(!ctrl.is_open());
    ctrl.set_enabled(true);
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());
    assert_eq!(backend.0.borrow().created.len(), 5);
}

#[test]
fn updates_target_duration_when_set_fps_changes() {
    let backend = FakeBackend::new(true);
    let mut ctrl = Controller::new(backend.clone(), true);

    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert_eq!(backend.0.borrow().created.len(), 1);

    // Tiny jitter (< 0.1 ms = 100_000 ns) does not spam `update_target`.
    ctrl.sync(ON_SCREEN, &[101], 30.0001);
    assert!(backend.0.borrow().updated.is_empty());

    // Set FPS change to 60 updates target in-place without recreating the session.
    ctrl.sync(ON_SCREEN, &[101], 60.0);
    assert_eq!(backend.0.borrow().created.len(), 1);
    assert!(backend.0.borrow().closed.is_empty());
    assert_eq!(backend.0.borrow().updated, vec![(1, 16_666_667)]);

    // Non-finite FPS falls back to 30 FPS.
    assert_eq!(target_ns_for_fps(f64::NAN), 33_333_333);
}

#[test]
fn create_failure_backs_off_until_gate_cycles() {
    let backend = FakeBackend::new(true);
    backend.0.borrow_mut().fail_create = true;
    let mut ctrl = Controller::new(backend.clone(), true);

    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.snapshot().close_reason, CloseReason::CreateFailed);
    assert_eq!(ctrl.snapshot().summary(), "closed (create failed)");
    assert_eq!(backend.0.borrow().created.len(), 1);

    // Subsequent on-screen ticks do not retry `create_session`.
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert_eq!(backend.0.borrow().created.len(), 1);

    // Cycling off-screen clears the backoff so returning on-screen tries again.
    ctrl.close_off_screen();
    backend.0.borrow_mut().fail_create = false;
    ctrl.sync(ON_SCREEN, &[101], 30.0);
    assert!(ctrl.is_open());
    assert_eq!(backend.0.borrow().created.len(), 2);
}

#[test]
fn parse_stat_cpu_handles_comm_with_spaces_and_parentheses() {
    // 52-field Linux `/proc/self/task/<tid>/stat` line:
    // field 1 = pid, field 2 = (comm), fields 3..=52 = 50 whitespace-separated fields,
    // with field 39 (`processor`) at index 36 after `')'` set to `7`.
    let stat = "4242 (Turu Engine (worker)) R 100 4242 4242 0 -1 4194304 1234 0 0 0 \
                50 10 0 0 20 0 12 0 98765 104857600 12345 18446744073709551615 0 0 0 0 0 \
                0 0 0 0 0 0 0 17 7 0 0 0 0 0 0 0 0 0 0 0 0 0";
    let close = stat.rfind(')').expect("closing paren");
    assert_eq!(stat[close + 1..].split_whitespace().count(), 50);
    assert_eq!(parse_stat_cpu(stat), Some(7));

    assert_eq!(parse_stat_cpu("123 (no-fields) R 1 2"), None);
    assert_eq!(parse_stat_cpu("malformed"), None);
}
