//! Live runtime driver connecting [`ProtocolHost`] to HTTPS [`crate::auth`], TCP SmartFoxServer
//! [`crate::socket::Session`], static map SWF metadata ([`crate::swf_meta::MapMetaLoader`]), and
//! [`turu_bot::Bot`].

use crate::auth::{self, DEFAULT_BASE_URL};
use crate::bridge::{PacketSink, ProtocolHost};
use crate::proxy::ProxyConfig;
use crate::socket::{AggroPoll, AggroProvider, PacketHook, Session, SessionConfig, SessionEvent};
use crate::swf_meta::{
    DEFAULT_MAP_WAIT_TIMEOUT, DEFAULT_MAPS_BASE_URL, HookTrigger, HpDrop, MapHook, MapHookTable,
    MapMetaLoader, SwfFetcher, default_fetcher_with_proxy,
};
use crate::wire::{self, Packet};
use crate::world::{WorldEvent, WorldState, inv_cat};
use crate::{Clock, ProtocolError, SystemClock};
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use turu_bot::Bot;

/// Configuration for a live [`ProtocolHost`] session.
pub struct LiveConfig {
    pub auth_base_url: String,
    pub maps_base_url: String,
    /// Optional custom map SWF fetcher. When `None`, `LiveDriver::new` uses
    /// `default_fetcher_with_proxy(config.proxy.clone())` so SWF downloads always follow
    /// `config.proxy`.
    pub swf_fetcher: Option<SwfFetcher>,
    pub map_hooks: MapHookTable,
    pub data_dir: Option<PathBuf>,
    /// Optional fixed `vParam` override (skips `gameversion` + `Game*.swf` discovery in tests).
    pub vparam_override: Option<String>,
    /// Delay between `loginResponse` and `%xt%zm%firstJoin%1%` (default 700 ms).
    pub first_join_delay: Duration,
    /// Optional outbound proxy URL (`socks5://`, `socks5h://`, or `http://`).
    /// Fails closed: never falls back to a direct connection.
    pub proxy: Option<String>,
}

impl std::fmt::Debug for LiveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveConfig")
            .field("auth_base_url", &self.auth_base_url)
            .field("maps_base_url", &self.maps_base_url)
            .field("map_hooks", &self.map_hooks)
            .field("data_dir", &self.data_dir)
            .field("vparam_override", &self.vparam_override)
            .field("first_join_delay", &self.first_join_delay)
            .field("proxy", &self.proxy.as_deref().map(|_| "<configured>"))
            .finish_non_exhaustive()
    }
}

impl Default for LiveConfig {
    fn default() -> Self {
        let data_dir = turu_bot::paths::Paths::new().root;
        let hooks_override = data_dir.join("map-hooks.json");
        Self {
            auth_base_url: DEFAULT_BASE_URL.to_owned(),
            maps_base_url: DEFAULT_MAPS_BASE_URL.to_owned(),
            swf_fetcher: None,
            map_hooks: MapHookTable::load(Some(&hooks_override)),
            data_dir: Some(data_dir),
            vparam_override: None,
            first_join_delay: Duration::from_millis(700),
            proxy: turu_frontend::turu::proxy_url(),
        }
    }
}

/// Outer owner of the dedicated Tokio runtime and `LiveDriverInner`.
///
/// Spawned tasks only ever capture `Arc<LiveDriverInner>` (never `Arc<LiveDriver>`), preventing
/// strong reference cycles and ensuring `tokio::runtime::Runtime` is never dropped from inside one
/// of its own worker threads.
pub struct LiveDriver {
    rt: Option<tokio::runtime::Runtime>,
    inner: Arc<LiveDriverInner>,
}

impl std::fmt::Debug for LiveDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDriver")
            .field("auth_base_url", &self.inner.auth_base_url)
            .field(
                "session_gen",
                &self.inner.session_gen.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl Drop for LiveDriver {
    fn drop(&mut self) {
        self.inner.disconnect_current_sync();
        if let Some(rt) = self.rt.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// From the first `moveToArea` to its `moveToCell`.
///
/// Turu: this and [`FIRST_CELL_SETUP_DELAY`] are half the game's. `CoreBots.relogin()` gives
/// `player.loaded` 2 s from `moveToArea` before it tries another server (Sentry TURU-ANDROID-1B),
/// and your data and then your inventory took up to 0.6 s and 1 s to come in the recorded sessions.
const INITIAL_MOVE_DELAY: Duration = Duration::from_millis(50);
/// [`CELL_SETUP_DELAY`] on the session's first map.
const FIRST_CELL_SETUP_DELAY: Duration = Duration::from_millis(100);
/// From a join's `moveToCell` to asking about the players in the cell, which the game does once
/// it has set the cell up (about 200 ms in the recorded sessions).
const CELL_SETUP_DELAY: Duration = Duration::from_millis(200);
/// Your inventory has to be there before `CoreBots.relogin()` gives up, with the slowest replies
/// in the recorded sessions (588 ms and 957 ms) and some time to spare.
const _: () = assert!(
    INITIAL_MOVE_DELAY.as_millis() + FIRST_CELL_SETUP_DELAY.as_millis() + 588 + 957 <= 1_700,
    "the first join's delays leave too little of the 2 s for player.loaded"
);
/// From your inventory to `mailList`: the game first loads what you wear (350 to 650 ms in the
/// recorded sessions).
const MAIL_LIST_DELAY: Duration = Duration::from_millis(500);
/// The cooldown of the game's own `getMapItem`.
const MAP_ITEM_COOLDOWN_MS: i64 = 1000;

struct LiveDriverInner {
    bot: Arc<Bot>,
    world: Arc<RwLock<WorldState>>,
    clock: Arc<dyn Clock>,
    rt_handle: tokio::runtime::Handle,
    http: reqwest::Client,
    proxy: Option<ProxyConfig>,
    auth_base_url: String,
    data_dir: Option<PathBuf>,
    vparam_override: Option<String>,
    first_join_delay: Duration,
    vparam: Mutex<Option<String>>,
    map_meta: Arc<MapMetaLoader>,
    session: Mutex<Option<Session>>,
    session_gen: AtomicU64,
    login_gen: AtomicU64,
    area_join_gen: AtomicU64,
    respawn_gen: AtomicU64,
    bank_fetch_gen: AtomicU64,
    /// Locked after `world`, never the other way around.
    hook_state: Mutex<HookState>,
    /// The turn-ins of map hooks whose delay isn't over: session and quest.
    turn_ins: Mutex<BTreeSet<(u64, i64)>>,
}

impl LiveDriver {
    pub fn new(
        bot: Arc<Bot>,
        world: Arc<RwLock<WorldState>>,
        config: LiveConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<Self>, ProtocolError> {
        let proxy = match config.proxy.as_deref() {
            Some(raw) => {
                let parsed = ProxyConfig::parse(raw)?;
                tracing::info!(
                    "turu_protocol: using outbound proxy {}",
                    parsed.redacted_url()
                );
                Some(parsed)
            }
            None => None,
        };
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("turu-protocol")
            .build()
            .map_err(ProtocolError::Io)?;
        let http = auth::http_client_with_proxy(proxy.as_ref())?;
        let swf_fetcher = config
            .swf_fetcher
            .unwrap_or_else(|| default_fetcher_with_proxy(config.proxy.clone()));
        let map_meta = Arc::new(MapMetaLoader::with_config(
            config.maps_base_url,
            swf_fetcher,
            config.map_hooks,
        ));
        let inner = Arc::new(LiveDriverInner {
            bot,
            world,
            clock,
            rt_handle: rt.handle().clone(),
            http,
            proxy,
            auth_base_url: config.auth_base_url,
            data_dir: config.data_dir,
            vparam_override: config.vparam_override,
            first_join_delay: config.first_join_delay,
            vparam: Mutex::new(None),
            map_meta,
            session: Mutex::new(None),
            session_gen: AtomicU64::new(0),
            login_gen: AtomicU64::new(0),
            area_join_gen: AtomicU64::new(0),
            respawn_gen: AtomicU64::new(0),
            bank_fetch_gen: AtomicU64::new(0),
            hook_state: Mutex::new(HookState::default()),
            turn_ins: Mutex::new(BTreeSet::new()),
        });
        Ok(Arc::new(Self {
            rt: Some(rt),
            inner,
        }))
    }

    pub fn map_meta(&self) -> &Arc<MapMetaLoader> {
        &self.inner.map_meta
    }
}

impl LiveDriverInner {
    fn send_raw(&self, packet: &str) {
        if let Some(session) = self.session.lock().as_ref()
            && let Err(e) = session.send(packet)
        {
            tracing::debug!("protocol: failed to send packet: {e}");
        }
    }

    /// Sends `packet` unless another session has taken the place of `generation`'s.
    fn send_in_session(&self, generation: u64, packet: &str) {
        let session = self.session.lock();
        // Checked under the session's lock, which a new session takes to replace it.
        if self.session_gen.load(Ordering::SeqCst) == generation
            && let Some(session) = session.as_ref()
            && let Err(e) = session.send(packet)
        {
            tracing::debug!("protocol: failed to send packet: {e}");
        }
    }

    async fn ensure_vparam(&self) -> String {
        if let Some(ref fixed) = self.vparam_override {
            return fixed.clone();
        }
        if let Some(cached) = self.vparam.lock().clone() {
            return cached;
        }
        let resolved =
            auth::resolve_vparam(&self.http, &self.auth_base_url, self.data_dir.as_deref()).await;
        *self.vparam.lock() = Some(resolved.clone());
        resolved
    }

    fn emit_flash_events(&self, events: &[WorldEvent]) {
        for ev in events {
            let (name, detail) = ev.flash_call_args();
            self.bot.on_flash_call(
                "event",
                vec![Value::String(name.to_owned()), Value::String(detail)],
            );
        }
    }

    /// Synchronous packet handler invoked on the `Session` actor thread **before**
    /// `Bot::on_socket`, guaranteeing `WorldState` is always up to date when `turu_bot` wakes
    /// scripts or `Work` handlers.
    fn handle_inbound_packet(self: &Arc<Self>, generation: u64, pkt: &Packet) {
        let now = self.clock.now_ms();
        let (events, side_effects) = {
            let mut w = self.world.write();
            // A new session resets the world under this lock: nothing of the last one's after it.
            if self.session_gen.load(Ordering::SeqCst) != generation {
                return;
            }
            let prev_frame = w.str_frame.clone();
            let prev_hp = w
                .uo_tree
                .get(&w.me_key())
                .map(|leaf| inv_cat::val_i64(leaf.get("intHP")))
                .unwrap_or(1);
            let prev_room = w.cur_room;
            let first_map = w.str_map_name.is_empty();
            let had_inventory = w.inv_loaded;
            let before = if changes_monster_hp(pkt) {
                monster_hp(&w)
            } else {
                BTreeMap::new()
            };
            let events = w.on_packet(pkt, now);
            let mut side_effects = collect_packet_side_effects(&w, pkt, &prev_frame, prev_hp);
            side_effects.ask_war_vars = first_map && side_effects.area_join.is_some();
            side_effects.ask_mail = !had_inventory && w.inv_loaded;
            if !before.is_empty() && w.cur_room == prev_room {
                let after = monster_hp(&w);
                for (&mon_map_id, &(hp, max)) in before.iter().filter(|(_, (hp, _))| *hp > 0) {
                    let now_hp = after.get(&mon_map_id).map_or(0, |&(hp, _)| hp);
                    if now_hp < hp {
                        side_effects.hp_drops.push(HpDrop {
                            mon_map_id,
                            after: now_hp.max(0),
                            max,
                        });
                    }
                    if now_hp <= 0 {
                        side_effects.hook_triggers.push((
                            w.str_map_name.clone(),
                            HookTrigger::MonsterDeath { mon_map_id },
                            prev_room,
                        ));
                    }
                }
                side_effects.map_name = w.str_map_name.clone();
            }
            (events, side_effects)
        };

        // Tell the server the cell a revive (`resTimed`) put us in, before a script woken by the
        // event can send its own move.
        if let Some(pkt) = side_effects.revive_move {
            self.send_in_session(generation, &pkt);
        }

        if events
            .iter()
            .any(|e| matches!(e, WorldEvent::CellChanged { .. }))
        {
            self.ask_about_players(generation, AskFor::Cell);
        } else if side_effects.player_changed {
            self.ask_about_players(generation, AskFor::Arrival);
        }

        // As `Game.as` answers your first `initUserData`.
        if let Some(own) = side_effects.own_data {
            let uid = own.uid.to_string();
            self.send_in_session(
                generation,
                &wire::xt("retrieveInventory", &[&uid], own.room),
            );
            if !own.has_guild {
                self.send_in_session(generation, &wire::xt("cmd", &["guildrefresh"], 1));
            }
        }
        if side_effects.ask_mail {
            self.schedule_mail_list(generation);
        }
        // Room 1: the game asks before it notes the new map's.
        if side_effects.ask_war_vars {
            self.send_in_session(generation, &wire::xt("loadWarVars", &[], 1));
        }

        if !events.is_empty() {
            self.emit_flash_events(&events);
        }

        // Trigger async map SWF metadata load outside any WorldState lock.
        if let Some((map_name, map_file)) = side_effects.load_map {
            self.map_meta
                .load_map(&self.rt_handle, self.world.clone(), &map_name, &map_file);
        }

        // Counted from joining the map, as its own ActionScript would.
        if side_effects.area_join.is_some() {
            *self.hook_state.lock() = HookState::default();
        }

        // Complete AQW's post-`moveToArea` client bootstrap (`moveToCell`, then
        // `retrieveUserData(s)`), matching `Game.as` / `World.as`.
        if let Some(join) = side_effects.area_join {
            self.schedule_area_join_bootstrap(generation, join);
        }

        // Schedule AQW's 10-second `resPlayerTimed` respawn when the player dies.
        if let Some((room, uid)) = side_effects.player_died {
            self.schedule_respawn(room, uid);
        }

        // AQW 5.0 loads bank items via HTTPS `POST /game/api/char/bank` after `loadInventoryBig`.
        if side_effects.load_bank {
            self.fetch_bank_async(false);
        }

        // Execute mtcid (`moveToCellByIDb`) if server sent one.
        if let Some((map_name, map_file, tid, room)) = side_effects.mtcid {
            if let Some((cell, pad)) = self.map_meta.try_resolve_mtcid(&map_name, tid) {
                self.execute_mtcid_move(&map_name, &cell, &pad, room);
            } else if !map_file.is_empty()
                && self
                    .map_meta
                    .current()
                    .is_none_or(|m| !m.file_name.eq_ignore_ascii_case(&map_file))
            {
                // SWF metadata is still downloading: wait off the Session TCP thread, then retry.
                let inner = Arc::clone(self);
                let generation = self.session_gen.load(Ordering::SeqCst);
                self.rt_handle.spawn_blocking(move || {
                    let _ = inner.map_meta.wait_for(&map_file, DEFAULT_MAP_WAIT_TIMEOUT);
                    if inner.session_gen.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    if let Some((cell, pad)) = inner.map_meta.resolve_mtcid(&map_name, tid) {
                        inner.execute_mtcid_move(&map_name, &cell, &pad, room);
                    }
                });
            } else {
                // Already loaded (or no map file): log unhandled once.
                let _ = self.map_meta.resolve_mtcid(&map_name, tid);
            }
        }

        for drop in side_effects.hp_drops {
            let hooks = self
                .map_meta
                .hooks_for_hp_drop(&side_effects.map_name, drop);
            for hook in &hooks {
                let HookTrigger::MonsterHp { below_percent, .. } = hook.trigger else {
                    continue;
                };
                let key = (drop.mon_map_id, below_percent);
                if !self.hook_state.lock().hp_done.contains(&key)
                    && self.run_map_hook(hook, side_effects.room)
                {
                    self.hook_state.lock().hp_done.insert(key);
                }
            }
        }

        // Execute data-driven map hooks for cell enter / player death / custom events.
        for (map_name, trigger, room) in side_effects.hook_triggers {
            if let HookTrigger::MonsterDeath { mon_map_id } = trigger {
                let mut state = self.hook_state.lock();
                *state.kills.entry(mon_map_id).or_default() += 1;
                state.hp_done.retain(|&(id, _)| id != mon_map_id);
            }
            let hooks = self.map_meta.hooks_for_trigger(&map_name, &trigger);
            if hooks.is_empty()
                && let HookTrigger::Event { ref name } = trigger
            {
                self.map_meta.log_unhandled_once(
                    &map_name,
                    &format!("event:{name}"),
                    &format!(
                        "custom map event '{name}' on map '{map_name}' (check map-hooks.json if script stalls)"
                    ),
                );
            } else {
                self.run_map_hooks(&hooks, room);
            }
        }

        // Log unhandled map-script packets once per map.
        for (map_name, key, detail) in side_effects.unhandled_map_events {
            self.map_meta.log_unhandled_once(&map_name, &key, &detail);
        }
    }

    fn schedule_area_join_bootstrap(self: &Arc<Self>, generation: u64, join: AreaJoinBootstrap) {
        self.respawn_gen.fetch_add(1, Ordering::SeqCst);
        let my_join_gen = self.area_join_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let inner = Arc::clone(self);
        self.rt_handle.spawn(async move {
            // Asked with the world locked: a new map changes it under the same lock.
            let still_here = |w: &WorldState| -> bool {
                inner.session_gen.load(Ordering::SeqCst) == generation
                    && inner.area_join_gen.load(Ordering::SeqCst) == my_join_gen
                    && w.cur_room == join.room
            };

            if join.first {
                tokio::time::sleep(INITIAL_MOVE_DELAY).await;
            }
            let move_to_cell = {
                let w = inner.world.read();
                if !still_here(&w) {
                    return;
                }
                wire::xt("moveToCell", &[&w.str_frame, &w.str_pad], join.room)
            };
            inner.send_in_session(generation, &move_to_cell);

            tokio::time::sleep(if join.first {
                FIRST_CELL_SETUP_DELAY
            } else {
                CELL_SETUP_DELAY
            })
            .await;
            {
                let mut w = inner.world.write();
                if !still_here(&w) {
                    return;
                }
                w.set_cell_ready();
            }
            inner.ask_about_players(generation, AskFor::Cell);
        });
    }

    /// [`Self::ask_about_players`] after a move of your own.
    fn ask_about_cell(&self) {
        self.ask_about_players(self.session_gen.load(Ordering::SeqCst), AskFor::Cell);
    }

    /// Asks for the data of the players in your cell the game would ask about now
    /// (`World.objectByIDArray`, `objectByID`).
    fn ask_about_players(&self, generation: u64, ask_for: AskFor) {
        let (players, room) = {
            let mut w = self.world.write();
            if self.session_gen.load(Ordering::SeqCst) != generation {
                return;
            }
            (w.take_players_to_ask_about(), w.cur_room)
        };
        if let Some(me) = players.me {
            self.send_in_session(
                generation,
                &wire::xt("retrieveUserData", &[&me.to_string()], room),
            );
        }
        let ids: Vec<String> = players.others.iter().map(i64::to_string).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        match ask_for {
            AskFor::Cell if !ids.is_empty() => {
                self.send_in_session(generation, &wire::xt("retrieveUserDatas", &ids, room));
            }
            AskFor::Cell => {}
            AskFor::Arrival => {
                for id in ids {
                    self.send_in_session(generation, &wire::xt("retrieveUserData", &[id], room));
                }
            }
        }
    }

    /// Asks for the first page of your mail once the character is loaded (`Game.mailStart`).
    fn schedule_mail_list(self: &Arc<Self>, generation: u64) {
        let inner = Arc::clone(self);
        self.rt_handle.spawn(async move {
            tokio::time::sleep(MAIL_LIST_DELAY).await;
            let room = inner.world.read().cur_room;
            inner.send_in_session(generation, &wire::xt("mailList", &["0"], room));
        });
    }

    fn fetch_bank_async(self: &Arc<Self>, force: bool) {
        let (char_id, token, already_loaded) = {
            let w = self.world.read();
            let char_id = inv_cat::val_i64(w.my_obj_data.get("CharID"));
            let token = inv_cat::val_str(w.obj_login.get("sToken")).to_owned();
            (char_id, token, w.bank_loaded)
        };
        if (!force && already_loaded) || char_id <= 0 || token.is_empty() {
            return;
        }
        let generation = self.session_gen.load(Ordering::SeqCst);
        if generation == 0 {
            return;
        }
        // Dedupe within the same session while allowing a newer session to fetch immediately
        // even if a previous session's slow HTTP request is still in flight.
        if self
            .bank_fetch_gen
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                (cur != generation).then_some(generation)
            })
            .is_err()
        {
            return;
        }
        let inner = Arc::clone(self);
        self.rt_handle.spawn(async move {
            let res = auth::fetch_bank(&inner.http, &inner.auth_base_url, char_id, &token).await;
            let _ = inner.bank_fetch_gen.compare_exchange(
                generation,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            if inner.session_gen.load(Ordering::SeqCst) != generation {
                return;
            }
            match res {
                Ok(items) => {
                    tracing::debug!(
                        "protocol: fetched {} bank item(s) via api/char/bank",
                        items.len()
                    );
                    let pkt = serde_json::json!({
                        "t": "xt",
                        "b": {
                            "r": -1,
                            "o": {
                                "cmd": "loadBank",
                                "items": items,
                            }
                        }
                    })
                    .to_string();
                    if let Some(session) = inner.session.lock().as_ref()
                        && let Err(e) = session.inject_client_packet(&pkt)
                    {
                        tracing::debug!("protocol: failed to inject loadBank packet: {e}");
                    }
                }
                Err(err) => {
                    tracing::warn!("protocol: api/char/bank failed: {err}");
                }
            }
        });
    }

    fn schedule_respawn(self: &Arc<Self>, room: i64, uid: i64) {
        if uid <= 0 {
            return;
        }
        let my_respawn_gen = self.respawn_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = self.session_gen.load(Ordering::SeqCst);
        let inner = Arc::clone(self);
        self.rt_handle.spawn(async move {
            // AQW enforces a 10-second death timer; ask at 10.5 s and retry every 3 s while
            // still dead in the same room/session (in case the first ask arrived a few ms early).
            tokio::time::sleep(Duration::from_millis(10_500)).await;
            for _ in 0..10 {
                if inner.session_gen.load(Ordering::SeqCst) != generation
                    || inner.respawn_gen.load(Ordering::SeqCst) != my_respawn_gen
                {
                    break;
                }
                let (still_dead, cur_room) = {
                    let w = inner.world.read();
                    let leaf = w.uo_tree.get(&w.me_key());
                    let hp = leaf.map(|l| inv_cat::val_i64(l.get("intHP"))).unwrap_or(1);
                    let state = leaf
                        .map(|l| inv_cat::val_i64(l.get("intState")))
                        .unwrap_or(1);
                    (hp <= 0 || state == 0, w.cur_room)
                };
                if !still_dead || cur_room != room {
                    break;
                }
                let uid_s = uid.to_string();
                let pkt = wire::xt("resPlayerTimed", &[uid_s.as_str()], cur_room);
                tracing::debug!("protocol: sending respawn {pkt}");
                inner.send_in_session(generation, &pkt);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }

    fn spawn_auto_attack_loop(self: &Arc<Self>, generation: u64) {
        let inner = Arc::clone(self);
        self.rt_handle.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(150));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let pkt = {
                    let mut w = inner.world.write();
                    if inner.session_gen.load(Ordering::SeqCst) != generation {
                        break;
                    }
                    w.tick_auto_attack(inner.clock.now_ms())
                };
                if let Some(pkt) = pkt {
                    inner.send_in_session(generation, &pkt);
                }
            }
        });
    }

    /// The game's `moveToCellByIDb`: `moveToCell(tCell, tPad, clientOnly = true)`. The server has
    /// already moved the player and is sent nothing; a `moveToCell` of our own would be a cell
    /// jump, which PvP maps don't take. Does nothing once the player has left `room`.
    fn execute_mtcid_move(self: &Arc<Self>, map_name: &str, cell: &str, pad: &str, room: i64) {
        let changed = {
            let mut w = self.world.write();
            if w.cur_room != room || !w.str_map_name.eq_ignore_ascii_case(map_name) {
                return;
            }
            let changed = !w.str_frame.eq_ignore_ascii_case(cell);
            w.enter_cell(cell, pad);
            changed
        };
        if changed {
            self.ask_about_cell();
            self.emit_flash_events(&[WorldEvent::CellChanged {
                cell: cell.to_owned(),
            }]);
            let hooks = self.map_meta.hooks_for_trigger(
                map_name,
                &HookTrigger::CellEnter {
                    cell: cell.to_owned(),
                },
            );
            self.run_map_hooks(&hooks, room);
        }
    }

    fn run_map_hooks(self: &Arc<Self>, hooks: &[MapHook], room: i64) {
        for hook in hooks {
            self.run_map_hook(hook, room);
        }
    }

    /// Does what the hook says; false when its conditions don't hold.
    fn run_map_hook(self: &Arc<Self>, hook: &MapHook, room: i64) -> bool {
        let now = self.clock.now_ms();
        let mut packets = Vec::new();
        {
            let mut w = self.world.write();
            // A cell entered from a script can be handled after the next map was joined.
            if w.cur_room != room
                || !hook_quest_holds(&w, hook)
                || hook
                    .unless_temp_item
                    .is_some_and(|item_id| has_temp_item(&w, item_id))
            {
                return false;
            }
            let mut state = self.hook_state.lock();
            if let Some((ref monsters, kills)) = hook.min_kills {
                let killed: u32 = monsters.iter().filter_map(|id| state.kills.get(id)).sum();
                if killed < kills {
                    return false;
                }
            }
            if let Some(item_id) = hook.map_item_id {
                // Two monsters can die at once, each with a hook for the same item.
                let just_asked = state
                    .asked
                    .get(&item_id)
                    .is_some_and(|&at| (at..at + MAP_ITEM_COOLDOWN_MS).contains(&now));
                let id_s = item_id.to_string();
                let pkt = wire::xt("getMapItem", &[id_s.as_str()], room);
                if !just_asked && w.link.request(&pkt, now) {
                    w.on_outgoing(&pkt, now);
                    state.asked.insert(item_id, now);
                    packets.push(pkt);
                }
            }
        }
        for pkt in packets {
            self.send_raw(&pkt);
        }
        if let Some(quest_id) = hook.complete_quest {
            self.schedule_turn_in(hook, quest_id);
        }
        if let Some((ref cell, ref pad)) = hook.move_to {
            let pkt = wire::xt("moveToCell", &[cell.as_str(), pad.as_str()], room);
            self.world.write().on_outgoing(&pkt, now);
            self.send_raw(&pkt);
            self.ask_about_cell();
        }
        true
    }

    /// Turns a hook's quest in once its delay is over. As in the game, leaving the map meanwhile
    /// doesn't stop it; a lost session does.
    fn schedule_turn_in(self: &Arc<Self>, hook: &MapHook, quest_id: i64) {
        let generation = self.session_gen.load(Ordering::SeqCst);
        if hook.complete_after_ms == 0 {
            self.turn_in(hook, quest_id, generation);
            return;
        }
        // One at a time: the cell can be entered again before the first is due.
        if !self.turn_ins.lock().insert((generation, quest_id)) {
            return;
        }
        let inner = Arc::clone(self);
        let hook = hook.clone();
        self.rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(hook.complete_after_ms)).await;
            inner.turn_ins.lock().remove(&(generation, quest_id));
            inner.turn_in(&hook, quest_id, generation);
        });
    }

    /// Sends the turn-in, unless the session `generation` is over, a script has turned the quest
    /// in by now, or its items are known to be missing (the server refused the map's item).
    fn turn_in(&self, hook: &MapHook, quest_id: i64, generation: u64) {
        let pkt = {
            let mut w = self.world.write();
            if self.session_gen.load(Ordering::SeqCst) != generation
                || !w.connected
                || !hook_quest_holds(&w, hook)
                || w.quest_lacks_items(quest_id)
            {
                return;
            }
            let id_s = quest_id.to_string();
            let item_s = hook.complete_item_id.unwrap_or(-1).to_string();
            let pkt = wire::xt(
                "tryQuestComplete",
                &[id_s.as_str(), item_s.as_str(), "false", "1", "wvz"],
                w.cur_room,
            );
            w.on_outgoing(&pkt, self.clock.now_ms());
            pkt
        };
        self.send_in_session(generation, &pkt);
    }

    /// Increments `session_gen` and disconnects any existing session asynchronously so
    /// `clickServer`/`connectToServer` never block `FlashHost::call` on a stalled TCP socket.
    fn disconnect_current_async(&self) -> u64 {
        let (next_gen, prev) = {
            let mut slot = self.session.lock();
            let next_gen = self.session_gen.fetch_add(1, Ordering::SeqCst) + 1;
            (next_gen, slot.take())
        };
        if let Some(prev) = prev {
            self.rt_handle.spawn_blocking(move || prev.disconnect());
        }
        next_gen
    }

    /// Increments `session_gen` and disconnects any existing session synchronously (used on
    /// explicit logout and `Drop` so logout flushes cleanly).
    fn disconnect_current_sync(&self) -> u64 {
        let (next_gen, prev) = {
            let mut slot = self.session.lock();
            let next_gen = self.session_gen.fetch_add(1, Ordering::SeqCst) + 1;
            (next_gen, slot.take())
        };
        if let Some(prev) = prev {
            prev.disconnect();
        }
        next_gen
    }
}

/// What the hooks of the map we are on remember, since joining it.
#[derive(Default)]
struct HookState {
    /// How many times each monster (`MonMapID`) has died.
    kills: BTreeMap<i64, u32>,
    /// The `monster_hp` hooks that ran since their monster last died: its `MonMapID` and percentage.
    hp_done: BTreeSet<(i64, i64)>,
    /// When each map item was last asked for.
    asked: BTreeMap<i64, i64>,
}

/// Whether the hook's quest is accepted and its quest slot has the value it asks for.
fn hook_quest_holds(w: &WorldState, hook: &MapHook) -> bool {
    hook.quest_id.is_none_or(|qid| w.is_quest_in_progress(qid))
        && hook
            .quest_value
            .is_none_or(|(slot, value)| w.quest_value(slot) == value)
}

/// Whether the packet is about monsters being hit. Joining a map and a monster turning into another
/// one (`spcs`) set their HP too, but nothing died.
fn changes_monster_hp(pkt: &Packet) -> bool {
    match pkt {
        Packet::Json { cmd: Some(cmd), .. } => matches!(cmd.as_str(), "ct" | "cb" | "mtls"),
        Packet::Xt { cmd, .. } => cmd == "mtls",
        _ => false,
    }
}

/// The HP and maximum HP of the map's monsters, by `MonMapID`.
fn monster_hp(w: &WorldState) -> BTreeMap<i64, (i64, i64)> {
    let hp = |leaf: &Value, field| inv_cat::val_i64(leaf.get(field));
    w.mon_tree
        .iter()
        .map(|(&id, leaf)| (id, (hp(leaf, "intHP"), hp(leaf, "intHPMax"))))
        .collect()
}

fn has_temp_item(w: &WorldState, item_id: i64) -> bool {
    w.temp_items.iter().any(|it| {
        inv_cat::val_i64(it.get("ItemID")) == item_id && inv_cat::val_i64(it.get("iQty")) > 0
    })
}

struct AreaJoinBootstrap {
    room: i64,
    /// Your inventory isn't loaded yet: the session's first map.
    first: bool,
}

/// Your own data arrived and your inventory hasn't yet.
struct OwnData {
    room: i64,
    uid: i64,
    has_guild: bool,
}

/// What makes the game ask about players: it does so for a whole cell at once
/// (`retrieveUserDatas`), for one who comes in on their own (`retrieveUserData`).
#[derive(Clone, Copy)]
enum AskFor {
    Cell,
    Arrival,
}

#[derive(Default)]
struct PacketSideEffects {
    load_map: Option<(String, String)>,
    area_join: Option<AreaJoinBootstrap>,
    own_data: Option<OwnData>,
    /// A `uotls`: someone may have come into your cell.
    player_changed: bool,
    ask_war_vars: bool,
    ask_mail: bool,
    player_died: Option<(i64, i64)>,
    revive_move: Option<String>,
    load_bank: bool,
    mtcid: Option<(String, String, i64, i64)>,
    hook_triggers: Vec<(String, HookTrigger, i64)>,
    /// The monsters of `map_name` (in `room`) that lost HP.
    hp_drops: Vec<HpDrop>,
    map_name: String,
    room: i64,
    unhandled_map_events: Vec<(String, String, String)>,
}

fn collect_packet_side_effects(
    w: &WorldState,
    pkt: &Packet,
    prev_frame: &str,
    prev_hp: i64,
) -> PacketSideEffects {
    let mut out = PacketSideEffects {
        room: w.cur_room,
        ..Default::default()
    };
    let map_name = w.str_map_name.clone();
    let map_file = w.str_map_file_name.clone();
    let room = w.cur_room;

    out.player_changed = matches!(
        pkt,
        Packet::Json { cmd: Some(cmd), .. } | Packet::Xt { cmd, .. } if cmd == "uotls"
    );

    match pkt {
        Packet::Json {
            cmd: Some(cmd),
            data,
            ..
        } => match cmd.as_str() {
            "moveToArea" => {
                if !map_file.is_empty() {
                    out.load_map = Some((map_name.clone(), map_file));
                }
                out.area_join = Some(AreaJoinBootstrap {
                    room,
                    first: !w.inv_loaded,
                });
                if !map_name.is_empty() && !w.str_frame.is_empty() {
                    out.hook_triggers.push((
                        map_name,
                        HookTrigger::CellEnter {
                            cell: w.str_frame.clone(),
                        },
                        room,
                    ));
                }
            }
            "initUserData" => {
                let uid = inv_cat::val_i64(data.get("uid"));
                if uid > 0 && uid == w.uid && !w.inv_loaded {
                    out.own_data = Some(OwnData {
                        room,
                        uid,
                        has_guild: w.my_obj_data.get("guild").is_some_and(|g| !g.is_null()),
                    });
                }
            }
            "loadInventoryBig" => {
                if !w.bank_loaded {
                    out.load_bank = true;
                }
            }
            "mtcid" => {
                let tid = inv_cat::val_i64(data.get("tID").or_else(|| data.get("id")));
                if tid > 0 {
                    out.mtcid = Some((map_name, map_file, tid, room));
                }
            }
            "uotls" | "ct" => {
                if !map_name.is_empty() {
                    if cmd == "uotls" && w.str_frame != prev_frame && !w.str_frame.is_empty() {
                        out.hook_triggers.push((
                            map_name.clone(),
                            HookTrigger::CellEnter {
                                cell: w.str_frame.clone(),
                            },
                            room,
                        ));
                    }
                    let cur_hp = w
                        .uo_tree
                        .get(&w.me_key())
                        .map(|leaf| inv_cat::val_i64(leaf.get("intHP")))
                        .unwrap_or(1);
                    if prev_hp > 0 && cur_hp <= 0 {
                        let uid = if w.uid > 0 {
                            w.uid
                        } else {
                            w.uo_tree
                                .get(&w.me_key())
                                .map(|leaf| inv_cat::val_i64(leaf.get("entID")))
                                .unwrap_or(0)
                        };
                        out.player_died = Some((room, uid));
                        out.hook_triggers.push((
                            map_name,
                            HookTrigger::PlayerDeath { mon_map_id: None },
                            room,
                        ));
                    }
                }
            }
            // `userID` is the account's ID, not the `entID` that `w.uid` holds.
            "playerDeath" => {
                let me = inv_cat::val_i64(w.my_obj_data.get("UserID"));
                let killer = inv_cat::val_i64(data.get("monPad"));
                if me > 0
                    && killer > 0
                    && inv_cat::val_i64(data.get("userID")) == me
                    && !map_name.is_empty()
                {
                    let mon_map_id = Some(killer);
                    out.hook_triggers.push((
                        map_name,
                        HookTrigger::PlayerDeath { mon_map_id },
                        room,
                    ));
                }
            }
            "event" => {
                let args = data.get("args");
                let has_zone_set = args.and_then(|a| a.get("zoneSet")).is_some();
                if !has_zone_set {
                    let ev_name = args
                        .and_then(|a| {
                            a.get("cmd")
                                .or_else(|| a.get("sName"))
                                .or_else(|| a.get("name"))
                                .and_then(Value::as_str)
                        })
                        .unwrap_or("unknown");
                    if !map_name.is_empty() {
                        out.hook_triggers.push((
                            map_name,
                            HookTrigger::Event {
                                name: ev_name.to_owned(),
                            },
                            room,
                        ));
                    }
                }
            }
            "dungeonCompleted" if !map_name.is_empty() => {
                out.unhandled_map_events.push((
                    map_name.clone(),
                    "dungeonCompleted".to_owned(),
                    format!(
                        "unhandled dungeonCompleted packet on map '{map_name}' (check map-hooks.json if needed)"
                    ),
                ));
            }
            _ => {}
        },
        Packet::Xt { cmd, args, .. } => {
            if cmd == "mtcid"
                && let Some(tid) = args.first().and_then(|s| s.trim().parse::<i64>().ok())
                && tid > 0
            {
                out.mtcid = Some((map_name, map_file, tid, room));
            } else if cmd == "resTimed" {
                out.revive_move = Some(wire::xt(
                    "moveToCell",
                    &[w.str_frame.as_str(), w.str_pad.as_str()],
                    room,
                ));
                if w.str_frame != prev_frame && !map_name.is_empty() {
                    out.hook_triggers.push((
                        map_name,
                        HookTrigger::CellEnter {
                            cell: w.str_frame.clone(),
                        },
                        room,
                    ));
                }
            } else if cmd == "uotls" && !map_name.is_empty() {
                if w.str_frame != prev_frame && !w.str_frame.is_empty() {
                    out.hook_triggers.push((
                        map_name.clone(),
                        HookTrigger::CellEnter {
                            cell: w.str_frame.clone(),
                        },
                        room,
                    ));
                }
                let cur_hp = w
                    .uo_tree
                    .get(&w.me_key())
                    .map(|leaf| inv_cat::val_i64(leaf.get("intHP")))
                    .unwrap_or(1);
                if prev_hp > 0 && cur_hp <= 0 {
                    let uid = if w.uid > 0 {
                        w.uid
                    } else {
                        w.uo_tree
                            .get(&w.me_key())
                            .map(|leaf| inv_cat::val_i64(leaf.get("entID")))
                            .unwrap_or(0)
                    };
                    out.player_died = Some((room, uid));
                    out.hook_triggers.push((
                        map_name,
                        HookTrigger::PlayerDeath { mon_map_id: None },
                        room,
                    ));
                }
            }
        }
        _ => {}
    }

    out
}

impl PacketSink for Arc<LiveDriver> {
    fn send_packet(&self, packet: String) {
        if wire::outbound_cmd(&packet) == Some("loadBank") {
            self.inner.fetch_bank_async(true);
        }
        self.inner.send_raw(&packet);
        if wire::outbound_cmd(&packet) == Some("moveToCell") {
            self.inner.ask_about_cell();
        }
    }

    fn inject_client_packet(&self, packet: String) -> bool {
        if let Some(session) = self.inner.session.lock().as_ref() {
            match session.inject_client_packet(&packet) {
                Ok(()) => return true,
                Err(e) => tracing::debug!("protocol: failed to inject client packet: {e}"),
            }
        }
        false
    }

    fn set_aggro_enabled(&self, enabled: bool) {
        if let Some(session) = self.inner.session.lock().as_ref()
            && let Err(e) = session.set_aggro_enabled(enabled)
        {
            tracing::debug!("protocol: failed to update aggro enabled state: {e}");
        }
    }

    fn on_world_events(&self, events: &[WorldEvent]) {
        self.inner.emit_flash_events(events);
        if events
            .iter()
            .any(|e| matches!(e, WorldEvent::CellChanged { .. }))
        {
            // For a move that sends no `moveToCell`; after one, nobody is left to ask about.
            self.inner.ask_about_cell();
            let (map_name, cell, room) = {
                let w = self.inner.world.read();
                (w.str_map_name.clone(), w.str_frame.clone(), w.cur_room)
            };
            if !map_name.is_empty() && !cell.is_empty() {
                let hooks = self
                    .inner
                    .map_meta
                    .hooks_for_trigger(&map_name, &HookTrigger::CellEnter { cell });
                self.inner.run_map_hooks(&hooks, room);
            }
        }
    }

    fn on_start(&self) {
        self.inner.bot.on_flash_call("requestLoadGame", Vec::new());
    }

    fn on_load_client(&self) {
        let inner = Arc::clone(&self.inner);
        self.inner.rt_handle.spawn(async move {
            let vparam = inner.ensure_vparam().await;
            tracing::info!("protocol: client ready (vParam={vparam})");
            inner.bot.on_flash_call("loaded", Vec::new());
        });
    }

    fn on_login_requested(&self, username: String, password: String) {
        let my_gen = self.inner.login_gen.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut w = self.inner.world.write();
            // Clear any stale server list / session token from a previous login so
            // `wait_for_server_list` waits for this HTTP auth round-trip instead of
            // racing ahead and connecting with an expired or soon-to-be-superseded `sToken`.
            w.servers.clear();
            w.obj_login = Value::Null;
            w.active_modal_message.clear();
            w.conn_detail_visible = true;
            w.conn_detail_text = "Authenticating Account Info...".into();
            w.bump_all_revs();
        }
        let inner = Arc::clone(&self.inner);
        self.inner.rt_handle.spawn(async move {
            let res = auth::login(&inner.http, &inner.auth_base_url, &username, &password).await;
            if inner.login_gen.load(Ordering::SeqCst) != my_gen {
                return;
            }
            match res {
                Ok(info) => {
                    let servers: Vec<Value> = info
                        .servers
                        .iter()
                        .filter_map(|s| serde_json::to_value(s).ok())
                        .collect();
                    let mut w = inner.world.write();
                    // Re-check under the write lock so `on_reset_connection`,
                    // `on_logout_requested`, or a newer `on_login_requested` cannot race between
                    // the pre-lock check above and mutating `WorldState`.
                    if inner.login_gen.load(Ordering::SeqCst) != my_gen {
                        return;
                    }
                    w.set_login(&info.username, &password, info.raw_login, servers);
                    w.bump_all_revs();
                }
                Err(err) => {
                    tracing::warn!("protocol: HTTP login failed: {err}");
                    let mut w = inner.world.write();
                    if inner.login_gen.load(Ordering::SeqCst) != my_gen {
                        return;
                    }
                    w.conn_detail_visible = true;
                    w.conn_detail_text = err.to_string();
                    w.active_modal_message = err.to_string();
                    w.mc_login_visible = true;
                    w.bump_all_revs();
                }
            }
        });
    }

    fn on_connect_server(&self, server: Value) {
        let generation = self.inner.disconnect_current_async();
        {
            let mut w = self.inner.world.write();
            // Reset per-session world state before opening a fresh TCP session so `moveToArea`
            // always runs the initial bootstrap (`retrieveInventory`) even when relogin replaces
            // an active socket without waiting for its disconnect event. Always: a login given up
            // before its inventory came (`resetConnectionState`) says it isn't connected, and
            // leaves its map and your data.
            let saved_detail_vis = w.conn_detail_visible;
            let saved_detail_text = w.conn_detail_text.clone();
            let _ = w.on_disconnected("");
            w.conn_detail_visible = saved_detail_vis;
            w.conn_detail_text = saved_detail_text;
        }
        let inner = Arc::clone(&self.inner);
        self.inner.rt_handle.spawn(async move {
            let host = inv_cat::val_str(server.get("sIP")).to_owned();
            let port_i64 = inv_cat::val_i64(server.get("iPort"));
            let port = u16::try_from(port_i64).unwrap_or(5588);
            let port = if port == 0 { 5588 } else { port };

            let (username, token) = {
                let w = inner.world.read();
                let u = if !w.username.is_empty() {
                    w.username.clone()
                } else {
                    inv_cat::val_str(w.obj_login.get("unm")).to_owned()
                };
                let t = inv_cat::val_str(w.obj_login.get("sToken")).to_owned();
                (u, t)
            };

            if host.is_empty() || username.is_empty() || token.is_empty() {
                let msg = "Missing server host, username, or login token";
                tracing::warn!("protocol: cannot connect: {msg}");
                {
                    let mut w = inner.world.write();
                    w.conn_detail_visible = true;
                    w.conn_detail_text = msg.into();
                    w.bump_all_revs();
                }
                inner.bot.on_flash_call("connectionLost", Vec::new());
                return;
            }

            let vparam = inner.ensure_vparam().await;
            if inner.session_gen.load(Ordering::SeqCst) != generation {
                return;
            }

            let mut cfg = SessionConfig::new(host, port, username, token, vparam);
            cfg.first_join_delay = inner.first_join_delay;
            cfg.proxy = inner.proxy.clone();
            {
                let mut w = inner.world.write();
                if inner.session_gen.load(Ordering::SeqCst) != generation {
                    return;
                }
                w.link = Arc::clone(&cfg.link);
            }
            let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
            let bot = inner.bot.clone();
            let clock = inner.clock.clone();

            // Synchronous PacketHook runs on the Session thread BEFORE `Bot::on_socket` so
            // `WorldState` is always up to date when `turu_bot` wakes scripts or `Work` handlers.
            let hook_inner = Arc::clone(&inner);
            let on_packet: PacketHook = Arc::new(move |pkt, _source| {
                hook_inner.handle_inbound_packet(generation, pkt);
            });

            let aggro_inner = Arc::clone(&inner);
            let aggro_provider: AggroProvider = Arc::new(move || {
                if aggro_inner.session_gen.load(Ordering::SeqCst) != generation {
                    return AggroPoll::Disabled;
                }
                aggro_inner.world.read().poll_aggro()
            });

            let connect_res = tokio::task::spawn_blocking(move || {
                Session::connect_with_hooks(
                    bot,
                    cfg,
                    clock,
                    Some(ev_tx),
                    Some(on_packet),
                    Some(aggro_provider),
                )
            })
            .await;

            let session = match connect_res {
                Ok(Ok(sess)) => sess,
                Ok(Err(err)) => {
                    if matches!(err, ProtocolError::VersionRejected) {
                        // Invalidate cached vParam so the next reconnect re-discovers Game*.swf.
                        *inner.vparam.lock() = None;
                    }
                    if inner.session_gen.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    tracing::warn!("protocol: game server connect failed: {err}");
                    let events = {
                        let mut w = inner.world.write();
                        let mut evs = w.on_disconnected(&err.to_string());
                        if matches!(
                            err,
                            ProtocolError::LoginFailed(ref m) if m.to_lowercase().contains("kick")
                        ) {
                            w.kicked = true;
                            evs.push(WorldEvent::Kicked { shown: true });
                        }
                        evs
                    };
                    inner.emit_flash_events(&events);
                    inner.bot.on_flash_call("connectionLost", Vec::new());
                    return;
                }
                Err(join_err) => {
                    tracing::warn!("protocol: connect task panicked: {join_err}");
                    if inner.session_gen.load(Ordering::SeqCst) == generation {
                        inner.bot.on_flash_call("connectionLost", Vec::new());
                    }
                    return;
                }
            };

            // Install the session atomically with the generation check so a concurrent
            // `disconnect_current_*` can never leave a zombie session behind.
            let stale_session = {
                let mut slot = inner.session.lock();
                if inner.session_gen.load(Ordering::SeqCst) == generation {
                    *slot = Some(session);
                    None
                } else {
                    Some(session)
                }
            };
            if let Some(stale) = stale_session {
                let _ = tokio::task::spawn_blocking(move || stale.disconnect()).await;
                return;
            }
            // Read `world` in its own statement so the `RwLockReadGuard` is dropped BEFORE
            // acquiring `inner.session.lock()`, and verify `session_gen` so a stale reconnect
            // cannot toggle a newer session's aggro timer.
            let aggro_enabled = inner.world.read().is_aggro_enabled();
            if aggro_enabled {
                let slot = inner.session.lock();
                if inner.session_gen.load(Ordering::SeqCst) == generation
                    && let Some(session) = slot.as_ref()
                    && let Err(e) = session.set_aggro_enabled(true)
                {
                    tracing::debug!("protocol: failed to sync initial aggro state: {e}");
                }
            }

            while let Some(event) = ev_rx.recv().await {
                if inner.session_gen.load(Ordering::SeqCst) != generation {
                    break;
                }
                match event {
                    SessionEvent::LoggedIn { uid } => {
                        {
                            let mut w = inner.world.write();
                            w.uid = uid;
                            w.connected = true;
                            w.mc_login_visible = false;
                            w.conn_detail_visible = false;
                            w.conn_detail_text.clear();
                            w.bump_all_revs();
                        }
                        inner.emit_flash_events(&[WorldEvent::World { present: true }]);
                        inner.spawn_auto_attack_loop(generation);
                    }
                    // Already applied synchronously via `on_packet` hook before `Bot::on_socket`.
                    SessionEvent::Packet(_) | SessionEvent::SlowedDown(_) => {}
                    SessionEvent::LinkDown(why) => {
                        inner.bot.logs.debug.push(format!(
                            "Connection to the server was lost ({why}): resuming the session."
                        ));
                    }
                    SessionEvent::LinkUp { resent } => {
                        inner.bot.logs.debug.push(format!(
                            "Connection to the server is back, {resent} message(s) sent again."
                        ));
                    }
                    SessionEvent::Disconnected(reason) => {
                        let is_current = {
                            let mut slot = inner.session.lock();
                            if inner.session_gen.load(Ordering::SeqCst) == generation {
                                *slot = None;
                                true
                            } else {
                                false
                            }
                        };
                        if is_current {
                            tracing::warn!("protocol: socket disconnected: {reason}");
                            inner
                                .bot
                                .logs
                                .debug
                                .push(format!("Protocol socket disconnected: {reason}"));
                            let events = inner.world.write().on_disconnected(&reason);
                            inner.emit_flash_events(&events);
                            inner.bot.on_flash_call("connectionLost", Vec::new());
                        }
                        break;
                    }
                }
            }
        });
    }

    fn on_logout_requested(&self) {
        self.inner.login_gen.fetch_add(1, Ordering::SeqCst);
        self.inner.disconnect_current_sync();
        let events = self.inner.world.write().on_disconnected("");
        self.inner.emit_flash_events(&events);
    }

    fn on_reset_connection(&self) {
        // Invalidate any still-in-flight HTTP login from a timed-out attempt so its late error
        // cannot write `active_modal_message` and poison the next retry, and tear down any active
        // or in-flight TCP session (matching Flash's `Servers.as` `resetConnectionState`).
        self.inner.login_gen.fetch_add(1, Ordering::SeqCst);
        self.inner.disconnect_current_async();
    }

    fn load_map_meta(&self, map_name: &str, file_name: &str) {
        self.inner.map_meta.load_map(
            &self.inner.rt_handle,
            self.inner.world.clone(),
            map_name,
            file_name,
        );
    }

    fn wait_for_map_meta(&self, file_name: &str, timeout: Duration) {
        let _ = self.inner.map_meta.wait_for(file_name, timeout);
    }

    fn loaded_swf(&self, path: &str) -> Option<Vec<u8>> {
        self.inner.map_meta.loaded_swf(path)
    }
}

impl ProtocolHost {
    /// Creates a live [`ProtocolHost`] backed by HTTPS auth, SmartFoxServer TCP [`Session`],
    /// and async cached map SWF metadata loading.
    pub fn live(bot: Arc<Bot>) -> Result<Arc<Self>, ProtocolError> {
        Self::live_with_config(bot, LiveConfig::default(), Arc::new(SystemClock))
    }

    /// Creates a live [`ProtocolHost`] with custom endpoints, SWF fetcher, and clock (for tests).
    pub fn live_with_config(
        bot: Arc<Bot>,
        config: LiveConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Arc<Self>, ProtocolError> {
        let world = Arc::new(RwLock::new(WorldState::new()));
        let driver = LiveDriver::new(bot, world.clone(), config, clock.clone())?;
        Ok(Arc::new(Self::with_world_and_clock(
            world,
            Arc::new(driver),
            clock,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revive_tells_the_server_the_cell_and_runs_its_hooks() {
        let mut w = WorldState::new();
        w.cur_room = 7;
        w.str_map_name = "battleon".into();
        w.spawn_point = ("r2".into(), "Left".into());
        let revive = wire::parse("%xt%resTimed%-1%");
        for (from, hooks) in [("Enter", 1), ("r2", 0)] {
            w.on_packet(&revive, 1_000);
            let effects = collect_packet_side_effects(&w, &revive, from, 1);
            assert_eq!(
                effects.revive_move.as_deref(),
                Some("%xt%zm%moveToCell%7%r2%Left%")
            );
            assert_eq!(effects.hook_triggers.len(), hooks, "from {from}");
        }
    }
}
