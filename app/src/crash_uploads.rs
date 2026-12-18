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

/// Anonymous installation UUID stored inside the crash folder (hidden from the crash list),
/// created only when the user has enabled crash reporting.
const INSTALL_ID_FILE: &str = ".sentry-id";

/// Whether the user said yes: events are dropped while it's false.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Sentry's client, alive for the whole process.
static CLIENT: OnceLock<sentry::ClientInitGuard> = OnceLock::new();

/// The active graphics adapter's metadata, attached to Sentry scopes and [`gpu_lost`] reports.
static GPU_INFO: Mutex<Option<GpuInfo>> = Mutex::new(None);

/// The active anonymous installation UUID while crash reporting is enabled, applied by [`scrub`]
/// so events from every thread carry it even when toggled mid-session.
static INSTALL_USER_ID: Mutex<Option<String>> = Mutex::new(None);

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
        apply_install_user(true);
        tracing::info!("Crash reports: on");
        std::thread::spawn(send_pending);
    }
}

/// The user's answer (Options > Application, or the question): applied at once.
pub fn set_enabled(on: bool) {
    if !available() || ENABLED.swap(on, Ordering::SeqCst) == on {
        return;
    }
    apply_install_user(on);
    tracing::info!("Crash reports: {}", if on { "on" } else { "off" });
    if on {
        std::thread::spawn(send_pending);
    }
}

/// Generates a random RFC 4122 version 4 UUID as lowercase `xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`.
fn generate_uuid_v4() -> String {
    let mut bytes = rand::random::<[u8; 16]>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Whether `s` has the 36-character lowercase hex-and-hyphens UUID shape.
fn is_valid_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(i, &b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
    })
}

/// Reads a valid anonymous install UUID from `path`, if present.
fn read_install_id(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    is_valid_uuid(trimmed).then(|| trimmed.to_owned())
}

/// Persists `id` into `dir/.sentry-id` without clobbering a valid ID written concurrently by a
/// sibling process (e.g. another process tab starting at the same time). Returns the winning ID.
fn persist_install_id_in(dir: &Path, path: &Path, id: String) -> String {
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!("Couldn't create {}: {e}", dir.display());
        return id;
    }
    let nonce: u64 = rand::random();
    let tmp = dir.join(format!("{INSTALL_ID_FILE}.{}-{nonce:016x}.tmp", std::process::id()));
    let contents = format!("{id}\n");
    if std::fs::write(&tmp, &contents).is_ok() {
        // Atomic link-without-clobber: succeeds only if `path` does not exist yet, publishing the
        // full 37-byte file with no 0-byte window.
        if std::fs::hard_link(&tmp, path).is_ok() {
            let _ = std::fs::remove_file(&tmp);
            return id;
        }
        // `hard_link` failed: either a sibling process just created `path`, a corrupt file was
        // already on disk, or the filesystem does not support hard links. Adopt a valid ID if one
        // is now present.
        if let Some(existing) = read_install_id(path) {
            let _ = std::fs::remove_file(&tmp);
            return existing;
        }
        // Existing file is corrupt/empty, or hard links are unsupported: atomically replace it.
        if std::fs::rename(&tmp, path).is_ok() {
            return id;
        }
        let _ = std::fs::remove_file(&tmp);
    }
    if let Some(existing) = read_install_id(path) {
        return existing;
    }
    if let Err(e) = std::fs::write(path, &contents) {
        tracing::warn!("Couldn't write {}: {e}", path.display());
    }
    id
}

/// Reads the anonymous install UUID from `dir/.sentry-id`, or creates and persists a new one if
/// the file is missing, empty or corrupt.
fn load_or_create_install_id_in(dir: &Path) -> String {
    let path = dir.join(INSTALL_ID_FILE);
    if let Some(existing) = read_install_id(&path) {
        return existing;
    }
    persist_install_id_in(dir, &path, generate_uuid_v4())
}

/// Sets Sentry's user scope and [`INSTALL_USER_ID`] to the anonymous install ID when crash
/// reporting is enabled, or clears them when disabled. Never touches `.sentry-id` on disk while
/// disabled.
fn apply_install_user(enabled: bool) {
    let user_id = enabled.then(|| load_or_create_install_id_in(&turu_bot::paths::Paths::new().crash_dir()));
    if let Ok(mut slot) = INSTALL_USER_ID.lock() {
        *slot = user_id.clone();
    }
    let make_user = || {
        user_id.as_ref().map(|id| sentry::User {
            id: Some(id.clone()),
            ..Default::default()
        })
    };
    sentry::Hub::main().configure_scope(|scope| scope.set_user(make_user()));
    sentry::configure_scope(|scope| scope.set_user(make_user()));
}

/// Without the computer's name, without any user fields other than the anonymous install ID, and
/// with the home folder's path (which holds the user's name) replaced with `~` wherever it
/// appears: messages, loaded libraries' paths, attachments' names.
fn scrub(event: sentry::protocol::Event<'static>) -> sentry::protocol::Event<'static> {
    let install_id = INSTALL_USER_ID.lock().ok().and_then(|slot| slot.clone());
    scrub_with_user(event, install_id.as_deref())
}

fn scrub_with_user(
    mut event: sentry::protocol::Event<'static>,
    install_id: Option<&str>,
) -> sentry::protocol::Event<'static> {
    event.server_name = None;
    event.user = install_id.map(|id| sentry::User {
        id: Some(id.to_owned()),
        ..Default::default()
    });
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
    #[cfg(windows)]
    crate::windows::record_dx12_gpu_loss(gpu.as_ref().map(|g| g.vendor));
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

    #[test]
    fn install_id_is_valid_uuid_v4_and_persists() {
        let dir = folder("install-id");
        let id = load_or_create_install_id_in(&dir);
        assert!(is_valid_uuid(&id), "invalid UUID: {id}");
        assert_eq!(id.as_bytes()[14], b'4', "expected RFC 4122 version 4: {id}");
        assert!(
            matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'),
            "expected RFC 4122 variant: {id}"
        );
        assert!(dir.join(INSTALL_ID_FILE).is_file());
        // Persists across reloads and stays hidden from the crash report list.
        assert_eq!(load_or_create_install_id_in(&dir), id);
        assert!(turu_frontend::crash_reports::list_in(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_id_regenerates_when_empty_or_corrupt() {
        let dir = folder("install-id-corrupt");
        let path = dir.join(INSTALL_ID_FILE);

        std::fs::write(&path, "").unwrap();
        let id1 = load_or_create_install_id_in(&dir);
        assert!(is_valid_uuid(&id1), "invalid UUID after empty file: {id1}");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), id1);

        std::fs::write(&path, "not-a-valid-uuid\n").unwrap();
        let id2 = load_or_create_install_id_in(&dir);
        assert!(is_valid_uuid(&id2), "invalid UUID after corrupt file: {id2}");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), id2);

        // Uppercase UUID is rejected and regenerated in lowercase.
        std::fs::write(&path, "550E8400-E29B-41D4-A716-446655440000\n").unwrap();
        let id3 = load_or_create_install_id_in(&dir);
        assert!(is_valid_uuid(&id3), "invalid UUID after uppercase file: {id3}");
        assert_ne!(id3, "550E8400-E29B-41D4-A716-446655440000");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), id3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_id_adopts_preexisting_winner_without_clobbering() {
        let dir = folder("install-id-race");
        let path = dir.join(INSTALL_ID_FILE);
        let winner = "550e8400-e29b-41d4-a716-446655440000";
        let loser = "660f9511-f3ac-42e5-b827-557766551111";

        // Simulate a sibling process winning the creation race just before `persist_install_id_in`.
        std::fs::write(&path, format!("{winner}\n")).unwrap();
        let chosen = persist_install_id_in(&dir, &path, loser.to_owned());
        assert_eq!(chosen, winner);
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), winner);
        // No stray temporary files left behind.
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        // Concurrent creation across multiple threads converges on one valid UUID.
        let _ = std::fs::remove_file(&path);
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    load_or_create_install_id_in(&dir)
                })
            })
            .collect();
        let ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(is_valid_uuid(&ids[0]));
        assert!(ids.iter().all(|id| id == &ids[0]));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), ids[0]);
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrub_with_user_populates_strips_pii_and_clears_when_disabled() {
        let id = "550e8400-e29b-41d4-a716-446655440000";

        // Populates missing `event.user` when enabled (e.g. event from another thread).
        let missing_user = scrub_with_user(sentry::protocol::Event::default(), Some(id));
        let user = missing_user.user.expect("install id should populate user");
        assert_eq!(user.id.as_deref(), Some(id));
        assert_eq!(user.username, None);
        assert_eq!(user.email, None);
        assert_eq!(user.ip_address, None);

        // Strips PII fields from an existing `event.user` and enforces the active install ID.
        let with_pii = sentry::protocol::Event {
            user: Some(sentry::User {
                id: Some("stale-id".to_owned()),
                username: Some("Questwalker".to_owned()),
                email: Some("questwalker@example.com".to_owned()),
                ip_address: Some(sentry::protocol::IpAddress::Auto),
                ..Default::default()
            }),
            ..Default::default()
        };
        let scrubbed = scrub_with_user(with_pii, Some(id));
        let user = scrubbed.user.expect("anonymous user id should be preserved");
        assert_eq!(user.id.as_deref(), Some(id));
        assert_eq!(user.username, None);
        assert_eq!(user.email, None);
        assert_eq!(user.ip_address, None);

        // Clears `event.user` completely to `None` when disabled (no stale or empty `User {}`).
        let with_stale = sentry::protocol::Event {
            user: Some(sentry::User {
                id: Some(id.to_owned()),
                username: Some("Questwalker".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let cleared = scrub_with_user(with_stale, None);
        assert_eq!(cleared.user, None);
    }
}
