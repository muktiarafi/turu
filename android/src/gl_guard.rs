//! OpenGL ES as a safe default (docs/GL_RENDERER_PROPOSAL.md, "Step 1"): GL errors reach the debug
//! log ([`report_gl_errors`]), and OpenGL ES that crashes Turu, while it starts drawing or later,
//! can fall back to Vulkan. **That fallback is off** ([`VULKAN_AFTER_CRASHES`]).
//!
//! Automatic tries OpenGL ES first (`screen::gpu`). A GL driver that fails to make a device
//! falls through to Vulkan there, whatever the switch says. One that crashes later (compiling the
//! shaders, the first draws, or mid-session in the driver) takes the slot down, and only the
//! fallback, when it's on, changes what the next start tries. Its rules and their files live in
//! `turu_frontend::gl_guard` so host unit tests run them; this is the slot's side: when it marks
//! itself, and how its last process ended (`memory_kills`).
//!
//! Marked at the first picture, not at the device: a slot started again without a window (the
//! service after a kill) draws nothing and mustn't count. The slots share the crash files (one GPU,
//! one driver), and each has a mark of its own.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use turu_frontend::gl_guard::{self, LastExit, Phase};
use turu_frontend::turu;

/// How long a start on OpenGL ES draws before it counts as finished...
const SURVIVED_AFTER: Duration = Duration::from_secs(60);
/// ...and how many pictures at least.
const SURVIVED_PICTURES: u32 = 300;

/// Whether Automatic tries Vulkan first once Turu crashed with OpenGL ES. Off since 2026-12-28 (the
/// owner's choice): a native crash that isn't the graphics driver's looks the same and counted, so
/// phones whose OpenGL ES was fine kept landing on Vulkan, which misdraws or crashes on some. Off,
/// no slot marks itself and counts already in the data folder are ignored: a phone that had fallen
/// back draws with OpenGL ES from each slot's next start.
const VULKAN_AFTER_CRASHES: bool = false;

struct Watch {
    root: PathBuf,
    slot: u32,
    /// The slot's newest exit record at its start ([`LastExit::seen_ms`]).
    seen_ms: i64,
    /// When the start was marked (before the first picture).
    marked: Option<Instant>,
    pictures: u32,
    /// Nothing (more) to watch: not on OpenGL ES, this start finished, or the tab was closed.
    done: bool,
    /// Vulkan was due at the start.
    vulkan_due: bool,
    /// The tab was closed ([`closed`]).
    closed: bool,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn watch() -> std::sync::MutexGuard<'static, Option<Watch>> {
    WATCH.lock().unwrap_or_else(|e| e.into_inner())
}

/// At the slot's start, with Automatic chosen: whether to try Vulkan first, because OpenGL ES
/// crashed Turu [`gl_guard::LIMIT`] times (`root`: the data folder, `last_exit`: how the slot's
/// process last ended). Never while [`VULKAN_AFTER_CRASHES`] is off; without a [`Watch`] the rest
/// of the guard does nothing either.
pub(crate) fn vulkan_first(root: &Path, slot: u32, last_exit: LastExit) -> bool {
    if !VULKAN_AFTER_CRASHES {
        gl_guard::clear_mark(root, slot);
        return false;
    }
    let decision = gl_guard::check_at_start(root, slot, turu::VERSION, last_exit);
    let logs = &turu::bot().logs.debug;
    let limit = gl_guard::LIMIT;
    if decision.crashes >= limit {
        logs.push(format!(
            "Graphics: Turu crashed {} times with OpenGL ES on this phone: Vulkan first (Options > \
             Application > Graphics tries OpenGL ES again)",
            decision.crashes
        ));
    } else if decision.crashes > 0 && !decision.vulkan_first {
        logs.push(format!(
            "Graphics: Turu crashed with OpenGL ES ({} of {limit} in 24 hours before Vulkan is \
             tried first)",
            decision.crashes
        ));
    }
    if decision.unfinished >= limit {
        logs.push(format!(
            "Graphics: Turu's last {} starts with OpenGL ES on this phone didn't finish: Vulkan \
             first (Options > Application > Graphics tries OpenGL ES again)",
            decision.unfinished
        ));
    } else if decision.unfinished > 0 && !decision.vulkan_first {
        logs.push(format!(
            "Graphics: Turu's last start with OpenGL ES didn't finish ({} of {limit} before Vulkan \
             is tried first)",
            decision.unfinished
        ));
    }
    *watch() = Some(Watch {
        root: root.to_path_buf(),
        slot,
        seen_ms: last_exit.seen_ms(),
        marked: None,
        pictures: 0,
        done: decision.vulkan_first,
        vulkan_due: decision.vulkan_first,
        closed: false,
    });
    decision.vulkan_first
}

/// Whether Automatic tries Vulkan first from a slot's next start, for Options (`root`: the data
/// folder).
pub(crate) fn fell_back(root: &Path) -> bool {
    VULKAN_AFTER_CRASHES && gl_guard::vulkan_first(root, turu::VERSION)
}

/// Once the GPU is set up: whether the game draws with OpenGL ES under Automatic. Otherwise
/// there's nothing to watch (Vulkan, or OpenGL ES chosen in Options: the user's choice stands).
/// Where Vulkan was due and OpenGL ES draws all the same (Vulkan can't start, or is worse:
/// [`gl_guard::vulkan_is_worse`]), OpenGL ES gets its tries again, so that Options doesn't say
/// Vulkan draws, and is watched as before.
pub(crate) fn started(watched_gl: bool) {
    let root = {
        let mut guard = watch();
        let Some(watch) = guard.as_mut() else {
            return;
        };
        if !watched_gl {
            watch.done = true;
            return;
        }
        if !std::mem::take(&mut watch.vulkan_due) {
            return;
        }
        watch.done = watch.closed;
        watch.root.clone()
    };
    // Waits for the other slots, so not under `WATCH`: `closed` runs on the main thread.
    gl_guard::forget_counts(&root);
}

/// Takes slot `slot`'s mark away when it isn't running under Automatic graphics (explicit
/// OpenGL ES, explicit Vulkan, or a Protocol slot).
pub(crate) fn clear_mark(root: &Path, slot: u32) {
    gl_guard::clear_mark(root, slot);
}

/// The tab was closed (`SlotService.onDestroy`, right before the process ends): not a crash,
/// which Android 10 and older, without exit records, can't tell. The engine may still draw, and
/// doesn't mark the slot again.
pub(crate) fn closed() {
    if let Some(watch) = watch().as_mut() {
        watch.done = true;
        watch.closed = true;
        gl_guard::clear_mark(&watch.root, watch.slot);
    }
}

/// Before each picture the game renders: marks the slot at the first, and again once the start
/// has finished.
pub(crate) fn before_picture() {
    let mut guard = watch();
    let Some(watch) = guard.as_mut().filter(|watch| !watch.done) else {
        return;
    };
    let phase = match watch.marked {
        None => {
            watch.marked = Some(Instant::now());
            Phase::Starting
        }
        Some(since) => {
            watch.pictures += 1;
            if watch.pictures < SURVIVED_PICTURES || since.elapsed() < SURVIVED_AFTER {
                return;
            }
            watch.done = true;
            tracing::info!("OpenGL ES finished starting");
            Phase::Running
        }
    };
    gl_guard::mark(&watch.root, watch.slot, turu::VERSION, phase, watch.seen_ms);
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
