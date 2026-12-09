//! Turu: crash reports sent to Turu's developers through Sentry, once the user said yes (the
//! question Turu asks once, and Options > Application's switch: `sendCrashReports` in
//! `settings.json`). The desktop's side of Android's `CrashUploads.kt`:
//!
//! * a Rust panic is sent as it happens, by Sentry's panic hook (before Turu's own message box),
//!   and Turu's hook keeps it in the crash folder too ([`write_panic_report`]), so the crash notice
//!   and Diagnostics > Logs > Crashes show it;
//! * the GPU dropping the device (a driver reset) is sent as a warning ([`gpu_lost`]): Turu goes
//!   on without a picture;
//! * a native crash (Windows' `windows::install_crash_handler`, almost always a graphics driver)
//!   is written to the crash folder ([`NativeReport`]) and sent at the next start
//!   ([`send_pending`]): a crashed process is no place for HTTPS.
//!
//! Only builds made with a DSN have it (`TURU_SENTRY_DSN` when building; the release workflow
//! passes its secret): without one, [`available`] is false, nothing starts and the question
//! isn't asked. Sentry starts with the app either way, so the switch works at once; until the
//! user says yes it sends nothing. No personal data: no IP address (`send_default_pii` off), no
//! computer name, the home folder's path replaced with `~`, no logs.

use crate::turu;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// The project's DSN, given when building.
const DSN: Option<&str> = option_env!("TURU_SENTRY_DSN");

/// Native crash reports in the crash folder start with this (`native-<time>-<pid>.txt`).
const NATIVE_PREFIX: &str = "native-";
/// Panic reports start with this (`panic-<time>-<pid>.txt`, as on Android). Sentry's panic hook
/// sent them already, so [`send_pending`] leaves them.
const PANIC_PREFIX: &str = "panic-";

/// The reports [`send_pending`] has sent, one name a line (hidden from the crash list).
const SENT_FILE: &str = ".sent-to-sentry";

/// Whether the user said yes: events are dropped while it's false.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Sentry's client, alive for the whole process.
static CLIENT: OnceLock<sentry::ClientInitGuard> = OnceLock::new();

/// The active graphics adapter's metadata, attached to Sentry scopes and [`gpu_lost`] reports.
static GPU_INFO: Mutex<Option<GpuInfo>> = Mutex::new(None);

#[derive(Clone)]
struct GpuInfo {
    backend: String,
    name: String,
    device_type: String,
    vendor: u32,
    device: u32,
    driver: String,
    driver_info: String,
}

impl GpuInfo {
    fn from_adapter(info: &wgpu::AdapterInfo) -> Self {
        Self {
            backend: info.backend.to_str().to_owned(),
            name: info.name.clone(),
            device_type: format!("{:?}", info.device_type),
            vendor: info.vendor,
            device: info.device,
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }

    fn apply(&self, scope: &mut sentry::Scope) {
        scope.set_tag("gpu.backend", &self.backend);
        scope.set_tag("gpu.device_type", &self.device_type);
        let mut map = BTreeMap::new();
        map.insert("name".into(), self.name.clone().into());
        map.insert("backend".into(), self.backend.clone().into());
        map.insert("device_type".into(), self.device_type.clone().into());
        map.insert("vendor_id".into(), format!("{:#06x}", self.vendor).into());
        map.insert("device_id".into(), format!("{:#06x}", self.device).into());
        if !self.driver.is_empty() {
            map.insert("driver".into(), self.driver.clone().into());
        }
        if !self.driver_info.is_empty() {
            map.insert("driver_info".into(), self.driver_info.clone().into());
        }
        scope.set_context("gpu", sentry::protocol::Context::Other(map));
    }
}

/// Records the chosen GPU adapter so Sentry events (including [`gpu_lost`] and panics) identify
/// the backend, chip and driver.
pub fn set_gpu_info(info: &wgpu::AdapterInfo) {
    let gpu = GpuInfo::from_adapter(info);
    if let Ok(mut slot) = GPU_INFO.lock() {
        *slot = Some(gpu.clone());
    }
    sentry::configure_scope(|scope| gpu.apply(scope));
}

/// Whether this build can send crash reports.
pub fn available() -> bool {
    DSN.is_some_and(|dsn| !dsn.trim().is_empty())
}

/// Starts Sentry (builds with a DSN), and sends the native crash reports not sent yet if the user
/// said yes. Once, on the main thread, after Turu's panic hook is installed (Sentry's runs first).
pub fn start() {
    // `TURU_TEST_PANIC=1` panics on a thread of its own 10 s after the start, to test the
    // reports (a dev build carries on; a release build closes, as on a real panic). Before the
    // DSN check, so it also tests the crash file and message of builds without one.
    if std::env::var_os("TURU_TEST_PANIC").is_some() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(10));
            panic!("TURU_TEST_PANIC: a test panic");
        });
    }
    let Some(dsn) = DSN.filter(|_| available()) else {
        return;
    };
    let consented = turu_bot::paths::Paths::new()
        .load_settings()
        .and_then(|settings| settings.send_crash_reports)
        == Some(true);
    ENABLED.store(consented, Ordering::SeqCst);
    let mut options = sentry::ClientOptions::default();
    options.dsn = dsn.trim().parse().ok();
    options.release = Some(Cow::Owned(format!("turu-desktop@{}", turu::VERSION)));
    options.environment = Some(Cow::Borrowed(if cfg!(debug_assertions) { "debug" } else { "release" }));
    options.send_default_pii = false;
    options.before_send = Some(Arc::new(|event| {
        if !ENABLED.load(Ordering::SeqCst) {
            return None;
        }
        Some(scrub(event))
    }));
    let _ = CLIENT.set(sentry::init(options));
    if consented {
        tracing::info!("Crash reports: on");
        std::thread::spawn(send_pending);
    }
}

/// The user's answer (Options > Application, or the question): applied at once.
pub fn set_enabled(on: bool) {
    if !available() || ENABLED.swap(on, Ordering::SeqCst) == on {
        return;
    }
    tracing::info!("Crash reports: {}", if on { "on" } else { "off" });
    if on {
        std::thread::spawn(send_pending);
    }
}

/// Without the computer's name, and with the home folder's path (which holds the user's name)
/// replaced with `~` wherever it appears: messages, loaded libraries' paths, attachments' names.
fn scrub(mut event: sentry::protocol::Event<'static>) -> sentry::protocol::Event<'static> {
    event.server_name = None;
    let Some(home) = dirs::home_dir() else {
        return event;
    };
    // The path as it appears in JSON (Windows' backslashes escaped), without the quotes.
    let Ok(quoted) = serde_json::to_string(&home.to_string_lossy()) else {
        return event;
    };
    let escaped = &quoted[1..quoted.len() - 1];
    if escaped.len() < 3 {
        return event;
    }
    match serde_json::to_string(&event) {
        Ok(json) if json.contains(escaped) => serde_json::from_str(&json.replace(escaped, "~")).unwrap_or(event),
        _ => event,
    }
}

/// `text` with the home folder's path replaced with `~`.
fn scrub_text(text: &str) -> String {
    match dirs::home_dir() {
        Some(home) if home.as_os_str().len() >= 3 => text.replace(&*home.to_string_lossy(), "~"),
        _ => text.to_owned(),
    }
}

/// `crash/native-<time>-<pid>.txt`, from the crash handler: the first line says what crashed
/// (the crash notice shows it), then the details, added in parts. [`send_pending`] sends it at
/// the next start. Mugetsu 2.0.0 (its crash.txt): each part is on disk before the next step, as
/// the next step can hang (symbols looked up while Windows unloads DLLs) or the process can end
/// (another thread's normal exit): the record first, then the stack as module and offset, then
/// the symbolized one.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct NativeReport {
    file: Option<std::fs::File>,
    path: Option<PathBuf>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl NativeReport {
    /// Creates the report with its summary and first details.
    pub fn create(summary: &str, details: &str) -> Self {
        let dir = turu_bot::paths::Paths::new().crash_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = report_path(&dir, NATIVE_PREFIX);
        let file = std::fs::File::create(&path).ok();
        let mut report = Self {
            path: file.is_some().then_some(path),
            file,
        };
        report.add(&report_head(summary));
        report.add(details);
        report
    }

    /// Adds `text` (a line break after it) and waits until it is on disk.
    pub fn add(&mut self, text: &str) {
        use std::io::Write as _;
        if let Some(file) = &mut self.file {
            let _ = file.write_all(format!("{text}\n").as_bytes());
            let _ = file.sync_all();
        }
    }

    /// Where the report is, if it could be written.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// `crash/panic-<time>-<pid>.txt`, written now, from the panic hook (a release build aborts
/// right after it): where the report went, if it could be written.
pub fn write_panic_report(summary: &str, details: &str) -> Option<PathBuf> {
    write_report_in(
        &turu_bot::paths::Paths::new().crash_dir(),
        PANIC_PREFIX,
        summary,
        details,
    )
}

/// A report named after the time and this process (two clients crashing in the same second, as
/// a driver reset makes them, would otherwise share a name).
fn write_report_in(dir: &Path, prefix: &str, summary: &str, details: &str) -> Option<PathBuf> {
    let report = format!("{}\n{details}\n", report_head(summary));
    let _ = std::fs::create_dir_all(dir);
    let path = report_path(dir, prefix);
    std::fs::write(&path, report).ok().map(|()| path)
}

/// A report's name in `dir`: `<prefix><time>-<pid>.txt`.
fn report_path(dir: &Path, prefix: &str) -> PathBuf {
    let now = chrono::Local::now();
    dir.join(format!(
        "{prefix}{}-{}.txt",
        now.format("%F_%H-%M-%S"),
        std::process::id()
    ))
}

/// A report's first lines: the summary, Turu's version and the time.
fn report_head(summary: &str) -> String {
    format!(
        "{summary}\n\nTuru {}\n{}",
        turu::VERSION,
        chrono::Local::now().to_rfc3339()
    )
}

/// Formats process and video memory for a [`gpu_lost`] Sentry breadcrumb.
fn format_memory_breadcrumb((working_set_mb, commit_mb): (u64, u64), vram: Option<(u64, u64)>) -> String {
    match vram {
        Some((budget, usage)) => format!(
            "working set {working_set_mb} MB, commit {commit_mb} MB, VRAM {} / {} MB",
            usage >> 20,
            budget >> 20
        ),
        None => format!("working set {working_set_mb} MB, commit {commit_mb} MB"),
    }
}

/// The GPU dropped the device (a driver reset, or out of memory): Turu keeps running without a
/// picture. A warning of its own, one issue whatever the driver's message (TURU-DESKTOP-5: two
/// clients panicked on the same reset).
pub fn gpu_lost(why: &str) {
    let gpu = GPU_INFO.lock().ok().and_then(|slot| slot.clone());
    let mem = format_memory_breadcrumb(crate::mugetsu::process_memory_mb(), crate::mugetsu::video_memory());
    sentry::with_scope(
        |scope| {
            scope.set_tag("gpu", "lost");
            if let Some(gpu) = &gpu {
                gpu.apply(scope);
            }
            scope.set_fingerprint(Some(["gpu-lost"].as_slice()));
        },
        || {
            sentry::add_breadcrumb(sentry::Breadcrumb {
                category: Some("memory".into()),
                level: sentry::Level::Warning,
                message: Some(mem),
                ..Default::default()
            });
            sentry::capture_message(
                &scrub_text(&format!("The GPU stopped working: {why}")),
                sentry::Level::Warning,
            )
        },
    );
}

/// The native crash reports in `dir` not sent yet, oldest first; marks them sent.
fn take_unsent_in(dir: &Path) -> Vec<turu_frontend::crash_reports::Report> {
    let sent_file = dir.join(SENT_FILE);
    let sent = std::fs::read_to_string(&sent_file).unwrap_or_default();
    let sent: Vec<&str> = sent.lines().collect();
    let mut unsent: Vec<_> = turu_frontend::crash_reports::list_in(dir)
        .into_iter()
        .filter(|r| r.name.starts_with(NATIVE_PREFIX) && !sent.contains(&r.name.as_str()))
        .collect();
    if unsent.is_empty() {
        return unsent;
    }
    unsent.reverse();
    // Only names still in the folder, so the file doesn't grow forever.
    let mut names: Vec<String> = turu_frontend::crash_reports::list_in(dir)
        .into_iter()
        .map(|r| r.name)
        .filter(|name| sent.contains(&name.as_str()))
        .collect();
    names.extend(unsent.iter().map(|r| r.name.clone()));
    if let Err(e) = std::fs::write(&sent_file, names.join("\n")) {
        tracing::warn!("Couldn't write {}: {e}", sent_file.display());
    }
    unsent
}

/// Sends the native crash reports not sent yet, with the report attached. Blocks until they're
/// sent (a few seconds at most): run it on a thread of its own.
fn send_pending() {
    if !ENABLED.load(Ordering::SeqCst) {
        return;
    }
    let reports = take_unsent_in(&turu_bot::paths::Paths::new().crash_dir());
    if reports.is_empty() {
        return;
    }
    for report in &reports {
        let text = std::fs::read_to_string(&report.path).unwrap_or_default();
        sentry::with_scope(
            |scope| {
                scope.set_tag("crash", "native");
                scope.add_attachment(sentry::protocol::Attachment {
                    buffer: scrub_text(&text).into_bytes(),
                    filename: report.name.clone(),
                    content_type: Some("text/plain".to_owned()),
                    ..Default::default()
                });
            },
            || sentry::capture_message(&scrub_text(&report.summary), sentry::Level::Fatal),
        );
    }
    if let Some(client) = sentry::Hub::main().client() {
        client.flush(Some(std::time::Duration::from_secs(10)));
    }
    tracing::info!("Sent {} crash report(s)", reports.len());
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("turu-crash-uploads-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn native_reports_are_sent_once() {
        let dir = folder("once");
        write_report_in(
            &dir,
            NATIVE_PREFIX,
            "Turu crashed: exception 0xC0000005 in igvk64.dll",
            "at offset 0x10",
        )
        .unwrap();
        // Sentry's panic hook sent the panic already.
        write_report_in(&dir, PANIC_PREFIX, "Turu crashed (a panic)", "").unwrap();
        let first = take_unsent_in(&dir);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].summary, "Turu crashed: exception 0xC0000005 in igvk64.dll");
        assert!(take_unsent_in(&dir).is_empty());
        // The crash list doesn't show the record of what was sent.
        assert_eq!(turu_frontend::crash_reports::list_in(&dir).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_home_folder_is_left_out() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let path = home.join("Turu").join("turu.exe");
        let mut event = sentry::protocol::Event {
            message: Some(format!("crashed in {}", path.display())),
            server_name: Some("Someones-Laptop".into()),
            ..Default::default()
        };
        event = scrub(event);
        let message = event.message.unwrap();
        assert!(!message.contains(&*home.to_string_lossy()), "{message}");
        assert!(message.starts_with("crashed in ~"), "{message}");
        assert_eq!(event.server_name, None);
    }

    #[test]
    fn memory_breadcrumb_formats_with_and_without_vram() {
        assert_eq!(
            format_memory_breadcrumb((412, 580), Some((2048 << 20, 1200 << 20))),
            "working set 412 MB, commit 580 MB, VRAM 1200 / 2048 MB"
        );
        assert_eq!(
            format_memory_breadcrumb((412, 580), None),
            "working set 412 MB, commit 580 MB"
        );
    }
}
