//! Process tabs (docs/TAB_PROCESSES_PROPOSAL.md, M3): each tab in a slot, a foreground service in a
//! process of its own (`SlotService.kt`: `Slot1Service` ... `Slot20Service` in `:c1` ... `:c20`). While
//! they're on (unless `turu-process-tabs.txt` in the data folder says `off`:
//! `turu_frontend::slots::switched_on`), the activity's process runs no engine: it's the
//! shell (`SlotShell.kt`, `slot_shell.rs`). These are a slot process's side: the engine's start
//! from the slot's record (`turu_frontend::slots`), the surface handed over and taken back,
//! touches, the shell's messages (keys among them), and the slot's notification.

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JObject, JString};
use jni::sys::jint;
use jni::{Env, EnvUnowned, JavaVM};
use ndk::native_window::NativeWindow;
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use turu_bot::accounts::SecretStore;
use turu_egui::gui::turu::native_field::Contents;
use turu_frontend::background_audio::BackgroundHold;
use turu_frontend::idle_kills::Doing;
use turu_frontend::shell::{FieldId, ToClient, ToShell};
use turu_frontend::slots::SlotRecord;
use turu_frontend::turu;

use crate::input::Touch;
use crate::java::{SlotService, TuruService};

/// This process's slot (from 1, `turu_frontend::slots::POOL` at most), in a slot process.
static SLOT: OnceLock<u32> = OnceLock::new();
/// The slot process's JVM, for calls into `SlotService`.
static VM: OnceLock<JavaVM> = OnceLock::new();
/// The activity's density, which a slot process has no activity to ask (`draw_in`).
static DENSITY: Mutex<f32> = Mutex::new(1.0);
/// Whether [`start_link`] has finished engine initialization and published the control API.
static ENGINE_READY: AtomicBool = AtomicBool::new(false);
/// The slot's control API (its address and token), for its hello to the shell once ready.
static API: Mutex<Option<(String, String)>> = Mutex::new(None);
/// The token [`args`] made for it, until [`start_api`].
static TOKEN: Mutex<Option<String>> = Mutex::new(None);
/// Whether the app is currently on screen, as reported by `SlotService`.
static APP_ON_SCREEN: AtomicBool = AtomicBool::new(false);
/// The slot status thread, unparked when screen visibility or background audio mode changes.
static STATUS_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

/// How long this process has been in the background with its wake lock held.
static BACKGROUND_HOLD: Mutex<BackgroundHold> = Mutex::new(BackgroundHold::new());

/// `work` on [`BACKGROUND_HOLD`] with the time since boot, read under its lock so times only go up.
/// `None` where the phone doesn't say the time.
fn background_hold<T>(work: impl FnOnce(&mut BackgroundHold, u64) -> T) -> Option<T> {
    let mut hold = BACKGROUND_HOLD.lock().unwrap_or_else(|e| e.into_inner());
    crate::memory::boot_ms().map(|now| work(&mut hold, now))
}

/// Whether the app is currently on screen.
pub(crate) fn app_on_screen() -> bool {
    APP_ON_SCREEN.load(Ordering::Acquire)
}

/// Wakes the slot status thread immediately so background silent audio reacts without waiting
/// for the next poll interval.
pub(crate) fn wake_status_thread() {
    if let Some(thread) = STATUS_THREAD.get() {
        thread.unpark();
    }
}

/// This process's slot, in a slot process.
pub(crate) fn slot() -> Option<u32> {
    SLOT.get().copied()
}

/// The activity's density, as the slot was told it with the surface.
pub(crate) fn density() -> f32 {
    *DENSITY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The Keystore's name for the password slot `slot` logs in with, when Accounts doesn't keep it
/// (no AQW name starts with `@`).
pub(crate) fn password_key(slot: u32) -> String {
    format!("@slot:{slot}")
}

/// The slot's startup flags: the app's own from `turu-args.txt`, its record's, the login's password (Accounts', else the shell's copy
/// for this slot), and a control API of its own on a free local port ([`start_api`]). Without `login` (held after
/// kills for memory, `memory_kills`), no password, and its script or playlist loaded, not run.
pub(crate) fn args(root: &Path, slot: u32, login: bool) -> Vec<OsString> {
    let record = SlotRecord::read(&turu_frontend::slots::dir(root), slot).unwrap_or_else(|| {
        tracing::warn!("Slot {slot}: no record; at the login screen");
        SlotRecord::default()
    });
    // The app's own flags (graphics, logs) from turu-args.txt, then the tab's.
    let (_, _, app) = turu_frontend::slots::split_args(&crate::args_lines(root));
    // An older version's record can hold some of the app's: turu-args.txt's count, also once
    // they're taken out of it.
    let (tab, _, _) = turu_frontend::slots::split_args(&record.args);
    let tab = if login {
        tab
    } else {
        turu_frontend::memory_kills::held_args(&tab)
    };
    let mut args: Vec<OsString> = app.iter().chain(&tab).map(OsString::from).collect();
    if let Some(username) = record.username().filter(|_| login) {
        let password = turu_bot::accounts::password(username)
            .ok()
            .flatten()
            .or_else(|| {
                crate::storage::KeystoreStore
                    .get(&password_key(slot))
                    .ok()
                    .flatten()
            });
        match password {
            Some(password) => args.extend(["--password".into(), password.into()]),
            None => tracing::info!(
                "Slot {slot}: no saved password for {username}; log in on the game's screen"
            ),
        }
    }
    // The last process's: nothing listens there any more.
    turu_frontend::slots::SlotAddress::remove(&turu_frontend::slots::dir(root), slot);
    let token = match turu_bot::control_api::new_token() {
        Ok(token) => token,
        Err(e) => crate::fatal_slot_init(&format!("Couldn't make the control API's token: {e}")),
    };
    args.push("--api=127.0.0.1:0".into());
    // SAFETY: read with the startup flags, before the engine starts any thread of Turu's
    // (`engine`); the process's other threads (Java's) don't read Turu's environment.
    unsafe { std::env::set_var("TURU_API_TOKEN", &token) };
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(token);
    args
}

/// Starts the slot's control API, and says where it is once it listens there. The shell's pages
/// are drawn from it, and it takes the slot for up by it (`SlotRecovery`), so a slot without one
/// ends here, with why, rather than being "Starting tab…" for good.
pub(crate) fn start_api(root: &Path, slot: u32) {
    let address = match turu::start_api() {
        Some(Ok(address)) => address.to_string(),
        Some(Err(e)) => crate::fatal_slot_init(&format!("Couldn't start the control API: {e}")),
        None => crate::fatal_slot_init("Couldn't start the control API: no address for it"),
    };
    let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    let token = token.unwrap_or_default();
    // For the slot that runs the web monitor, when no shell lists the slots.
    let file = turu_frontend::slots::SlotAddress {
        api: address.clone(),
        token: token.clone(),
    };
    if let Err(e) = file.write(&turu_frontend::slots::dir(root), slot) {
        tracing::warn!("Slot {slot}: couldn't write where its control API is: {e}");
    }
    *API.lock().unwrap_or_else(|e| e.into_inner()) = Some((address, token));
}

/// Once the engine runs in a slot: its tab requests and status go to the shell, and its
/// notification follows the tab.
pub(crate) fn start_link(root: &Path) {
    // Android's Compose shell (`PromptsHost`) always owns prompts from frame 0; tell egui before
    // the first draw so it never flashes a duplicate crash modal while PromptsPanel connects.
    turu_frontend::models::prompts::set_native_host(true);
    turu_frontend::client_link::install(std::sync::Arc::new(to_shell), || true);
    // Delegate update checks and installs to the Android shell process so they keep working
    // even when Ruffle slots are crash-looping.
    turu::set_update_requests(Box::new(|request| match request {
        turu::UpdateRequest::Check => to_shell(ToShell::CheckUpdates),
        turu::UpdateRequest::Install { on_quit } => to_shell(ToShell::InstallUpdate { on_quit }),
    }));
    // The other slots, from their files (each rewritten when its slot starts: the shell's last list
    // goes stale when the shell dies and a slot restarts on a new port), named as the shell's list
    // names them.
    let dir = turu_frontend::slots::dir(root);
    let me = slot().unwrap_or(0);
    turu::set_peer_source(Box::new(move || {
        let named = turu::shell_peers();
        let mut peers = turu_frontend::slots::peers_from_files(&dir, me);
        for peer in &mut peers {
            if let Some(listed) = named.iter().find(|listed| listed.id == peer.id) {
                peer.label.clone_from(&listed.label);
            }
        }
        peers
    }));
    // One slot runs the web monitor (the shell process owns update checks).
    turu::start_monitor_election();
    // Engine initialization has succeeded: from now on hello() includes the control API so the
    // shell's SlotRecovery treats this slot as ready and resets its retry budget.
    ENGINE_READY.store(true, Ordering::Release);
    turu_frontend::init_failures::clear(&crash_dir(root), me);
    // A shell that bound while the engine started up got a hello without the control API.
    hello();
    start_status(root.to_path_buf());
}

/// Says hello to the shell (dropped while none is bound), with the control API once the engine
/// finished initializing ([`ENGINE_READY`]).
fn hello() {
    let api = ENGINE_READY
        .load(Ordering::Acquire)
        .then(|| API.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .flatten();
    to_shell(ToShell::Hello {
        token: String::new(),
        pid: std::process::id(),
        version: turu::VERSION.to_owned(),
        api: api.as_ref().map(|(address, _)| address.clone()),
        api_token: api.map(|(_, token)| token),
    });
}

/// Puts `text` on the clipboard (`SlotService.copyText`).
pub(crate) fn copy_text(text: &str) {
    with_service(|env| {
        let text = env.new_string(text)?;
        SlotService::copy_text(env, &text)
    });
}

/// The clipboard's text (`SlotService.clipText`).
pub(crate) fn clip_text() -> Option<String> {
    let vm = VM.get()?;
    crate::attach(vm, |env: &mut Env| {
        let text = SlotService::clip_text(env)?;
        crate::storage::optional_string(env, text.into())
    })
    .inspect_err(|e| tracing::warn!("Slot {:?}: couldn't read the clipboard: {e}", slot()))
    .ok()
    .flatten()
}

/// Sends a message to the shell, when one is bound (`SlotService.toShell`).
pub(crate) fn to_shell(message: ToShell) {
    let Ok(json) = serde_json::to_string(&message) else {
        return;
    };
    with_service(|env| {
        let json = env.new_string(&json)?;
        SlotService::to_shell(env, &json)
    });
}

/// Runs `work` with `SlotService`'s class on this thread; false before the slot started or if
/// the JNI call failed.
fn with_service(work: impl FnOnce(&mut Env) -> jni::errors::Result<()>) -> bool {
    let Some(vm) = VM.get() else {
        return false;
    };
    match crate::attach(vm, work) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("Slot {:?}: couldn't reach SlotService: {e}", slot());
            false
        }
    }
}

/// Expected interval between notification/status polls in [`start_status`].
const STATUS_POLL: Duration = Duration::from_secs(2);
/// Waits [`STATUS_POLL`], less when [`wake_status_thread`] interrupts it; answers how long this
/// process was frozen meanwhile, if it was. On `CLOCK_BOOTTIME`, which counts CPU suspend and Doze.
fn sleep_poll() -> Option<Duration> {
    background_hold(BackgroundHold::begin_poll);
    std::thread::park_timeout(STATUS_POLL);
    let stretch = background_hold(|hold, now| hold.longest(now))?;
    turu_frontend::background_audio::freeze(stretch, STATUS_POLL)
}

/// The slot's notification (with its Pause, Stop or Start) and wake lock, every 2 s when they
/// changed: the CPU stays awake while the tab has active background work or is relogging. Also
/// drives the background silent audio keep-alive stream and writes the tabs log for crash reports.
fn start_status(root: std::path::PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("Turu Slot Status".into())
        .spawn(move || {
            let _ = STATUS_THREAD.set(std::thread::current());
            let mut shown: Option<crate::notify::Status> = None;
            let mut keep_alive_audio = crate::audio::SilentKeepAlive::new();
            let crash_dir = turu_frontend::crash_reports::dir();
            loop {
                // The tabs log, for a crash report from this slot (as the app's service wrote it).
                turu_frontend::tabs_log::record(&crash_dir);
                let now = crate::notify::status();
                let awake = now.awake;
                note_doing(&root, awake);
                if shown.as_ref() != Some(&now) {
                    let delivered = with_service(|env| {
                        let title = env.new_string(&now.title)?;
                        let text = env.new_string(&now.text)?;
                        SlotService::status(
                            env,
                            &title,
                            &text,
                            now.running,
                            now.paused,
                            now.startable,
                            now.awake,
                            now.held,
                        )
                    });
                    if delivered {
                        shown = Some(now);
                    }
                }
                let want_audio = turu_frontend::background_audio::should_play_silent_audio(
                    app_on_screen(),
                    awake,
                    || crate::background_audio_mode(&root),
                    crate::is_transsion_oem,
                    || turu_frontend::background_audio::freeze_seen(&root),
                );
                // Every time: it also stops the stream when the app is back on screen.
                keep_alive_audio.sync(want_audio);
                if let Some(paused_for) = sleep_poll() {
                    let secs = paused_for.as_secs();
                    let message = format!(
                        "Process was paused/frozen by Android for {secs} s despite wake lock. Set Turu's battery usage to Unrestricted in Android settings.",
                    );
                    tracing::warn!("Slot {:?}: {message}", slot());
                    turu::bot().logs.debug.push(message.clone());
                    crate::notify::breadcrumb("freeze", &message);
                    turu_frontend::background_audio::note_freeze(&root);
                    turu_frontend::models::rail::note_background_freeze(secs);
                }
            }
        });
    if let Err(e) = spawned {
        tracing::error!(
            "Slot {:?}: couldn't start the notification updates: {e}",
            slot()
        );
    }
}

/// `SlotService.nativeOnScreen(on)`: updates whether the app is on screen and wakes the status
/// thread so background silent audio stops or starts immediately.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeOnScreen<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: jni::sys::jboolean,
) {
    APP_ON_SCREEN.store(on, Ordering::Release);
    background_hold(|hold, now| hold.set_on_screen(on, now));
    wake_status_thread();
}

/// `SlotService.nativeWakeLock(held)`: whether the slot's wake lock is really held, each time that
/// changed (the status asks for it; the main thread acquires it when it gets to it).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeWakeLock<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    held: jni::sys::jboolean,
) {
    background_hold(|hold, now| hold.set_lock_held(held, now));
}

pub(crate) fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn crash_dir(root: &Path) -> std::path::PathBuf {
    turu_bot::paths::Paths {
        root: root.to_owned(),
    }
    .crash_dir()
}

/// Whether slot `slot`, whose process last ended as `(time_ms, reason, status)`, may come back by
/// itself: not when the phone keeps killing it while it does nothing (`turu_frontend::idle_kills`).
fn idle_may_restart(root: &Path, slot: u32, (time, reason, status): (i64, i32, i32)) -> bool {
    let any_kill = crate::args_lines(root)
        .iter()
        .any(|line| line.trim() == "--test-memory-kills");
    let for_memory = turu_frontend::memory_kills::memory_kill(
        reason,
        status,
        crate::memory::phone_low(),
        any_kill,
    );
    let kill = u64::try_from(time).ok().filter(|time| {
        *time > 0 && !for_memory && turu_frontend::idle_kills::killed_by_phone(reason, status)
    });
    turu_frontend::idle_kills::may_restart(&crash_dir(root), slot, kill, now_ms())
}

/// What the slot is doing, kept for its next start (`turu_frontend::idle_kills`).
static DOING: Mutex<Option<Doing>> = Mutex::new(None);

/// The engine starts with `args`: a login among them is under way.
pub(crate) fn note_start(root: &Path, slot: u32, args: &[OsString]) {
    let doing = if turu_frontend::restart::logs_in_and_runs(args) {
        Doing::ToRun
    } else if turu_frontend::restart::logs_in(args) {
        Doing::LoggingIn { since: now_ms() }
    } else {
        Doing::Nothing
    };
    turu_frontend::idle_kills::note_doing(&crash_dir(root), slot, doing);
    *DOING.lock().unwrap_or_else(|e| e.into_inner()) = Some(doing);
}

/// Notes what the slot does now, when that changed. `awake`: something runs or relogs.
fn note_doing(root: &Path, awake: bool) {
    let mut doing = DOING.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(slot), Some(before)) = (slot(), *doing) else {
        return;
    };
    let now = before.next(awake || turu::bot().state.lock().in_game);
    if now != before {
        turu_frontend::idle_kills::note_doing(&crash_dir(root), slot, now);
        *doing = Some(now);
    }
}

/// `SlotService.nativeMayStart(filesDir, slot, exitTime, exitReason, exitStatus)`: whether a start
/// nobody asked for may run the engine (`turu_frontend::init_failures`, `idle_kills`), given how the
/// slot's process last ended (as `nativeStartSlot` has it). Before anything of the engine's is set
/// up, but for the data folder: Quit Turu in a slot without an engine needs it (`restart::quit`).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeMayStart<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files_dir: JString<'local>,
    slot: jint,
    exit_time: jni::sys::jlong,
    exit_reason: jint,
    exit_status: jint,
) -> jni::sys::jboolean {
    unowned_env
        .with_env(|env| -> jni::errors::Result<jni::sys::jboolean> {
            let root = std::path::PathBuf::from(files_dir.try_to_string(env)?);
            turu_bot::paths::set_default_root(root.clone());
            let slot = u32::try_from(slot).unwrap_or(0);
            // Both are asked: the second counts the kill.
            let failures =
                turu_frontend::init_failures::may_restart(&crash_dir(&root), slot, now_ms());
            let kills = idle_may_restart(&root, slot, (exit_time, exit_reason, exit_status));
            Ok(failures && kills)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotService.nativeStartSlot(context, filesDir, slot, exitTime, exitReason, exitStatus)`: starts
/// this slot process's engine; how its process last ended (Android's record; a time of 0 without
/// one, -1 where Android keeps none) for `memory_kills` and `gl_guard`.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeStartSlot<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    files_dir: JString<'local>,
    slot: jint,
    exit_time: jni::sys::jlong,
    exit_reason: jint,
    exit_status: jint,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            crate::init_logging();
            let _ = SLOT.set(slot as u32);
            crate::memory_kills::set_last_exit(exit_time, exit_reason, exit_status);
            let _ = VM.set(env.get_java_vm()?);
            crate::notify::set_slot_vm(env.get_java_vm()?);
            tracing::info!("Slot {slot}: process {}", std::process::id());
            crate::java::check(env, &jni::refs::LoaderContext::FromObject(&context));
            let context = env.new_local_ref(&context)?;
            if let Err(e) = rustls_platform_verifier::android::init_with_env(env, context) {
                log::error!("Couldn't set up certificate checks; HTTPS will fail: {e}");
            }
            let root = std::path::PathBuf::from(files_dir.try_to_string(env)?);
            if turu_frontend::idle_kills::started(&crash_dir(&root), slot as u32) {
                tracing::info!(
                    "Slot {slot}: asked to start; it was left down, as the phone kept killing it at the login screen"
                );
            }
            crate::start_engine(root);
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotService.nativeShellBound()`: a shell bound this slot: it says hello (with its control
/// API) and its status again.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeShellBound<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    hello();
    turu_frontend::client_link::resend_status();
}

/// `SlotService.nativeAskReady()`: the shell hasn't heard yet that the engine is up: it says so again
/// if it is. While it starts there's nothing new to say (a hello would have the shell send everything
/// again).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeAskReady<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    if ENGINE_READY.load(Ordering::Acquire) {
        hello();
        // What it said meanwhile may have been lost as well.
        turu_frontend::client_link::resend_status();
    }
}

/// `SlotService.nativeFromShell(json)`: a message from the shell (`turu_frontend::shell`).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeFromShell<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    json: JString<'local>,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            let json = json.try_to_string(env)?;
            match serde_json::from_str::<ToClient>(&json) {
                Ok(ToClient::Tabs {
                    tabs,
                    shown,
                    you,
                    rail_top,
                    native_rail,
                }) => {
                    turu_frontend::client_link::set_tabs(tabs, shown, you, rail_top, native_rail);
                    crate::run_on_engine(|_| crate::with_screen(|screen| screen.request_repaint()));
                }
                // The text fields above the keyboard are the shell's activity's.
                Ok(ToClient::FieldEdited {
                    field,
                    text,
                    start,
                    end,
                }) => match field {
                    FieldId::Game => crate::game_field::edited(text, start as usize, end as usize),
                    FieldId::Ui => crate::ui_field::edited(Contents {
                        text,
                        start: start as usize,
                        end: end as usize,
                    }),
                },
                Ok(ToClient::FieldEnter { field }) => match field {
                    FieldId::Game => crate::game_field::entered(),
                    FieldId::Ui => crate::ui_field::entered(),
                },
                Ok(ToClient::FieldClosed { field }) => match field {
                    FieldId::Game => crate::game_field::closed(),
                    FieldId::Ui => crate::ui_field::closed(),
                },
                Ok(ToClient::Insets {
                    keyboard,
                    cutout_left,
                    cutout_right,
                }) => {
                    // Read at each frame, as the activity's own are.
                    crate::ui::set_insets(keyboard, cutout_left, cutout_right);
                    crate::run_on_engine(|_| crate::with_screen(|screen| screen.request_repaint()));
                }
                // The answers to what the shell's activity did for this slot (a picker, the
                // installer), by the request's ID.
                Ok(ToClient::Answer { id, answer }) => {
                    turu_frontend::client_link::answered(id, answer);
                }
                // Keys the shell's activity got, read with its device's key map.
                Ok(ToClient::AndroidKey {
                    code,
                    down,
                    meta,
                    typed,
                    letter,
                }) => {
                    let read = crate::input::KeyRead {
                        code,
                        down,
                        meta,
                        typed,
                        letter,
                    };
                    if let Some(key) = read.key() {
                        crate::run_on_engine(move |player| {
                            crate::with_screen(|screen| screen.key(player, &key))
                        });
                    }
                }
                // The shell's rail hidden or shown: the game gets the room.
                Ok(ToClient::RailHidden { hidden }) => {
                    turu_egui::gui::turu::set_side_bar_hidden(hidden);
                    crate::run_on_engine(|_| crate::with_screen(|screen| screen.request_repaint()));
                }
                // One of this tab's egui windows, which the shell's native screens open.
                Ok(ToClient::OpenWindow { window }) => {
                    turu::request_window(window);
                    crate::run_on_engine(|_| crate::with_screen(|screen| screen.request_repaint()));
                }
                // The tab list's Start again, for a slot held after kills for memory.
                Ok(ToClient::StartAgain) => crate::memory_kills::start_again(),
                // The shell's Usage: this process's own reading (`/proc/self` reads in any
                // build, where another process's `smaps_rollup` may be closed), off the
                // service's main thread: `smaps_rollup` walks every mapping, longer the more the
                // tab holds.
                Ok(ToClient::Usage) => {
                    // One read at a time: a slow one (a big heap under memory pressure) skips
                    // the asks that come meanwhile rather than piling up threads.
                    static READING: AtomicBool = AtomicBool::new(false);
                    if !READING.swap(true, Ordering::AcqRel) {
                        let spawned =
                            std::thread::Builder::new()
                                .name("Turu Usage".into())
                                .spawn(|| {
                                    let usage = turu_frontend::process_memory::usage_now();
                                    READING.store(false, Ordering::Release);
                                    to_shell(ToShell::Usage { usage });
                                });
                        if let Err(e) = spawned {
                            READING.store(false, Ordering::Release);
                            tracing::warn!("Slot {:?}: couldn't read its usage: {e}", slot());
                        }
                    }
                }
                // The shell's Usage: this tab's last hour, as its memory log kept it.
                Ok(ToClient::UsageHour) => to_shell(ToShell::UsageHour {
                    minutes: turu_frontend::process_memory::usage_hour(),
                }),
                // The display's refresh rate, from the shell's activity.
                Ok(ToClient::RefreshRate { millihertz }) => {
                    crate::ui::set_refresh_millihertz(millihertz)
                }
                // How much lighter to draw while the phone is hot (`thermal.rs`), from the shell.
                Ok(ToClient::Thermal {
                    level,
                    battery_saver,
                    headroom_milli,
                }) => crate::run_on_engine(move |_| {
                    crate::thermal::shell_said(level, battery_saver, headroom_milli)
                }),
                // The shell process's update state (for classic egui windows and the monitor).
                Ok(ToClient::Updates { updates }) => {
                    updates.apply();
                    crate::run_on_engine(|_| crate::with_screen(|screen| screen.request_repaint()));
                }
                // Another tab turned Headless Mode on or off.
                Ok(ToClient::HeadlessMode { on }) => {
                    turu_frontend::client_link::set_headless_mode(on);
                }
                // Another tab turned Send Crash Reports on or off: update this slot's Sentry state
                // and in-memory setting without echoing back to the shell.
                Ok(ToClient::CrashUploads { on }) => {
                    if let Err(e) = TuruService::set_crash_uploads(env, on) {
                        tracing::warn!("Slot {:?}: couldn't update crash uploads: {e}", slot());
                    }
                    // A tab not made yet (here and below) reads the settings file as it is.
                    for (_, tab_bot) in turu::tabs_made() {
                        tab_bot.settings.write().send_crash_reports = Some(on);
                    }
                }
                // Another tab saved a new Tab Limit: this one's menus and Options go by it too.
                Ok(ToClient::TabLimitSaved) => {
                    for (_, tab_bot) in turu::tabs_made() {
                        tab_bot.reload_tab_limit();
                    }
                }
                // What the soft keyboard committed without keys (voice, an emoji).
                Ok(ToClient::Text { text }) => {
                    let keys: Vec<_> = text.chars().flat_map(crate::input::typed).collect();
                    crate::run_on_engine(move |player| {
                        crate::with_screen(|screen| {
                            keys.iter().for_each(|key| screen.key(player, key))
                        })
                    });
                }
                // The surface, touches and size come over Binder (`SlotService`), not as messages.
                Ok(_) => {}
                Err(e) => tracing::warn!(
                    "Slot {:?}: a message from the shell I can't read: {e}",
                    slot()
                ),
            }
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The answer to the window request `id` (`window.rs`), for `SlotService` to pass on.
pub(crate) fn answered(id: i32, done: bool) {
    with_service(|env| SlotService::answered(env, id, jint::from(done)));
}

/// `SlotService.nativeAttach(surface, density, id)`: draws in the activity's surface from now on.
/// `SlotService.answered(id, 1)` once the slot does, 0 when it can't or something came in between.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeAttach<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    surface: JObject<'local>,
    density: f32,
    id: jint,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            *DENSITY.lock().unwrap_or_else(|e| e.into_inner()) = density;
            // SAFETY: a live `android.view.Surface` from the caller, on this thread's env.
            let window = unsafe {
                NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast())
            };
            crate::window::attach(id, window);
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotService.nativeDetach(id)`: stops drawing in the surface and lets it go. Returns at once:
/// `SlotService.answered(id, 1)` when it has (the surface can then go to another slot), which waits
/// for the engine if that had it; 0 when a picture is still stuck in it.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeDetach<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: jint,
) {
    crate::window::detach(id);
}

/// `SlotService.nativeResize()`: the activity's surface changed size.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeResize<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    crate::run_on_engine(crate::window::resize);
}

/// `SlotService.nativeTouch(kind, id, x, y)`: a finger in window pixels, forwarded by the shell
/// (kind 0 down, 1 move, 2 up, 3 cancel).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotService_nativeTouch<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    kind: jint,
    id: jint,
    x: f32,
    y: f32,
) {
    let (x, y) = (f64::from(x), f64::from(y));
    let touch = match kind {
        0 => Touch::Down(id, x, y),
        1 => Touch::Move(id, x, y),
        2 => Touch::Up(id, x, y),
        _ => Touch::Cancel,
    };
    crate::run_on_engine(move |player| {
        crate::with_screen(|screen| {
            // One that was on its way as the window went to another tab.
            if screen.has_surface() {
                screen.touch(player, touch);
            }
        })
    });
}
