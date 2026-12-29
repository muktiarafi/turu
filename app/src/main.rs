#![deny(clippy::unwrap_used)]
// By default, Windows creates an additional console window for our program.
//
//
// This is silently ignored on non-windows systems.
// See https://docs.microsoft.com/en-us/cpp/build/reference/subsystem?view=msvc-160 for details.
#![windows_subsystem = "windows"]

mod app;
mod backends;
mod beep; // Turu: Notify Drop's beep
mod cli;
mod client;
mod crash_uploads; // Turu: crash reports to Sentry, once the user agreed
mod custom_event;
mod dbus;
mod desktop_host; // Turu: file dialogs and links for the bot windows
mod gui;
mod headless;
mod heap_census;
mod log;
mod memory; // Turu: the memory watch, shared with the clients
mod memory_split;
mod mugetsu;
mod player;
mod preferences;
#[cfg(any(windows, target_os = "linux"))]
mod shared_gpu; // Turu: the shell's pictures as Vulkan or D3D12 surfaces (M5)
#[cfg(target_os = "macos")]
mod shared_surface; // Turu: the shell's pictures as IOSurfaces (M5)
mod shell;
#[cfg(any(target_os = "linux", all(test, unix)))]
mod shell_sockets; // Turu: the shell's Linux sockets for shared surfaces (M5)
mod thread_perf;
#[cfg(target_os = "macos")]
mod title_bar; // Turu: the shell's tab strip beside the window's controls
#[cfg(feature = "tracy")]
mod tracy;
mod util;
// Turu: the bridge to the bot, the bot windows and what they share, from `turu_frontend`.
use turu_frontend::{capture, host, pacing, turu};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use crate::preferences::GlobalPreferences;
use anyhow::{Context, Error, anyhow};
use app::App;
#[cfg(feature = "shell-completions")]
use clap::CommandFactory;
use clap::Parser;
use cli::Opt;
use ruffle_core::StaticCallstack;
use std::cell::RefCell;
// Turu: was `mugetsu::window_title`, adds the character's name.
pub fn window_title() -> String {
    turu::window_title(mugetsu::window_title())
}
use std::env;
use std::fs::File;
use std::panic::PanicHookInfo;
use tracing_subscriber::fmt::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

thread_local! {
    /// AQW build: set by `mugetsu_args` when Automatic graphics picks a backend, to log the
    /// reason once logging is set up.
    static AUTOMATIC_GRAPHICS: RefCell<Option<mugetsu::AutomaticGraphics>> = RefCell::default();
    static CALLSTACK: RefCell<Option<StaticCallstack>> = RefCell::default();
    static RENDER_INFO: RefCell<Option<String>> = RefCell::default();
    static SWF_INFO: RefCell<Option<String>> = RefCell::default();
}

#[cfg(feature = "tracy")]
#[global_allocator]
static GLOBAL: tracing_tracy::client::ProfiledAllocator<std::alloc::System> =
    tracing_tracy::client::ProfiledAllocator::new(std::alloc::System, 0);

// AQW build: since command encoding and wgpu cleanup moved to other threads, the main thread
// spent ~1/3 of its time in crowded scenes contending for the Windows process heap lock (its
// many small per-frame allocations racing the workers'). mimalloc gives every thread its own
// heap.
#[cfg(not(feature = "tracy"))]
#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// AQW build: mimalloc, plus a count of live Rust heap bytes for the perf log (to tell a leak
/// in Ruffle/wgpu from one in the graphics driver). Counted per thread and published every
/// 1 MB of change, so it costs no shared atomics on the hot path.
#[cfg(not(feature = "tracy"))]
pub struct CountingAlloc;

#[cfg(not(feature = "tracy"))]
pub static HEAP_BYTES: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Turu: makes mimalloc hand the memory it keeps free (this thread's heap and abandoned pages)
/// back to the system; its own purging leaves those pages. Called once a minute from the thread
/// that runs the players: at Primarch (headless, debug build) RSS fell from ~340 to ~250 MB for
/// ~4 ms a call (`tools/memrun`, 2026-11-08); purging sooner (`MIMALLOC_PURGE_DELAY=0`) did
/// nothing. `TURU_MI_COLLECT=0` turns it off, to compare.
pub fn release_free_memory() {
    #[cfg(not(feature = "tracy"))]
    {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ENABLED
            .get_or_init(|| std::env::var("TURU_MI_COLLECT").map_or(true, |v| v.trim() != "0"))
            || CountingAlloc::system()
        {
            return;
        }
        let started = std::time::Instant::now();
        // SAFETY: no arguments to get wrong; mimalloc allows it from any thread.
        unsafe { libmimalloc_sys::mi_collect(true) };
        tracing::debug!(target: "turu_perf", "mi_collect(true) took {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
}

#[cfg(not(feature = "tracy"))]
impl CountingAlloc {
    /// Turu: with `TURU_SYSTEM_ALLOC` set, the system allocator instead of mimalloc, so heap
    /// profilers that only see the system's (macOS's `malloc_history` and Instruments, Linux's
    /// heaptrack) cover the whole heap. Decided at the first allocation, before any other, and
    /// never changed after, so a block is always freed by the allocator that gave it. (`getenv`
    /// from the C runtime: it doesn't allocate, unlike `std::env`.)
    #[inline]
    fn system() -> bool {
        use std::sync::atomic::{AtomicU8, Ordering};
        static CHOICE: AtomicU8 = AtomicU8::new(0); // 0: not decided yet, 1: mimalloc, 2: system
        match CHOICE.load(Ordering::Relaxed) {
            1 => false,
            2 => true,
            _ => {
                unsafe extern "C" {
                    fn getenv(name: *const std::ffi::c_char) -> *mut std::ffi::c_char;
                }
                // SAFETY: a NUL-terminated name; nothing sets variables this early.
                let system = !unsafe { getenv(c"TURU_SYSTEM_ALLOC".as_ptr()) }.is_null();
                CHOICE.store(if system { 2 } else { 1 }, Ordering::Relaxed);
                system
            }
        }
    }

    #[inline]
    fn record(delta: i64) {
        thread_local! {
            static PENDING: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
        }
        let _ = PENDING.try_with(|pending| {
            let value = pending.get() + delta;
            if value.abs() >= 1 << 20 {
                HEAP_BYTES.fetch_add(value, std::sync::atomic::Ordering::Relaxed);
                pending.set(0);
            } else {
                pending.set(value);
            }
        });
    }
}

#[cfg(not(feature = "tracy"))]
unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    #[inline]
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = if Self::system() {
            unsafe { std::alloc::System.alloc(layout) }
        } else {
            unsafe { mimalloc::MiMalloc.alloc(layout) }
        };
        if !ptr.is_null() {
            Self::record(layout.size() as i64);
        }
        heap_census::on_alloc(ptr, layout.size());
        ptr
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = if Self::system() {
            unsafe { std::alloc::System.alloc_zeroed(layout) }
        } else {
            unsafe { mimalloc::MiMalloc.alloc_zeroed(layout) }
        };
        if !ptr.is_null() {
            Self::record(layout.size() as i64);
        }
        heap_census::on_alloc(ptr, layout.size());
        ptr
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // (Before freeing: once freed, another thread can be given the same address and
        // record it, and the census would then forget that allocation instead.)
        heap_census::on_dealloc(ptr, layout.size());
        if Self::system() {
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        } else {
            unsafe { mimalloc::MiMalloc.dealloc(ptr, layout) }
        }
        Self::record(-(layout.size() as i64));
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let stack = heap_census::before_realloc(ptr, layout.size(), new_size);
        let new = if Self::system() {
            unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
        } else {
            unsafe { mimalloc::MiMalloc.realloc(ptr, layout, new_size) }
        };
        if !new.is_null() {
            Self::record(new_size as i64 - layout.size() as i64);
        }
        heap_census::after_realloc(ptr, layout.size(), new, new_size, stack);
        new
    }
}

static APP_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CFG_RELEASE_CHANNEL"),
    " (",
    env!("VERGEN_GIT_SHA"),
    " ",
    env!("VERGEN_GIT_COMMIT_DATE"),
    ")"
);

fn panic_hook(info: &PanicHookInfo) {
    CALLSTACK.with(|callstack| {
        if let Some(callstack) = &*callstack.borrow() {
            callstack.avm2(|callstack| println!("AVM2 stack trace: {callstack}"))
        }
    });

    let message = info.payload_as_str().unwrap_or("panic occurred");

    // AQW build: keep the crash and where it happened in ruffle.log.
    let backtrace = std::backtrace::Backtrace::force_capture();
    tracing::error!("fatal error: {info}\n{backtrace}");
    // Turu: and a report in the data folder's crash folder, written now: the log is written on
    // another thread, which a release build's abort may not let finish, and the crash notice and
    // Diagnostics > Logs > Crashes only look there (they used to miss panics, written next to
    // ruffle.log instead).
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("<unnamed>");
    let crash_file = crash_uploads::write_panic_report(
        &format!(
            "Turu crashed (a panic on {thread}): {}",
            message.lines().next().unwrap_or_default()
        ),
        &format!("thread '{thread}': {info}\n\n{backtrace}"),
    );

    // AQW build (Mugetsu): no "report to the Ruffle developers" link (this is a modified build;
    // its crashes aren't theirs to triage). Say plainly what happened instead.
    const GPU_RESET_HINTS: [&str; 6] = [
        "lost",
        "suspended",
        "removed",
        "Acquiring a texture failed",
        "Out of Memory",
        "out of memory",
    ];
    // Turu: the crash file's real path (the data folder isn't the same on every system).
    let saved = crash_file.map_or_else(
        || {
            "Details were saved to ruffle.log (it is replaced the next time Turu starts)."
                .to_string()
        },
        |path| format!("Details were saved to {}.", path.display()),
    );
    let description = if GPU_RESET_HINTS.iter().any(|hint| message.contains(hint)) {
        format!(
            "The graphics driver stopped responding or was reset by Windows (for example after a \
            driver update or a driver crash, or because the graphics card ran out of memory), so \
            Turu has to close.\n\n\
            Please start Turu again. If this keeps happening in crowded rooms, set Quality to LOW \
            in AQW's options.\n\n{saved}"
        )
    } else {
        format!("Turu ran into an error and has to close.\n\n{message}\n\n{saved}")
    };
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Turu")
        .set_description(description)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

/// AQW build (Mugetsu): the release ships this player as Mugetsu.exe, started by double-click
/// without arguments. Without a movie it plays AdventureQuest Worlds with Mugetsu's settings (the
/// ones Artix's own launcher uses for its Ruffle mode); options given on the command line win over
/// those defaults. `--no-obs` turns off OBS's Game Capture hook (its Vulkan layer) for the game.
fn mugetsu_args() -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = env::args_os().collect();
    let is = |arg: &std::ffi::OsString, flag: &str| {
        arg.to_str().is_some_and(|a| a.eq_ignore_ascii_case(flag))
    };
    if args.iter().any(|a| is(a, "--no-obs")) {
        args.retain(|a| !is(a, "--no-obs"));
        // SAFETY: this runs first thing in `main`, before any other thread exists.
        unsafe { env::set_var("DISABLE_VULKAN_OBS_CAPTURE", "1") };
    }
    args.retain(|a| !is(a, "--gui"));
    // Turu: `--user`, `--password`, `--run-script`, ... are ours, not Ruffle's.
    turu::take_startup_args(&mut args);
    let has_movie = Opt::try_parse_from(&args).map_or(true, |opt| opt.movie_url.is_some());
    if has_movie {
        // A movie was given (or the arguments don't parse; let clap report that): plain Ruffle.
        return args;
    }
    mugetsu::set_plays_aqw();
    ruffle_core::frame_interpolation::set_enabled(mugetsu::saved_interpolation());
    ruffle_core::set_shape_wait(mugetsu::shape_wait());
    // Mugetsu 2.0.0: a child removed again from inside its own removal events is let through,
    // as AQW's skill effects need (see `ruffle_core::set_forgiving_removal`).
    ruffle_core::set_forgiving_removal(true);
    // Flash-style edge smoothing (much lighter on laptops). MSAA was a choice in the menu
    // until Mugetsu 2.0.0 (not needed any more); an `msaa` file next to the exe still draws
    // with it, as the way back should an item look wrong. What an earlier version saved
    // (`mugetsu-edges.txt`) is not read any more.
    ruffle_render::tessellator::set_flash_aa(!mugetsu::exe_flag("msaa"));
    mugetsu::load_show_fps();
    mugetsu::load_pacing();
    mugetsu::load_performance();
    mugetsu::load_memory_limit();
    heap_census::enable_if_flagged();
    let given = |flag: &str| {
        args.iter().skip(1).any(|a| {
            a.to_str()
                .is_some_and(|a| a == flag || a.starts_with(&format!("{flag}=")))
        })
    };
    // Mugetsu 2.0.0: DirectX 12 is the default on Windows, Vulkan on Linux and where DirectX 12
    // crashed, OpenGL where both did (see `mugetsu::automatic_graphics`). The shell's clients run
    // this too, with the shell's flags, and so take the same.
    let low_power = args
        .windows(2)
        .any(|pair| (is(&pair[0], "--power") || is(&pair[0], "-p")) && is(&pair[1], "low"))
        || args.iter().any(|a| is(a, "--power=low"));
    mugetsu::apply_drawing_switches();
    let graphics = if given("--graphics") || given("-g") {
        "vulkan" // unused: the given option wins
    } else if let Some(chosen) = mugetsu::saved_graphics() {
        #[cfg(target_os = "linux")]
        mugetsu::add_title_note(chosen.name());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        mugetsu::add_title_note(format!("{} · right-click here to change", chosen.name()));
        #[cfg(target_os = "macos")]
        mugetsu::add_title_note(chosen.name());
        chosen.arg()
    } else if cfg!(target_os = "macos") {
        // Metal is the only graphics backend macOS offers (wgpu's Vulkan port needs MoltenVK).
        "metal"
    } else {
        let chosen = mugetsu::automatic_graphics(
            mugetsu::vulkan_crashed_before(),
            mugetsu::dx12_crashed_before(),
            || mugetsu::intel_graphics(low_power),
        );
        match &chosen {
            mugetsu::AutomaticGraphics::BothCrashed { .. } => {
                // (Not which one it is: DirectX 12, where OpenGL can't be started.)
                mugetsu::add_title_note(
                    "DirectX 12 and Vulkan crashed on this PC: update graphics driver",
                );
            }
            mugetsu::AutomaticGraphics::VulkanCrashed(_) => {
                mugetsu::add_title_note("DirectX 12: Vulkan driver crashed on this PC");
            }
            mugetsu::AutomaticGraphics::Dx12Crashed(_) => {
                mugetsu::add_title_note("Vulkan: DirectX 12 crashed on this PC");
            }
            mugetsu::AutomaticGraphics::Intel(_) | mugetsu::AutomaticGraphics::Default => {}
        }
        mugetsu::set_automatic_graphics(&chosen);
        let arg = chosen.arg();
        AUTOMATIC_GRAPHICS.with(|slot| *slot.borrow_mut() = Some(chosen));
        arg
    };
    // (option, short form, value)
    let mut defaults: Vec<(&str, Option<&str>, Option<&str>)> =
        vec![("--tcp-connections", None, Some("allow"))];
    // `--width`/`--height` are physical pixels. On a Retina display 960x580 would make the
    // window half the apparent size of the 960x550 game, so let the loader SWF's stage size
    // decide there instead.
    #[cfg(not(target_os = "macos"))]
    defaults.extend([
        ("--width", None, Some("958")),
        ("--height", None, Some("584")),
    ]);
    defaults.extend([
        // Draw on the dedicated GPU when there is one.
        ("--power", Some("-p"), Some("high")),
        ("--graphics", Some("-g"), Some(graphics)),
    ]);
    // Turu: its host SWF, turu.swf, which loads AQW and exposes it to the bot.
    let host_url = match turu::host_swf_url() {
        Ok(url) => url,
        Err(e) => {
            eprintln!("Couldn't write the host SWF: {e}");
            std::process::exit(1);
        }
    };
    let mut full = vec![args[0].clone(), host_url.into()];
    for (flag, short, value) in defaults {
        if given(flag) || short.is_some_and(given) {
            continue;
        }
        full.push(flag.into());
        if let Some(value) = value {
            full.push(value.into());
        }
    }
    full.extend(args.into_iter().skip(1));
    full
}

fn main() -> Result<(), Error> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev_hook(info);
        panic_hook(info);
    }));
    #[cfg(windows)]
    windows::install_crash_handler();

    // AQW (since its 2026-10-10 update) uses Flash APIs newer than its loader's SWF version;
    // show them to every movie.
    ruffle_core::set_show_all_apis(true);

    #[cfg(windows)]
    let _console = windows::Console::attach();
    #[cfg(windows)]
    windows::aqw_tune_process();

    turu::init_main_thread();
    let opt = Opt::parse_from(mugetsu_args());

    #[cfg(feature = "shell-completions")]
    if let Some(shell) = opt.completions {
        let mut cmd = Opt::command();
        clap_complete::generate(shell, &mut cmd, "ruffle", &mut std::io::stdout());
        return Ok(());
    }

    let preferences = GlobalPreferences::load(opt)?;
    turu::set_save_directory(preferences.cli.save_directory.clone()); // Turu: for "Clear Flash Cache"

    let logs_path = &preferences.cli.cache_directory.join("log");
    mugetsu::set_log_folder(logs_path.clone());
    let log_path = preferences.log_filename_pattern().create_path(logs_path);
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Err(err) = migrate_logs(&preferences, logs_path) {
        tracing::warn!("Failed to migrate logs: {}", err);
    }

    // Turu: keep the last run's log as ruffle.prev.log, so what led to a crash survives the
    // restart after it.
    if log_path.exists() {
        let _ = std::fs::rename(&log_path, log_path.with_extension("prev.log"));
    }

    // [NA] `_guard` cannot be `_` or it'll immediately drop
    // https://docs.rs/tracing-appender/latest/tracing_appender/non_blocking/index.html
    // Turu: each writer's queue is allocated whole up front: 128 000 lines by default, ~4 MB
    // each. Lines past the limit are dropped (as before, only later), and 8192 lines waiting
    // to be written is already a flood.
    let non_blocking =
        || tracing_appender::non_blocking::NonBlockingBuilder::default().buffered_lines_limit(8192);
    let (non_blocking_file, _file_guard) = non_blocking().finish(File::create(log_path)?);
    let (non_blocking_stdout, _stdout_guard) = non_blocking().finish(std::io::stdout());

    // AQW build (Mugetsu): by default the log keeps warnings, crash details and Mugetsu's
    // performance/memory summaries, but not AQW's own trace output (it includes the login
    // response with the account's email and username) or its script errors (thousands per
    // session). A `verbose-log` file next to the executable restores Ruffle's usual logging;
    // RUST_LOG still overrides both.
    let verbose_log = mugetsu::exe_flag("verbose-log");
    let default_filter = if verbose_log {
        "warn,ruffle=info,avm_trace=info"
    } else {
        // Turu: the desktop crate is `turu` (the binary's name); that also shows the bot's log.
        "warn,turu=info,ruffle_aqw_perf=info,ruffle_core=warn,ruffle_core::avm2=off,ruffle_core::stub=off,avm_trace=off"
    };
    // Turu: without a window no device fonts are loaded, so every text field in one ("Times New
    // Roman", ...) logs "Fallback font not found" each time it's laid out; nobody sees the text.
    let default_filter = if turu::headless() || turu::client_of().is_some() {
        format!("{default_filter},ruffle_core::html::layout=off")
    } else {
        default_filter.to_owned()
    };
    let env_filter = tracing_subscriber::EnvFilter::builder()
        .parse_lossy(env::var("RUST_LOG").as_deref().unwrap_or(&default_filter));

    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(Layer::new().with_writer(non_blocking_stdout))
        .with(Layer::new().with_writer(non_blocking_file).with_ansi(false));

    #[cfg(feature = "tracy")]
    let subscriber = {
        let tracy_subscriber = tracing_tracy::TracyLayer::new(tracy::RuffleTracyConfig::default());
        subscriber.with(tracy_subscriber)
    };

    subscriber.init();

    tracing::info!(
        "Turu {APP_VERSION} (Mugetsu {} on ruffle-aqw)",
        mugetsu::VERSION
    );
    AUTOMATIC_GRAPHICS.with(|slot| {
        if let Some(chosen) = &*slot.borrow() {
            match chosen {
                mugetsu::AutomaticGraphics::BothCrashed { vulkan, dx12 } => {
                    tracing::warn!(
                        "Using OpenGL: both DirectX 12 ({}) and Vulkan ({}) crashed on this PC \
                         before; update your graphics driver",
                        dx12.display(),
                        vulkan.display()
                    );
                }
                mugetsu::AutomaticGraphics::VulkanCrashed(module) => {
                    tracing::warn!(
                        "Using DirectX 12: the Vulkan driver crashed on this PC before ({})",
                        module.display()
                    );
                }
                mugetsu::AutomaticGraphics::Dx12Crashed(module) => {
                    tracing::warn!(
                        "Using Vulkan: DirectX 12 crashed on this PC before ({})",
                        module.display()
                    );
                }
                mugetsu::AutomaticGraphics::Intel(name) => {
                    tracing::info!(
                        "Using DirectX 12 on {name}: its Vulkan driver is less reliable (Intel, \
                         Qualcomm)"
                    );
                }
                mugetsu::AutomaticGraphics::Default => {}
            }
        }
    });

    // Turu: the startup flags (downloading the scripts they name), crash reports (after the panic
    // hook above, so Sentry's runs first), the control API (`--api`), the web monitor, the client
    // update checks and `TURU_PERF_LOG`, now that their messages can be logged.
    // Turu: a window's shell plays no game, so its bots record no tape (`TURU_TAPE`,
    // `--record-tape`) and its monitor hub has no local tab of its own: its tabs' clients do.
    // Mark it as a shell before `configure_startup` and `start_monitor`.
    let runs_shell = turu::client_of().is_none() && (turu::shell() || shell::runs_as_shell());
    if runs_shell {
        turu::mark_shell();
        turu_bot::tape::disable_startup();
    }
    turu::configure_startup();
    crash_uploads::start();
    // A process tabs' shell serves `--api` over its tabs' own (`shell::run`); its clients, which
    // see the same Options switch, serve their own.
    if !runs_shell {
        turu::start_api();
    }
    // Several windowless Turus on one data folder: one serves the web monitor, the others report.
    turu::start_headless_monitor_election();
    turu::start_monitor();
    turu::start_client_updates();
    turu::start_perf_log((!turu::headless()).then(|| {
        // With a window, the event loop thread as a whole (see `thread_perf`).
        let mut last = thread_perf::snapshot();
        Box::new(move |busy| {
            let now = thread_perf::snapshot();
            let report = now.report(&last, busy);
            last = now;
            report
        }) as turu::ThreadReport
    }));

    // Turu: `--client=<address>` runs one tab for a shell, `--shell` the window over such clients
    // (docs/TAB_PROCESSES_PROPOSAL.md, M2).
    if let Some(address) = turu::client_of() {
        if turu::is_protocol_tab() {
            return client::run_protocol(preferences, &address);
        }
        let Some(movie_url) = preferences.cli.movie_url.clone() else {
            return Err(anyhow!("--client needs the host SWF, turu.swf"));
        };
        return client::run(preferences, movie_url, &address);
    }
    // Turu: `--headless` runs the game without a window.
    if turu::headless() && !turu::shell() {
        if turu::headless_backend() == turu::HeadlessBackend::Protocol {
            return headless::run_protocol();
        }
        let Some(movie_url) = preferences.cli.movie_url.clone() else {
            return Err(anyhow!("--headless needs the host SWF, turu.swf"));
        };
        return headless::run(preferences, movie_url);
    }

    // Turu's window is the shell over a process for each tab (M6), `--shell` or not.
    let result = if turu::shell() || shell::runs_as_shell() {
        // The client gets the shell's own flags (`--user`, `--run-script`, ...).
        let client_args = shell::client_args(env::args().skip(1));
        shell::run(preferences, client_args)
    } else {
        App::new(preferences).and_then(|(mut app, event_loop)| {
            let result = event_loop.run_app(&mut app).context("Event loop failure");
            // AQW build (Mugetsu 2.0.0): where a crash while closing happened (see
            // `windows::crash_filter`).
            mugetsu::set_exit_phase(4);
            result
        })
    };
    mugetsu::set_exit_phase(5);

    #[cfg(windows)]
    if let Err(error) = &result {
        eprintln!("{:?}", error)
    }

    // AQW build (Mugetsu 2.0.0): returning normally runs every thread-local and static
    // destructor while Windows is already unloading DLLs; on a laptop (Intel, DirectX 12) that
    // crashed inside KERNELBASE (0x87A) after everything had shut down and "closing: done" was
    // logged. Everything is dropped by now: flush the log and end the process here.
    if result.is_ok() {
        drop(_file_guard);
        drop(_stdout_guard);
        // (Detached as on a return, so cmd redraws its prompt.)
        #[cfg(windows)]
        drop(_console);
        mugetsu::set_exit_phase(6);
        // A crash on another thread right now gets its report written first.
        #[cfg(windows)]
        windows::wait_for_crash_report();
        // Turu: a tab's client ends here without `close_butlers`; its tape gets its end line.
        turu_bot::tape::finish_all();
        std::process::exit(0);
    }

    result
}

/// Move logs from config directory into proper log directory.
///
/// This exists because in older versions Ruffle created log files in the config directory.
///
/// TODO Remove this after some time.
fn migrate_logs(
    preferences: &GlobalPreferences,
    log_path: &std::path::Path,
) -> std::io::Result<()> {
    tracing::debug!("Migrating logs from config directory to log directory");
    let config_path = &preferences.cli.config;
    let paths = std::fs::read_dir(config_path)?;

    for dir in paths.flatten() {
        if dir.file_name().as_encoded_bytes().ends_with(b".log") {
            let src = dir.path();
            let dest = log_path.join(dir.file_name());
            tracing::info!(
                "Moving log file {} -> {}",
                src.to_string_lossy(),
                dest.to_string_lossy()
            );
            if let Err(err) = std::fs::rename(&src, &dest) {
                tracing::warn!(
                    "Failed to move log file {} -> {}: {err}",
                    src.to_string_lossy(),
                    dest.to_string_lossy()
                )
            }
        }
    }

    Ok(())
}
