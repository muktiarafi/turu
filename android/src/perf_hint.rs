//! Android ADPF performance hint sessions (`APerformanceHintSession`, API 33+),
//! `ANativeWindow_setFrameRate` (API 30+), and M0 CPU core/clock telemetry
//! (`docs/PERF_HINT_PROPOSAL.md`).
//!
//! Pure decision and parsing logic lives at the top level so it compiles and is unit-tested on
//! non-Android hosts (`android/tests/perf_hint.rs`); all NDK FFI and engine-thread glue is gated
//! behind `#[cfg(target_os = "android")]`.

use std::time::Duration;

/// Parses field 39 (`processor`, the CPU number the thread last executed on) from Linux
/// `/proc/self/task/<tid>/stat`.
///
/// Uses the last `')'` to skip field 2 (`comm`) so thread names containing spaces or parentheses
/// (e.g. `(Turu Engine (1))`) never shift subsequent fields.
pub fn parse_stat_cpu(stat: &str) -> Option<u32> {
    let close = stat.rfind(')')?;
    // Field 3 (`state`) is index 0 after `')'`, so field 39 (`processor`) is index 36 (`39 - 3`).
    stat.get(close + 1..)?
        .split_whitespace()
        .nth(36)?
        .parse()
        .ok()
}

/// Converts a game frame rate (FPS) into a target frame duration in nanoseconds for ADPF.
///
/// Non-finite values default to 30 FPS; finite values are clamped to `1.0..=1000.0`.
pub fn target_ns_for_fps(frame_rate: f64) -> i64 {
    let fps = if frame_rate.is_finite() {
        frame_rate
    } else {
        30.0
    };
    let clamped = fps.clamp(1.0, 1000.0);
    (1_000_000_000.0 / clamped).round() as i64
}

/// Platform backend for ADPF performance hint sessions.
pub trait HintBackend {
    type Session;
    fn is_supported(&self) -> bool;
    fn create_session(&mut self, tids: &[i32], target_ns: i64) -> Option<Self::Session>;
    fn update_target(&mut self, session: &mut Self::Session, target_ns: i64) -> i32;
    fn report_actual(&mut self, session: &mut Self::Session, actual_ns: i64) -> i32;
    fn close_session(&mut self, session: Self::Session);
}

/// Current slot visibility and thermal/headless gating inputs for the hint session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionGate {
    pub on_screen: bool,
    pub headless: bool,
    pub cooling: bool,
}

/// Why no performance hint session is currently open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Disabled,
    Unsupported,
    OffScreen,
    Headless,
    Cooling,
    CreateFailed,
}

/// Copyable snapshot of [`Controller`] state for lock-protected telemetry reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub open: bool,
    pub close_reason: CloseReason,
    pub target_ns: i64,
    pub reports: u64,
    pub last_report_rc: Option<i32>,
}

impl StatusSnapshot {
    pub fn summary(&self) -> String {
        if self.open {
            format!(
                "open (target {:.1} ms, {} reports, last rc {})",
                self.target_ns as f64 / 1_000_000.0,
                self.reports,
                self.last_report_rc
                    .map_or_else(|| "none".to_owned(), |rc| rc.to_string())
            )
        } else {
            let reason = match self.close_reason {
                CloseReason::Disabled => "--no-perf-hint",
                CloseReason::Unsupported => "unsupported",
                CloseReason::OffScreen => "off screen",
                CloseReason::Headless => "headless",
                CloseReason::Cooling => "cooling",
                CloseReason::CreateFailed => "create failed",
            };
            format!("closed ({reason})")
        }
    }
}

struct ActiveSession<S> {
    raw: S,
    tids: Vec<i32>,
    target_ns: i64,
}

/// Pure state machine managing a single ADPF performance hint session for a slot.
pub struct Controller<B: HintBackend> {
    enabled: bool,
    backend: B,
    session: Option<ActiveSession<B::Session>>,
    close_reason: CloseReason,
    create_failed: bool,
    reports: u64,
    last_report_rc: Option<i32>,
}

impl<B: HintBackend> Controller<B> {
    pub fn new(backend: B, enabled: bool) -> Self {
        Self {
            enabled,
            backend,
            session: None,
            close_reason: if enabled {
                CloseReason::OffScreen
            } else {
                CloseReason::Disabled
            },
            create_failed: false,
            reports: 0,
            last_report_rc: None,
        }
    }

    fn close(&mut self, reason: CloseReason) {
        if let Some(active) = self.session.take() {
            self.backend.close_session(active.raw);
        }
        self.close_reason = reason;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.close(CloseReason::Disabled);
            self.create_failed = false;
        }
    }

    pub fn close_off_screen(&mut self) {
        self.create_failed = false;
        self.close(CloseReason::OffScreen);
    }

    pub fn sync(&mut self, gate: SessionGate, tids: &[i32], frame_rate: f64) {
        if !self.enabled {
            self.close(CloseReason::Disabled);
            self.create_failed = false;
            return;
        }
        if !self.backend.is_supported() {
            self.close(CloseReason::Unsupported);
            return;
        }
        if gate.cooling {
            self.close(CloseReason::Cooling);
            self.create_failed = false;
            return;
        }
        if !gate.on_screen {
            self.close(CloseReason::OffScreen);
            self.create_failed = false;
            return;
        }
        if gate.headless {
            self.close(CloseReason::Headless);
            self.create_failed = false;
            return;
        }
        if tids.is_empty() {
            return;
        }
        let target_ns = target_ns_for_fps(frame_rate);
        if self
            .session
            .as_ref()
            .is_some_and(|active| active.tids.as_slice() != tids)
        {
            self.close(CloseReason::OffScreen);
            self.create_failed = false;
        }
        if let Some(active) = self.session.as_mut() {
            if (target_ns - active.target_ns).abs() >= 100_000 {
                let _ = self.backend.update_target(&mut active.raw, target_ns);
                active.target_ns = target_ns;
            }
        } else if !self.create_failed {
            match self.backend.create_session(tids, target_ns) {
                Some(raw) => {
                    self.session = Some(ActiveSession {
                        raw,
                        tids: tids.to_vec(),
                        target_ns,
                    });
                }
                None => {
                    self.create_failed = true;
                    self.close_reason = CloseReason::CreateFailed;
                }
            }
        }
    }

    pub fn report_frame(
        &mut self,
        tick: Duration,
        drawn_engine: Option<Duration>,
        render_thread_picture: Option<Duration>,
        skipped_draw_estimate: Option<Duration>,
    ) {
        let Some(active) = self.session.as_mut() else {
            return;
        };
        let actual = match drawn_engine {
            Some(engine_draw) => tick
                .saturating_add(engine_draw)
                .max(render_thread_picture.unwrap_or(Duration::ZERO)),
            None => {
                // Turu: when Screen::behind skips a draw, reporting tick alone (~1-3 ms) against a
                // 33.3 ms target would tell ADPF's PID controller that the frame used <10% of budget
                // and cause CPU downclocking right when draws don't fit. Include the running draw
                // estimate when known (falling back to tick alone if zero).
                tick.saturating_add(skipped_draw_estimate.unwrap_or(Duration::ZERO))
            }
        };
        let actual_ns = actual.as_nanos().clamp(1, i64::MAX as u128) as i64;
        let rc = self.backend.report_actual(&mut active.raw, actual_ns);
        self.reports += 1;
        self.last_report_rc = Some(rc);
    }

    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn snapshot(&self) -> StatusSnapshot {
        StatusSnapshot {
            open: self.session.is_some(),
            close_reason: self.close_reason,
            target_ns: self.session.as_ref().map_or(0, |active| active.target_ns),
            reports: self.reports,
            last_report_rc: self.last_report_rc,
        }
    }
}

impl<B: HintBackend> Drop for Controller<B> {
    fn drop(&mut self) {
        if let Some(active) = self.session.take() {
            self.backend.close_session(active.raw);
        }
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::{Controller, HintBackend, SessionGate, StatusSnapshot, parse_stat_cpu};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    const ANATIVEWINDOW_FRAME_RATE_COMPATIBILITY_DEFAULT: i8 = 0;

    struct AdpfSymbols {
        get_manager: unsafe extern "C" fn() -> *mut libc::c_void,
        create_session:
            unsafe extern "C" fn(*mut libc::c_void, *const i32, usize, i64) -> *mut libc::c_void,
        update_target: unsafe extern "C" fn(*mut libc::c_void, i64) -> libc::c_int,
        report_actual: unsafe extern "C" fn(*mut libc::c_void, i64) -> libc::c_int,
        close_session: unsafe extern "C" fn(*mut libc::c_void),
    }

    struct LibAndroid {
        adpf: Option<AdpfSymbols>,
        set_frame_rate: Option<unsafe extern "C" fn(*mut libc::c_void, f32, i8) -> i32>,
    }

    macro_rules! load_sym {
        ($handle:expr, $name:expr, $ty:ty) => {{
            // SAFETY: `$handle` is a non-null `dlopen` handle for `libandroid.so` and `$name` is a
            // static NUL-terminated C string; `dlsym` returns null when the device's API level
            // does not export the symbol.
            let ptr = unsafe { libc::dlsym($handle, $name.as_ptr()) };
            if ptr.is_null() {
                None
            } else {
                // SAFETY: POSIX `dlsym` returned a non-null function pointer for the named
                // `libandroid.so` symbol whose NDK ABI matches `$ty`.
                Some(unsafe { std::mem::transmute::<*mut libc::c_void, $ty>(ptr) })
            }
        }};
    }

    /// Resolves all API 33 ADPF symbols from a `libandroid.so` handle.
    ///
    /// # Safety
    ///
    /// `handle` must be a valid, non-null library handle returned by `dlopen` (and not yet closed
    /// with `dlclose`).
    unsafe fn load_adpf(handle: *mut libc::c_void) -> Option<AdpfSymbols> {
        Some(AdpfSymbols {
            get_manager: load_sym!(
                handle,
                c"APerformanceHint_getManager",
                unsafe extern "C" fn() -> *mut libc::c_void
            )?,
            create_session: load_sym!(
                handle,
                c"APerformanceHint_createSession",
                unsafe extern "C" fn(
                    *mut libc::c_void,
                    *const i32,
                    usize,
                    i64,
                ) -> *mut libc::c_void
            )?,
            update_target: load_sym!(
                handle,
                c"APerformanceHint_updateTargetWorkDuration",
                unsafe extern "C" fn(*mut libc::c_void, i64) -> libc::c_int
            )?,
            report_actual: load_sym!(
                handle,
                c"APerformanceHint_reportActualWorkDuration",
                unsafe extern "C" fn(*mut libc::c_void, i64) -> libc::c_int
            )?,
            close_session: load_sym!(
                handle,
                c"APerformanceHint_closeSession",
                unsafe extern "C" fn(*mut libc::c_void)
            )?,
        })
    }

    fn libandroid() -> &'static LibAndroid {
        static LIB: OnceLock<LibAndroid> = OnceLock::new();
        LIB.get_or_init(|| {
            // SAFETY: `c"libandroid.so"` is a static NUL-terminated string; `dlopen` returns either
            // a valid library handle or null. We keep the handle open for the lifetime of the
            // process (already loaded by the Android runtime) so all resolved symbols remain valid.
            let mut handle = unsafe {
                libc::dlopen(
                    c"libandroid.so".as_ptr(),
                    libc::RTLD_NOLOAD | libc::RTLD_NOW,
                )
            };
            if handle.is_null() {
                // SAFETY: same invariants as the `RTLD_NOLOAD` call above.
                handle = unsafe { libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW) };
            }
            if handle.is_null() {
                return LibAndroid {
                    adpf: None,
                    set_frame_rate: None,
                };
            }

            // SAFETY: `handle` is a non-null `dlopen` handle for `libandroid.so`.
            let adpf = unsafe { load_adpf(handle) };
            let set_frame_rate = load_sym!(
                handle,
                c"ANativeWindow_setFrameRate",
                unsafe extern "C" fn(*mut libc::c_void, f32, i8) -> i32
            );

            LibAndroid {
                adpf,
                set_frame_rate,
            }
        })
    }

    struct NdkHintBackend {
        /// Non-null `APerformanceHintManager*` stored as `usize` so the backend is `Send + Sync`.
        manager: Option<usize>,
    }

    impl NdkHintBackend {
        fn new() -> Self {
            let manager = libandroid().adpf.as_ref().and_then(|adpf| {
                // SAFETY: `APerformanceHint_getManager` takes no arguments and returns either a
                // process-lifetime singleton manager pointer or null when unsupported.
                let ptr = unsafe { (adpf.get_manager)() };
                (!ptr.is_null()).then_some(ptr as usize)
            });
            Self { manager }
        }
    }

    impl HintBackend for NdkHintBackend {
        type Session = *mut libc::c_void;

        fn is_supported(&self) -> bool {
            self.manager.is_some()
        }

        fn create_session(&mut self, tids: &[i32], target_ns: i64) -> Option<Self::Session> {
            let manager = self.manager? as *mut libc::c_void;
            let adpf = libandroid().adpf.as_ref()?;
            // SAFETY: `manager` is the non-null process-lifetime singleton from
            // `APerformanceHint_getManager`, `tids.as_ptr()` is valid for `tids.len()` `i32`
            // elements for the duration of the call, and `createSession` returns either an owned
            // session pointer or null.
            let session =
                unsafe { (adpf.create_session)(manager, tids.as_ptr(), tids.len(), target_ns) };
            (!session.is_null()).then_some(session)
        }

        fn update_target(&mut self, session: &mut Self::Session, target_ns: i64) -> i32 {
            let Some(adpf) = libandroid().adpf.as_ref() else {
                return -1;
            };
            // SAFETY: `*session` is a live handle returned by `APerformanceHint_createSession`
            // and has not been passed to `close_session`.
            unsafe { (adpf.update_target)(*session, target_ns) }
        }

        fn report_actual(&mut self, session: &mut Self::Session, actual_ns: i64) -> i32 {
            let Some(adpf) = libandroid().adpf.as_ref() else {
                return -1;
            };
            // SAFETY: `*session` is a live handle returned by `APerformanceHint_createSession`
            // and has not been passed to `close_session`.
            unsafe { (adpf.report_actual)(*session, actual_ns) }
        }

        fn close_session(&mut self, session: Self::Session) {
            if let Some(adpf) = libandroid().adpf.as_ref() {
                // SAFETY: `session` is a live handle returned by `APerformanceHint_createSession`,
                // consumed by value here so it is closed exactly once.
                unsafe { (adpf.close_session)(session) };
            }
        }
    }

    static ENABLED: AtomicBool = AtomicBool::new(true);
    static ENGINE_TID: AtomicI32 = AtomicI32::new(0);
    static RENDER_TID: AtomicI32 = AtomicI32::new(0);
    static LAST_STATUS: Mutex<Option<StatusSnapshot>> = Mutex::new(None);

    pub(crate) struct ControllerSlot(Controller<NdkHintBackend>);

    fn with_controller<R>(f: impl FnOnce(&mut Controller<NdkHintBackend>) -> R) -> R {
        crate::ENGINE_TLS.with(|tls| {
            let mut slot = tls.perf_hint.borrow_mut();
            let controller = slot.get_or_insert_with(|| {
                ControllerSlot(Controller::new(
                    NdkHintBackend::new(),
                    ENABLED.load(Ordering::Relaxed),
                ))
            });
            f(&mut controller.0)
        })
    }

    fn set_last_status(status: StatusSnapshot) {
        *LAST_STATUS
            .lock()
            .expect("perf_hint LAST_STATUS lock poisoned") = Some(status);
    }

    /// Sets the surface's preferred frame rate via `ANativeWindow_setFrameRate` (API 30+).
    ///
    /// No-op when disabled via `--no-perf-hint` (except `fps == 0.0` resets) or on API 26–29.
    pub fn set_window_frame_rate(window: &ndk::native_window::NativeWindow, fps: f32) {
        if fps != 0.0 && !ENABLED.load(Ordering::Relaxed) {
            return;
        }
        let Some(set_frame_rate) = libandroid().set_frame_rate else {
            return;
        };
        // SAFETY: `window.ptr()` is a valid non-null `ANativeWindow*` held alive by `window` for
        // the duration of this call; `ANativeWindow_setFrameRate` accepts the window pointer,
        // frame rate in Hz (0.0 resets to platform default), and compatibility constant.
        let rc = unsafe {
            set_frame_rate(
                window.ptr().as_ptr().cast::<libc::c_void>(),
                fps,
                ANATIVEWINDOW_FRAME_RATE_COMPATIBILITY_DEFAULT,
            )
        };
        if rc != 0 {
            tracing::debug!(
                target: "ruffle_aqw_perf",
                "ANativeWindow_setFrameRate({fps}) returned {rc}"
            );
        }
    }

    /// Enables or disables ADPF performance hints (controlled by `--no-perf-hint`).
    pub fn set_enabled(enabled: bool) {
        ENABLED.store(enabled, Ordering::Relaxed);
        with_controller(|controller| {
            controller.set_enabled(enabled);
            set_last_status(controller.snapshot());
        });
    }

    /// Records the engine thread's (and, if active, render thread's) OS TIDs and logs `/proc/self/cpuset`.
    pub fn init_engine_thread(player: Option<&ruffle_core::Player>) {
        // SAFETY: `gettid` is async-signal-safe and takes no arguments.
        let engine_tid = unsafe { libc::gettid() };
        ENGINE_TID.store(engine_tid, Ordering::Relaxed);
        let render_tid = player.and_then(|p| {
            ruffle_render_wgpu::render_thread::on_render_thread::<crate::screen::MovieTexture, _>(
                p.renderer(),
                || {
                    // SAFETY: `gettid` is async-signal-safe and takes no arguments.
                    unsafe { libc::gettid() }
                },
            )
        });
        RENDER_TID.store(render_tid.unwrap_or(0), Ordering::Relaxed);
        if let Ok(cpuset) = std::fs::read_to_string("/proc/self/cpuset") {
            tracing::info!(target: "ruffle_aqw_perf", "slot cpuset: {}", cpuset.trim());
        }
        with_controller(|controller| {
            set_last_status(controller.snapshot());
        });
    }

    /// Closes any open hint session immediately when the slot detaches from the screen.
    pub fn off_screen() {
        with_controller(|controller| {
            let was_open = controller.is_open();
            controller.close_off_screen();
            let snapshot = controller.snapshot();
            if was_open {
                tracing::debug!(target: "ruffle_aqw_perf", "perf hint: {}", snapshot.summary());
            }
            set_last_status(snapshot);
        });
    }

    /// Syncs session state and reports frame work on each game tick on the engine thread.
    pub fn on_frame_step(
        gate: SessionGate,
        frame_rate: f64,
        tick: Option<Duration>,
        drawn_engine: Option<Duration>,
        render_thread_picture: Option<Duration>,
        skipped_draw_estimate: Option<Duration>,
    ) {
        let engine_tid = ENGINE_TID.load(Ordering::Relaxed);
        if engine_tid <= 0 {
            return;
        }
        let render_tid = RENDER_TID.load(Ordering::Relaxed);
        let tids_buf = [engine_tid, render_tid];
        let tids = if render_tid > 0 {
            &tids_buf[..2]
        } else {
            &tids_buf[..1]
        };
        with_controller(|controller| {
            controller.sync(gate, tids, frame_rate);
            if let Some(tick) = tick {
                controller.report_frame(
                    tick,
                    drawn_engine,
                    render_thread_picture,
                    skipped_draw_estimate,
                );
            }
            set_last_status(controller.snapshot());
        });
    }

    fn thread_cpu_part(label: &str, tid: i32) -> String {
        let stat = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")).ok();
        let Some(cpu) = stat.as_deref().and_then(parse_stat_cpu) else {
            return format!("{label} cpu?");
        };
        let freq_mhz = std::fs::read_to_string(format!(
            "/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_cur_freq"
        ))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|khz| khz / 1000);
        match freq_mhz {
            Some(mhz) => format!("{label} cpu{cpu} {mhz} MHz"),
            None => format!("{label} cpu{cpu}"),
        }
    }

    /// Formats the M0 CPU core/clock and M1 ADPF session telemetry line for `--perf-log`.
    pub fn report_line() -> String {
        let engine_tid = ENGINE_TID.load(Ordering::Relaxed);
        let render_tid = RENDER_TID.load(Ordering::Relaxed);
        let mut cpu_parts = Vec::with_capacity(2);
        if engine_tid > 0 {
            cpu_parts.push(thread_cpu_part("engine", engine_tid));
        }
        if render_tid > 0 {
            cpu_parts.push(thread_cpu_part("render", render_tid));
        }
        let cpu_str = if cpu_parts.is_empty() {
            "n/a".to_owned()
        } else {
            cpu_parts.join(", ")
        };
        let status = *LAST_STATUS
            .lock()
            .expect("perf_hint LAST_STATUS lock poisoned");
        let summary = status.map_or_else(|| "uninitialized".to_owned(), |s| s.summary());
        format!("cpu: {cpu_str}; perf hint: {summary}")
    }
}

#[cfg(target_os = "android")]
pub(crate) use android::ControllerSlot;
#[cfg(target_os = "android")]
pub use android::{
    init_engine_thread, off_screen, on_frame_step, report_line, set_enabled, set_window_frame_rate,
};
