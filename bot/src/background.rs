//! The bot's own threads (VibeSkua: the 20 ms "ScriptInterface" timer and the startup
//! handler): answers `turu.swf`'s startup calls, finishes packet work that needs Flash, keeps
//! the options applied in game and watches for disconnects (auto-relogin).

use crate::Bot;
use crate::api::inventory::{self, Container};
use crate::api::{map, servers};
use crate::control::Topics;
use crate::events::{BotEvent, Work};
use crate::models::ItemBase;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

pub(crate) fn start(bot: &Arc<Bot>) {
    let work_rx = bot.events.work_rx.clone();
    let weak = Arc::downgrade(bot);
    std::thread::Builder::new()
        .name("Turu Startup".into())
        .spawn(move || {
            while let Ok(work) = work_rx.recv() {
                let Some(bot) = weak.upgrade() else { break };
                do_work(&bot, work);
            }
        })
        .expect("couldn't start the bot's startup thread");

    let weak = Arc::downgrade(bot);
    std::thread::Builder::new()
        .name("ScriptInterface".into())
        .spawn(move || timer(weak))
        .expect("couldn't start the bot's timer thread");
}

/// Asks turu.swf what it is, then has it load the game's client at the client's frame rate.
fn load_client(bot: &Arc<Bot>) -> crate::BotResult<()> {
    // VibeSkua's "Client Animation Frame-rate": the client runs at this rate until the game's
    // FPS setting (or Set FPS) applies in game. At turu.swf's own (30) it needs no argument.
    let fps = bot.settings.read().client_frame_rate();
    for gone in ["TURU_HOST_SWF", "TURU_HOST_PARITY"] {
        if std::env::var_os(gone).is_some() {
            bot.logs.debug.push(format!(
                "{gone} has no effect any more: Turu runs its own host SWF, turu.swf"
            ));
        }
    }
    if let Some(info) = bot.flash.ask_host_info() {
        bot.logs
            .debug
            .push(format!("Host SWF: {} version {}", info.name, info.version));
    }
    // R5: the player reports the packets; the SWF needn't keep SmartFox's debug messages.
    if bot.flash.player_packets()
        && let Err(e) = bot.flash.call("setPacketCapture", vec![false.into()])
    {
        tracing::debug!("setPacketCapture failed: {e}");
    }
    let args = fps.map(|fps| vec![fps.into()]).unwrap_or_default();
    bot.flash.call("loadClient", args).map(|_| ())
}

fn do_work(bot: &Arc<Bot>, work: Work) {
    let result = match &work {
        Work::LoadClient => load_client(bot),
        Work::AutoLogin => {
            // Logging in takes a while; items added meanwhile still need this thread.
            let bot = bot.clone();
            std::thread::Builder::new()
                .name("Turu Login".into())
                .spawn(move || crate::startup::auto_login(&bot))
                .map(|_| ())
                .map_err(|e| crate::BotError::Other(e.to_string()))
        }
        Work::SetBackground => {
            std::thread::sleep(Duration::from_secs(1));
            bot.flash
                .call(
                    "setBackgroundValues",
                    vec!["Generic2.swf".into(), "".into()],
                )
                .map(|_| ())
        }
        Work::ItemAdded {
            item_id,
            quantity_now,
            fallback,
        } => {
            item_added(bot, *item_id, *quantity_now, fallback);
            Ok(())
        }
        Work::BankItemAdded {
            item_id,
            quantity_now,
        } => {
            let item = find(bot, Container::Bank, *item_id).unwrap_or_else(|| ItemBase {
                id: *item_id,
                ..Default::default()
            });
            bot.events.emit(BotEvent::ItemAddedToBank {
                item,
                quantity_now: *quantity_now,
            });
            Ok(())
        }
        Work::CounterAttack { faded, pause } => {
            crate::api::combat::counter_attack_work(bot, *faded, *pause)
        }
    };
    if let Err(e) = result {
        bot.logs
            .debug
            .push(format!("Startup call {work:?} failed: {e}"));
    }
}

fn find(bot: &Bot, container: Container, id: i64) -> Option<ItemBase> {
    inventory::get_item(bot, container, crate::api::NameOrId::Id(id))
        .ok()
        .flatten()
}

/// VibeSkua `addItems`: the item is in the inventory or temp inventory (`ItemDropped` with
/// `addedToInv`; a drop unless temp), else in the bank (`ItemAddedToBank`).
fn item_added(bot: &Bot, item_id: i64, quantity_now: i64, fallback: &ItemBase) {
    let found =
        find(bot, Container::Inventory, item_id).or_else(|| find(bot, Container::TempInv, item_id));
    match found {
        Some(item) => {
            if !item.temp {
                bot.state.lock().stats.drops += 1;
            }
            bot.events.emit(BotEvent::ItemAdded { item, quantity_now });
        }
        None => match find(bot, Container::Bank, item_id) {
            Some(item) => bot.events.emit(BotEvent::ItemAddedToBank {
                quantity_now: item.quantity,
                item,
            }),
            // Couldn't look it up: pass on what the packet said.
            None => bot.events.emit(BotEvent::ItemAdded {
                item: fallback.clone(),
                quantity_now,
            }),
        },
    }
    bot.control.fire(Topics::ITEMS);
}

/// How often the timer checks that you're still in game, and the loading screen while in game,
/// when turu.swf hasn't said either changed (Turu: VibeSkua checks both on every 20 ms tick and
/// the loading screen every 100 ms, where a call to the game is nearly free; here each is a
/// trip to the player's thread, and these were about half of all calls). turu.swf's `world` and
/// `loading` events (M5 of HOST_SWF_PROPOSAL.md) make it look at once; these only catch what an
/// event missed. Out of game the timer checks on every tick, so a login is caught, and
/// `catchPackets` sent, as soon as the world appears.
const IN_GAME_CHECK: Duration = Duration::from_secs(1);
const IN_GAME_LOAD_CHECK: Duration = Duration::from_secs(1);
/// How often the timer asks whether you were kicked when turu.swf's `kicked` event hasn't said
/// so (VibeSkua: every 1 s). The event makes it look at once.
const KICK_CHECK: Duration = Duration::from_secs(10);

/// 20 ms tick (VibeSkua `ScriptInterface.ScriptTimer`): tracks login state, calls
/// `catchPackets` once per login, sends rest packets every 1200 ms and applies the options
/// every 250 ms while playing. Its watchdog starts auto-relogin on an unexpected disconnect,
/// a kick (checked on turu.swf's `kicked` event, and every [`KICK_CHECK`]) or a loading screen that's stuck (checked every 100 ms, in game
/// every [`IN_GAME_LOAD_CHECK`]).
fn timer(weak: Weak<Bot>) {
    let mut last_options = Instant::now();
    let mut last_rest = Instant::now();
    let mut last_kick_check = Instant::now();
    let mut kick_mark = None;
    let mut last_load_check = Instant::now();
    let mut last_game_check = Instant::now();
    let mut last_gameplay = Instant::now();
    let mut last_vitals = Instant::now();
    let mut last_target_auras = Instant::now();
    let mut last_monster_hud = Instant::now();
    let mut load = LoadWatch::default();
    // The events when the game and the loading screen were last checked.
    let mut game_mark = None;
    let mut load_mark = None;
    let mut in_game_timed_out = false;
    let mut lever = LeverAb::from_env();
    loop {
        std::thread::sleep(Duration::from_millis(20));
        let Some(bot) = weak.upgrade() else { break };
        if !bot.state.lock().game_loaded || !bot.flash.has_host() {
            continue;
        }
        if in_game_timed_out && last_game_check.elapsed() < IN_GAME_CHECK {
            continue;
        }
        let checked_in_game = bot.state.lock().in_game;
        let session_changed = game_mark
            .as_ref()
            .is_none_or(|mark| bot.control.fired_since(mark, Topics::SESSION));
        let in_game =
            if !checked_in_game || session_changed || last_game_check.elapsed() >= IN_GAME_CHECK {
                let mark = bot.control.mark();
                let (in_game, timed_out) =
                    resolve_in_game(checked_in_game, crate::api::player::is_in_game(&bot));
                last_game_check = Instant::now();
                if !timed_out {
                    game_mark = Some(mark);
                }
                if timed_out && !in_game_timed_out {
                    bot.logs.debug.push(
                        "In-game check timed out waiting for Flash; keeping last session state.",
                    );
                }
                in_game_timed_out = timed_out;
                if timed_out {
                    // The player thread just stalled for CALL_TIMEOUT; skip follow-up Flash calls
                    // and zeroed gameplay readings until the next IN_GAME_CHECK.
                    continue;
                }
                in_game
            } else {
                true
            };
        let (was_in_game, catching, intentional, hand_login) = {
            let mut state = bot.state.lock();
            let was = state.in_game;
            state.in_game = in_game;
            if in_game {
                state.ever_in_game = true;
            }
            if !in_game && was {
                // The session ended: its drops and quest state are gone (its guild roster too,
                // below).
                state.drops.clear();
                state.clear_quest_tracking();
            }
            if in_game && !was {
                // A new login re-arms auto-relogin. VibeSkua clears it on every tick in game,
                // but the world stays up for a moment after you click Logout: the lost
                // connection that follows would then relog you.
                state.intentional_logout = false;
                // A login from the server list got in: the watchdog looks after it from now.
                state.hand_login = false;
            } else if !in_game {
                state.catching_packets = false;
            }
            (
                was,
                state.catching_packets,
                state.intentional_logout,
                state.hand_login,
            )
        };
        if !in_game && was_in_game {
            bot.guild.left_game();
            crate::api::combat::left_game(&bot);
        }
        if !in_game && was_in_game && bot.vitals.is_active() {
            bot.vitals.clear();
        }
        if !in_game && was_in_game && bot.target_auras.is_active() {
            bot.target_auras.clear();
        }
        if !in_game && was_in_game && bot.monster_hud.is_active() {
            bot.monster_hud.clear();
        }
        if !in_game
            && (was_in_game || bot.scripts.is_running())
            && !intentional
            && !hand_login
            && !bot.servers.is_relogging()
        {
            let (auto, watchdog) = {
                let o = bot.opts();
                (o.auto_relogin, o.relogin_watchdog)
            };
            if auto && watchdog {
                bot.log("Unexpected disconnection detected by watchdog. Triggering auto re-login.");
                servers::begin_logout(&bot, false);
            }
        }
        let kick_shown = kick_mark
            .as_ref()
            .is_none_or(|mark| bot.control.fired_since(mark, Topics::KICKED));
        if kick_shown || last_kick_check.elapsed() >= KICK_CHECK {
            last_kick_check = Instant::now();
            kick_mark = Some(bot.control.mark());
            if !bot.servers.is_relogging()
                && bot.opts().auto_relogin
                && !bot.state.lock().intentional_logout
                && servers::kicked(&bot).unwrap_or(false)
            {
                bot.log("Player kick detected. Triggering auto re-login.");
                servers::begin_logout(&bot, false);
            }
        }
        let load_check = if in_game {
            IN_GAME_LOAD_CHECK
        } else {
            Duration::from_millis(100)
        };
        // Out of game every check; in game when `loading` fired or the fallback is due. While
        // the screen stays up, the watchdog still needs the fallback's looks to time it.
        let loading_changed = load_mark
            .as_ref()
            .is_none_or(|mark| bot.control.fired_since(mark, Topics::LOADING));
        if last_load_check.elapsed() >= load_check || (in_game && loading_changed) {
            last_load_check = Instant::now();
            load_mark = Some(bot.control.mark());
            check_stuck_loading(&bot, &mut load);
        }
        // Advanced Stats track connected gameplay whether or not a script runs.
        // Hidden/headless tabs sample less often to save Flash calls and AS3 inventory scans;
        // login/logout transitions still sample immediately so session clocks start/stop on time.
        let hidden = bot.state.lock().hidden_tab;
        let gameplay_every = if in_game && (hidden || bot.opts().headless_mode) {
            GAMEPLAY_STATS_HIDDEN_EVERY
        } else {
            GAMEPLAY_STATS_EVERY
        };
        if in_game != was_in_game || last_gameplay.elapsed() >= gameplay_every {
            last_gameplay = Instant::now();
            let reading = in_game.then(|| player_reading(&bot));
            bot.state
                .lock()
                .stats
                .update_gameplay(reading, Instant::now());
        }
        if !in_game {
            // Streamer Mode masks the login screen too, and hidden-tab / Headless Mode FPS
            // throttling still applies (and restores) out of game.
            if last_options.elapsed() >= Duration::from_millis(250) && bot.state.lock().game_loaded
            {
                last_options = Instant::now();
                if let Err(e) = crate::api::options::apply_out_of_game(&bot) {
                    tracing::debug!("Applying out-of-game options failed: {e}");
                }
            }
            continue;
        }
        if !catching {
            on_login(&bot);
        }
        if let Some(lever) = &mut lever {
            lever.tick(&bot);
        }
        // The Player HUD's room, while it is shown: packets keep it, so the game is read only when
        // they can't (no room yet, a gap); at most once a second, a failed read too.
        let hud_shown = bot.settings.read().show_player_hud;
        if !hud_shown && bot.vitals.is_active() {
            // Turned off (from any of its switches): stop following the packets.
            bot.vitals.clear();
        }
        if hud_shown && bot.vitals.refresh_due() && last_vitals.elapsed() >= Duration::from_secs(1)
        {
            last_vitals = Instant::now();
            if let Err(e) = bot.vitals.refresh(&bot) {
                bot.logs
                    .debug
                    .push(format!("Player HUD: reading the room failed: {e}"));
            }
        }
        // The Target Auras HUD, while it is shown and you are in game: packets keep it, the game
        // is read for what they can't say (names, a target's earlier auras), at most once a second.
        let auras_shown = in_game && bot.settings.read().show_target_auras;
        if auras_shown != bot.target_auras.is_active() {
            if auras_shown {
                bot.target_auras.start();
            } else {
                bot.target_auras.clear();
            }
        }
        if auras_shown
            && bot.target_auras.refresh_due()
            && last_target_auras.elapsed() >= Duration::from_secs(1)
        {
            last_target_auras = Instant::now();
            if let Err(e) = bot.target_auras.refresh(&bot) {
                bot.logs
                    .debug
                    .push(format!("Target Auras: reading the game failed: {e}"));
            }
        }
        // The Monster HUD, the same way: packets keep it, the game is read for the room when it
        // is switched on in one, a gap, and where your cell's pairs stand.
        let monsters_shown = in_game && bot.settings.read().show_monster_hud;
        if monsters_shown != bot.monster_hud.is_active() {
            if monsters_shown {
                bot.monster_hud.start();
            } else {
                bot.monster_hud.clear();
            }
        }
        if monsters_shown
            && bot.monster_hud.refresh_due()
            && last_monster_hud.elapsed() >= Duration::from_secs(1)
        {
            last_monster_hud = Instant::now();
            if let Err(e) = bot.monster_hud.refresh(&bot) {
                bot.logs
                    .debug
                    .push(format!("Monster HUD: reading the game failed: {e}"));
            }
        }

        let rest_due =
            bot.opts().rest_packets && last_rest.elapsed() >= Duration::from_millis(1200);
        let options_due = last_options.elapsed() >= Duration::from_millis(250)
            && crate::api::options::needs_apply(&bot);
        if !rest_due && !options_due {
            continue;
        }
        if !crate::api::player::alive(&bot).unwrap_or(false) {
            continue;
        }
        if rest_due && !crate::api::player::in_combat(&bot).unwrap_or(true) {
            last_rest = Instant::now();
            let _ = crate::api::send::packet(&bot, "%xt%zm%restRequest%1%%", "String");
        }
        if options_due {
            last_options = Instant::now();
            if let Err(e) = crate::api::options::apply(&bot) {
                tracing::debug!("Applying options failed: {e}");
            }
        }
    }
}

/// How often the gameplay rates are sampled (VibeSkua's `gameplayStats` limit).
const GAMEPLAY_STATS_EVERY: Duration = Duration::from_millis(1000);
/// Reduced gameplay sampling interval while hidden or in Headless Mode (delta/rate math is
/// elapsed-time based, so XP/gold/kill rates stay accurate with 5x fewer Flash calls).
const GAMEPLAY_STATS_HIDDEN_EVERY: Duration = Duration::from_secs(5);

/// What VibeSkua's `ScriptTimer` hands `Stats.UpdateGameplaySnapshot` (read before taking the
/// state lock; a failed read is 0, as its bindings' defaults).
fn player_reading(bot: &Bot) -> crate::stats::PlayerReading {
    // One call for the avatar's numbers (turu.swf's `getMany`).
    let values = bot
        .flash
        .get_many(&[
            ("exp", "world.myAvatar.objData.intExp"),
            ("expToLevel", "world.myAvatar.objData.intExpToLevel"),
            ("level", "world.myAvatar.dataLeaf.intLevel"),
            ("gold", "world.myAvatar.objData.intGold"),
            ("cp", "world.myAvatar.objData.iCurCP"),
            ("cpToRank", "world.myAvatar.objData.iCPToRank"),
            ("rank", "world.myAvatar.objData.iRank"),
        ])
        .unwrap_or_default();
    let int = |key: &str| crate::api::packets::num(values.get(key)).unwrap_or(0);
    // Not the whole inventory (0.4 MB of a member's, once a second): see `inventory::matching_where`.
    let class_id = inventory::current_class_item(bot)
        .ok()
        .flatten()
        .map_or(0, |i| i.id);
    crate::stats::PlayerReading {
        experience: int("exp"),
        required_experience: int("expToLevel"),
        level: int("level"),
        gold: int("gold"),
        class_id,
        // iCurCP is progress within the current rank; iCPToRank is that rank's requirement.
        class_points: int("cp"),
        class_points_to_rank: int("cpToRank"),
        class_rank: int("rank"),
    }
}

/// `TURU_LEVER_AB=<lever>:<seconds>` (HOST_SWF_PROPOSAL.md M7a): turns one of turu.swf's levers
/// (`stopAnimations`, `mouseOff`, `stripFilters`, `lowQuality`, `cacheStatic`, `eventsOff`) on and off in
/// turns of that many seconds while in game, logging each turn (`turu_perf`: `lever ... on:
/// {changed, failed}`, then a census of the clips that play),
/// so the frame times around it can be compared within one session. While it's on, it's
/// applied again on a new map and every few seconds (players come and go).
struct LeverAb {
    name: String,
    every: Duration,
    on: bool,
    turned: Instant,
    refreshed: Instant,
    map_mark: Option<crate::control::Mark>,
}

/// How often a lever that's on is applied again.
const LEVER_REFRESH: Duration = Duration::from_secs(5);

impl LeverAb {
    fn from_env() -> Option<Self> {
        let value = std::env::var("TURU_LEVER_AB").ok()?;
        let (name, seconds) = value.split_once(':')?;
        let seconds: u64 = seconds.trim().parse().ok().filter(|s| *s > 0)?;
        tracing::info!(target: "turu_perf", "lever {name}: on and off in turns of {seconds} s");
        Some(Self {
            name: name.trim().to_owned(),
            every: Duration::from_secs(seconds),
            on: false,
            turned: Instant::now(),
            refreshed: Instant::now(),
            map_mark: None,
        })
    }

    fn tick(&mut self, bot: &Bot) {
        if self.turned.elapsed() >= self.every {
            self.turned = Instant::now();
            self.on = !self.on;
            match bot
                .flash
                .call("setLever", vec![self.name.as_str().into(), self.on.into()])
            {
                Ok(answer) => {
                    tracing::info!(
                        target: "turu_perf",
                        "lever {} {}: {answer}",
                        self.name,
                        if self.on { "on" } else { "off" }
                    );
                    // Where the game's playing clips are, to aim the levers.
                    if let Ok(census) = bot
                        .flash
                        .call("setLever", vec!["census".into(), true.into()])
                    {
                        tracing::info!(target: "turu_perf", "lever census: {census}");
                    }
                }
                Err(e) => tracing::info!(target: "turu_perf", "lever {}: {e}", self.name),
            }
            self.refreshed = Instant::now();
            self.map_mark = Some(bot.control.mark());
            return;
        }
        let new_map = self
            .map_mark
            .as_ref()
            .is_some_and(|mark| bot.control.fired_since(mark, Topics::MAP));
        if self.on && (new_map || self.refreshed.elapsed() >= LEVER_REFRESH) {
            self.refreshed = Instant::now();
            self.map_mark = Some(bot.control.mark());
            let _ = bot
                .flash
                .call("setLever", vec!["refresh".into(), true.into()]);
        }
    }
}

/// Once per login: `catchPackets` and remember who we are and where.
fn on_login(bot: &Bot) {
    if let Err(e) = bot.flash.call("catchPackets", vec![]) {
        tracing::debug!("catchPackets failed: {e}");
        return;
    }
    let username = crate::api::player::username(bot)
        .ok()
        // The path itself where the game has none (`servers::cached_username`).
        .filter(|u| !u.trim().is_empty() && u != "loginInfo.strUsername");
    bot.servers.set_last(
        crate::api::player::server_ip(bot).unwrap_or_default(),
        bot.flash
            .get_or("objServerInfo.sName", String::new())
            .unwrap_or_default(),
    );
    // With the perf log on, turu.swf reports the gaps between frames as often (M7a).
    if let Some(seconds) = std::env::var("TURU_PERF_LOG")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| *s > 0.0)
        && let Err(e) = bot
            .flash
            .call("setFrameReport", vec![seconds.max(1.0).into()])
    {
        tracing::debug!("setFrameReport failed: {e}");
    }
    let mut state = bot.state.lock();
    state.catching_packets = true;
    if let Some(username) = username {
        state.set_username(username);
    }
}

/// The loading screen's message and since when it shows.
struct LoadWatch {
    detail: String,
    since: Instant,
    /// The watchdog already recovered from this message.
    recovered: bool,
}

impl LoadWatch {
    fn new(detail: String) -> Self {
        Self {
            detail,
            since: Instant::now(),
            recovered: false,
        }
    }
}

impl Default for LoadWatch {
    fn default() -> Self {
        Self::new(String::new())
    }
}

/// Whether `mcConnDetail.txtDetail.text` reports a lost connection (VibeSkua checks only
/// `"has been lost"`, but AQW's session-restore failure screen says `"Connection to the server
/// was lost and your session could not be restored. Please log in again."`).
fn is_connection_lost_detail(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("has been lost")
        || lower.contains("connection to the server was lost")
        || lower.contains("session could not be restored")
}

/// VibeSkua `CheckStuckonLoading`: a lost-connection detail starts auto-relogin; a message
/// that doesn't change for `LoadTimeout` gets the map reloaded ("loading map") or a relogin
/// (a logout without auto-relogin).
fn check_stuck_loading(bot: &Arc<Bot>, load: &mut LoadWatch) {
    let detail = servers::conn_detail(bot);
    if detail == "null" {
        *load = LoadWatch::new(detail);
        return;
    }
    let relogging = bot.servers.is_relogging();
    let timeout = Duration::from_millis(bot.opts().load_timeout.max(0) as u64);
    if is_connection_lost_detail(&detail) && !relogging {
        // Checked 10 times a second: without auto-relogin there's nothing to start (or log).
        let leave = {
            let state = bot.state.lock();
            state.intentional_logout || state.hand_login
        };
        if bot.opts().auto_relogin && !leave {
            bot.log("Connection lost detected. Triggering auto re-login.");
            servers::begin_logout(bot, false);
        }
    } else if load.since.elapsed() >= timeout && detail == load.detail && !relogging {
        // Turu: once logged out, recover from a message only once. The recovery is a logout,
        // and a message that stays on the login screen after it ("Authenticating Account
        // Info..." after a login that never finished) had it logging out every LoadTimeout,
        // getting in the way of logging in.
        // Turu: nor from one a login from the server list left: the game shows its error there
        // ("Server is full. Try another server") until the user goes back to the list, and a
        // logout would throw them out of it.
        let skip = {
            let state = bot.state.lock();
            !state.in_game && (load.recovered || state.hand_login)
        };
        if !skip {
            bot.log(format!(
                "Stuck on the loading screen (\"{detail}\"). Recovering."
            ));
            recover_stuck_loading(bot, detail.contains("loading map"));
            load.recovered = true;
        }
        // Turu: wait another LoadTimeout before trying again (VibeSkua's timer is blocked by
        // the recovery instead).
        load.since = Instant::now();
    }
    if detail != load.detail {
        *load = LoadWatch::new(detail);
    }
}

/// Off the timer thread, as joining a map waits.
fn recover_stuck_loading(bot: &Arc<Bot>, loading_map: bool) {
    let bot = bot.clone();
    let _ = std::thread::Builder::new()
        .name("Turu Load Watchdog".into())
        .spawn(move || {
            if loading_map {
                let last_map = bot.state.lock().last_map.clone();
                let _ = map::join(&bot, "battleon", "Enter", "Spawn", false, true);
                let _ = map::reload(&bot);
                // VibeSkua checks again in a 500-tick handler (10 s).
                std::thread::sleep(Duration::from_secs(10));
                if servers::conn_detail(&bot) != "loading map" {
                    if let Some(map) = last_map {
                        let _ = map::join(&bot, &map, "Enter", "Spawn", false, true);
                    }
                    return;
                }
            }
            // Turu: a login from the server list is the user's: back to the login screen.
            if bot.opts().auto_relogin && !bot.state.lock().hand_login {
                servers::begin_logout(&bot, false);
            } else if let Err(e) = servers::logout(&bot) {
                bot.logs
                    .debug
                    .push(format!("Logout after a stuck load failed: {e}"));
            }
        });
}

/// Resolves `player::is_in_game` for the background timer.
///
/// Turu: a `HostError::Timeout` means the player thread stalled briefly (for example under Android
/// background CPU throttling or a heavy GC/trim), not that the game session actually ended.
/// Preserving `checked_in_game` avoids a false-positive watchdog relogin; a real disconnect still
/// fires via `connectionLost`, server `logout`, or the next successful `is_in_game` check.
fn resolve_in_game(checked_in_game: bool, result: crate::BotResult<bool>) -> (bool, bool) {
    match result {
        Ok(in_game) => (in_game, false),
        Err(crate::BotError::Host(crate::HostError::Timeout)) => (checked_in_game, true),
        Err(_) => (false, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BotError, HostError};

    #[test]
    fn in_game_timeout_preserves_previous_state() {
        assert_eq!(
            resolve_in_game(true, Err(BotError::Host(HostError::Timeout))),
            (true, true)
        );
        assert_eq!(
            resolve_in_game(false, Err(BotError::Host(HostError::Timeout))),
            (false, true)
        );
        assert_eq!(
            resolve_in_game(true, Err(BotError::Host(HostError::Closed))),
            (false, false)
        );
        assert_eq!(resolve_in_game(true, Ok(false)), (false, false));
        assert_eq!(resolve_in_game(false, Ok(true)), (true, false));
    }

    #[test]
    fn connection_lost_detail_matches_session_restore_failure() {
        assert!(is_connection_lost_detail("Connection has been lost."));
        assert!(is_connection_lost_detail(
            "Connection to the server was lost and your session could not be restored. Please log in again."
        ));
        assert!(is_connection_lost_detail(
            "Your session could not be restored."
        ));
        assert!(!is_connection_lost_detail("Loading map..."));
        assert!(!is_connection_lost_detail("Server is full"));
    }
}
