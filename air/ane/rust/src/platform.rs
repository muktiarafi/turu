//! What the bot windows can do under AIR (`turu_frontend::host::Host`): links and the share
//! sheet through Kotlin's `Bridge`; file dialogs through Android's system picker (`saf.rs`); tabs
//! (game clients sharing AIR's one stage: `clients`), Army and Butler in tabs, under the Tab
//! Limit, without Grid View. An update's APK goes to Android's installer (`Bridge.installPackage`).

use crate::host::BRIDGE;
use crate::java::Bridge;
use jni::Env;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use turu_frontend::crash_reports::{SHARE_BYTES, shareable};
use turu_frontend::host::{Alert, Answer, FileDialog, Host, Question};

/// Cached result of `Bridge.mainAppInstalled()` so per-frame UI reads don't perform a synchronous
/// `PackageManager` Binder IPC on every draw frame. A generation counter prevents an in-flight
/// read from overwriting a newer invalidation.
struct MainAppCache {
    generation: u64,
    entry: Option<(Instant, bool)>,
}

static MAIN_APP_INSTALLED: Mutex<MainAppCache> = Mutex::new(MainAppCache {
    generation: 0,
    entry: None,
});
const MAIN_APP_CHECK_EVERY: Duration = Duration::from_secs(2);

/// Drops the cached `mainAppInstalled` check (called when an install finishes or launch fails).
pub(crate) fn clear_main_app_installed_cache() {
    let mut cache = MAIN_APP_INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    cache.generation = cache.generation.wrapping_add(1);
    cache.entry = None;
}

pub(crate) struct AirHost;

impl Host for AirHost {
    fn pick_file(&self, dialog: FileDialog, answer: Answer) -> bool {
        crate::saf::pick_file(&dialog, answer)
    }

    fn save_file(&self, dialog: FileDialog, answer: Answer) -> bool {
        crate::saf::save_file(&dialog, answer)
    }

    fn open_url(&self, url: &str) {
        let Some(vm) = BRIDGE.get() else {
            return;
        };
        let opened = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<()> {
            let url = env.new_string(url)?;
            Bridge::open_url(env, &url)?;
            Ok(())
        });
        if let Err(e) = opened {
            tracing::warn!("Couldn't open {url}: {e}");
        }
    }

    fn open_folder(&self, folder: &Path) {
        tracing::info!("Folder: {}", folder.display());
    }

    fn open_file(&self, path: &Path) {
        tracing::info!("File: {}", path.display());
    }

    fn opens_files(&self) -> bool {
        false
    }

    fn launches_processes(&self) -> bool {
        false
    }

    fn has_army(&self) -> bool {
        true
    }

    fn limits_tabs(&self) -> bool {
        true
    }

    // A phone's screen is too small for the tiles (`clients` ignores `TabRequest::Grid`).
    fn has_grid_view(&self) -> bool {
        false
    }

    fn is_touch(&self) -> bool {
        true
    }

    fn has_hotkeys(&self) -> bool {
        false
    }

    fn uploads_crash_reports(&self) -> bool {
        crate::crash_uploads::available()
    }

    fn set_crash_uploads(&self, on: bool) {
        crate::crash_uploads::set_enabled(on);
    }

    fn ask_crash_uploads(&self, question: &Question) -> bool {
        let Some(vm) = BRIDGE.get() else {
            return false;
        };
        let asked = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<bool> {
            let strings = [
                &question.title,
                &question.message,
                &question.note,
                &question.link,
                &question.link_url,
                &question.no,
                &question.yes,
            ]
            .map(|text| env.new_string(text));
            let [title, message, note, link, link_url, no, yes] = strings;
            let (title, message, note, link, link_url, no, yes) =
                (title?, message?, note?, link?, link_url?, no?, yes?);
            Bridge::ask_crash_uploads(env, &title, &message, &note, &link, &link_url, &no, &yes)
        });
        asked
            .inspect_err(|e| tracing::warn!("Couldn't ask about crash reports: {e}"))
            .unwrap_or(false)
    }

    fn shares_text(&self) -> bool {
        true
    }

    fn share_text(&self, subject: &str, text: &str) {
        let Some(vm) = BRIDGE.get() else {
            return;
        };
        let text = shareable(text, SHARE_BYTES);
        let _ = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<()> {
            let subject = env.new_string(subject)?;
            let text = env.new_string(&text)?;
            Bridge::share_text(env, &subject, &text)?;
            Ok(())
        });
    }

    fn posts_alerts(&self) -> bool {
        true
    }

    /// `Bridge.alert(kind, title, text)`: a notification while the app isn't on screen.
    fn alert(&self, kind: Alert, title: &str, text: &str) {
        let Some(vm) = BRIDGE.get() else {
            return;
        };
        let posted = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<()> {
            let title = env.new_string(title)?;
            let text = env.new_string(text)?;
            Bridge::alert(env, kind as i32, &title, &text)?;
            Ok(())
        });
        if let Err(e) = posted {
            tracing::warn!("Couldn't post the alert: {e}");
        }
    }

    fn installs_packages(&self) -> bool {
        true
    }

    /// `Bridge.installPackage(path)`: Android's installer (`PackageUpdate.kt`).
    fn install_package(&self, path: &Path) -> Result<(), String> {
        let vm = BRIDGE.get().ok_or("the extension isn't started")?;
        let error =
            crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<Option<String>> {
                let path = env.new_string(path.to_string_lossy())?;
                let error = Bridge::install_package(env, &path)?;
                if error.is_null() {
                    return Ok(None);
                }
                Ok(Some(error.try_to_string(env)?))
            })
            .map_err(|e| e.to_string())?;
        error.map_or(Ok(()), Err)
    }

    fn main_app_installed(&self) -> bool {
        let generation = {
            let cache = MAIN_APP_INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((at, installed)) = cache.entry
                && at.elapsed() < MAIN_APP_CHECK_EVERY
            {
                return installed;
            }
            cache.generation
        };
        let Some(vm) = BRIDGE.get() else {
            return false;
        };
        let installed = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<bool> {
            match Bridge::main_app_installed(env) {
                Ok(installed) => Ok(installed),
                Err(e) => {
                    env.exception_clear();
                    Err(e)
                }
            }
        })
        .unwrap_or(false);
        let mut cache = MAIN_APP_INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
        if cache.generation == generation {
            cache.entry = Some((Instant::now(), installed));
        }
        installed
    }

    fn open_main_app(&self) -> bool {
        let Some(vm) = BRIDGE.get() else {
            return false;
        };
        let opened = crate::android::attach(vm, |env: &mut Env| -> jni::errors::Result<bool> {
            match Bridge::open_main_app(env) {
                Ok(opened) => Ok(opened),
                Err(e) => {
                    env.exception_clear();
                    Err(e)
                }
            }
        })
        .unwrap_or(false);
        if !opened {
            clear_main_app_installed_cache();
        }
        opened
    }
}
