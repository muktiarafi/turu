//! Turu Mas's notification (`TuruAirService.kt`, through Kotlin's `Bridge`), as Turu's Android
//! app has it (`android/src/notify.rs`): the loaded script's state, Pause and Stop while it runs,
//! Start while it's loaded and stopped (the active tab's), a line per tab with several, and the
//! wake and Wi-Fi locks held while any tab is logged in or has active background work. A thread
//! here sends the state every 2 s, when it changed, and keeps `android-tabs.json` up to date.

use crate::host::BRIDGE;
use crate::java::Bridge;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use jni::{Env, EnvUnowned};
use std::sync::Arc;
use std::time::Duration;
use turu_bot::Bot;
use turu_frontend::turu;

/// `Bridge.nativeAction(action)`: the notification's buttons ("start", "pause", "stop").
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_muktiarafi_turu_air_Bridge_nativeAction<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    action: JString<'local>,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            let action = action.try_to_string(env)?;
            // Off the calling thread: stopping waits for the script's stop handlers.
            turu::spawn_action("Notification", move |bot| {
                match action.as_str() {
                    "start" => start(bot),
                    "stop" => turu_bot::script::stop(bot),
                    "pause" => {
                        let paused = bot.control.is_paused();
                        turu_bot::script::set_paused(bot, !paused);
                    }
                    other => tracing::warn!("Unknown notification action {other}"),
                }
                Ok(())
            });
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// The notification's Start: the loaded script, under Script Loader's rules, silently (nobody may
/// be looking at the app to answer the Script Options window: the saved options are used).
fn start(bot: &Arc<Bot>) {
    if !can_start(bot) {
        return;
    }
    if let Err(e) = turu_bot::script::start_silent(bot) {
        bot.log(format!("Couldn't start the script: {e}"));
    }
}

/// A script is loaded, it doesn't run, neither Auto nor a Console snippet does, and no
/// auto-relogin is under way (relogin restarts the script itself).
fn can_start(bot: &Bot) -> bool {
    bot.scripts.loaded().is_some()
        && !bot.scripts.status().is_active()
        && !bot.auto.is_running()
        && !bot.scripts.is_snippet_running()
        && !bot.servers.is_relogging()
}

/// What the notification shows.
#[derive(Clone, PartialEq)]
struct Status {
    title: String,
    text: String,
    running: bool,
    paused: bool,
    startable: bool,
    /// Some tab is logged in or has background work (in game, script, Auto, snippet, playlist,
    /// Butler follow, or relogin): the wake and Wi-Fi locks are held.
    awake: bool,
}

/// The tab's script's name, while one is loaded.
fn script_name(bot: &Bot) -> Option<String> {
    bot.scripts
        .loaded()
        .and_then(|path| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
}

/// One tab's line, as Turu's Android app has it: "Name is farming", ... With one tab the name is
/// left out of the logged-out states ("Not logged in").
fn tab_line(bot: &Bot, named: bool) -> String {
    let who = turu::tab_label(bot);
    let (state, alone) = match (bot.state.lock().in_game, bot.scripts.is_running()) {
        (true, true) => return format!("{who} is farming"),
        (true, false) => return format!("{who} is in game, no script running"),
        (false, _) if bot.servers.is_relogging() => ("logging back in", "Logging back in"),
        (false, _) => ("not logged in", "Not logged in"),
    };
    if named {
        format!("{who}: {state}")
    } else {
        alone.to_owned()
    }
}

/// Whether this tab needs the CPU and Wi-Fi kept awake in the background: logged into the game
/// (so Doze doesn't freeze SmartFox heartbeats/keepalives), a script, Auto Attack / Auto Hunt,
/// Console snippet, Scheduler playlist, Butler follow, or an auto-relogin under way (which stops
/// the script while it reconnects).
fn keep_awake(bot: &Bot) -> bool {
    bot.scripts.is_running()
        || bot.auto.is_running()
        || bot.scripts.is_snippet_running()
        || bot.scheduler.is_running()
        || bot.servers.is_relogging()
        || bot.butler.following().is_some()
        || bot.state.lock().in_game
}

fn status() -> Status {
    let bot = turu::bot();
    let tabs = turu::tabs();
    let running = bot.scripts.is_running();
    let paused = running && bot.control.is_paused();
    let title = match (script_name(&bot), running) {
        (Some(name), true) => format!("{name} {}", if paused { "paused" } else { "running" }),
        (Some(name), false) => format!("{name} loaded"),
        _ => "Turu Mas".to_owned(),
    };
    let text = if tabs.len() > 1 {
        // A line per tab, the active one marked: "▶ Name is farming (GoldFarm)".
        tabs.iter()
            .map(|(_, tab)| {
                let mark = if Arc::ptr_eq(tab, &bot) { "▶ " } else { "" };
                let script = script_name(tab)
                    .filter(|_| tab.scripts.is_running())
                    .map_or_else(String::new, |name| format!(" ({name})"));
                format!("{mark}{}{script}", tab_line(tab, true))
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        tab_line(&bot, false)
    };
    Status {
        title,
        text,
        running,
        paused,
        startable: can_start(&bot),
        awake: tabs.iter().any(|(_, tab)| keep_awake(tab)),
    }
}

/// Sends the state every 2 s, when it changed (from when the engine has started).
pub(crate) fn start_updates() {
    let spawned = std::thread::Builder::new()
        .name("Turu Notify".into())
        .spawn(|| {
            let mut shown: Option<Status> = None;
            let crash_dir = turu_frontend::crash_reports::dir();
            loop {
                turu_frontend::saved_tabs::save();
                turu_frontend::tabs_log::record(&crash_dir);
                let now = status();
                if shown.as_ref() != Some(&now) {
                    match send(&now) {
                        Ok(true) => shown = Some(now),
                        Ok(false) => {}
                        Err(e) => tracing::warn!("Couldn't update the notification: {e}"),
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    if let Err(e) = spawned {
        tracing::error!("Couldn't start the notification updates: {e}");
    }
}

/// `Bridge.status(title, text, running, paused, startable, awake)`; false before Kotlin's `Bridge` is
/// known.
fn send(status: &Status) -> jni::errors::Result<bool> {
    let Some(vm) = BRIDGE.get() else {
        return Ok(false);
    };
    crate::android::attach(vm, |env: &mut Env| {
        let title = env.new_string(&status.title)?;
        let text = env.new_string(&status.text)?;
        Bridge::status(
            env,
            &title,
            &text,
            status.running,
            status.paused,
            status.startable,
            status.awake,
        )?;
        Ok(true)
    })
}
