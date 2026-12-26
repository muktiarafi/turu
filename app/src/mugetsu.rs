//! AQW build (Mugetsu): things the release player does on its own, without a launcher:
//! the window title, remembering that the Vulkan driver crashed on this PC (so the next start
//! uses DirectX 12) and the "running on the built-in graphics" tip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use winit::window::Window;

/// Mugetsu's own version. Keep it equal to `ProductVersion` in desktop/Cargo.toml
/// ([package.metadata.winresource]) and to the GitHub release tag (`v1.1.1`).
pub const VERSION: &str = "3.0.0";

// --- Window title -------------------------------------------------------------------------

static TITLE_NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// "Turu {version}" (Turu: was "Mugetsu"), plus notes such as "DirectX 12".
pub fn window_title() -> String {
    let notes = TITLE_NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let name = format!("{} {}", crate::turu::APP_NAME, crate::turu::VERSION);
    if notes.is_empty() {
        name
    } else {
        format!("{name} – {}", notes.join(" · "))
    }
}

pub fn add_title_note(note: impl Into<String>) {
    TITLE_NOTES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(note.into());
}

/// Mugetsu's own files (markers) live next to Ruffle's settings: %LOCALAPPDATA%\ruffle.
/// Always the default directory, as `mugetsu_args` needs it before the options are parsed.
fn config_dir() -> Option<PathBuf> {
    dirs::config_local_dir().map(|dir| dir.join("ruffle"))
}

/// A file named `name` next to Mugetsu's program exists (`verbose-log`, `no-atlas`).
pub fn exe_flag(name: &str) -> bool {
    // Also `name.txt`: Windows hides extensions, so a "new text document" renamed to `name`
    // is really `name.txt`.
    let found = |dir: &Path| dir.join(name).exists() || dir.join(format!("{name}.txt")).exists();
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    if found(dir) {
        return true;
    }
    // In Mugetsu.app the program is Contents/MacOS/Mugetsu, where nobody would put a file:
    // also look next to the app itself.
    #[cfg(target_os = "macos")]
    if let Some(outside) = dir
        .parent()
        .and_then(Path::parent)
        .filter(|bundle| bundle.extension().and_then(|ext| ext.to_str()) == Some("app"))
        .and_then(Path::parent)
    {
        return found(outside);
    }
    false
}

// --- Vulkan driver crashes ----------------------------------------------------------------
//
// Some graphics drivers crash inside their Vulkan driver while Mugetsu starts (e.g. Intel's
// igvk64.dll on 6th-10th gen laptop graphics), which used to make Mugetsu vanish without a
// word. `windows::install_crash_handler` catches that crash; if it happened in a driver
// while Vulkan was starting, it saves which file crashed, and from then on Mugetsu starts on
// DirectX 12 on this PC. Vulkan is tried again after a graphics driver update (the crashed
// file's path or date changes: drivers live in a new folder per version).

const VULKAN_CRASH_MARKER: &str = "mugetsu-vulkan-crashed.txt";

/// How long after the first frame a crash still counts as "while Vulkan was starting".
const VULKAN_STARTUP_WINDOW: Duration = Duration::from_secs(10);

static VULKAN_STARTING: AtomicBool = AtomicBool::new(false);
/// Mugetsu 2.0.0: the same while DirectX 12 is starting (see `save_dx12_crash`).
static DX12_STARTING: AtomicBool = AtomicBool::new(false);
/// Turu: whether this process is actively drawing with DirectX 12 (set once `open_gpu` picks an
/// adapter), so repeated runtime crashes in a DX12 driver (`TURU-DESKTOP-9`: `igd12um64kbl.dll`)
/// can also fall back to Vulkan, or to OpenGL.
static DX12_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Turu: DirectX 12 is used although it crashed on this PC before, as did Vulkan, because OpenGL
/// could not be started (`open_gpu`): another crash leaves nothing to switch to.
static DX12_LAST_RESORT: AtomicBool = AtomicBool::new(false);
static FIRST_PRESENT: OnceLock<Instant> = OnceLock::new();

/// Called before the graphics API is started (again when another one is tried after it).
pub fn graphics_startup_begin(vulkan_wanted: bool, dx12_wanted: bool) {
    VULKAN_STARTING.store(vulkan_wanted, Ordering::SeqCst);
    DX12_STARTING.store(dx12_wanted, Ordering::SeqCst);
}

/// Called after every presented frame.
pub fn frame_presented() {
    if (VULKAN_STARTING.load(Ordering::Relaxed) || DX12_STARTING.load(Ordering::Relaxed))
        && FIRST_PRESENT.get_or_init(Instant::now).elapsed() > VULKAN_STARTUP_WINDOW
    {
        VULKAN_STARTING.store(false, Ordering::Relaxed);
        DX12_STARTING.store(false, Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub fn vulkan_starting() -> bool {
    VULKAN_STARTING.load(Ordering::SeqCst)
}

#[cfg(windows)]
pub fn dx12_starting() -> bool {
    DX12_STARTING.load(Ordering::SeqCst)
}

/// Turu: remembers the graphics backend this process actually opened, so runtime driver crashes
/// know whether DirectX 12 is active (`dx12_active`).
pub fn set_active_graphics(backend: wgpu::Backend) {
    DX12_ACTIVE.store(backend == wgpu::Backend::Dx12, Ordering::SeqCst);
}

#[cfg(windows)]
pub fn dx12_active() -> bool {
    DX12_ACTIVE.load(Ordering::SeqCst)
}

/// See `DX12_LAST_RESORT`.
#[cfg(windows)]
pub fn dx12_last_resort() -> bool {
    DX12_LAST_RESORT.load(Ordering::SeqCst)
}

/// Mugetsu 2.0.0: opens the GPU with `open`, given the backends to try. DirectX 12 is the
/// default on Windows; where it is there but cannot be started (an old graphics chip or
/// driver), Vulkan is tried before giving up. The window, the shell and the clients all open
/// theirs this way, so they end up on the same backend and can share surfaces.
/// (`RUFFLE_TEST_DX12_FAILS`, testing: DirectX 12 is taken as not startable.)
///
/// `open` is given the backends to try first and the ones not to try at all, both for
/// `gui::select_wgpu_backend`: `crashed` (Mugetsu 3.0.0, see `crashed_graphics`), and on the second
/// attempt the DirectX 12 that just failed. Turu: with Vulkan among the crashed ones that second
/// attempt ends up on OpenGL, where Mugetsu gives up and its window doesn't open. And where OpenGL
/// was chosen because both others crashed (`AutomaticGraphics::BothCrashed`) but can't be started,
/// DirectX 12 is tried after all: it ran until it crashed, and without it Turu wouldn't open.
pub fn open_gpu<T>(
    wanted: wgpu::Backends,
    crashed: wgpu::Backends,
    mut open: impl FnMut(wgpu::Backends, wgpu::Backends) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    DX12_LAST_RESORT.store(false, Ordering::SeqCst);
    let first =
        if wanted == wgpu::Backends::DX12 && std::env::var_os("RUFFLE_TEST_DX12_FAILS").is_some() {
            Err(anyhow::anyhow!("RUFFLE_TEST_DX12_FAILS is set"))
        } else {
            open(wanted, crashed)
        };
    match first {
        Err(error) if wanted == wgpu::Backends::DX12 => {
            let next = if crashed.contains(wgpu::Backends::VULKAN) {
                "OpenGL (Vulkan crashed on this PC before)"
            } else {
                "Vulkan"
            };
            tracing::warn!("DirectX 12 could not be started ({error}); trying {next}");
            open(wgpu::Backends::VULKAN, crashed | wgpu::Backends::DX12)
        }
        Err(error) if wanted == wgpu::Backends::GL && crashed.contains(wgpu::Backends::DX12) => {
            tracing::warn!(
                "OpenGL could not be started ({error}); trying DirectX 12, though it crashed on \
                 this PC before"
            );
            DX12_LAST_RESORT.store(true, Ordering::SeqCst);
            open(
                wgpu::Backends::DX12,
                (crashed | wgpu::Backends::GL) - wgpu::Backends::DX12,
            )
        }
        opened => opened,
    }
}

/// Mugetsu 2.0.0: DirectX 12 was wanted and `backend` draws instead: logged and said in the
/// title (Vulkan runs as well, so nothing is asked). Whether it was.
pub fn note_dx12_fallback(wanted: wgpu::Backends, backend: wgpu::Backend) -> bool {
    if wanted != wgpu::Backends::DX12 || backend == wgpu::Backend::Dx12 {
        return false;
    }
    let name = match backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Gl => "OpenGL, slower",
        other => other.to_str(),
    };
    tracing::warn!("DirectX 12 is not available; using {name}");
    add_title_note(format!("{name}: DirectX 12 not available"));
    true
}

/// When the driver file was last changed (installed), as seconds since 1970.
fn modified_secs(file: &Path) -> Option<u64> {
    let modified = std::fs::metadata(file).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

/// Remembers that the Vulkan driver crashed in `module` (full path of the crashed file).
/// Only Windows has the crash handler that calls this (see `windows::install_crash_handler`).
#[cfg(windows)]
pub fn save_vulkan_crash(module: &Path) {
    // A chosen "Vulkan" would bring the crash straight back on the restart.
    if saved_graphics() == Some(Graphics::Vulkan) {
        save_graphics(None);
    }
    write_crash_marker(VULKAN_CRASH_MARKER, module);
}

/// The record of a graphics API that crashed while starting: the crashed file and when it
/// was installed.
#[cfg(windows)]
fn write_crash_marker(marker: &str, module: &Path) {
    if let Some(dir) = config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join(marker),
            format!(
                "{VERSION}\n{}\n{}\n",
                module.display(),
                modified_secs(module).unwrap_or(0)
            ),
        );
    }
}

// --- DirectX 12 crashes ---------------------------------------------------------------------
//
// Mugetsu 2.0.0: DirectX 12 is the default on Windows (it runs as fast or faster than Vulkan
// and its drivers hold far less memory). The same safety net as for Vulkan, the other way
// round: a crash in the graphics driver or in Direct3D's own files while DirectX 12 is starting
// is remembered, and from then on Turu starts on Vulkan on this PC, until the crashed file
// changes (a driver or Windows update).

const DX12_CRASH_MARKER: &str = "mugetsu-dx12-crashed.txt";
/// Turu: records a runtime DirectX 12 driver crash (after `VULKAN_STARTUP_WINDOW`) so a second
/// crash in the same driver file within [`DX12_RUNTIME_CRASH_WINDOW_SECS`] promotes it to
/// `DX12_CRASH_MARKER` and switches Automatic graphics to Vulkan, or to OpenGL where Vulkan
/// crashed too (TURU-DESKTOP-9).
#[cfg(any(windows, test))]
const DX12_RUNTIME_CRASH_MARKER: &str = "mugetsu-dx12-runtime-crash.txt";
#[cfg(any(windows, test))]
const DX12_RUNTIME_CRASH_WINDOW_SECS: u64 = 24 * 60 * 60;
/// Minimum separation between two runtime crashes so a simultaneous multi-tab GPU TDR/reset
/// counts as one event instead of immediately promoting.
#[cfg(any(windows, test))]
const DX12_RUNTIME_CRASH_MIN_GAP_SECS: u64 = 5;

/// Remembers that DirectX 12 crashed in `module` (full path of the crashed file) while
/// starting. Only Windows has the crash handler that calls this.
#[cfg(windows)]
pub fn save_dx12_crash(module: &Path) {
    // A chosen "DirectX 12" would bring the crash straight back on the restart.
    if saved_graphics() == Some(Graphics::Dx12) {
        save_graphics(None);
    }
    write_crash_marker(DX12_CRASH_MARKER, module);
}

/// Turu: records a runtime crash in a DirectX 12 driver `module` (after the startup window).
/// Returns `true` on the second crash in the same driver file (matching path and mtime) within
/// 24 hours, promoting it to `DX12_CRASH_MARKER` so Turu switches to Vulkan (OpenGL where that
/// crashed too) until the driver updates.
#[cfg(windows)]
pub fn record_dx12_runtime_crash(module: &Path) -> bool {
    let Some(dir) = config_dir() else {
        return false;
    };
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if record_dx12_runtime_crash_in(&dir, module, now_secs) {
        save_dx12_crash(module);
        true
    } else {
        false
    }
}

#[cfg(any(windows, test))]
fn record_dx12_runtime_crash_in(dir: &Path, module: &Path, now_secs: u64) -> bool {
    if now_secs == 0 {
        return false;
    }
    let Some(modified) = modified_secs(module) else {
        return false;
    };
    let marker = dir.join(DX12_RUNTIME_CRASH_MARKER);
    let prev = std::fs::read_to_string(&marker).ok().and_then(|text| {
        let mut lines = text.lines();
        let prev_module = PathBuf::from(lines.next()?);
        let prev_modified = lines.next()?.parse::<u64>().ok()?;
        let prev_at = lines.next()?.parse::<u64>().ok()?;
        Some((prev_module, prev_modified, prev_at))
    });
    if let Some((prev_module, prev_modified, prev_at)) = prev
        && prev_module == module
        && prev_modified == modified
        && now_secs >= prev_at
    {
        let elapsed = now_secs - prev_at;
        if elapsed < DX12_RUNTIME_CRASH_MIN_GAP_SECS {
            // Simultaneous crash across shell/tabs from the same GPU reset: keep the first
            // record without promoting yet.
            return false;
        }
        if elapsed <= DX12_RUNTIME_CRASH_WINDOW_SECS {
            let _ = std::fs::remove_file(&marker);
            return true;
        }
    }
    let _ = std::fs::create_dir_all(dir);
    let contents = format!("{}\n{modified}\n{now_secs}\n", module.display());
    let tmp = dir.join(format!(
        "{DX12_RUNTIME_CRASH_MARKER}.{}.tmp",
        std::process::id()
    ));
    if std::fs::write(&tmp, &contents).is_ok() && std::fs::rename(&tmp, &marker).is_ok() {
        return false;
    }
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::write(&marker, contents);
    false
}

/// Turu: PCI vendor IDs for DirectX 12 user-mode driver DLL matching (`select_dx12_driver_module`).
#[cfg(any(windows, test))]
const VENDOR_INTEL: u32 = 0x8086;
#[cfg(any(windows, test))]
const VENDOR_NVIDIA: u32 = 0x10de;
#[cfg(any(windows, test))]
const VENDOR_AMD: u32 = 0x1002;
#[cfg(any(windows, test))]
const VENDOR_QUALCOMM_PCI: u32 = 0x5143;
#[cfg(any(windows, test))]
const VENDOR_QUALCOMM_ACPI: u32 = 0x4d4f_4351;

#[cfg(any(windows, test))]
fn normalize_vendor(vendor: u32) -> u32 {
    if vendor == VENDOR_QUALCOMM_ACPI {
        VENDOR_QUALCOMM_PCI
    } else {
        vendor
    }
}

#[cfg(any(windows, test))]
fn dx12_umd_vendor(file_lower: &str) -> Option<u32> {
    if !file_lower.ends_with(".dll") {
        return None;
    }
    if file_lower.starts_with("igd12") {
        Some(VENDOR_INTEL)
    } else if file_lower.starts_with("nvwgf2um") {
        Some(VENDOR_NVIDIA)
    } else if file_lower.starts_with("amdxc") || file_lower.starts_with("atidxx") {
        Some(VENDOR_AMD)
    } else if file_lower.starts_with("qcdx12") {
        Some(VENDOR_QUALCOMM_PCI)
    } else {
        None
    }
}

/// Turu: picks the loaded DirectX 12 user-mode driver DLL from `loaded`, preferring the UMD that
/// matches `vendor` on dual-GPU systems and ignoring unrelated `DriverStore` DLLs and Vulkan ICDs.
/// Honors `RUFFLE_TEST_DRIVER_FILE` when set.
#[cfg(any(windows, test))]
pub fn select_dx12_driver_module<'a>(
    loaded: impl IntoIterator<Item = &'a Path>,
    vendor: Option<u32>,
) -> Option<&'a Path> {
    let test_file = std::env::var("RUFFLE_TEST_DRIVER_FILE")
        .ok()
        .filter(|s| !s.is_empty());
    select_dx12_driver_module_with_override(loaded, vendor, test_file.as_deref())
}

#[cfg(any(windows, test))]
fn select_dx12_driver_module_with_override<'a>(
    loaded: impl IntoIterator<Item = &'a Path>,
    vendor: Option<u32>,
    test_driver_file: Option<&str>,
) -> Option<&'a Path> {
    let wanted_vendor = vendor.map(normalize_vendor);
    let mut vendor_match: Option<&'a Path> = None;
    let mut fallback: Option<&'a Path> = None;
    for path in loaded {
        let s = path.to_string_lossy();
        let file = s.rsplit(['\\', '/']).next().unwrap_or_default();
        if test_driver_file.is_some_and(|test| test.eq_ignore_ascii_case(file)) {
            return Some(path);
        }
        let file_lower = file.to_ascii_lowercase();
        let Some(umd_vendor) = dx12_umd_vendor(&file_lower) else {
            continue;
        };
        if wanted_vendor == Some(umd_vendor) {
            if test_driver_file.is_none() {
                return Some(path);
            }
            if vendor_match.is_none() {
                vendor_match = Some(path);
            }
        } else if fallback.is_none() {
            fallback = Some(path);
        }
    }
    vendor_match.or(fallback)
}

/// The file DirectX 12 crashed in on this PC while starting, if that still applies (see
/// `vulkan_crashed_before`).
pub fn dx12_crashed_before() -> Option<PathBuf> {
    crash_marker(DX12_CRASH_MARKER)
}

/// Why Automatic graphics chose what it did (`automatic_graphics`), for the log and the title.
#[derive(Debug, Clone, PartialEq)]
pub enum AutomaticGraphics {
    /// OpenGL: both the Vulkan driver and DirectX 12 crashed on this PC before.
    BothCrashed { vulkan: PathBuf, dx12: PathBuf },
    /// DirectX 12: the Vulkan driver crashed while starting before (the crashed file).
    VulkanCrashed(PathBuf),
    /// Vulkan: DirectX 12 crashed before (the crashed file).
    Dx12Crashed(PathBuf),
    /// DirectX 12 on Intel or Qualcomm graphics (the chip's name).
    Intel(String),
    /// The system's default: DirectX 12 on Windows, Vulkan elsewhere.
    Default,
}

impl AutomaticGraphics {
    /// The `--graphics` value.
    pub fn arg(&self) -> &'static str {
        match self {
            Self::BothCrashed { .. } => "gl",
            Self::VulkanCrashed(_) | Self::Intel(_) => "dx12",
            Self::Dx12Crashed(_) => "vulkan",
            Self::Default if cfg!(windows) => "dx12",
            Self::Default => "vulkan",
        }
    }

    /// Mugetsu 3.0.0: the graphics APIs that crashed while starting on this PC and are not to be
    /// tried again, not even when the chosen one isn't there: looking for a graphics chip already
    /// runs the driver. (Turu: DirectX 12 is, where both crashed and OpenGL can't be started; see
    /// `open_gpu`.)
    fn crashed(&self) -> wgpu::Backends {
        match self {
            Self::BothCrashed { .. } => wgpu::Backends::VULKAN | wgpu::Backends::DX12,
            Self::VulkanCrashed(_) => wgpu::Backends::VULKAN,
            Self::Dx12Crashed(_) => wgpu::Backends::DX12,
            Self::Intel(_) | Self::Default => wgpu::Backends::empty(),
        }
    }
}

/// See `crashed_graphics`.
static CRASHED_GRAPHICS: OnceLock<wgpu::Backends> = OnceLock::new();

/// Remembers what Automatic graphics chose around, for `crashed_graphics`.
pub fn set_automatic_graphics(chosen: &AutomaticGraphics) {
    let _ = CRASHED_GRAPHICS.set(chosen.crashed());
}

/// The graphics APIs this process must not even look at (`AutomaticGraphics::crashed`). None with
/// an API chosen by hand: that one is tried as asked, and the others as they come.
pub fn crashed_graphics() -> wgpu::Backends {
    CRASHED_GRAPHICS.get().copied().unwrap_or(wgpu::Backends::empty())
}

/// Mugetsu 2.0.0: the graphics API with no choice saved, on Windows and Linux. DirectX 12 is
/// the default on Windows (as fast or faster than Vulkan in the game, with far less memory held
/// by the graphics driver); Vulkan on Linux, and on Windows where DirectX 12 crashed (at start
/// or repeatedly at runtime). Where both crashed (`BothCrashed`) it is OpenGL, as in Mugetsu 3.0.0:
/// slower, but it doesn't use the parts of the driver that crashed (Turu stayed on DirectX 12
/// there, and one PC's tabs kept losing it: TURU-DESKTOP-6, TURU-DESKTOP-9). The log and the
/// window's title say so, as a driver update brings the faster ones back. A
/// DirectX 12 crash wins over the Intel rule (a crashing DirectX 12 is no use there either).
/// `intel` (`intel_graphics`) is asked last, as it queries DXGI; the Intel rule stays for what
/// it logs.
pub fn automatic_graphics(
    vulkan_crashed: Option<PathBuf>,
    dx12_crashed: Option<PathBuf>,
    intel: impl FnOnce() -> Option<String>,
) -> AutomaticGraphics {
    match (vulkan_crashed, dx12_crashed) {
        (Some(vulkan), Some(dx12)) => AutomaticGraphics::BothCrashed { vulkan, dx12 },
        (Some(module), None) => AutomaticGraphics::VulkanCrashed(module),
        (None, Some(module)) => AutomaticGraphics::Dx12Crashed(module),
        (None, None) => {
            if let Some(name) = intel() {
                AutomaticGraphics::Intel(name)
            } else {
                AutomaticGraphics::Default
            }
        }
    }
}

/// Turu: whether a Windows DirectX 12 driver crash happened during startup or mid-session.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dx12CrashStage {
    Startup,
    Runtime,
}

/// Extracts the file name from a Windows or Unix path (splitting on both `\` and `/` so Windows
/// paths format cleanly in host unit tests on macOS and Linux too).
#[cfg(any(windows, test))]
fn module_file_name(path: &Path) -> String {
    let text = path.to_string_lossy();
    let name = text.rsplit(['\\', '/']).next().unwrap_or_default();
    if name.is_empty() {
        text.into_owned()
    } else {
        name.to_owned()
    }
}

/// Turu: message shown when the Vulkan driver crashes during startup on Windows. When DirectX 12
/// has already crashed on this PC (`TURU-DESKTOP-1` after `TURU-DESKTOP-9` / `TURU-DESKTOP-6`),
/// tells the user that both crash, that OpenGL is used from now on, and to update their graphics
/// driver, instead of promising DirectX 12 runs just as well.
#[cfg(any(windows, test))]
pub fn vulkan_startup_crash_message(file_name: &str, dx12_crashed: Option<&Path>) -> String {
    if let Some(dx12_module) = dx12_crashed {
        let dx12_name = module_file_name(dx12_module);
        format!(
            "The graphics driver crashed while Turu was starting Vulkan (in {file_name}), \
            and DirectX 12 has also crashed on this PC (in {dx12_name}).\n\n\
            {USE_OPENGL_MESSAGE}"
        )
    } else {
        format!(
            "The graphics driver crashed while Turu was starting Vulkan (in {file_name}).\n\n\
            Turu will use DirectX 12 on this PC instead, which runs about as well. On \
            a laptop's built-in graphics, set Quality to Low in AQW's options if the game \
            runs slowly. Turu tries Vulkan again by itself after you update your \
            graphics driver.\n\n\
            Click OK to start Turu again."
        )
    }
}

/// Turu: how the messages end where DirectX 12 and Vulkan both crashed on this PC
/// (`AutomaticGraphics::BothCrashed`).
#[cfg(any(windows, test))]
const USE_OPENGL_MESSAGE: &str = "Turu will use OpenGL on this PC instead, which is slower. \
    Please update your graphics driver (and Windows): Turu tries DirectX 12 and Vulkan again by \
    itself after that.\n\n\
    Click OK to start Turu again.";

/// Turu: message shown when DirectX 12 crashes in the graphics driver on Windows and Vulkan has
/// already crashed on this PC, so that OpenGL is what is left; or nothing, where that could not be
/// started (`last_resort`, `DX12_LAST_RESORT`).
#[cfg(any(windows, test))]
pub fn both_graphics_crashed_message(
    code: u32,
    file_name: &str,
    vulkan_crashed: &Path,
    where_saved: &str,
    stage: Dx12CrashStage,
    last_resort: bool,
) -> String {
    let vulkan_name = module_file_name(vulkan_crashed);
    let summary = match stage {
        Dx12CrashStage::Startup => format!(
            "The graphics driver crashed while Turu was starting DirectX 12 \
            (error 0x{code:08X} in {file_name}), and Vulkan has also crashed on this PC \
            (in {vulkan_name})."
        ),
        Dx12CrashStage::Runtime => format!(
            "The graphics driver crashed repeatedly while using DirectX 12 \
            (error 0x{code:08X} in {file_name}), and Vulkan has also crashed on this PC \
            (in {vulkan_name})."
        ),
    };
    let next = if last_resort {
        "OpenGL could not be started on this PC either, so Turu has nothing else to draw with. \
        Please update your graphics driver (and Windows)."
    } else {
        USE_OPENGL_MESSAGE
    };
    format!(
        "{summary}\n\n\
        Details were saved to {where_saved} (the log is replaced the next time Turu \
        starts).\n\n\
        {next}"
    )
}

/// The graphics API the player picked in the title-bar menu (`windows::add_graphics_menu`),
/// saved in this file as "vulkan" or "dx12"; no file means automatic. On macOS the file holds
/// "metal" (the only backend the AQW build offers there).
const GRAPHICS_CHOICE_FILE: &str = "mugetsu-graphics.txt";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Graphics {
    #[cfg(not(target_os = "macos"))]
    Vulkan,
    #[cfg(not(target_os = "macos"))]
    Dx12,
    #[cfg(target_os = "linux")]
    Gl,
    #[cfg(target_os = "macos")]
    Metal,
}

impl Graphics {
    /// Every choice this system offers.
    pub const ALL: &[Graphics] = &[
        #[cfg(not(target_os = "macos"))]
        Graphics::Vulkan,
        #[cfg(not(target_os = "macos"))]
        Graphics::Dx12,
        #[cfg(target_os = "linux")]
        Graphics::Gl,
        #[cfg(target_os = "macos")]
        Graphics::Metal,
    ];

    /// The choice `arg` names (`Graphics::arg`).
    pub fn from_arg(arg: &str) -> Option<Graphics> {
        Graphics::ALL
            .iter()
            .copied()
            .find(|graphics| graphics.arg() == arg)
    }

    pub fn arg(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "macos"))]
            Graphics::Vulkan => "vulkan",
            #[cfg(not(target_os = "macos"))]
            Graphics::Dx12 => "dx12",
            #[cfg(target_os = "linux")]
            Graphics::Gl => "gl",
            #[cfg(target_os = "macos")]
            Graphics::Metal => "metal",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "macos"))]
            Graphics::Vulkan => "Vulkan",
            #[cfg(not(target_os = "macos"))]
            Graphics::Dx12 => "DirectX 12",
            #[cfg(target_os = "linux")]
            Graphics::Gl => "OpenGL",
            #[cfg(target_os = "macos")]
            Graphics::Metal => "Metal",
        }
    }
}

/// Whether Mugetsu runs with its own AQW settings (no movie given on the command line), where
/// its graphics choice applies (see `main::mugetsu_args`).
static PLAYS_AQW: AtomicBool = AtomicBool::new(false);

pub fn set_plays_aqw() {
    PLAYS_AQW.store(true, Ordering::Relaxed);
}

pub fn plays_aqw() -> bool {
    PLAYS_AQW.load(Ordering::Relaxed)
}

pub fn saved_graphics() -> Option<Graphics> {
    let text = std::fs::read_to_string(config_dir()?.join(GRAPHICS_CHOICE_FILE)).ok()?;
    Graphics::from_arg(text.trim())
}

/// Only Windows and Linux have a graphics choice in the title-bar menu; macOS always uses Metal.
#[cfg(any(windows, target_os = "linux"))]
pub fn save_graphics(choice: Option<Graphics>) {
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(GRAPHICS_CHOICE_FILE);
    match choice {
        Some(graphics) => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, format!("{}\n", graphics.arg()));
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Frame interpolation (title-bar menu, off by default; see `ruffle_core::frame_interpolation`):
/// this file exists while it's on.
const INTERPOLATION_FILE: &str = "mugetsu-interpolation.txt";

pub fn saved_interpolation() -> bool {
    config_dir().is_some_and(|dir| dir.join(INTERPOLATION_FILE).exists())
}

pub fn save_interpolation(on: bool) {
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(INTERPOLATION_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, "on\n");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// A choice in Mugetsu's settings, in the game's right-click menu (and Options > Application).
/// (Turu: Mugetsu 2.0.0's, less its update reminders, its restart questions and the render
/// thread's restart: Turu has its own updater and asks about a graphics restart itself.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Interpolation(bool),
    Graphics(Option<Graphics>),
    ShowFps(bool),
    /// Uncapped frame pacing (see `uncapped`).
    Uncapped(bool),
    FpsLimit(FpsLimit),
    /// Performance mode (see `Performance`).
    Performance(Performance),
    /// The memory limit in MB, 0 for none (see `memory_limit_mb`).
    MemoryLimit(u32),
    /// Everything that can be freed is freed now (see `app::free_memory`).
    FreeMemory,
}

/// The settings as they are now, for the menu.
#[derive(Clone, Copy, Debug)]
pub struct MenuSettings {
    pub interpolation: bool,
    pub graphics: Option<Graphics>,
    /// Whether the graphics choice applies (Windows and Linux, playing AQW).
    pub graphics_choice: bool,
    pub show_fps: bool,
    pub uncapped: bool,
    pub fps_limit: FpsLimit,
    pub performance: Performance,
    pub memory_limit_mb: u32,
}

impl MenuSettings {
    pub fn now() -> Self {
        Self {
            interpolation: ruffle_core::frame_interpolation::enabled(),
            graphics: saved_graphics(),
            graphics_choice: (cfg!(windows) || cfg!(target_os = "linux")) && plays_aqw(),
            show_fps: show_fps(),
            uncapped: uncapped(),
            fps_limit: fps_limit(),
            performance: performance(),
            memory_limit_mb: memory_limit_mb(),
        }
    }
}

// --- Memory limit -------------------------------------------------------------------------
//
// Mugetsu keeps things it may need again: the shapes of rooms and players seen in the last
// minutes, spare textures, and memory its allocator holds for the next request. On a PC with
// little RAM a player may want less of that than Mugetsu would keep by itself. With a limit
// set (the menu's "Memory limit"), `app::memory_watch` frees all of it whenever the process's
// committed memory is over the limit. It is a target, not a cap: what is on screen and the
// game's own data stay, and what was freed is made again when it is needed, which can show as
// a short stutter. Off by default.

/// Holds the limit in MB while one is set; no file means none.
const MEMORY_LIMIT_FILE: &str = "mugetsu-memory-limit.txt";

static MEMORY_LIMIT_MB: AtomicU32 = AtomicU32::new(0);

/// Reads the saved limit. (`RUFFLE_TEST_MEMORY_LIMIT_MB=<n>`, testing: instead of it.)
pub fn load_memory_limit() {
    let saved = std::env::var("RUFFLE_TEST_MEMORY_LIMIT_MB")
        .ok()
        .or_else(|| {
            config_dir().and_then(|dir| std::fs::read_to_string(dir.join(MEMORY_LIMIT_FILE)).ok())
        });
    let mb = saved
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0);
    MEMORY_LIMIT_MB.store(mb, Ordering::Relaxed);
}

/// The memory limit in MB; 0 when there is none.
pub fn memory_limit_mb() -> u32 {
    MEMORY_LIMIT_MB.load(Ordering::Relaxed)
}

pub fn set_memory_limit_mb(mb: u32) {
    MEMORY_LIMIT_MB.store(mb, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(MEMORY_LIMIT_FILE);
    if mb == 0 {
        let _ = std::fs::remove_file(path);
    } else {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, mb.to_string());
    }
}

/// The process's memory in MB: its working set (the RAM it holds right now; Task Manager's
/// "Memory" column is this without the pages shared with other processes) and its committed
/// memory (everything the system has promised it, which on Windows includes the backing of
/// its graphics memory: 2,500 MB against a working set of 1,100 in a town on DirectX 12).
///
/// The memory limit counted the committed memory at first (freeing moves it by 250-900 MB
/// and the working set by about 100, measured 2026-11-15). The user's decision of
/// 2026-11-16: it counts what Task Manager shows (`task_manager_mb`), so that the limit, the
/// menu's "Now:" line and the number people look at are the same one, with presets of 1, 2
/// and 3 GB. What brings that figure down in a long session is the freeing of unused movie
/// libraries (core's `Library::sweep_movie_libraries`), not this limit's own freeing.
pub fn process_memory_mb() -> (u64, u64) {
    let mut working_set = 0usize;
    let mut commit = 0usize;
    let mut zero = [0usize; 6];
    // SAFETY: plain out-pointers.
    unsafe {
        let [a, b, c, e, f, g] = &mut zero;
        libmimalloc_sys::mi_process_info(a, b, c, &mut working_set, e, &mut commit, f, g);
    }
    ((working_set as u64) >> 20, (commit as u64) >> 20)
}

/// The figure Task Manager's "Memory" column shows for the process, in MB: on Windows its
/// private working set (the RAM it holds that no other process shares), from the system; where
/// that cannot be read (Windows before 10 22H2, other systems) the whole working set, which
/// is a little more.
pub fn task_manager_mb() -> u64 {
    #[cfg(windows)]
    {
        // `PROCESS_MEMORY_COUNTERS_EX2` (psapi.h): the last two fields are what EX2 adds.
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
            private_usage: usize,
            private_working_set_size: usize,
            shared_commit_usage: u64,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: *mut std::ffi::c_void,
                counters: *mut Counters,
                cb: u32,
            ) -> i32;
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
        }
        let mut counters = Counters {
            cb: size_of::<Counters>() as u32,
            ..Default::default()
        };
        // SAFETY: `counters` is a valid, writable structure of the size given; the handle is
        // the pseudo-handle of this process.
        let read = unsafe {
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) != 0
        };
        if read && counters.private_working_set_size > 0 {
            return (counters.private_working_set_size as u64) >> 20;
        }
    }
    process_memory_mb().0
}

/// What the memory limit is compared with right now, in MB, for the menu (which is drawn up
/// to a thousand times a second: read once a second at the most).
pub fn memory_now_mb() -> u64 {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, mb)) if at.elapsed() < std::time::Duration::from_secs(1) => mb,
        _ => {
            let mb = task_manager_mb();
            *last = Some((std::time::Instant::now(), mb));
            mb
        }
    }
}

// --- Performance mode ---------------------------------------------------------------------
//
// A weak graphics chip (a laptop's built-in one) spends its time filling pixels: the game is
// drawn with hundreds of blended layers over each other. In Performance mode the game is
// drawn at a share of the window's width and height and that picture is stretched over the
// window (the movie's picture is a texture drawn onto the window anyway, see `gui::movie`):
// at 70 % of each side the chip fills half the pixels, which was worth about 40 % more
// pictures a second on built-in graphics. The picture gets softer, the game's own text
// included; Mugetsu's menu and FPS counter stay sharp. Off by default: a graphics card that
// is not the limit gains nothing from it.

/// How much of the window's resolution the game is drawn at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Performance {
    #[default]
    Off,
    Balanced,
    Fast,
}

impl Performance {
    /// The share of the window's width and height the game is drawn at.
    pub fn scale(self) -> f64 {
        match self {
            Performance::Off => 1.0,
            Performance::Balanced => 0.85,
            Performance::Fast => 0.7,
        }
    }

    fn from_saved(text: &str) -> Self {
        match text.trim() {
            "balanced" => Performance::Balanced,
            "fast" => Performance::Fast,
            _ => Performance::Off,
        }
    }

    pub fn from_index(index: u8) -> Self {
        match index {
            1 => Performance::Balanced,
            2 => Performance::Fast,
            _ => Performance::Off,
        }
    }
}

/// Holds "balanced" or "fast" while Performance mode is on; no file means off.
const PERFORMANCE_FILE: &str = "mugetsu-performance.txt";

static PERFORMANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Reads the saved choice. (`RUFFLE_TEST_PERFORMANCE=balanced|fast`, testing: instead of it.)
pub fn load_performance() {
    let saved = std::env::var("RUFFLE_TEST_PERFORMANCE").ok().or_else(|| {
        config_dir().and_then(|dir| std::fs::read_to_string(dir.join(PERFORMANCE_FILE)).ok())
    });
    let level = saved
        .as_deref()
        .map_or(Performance::Off, Performance::from_saved);
    PERFORMANCE.store(level as u8, Ordering::Relaxed);
}

pub fn performance() -> Performance {
    Performance::from_index(PERFORMANCE.load(Ordering::Relaxed))
}

pub fn set_performance(level: Performance) {
    PERFORMANCE.store(level as u8, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(PERFORMANCE_FILE);
    let text = match level {
        Performance::Off => {
            let _ = std::fs::remove_file(path);
            return;
        }
        Performance::Balanced => "balanced\n",
        Performance::Fast => "fast\n",
    };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(path, text);
}

/// The share of the window's width and height the game is drawn at (1 without Performance
/// mode).
pub fn render_scale() -> f64 {
    performance().scale()
}

/// A length of the window in the pixels the game is drawn at: the same without Performance
/// mode; never 0 for a length that is not.
pub fn drawn_len(len: u32) -> u32 {
    let scale = render_scale();
    if scale == 1.0 || len == 0 {
        len
    } else {
        ((f64::from(len) * scale).round() as u32).max(1)
    }
}

/// The FPS counter (Mugetsu's settings; off by default): this file exists while it's on.
const SHOW_FPS_FILE: &str = "mugetsu-show-fps.txt";

static SHOW_FPS: AtomicBool = AtomicBool::new(false);

/// Frames shown per second, for the counter (see `app::MainWindow::count_fps`), as f32 bits.
pub static SHOWN_FPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn load_show_fps() {
    let on = config_dir().is_some_and(|dir| dir.join(SHOW_FPS_FILE).exists());
    SHOW_FPS.store(on, Ordering::Relaxed);
}

pub fn show_fps() -> bool {
    SHOW_FPS.load(Ordering::Relaxed)
}

pub fn set_show_fps(on: bool) {
    SHOW_FPS.store(on, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(SHOW_FPS_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, "on\n");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Frame pacing (Mugetsu's settings). Normally pictures are sent in step with the monitor's
/// refreshes (v-sync): a new one on every refresh, or every second, third, ..., and the last
/// one again in between. "Uncapped" sends each new picture once, as soon as it is ready,
/// without waiting for a refresh: for monitors with a variable refresh rate (G-Sync,
/// FreeSync), which show every picture for as long as it took, at any rate. On a monitor
/// with a fixed rate that tears. Only with frame interpolation: without it there is one
/// picture per game frame either way. This file exists while it's on.
const UNCAPPED_FILE: &str = "mugetsu-uncapped.txt";

/// The most pictures a second while uncapped, if one was picked (the file holds `screen` or
/// a number).
const FPS_LIMIT_FILE: &str = "mugetsu-fps-limit.txt";

static UNCAPPED: AtomicBool = AtomicBool::new(false);

/// 0: no limit; 1: the screen's rate; else that many pictures a second.
static FPS_LIMIT: AtomicU32 = AtomicU32::new(0);

/// See `FPS_LIMIT_FILE`. `Screen`: a little under the monitor's refresh rate, where a
/// variable-refresh monitor still follows (at its top rate and above it stops, and tears).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsLimit {
    Off,
    Screen,
    Fixed(u32),
}

impl FpsLimit {
    fn parse(text: &str) -> Self {
        match text.trim() {
            "screen" => FpsLimit::Screen,
            number => number
                .parse::<u32>()
                .ok()
                .filter(|fps| (30..=1000).contains(fps))
                .map_or(FpsLimit::Off, FpsLimit::Fixed),
        }
    }

    fn bits(self) -> u32 {
        match self {
            FpsLimit::Off => 0,
            FpsLimit::Screen => 1,
            FpsLimit::Fixed(fps) => fps,
        }
    }
}

/// Reads the saved pacing. `RUFFLE_TEST_UNCAPPED=1` and `RUFFLE_TEST_FPS_LIMIT=screen|N`
/// set it for one run (testing).
pub fn load_pacing() {
    let dir = config_dir();
    let test = std::env::var_os("RUFFLE_TEST_UNCAPPED").is_some();
    let on = test
        || dir
            .as_ref()
            .is_some_and(|dir| dir.join(UNCAPPED_FILE).exists());
    UNCAPPED.store(on, Ordering::Relaxed);
    let limit = std::env::var("RUFFLE_TEST_FPS_LIMIT")
        .ok()
        .or_else(|| dir.and_then(|dir| std::fs::read_to_string(dir.join(FPS_LIMIT_FILE)).ok()))
        .map_or(FpsLimit::Off, |text| FpsLimit::parse(&text));
    FPS_LIMIT.store(limit.bits(), Ordering::Relaxed);
    if on {
        tracing::info!("Frame pacing: uncapped (FPS limit: {limit:?})");
    }
}

/// Whether "uncapped" is picked in the settings.
pub fn uncapped() -> bool {
    UNCAPPED.load(Ordering::Relaxed)
}

/// Whether pictures are sent uncapped right now: picked, and frame interpolation is on.
pub fn uncapped_now() -> bool {
    uncapped() && ruffle_core::frame_interpolation::enabled()
}

pub fn set_uncapped(on: bool) {
    UNCAPPED.store(on, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(UNCAPPED_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, "on\n");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn fps_limit() -> FpsLimit {
    match FPS_LIMIT.load(Ordering::Relaxed) {
        0 => FpsLimit::Off,
        1 => FpsLimit::Screen,
        fps => FpsLimit::Fixed(fps),
    }
}

pub fn set_fps_limit(limit: FpsLimit) {
    FPS_LIMIT.store(limit.bits(), Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(FPS_LIMIT_FILE);
    match limit {
        FpsLimit::Off => {
            let _ = std::fs::remove_file(path);
        }
        FpsLimit::Screen => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, "screen\n");
        }
        FpsLimit::Fixed(fps) => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, format!("{fps}\n"));
        }
    }
}

/// Where the log is written (set at start), for "Open log folder".
static LOG_FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_log_folder(path: PathBuf) {
    let _ = LOG_FOLDER.set(path);
}

/// Opens the folder holding ruffle.log in the file manager.
pub fn open_log_folder() {
    if let Some(folder) = LOG_FOLDER.get() {
        open_folder(folder);
    }
}

/// Opens a folder in the file manager.
pub fn open_folder(folder: &std::path::Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("explorer")
        .arg(folder)
        .spawn()
        .map(|_| ());
    #[cfg(not(windows))]
    let result = webbrowser::open(&folder.to_string_lossy());
    if let Err(e) = result {
        tracing::warn!("Couldn't open the folder {folder:?}: {e}");
    }
}

/// The file the Vulkan driver crashed in on this PC, if that still applies: the same driver
/// file (a driver update installs to a new folder, or at least replaces the file). A stale
/// record is deleted. Not retried for a new Mugetsu version: the crashes seen so far (Intel
/// UHD 620, also with the newest driver and in stock Ruffle) are driver bugs Mugetsu can't fix.
pub fn vulkan_crashed_before() -> Option<PathBuf> {
    crash_marker(VULKAN_CRASH_MARKER)
}

/// The crashed file a crash record names, if the record still applies; a stale record is
/// deleted.
fn crash_marker(marker: &str) -> Option<PathBuf> {
    let marker = config_dir()?.join(marker);
    let text = std::fs::read_to_string(&marker).ok()?;
    let mut lines = text.lines();
    let _version = lines.next()?;
    let module = PathBuf::from(lines.next()?);
    let modified = lines.next().and_then(|secs| secs.parse::<u64>().ok());
    if modified.is_some() && modified_secs(&module) == modified {
        Some(module)
    } else {
        let _ = std::fs::remove_file(&marker);
        None
    }
}

// --- Intel graphics -----------------------------------------------------------------------

/// The name of the graphics chip Mugetsu will draw with (the one Windows lists first for
/// high performance, or for low power with `--power low`), if it is Intel's. Intel's Vulkan
/// driver crashed in different ways on several of its chips (UHD 620 when creating the
/// device, Iris Xe with "out of memory" and a lost device while the first room loaded), while
/// its DirectX 12 driver ran fine, and since Mugetsu 1.1 DirectX 12 runs about as well as
/// Vulkan, so Intel graphics default to DirectX 12 (see `mugetsu_args`). Asks DXGI only; no
/// Vulkan or DirectX device is created.
///
/// Also Qualcomm graphics (Snapdragon laptops on Windows on ARM): a player's Adreno showed only
/// a black window with Vulkan and works with DirectX 12 (2026-10, IdeaPad 5 2-in-1).
pub fn intel_graphics(low_power: bool) -> Option<String> {
    let (vendor, name) = preferred_adapter(low_power)?;
    // Intel; Qualcomm reports its PCI id 0x5143 or "QCOM" (0x4D4F4351).
    matches!(vendor, 0x8086 | 0x5143 | 0x4D4F_4351).then_some(name)
}

/// The PCI vendor id and name of the graphics chip Windows lists first for high performance
/// (or low power), skipping software adapters.
#[cfg(windows)]
fn preferred_adapter(low_power: bool) -> Option<(u32, String)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory6,
    };
    let preference = if low_power {
        DXGI_GPU_PREFERENCE_MINIMUM_POWER
    } else {
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
    };
    // SAFETY: plain DXGI queries; every returned interface is reference counted.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1().ok()?;
        for index in 0.. {
            let adapter: IDXGIAdapter1 =
                factory.EnumAdapterByGpuPreference(index, preference).ok()?;
            let desc = adapter.GetDesc1().ok()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string();
            return Some((desc.VendorId, name));
        }
        None
    }
}

#[cfg(not(windows))]
fn preferred_adapter(_low_power: bool) -> Option<(u32, String)> {
    None
}

// --- Drawing speed-up switches -----------------------------------------------------------
//
// On a Snapdragon laptop (Adreno X1-45, DirectX 12) parts of maps went missing (Yulgar's carpet
// and curtains, stars in the void maps) and lines of quest text flickered away, while the same
// maps drew fine on other graphics. Mugetsu's own drawing speed-ups are the likely cause, so
// each can be turned off with a file next to the exe, to find out which (not yet confirmed on
// Adreno, so nothing is turned off automatically).

/// Called first thing in `main` (before any other thread exists): Mugetsu's speed-ups
/// (`platform::DEFAULT_ON`) are turned on, as Mugetsu's player does when AQW is played.
/// `no-lean-scripts`, `no-lean-frames`, `no-lean-render`, `no-page-blends`, `no-shape-uploads`,
/// `no-pick-bounds`, `no-sharp-snapshots`, `no-early-scripts`, `no-cache-reduction`,
/// `no-lazy-shapes`, `no-snapshot-filters`, `no-shared-shapes`, `no-pass-merge`, `no-piles` and `slow-multiply` files next to the exe turn single ones off (`no-atlas`,
/// `no-glow-batch` and `no-cache-steps` are checked while running). A `safe-drawing` file turns
/// them all off (`platform::SAFE_DRAWING`), as in Mugetsu; a speed-up's own file (`lean-render`)
/// brings that one back. Every process reads the files, the shell's clients too.
pub fn apply_drawing_switches() {
    let set_to = |var: &str, value: &str| {
        // SAFETY: called first thing in `main`, before any other thread exists.
        unsafe { std::env::set_var(var, value) };
    };
    let set = |var: &str| set_to(var, "1");
    crate::host::drawing_switches(exe_flag, safe_drawing())
        .into_iter()
        .for_each(|(var, value)| set_to(var, value));
    for (file, var) in BY_FILE {
        if exe_flag(file) && std::env::var_os(var).is_none() {
            set(var);
        }
    }
    // Turu: a tab's client only (`client.rs`; the window here is plain Ruffle's).
    if render_thread_wanted(exe_flag, std::env::var_os("RUFFLE_SHAPE_UPLOADS").is_some())
        && std::env::var_os(RENDER_THREAD).is_none()
    {
        set(RENDER_THREAD);
    }
}

/// Safe Drawing: a `safe-drawing` file next to the program (Mugetsu 2.0.0's).
pub fn safe_drawing() -> bool {
    exe_flag("safe-drawing")
}

/// Mugetsu 2.0.0's render thread (`ruffle_render_wgpu::render_thread`). Turu: on only with a
/// `render-thread` file next to the program (Mugetsu turns it on with frame interpolation on
/// Windows, where Turu hasn't been run yet), and never with `no-render-thread` or without the
/// shape uploads it counts on, as in Mugetsu.
const RENDER_THREAD: &str = "RUFFLE_RENDER_THREAD";

fn render_thread_wanted(flag: impl Fn(&str) -> bool, shape_uploads: bool) -> bool {
    flag("render-thread") && !flag("no-render-thread") && shape_uploads
}

/// Switches that are only on with their file next to the exe (Mugetsu's).
const BY_FILE: [(&str, &str); 15] = [
    // A room-entry picture is not held for its new cached objects' shapes (see core's
    // `deferred_shapes::entry_hold`): they are drawn blank until done, as from 2026-10-28.
    ("no-entry-hold", "RUFFLE_NO_ENTRY_HOLD"),
    // Finished shapes are uploaded within a few milliseconds per frame, the rest in the
    // next frames (see core's `deferred_shapes`): no hitch when a room's characters load.
    ("shape-budget", "RUFFLE_SHAPE_BUDGET"),
    ("no-shared-shapes", "RUFFLE_NO_SHARED_SHAPES"),
    ("no-pass-merge", "RUFFLE_NO_PASS_MERGE"),
    // Every blend after the other again, not a pile of them in one go where that is quicker.
    ("no-piles", "RUFFLE_NO_PILES"),
    ("slow-multiply", "RUFFLE_SLOW_MULTIPLY"),
    // Glows and drop shadows blur all colors of a picture again, not only its alpha.
    ("color-glows", "RUFFLE_COLOR_GLOWS"),
    // The hidden list of the shop is made again with every click.
    ("eager-lists", "RUFFLE_EAGER_LISTS"),
    // Flash-style edge smoothing (from the days it was a prototype).
    ("flash-aa", "RUFFLE_FLASH_AA"),
    // The lean walks' check: everything is still walked, and what the lean walks would have
    // skipped wrongly is reported in the log ("LEAN VERIFY", and the "lean walks" line).
    ("lean-verify", "RUFFLE_LEAN_VERIFY"),
    // Lean render's check: the unchanged branches are walked as well and compared.
    ("lean-render-verify", "RUFFLE_LEAN_RENDER_VERIFY"),
    // The cached objects' check: a cached object's contents are walked again and compared with
    // what its kept picture was drawn from ("CACHE VERIFY" in the log).
    ("cache-verify", "RUFFLE_CACHE_VERIFY"),
    // Frame interpolation's check: every replayed in-between picture is walked as well and
    // compared ("REPLAY VERIFY").
    ("replay-verify", "RUFFLE_REPLAY_VERIFY"),
    // (Turu: `render-thread` below: `render_thread_wanted`.)
    // The pick's check: every skipped branch is picked in full as well, and a difference is
    // reported in the log ("PICK MISMATCH", "PICK NOTE OUT OF DATE"); and its cost and counts.
    ("pick-verify", "RUFFLE_PICK_VERIFY"),
    ("pick-stats", "RUFFLE_PICK_STATS"),
];

/// Whether shapes not drawn for a while have their GPU geometry freed (see
/// `app::memory_watch`). A `no-shape-eviction` file next to the exe turns it off.
/// How much shape geometry (MB) is kept before unused shapes are freed sooner than after
/// 10 minutes (see `app::memory_watch`): 256 MB, 128 MB on built-in graphics, whose memory
/// is the system's RAM. `RUFFLE_SHAPE_STORE_MB` sets it (0: always 10 minutes, as it was).
pub fn shape_store_mb() -> u64 {
    static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    if let Some(mb) = OVERRIDE.get_or_init(|| {
        std::env::var("RUFFLE_SHAPE_STORE_MB")
            .ok()
            .and_then(|mb| mb.trim().parse().ok())
    }) {
        return *mb;
    }
    // (Known once the graphics chip is: this is asked a minute into the session at the
    // earliest.)
    if BUILT_IN_GRAPHICS.get().is_some() {
        128
    } else {
        256
    }
}

/// Whether shapes not drawn for a while have their GPU geometry freed (see
/// `app::memory_watch`). A `no-shape-eviction` file next to the exe turns it off.
pub fn shape_eviction_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = !exe_flag("no-shape-eviction");
        if !enabled {
            tracing::info!(target: "ruffle_aqw_perf", "Shape eviction switched off");
        }
        enabled
    })
}

/// How long a frame waits for the shapes it draws for the first time before it's drawn
/// without those still being tessellated (see `deferred_shapes` in ruffle_core): one very
/// detailed armor shape took 60-85 ms, freezing the frame a room was entered in. A
/// `wait-for-shapes` file next to the exe waits for all of them (as before, for A/B);
/// `RUFFLE_SHAPE_WAIT_MS` sets another wait (testing).
pub fn shape_wait() -> Option<std::time::Duration> {
    if exe_flag("wait-for-shapes") {
        tracing::info!(target: "ruffle_aqw_perf", "Waiting for every new shape (wait-for-shapes)");
        return None;
    }
    let ms = std::env::var("RUFFLE_SHAPE_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(12);
    Some(std::time::Duration::from_millis(ms))
}

// --- Graphics memory ------------------------------------------------------------------------

/// The graphics chip Mugetsu draws with (PCI vendor and device id, from wgpu), to find it in
/// DXGI for `video_memory`.
static ADAPTER_IDS: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

#[cfg(not(windows))]
static VIDEO_ADAPTER: std::sync::OnceLock<wgpu::Adapter> = std::sync::OnceLock::new();

pub fn set_adapter_ids(vendor: u32, device: u32) {
    let _ = ADAPTER_IDS.set((vendor, device));
}

#[cfg(not(windows))]
pub fn set_video_memory_adapter(adapter: wgpu::Adapter) {
    let _ = VIDEO_ADAPTER.set(adapter);
}

#[cfg(windows)]
thread_local! {
    /// The chip `video_memory` asks (every few seconds), found once. Let go of at shutdown
    /// (`release_video_memory_adapter`): this thread's storage is freed last of all, when the
    /// graphics driver is already gone.
    static VIDEO_MEMORY_ADAPTER: std::cell::RefCell<
        Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3>,
    > = const { std::cell::RefCell::new(None) };
}

/// Mugetsu 2.0.0: lets go of the DXGI adapter `video_memory` holds, while closing, on the
/// thread that asked (the window's event loop, a client's engine thread).
pub fn release_video_memory_adapter() {
    #[cfg(windows)]
    VIDEO_MEMORY_ADAPTER.with(|cell| drop(cell.borrow_mut().take()));
}

/// How far a normal exit has got (see `exit_phase`): the crash record says where a crash
/// during shutdown happened.
static EXIT_PHASE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(windows)]
const EXIT_PHASES: [&str; 7] = [
    "running",
    "closing: dropping the player and renderer",
    "closing: player and renderer dropped",
    "closing: done",
    "closing: event loop ended",
    "closing: window and app dropped",
    "closing: log closed",
];

/// Mugetsu 2.0.0: the closing step reached (an index into `EXIT_PHASES`).
pub fn set_exit_phase(phase: u8) {
    EXIT_PHASE.store(phase, Ordering::Relaxed);
}

/// What the program was doing, for the crash record: "running", or the last closing step
/// reached.
#[cfg(windows)]
pub fn exit_phase() -> &'static str {
    EXIT_PHASES[(EXIT_PHASE.load(Ordering::Relaxed) as usize).min(EXIT_PHASES.len() - 1)]
}

/// Whether a normal exit is under way.
#[cfg(windows)]
pub fn exiting() -> bool {
    EXIT_PHASE.load(Ordering::Relaxed) != 0
}

/// How much of the graphics chip's own memory Windows lets this process use, and how much it
/// uses (bytes), whichever graphics API draws. Windows counts every GPU memory block Mugetsu
/// holds, used or not; past the budget it moves memory to system RAM, which is very slow.
#[cfg(windows)]
pub fn video_memory() -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
        IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface as _;
    // (Not found again while closing: `release_video_memory_adapter` has let go of it.)
    if exiting() {
        return None;
    }
    let find = || -> Option<IDXGIAdapter3> {
        let (vendor, device) = *ADAPTER_IDS.get()?;
        // SAFETY: plain DXGI queries; every returned interface is reference counted.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for index in 0.. {
                let adapter: IDXGIAdapter1 = factory.EnumAdapters1(index).ok()?;
                let desc = adapter.GetDesc1().ok()?;
                if desc.VendorId == vendor && desc.DeviceId == device {
                    return adapter.cast().ok();
                }
            }
            None
        }
    };
    VIDEO_MEMORY_ADAPTER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            *cell = find();
        }
        let adapter = cell.as_ref()?;
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: a plain query on a live adapter.
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
            .ok()?;
        Some((info.Budget, info.CurrentUsage))
    })
}

#[cfg(not(windows))]
pub fn video_memory() -> Option<(u64, u64)> {
    VIDEO_ADAPTER
        .get()
        .and_then(ruffle_render_wgpu::backend::adapter_memory)
}

/// A smaller graphics memory budget to test the memory watch with on a big card: a file
/// `test-vram-mb.txt` next to the exe with a number of MB.
pub fn test_video_budget() -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let text = std::fs::read_to_string(exe.parent()?.join("test-vram-mb.txt")).ok()?;
    Some(text.trim().parse::<u64>().ok()? << 20)
}

// --- Built-in graphics ----------------------------------------------------------------------
//
// Mugetsu's one-time Quality Low tip and Performance mode offer for built-in graphics are in the
// tabs since M6 (`turu_frontend::graphics_tips`); the window plays no AQW.

/// The built-in graphics chip Mugetsu draws with, if it is one.
static BUILT_IN_GRAPHICS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The game is drawn on `chosen`: noted if it is built-in graphics (`shape_store_mb`), and for
/// the tabs' graphics tips.
pub fn note_graphics_chip(chosen: &wgpu::AdapterInfo) {
    if chosen.device_type == wgpu::DeviceType::IntegratedGpu {
        let _ = BUILT_IN_GRAPHICS.set(chosen.name.clone());
        turu_frontend::graphics_tips::set_built_in_chip(&chosen.name);
    }
}

// --- Built-in graphics tip ----------------------------------------------------------------

/// Mugetsu 3.0.0: the tip looks for a dedicated card with the graphics API already in use only: it
/// must never start the driver Turu just avoided (`crashed_graphics`).
#[cfg(any(windows, test))]
fn gpu_tip_backend(active: wgpu::Backend) -> Option<wgpu::Backends> {
    match active {
        wgpu::Backend::Vulkan => Some(wgpu::Backends::VULKAN),
        wgpu::Backend::Dx12 => Some(wgpu::Backends::DX12),
        _ => None,
    }
}

/// Mugetsu asks for the fast graphics card, but on laptops the graphics driver's or Windows'
/// per-program setting can still put it on the built-in graphics, which is many times slower.
/// If that happened and the PC has a dedicated card, says so (once) and how to switch.
pub fn check_gpu_choice(
    window: Arc<Window>,
    chosen: &wgpu::AdapterInfo,
    power: wgpu::PowerPreference,
) {
    note_graphics_chip(chosen);
    // The tip below is about Windows' per-program graphics setting, which macOS doesn't have.
    if cfg!(target_os = "macos") {
        return;
    }
    // `RUFFLE_TEST_GPU_TIP=1` shows the tip whenever the PC has a dedicated card (testing).
    let test = std::env::var_os("RUFFLE_TEST_GPU_TIP").is_some();
    if !test
        && (chosen.device_type != wgpu::DeviceType::IntegratedGpu
            || power != wgpu::PowerPreference::HighPerformance)
    {
        return;
    }
    #[cfg(windows)]
    let Some(backends) = gpu_tip_backend(chosen.backend) else {
        return;
    };
    #[cfg(not(windows))]
    let backends = wgpu::Backends::VULKAN;
    let chosen_name = chosen.name.clone();
    let _ = std::thread::Builder::new()
        .name("gpu check".to_string())
        .spawn(move || {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let Some(dedicated) =
                futures::executor::block_on(instance.enumerate_adapters(backends))
                    .into_iter()
                    .map(|adapter| adapter.get_info())
                    .find(|info| info.device_type == wgpu::DeviceType::DiscreteGpu)
            else {
                return;
            };
            tracing::warn!(
                "Running on the built-in graphics ({chosen_name}) although this PC has {}",
                dedicated.name
            );
            add_title_note("built-in graphics, slower");
            window.set_title(&window_title());

            let Some(dir) = config_dir() else { return };
            let marker = dir.join("mugetsu-gpu-tip-shown");
            if marker.exists() {
                return;
            }
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&marker, &dedicated.name);
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Mugetsu")
                .set_description(format!(
                    "Mugetsu is running on your built-in graphics ({chosen_name}) instead of \
                    your {}, which is much faster.\n\n\
                    To switch: open Windows Settings > System > Display > Graphics, add \
                    Mugetsu.exe (Browse), click it > Options > High performance > Save. On \
                    NVIDIA laptops also check NVIDIA Control Panel > Manage 3D settings > \
                    Program settings. Then restart Mugetsu.\n\n\
                    This message is only shown once.",
                    dedicated.name
                ))
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        });
}

#[cfg(test)]
mod tests {
    use super::{
        AutomaticGraphics, DX12_ACTIVE, DX12_RUNTIME_CRASH_MARKER, DX12_RUNTIME_CRASH_WINDOW_SECS,
        Dx12CrashStage, FpsLimit, Performance, VENDOR_AMD, VENDOR_INTEL, VENDOR_NVIDIA,
        VENDOR_QUALCOMM_ACPI, VENDOR_QUALCOMM_PCI, automatic_graphics,
        both_graphics_crashed_message, gpu_tip_backend, open_gpu, record_dx12_runtime_crash_in,
        render_thread_wanted, select_dx12_driver_module, select_dx12_driver_module_with_override,
        set_active_graphics, vulkan_startup_crash_message,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;

    #[test]
    fn the_render_thread_needs_its_file_and_the_shape_uploads() {
        let files = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        assert!(!render_thread_wanted(files(&[]), true));
        assert!(render_thread_wanted(files(&["render-thread"]), true));
        assert!(!render_thread_wanted(files(&["render-thread"]), false));
        assert!(!render_thread_wanted(
            files(&["render-thread", "no-render-thread"]),
            true
        ));
    }

    #[test]
    fn directx_12_that_does_not_start_is_replaced_by_vulkan() {
        // DirectX 12 wanted and failing: Vulkan is tried next.
        let mut tried = Vec::new();
        let none = wgpu::Backends::empty();
        let opened = open_gpu(wgpu::Backends::DX12, none, |backends, excluded| {
            tried.push((backends, excluded));
            if backends == wgpu::Backends::DX12 {
                anyhow::bail!("no DirectX 12 device")
            }
            Ok(backends)
        });
        assert_eq!(opened.ok(), Some(wgpu::Backends::VULKAN));
        assert_eq!(
            tried,
            [
                (wgpu::Backends::DX12, none),
                // (Not DirectX 12 again, should Vulkan not be there.)
                (wgpu::Backends::VULKAN, wgpu::Backends::DX12),
            ]
        );
        // Anything else wanted: its error comes back, with nothing else tried.
        for wanted in [
            wgpu::Backends::VULKAN,
            wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
        ] {
            let mut calls = 0;
            let opened = open_gpu(wanted, none, |_, _| -> anyhow::Result<()> {
                calls += 1;
                anyhow::bail!("no device")
            });
            assert!(opened.is_err());
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn a_graphics_api_that_crashed_is_never_looked_at_again() {
        use wgpu::Backends as B;
        let file = || PathBuf::from("driver.dll");
        for (chosen, crashed) in [
            (AutomaticGraphics::VulkanCrashed(file()), B::VULKAN),
            (AutomaticGraphics::Dx12Crashed(file()), B::DX12),
            (
                AutomaticGraphics::BothCrashed {
                    vulkan: file(),
                    dx12: file(),
                },
                B::VULKAN | B::DX12,
            ),
            (AutomaticGraphics::Intel("GPU".to_owned()), B::empty()),
            (AutomaticGraphics::Default, B::empty()),
        ] {
            assert_eq!(chosen.crashed(), crashed, "{chosen:?}");
            // Never the one it chose.
            let own = match chosen.arg() {
                "dx12" => B::DX12,
                "gl" => B::GL,
                _ => B::VULKAN,
            };
            assert!(!chosen.crashed().contains(own), "{chosen:?}");
        }
        // DirectX 12 chosen because Vulkan crashed, and it can't be started either: both stay out
        // of the second attempt.
        let mut excluded = Vec::new();
        let opened = open_gpu(B::DX12, B::VULKAN, |_, not| -> anyhow::Result<()> {
            excluded.push(not);
            anyhow::bail!("no device")
        });
        assert!(opened.is_err());
        assert_eq!(excluded, [B::VULKAN, B::VULKAN | B::DX12]);
    }

    #[test]
    fn opengl_that_does_not_start_is_replaced_by_the_crashed_directx_12() {
        use wgpu::Backends as B;
        let mut tried = Vec::new();
        let mut open = |crashed| {
            tried.clear();
            let opened = open_gpu(B::GL, crashed, |backends, excluded| {
                tried.push((backends, excluded));
                if backends == B::GL {
                    anyhow::bail!("no OpenGL")
                }
                Ok(backends)
            });
            (opened.ok(), tried.clone())
        };
        // Chosen because both others crashed: DirectX 12 rather than no window; never Vulkan.
        let both = B::VULKAN | B::DX12;
        assert_eq!(
            open(both),
            (
                Some(B::DX12),
                vec![(B::GL, both), (B::DX12, B::VULKAN | B::GL)]
            )
        );
        // Chosen by hand: its error comes back (`select_wgpu_backend` tried the others already).
        assert_eq!(open(B::empty()), (None, vec![(B::GL, B::empty())]));
        // Neither starts: two attempts, neither of them at Vulkan.
        let mut excluded = Vec::new();
        let opened = open_gpu(B::GL, both, |_, not| -> anyhow::Result<()> {
            excluded.push(not);
            anyhow::bail!("no device")
        });
        assert!(opened.is_err());
        assert_eq!(excluded, [both, B::VULKAN | B::GL]);
    }

    #[test]
    fn the_graphics_tip_asks_the_api_in_use_only() {
        use wgpu::{Backend, Backends};
        assert_eq!(gpu_tip_backend(Backend::Vulkan), Some(Backends::VULKAN));
        assert_eq!(gpu_tip_backend(Backend::Dx12), Some(Backends::DX12));
        assert_eq!(gpu_tip_backend(Backend::Gl), None);
    }

    #[test]
    fn automatic_graphics_takes_the_api_that_did_not_crash() {
        let vk = PathBuf::from(r"C:\Windows\System32\igvk64.dll");
        let dx12 = PathBuf::from(r"C:\Windows\System32\igd12um64kbl.dll");
        let intel = || Some("Intel(R) UHD Graphics 620".to_owned());
        let no_intel_query = || -> Option<String> {
            panic!("intel_graphics must not be queried when a crash marker already decides");
        };
        // Both APIs crashed: OpenGL, reported as BothCrashed so the title and log tell the user to
        // update their graphics driver.
        let chosen = automatic_graphics(Some(vk.clone()), Some(dx12.clone()), no_intel_query);
        assert_eq!(chosen.arg(), "gl");
        assert_eq!(
            chosen,
            AutomaticGraphics::BothCrashed {
                vulkan: vk.clone(),
                dx12: dx12.clone(),
            }
        );
        // Only Vulkan crashed: DirectX 12, without querying DXGI for Intel.
        let chosen = automatic_graphics(Some(vk.clone()), None, no_intel_query);
        assert_eq!(chosen.arg(), "dx12");
        assert_eq!(chosen, AutomaticGraphics::VulkanCrashed(vk));
        // Only DirectX 12 crashed: Vulkan, before the Intel rule.
        let chosen = automatic_graphics(None, Some(dx12.clone()), no_intel_query);
        assert_eq!(chosen.arg(), "vulkan");
        assert_eq!(chosen, AutomaticGraphics::Dx12Crashed(dx12));
        // Intel: DirectX 12, said so in the log.
        let chosen = automatic_graphics(None, None, intel);
        assert_eq!(
            chosen,
            AutomaticGraphics::Intel("Intel(R) UHD Graphics 620".to_owned())
        );
        assert_eq!(chosen.arg(), "dx12");
        // Otherwise the system's default: DirectX 12 on Windows, Vulkan on Linux.
        let chosen = automatic_graphics(None, None, || None);
        assert_eq!(chosen, AutomaticGraphics::Default);
        assert_eq!(chosen.arg(), if cfg!(windows) { "dx12" } else { "vulkan" });
    }

    #[test]
    fn vulkan_startup_crash_message_mentions_dx12_when_both_crashed() {
        let single = vulkan_startup_crash_message("igvk64.dll", None);
        assert!(single.contains("igvk64.dll"));
        assert!(single.contains("runs about as well"));

        let dx12 = Path::new(r"C:\Windows\System32\DriverStore\FileRepository\igd12um64kbl.dll");
        let both = vulkan_startup_crash_message("igvk64.dll", Some(dx12));
        assert!(both.contains("igvk64.dll"));
        assert!(both.contains("igd12um64kbl.dll"));
        assert!(!both.contains("DriverStore"));
        assert!(both.contains("update your graphics driver"));
        assert!(!both.contains("runs about as well"));
        assert!(both.contains("will use OpenGL"));
    }

    #[test]
    fn both_graphics_crashed_message_covers_startup_and_runtime_stages() {
        let vk = Path::new(r"C:\Windows\System32\DriverStore\FileRepository\igvk64.dll");
        let startup = both_graphics_crashed_message(
            0xC000_0005,
            "igd12um64kbl.dll",
            vk,
            "crash.txt and ruffle.log",
            Dx12CrashStage::Startup,
            false,
        );
        assert!(startup.contains("while Turu was starting DirectX 12"));
        assert!(startup.contains("0xC0000005"));
        assert!(startup.contains("igd12um64kbl.dll"));
        assert!(startup.contains("igvk64.dll"));
        assert!(!startup.contains("DriverStore"));
        assert!(startup.contains("crash.txt and ruffle.log"));

        let runtime = both_graphics_crashed_message(
            0xC000_0005,
            "igd12um64kbl.dll",
            vk,
            "crash.txt and ruffle.log",
            Dx12CrashStage::Runtime,
            false,
        );
        assert!(runtime.contains("crashed repeatedly while using DirectX 12"));
        assert!(runtime.contains("0xC0000005"));
        assert!(runtime.contains("igvk64.dll"));
        for text in [&startup, &runtime] {
            assert!(text.contains("will use OpenGL"));
            assert!(text.contains("update your graphics driver"));
        }

        // OpenGL couldn't be started: neither it nor a restart is promised.
        for stage in [Dx12CrashStage::Startup, Dx12CrashStage::Runtime] {
            let last = both_graphics_crashed_message(1, "d3d12.dll", vk, "crash.txt", stage, true);
            assert!(last.contains("OpenGL could not be started"));
            assert!(last.contains("update your graphics driver"));
            assert!(!last.contains("will use OpenGL"));
            assert!(!last.contains("Click OK"));
        }
    }

    #[test]
    fn dx12_runtime_crash_promotes_on_second_crash_within_window() {
        let dir =
            std::env::temp_dir().join(format!("turu-dx12-runtime-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let driver_a = dir.join("igd12um64kbl.dll");
        let driver_b = dir.join("d3d12core.dll");
        std::fs::write(&driver_a, b"driver-a").expect("write driver a");
        std::fs::write(&driver_b, b"driver-b").expect("write driver b");

        let t0 = 1_700_000_000;
        // Zero timestamp (failed clock read) is ignored.
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, 0));
        // First runtime crash is recorded, not yet promoted.
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0));
        assert!(dir.join(DX12_RUNTIME_CRASH_MARKER).is_file());
        // Simultaneous multi-tab crash within DX12_RUNTIME_CRASH_MIN_GAP_SECS does not promote.
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0 + 2));
        // Backwards clock jump does not promote (resets marker to t0 - 10).
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0 - 10));
        // A second crash in the same driver within 24 hours promotes and clears the pending file.
        assert!(record_dx12_runtime_crash_in(&dir, &driver_a, t0 + 3600));
        assert!(!dir.join(DX12_RUNTIME_CRASH_MARKER).exists());

        // After a promotion (or fresh start), a crash after the 24-hour window does not promote.
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0 + 4000));
        assert!(!record_dx12_runtime_crash_in(
            &dir,
            &driver_a,
            t0 + 4000 + DX12_RUNTIME_CRASH_WINDOW_SECS + 1
        ));
        // A crash in a different driver replaces the pending record instead of promoting.
        assert!(!record_dx12_runtime_crash_in(
            &dir,
            &driver_b,
            t0 + 4000 + DX12_RUNTIME_CRASH_WINDOW_SECS + 10
        ));
        // A second crash in driver_b within the window promotes.
        assert!(record_dx12_runtime_crash_in(
            &dir,
            &driver_b,
            t0 + 4000 + DX12_RUNTIME_CRASH_WINDOW_SECS + 20
        ));
        // A driver update (changed mtime for the same path) resets instead of promoting.
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0 + 100_000));
        let marker_path = dir.join(DX12_RUNTIME_CRASH_MARKER);
        std::fs::write(
            &marker_path,
            format!("{}\n1\n{}\n", driver_a.display(), t0 + 100_000),
        )
        .expect("rewrite marker with stale mtime");
        assert!(!record_dx12_runtime_crash_in(&dir, &driver_a, t0 + 100_060));
        // Missing driver file cannot be tracked.
        assert!(!record_dx12_runtime_crash_in(
            &dir,
            &dir.join("missing.dll"),
            t0
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_active_graphics_tracks_dx12_backend() {
        set_active_graphics(wgpu::Backend::Dx12);
        assert!(DX12_ACTIVE.load(Ordering::SeqCst));
        set_active_graphics(wgpu::Backend::Vulkan);
        assert!(!DX12_ACTIVE.load(Ordering::SeqCst));
    }

    #[test]
    fn select_dx12_driver_module_ignores_unrelated_driverstore_and_vulkan() {
        let loaded = [
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\realtek.inf\realtekapo.dll"),
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\igdlh64.inf\igvk64.dll"),
            Path::new(r"C:\Windows\System32\nvoglv64.dll"),
            Path::new(r"C:\Windows\System32\amdvlk64.dll"),
            Path::new(
                r"C:\Windows\System32\DriverStore\FileRepository\igdlh64.inf\igd12um64kbl.dll",
            ),
        ];
        assert_eq!(
            select_dx12_driver_module(loaded, None),
            Some(Path::new(
                r"C:\Windows\System32\DriverStore\FileRepository\igdlh64.inf\igd12um64kbl.dll"
            ))
        );
    }

    #[test]
    fn select_dx12_driver_module_prefers_active_vendor_on_dual_gpu() {
        let intel = Path::new(
            r"C:\Windows\System32\DriverStore\FileRepository\igdlh64.inf\igd12um64xel.dll",
        );
        let nvidia =
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf\nvwgf2umx.dll");
        let amd =
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\u0400.inf\amdxc64.dll");
        let qualcomm =
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\qcdx8380.inf\qcdx12um.dll");
        let loaded = [intel, nvidia, amd, qualcomm];

        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_NVIDIA), None),
            Some(nvidia)
        );
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_INTEL), None),
            Some(intel)
        );
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_AMD), None),
            Some(amd)
        );
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_QUALCOMM_PCI), None),
            Some(qualcomm)
        );
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_QUALCOMM_ACPI), None),
            Some(qualcomm)
        );
        // Unknown vendor falls back to the first loaded DX12 UMD.
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(0x1414), None),
            Some(intel)
        );
        // Test override wins over vendor match.
        let custom = Path::new(r"C:\Windows\System32\ntdll.dll");
        assert_eq!(
            select_dx12_driver_module_with_override(
                [intel, custom],
                Some(VENDOR_INTEL),
                Some("NTDLL.DLL")
            ),
            Some(custom)
        );
    }

    #[test]
    fn select_dx12_driver_module_returns_none_when_no_dx12_umd_loaded() {
        let loaded = [
            Path::new(r"C:\Windows\System32\DriverStore\FileRepository\realtek.inf\realtekapo.dll"),
            Path::new(r"C:\Windows\System32\igvk64.dll"),
            Path::new(r"C:\Windows\System32\D3D12Core.dll"),
            Path::new(r"C:\Windows\System32\d3d12.dll"),
        ];
        assert_eq!(
            select_dx12_driver_module_with_override(loaded, Some(VENDOR_INTEL), None),
            None
        );
    }

    #[test]
    fn performance_mode_is_read_back_as_it_was_saved() {
        assert_eq!(Performance::from_saved("fast\n"), Performance::Fast);
        assert_eq!(Performance::from_saved("balanced"), Performance::Balanced);
        // Anything else is off: an empty file, a level a later version might add.
        assert_eq!(Performance::from_saved(""), Performance::Off);
        assert_eq!(Performance::from_saved("fastest"), Performance::Off);
        for level in [Performance::Off, Performance::Balanced, Performance::Fast] {
            assert_eq!(Performance::from_index(level as u8), level);
        }
        // Off draws every pixel; each level draws fewer than the one before.
        assert_eq!(Performance::Off.scale(), 1.0);
        assert!(Performance::Balanced.scale() < 1.0);
        assert!(Performance::Fast.scale() < Performance::Balanced.scale());
    }

    #[test]
    fn an_fps_limit_is_read_back_as_it_was_saved() {
        assert_eq!(FpsLimit::parse("screen\n"), FpsLimit::Screen);
        assert_eq!(FpsLimit::parse("144"), FpsLimit::Fixed(144));
        // Out of range or not a number: no limit.
        assert_eq!(FpsLimit::parse("5"), FpsLimit::Off);
        assert_eq!(FpsLimit::parse("fast"), FpsLimit::Off);
        for limit in [FpsLimit::Off, FpsLimit::Screen, FpsLimit::Fixed(240)] {
            let bits = limit.bits();
            let back = match bits {
                0 => FpsLimit::Off,
                1 => FpsLimit::Screen,
                fps => FpsLimit::Fixed(fps),
            };
            assert_eq!(back, limit);
        }
    }
}

#[cfg(all(test, windows))]
mod intel_tests {
    /// Prints what the Intel check sees on this PC (run with `--nocapture`).
    #[test]
    fn intel_graphics_on_this_pc() {
        for low_power in [false, true] {
            let start = std::time::Instant::now();
            let result = super::intel_graphics(low_power);
            println!(
                "low_power={low_power}: {result:?} ({:.1} ms)",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}
