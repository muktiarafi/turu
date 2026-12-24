//! Standalone Flashless headless Turu binary (`turu-headless`).
//!
//! Links only `turu_frontend` (`default-features = false`), `turu_bot`, and `turu_protocol` —
//! zero `ruffle_core`, `wgpu`, `egui`, `winit`, `cpal`, or `fontconfig`.

use anyhow::{Context, Result};
use std::ffi::OsString;
use std::time::{Duration, Instant};
use tracing_subscriber::EnvFilter;
use turu_frontend::{game_files, process_memory, turu};
use turu_protocol::bridge::ProtocolHost;

/// How long a signal's clean quit may take before exiting anyway (under `docker stop`'s 10 s).
const QUIT_LIMIT: Duration = Duration::from_secs(8);

const USAGE: &str = "\
turu-headless — Flashless AQW wire-protocol headless client for Turu

USAGE:
    turu-headless [OPTIONS]

OPTIONS:
    --user <NAME>                     AQW username
    --password <PASS>                 AQW password (prefer TURU_PASSWORD env var)
    --server <NAME>                   Server to log in on (default: Twilly)
    --run-script <PATH>               Load and start script once logged in
    --load-script <PATH>              Load script without starting
    --run-playlist <FILE>             Load and start Scheduler playlist
    --load-playlist <FILE>            Load Scheduler playlist without starting
    --script-options-storage <NAME>   Script options storage key (options/<NAME>.cfg)
    --exit-on-script-stop             Log out and exit 0 when script/playlist stops
    --exit-with-parent                Exit when stdin closes
    --api[=<ADDR>]                    Control API address (default: 127.0.0.1:9091)
    --monitor[=<ADDR>]                Web monitor address
    --report-to <URL>                 Report to another Turu web monitor
    --proxy <URL>                     Outbound proxy (socks5, socks5h, http; prefer TURU_PROXY env var for credentials)
    --record-tape <PATH>              Record protocol tape to file or folder
    --headless                        Accepted for compatibility (always headless)
    --backend=<protocol>              Accepted for compatibility (always protocol)
    -h, --help                        Print this help
    -V, --version                     Print version
";

fn main() -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev_hook(info);
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!("fatal panic: {info}\n{backtrace}");
    }));

    let mut args: Vec<OsString> = std::env::args_os().collect();
    if args.iter().skip(1).any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return Ok(());
    }
    if args.iter().skip(1).any(|a| a == "-V" || a == "--version") {
        println!("turu-headless {}", turu::VERSION);
        return Ok(());
    }

    // Always run in headless + protocol mode even if the caller omits `--headless` /
    // `--backend=protocol`.
    if !args.iter().any(|a| a == "--headless") {
        args.push(OsString::from("--headless"));
    }
    let has_backend = args
        .iter()
        .skip(1)
        .any(|a| a == "--backend" || a.to_str().is_some_and(|s| s.starts_with("--backend=")));
    if !has_backend {
        args.push(OsString::from("--backend=protocol"));
    }

    // Initialize logging BEFORE `take_startup_args` so warnings on invalid `--backend` or
    // `--monitor` flags are not silently dropped.
    let default_filter =
        "warn,turu=info,turu_headless=info,turu_protocol=info,turu_bot=info,turu_frontend=info";
    let env_filter = EnvFilter::builder().parse_lossy(
        std::env::var("RUST_LOG")
            .as_deref()
            .unwrap_or(default_filter),
    );
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .init();

    let requested_ruffle = args.windows(2).any(|w| {
        w[0] == "--backend"
            && w[1]
                .to_str()
                .is_some_and(|v| v.eq_ignore_ascii_case("ruffle"))
    }) || args.iter().skip(1).any(|a| {
        a.to_str()
            .and_then(|s| s.strip_prefix("--backend="))
            .is_some_and(|v| v.eq_ignore_ascii_case("ruffle"))
    });

    turu::init_main_thread();
    turu::take_startup_args(&mut args);

    // Fail fast on invalid/empty --proxy or TURU_PROXY before downloading scripts, binding ports,
    // or acquiring the monitor election lock.
    if let Some(err) = turu::startup_proxy_error() {
        anyhow::bail!("invalid proxy configuration: {err}");
    }
    if let Some(raw) = turu::proxy_url() {
        turu_protocol::proxy::ProxyConfig::parse(&raw).context("invalid proxy configuration")?;
    }

    // Warn on unknown extra arguments (skipping argv[0]).
    let unknown: Vec<String> = args
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if !unknown.is_empty() {
        tracing::warn!(
            "turu-headless: ignoring unrecognized arguments: {}",
            unknown.join(" ")
        );
    }

    if turu::headless_backend() == turu::HeadlessBackend::Ruffle && requested_ruffle {
        tracing::warn!(
            "turu-headless only supports the wire-protocol backend; ignoring --backend=ruffle"
        );
    }

    tracing::info!("turu-headless {} (wire-protocol backend)", turu::VERSION);

    turu::configure_startup();
    turu::start_api();
    turu::start_headless_monitor_election();
    turu::start_monitor();
    // Refuse in-place `POST /update` before `start_client_updates()` registers the default
    // installer: GitHub release tarballs ship the full Ruffle `turu` binary, which would overwrite
    // `turu-headless` and fail to start on slim hosts/containers lacking audio/font libraries.
    turu_bot::updates::disable_self_update(
        "turu-headless does not support in-place updates; rebuild or replace the binary",
    );
    turu::start_client_updates();
    turu::start_perf_log(None);

    let signal_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .thread_name("turu-headless-signal")
        .build()
        .context("couldn't start signal runtime")?;

    let bot = turu::bot();
    let host = ProtocolHost::live(bot.clone()).context("couldn't start protocol host")?;
    bot.set_host(Some(host.clone()));
    bot.state.lock().hidden_tab = true;
    host.start();

    tracing::info!("Running without Ruffle (turu-headless); stop with Ctrl+C");
    signal_rt.spawn(quit_on_signal());
    turu::start_updates();

    if let Some(every) = turu::perf_log_every() {
        let mut last = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if last.elapsed() >= every {
                last = Instant::now();
                log_memory();
            }
        }
    } else {
        loop {
            std::thread::park();
        }
    }
}

fn log_memory() {
    if let Some(reading) = process_memory::Reading::now() {
        tracing::info!(target: "turu_perf", "memory (turu-headless): {reading}");
    }
    if let Some(summary) = game_files::summary() {
        tracing::info!(target: "turu_perf", "game files: {summary}");
    }
}

async fn quit_on_signal() {
    if let Err(e) = next_signal().await {
        tracing::warn!("Couldn't listen for Ctrl+C or SIGTERM: they end the process at once ({e})");
        return;
    }
    tracing::info!("Stopping: the script, then logging out (Ctrl+C again quits at once)");
    if let Err(e) = std::thread::Builder::new()
        .name("Turu Shutdown".into())
        .spawn(|| turu::shut_down())
    {
        tracing::error!("Couldn't start quitting cleanly: {e}");
    } else {
        tokio::select! {
            _ = next_signal() => tracing::warn!("Quitting at once"),
            () = tokio::time::sleep(QUIT_LIMIT) => {
                tracing::warn!(
                    "Couldn't quit cleanly in {} s: quitting at once",
                    QUIT_LIMIT.as_secs()
                );
            }
        }
    }
    turu_bot::tape::finish_all();
    std::process::exit(1);
}

async fn next_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
