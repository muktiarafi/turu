//! OpenGL ES as a safe default (docs/GL_RENDERER_PROPOSAL.md, "Step 1"): OpenGL ES that stops
//! Turu while it starts drawing or crashes natively mid-session falls back to Vulkan, and GL
//! errors reach the debug log ([`report_gl_errors`]).
//!
//! Automatic tries OpenGL ES first (`screen::gpu`). A GL driver that fails to make a device
//! falls through to Vulkan there, but one that crashes later (compiling the shaders, the first
//! draws, or mid-session in the driver) took the slot down, with nothing to fall back to. The
//! file-backed startup and runtime native-crash rules live in `turu_frontend::gl_guard` so host
//! unit tests run them.
//!
//! Counted at the first picture, not at the device: a slot started again without a window (the
//! service after a kill) draws nothing and mustn't count. Two in a row (or two runtime native
//! crashes in 24 hours), not one: a swipe away or a kill in the first minute isn't a crash, and
//! two of those in a row are rare. The slots share the startup and runtime-crash files (one GPU,
//! one driver) and each slot writes its own active-GL marker only once it finishes starting.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use turu_frontend::gl_guard;
use turu_frontend::turu;

/// How long a start on OpenGL ES draws before it counts as finished...
const SURVIVED_AFTER: Duration = Duration::from_secs(60);
/// ...and how many pictures at least.
const SURVIVED_PICTURES: u32 = 300;

struct Watch {
    root: PathBuf,
    slot: u32,
    /// The start's count, when it was written (before the first picture).
    counted: Option<(Instant, u32)>,
    pictures: u32,
    /// Nothing (more) to watch: not on OpenGL ES, or this start finished.
    done: bool,
    /// Automatic tries Vulkan first in this slot.
    vulkan_first: bool,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn watch() -> std::sync::MutexGuard<'static, Option<Watch>> {
    WATCH.lock().unwrap_or_else(|e| e.into_inner())
}

/// At the slot's start, with Automatic chosen: whether to try Vulkan first, because OpenGL ES
/// didn't finish its last [`gl_guard::LIMIT`] starts or crashed natively while running (`root`:
/// the data folder, `last_exit`: `(exit_time_ms, exit_reason)` from `ApplicationExitInfo`).
pub(crate) fn vulkan_first(root: &Path, slot: u32, last_exit: (i64, i32)) -> bool {
    let decision = gl_guard::check_at_start(root, slot, turu::VERSION, last_exit);
    let logs = &turu::bot().logs.debug;
    if decision.unfinished >= gl_guard::LIMIT {
        logs.push(format!(
            "Graphics: OpenGL ES stopped Turu in its last {} starts on this phone: Vulkan \
             first (Options > Application > Graphics tries OpenGL ES again)",
            decision.unfinished
        ));
    } else if decision.unfinished > 0 {
        logs.push(format!(
            "Graphics: OpenGL ES didn't finish its last start ({} of {} before Vulkan \
             is tried first)",
            decision.unfinished,
            gl_guard::LIMIT
        ));
    }
    if decision.runtime_crashes >= gl_guard::LIMIT {
        logs.push(format!(
            "Graphics: OpenGL ES crashed {} times while running on this phone: Vulkan first \
             (Options > Application > Graphics tries OpenGL ES again)",
            decision.runtime_crashes
        ));
    } else if decision.runtime_crashes > 0 && !decision.vulkan_first {
        logs.push(format!(
            "Graphics: OpenGL ES crashed while running ({} of {} in 24 hours before Vulkan \
             is tried first)",
            decision.runtime_crashes,
            gl_guard::LIMIT
        ));
    }
    *watch() = Some(Watch {
        root: root.to_path_buf(),
        slot,
        counted: None,
        pictures: 0,
        done: decision.vulkan_first,
        vulkan_first: decision.vulkan_first,
    });
    decision.vulkan_first
}

/// Once the GPU is set up: whether the game draws with OpenGL ES under Automatic. Otherwise
/// there's nothing to watch (Vulkan, or OpenGL ES chosen in Options: the user's choice stands).
/// The active-GL marker is only armed in [`before_picture`] once this slot finishes starting.
pub(crate) fn started(root: &Path, slot: u32, watched_gl: bool) {
    if !watched_gl {
        if let Some(watch) = watch().as_mut() {
            watch.done = true;
        }
        gl_guard::set_active_gl(root, slot, turu::VERSION, false);
    }
}

/// Clears slot `slot`'s active-GL marker when it isn't running under Automatic graphics (explicit
/// OpenGL ES, explicit Vulkan, or a Protocol slot).
pub(crate) fn clear_active(root: &Path, slot: u32) {
    gl_guard::set_active_gl(root, slot, turu::VERSION, false);
}

/// Before each picture the game renders: counts the start at the first, and clears the count and
/// arms the slot's active-GL marker once the start has finished.
pub(crate) fn before_picture() {
    let mut guard = watch();
    let Some(watch) = guard.as_mut().filter(|watch| !watch.done) else {
        return;
    };
    match watch.counted {
        None => {
            let count = gl_guard::record_start_in(&watch.root, turu::VERSION);
            watch.counted = Some((Instant::now(), count));
        }
        Some((since, _)) => {
            watch.pictures += 1;
            if watch.pictures >= SURVIVED_PICTURES && since.elapsed() >= SURVIVED_AFTER {
                watch.done = true;
                gl_guard::clear_starts_in(&watch.root);
                gl_guard::set_active_gl(&watch.root, watch.slot, turu::VERSION, true);
                tracing::info!("OpenGL ES finished starting");
            }
        }
    }
}

/// Whether Automatic tries Vulkan first in this slot (for Options' label).
pub(crate) fn falling_back() -> bool {
    watch().as_ref().is_some_and(|watch| watch.vulkan_first)
}

/// Options' choice of graphics changed: OpenGL ES gets its tries again (`root`: the data
/// folder).
pub(crate) fn reset(root: &Path) {
    gl_guard::reset_in(root);
}

/// Each tick: the GL errors wgpu-hal found (`ruffle_render_wgpu::take_gl_errors`), every 5 s. A
/// failed GL call only sets a flag and the picture goes wrong silently, so the first of each
/// kind goes into the debug log (Diagnostics > Logs, with the GPU's line above it for a report),
/// and every one into logcat.
pub(crate) fn report_gl_errors() {
    static LAST: Mutex<Option<(Instant, Vec<&'static str>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (at, logged) = last.get_or_insert_with(|| (Instant::now(), Vec::new()));
    if at.elapsed() < Duration::from_secs(5) {
        return;
    }
    *at = Instant::now();
    for (name, checks) in ruffle_render_wgpu::take_gl_errors() {
        tracing::warn!("OpenGL error {name} ({checks} of the checks since the last report)");
        if !logged.contains(&name) {
            logged.push(name);
            turu::bot().logs.debug.push(format!(
                "Graphics: OpenGL error {name}: the picture may be wrong (Diagnostics > Logs > \
                 Share, with the Graphics line above, helps fix it)"
            ));
        }
    }
}
