//! The Android shell process's client updater (`UpdatePage.kt`, `NativeRail.kt`): runs periodic
//! and on-demand release checks and APK downloads in the shell process (which never runs Ruffle),
//! so update discovery and in-app installs keep working even with 0 tabs open or when slot
//! processes are crash-looping on startup.
//!
//! Shares the latest available release via `update-available.json` (`turu_bot::updates::share_through`)
//! and broadcasts `ToClient::Updates` snapshots to connected slots so classic egui windows and
//! Monitor & Control stay in sync with the shell, while pushing typed [`ShellAction::Update`]
//! snapshots to Kotlin whenever state changes.

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};
use turu_bot::updates::{self, Install};
use turu_frontend::models::client_update::{self, Input};
use turu_frontend::models::rail::UpdateView;
use turu_frontend::native_shell::{ShellAction, ShellUpdateView, actions_json};
use turu_frontend::shell::{ToClient, UpdateInfo};
use turu_frontend::turu::VERSION;

/// The app's data folder once the shell starts.
static ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Whether the shell has completed at least one check (or loaded a cached release / skipped nightly).
static CHECKED: AtomicBool = AtomicBool::new(false);
/// Ensures the background check loop starts only once per shell process.
static STARTED: Once = Once::new();
/// Held from download start until `PackageUpdate.install` reports its final outcome (or download
/// / invoke fails), preventing concurrent installs from overwriting `PackageUpdate.done`.
static UPDATE_LOCK: Mutex<Option<turu_bot::shared_job::Held>> = Mutex::new(None);

/// Reads `--releases-url <url>` (or `--releases-url=<url>`) from `turu-args.txt` in `root`,
/// falling back to [`updates::releases_url`].
fn releases_url(root: &Path) -> String {
    let lines = crate::args_lines(root);
    let mut iter = lines.into_iter();
    let mut found = None;
    while let Some(arg) = iter.next() {
        let value = if arg == "--releases-url" {
            iter.next()
        } else if let Some(rest) = arg.strip_prefix("--releases-url=") {
            Some(rest.to_owned())
        } else {
            None
        };
        if let Some(url) = value.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()) {
            found = Some(url);
        }
    }
    found.unwrap_or_else(updates::releases_url)
}

fn root() -> Option<PathBuf> {
    ROOT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Starts the shell process's update checks (idempotent across activity recreations).
pub(crate) fn start(data_root: PathBuf) {
    *ROOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(data_root.clone());
    // Nightlies never load `update-available.json` or check for updates.
    if updates::this_is_nightly() {
        CHECKED.store(true, Ordering::Release);
        STARTED.call_once(|| {
            tracing::info!("Turu {VERSION} is a nightly build: no shell update checks");
        });
        return;
    }
    updates::share_through(data_root.join("update-available.json"));
    if updates::available().is_some() {
        CHECKED.store(true, Ordering::Release);
    }
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("Turu Shell Updates".into())
            .spawn(move || {
                // Wait until `android_main` finishes rustls, cert verifier, APP, and java::check.
                crate::wait_shell_ready();
                loop {
                    let current_root = root().unwrap_or_else(|| data_root.clone());
                    let paths = turu_bot::paths::Paths {
                        root: current_root.clone(),
                    };
                    if paths
                        .load_settings()
                        .unwrap_or_default()
                        .check_client_updates
                    {
                        check_now_blocking(&current_root);
                    } else {
                        CHECKED.store(true, Ordering::Release);
                        push_view();
                    }
                    std::thread::sleep(updates::CHECK_EVERY);
                }
            });
        if let Err(e) = spawned {
            tracing::error!("Couldn't start the shell's update checks: {e}");
        }
    });
}

/// Current [`UpdateInfo`] snapshot for connected slots.
pub(crate) fn update_info() -> UpdateInfo {
    let mut state = updates::state();
    if updates::this_is_nightly() {
        state.available = None;
    }
    UpdateInfo::from_state(&state)
}

/// Builds the shell's current update view (for `NativeRail`, `EmptyShell`, and `UpdatePage`).
pub(crate) fn current_view() -> ShellUpdateView {
    let state = updates::state();
    let available = if updates::this_is_nightly() {
        None
    } else {
        state.available.as_ref()
    };
    let badge = available.map(|release| {
        let (busy, waiting, failed) = match &state.install {
            Install::Idle => (None, false, None),
            Install::Busy(what) => (Some(what.clone()), false, None),
            Install::OnQuit(_) => (None, true, None),
            Install::Failed(why) => (None, false, Some(why.clone())),
        };
        UpdateView {
            version: release.version.clone(),
            busy,
            waiting,
            failed,
        }
    });
    let page = client_update::build(Input {
        app: "Turu",
        current: VERSION,
        release: available,
        install: &state.install,
        installs_packages: true,
        in_place: false,
        running: false,
        others: crate::slot_shell::busy_tab_labels(),
    });
    ShellUpdateView {
        checked: CHECKED.load(Ordering::Acquire),
        badge,
        page,
    }
}

/// Pushes [`current_view`] to Kotlin and `ToClient::Updates` to every open slot.
/// Safe across activity destruction because it holds `APP`'s read lock via [`crate::with_live_app`].
pub(crate) fn push_view() {
    let mut actions = vec![ShellAction::Update {
        update: Box::new(current_view()),
    }];
    let message = ToClient::Updates {
        updates: Box::new(update_info()),
    };
    if let Ok(json) = serde_json::to_string(&message) {
        for slot in crate::slot_shell::open_slots() {
            actions.push(ShellAction::Send {
                slot,
                json: json.clone(),
            });
        }
    }
    let payload = actions_json(&actions);
    let sent = crate::with_live_app(|app| {
        crate::platform::with_activity(app, |env, activity| {
            let actions = env.new_string(payload)?;
            activity.shell_actions(env, &actions)
        })
    });
    if let Some(Err(e)) = sent {
        tracing::warn!("Shell updates: couldn't push update view: {e}");
    }
}

/// Pushes [`current_view`] if [`start`] has already run (used after `TuruActivity` recreation).
pub(crate) fn push_if_started() {
    if root().is_some() {
        push_view();
    }
}

/// Runs one update check on a background thread (Check Now / refresh).
pub(crate) fn check_now() {
    if updates::this_is_nightly() {
        return;
    }
    let Some(root) = root() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("Turu Shell Update Check".into())
        .spawn(move || {
            crate::wait_shell_ready();
            check_now_blocking(&root);
        });
    if let Err(e) = spawned {
        tracing::warn!("Shell updates: couldn't start check thread: {e}");
    }
}

fn check_now_blocking(root: &Path) {
    let started = updates::update_state(|s| !std::mem::replace(&mut s.checking, true));
    if !started {
        return;
    }
    push_view();
    let paths = turu_bot::paths::Paths {
        root: root.to_owned(),
    };
    let prereleases = updates::wants_prereleases(
        paths
            .load_settings()
            .unwrap_or_default()
            .check_client_prereleases,
        VERSION,
    );
    let url = releases_url(root);
    let result = updates::check(&updates::Http::for_checks(), &url, VERSION, prereleases);
    if let Err(e) = &result {
        tracing::warn!("Shell updates: couldn't check for Turu updates: {e}");
    }
    if let Some(release) = updates::record_check(result) {
        tracing::info!(
            "Shell updates: update available: Turu {} (you have {VERSION}): {}",
            release.version,
            release.html_url
        );
    }
    CHECKED.store(true, Ordering::Release);
    push_view();
}

fn release_lock() {
    *UPDATE_LOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Downloads the available APK, checks its SHA-256 against `SHA256SUMS.txt`, and hands it directly
/// to `TuruActivity.installPackage` (`PackageUpdate.kt`) from the shell process.
///
/// Validation rejections (nightly, no release, busy, held by running script, lock held) return
/// `Err` without overwriting active `state.install`.
pub(crate) fn install() -> Result<(), String> {
    if updates::this_is_nightly() {
        return Err(updates::NIGHTLY_NO_UPDATES.into());
    }
    crate::wait_shell_ready();
    let root = root().ok_or("Turu is still starting")?;
    let view = current_view();
    if view.page.release.is_none() {
        return Err("There's no update to install".into());
    }
    if !view.page.install.enabled {
        return Err(view.page.install.reason);
    }
    let release = updates::available().ok_or("no update available")?;
    if !release.installable() {
        return Err(format!("Turu {} has no APK", release.version));
    }
    let shared_dir = turu_bot::shared_job::dir(&root);
    let held = match turu_bot::shared_job::try_hold(&shared_dir, "client-update") {
        Ok(Some(held)) => held,
        Ok(None) => return Err("another process is downloading the update already".into()),
        Err(e) => return Err(format!("couldn't take the update's lock: {e}")),
    };
    let busy = updates::update_state(|s| {
        let busy = matches!(s.install, Install::Busy(_));
        if !busy {
            s.install = Install::Busy(format!("Downloading Turu {}…", release.version));
        }
        busy
    });
    if busy {
        return Err("an update is being installed already".into());
    }
    *UPDATE_LOCK.lock().unwrap_or_else(|e| e.into_inner()) = Some(held);
    push_view();
    let updates_dir = turu_bot::paths::Paths { root }.updates_dir();
    let spawned = std::thread::Builder::new()
        .name("Turu Shell Update".into())
        .spawn(move || {
            let set = |install: Install| {
                updates::update_state(|s| s.install = install);
                push_view();
            };
            let result = updates::download(&updates::Http::for_downloads(), &release, &updates_dir)
                .and_then(|apk| {
                    set(Install::Busy(format!(
                        "Installing Turu {}…",
                        release.version
                    )));
                    invoke_installer(&apk)
                });
            if let Err(e) = result {
                tracing::error!("Shell updates: couldn't update Turu: {e}");
                release_lock();
                set(Install::Failed(e));
            }
        });
    if let Err(e) = spawned {
        let message = e.to_string();
        release_lock();
        updates::update_state(|s| s.install = Install::Failed(message.clone()));
        push_view();
        return Err(message);
    }
    Ok(())
}

fn invoke_installer(path: &Path) -> Result<(), String> {
    let result = crate::with_live_app(|app| {
        crate::platform::with_activity(app, |env, activity| {
            let path = env.new_string(path.to_string_lossy())?;
            let error = activity.install_package(env, &path)?;
            if error.is_null() {
                return Ok(None);
            }
            Ok(Some(error.try_to_string(env)?))
        })
        .map_err(|e| e.to_string())
    })
    .ok_or_else(|| "open Turu to install the update".to_owned())??;
    result.map_or(Ok(()), Err)
}

/// Records the outcome of `PackageUpdate.install` in the shell process, releases [`UPDATE_LOCK`],
/// and pushes the updated view.
pub(crate) fn package_install_finished(status: i32, message: Option<String>) {
    release_lock();
    turu_frontend::turu::package_install_finished(status, message);
    push_view();
}

/// `UpdatePanel.nativeUpdateView()`: current [`ShellUpdateView`] as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateView<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let json = serde_json::to_string(&current_view()).unwrap_or_default();
            env.new_string(json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `UpdatePanel.nativeUpdateCheck()`: triggers one check on a background thread.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateCheck<'local>(
    _unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    check_now();
}

/// `UpdatePanel.nativeUpdateInstall()`: starts downloading and installing the APK; returns an
/// error string or `null` when rejected/failed to start. Does not overwrite active `state.install`
/// on validation rejections (e.g. already downloading or held by a running script).
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_UpdatePanel_nativeUpdateInstall<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            match install() {
                Ok(()) => Ok(JString::default()),
                Err(e) => env.new_string(e),
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
