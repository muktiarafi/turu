//! Process tabs (docs/TAB_PROCESSES_PROPOSAL.md, M3): the shell's side, in the activity's process,
//! which runs no engine. `SlotShell.kt` binds the slots and passes on their messages; this keeps
//! the tab list (`turu_shell::slots::SlotShell`), writes the slots' records and keeps their
//! passwords itself, and answers each call with what the activity is to do next: a JSON list of
//! [`ShellAction`]s (`turu_frontend::native_shell`, generated for Kotlin): start, stop or show a
//! slot, pass a message on to one, what only the activity does (the text field above the keyboard,
//! links, sharing, file pickers, installing updates) and the tab list. The soft keyboard it shows
//! and hides itself, and keys go from here to the slot on screen ([`to_shown`]).

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jfloat, jint};
use std::path::PathBuf;
use std::sync::Mutex;
use turu_bot::accounts::SecretStore;
use turu_frontend::native_shell::{ActivityMessage, ShellAction, actions_json};
use turu_frontend::shell::{ToClient, ToShell};
use turu_frontend::slots::SlotRecord;
use turu_shell::slots::{Action, SlotShell};

/// The tab list, and the data folder, while the activity runs.
static SHELL: Mutex<Option<(SlotShell, PathBuf)>> = Mutex::new(None);

fn crash_dir(root: &std::path::Path) -> std::path::PathBuf {
    turu_bot::paths::Paths {
        root: root.to_owned(),
    }
    .crash_dir()
}

/// Carries out the actions this side does (records, passwords) and returns the activity's.
fn activity_actions(root: &std::path::Path, actions: Vec<Action>) -> Vec<ShellAction> {
    let dir = turu_frontend::slots::dir(root);
    let mut list = Vec::new();
    for action in actions {
        match action {
            Action::Record(slot, Some(record)) => {
                // A new tab: nothing of the last one's, also if its process still runs.
                if SlotRecord::read(&dir, slot).is_none() {
                    crate::restart::forget(root, slot);
                    turu_frontend::init_failures::clear(&crash_dir(root), slot);
                }
                if let Err(e) = record.write(&dir, slot) {
                    tracing::error!("Shell: couldn't write slot {slot}'s record: {e}");
                } else {
                    turu_frontend::slots::clear_empty(&dir);
                }
            }
            Action::Record(slot, None) => {
                if let Err(e) = SlotRecord::remove(&dir, slot) {
                    tracing::warn!("Shell: couldn't remove slot {slot}'s record: {e}");
                }
                turu_frontend::slots::SlotAddress::remove(&dir, slot);
                // A script it ran isn't brought back in the next tab there, nor its kills for
                // memory held against it (`memory_kills`).
                crate::restart::forget(root, slot);
                let crash_dir = crash_dir(root);
                turu_frontend::memory_kills::clear(&crash_dir, slot);
                turu_frontend::init_failures::clear(&crash_dir, slot);
            }
            Action::Password(slot, password) => {
                let key = crate::slots::password_key(slot);
                let kept = match password {
                    Some(password) => crate::storage::KeystoreStore.set(&key, &password),
                    None => crate::storage::KeystoreStore.delete(&key),
                };
                if let Err(e) = kept {
                    tracing::warn!("Shell: slot {slot}'s password: {e}");
                }
            }
            Action::Start(slot) => list.push(ShellAction::Start { slot }),
            Action::Stop(slot) => list.push(ShellAction::Stop { slot }),
            Action::Show(slot) => {
                // The tab on screen before had it up for a text box of its own.
                crate::ui::soft_keyboard(false);
                list.push(ShellAction::Show { slot });
            }
            Action::Hide => {
                crate::ui::soft_keyboard(false);
                if let Err(e) = turu_frontend::slots::mark_empty(&dir) {
                    tracing::warn!("Shell: couldn't write empty-tabs marker: {e}");
                }
                list.push(ShellAction::Hide);
            }
            // GameActivity's text input, whose keys come here (`lib.rs`'s `shell_input`).
            Action::Activity(_, ToShell::SoftKeyboard { show }) => crate::ui::soft_keyboard(show),
            Action::Activity(slot, message) => match ActivityMessage::from_shell(message) {
                Some(message) => list.push(ShellAction::Activity { slot, message }),
                None => tracing::warn!("Shell: a message for the activity it doesn't carry out"),
            },
            // The activity's native Tabs item and panel.
            Action::Tabs(tabs) => list.push(ShellAction::Tabs { tabs }),
            // A slot's process reading, for the activity's Usage.
            Action::Usage(slot, usage) => list.push(ShellAction::Usage { slot, usage }),
            Action::UsageHour(slot, minutes) => list.push(ShellAction::UsageHour { slot, minutes }),
            // Passed on as the link writes it: the activity doesn't read it.
            Action::Send(slot, message) => match serde_json::to_string(&message) {
                Ok(json) => list.push(ShellAction::Send { slot, json }),
                Err(e) => tracing::warn!("Shell: a message I can't write: {e}"),
            },
        }
    }
    list
}

/// [`with_shell`], for the activity's native screens (`shell_accounts.rs`).
pub(crate) fn with_shell_actions(
    work: impl FnOnce(&mut SlotShell) -> Vec<Action>,
) -> Vec<ShellAction> {
    with_shell(work)
}

/// The open tabs' logins: each slot and its username, if it has one.
pub(crate) type Logins = Vec<(u32, Option<String>)>;

/// The data folder and the open tabs' logins, while the activity runs.
pub(crate) fn shell_root() -> Option<(PathBuf, Logins)> {
    let shell = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    shell
        .as_ref()
        .map(|(shell, root)| (root.clone(), shell.usernames()))
}

/// All open slot IDs in the shell.
pub(crate) fn open_slots() -> Vec<u32> {
    let shell = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    shell
        .as_ref()
        .map_or_else(Vec::new, |(shell, _)| shell.slots())
}

/// Labels of live (not down/starting) tabs currently busy running a script or Auto.
pub(crate) fn busy_tab_labels() -> Vec<String> {
    let shell = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((shell, _)) = shell.as_ref() else {
        return Vec::new();
    };
    shell
        .native_tabs()
        .tabs
        .into_iter()
        .filter(|t| t.busy && t.down.is_none())
        .map(|t| t.label)
        .collect()
}

/// An open tab's Streamer Mode is on: the activity's Accounts hide the account names.
pub(crate) fn shell_streamer() -> bool {
    let shell = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    shell.as_ref().is_some_and(|(shell, _)| shell.streamer())
}

/// Runs `work` on the shell, carrying out what comes of it.
fn with_shell(work: impl FnOnce(&mut SlotShell) -> Vec<Action>) -> Vec<ShellAction> {
    let mut shell = SHELL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((shell, root)) = shell.as_mut() else {
        return Vec::new();
    };
    let limit_changed = read_tab_limit(shell, root);
    let mut actions = work(shell);
    if limit_changed {
        actions.push(Action::Tabs(shell.native_tabs()));
    }
    activity_actions(root, actions)
}

/// When `settings.json` last changed, as [`read_tab_limit`] read it (`None`: not read yet).
static TAB_LIMIT_SEEN: Mutex<Option<Option<std::time::SystemTime>>> = Mutex::new(None);

/// Gives the shell Options > Application > Tab Limit, read again when `settings.json` changed (a
/// slot saves it); whether the limit changed.
fn read_tab_limit(shell: &mut SlotShell, root: &std::path::Path) -> bool {
    let paths = turu_bot::paths::Paths {
        root: root.to_owned(),
    };
    let modified = std::fs::metadata(paths.settings_file())
        .and_then(|m| m.modified())
        .ok();
    let mut seen = TAB_LIMIT_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if *seen == Some(modified) {
        return false;
    }
    *seen = Some(modified);
    let settings = paths.load_settings().unwrap_or_default();
    if let Some(on) = settings.send_crash_reports {
        shell.set_crash_uploads(on);
    }
    shell.set_limit(u32::try_from(settings.tab_limit).unwrap_or(1))
}

/// Sends the slot on screen `messages` (keys the activity got): `TuruActivity.shellActions` posts
/// them to the activity's main thread, which sends them on as it sends touches.
pub(crate) fn to_shown(app: &android_activity::AndroidApp, messages: Vec<ToClient>) {
    if messages.is_empty() {
        return;
    }
    let actions = with_shell(|shell| {
        let Some(slot) = shell.shown() else {
            return Vec::new();
        };
        messages
            .into_iter()
            .map(|message| Action::Send(slot, message))
            .collect()
    });
    if actions.is_empty() {
        return;
    }
    let sent = crate::platform::with_activity(app, |env, activity| {
        let actions = env.new_string(actions_json(&actions))?;
        activity.shell_actions(env, &actions)
    });
    if let Err(e) = sent {
        tracing::warn!("Shell: couldn't pass keys on to the tab on screen: {e}");
    }
}

/// The first tab's flags, from `turu-args.txt` (without the app's own: every slot reads those there),
/// its password apart for the Keystore.
fn first_tab(root: &std::path::Path) -> (Vec<String>, Option<String>) {
    let (tab, password, _) = turu_frontend::slots::split_args(&crate::args_lines(root));
    (tab, password)
}

/// `SlotShell.nativeShellStart(filesDir)`: the activity starts as the shell; what to do first.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeShellStart<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files_dir: JString<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let root = PathBuf::from(files_dir.try_to_string(env)?);
            // The native Accounts reads and keeps passwords with the Keystore, as the slots do.
            static PASSWORDS: std::sync::Once = std::sync::Once::new();
            PASSWORDS.call_once(crate::storage::install);
            let dir = turu_frontend::slots::dir(&root);
            let records = SlotRecord::read_all(&dir);
            let (mut shell, mut actions) = if records.is_empty() {
                let (args, password) = first_tab(&root);
                if args.is_empty() && turu_frontend::slots::is_empty(&dir) {
                    // The user closed all tabs in a prior session and no explicit turu-args.txt
                    // tab flags were given: stay at 0 tabs.
                    (SlotShell::empty(), Vec::new())
                } else {
                    // Brand-new install (or explicit turu-args.txt tab flags): open slot 1 and,
                    // on first start with process tabs, any legacy `android-tabs.json` tabs.
                    let more = if turu_frontend::slots::is_empty(&dir) {
                        Vec::new()
                    } else {
                        turu_frontend::saved_tabs::tab_args(&root)
                    };
                    let (shell, mut actions) = SlotShell::new(records, args, more);
                    if password.is_some() {
                        actions.insert(0, Action::Password(1, password));
                    }
                    (shell, actions)
                }
            } else {
                turu_frontend::slots::clear_empty(&dir);
                SlotShell::new(records, Vec::new(), Vec::new())
            };
            // A new shell: read the limit again.
            *TAB_LIMIT_SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
            read_tab_limit(&mut shell, &root);
            // The activity's Tabs item, before any slot is up.
            actions.push(Action::Tabs(shell.native_tabs()));
            tracing::info!("Shell: process tabs in slots {:?}", shell.slots());
            let mut answer = activity_actions(&root, actions);
            *SHELL.lock().unwrap_or_else(|e| e.into_inner()) = Some((shell, root.clone()));
            // Start the shell-owned updater so update checks and APK installs survive slot crashes.
            crate::shell_updates::start(root);
            answer.push(ShellAction::Update {
                update: Box::new(crate::shell_updates::current_view()),
            });
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotShell.nativeFromSlot(slot, json)`: a message from slot `slot`; what to do.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeFromSlot<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    slot: jint,
    json: JString<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let json = json.try_to_string(env)?;
            let answer = match serde_json::from_str::<ToShell>(&json) {
                Ok(ToShell::CheckUpdates) => {
                    crate::shell_updates::check_now();
                    Vec::new()
                }
                Ok(ToShell::InstallUpdate { .. }) => {
                    if let Err(e) = crate::shell_updates::install() {
                        tracing::warn!("Shell: slot {slot} asked for update: {e}");
                    }
                    Vec::new()
                }
                Ok(message) => {
                    // Read again whatever its time says: two saves can share one.
                    if matches!(message, ToShell::TabLimitSaved) {
                        *TAB_LIMIT_SEEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    }
                    // A hello first: the activity sends a slot that's (back) up the window's insets
                    // and the display's refresh rate before anything else. Also push the shell's
                    // current update state so classic egui windows and the monitor stay in sync.
                    let mut prefix = Vec::new();
                    if let ToShell::Hello { api, .. } = &message {
                        prefix.push(ShellAction::Hello {
                            slot: slot as u32,
                            ready: api.is_some(),
                        });
                        if let Ok(json) = serde_json::to_string(&ToClient::Updates {
                            updates: Box::new(crate::shell_updates::update_info()),
                        }) {
                            prefix.push(ShellAction::Send {
                                slot: slot as u32,
                                json,
                            });
                        }
                    }
                    prefix
                        .into_iter()
                        .chain(with_shell(|shell| shell.message(slot as u32, message)))
                        .collect()
                }
                Err(e) => {
                    tracing::warn!("Shell: a message from slot {slot} I can't read: {e}");
                    Vec::new()
                }
            };
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotShell.nativeSlotGone(slot)`: slot `slot`'s process died; what to do.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeSlotGone<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    slot: jint,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let answer = with_shell(|shell| shell.disconnected(slot as u32));
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotShell.nativeAskUsage()`: asks every slot that's up for its process reading (the
/// activity's Usage); each answers through `nativeFromSlot` as a [`ShellAction::Usage`].
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeAskUsage<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let answer = with_shell(|shell| shell.ask_usage());
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotShell.nativeAskUsageHour()`: asks every slot that's up for its last hour (the activity's
/// Usage); each answers through `nativeFromSlot` as a [`ShellAction::UsageHour`].
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeAskUsageHour<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let answer = with_shell(|shell| shell.ask_usage_hour());
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SlotShell.nativeStillShown(slot)`: the surface couldn't go to another slot; `slot` is still on
/// screen. What to do.
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeStillShown<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    slot: jint,
) -> JString<'local> {
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let answer = with_shell(|shell| shell.still_shown(slot as u32));
            env.new_string(actions_json(&answer))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The cooling level from the phone's readings (docs/THERMAL_PROPOSAL.md, M1), while the activity
/// polls them.
static COOLING: Mutex<Option<turu_frontend::cooling::Cooling>> = Mutex::new(None);

/// The episode as the user is told of it (M2): a tab switch doesn't tell them again.
static NOTICES: Mutex<turu_frontend::cooling::Notices> =
    Mutex::new(turu_frontend::cooling::Notices::new());

/// In the data folder once Battery Saver's notice was shown: it's shown the first time only.
const SAVER_TOLD_FILE: &str = "turu-battery-saver-told.txt";

/// `SlotShell.nativeThermal(...)`: the phone's thermal readings, every 5 s while slot `slot` draws
/// on screen and at each change of status or Battery Saver (`light`, `moderate`, `severe`: the
/// phone's own headroom thresholds, `NaN` where it has none). Answers with the cooling level for
/// that slot, as a [`ToClient::Thermal`] passed on to it, then the level for Usage and the notice
/// as an episode begins ([`ShellAction::Cooling`]). Options' switches that are off leave their
/// part out (the readings are still logged).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    reason = "the JNI call's arguments, as Kotlin passes them"
)]
pub extern "C" fn Java_com_muktiarafi_turu_SlotShell_nativeThermal<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    slot: jint,
    status: jint,
    headroom: jfloat,
    battery_saver: jboolean,
    light: jfloat,
    moderate: jfloat,
    severe: jfloat,
) -> JString<'local> {
    use turu_frontend::cooling::{Cooling, CoolingNotice, Reading, Switches, Thresholds, Told};
    use turu_frontend::native_shell::CoolingNoticeView;
    unowned_env
        .with_env(|env| -> jni::errors::Result<JString<'local>> {
            let reading = Reading::from_android(status, headroom);
            let thresholds = Thresholds::from_phone(Some(light), Some(moderate), Some(severe));
            let mut cooling = COOLING.lock().unwrap_or_else(|e| e.into_inner());
            let first = cooling.is_none();
            let cooling = cooling.get_or_insert_with(|| Cooling::new(thresholds));
            if first || cooling.thresholds != thresholds {
                tracing::info!("Shell: cooling thresholds {thresholds:?}");
                cooling.thresholds = thresholds;
            }
            let before = cooling.level();
            let level = cooling.update(std::time::Instant::now(), reading);
            if level != before {
                tracing::info!(
                    "Shell: cooling {before:?} -> {level:?} (status {:?}, headroom {:?})",
                    reading.status,
                    reading.headroom
                );
            }
            let Ok(slot) = u32::try_from(slot) else {
                return env.new_string("[]");
            };
            let root = SHELL
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|(_, root)| root.clone());
            let phone = level;
            let (level, battery_saver) = root
                .as_deref()
                .map_or(
                    Switches {
                        hot: true,
                        battery_saver: true,
                    },
                    Switches::read,
                )
                .filter(level, battery_saver);
            let message = ToClient::Thermal {
                level,
                battery_saver,
                headroom_milli: reading
                    .headroom
                    .map(|headroom| (headroom.max(0.0) * 1000.0).round() as u32),
            };
            let mut actions = match serde_json::to_string(&message) {
                Ok(json) => vec![ShellAction::Send { slot, json }],
                Err(e) => {
                    tracing::warn!("Shell: a message I can't write: {e}");
                    Vec::new()
                }
            };
            let told_saver = root
                .as_deref()
                .is_none_or(|root| root.join(SAVER_TOLD_FILE).exists());
            let told = NOTICES.lock().unwrap_or_else(|e| e.into_inner()).update(
                phone,
                level,
                battery_saver,
                told_saver,
            );
            let notice = match told {
                Told::Show(notice) => {
                    tracing::info!("Shell: cooling notice {notice:?}");
                    if notice == CoolingNotice::BatterySaver
                        && let Some(root) = &root
                        && let Err(e) = std::fs::write(root.join(SAVER_TOLD_FILE), "told\n")
                    {
                        tracing::warn!("Shell: couldn't note Battery Saver's notice: {e}");
                    }
                    Some(CoolingNoticeView::from(notice))
                }
                Told::Nothing | Told::Withdraw => None,
            };
            actions.push(ShellAction::Cooling {
                level,
                battery_saver,
                notice,
                withdraw: told == Told::Withdraw,
            });
            env.new_string(actions_json(&actions))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
