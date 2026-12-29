//! After Android kills the process, the service comes back alone (no activity) and the engine
//! logs in and runs the tab's script or playlist again. What, and when nothing, is
//! `turu_frontend::restart`'s to say: this watches the tab's runs and keeps the one going on in the
//! data folder's `android-restart-c<N>.txt`, and the account's password (when Accounts doesn't
//! have it) with the Keystore's key (`storage.rs`); at the next start it puts them into the
//! startup flags.

use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turu_bot::Bot;
use turu_bot::accounts::SecretStore;
use turu_bot::journal::RunKind;
use turu_bot::paths::Paths;
use turu_bot::script::ScriptOptionsState;
use turu_frontend::restart::{Account, Activity, Files, Restored, Saved, Watch};
use turu_frontend::slots::SlotRecord;
use turu_frontend::turu;

/// The file from before each tab had a process of its own: only removed.
const OLD_FILE: &str = "android-restart.txt";

/// How often the game is asked again for the password when it doesn't answer.
const PASSWORD_TRIES: u32 = 5;

/// What this process calls itself in its slot's files, once [`own`] made them its own.
static ME: OnceLock<String> = OnceLock::new();

/// The secret store's name for the password kept for slot `slot`'s restart (no AQW name starts
/// with `@`, so it never meets an account Accounts keeps). Each slot has its own: the same
/// account can be in two, and one closing mustn't take the other's.
fn password_key(slot: u32, username: &str) -> String {
    format!("@restart:c{slot}:{}", username.trim().to_lowercase())
}

/// The name before each slot had its own: still read, until its slot's tab closes.
fn old_password_key(username: &str) -> String {
    format!("@restart:{}", username.trim().to_lowercase())
}

/// The account's password: the one kept for the restart (the game logged in with it, and Accounts
/// had none or another), else Accounts', else the one from before each slot had its own.
fn saved_password(slot: u32, username: &str) -> Option<String> {
    let kept = |key: &str| {
        crate::storage::KeystoreStore
            .get(key)
            .inspect_err(|e| tracing::warn!("{e}"))
            .ok()
            .flatten()
    };
    kept(&password_key(slot, username))
        .or_else(|| turu_bot::accounts::password(username.trim()).ok().flatten())
        .or_else(|| kept(&old_password_key(username)))
}

/// Makes slot `slot`'s files this process's: before anything that takes time, so a tab closed (or
/// Quit Turu) while its engine starts up is forgotten for good.
pub(crate) fn own(root: &Path, slot: u32) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    // Android reuses process IDs.
    let me = format!("{}-{}", std::process::id(), now.as_nanos());
    match Files::new(root, slot).own(&me) {
        Ok(()) => drop(ME.set(me)),
        Err(e) => tracing::error!("Scripts won't come back after a restart: {e}"),
    }
}

/// Puts what was going on when the slot's process ended into its startup flags, before
/// `turu::take_startup_args`. `held`: after kills for memory (`memory_kills`), loaded only.
pub(crate) fn prepare(args: &mut Vec<OsString>, slot: u32, held: bool) {
    let Some(me) = ME.get() else { return };
    let taken = Files::new(&Paths::new().root, slot).take_up(me, |saved| {
        if held {
            turu_frontend::restart::restore_held(args, saved);
            return;
        }
        let run = match &saved {
            Saved::Script { script, .. } => script.display().to_string(),
            Saved::Playlist { .. } => "the playlist, from the top".into(),
            Saved::Ended => String::new(),
        };
        let password = |username: &str| saved_password(slot, username);
        match turu_frontend::restart::restore(args, saved, password) {
            Restored::Runs => tracing::info!("Started again: running {run} again"),
            Restored::NoLogin => tracing::warn!(
                "Started again: no saved login to run {run} with; log in and start it yourself"
            ),
            Restored::Ended => tracing::info!("Started again: no script was running, so none runs"),
        }
    });
    if let Err(e) = taken {
        tracing::warn!("Couldn't read what ran before the restart: {e}");
    }
}

/// Watches the tab's runs from now on and keeps the one going on.
pub(crate) fn start() {
    let (Some(slot), Some(me)) = (crate::slots::slot(), ME.get()) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("Turu Restart".into())
        .spawn(move || watch(slot, me));
    if let Err(e) = spawned {
        tracing::error!("Couldn't start watching the script for restarts: {e}");
    }
}

fn watch(slot: u32, me: &str) {
    let mut watch = Watch::default();
    let mut seen = 0;
    // What's kept without its password, and how often the game was asked for that.
    let mut without_password: Option<(Activity, u32)> = None;
    loop {
        let bot = turu::bot();
        // At once when a run or playlist starts or ends; options and the login are looked at
        // again.
        seen = bot.runs.wait_changed(seen, Duration::from_secs(2));
        let (activity, ran) = look(&bot, &watch);
        let (keeping, tries) = match (watch.change(&activity, ran), without_password.take()) {
            (Some(change), _) => (change, 0),
            (None, Some((kept, tries))) => (kept, tries),
            (None, None) => continue,
        };
        match keep(&bot, slot, me, &keeping) {
            Ok(Kept::Whole) => {}
            Ok(Kept::NoPassword) if tries + 1 < PASSWORD_TRIES => {
                without_password = Some((keeping.clone(), tries + 1));
            }
            Ok(Kept::NoPassword) => {
                tracing::warn!("The game didn't give the password: a restart may not log in");
            }
            Ok(Kept::Gone) => {
                tracing::info!("The tab is gone: nothing is kept for a restart any more");
                return;
            }
            // Tried again at the next look.
            Err(e) => {
                tracing::warn!("Couldn't keep the script for a restart: {e}");
                without_password = (tries > 0).then_some((keeping, tries));
                continue;
            }
        }
        watch.kept(keeping);
    }
}

/// What the tab does now, and whether a script or playlist has run in this process. Asks the game
/// nothing.
fn look(bot: &Bot, watch: &Watch) -> (Activity, bool) {
    // Before the runs: one that starts meanwhile is seen at the next look.
    let ran = bot.runs.ran_script() || bot.scheduler.has_run();
    // Who is, or was last, in the game; else the login a relogin would use.
    let username = bot.state.lock().username.clone();
    let account = Account {
        username: username
            .filter(|name| !name.trim().is_empty())
            .or_else(|| turu_bot::api::servers::login_name(bot)),
        server: Some(bot.servers.last_name()).filter(|s| !s.is_empty()),
    };
    // A playlist's scripts come and go under it.
    if let Some(id) = bot.scheduler.run_id() {
        return (Activity::Playlist { id, account }, ran);
    }
    // One an auto-relogin holds counts: it starts again.
    let run = bot
        .runs
        .all()
        .into_iter()
        .find(|r| r.kind == RunKind::Script);
    let Some((id, script)) = run.and_then(|r| Some((r.id, r.path?))) else {
        return (Activity::Idle, ran);
    };
    // The engine's own, written for one run and deleted after it: nothing to run again. Nor a
    // playlist's script after the playlist was stopped: it is stopping too.
    if turu_bot::script::is_generated(bot, &script) || bot.scheduler.started(id) {
        return (Activity::Idle, ran);
    }
    // Another script can be loaded while this one runs: the options are that one's then.
    let storage = if bot.scripts.loaded().as_ref() == Some(&script) {
        match bot.scripts.options() {
            ScriptOptionsState::Loaded(options) => options
                .path()
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned()),
            _ => None,
        }
    } else {
        watch.storage_of(id)
    };
    let running = Activity::Script {
        id,
        script,
        storage,
        account,
    };
    (running, ran)
}

/// How far [`keep`] got.
enum Kept {
    Whole,
    /// The game didn't answer what the password is.
    NoPassword,
    /// The files aren't this process's any more: the tab closed, or Turu quit.
    Gone,
}

/// Writes `activity` to the slot's files, and keeps its account's password if Accounts doesn't.
fn keep(bot: &Bot, slot: u32, me: &str, activity: &Activity) -> std::io::Result<Kept> {
    let files = Files::new(&Paths::new().root, slot);
    // The game is asked first: it can take a while.
    let saved = match activity {
        Activity::Idle => Saved::Ended,
        Activity::Playlist { account, .. } => Saved::Playlist {
            file: files.playlist(),
            account: known(bot, account),
        },
        Activity::Script {
            script,
            storage,
            account,
            ..
        } => Saved::Script {
            script: script.clone(),
            storage: storage.clone(),
            account: known(bot, account),
        },
    };
    let password = saved.username().map_or(Ok(None), |username| {
        turu_bot::api::servers::password_of(bot, username)
    });
    let mine = files.keep(me, &saved, |before| {
        if matches!(saved, Saved::Playlist { .. }) {
            let scripts = bot.paths.scripts_dir();
            turu_frontend::restart::replace(&files.playlist(), |file| {
                bot.scheduler
                    .save(file, &scripts)
                    .map_err(std::io::Error::other)
            })?;
        }
        if let Some(username) = before.and_then(Saved::username)
            && saved
                .username()
                .is_none_or(|now| password_key(slot, now) != password_key(slot, username))
        {
            forget_password(&password_key(slot, username));
        }
        if let (Some(username), Ok(Some(password))) = (saved.username(), &password) {
            keep_password(slot, username, password);
        }
        Ok(())
    })?;
    Ok(match (mine, password) {
        (false, _) => Kept::Gone,
        (true, Ok(_)) => Kept::Whole,
        (true, Err(_)) => Kept::NoPassword,
    })
}

/// `account`, with what only the game knows of it.
fn known(bot: &Bot, account: &Account) -> Account {
    Account {
        username: account
            .username
            .clone()
            .or_else(|| turu_bot::api::servers::cached_username(bot).ok().flatten()),
        server: bot
            .flash
            .get_opt::<String>("objServerInfo.sName")
            .ok()
            .flatten()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s != "null")
            .or_else(|| account.server.clone()),
    }
}

/// Keeps `username`'s password for slot `slot`'s restart, unless Accounts has the same.
fn keep_password(slot: u32, username: &str, password: &str) {
    let key = password_key(slot, username);
    let in_accounts = turu_bot::accounts::password(username.trim()).ok().flatten();
    let kept = if in_accounts.as_deref() == Some(password) {
        crate::storage::KeystoreStore.delete(&key)
    } else {
        crate::storage::KeystoreStore.set(&key, password)
    };
    if let Err(e) = kept {
        tracing::warn!("The restart won't log in by itself: {e}");
        return;
    }
    // Older than the one the game has just logged in with.
    forget_password(&old_password_key(username));
}

fn forget_password(key: &str) {
    if let Err(e) = crate::storage::KeystoreStore.delete(key) {
        tracing::warn!("Couldn't forget the restart's password: {e}");
    }
}

/// Forgets what slot `slot` was doing, with the password kept for it: its tab closed, a new one
/// opens there, or Turu quit. Its process, which may still run, keeps nothing more.
pub(crate) fn forget(root: &Path, slot: u32) {
    let forgotten = Files::new(root, slot).forget(|saved| {
        if let Some(username) = saved.username() {
            forget_password(&password_key(slot, username));
            forget_password(&old_password_key(username));
        }
    });
    if let Err(e) = forgotten {
        tracing::warn!("Couldn't forget slot {slot}'s script for a restart: {e}");
    }
}

/// Quit Turu (a tab's notification, `SlotService.kt`): nothing comes back by itself afterwards.
/// Every slot's running script is forgotten, and the open tabs' records load their scripts
/// instead of running them (as a slot held after kills for memory does), so the tabs that come
/// back when Turu is opened again are logged in, their scripts waiting for Start. Runs in the slot
/// whose notification was tapped, before the slots are stopped.
pub(crate) fn quit() {
    let root = Paths::new().root;
    let _ = std::fs::remove_file(root.join(OLD_FILE));
    let dir = turu_frontend::slots::dir(&root);
    for slot in 1..=turu_frontend::slots::POOL {
        forget(&root, slot);
        let Some(mut record) = SlotRecord::read(&dir, slot) else {
            continue;
        };
        let loaded = turu_frontend::memory_kills::held_args(&record.args);
        if loaded != record.args {
            record.args = loaded;
            if let Err(e) = record.write(&dir, slot) {
                tracing::warn!("Quit: couldn't keep slot {slot}'s script from running again: {e}");
            }
        }
    }
    tracing::info!("Quit Turu: no script comes back by itself");
}
