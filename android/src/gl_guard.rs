//! OpenGL ES as a safe default (docs/GL_RENDERER_PROPOSAL.md, "Step 1"): OpenGL ES that stops
//! Turu while it starts drawing falls back to Vulkan, and GL errors reach the debug log
//! ([`report_gl_errors`]).
//!
//! Automatic tries OpenGL ES first (`screen::gpu`). A GL driver that fails to make a device
//! falls through to Vulkan there, but one that crashes later (compiling the shaders, the first
//! draws) took the slot down at every start, with nothing to fall back to. So a start on
//! OpenGL ES is watched: before its first picture it's counted in [`FILE`], and once it has
//! drawn for [`SURVIVED_AFTER`] and [`SURVIVED_PICTURES`] pictures the count goes away. After
//! [`LIMIT`] starts in a row that didn't get that far, Automatic tries Vulkan first, until the
//! user chooses in Options > Application > Graphics (Automatic again tries OpenGL ES again) or
//! a new version of Turu starts (a fix, or a driver update, deserves another try).
//!
//! Counted at the first picture, not at the device: a slot started again without a window (the
//! service after a kill) draws nothing and mustn't count. Two in a row, not one: a swipe away
//! or a kill in the first minute isn't a crash, and two of those in a row are rare. The slots
//! share the file (one GPU, one driver).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use turu_frontend::turu;

/// In the data folder: `<starts that didn't finish> <Turu's version>`.
const FILE: &str = "gl-starts.txt";
/// Starts in a row that didn't finish before Vulkan is tried first.
const LIMIT: u32 = 2;
/// How long a start on OpenGL ES draws before it counts as finished...
const SURVIVED_AFTER: Duration = Duration::from_secs(60);
/// ...and how many pictures at least.
const SURVIVED_PICTURES: u32 = 300;

struct Watch {
    path: PathBuf,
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

/// Starts in a row that didn't finish, for this version of Turu (another version's: none).
fn unfinished(path: &Path) -> u32 {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut words = text.split_whitespace();
    let count = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    if words.next() == Some(turu::VERSION) {
        count
    } else {
        0
    }
}

/// At the slot's start, with Automatic chosen: whether to try Vulkan first, because OpenGL ES
/// didn't finish its last [`LIMIT`] starts (`root`: the data folder).
pub(crate) fn vulkan_first(root: &Path) -> bool {
    let path = root.join(FILE);
    let unfinished = unfinished(&path);
    let vulkan_first = unfinished >= LIMIT;
    let logs = &turu::bot().logs.debug;
    if vulkan_first {
        logs.push(format!(
            "Graphics: OpenGL ES stopped Turu in its last {unfinished} starts on this phone: Vulkan \
             first (Options > Application > Graphics tries OpenGL ES again)"
        ));
    } else if unfinished > 0 {
        logs.push(format!(
            "Graphics: OpenGL ES didn't finish its last start ({unfinished} of {LIMIT} before Vulkan \
             is tried first)"
        ));
    }
    *watch() = Some(Watch {
        path,
        counted: None,
        pictures: 0,
        done: vulkan_first,
        vulkan_first,
    });
    vulkan_first
}

/// Once the GPU is set up: whether the game draws with OpenGL ES under Automatic. Otherwise
/// there's nothing to watch (Vulkan, or OpenGL ES chosen in Options: the user's choice stands).
pub(crate) fn started(watched_gl: bool) {
    if let Some(watch) = watch().as_mut()
        && !watched_gl
    {
        watch.done = true;
    }
}

/// Before each picture the game renders: counts the start at the first, and clears the count
/// once the start has finished.
pub(crate) fn before_picture() {
    let mut guard = watch();
    let Some(watch) = guard.as_mut().filter(|watch| !watch.done) else {
        return;
    };
    match watch.counted {
        None => {
            let count = unfinished(&watch.path) + 1;
            watch.counted = Some((Instant::now(), count));
            if let Err(e) = std::fs::write(&watch.path, format!("{count} {}\n", turu::VERSION)) {
                tracing::warn!("Couldn't write {}: {e}", watch.path.display());
            }
        }
        Some((since, _)) => {
            watch.pictures += 1;
            if watch.pictures >= SURVIVED_PICTURES && since.elapsed() >= SURVIVED_AFTER {
                watch.done = true;
                remove(&watch.path);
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
    remove(&root.join(FILE));
}

fn remove(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("Couldn't remove {}: {e}", path.display());
    }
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
