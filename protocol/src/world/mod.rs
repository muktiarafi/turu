//! In-memory AQW client state model (`WorldState`), kept in sync from SmartFoxServer packets.

pub mod inv_cat;
pub mod path;

use crate::resume::LinkState;
use crate::wire::{self, Packet};
use inv_cat::{is_truthy_flag, val_i64, val_str};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Wake events emitted when `WorldState` transitions (mirrors `host/as3/turu/host/Events.as`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WorldEvent {
    MapLoaded { map: String },
    CellChanged { cell: String },
    Arrived { x: i64, y: i64 },
    World { present: bool },
    Loading { shown: bool },
    Kicked { shown: bool },
}

impl WorldEvent {
    /// Returns the `(name, detail_json)` arguments matching `host/as3/turu/host/Events.as`'s
    /// `ExternalInterface.call("event", name, JSON.stringify(data))` contract.
    pub fn flash_call_args(&self) -> (&'static str, String) {
        match self {
            Self::MapLoaded { map } => ("mapLoaded", json!({ "map": map }).to_string()),
            Self::CellChanged { cell } => ("cellChanged", json!({ "cell": cell }).to_string()),
            Self::Arrived { x, y } => ("arrived", json!({ "x": x, "y": y }).to_string()),
            Self::World { present } => ("world", json!({ "present": present }).to_string()),
            Self::Loading { shown } => ("loading", json!({ "shown": shown }).to_string()),
            Self::Kicked { shown } => ("kicked", json!({ "shown": shown }).to_string()),
        }
    }
}

/// Client-side `World.lock` entry (`ts` is Unix epoch ms, `cd` is duration in ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionLock {
    pub ts: i64,
    pub cd: i64,
}

/// An AQW 5.0 HUD aura entry (`leaf.hudAuras[name]`), used by `GetAuraSnapshots` / `getAuraStacks`.
#[derive(Debug, Clone, PartialEq)]
pub struct HudAura {
    pub name: String,
    pub stacks: i64,
    pub dur: f64,
    pub end_ms: i64,
    pub persist: bool,
    pub icon: String,
    pub desc: String,
    pub seq: u64,
}

/// Default `World.lock` cooldowns in milliseconds (AQW `World.as`).
const DEFAULT_LOCKS: &[(&str, i64)] = &[
    ("loadShop", 3000),
    ("loadEnhShop", 3000),
    ("loadHairShop", 3000),
    ("equipItem", 1500),
    ("unequipItem", 1500),
    ("buyItem", 1000),
    ("sellItem", 1000),
    ("getMapItem", 1000),
    ("tryQuestComplete", 1250),
    ("acceptQuest", 1000),
    ("doIA", 1000),
    ("rest", 1900),
    ("who", 3000),
    ("tfer", 3000),
    ("wearItem", 1500),
    ("unwearItem", 1500),
    ("addLoadout", 1500),
    ("removeLoadout", 1500),
    ("wearLoadout", 3000),
    ("equipLoadout", 3000),
    ("friendshipTalk", 1000),
    ("friendshipChoice", 1000),
    ("friendshipInfo", 1500),
    ("friendshipGift", 1500),
    ("friendshipStats", 3000),
    ("dungeonQueue", 5000),
    ("dungeonRejoin", 5000),
    ("dungeonMTC", 1000),
];

/// Maximum distinct `MonMapID`s included in a single `aggroMon` packet.
pub const MAX_AGGRO_TARGETS: usize = 30;

/// The most turn-ins `world.maximumQuestTurnIns` gives for one packet.
const MAX_QUEST_TURN_INS: i64 = 250;

/// How long an equipped potion waits for its `seia` (`World.testAction`).
const POTION_LOCK_MS: i64 = 5_000;

/// Skill range applied by `infiniteRange` / `modEnable("InfiniteRange")` (matches `Combat.as`).
pub const INFINITE_RANGE: i64 = 20_000;

/// Full in-memory model of AQW's Flash client state for one character.
pub struct WorldState {
    // Session & login
    pub connected: bool,
    /// The session's connection: `connected` stays true while it's being resumed.
    pub link: Arc<LinkState>,
    pub uid: i64,
    pub username: String,
    pub password: String,
    pub server_ip: String,
    pub server_name: String,
    pub servers: Vec<Value>,
    pub login_info: Value,
    pub obj_login: Value,
    pub obj_server_info: Value,

    // Synthetic Flash UI state
    pub mc_login_visible: bool,
    pub kicked: bool,
    pub conn_detail_visible: bool,
    pub conn_detail_text: String,
    pub active_modal_message: String,
    pub popup_label: String,
    pub monsters_hidden: bool,
    pub enabled_mods: BTreeSet<String>,
    pub show_fps: bool,
    pub stage_frame_rate: f64,
    pub stage_quality: String,
    pub world_visible: bool,

    // Map & players
    pub str_map_name: String,
    pub str_area_name: String,
    pub str_map_file_name: String,
    pub cur_room: i64,
    pub area_id: i64,
    pub str_frame: String,
    pub str_pad: String,
    pub walk_speed: f64,
    pub map_load_in_progress: bool,
    pub art_loaded: bool,
    pub map_labels: Vec<String>,
    pub map_pads: BTreeMap<String, Vec<String>>,
    pub uo_tree: BTreeMap<String, Value>,
    pub avatars: BTreeMap<i64, Value>,
    pub avatar_x: i64,
    pub avatar_y: i64,

    // My avatar & inventory pools
    pub my_obj_data: Map<String, Value>,
    pub items: Vec<Value>,
    pub temp_items: Vec<Value>,
    pub house_items: Vec<Value>,
    pub bank_items: Vec<Value>,
    /// Number of non-AC items occupying bank slots (`loadInventoryBig.bankCount`,
    /// recomputed from non-AC `bank_items` on `loadBank`, updated on bank moves).
    pub bank_count: i64,
    pub factions: Vec<Value>,
    pub pending_drops: BTreeMap<i64, Value>,
    pub misc_slots: i64,
    pub inv_loaded: bool,
    pub bank_loaded: bool,

    // Monsters & combat
    pub monsters: Vec<Value>,
    pub mon_def: BTreeMap<i64, Value>,
    pub mon_tree: BTreeMap<i64, Value>,
    /// `world.spawnPoint` (cell, pad): where a revive puts you. `setSpawnPoint` sets it, and each
    /// new map puts it back to Enter/Spawn.
    pub spawn_point: (String, String),
    pub target_mon_map_id: Option<i64>,
    pub target_player_uid: Option<i64>,
    pub active_skills: Vec<Value>,
    pub passive_skills: Vec<Value>,
    pub gcd_ts: i64,
    /// Unscaled global cooldown (the client's `world.GCDO`); see [`Self::effective_gcd_ms`].
    pub gcd_ms: i64,
    /// When the server last warned "Please slow down": non-auto skills hold from here for
    /// `gcd_ms` unscaled, or for the scaled cooldown when negative haste makes that longer.
    pub slow_down_ts: i64,
    pub base_haste: f64,
    pub mana_cost_multiplier: f64,
    pub action_id: i64,
    pub last_skill_slot: Option<usize>,
    pub last_skill_prev_ts: Option<i64>,
    skill_act_ids: [Option<i64>; 6],
    skill_prev_ts: [i64; 6],
    /// `world.lockdownPotsTS` while `lockdownPots`: when a potion was equipped whose `seia` (its
    /// target and cooldown) hasn't come yet.
    potion_locked_at: Option<i64>,
    pub last_class_name: String,
    pub auto_attacking: bool,

    // Dual auras: raw (`leaf.auras`) and AQW 5.0 HUD (`leaf.hudAuras`)
    pub player_auras: BTreeMap<String, Vec<Value>>,
    pub mon_auras: BTreeMap<i64, Vec<Value>>,
    pub player_hud_auras: BTreeMap<String, BTreeMap<String, HudAura>>,
    pub mon_hud_auras: BTreeMap<i64, BTreeMap<String, HudAura>>,
    next_aura_seq: u64,

    // Quests & shops
    pub quest_tree: BTreeMap<String, Value>,
    pub accepted_quests: BTreeSet<i64>,
    pub shop_info: Option<Value>,
    /// The `ItemID` of the last `buyItem` sent and its shop entry (`world.shopBuyItem`), `None`
    /// when the loaded shop doesn't have it: the reply names neither price nor `ShopItemID`.
    shop_buy_item: Option<(i64, Option<Value>)>,
    pub hair_shop_info: Option<Value>,

    // Party & preferences
    pub party_members: Vec<String>,
    pub party_owner: String,
    /// `world.partyID`: -1 without a party.
    pub party_id: i64,
    pub uo_pref: Map<String, Value>,
    pub lite_pref: Map<String, Value>,
    pub user_pref: Map<String, Value>,

    // Client-side World.lock cooldowns (Unix epoch ms)
    pub locks: BTreeMap<String, ActionLock>,

    // Revision counters for big-read caching
    pub rev_items: u64,
    pub rev_temp: u64,
    pub rev_house: u64,
    pub rev_bank: u64,
    pub rev_quests: u64,
    pub rev_shop: u64,
    pub rev_map: u64,
}

impl std::fmt::Debug for WorldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldState")
            .field("connected", &self.connected)
            .field("uid", &self.uid)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("server_ip", &self.server_ip)
            .field("server_name", &self.server_name)
            .field("login_info", &"<redacted>")
            .field("obj_login", &"<redacted>")
            .field("str_map_name", &self.str_map_name)
            .field("cur_room", &self.cur_room)
            .field("str_frame", &self.str_frame)
            .field("str_pad", &self.str_pad)
            .field("inv_loaded", &self.inv_loaded)
            .field("bank_loaded", &self.bank_loaded)
            .field("bank_count", &self.bank_count)
            .finish_non_exhaustive()
    }
}

impl Default for WorldState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldState {
    pub fn new() -> Self {
        let mut locks = BTreeMap::new();
        for &(name, cd) in DEFAULT_LOCKS {
            locks.insert(name.to_owned(), ActionLock { ts: 0, cd });
        }
        let mut lite_pref = Map::new();
        lite_pref.insert("bUntargetDead".into(), Value::Bool(true));
        lite_pref.insert("bUntargetSelf".into(), Value::Bool(true));
        lite_pref.insert("bReaccept".into(), Value::Bool(false));
        lite_pref.insert("dOptions".into(), Value::Object(Map::new()));
        let mut user_pref = Map::new();
        user_pref.insert("bDeathAd".into(), Value::Bool(false));
        let mut uo_pref = Map::new();
        uo_pref.insert("bParty".into(), Value::Bool(true));

        Self {
            connected: false,
            link: Arc::default(),
            uid: 0,
            username: String::new(),
            password: String::new(),
            server_ip: String::new(),
            server_name: String::new(),
            servers: Vec::new(),
            login_info: json!({}),
            obj_login: json!({}),
            obj_server_info: json!({}),
            mc_login_visible: true,
            kicked: false,
            conn_detail_visible: false,
            conn_detail_text: String::new(),
            active_modal_message: String::new(),
            popup_label: String::new(),
            monsters_hidden: false,
            enabled_mods: BTreeSet::new(),
            show_fps: false,
            stage_frame_rate: 30.0,
            stage_quality: "LOW".into(),
            world_visible: true,
            str_map_name: String::new(),
            str_area_name: String::new(),
            str_map_file_name: String::new(),
            cur_room: 1,
            area_id: 1,
            str_frame: "Enter".into(),
            str_pad: "Spawn".into(),
            walk_speed: 8.0,
            map_load_in_progress: false,
            art_loaded: false,
            map_labels: Vec::new(),
            map_pads: BTreeMap::new(),
            uo_tree: BTreeMap::new(),
            avatars: BTreeMap::new(),
            avatar_x: 0,
            avatar_y: 0,
            my_obj_data: Map::new(),
            items: Vec::new(),
            temp_items: Vec::new(),
            house_items: Vec::new(),
            bank_items: Vec::new(),
            bank_count: 0,
            factions: Vec::new(),
            pending_drops: BTreeMap::new(),
            misc_slots: 100,
            inv_loaded: false,
            bank_loaded: false,
            monsters: Vec::new(),
            mon_def: BTreeMap::new(),
            mon_tree: BTreeMap::new(),
            spawn_point: ("Enter".into(), "Spawn".into()),
            target_mon_map_id: None,
            target_player_uid: None,
            active_skills: Vec::new(),
            passive_skills: Vec::new(),
            gcd_ts: 0,
            gcd_ms: 1500,
            slow_down_ts: 0,
            base_haste: 0.0,
            mana_cost_multiplier: 1.0,
            action_id: 0,
            last_skill_slot: None,
            last_skill_prev_ts: None,
            skill_act_ids: [None; 6],
            skill_prev_ts: [0; 6],
            potion_locked_at: None,
            last_class_name: String::new(),
            auto_attacking: false,
            player_auras: BTreeMap::new(),
            mon_auras: BTreeMap::new(),
            player_hud_auras: BTreeMap::new(),
            mon_hud_auras: BTreeMap::new(),
            next_aura_seq: 1,
            quest_tree: BTreeMap::new(),
            accepted_quests: BTreeSet::new(),
            shop_info: None,
            shop_buy_item: None,
            hair_shop_info: None,
            party_members: Vec::new(),
            party_owner: String::new(),
            party_id: -1,
            uo_pref,
            lite_pref,
            user_pref,
            locks,
            rev_items: 1,
            rev_temp: 1,
            rev_house: 1,
            rev_bank: 1,
            rev_quests: 1,
            rev_shop: 1,
            rev_map: 1,
        }
    }

    /// Lowercase username key into `uo_tree` and `player_auras`.
    pub fn me_key(&self) -> String {
        self.username.to_lowercase()
    }

    /// Records HTTP login result (`api/login/now`).
    pub fn set_login(
        &mut self,
        username: &str,
        password: &str,
        raw_login: Value,
        servers: Vec<Value>,
    ) {
        self.username = username.to_owned();
        self.password = password.to_owned();
        self.login_info = json!({
            "strUsername": username,
            "strPassword": password,
        });
        self.obj_login = raw_login;
        self.servers = servers;
        self.mc_login_visible = true;
        self.conn_detail_visible = false;
        self.conn_detail_text.clear();
        self.active_modal_message.clear();
        self.kicked = false;
    }

    /// Records the chosen game server before opening TCP.
    pub fn set_server(&mut self, server: Value) {
        self.server_name = val_str(server.get("sName")).to_owned();
        self.server_ip = val_str(server.get("sIP")).to_owned();
        self.obj_server_info = server;
        self.mc_login_visible = false;
        self.conn_detail_visible = true;
        self.conn_detail_text = "Connecting to game server...".into();
    }

    /// Resets in-world state on disconnect while retaining login/server metadata for relogin.
    pub fn on_disconnected(&mut self, reason: &str) -> Vec<WorldEvent> {
        let was_connected = self.connected;
        self.connected = false;
        self.link = Arc::default();
        self.uid = 0;
        self.cur_room = 1;
        self.area_id = 1;
        self.avatar_x = 0;
        self.avatar_y = 0;
        self.popup_label.clear();
        self.auto_attacking = false;
        self.art_loaded = false;
        self.map_load_in_progress = false;
        self.str_map_name.clear();
        self.str_area_name.clear();
        self.str_map_file_name.clear();
        self.map_labels.clear();
        self.map_pads.clear();
        self.str_frame = "Enter".into();
        self.str_pad = "Spawn".into();
        self.my_obj_data.clear();
        self.items.clear();
        self.temp_items.clear();
        self.house_items.clear();
        self.bank_items.clear();
        self.bank_count = 0;
        self.factions.clear();
        self.pending_drops.clear();
        self.inv_loaded = false;
        self.bank_loaded = false;
        self.uo_tree.clear();
        self.avatars.clear();
        self.monsters.clear();
        self.mon_def.clear();
        self.mon_tree.clear();
        self.player_auras.clear();
        self.mon_auras.clear();
        self.player_hud_auras.clear();
        self.mon_hud_auras.clear();
        self.active_skills.clear();
        self.passive_skills.clear();
        self.gcd_ts = 0;
        self.slow_down_ts = 0;
        self.base_haste = 0.0;
        self.mana_cost_multiplier = 1.0;
        self.action_id = 0;
        self.last_skill_slot = None;
        self.last_skill_prev_ts = None;
        self.skill_act_ids = [None; 6];
        self.skill_prev_ts = [0; 6];
        self.potion_locked_at = None;
        self.last_class_name.clear();
        self.quest_tree.clear();
        self.accepted_quests.clear();
        self.shop_info = None;
        self.shop_buy_item = None;
        self.hair_shop_info = None;
        self.leave_party();
        self.reset_spawn_point();
        self.clear_target();
        for lock in self.locks.values_mut() {
            lock.ts = 0;
        }
        self.bump_all_revs();
        self.conn_detail_visible = true;
        let lower = reason.to_ascii_lowercase();
        self.conn_detail_text = if reason.is_empty() {
            "Connection has been lost.".into()
        } else if lower.contains("has been lost")
            || lower.contains("connection to the server was lost")
            || lower.contains("session could not be restored")
            || lower.contains("full")
            || lower.contains("banned")
        {
            reason.to_owned()
        } else {
            format!("Connection has been lost ({reason}).")
        };
        let mut events = vec![WorldEvent::Loading { shown: true }];
        if was_connected {
            events.push(WorldEvent::World { present: false });
        }
        events
    }

    pub fn bump_all_revs(&mut self) {
        self.rev_items += 1;
        self.rev_temp += 1;
        self.rev_house += 1;
        self.rev_bank += 1;
        self.rev_quests += 1;
        self.rev_shop += 1;
        self.rev_map += 1;
    }

    /// Updates `WorldState` from an outbound `%xt%zm%...` packet.
    pub fn on_outgoing(&mut self, msg: &str, now_ms: i64) {
        let Some(rest) = msg.strip_prefix("%xt%zm%") else {
            return;
        };
        let trimmed = rest.strip_suffix('%').unwrap_or(rest);
        let parts: Vec<&str> = trimmed.split('%').collect();
        let Some(&cmd) = parts.first() else {
            return;
        };
        let args = parts.get(2..).unwrap_or(&[]);

        // Update World.lock timestamp for known locked commands.
        let lock_key = if (cmd == "cmd" && matches!(args.first().copied(), Some("tfer" | "goto")))
            || cmd == "house"
        {
            Some("tfer")
        } else if cmd == "restRequest" {
            Some("rest")
        } else if self.locks.contains_key(cmd) {
            Some(cmd)
        } else {
            None
        };
        if let Some(key) = lock_key
            && let Some(lock) = self.locks.get_mut(key)
        {
            lock.ts = now_ms;
        }

        match cmd {
            "moveToCell" => {
                if let Some(&cell) = args.first() {
                    self.enter_cell(cell, args.get(1).copied().unwrap_or("Spawn"));
                }
            }
            "acceptQuest" => {
                if let Some(id) = args.first().and_then(|s| s.parse::<i64>().ok()) {
                    self.accepted_quests.insert(id);
                    if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                        && let Some(obj) = q.as_object_mut()
                    {
                        obj.insert("status".into(), Value::String("p".into()));
                        self.rev_quests += 1;
                    }
                }
            }
            "loadBank" if self.popup_label.is_empty() => {
                self.popup_label = "Init".into();
            }
            "buyItem" => {
                // `ItemID%ShopID%ShopItemID[%qty]`
                let id_at = |i: usize| args.get(i).and_then(|s| s.parse::<i64>().ok());
                let shop_id = val_i64(self.shop_info.as_ref().and_then(|s| s.get("ShopID")));
                self.shop_buy_item = id_at(0).map(|id| {
                    let entry = id_at(1)
                        .is_none_or(|asked| asked == shop_id)
                        .then(|| self.shop_entry(id, id_at(2)).cloned())
                        .flatten();
                    (id, entry)
                });
            }
            _ => {}
        }
    }

    /// Applies an inbound SmartFoxServer [`Packet`] to `WorldState` and returns wake events.
    pub fn on_packet(&mut self, packet: &Packet, now_ms: i64) -> Vec<WorldEvent> {
        match packet {
            Packet::Sys { action, room, .. } => self.on_sys(action.as_deref(), *room),
            Packet::Xt { cmd, args, .. } => self.on_xt(cmd, args, now_ms),
            Packet::Json {
                cmd, room, data, ..
            } => self.on_json(cmd.as_deref(), *room, data, now_ms),
            Packet::Bad { raw } => {
                let preview: String = raw.chars().take(120).collect();
                tracing::debug!("protocol: bad packet ({} bytes): {preview}", raw.len());
                Vec::new()
            }
        }
    }

    fn on_sys(&mut self, action: Option<&str>, room: Option<i64>) -> Vec<WorldEvent> {
        match action {
            Some("joinOK") => {
                if let Some(r) = room {
                    self.cur_room = r;
                    self.area_id = r;
                }
                Vec::new()
            }
            Some("logKO") => {
                self.connected = false;
                self.conn_detail_visible = true;
                self.conn_detail_text = "Login failed.".into();
                self.active_modal_message = "Login failed.".into();
                vec![WorldEvent::Loading { shown: true }]
            }
            Some("apiKO") => {
                self.connected = false;
                self.conn_detail_visible = true;
                self.conn_detail_text = "Client version outdated.".into();
                self.active_modal_message = "Client version outdated.".into();
                vec![WorldEvent::Loading { shown: true }]
            }
            _ => Vec::new(),
        }
    }

    fn on_xt(&mut self, cmd: &str, args: &[String], now_ms: i64) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        match cmd {
            "loginResponse" => {
                if args.first().map(String::as_str) == Some("true") {
                    self.uid = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                    if let Some(name) = args.get(2).filter(|s| !s.is_empty()) {
                        self.username = name.clone();
                    }
                    self.connected = true;
                    // A login that was reset before its inventory came may not have gone through
                    // `on_disconnected`: nothing of that session's may carry over.
                    self.uo_tree.clear();
                    self.player_auras.clear();
                    self.player_hud_auras.clear();
                    self.active_skills.clear();
                    self.passive_skills.clear();
                    self.skill_act_ids = [None; 6];
                    self.skill_prev_ts = [0; 6];
                    self.potion_locked_at = None;
                    self.last_skill_slot = None;
                    self.last_skill_prev_ts = None;
                    self.leave_party();
                    self.shop_buy_item = None;
                    self.mc_login_visible = false;
                    self.kicked = false;
                    self.conn_detail_visible = true;
                    self.conn_detail_text = "Loading character...".into();
                    self.bump_all_revs();
                    events.push(WorldEvent::World { present: true });
                } else {
                    let reason = args.get(3..).map(|s| s.join(" ")).unwrap_or_default();
                    self.connected = false;
                    self.conn_detail_visible = true;
                    self.conn_detail_text = reason.clone();
                    self.active_modal_message = reason;
                    events.push(WorldEvent::Loading { shown: true });
                }
            }
            "uotls" => {
                if let (Some(user), Some(csv)) = (args.first(), args.get(1)) {
                    let key = user.to_lowercase();
                    let is_me = key == self.me_key();
                    let old_cell = self.str_frame.clone();
                    let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
                    if let Some(obj) = entry.as_object_mut() {
                        for pair in csv.split(',') {
                            let Some((k, v)) = pair.split_once(':') else {
                                continue;
                            };
                            if k.is_empty() {
                                continue;
                            }
                            let parsed = parse_scalar(v);
                            if is_me {
                                match k {
                                    "strFrame" => self.str_frame = v.to_owned(),
                                    "strPad" => self.str_pad = v.to_owned(),
                                    "intLevel" => {
                                        self.my_obj_data.insert("intLevel".into(), parsed.clone());
                                    }
                                    _ => {}
                                }
                            }
                            obj.insert(k.to_owned(), parsed);
                        }
                    }
                    if is_me && self.str_frame != old_cell {
                        self.clear_target();
                        events.push(WorldEvent::CellChanged {
                            cell: self.str_frame.clone(),
                        });
                    }
                    self.drop_target_in_another_cell();
                }
            }
            "mtls" => {
                if let (Some(id_s), Some(csv)) = (args.first(), args.get(1))
                    && let Ok(mon_map_id) = id_s.parse::<i64>()
                {
                    let mut pairs = Map::new();
                    for pair in csv.split(',') {
                        if let Some((k, v)) = pair.split_once(':')
                            && !k.is_empty()
                        {
                            pairs.insert(k.to_owned(), parse_scalar(v));
                        }
                    }
                    self.apply_mon_leaf_update(mon_map_id, &pairs);
                }
            }
            "respawnMon" => {
                if let Some(id) = args.first().and_then(|s| s.parse::<i64>().ok()) {
                    if let Some(leaf) = self.mon_tree.get_mut(&id).and_then(Value::as_object_mut) {
                        let max_hp = val_i64(leaf.get("intHPMax"));
                        leaf.insert("intHP".into(), json!(max_hp));
                        leaf.insert("intState".into(), json!(1));
                    }
                    self.mon_auras.remove(&id);
                    self.mon_hud_auras.remove(&id);
                }
            }
            "spcs" => {
                if let (Some(map_id), Some(new_mon_id)) = (
                    args.first().and_then(|s| s.parse::<i64>().ok()),
                    args.get(1).and_then(|s| s.parse::<i64>().ok()),
                ) {
                    let def = self.mon_def.get(&new_mon_id).cloned();
                    if let Some(mon) = self
                        .monsters
                        .iter_mut()
                        .find(|m| val_i64(m.get("MonMapID")) == map_id)
                        && let Some(obj) = mon.as_object_mut()
                    {
                        obj.insert("MonID".into(), json!(new_mon_id));
                        if let Some(ref d) = def {
                            for field in ["strMonName", "intLevel", "sRace", "intHPMax"] {
                                if let Some(v) = d.get(field) {
                                    obj.insert(field.into(), v.clone());
                                }
                            }
                        }
                    }
                    if let Some(leaf) = self
                        .mon_tree
                        .get_mut(&map_id)
                        .and_then(Value::as_object_mut)
                    {
                        if let Some(ref d) = def
                            && let Some(max_hp) = d.get("intHPMax")
                        {
                            leaf.insert("intHPMax".into(), max_hp.clone());
                        }
                        leaf.insert("intHP".into(), json!(0));
                        leaf.insert("intState".into(), json!(0));
                    }
                    self.mon_auras.remove(&map_id);
                    self.mon_hud_auras.remove(&map_id);
                    if self.target_mon_map_id == Some(map_id) {
                        self.target_mon_map_id = None;
                    }
                }
            }
            "gtc" => {
                if let (Some(cell), Some(pad)) = (args.first(), args.get(1)) {
                    self.enter_cell(cell, pad);
                    events.push(WorldEvent::CellChanged {
                        cell: self.str_frame.clone(),
                    });
                }
            }
            "resTimed" => {
                // You were revived: AQW goes to the cell the server names, else (as in every
                // recorded one) to the spawn point. The driver sends the `moveToCell`.
                let (cell, pad) = match (args.first(), args.get(1)) {
                    (Some(cell), Some(pad)) if !cell.is_empty() && !pad.is_empty() => {
                        (cell.clone(), pad.clone())
                    }
                    _ => self.spawn_point.clone(),
                };
                let old_cell = self.str_frame.clone();
                self.enter_cell(&cell, &pad);
                if self.str_frame != old_cell {
                    events.push(WorldEvent::CellChanged { cell });
                }
            }
            "dungeonMTC" => {
                if args.first().map(String::as_str) == Some("true")
                    && let Some(spec) = args.get(1)
                {
                    let (cell, pad) = spec.split_once(',').unwrap_or((spec.as_str(), "Spawn"));
                    if !cell.is_empty() {
                        self.enter_cell(cell, if pad.is_empty() { "Spawn" } else { pad });
                        events.push(WorldEvent::CellChanged {
                            cell: self.str_frame.clone(),
                        });
                    }
                }
            }
            "exitArea" => {
                let mut exited_uid = args
                    .first()
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|&uid| uid > 0 && uid != self.uid);
                let mut exited_key = args
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .or_else(|| args.get(2).filter(|s| !s.is_empty()))
                    .map(|name| name.to_lowercase())
                    .filter(|key| *key != self.me_key());

                if let Some(uid) = exited_uid
                    && let Some(av) = self.avatars.remove(&uid)
                    && exited_key.is_none()
                {
                    let name = val_str(av.get("strUsername"));
                    if !name.is_empty() {
                        let key = name.to_lowercase();
                        if key != self.me_key() {
                            exited_key = Some(key);
                        }
                    }
                }
                if exited_key.is_none()
                    && let Some(uid) = exited_uid
                {
                    exited_key = self
                        .uo_tree
                        .iter()
                        .find(|(k, u)| *k != &self.me_key() && val_i64(u.get("entID")) == uid)
                        .map(|(k, _)| k.clone());
                }
                if let Some(key) = exited_key {
                    if let Some(leaf) = self.uo_tree.remove(&key)
                        && exited_uid.is_none()
                    {
                        let leaf_uid = val_i64(leaf.get("entID"));
                        if leaf_uid > 0 && leaf_uid != self.uid {
                            exited_uid = Some(leaf_uid);
                            self.avatars.remove(&leaf_uid);
                        }
                    }
                    self.player_auras.remove(&key);
                    self.player_hud_auras.remove(&key);
                }
                if let Some(uid) = exited_uid
                    && self.target_player_uid == Some(uid)
                {
                    self.target_player_uid = None;
                    self.auto_attacking = false;
                }
            }
            "multiLoginWarning" => {
                self.kicked = true;
                self.active_modal_message =
                    "Your account has been logged in from another location.".into();
                events.push(WorldEvent::Kicked { shown: true });
            }
            "server" | "warning" => {
                let text = args.join(" ");
                if wire::is_slow_down(&text) {
                    self.refund_last_skill(now_ms);
                }
                if cmd == "warning" {
                    self.link.answered_all(now_ms);
                }
            }
            _ => {
                let _ = now_ms;
            }
        }
        events
    }

    fn on_json(
        &mut self,
        cmd: Option<&str>,
        room: Option<i64>,
        data: &Value,
        now_ms: i64,
    ) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        match cmd {
            Some("moveToArea") => {
                // AQW sends `"r": -1` in the outer JSON envelope and the real room ID in `areaId`.
                let area_id = val_i64(data.get("areaId"));
                if let Some(r) = (area_id > 0)
                    .then_some(area_id)
                    .or_else(|| room.filter(|&id| id > 0))
                {
                    self.cur_room = r;
                    self.area_id = r;
                }
                self.str_map_name = val_str(data.get("strMapName")).to_owned();
                self.str_area_name = val_str(data.get("areaName")).to_owned();
                self.str_map_file_name = val_str(data.get("strMapFileName")).to_owned();
                self.str_frame = "Enter".into();
                self.str_pad = "Spawn".into();
                self.map_load_in_progress = false;
                self.conn_detail_visible = false;
                self.conn_detail_text.clear();
                self.clear_target();
                self.reset_spawn_point();
                // AQW keeps your own leaf across maps: `uoBranch` never carries `sta`, and the
                // next `stu` may hold only the stats that changed.
                let my_sta = self
                    .uo_tree
                    .get_mut(&self.me_key())
                    .and_then(Value::as_object_mut)
                    .and_then(|leaf| leaf.remove("sta"));
                self.uo_tree.clear();
                self.avatars.clear();
                // Your raw auras stay with your leaf; the HUD's come from `au` below.
                let me = self.me_key();
                self.player_auras.retain(|name, _| *name == me);
                self.player_hud_auras.clear();
                self.monsters.clear();
                self.mon_def.clear();
                self.mon_tree.clear();
                self.mon_auras.clear();
                self.mon_hud_auras.clear();
                self.map_labels.clear();
                self.map_pads.clear();
                self.rev_map += 1;

                if let Some(defs) = data.get("mondef").and_then(Value::as_array) {
                    for d in defs {
                        let id = val_i64(d.get("MonID"));
                        if id > 0 {
                            self.mon_def.insert(id, d.clone());
                        }
                    }
                }
                let mut branch_by_map_id: BTreeMap<i64, Value> = BTreeMap::new();
                if let Some(branches) = data.get("monBranch").and_then(Value::as_array) {
                    for b in branches {
                        let mid = val_i64(b.get("MonMapID"));
                        if mid > 0 {
                            branch_by_map_id.insert(mid, b.clone());
                        }
                    }
                }
                if let Some(monmap) = data.get("monmap").and_then(Value::as_array) {
                    for m in monmap {
                        let map_id = val_i64(m.get("MonMapID"));
                        let mon_id = val_i64(m.get("MonID"));
                        let mut merged = Map::new();
                        if let Some(def) = self.mon_def.get(&mon_id).and_then(Value::as_object) {
                            for (k, v) in def {
                                merged.insert(k.clone(), v.clone());
                            }
                        }
                        if let Some(obj) = m.as_object() {
                            for (k, v) in obj {
                                merged.insert(k.clone(), v.clone());
                            }
                        }
                        let mut leaf = Map::new();
                        leaf.insert("MonMapID".into(), json!(map_id));
                        let max_hp = val_i64(merged.get("intHPMax"));
                        let hp = merged
                            .get("intHP")
                            .map(|v| val_i64(Some(v)))
                            .unwrap_or(max_hp);
                        leaf.insert("intHP".into(), json!(hp));
                        leaf.insert("intHPMax".into(), json!(max_hp));
                        leaf.insert(
                            "intState".into(),
                            json!(
                                merged
                                    .get("intState")
                                    .map(|v| val_i64(Some(v)))
                                    .unwrap_or(1)
                            ),
                        );
                        if let Some(br) = branch_by_map_id.get(&map_id).and_then(Value::as_object) {
                            for (k, v) in br {
                                leaf.insert(k.clone(), v.clone());
                            }
                        }
                        if let Some(au) = leaf.remove("au") {
                            let hud = self.seed_hud_auras(&au, now_ms);
                            self.mon_hud_auras.insert(map_id, hud);
                        }
                        self.mon_tree.insert(map_id, Value::Object(leaf));
                        self.monsters.push(Value::Object(merged));
                    }
                }
                if let Some(users) = data.get("uoBranch").and_then(Value::as_array) {
                    for u in users {
                        let uname = val_str(u.get("strUsername")).to_owned();
                        if uname.is_empty() {
                            continue;
                        }
                        let key = uname.to_lowercase();
                        if key == self.me_key() || self.username.is_empty() {
                            if let Some(f) = u.get("strFrame").and_then(Value::as_str) {
                                self.str_frame = f.to_owned();
                            }
                            if let Some(p) = u.get("strPad").and_then(Value::as_str) {
                                self.str_pad = p.to_owned();
                            }
                        }
                        let mut leaf = u.clone();
                        if let Some(au) = leaf.as_object_mut().and_then(|leaf| leaf.remove("au")) {
                            let hud = self.seed_hud_auras(&au, now_ms);
                            self.player_hud_auras.insert(key.clone(), hud);
                        }
                        let uid = val_i64(u.get("entID"));
                        if uid > 0 {
                            self.avatars.insert(uid, leaf.clone());
                        }
                        self.uo_tree.insert(key, leaf);
                    }
                }
                if let Some(sta) = my_sta
                    && let Some(leaf) = self
                        .uo_tree
                        .get_mut(&self.me_key())
                        .and_then(Value::as_object_mut)
                {
                    leaf.entry("sta").or_insert(sta);
                }
                events.push(WorldEvent::MapLoaded {
                    map: self.str_map_name.clone(),
                });
                events.push(WorldEvent::Loading {
                    shown: self.conn_detail_visible,
                });
            }
            Some("uotls") => {
                let unm = val_str(data.get("unm"));
                if !unm.is_empty()
                    && let Some(patch) = data.get("o").and_then(Value::as_object)
                {
                    let key = unm.to_lowercase();
                    let is_me = key == self.me_key();
                    let old_cell = self.str_frame.clone();
                    let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
                    if let Some(obj) = entry.as_object_mut() {
                        for (k, v) in patch {
                            if !v.is_null() {
                                obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    if is_me {
                        if let Some(lvl) = patch.get("intLevel") {
                            self.my_obj_data.insert("intLevel".into(), lvl.clone());
                        }
                        if let Some(f) = patch.get("strFrame").and_then(Value::as_str) {
                            self.str_frame = f.to_owned();
                        }
                        if let Some(p) = patch.get("strPad").and_then(Value::as_str) {
                            self.str_pad = p.to_owned();
                        }
                        if self.str_frame != old_cell {
                            self.clear_target();
                            events.push(WorldEvent::CellChanged {
                                cell: self.str_frame.clone(),
                            });
                        }
                    }
                    self.drop_target_in_another_cell();
                }
            }
            Some("auSnap") => {
                // The auras a player already had when they came into view.
                let key = val_str(data.get("unm")).to_lowercase();
                if let Some(au) = data.get("au").filter(|au| au.is_array())
                    && self.uo_tree.contains_key(&key)
                {
                    let hud = self.seed_hud_auras(au, now_ms);
                    self.player_hud_auras.insert(key, hud);
                }
            }
            Some("mtls") => {
                let mon_map_id = val_i64(data.get("id"));
                if mon_map_id > 0
                    && let Some(patch) = data.get("o").and_then(Value::as_object)
                {
                    self.apply_mon_leaf_update(mon_map_id, patch);
                }
            }
            Some("initUserData") => {
                let uid = val_i64(data.get("uid"));
                if let Some(obj) = data.get("data").and_then(Value::as_object) {
                    if uid > 0 {
                        self.avatars.insert(uid, Value::Object(obj.clone()));
                    }
                    let uname = val_str(obj.get("strUsername"));
                    let is_me = (self.uid > 0 && uid == self.uid)
                        || (!self.username.is_empty()
                            && uname.eq_ignore_ascii_case(&self.username))
                        || self.username.is_empty();
                    if is_me {
                        if self.uid == 0 && uid > 0 {
                            self.uid = uid;
                        }
                        if !uname.is_empty() {
                            self.username = uname.to_owned();
                        }
                        for (k, v) in obj {
                            self.my_obj_data.insert(k.clone(), v.clone());
                        }
                        if let Some(bc) = opt_i64(obj.get("iBankCount")) {
                            self.bank_count = bc.max(0);
                        }
                        if obj.contains_key("iCP") || !self.my_obj_data.contains_key("iRank") {
                            let cp = val_i64(self.my_obj_data.get("iCP"));
                            self.set_class_points(cp);
                        }
                        self.art_loaded = true;
                        self.connected = true;
                    }
                }
            }
            Some("initUserDatas") => {
                if let Some(list) = data.get("a").and_then(Value::as_array) {
                    for entry in list {
                        let uid = val_i64(entry.get("uid"));
                        if uid > 0
                            && let Some(d) = entry.get("data")
                        {
                            self.avatars.insert(uid, d.clone());
                        }
                    }
                }
            }
            Some("stu") => {
                if let Some(sta) = data.get("sta").and_then(Value::as_object) {
                    if let Some(haste) = sta.get("$tha").or_else(|| sta.get("$HASTE")) {
                        self.base_haste = val_f64(Some(haste)).unwrap_or(0.0);
                    }
                    if let Some(cmc) = sta.get("$cmc")
                        && let Some(val) = val_f64(Some(cmc))
                    {
                        self.mana_cost_multiplier = val.clamp(0.0, 2.0);
                    }
                    let key = self.me_key();
                    if !key.is_empty() {
                        let leaf = self.uo_tree.entry(key).or_insert_with(|| json!({}));
                        if let Some(obj) = leaf.as_object_mut() {
                            // Most `stu`s carry only the stats that changed.
                            match obj.get_mut("sta").and_then(Value::as_object_mut) {
                                Some(kept) => {
                                    kept.extend(sta.iter().map(|(k, v)| (k.clone(), v.clone())));
                                }
                                None => {
                                    obj.insert("sta".into(), Value::Object(sta.clone()));
                                }
                            }
                        }
                    }
                }
            }
            Some("loadFactions") => {
                if let Some(factions) = data.get("factions").and_then(Value::as_array) {
                    self.factions = factions.clone();
                    for f in &mut self.factions {
                        inv_cat::init_faction(f);
                    }
                }
            }
            Some("addFaction") => {
                if let Some(mut f) = data.get("faction").cloned() {
                    inv_cat::init_faction(&mut f);
                    let fid = val_i64(f.get("FactionID"));
                    if fid > 0
                        && let Some(existing) = self
                            .factions
                            .iter_mut()
                            .find(|e| val_i64(e.get("FactionID")) == fid)
                    {
                        *existing = f;
                    } else {
                        self.factions.push(f);
                    }
                }
            }
            Some("seia") => {
                self.potion_locked_at = None;
                if val_i64(data.get("iRes")) == 1
                    && let Some(patch) = data.get("o").and_then(Value::as_object)
                {
                    if self.active_skills.len() < 6 {
                        self.active_skills.resize(6, Value::Null);
                    }
                    if !self.active_skills[5].is_object() {
                        self.active_skills[5] = json!({ "ref": "i1", "ts": 0, "isOK": true });
                    }
                    let cooling = self.potion_cooldown(now_ms);
                    if let Some(obj) = self.active_skills[5].as_object_mut() {
                        obj.remove("tgtMax");
                        obj.remove("tgtMin");
                        obj.remove("auras");
                        if let Some((ts, cd)) = &cooling {
                            obj.insert("ts".into(), json!(ts));
                            obj.insert("OldCD".into(), json!(cd));
                        } else {
                            obj.insert("ts".into(), json!(0));
                            obj.remove("OldCD");
                        }
                        obj.insert("isOK".into(), json!(true));
                        for (k, v) in patch {
                            if !matches!(k.as_str(), "nam" | "ref" | "desc" | "typ") {
                                obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    if cooling.is_none() {
                        self.clear_skill_tracking(5);
                    }
                    if self.enabled_mods.contains("InfiniteRange") {
                        self.apply_infinite_range();
                    }
                }
            }
            Some("sAct") => {
                if let Some(acts) = data.get("actions") {
                    self.apply_sact(acts);
                }
            }
            Some("ct") | Some("cb") => {
                self.apply_combat_batch(data, now_ms);
            }
            Some("sars") => {
                self.apply_sars_entry(data, now_ms);
            }
            Some("aura+") | Some("aura++") | Some("aura-") | Some("aura--") | Some("aura=") => {
                self.apply_aura_event(data, now_ms);
            }
            Some("clearAuras") => {
                self.clear_self_non_persistent_auras();
            }
            Some("loadInventoryBig") => {
                let mut bags_changed = false;
                if let Some(items) = data.get("items").and_then(Value::as_array) {
                    self.items = items.clone();
                    for it in &mut self.items {
                        sync_item_ienh(it);
                    }
                    self.rev_items += 1;
                    self.seed_initial_class_points();
                    bags_changed = true;
                }
                if let Some(hitems) = data.get("hitems").and_then(Value::as_array) {
                    self.house_items = hitems.clone();
                    self.rev_house += 1;
                    bags_changed = true;
                }
                if let Some(factions) = data.get("factions").and_then(Value::as_array) {
                    self.factions = factions.clone();
                    for f in &mut self.factions {
                        inv_cat::init_faction(f);
                    }
                }
                if let Some(ms) = data.get("iMiscSlots") {
                    let v = val_i64(Some(ms));
                    if v > 0 {
                        self.misc_slots = v;
                    }
                }
                if let Some(bc) = opt_i64(data.get("bankCount")) {
                    self.bank_count = bc.max(0);
                }
                self.inv_loaded = true;
                if bags_changed {
                    self.refresh_quest_statuses();
                }
            }
            Some("initInventory") => {
                if let Some(items) = data.get("items").and_then(Value::as_array) {
                    self.items = items.clone();
                    for it in &mut self.items {
                        sync_item_ienh(it);
                    }
                    self.rev_items += 1;
                    self.inv_loaded = true;
                    self.seed_initial_class_points();
                    self.refresh_quest_statuses();
                }
            }
            Some("loadHouseInventory") => {
                if let Some(items) = data
                    .get("hitems")
                    .or_else(|| data.get("items"))
                    .and_then(Value::as_array)
                {
                    self.house_items = items.clone();
                    self.rev_house += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some("loadBank") => {
                if let Some(items) = data
                    .get("items")
                    .or_else(|| data.get("bank"))
                    .and_then(Value::as_array)
                {
                    tracing::debug!("protocol: loadBank loaded {} items", items.len());
                    self.bank_items = items.clone();
                    for it in &mut self.bank_items {
                        sync_item_ienh(it);
                    }
                    self.bank_count = self
                        .bank_items
                        .iter()
                        .filter(|it| !inv_cat::is_ac(it))
                        .count() as i64;
                    self.bank_loaded = true;
                    self.popup_label = "Bank".into();
                    self.rev_bank += 1;
                } else {
                    tracing::debug!(
                        "protocol: loadBank unexpected shape: keys={:?}",
                        data.as_object().map(|o| o.keys().collect::<Vec<_>>())
                    );
                }
            }
            Some("loadShop") => {
                if let Some(si) = data.get("shopinfo") {
                    self.shop_info = Some(si.clone());
                    self.rev_shop += 1;
                }
            }
            Some("loadHairShop") => {
                if let Some(si) = data.get("hairshopinfo").or_else(|| data.get("shopinfo")) {
                    self.hair_shop_info = Some(si.clone());
                }
            }
            Some("getQuests") | Some("getQuests2") => {
                if let Some(quests) = data.get("quests").and_then(Value::as_object) {
                    for (id_s, q) in quests {
                        let mut q_val = q.clone();
                        if let Ok(id) = id_s.parse::<i64>()
                            && self.accepted_quests.contains(&id)
                            && let Some(obj) = q_val.as_object_mut()
                        {
                            obj.insert("status".into(), Value::String("p".into()));
                        }
                        self.quest_tree.insert(id_s.clone(), q_val);
                    }
                    self.rev_quests += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some("acceptQuest") => {
                if let Some(id) = data.get("QuestID").map(|v| val_i64(Some(v))) {
                    let ok = data.get("bSuccess").is_none_or(|v| val_i64(Some(v)) != 0);
                    if ok {
                        self.accepted_quests.insert(id);
                        if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                            && let Some(obj) = q.as_object_mut()
                        {
                            obj.insert("status".into(), Value::String("p".into()));
                        }
                        self.refresh_quest_statuses();
                    } else {
                        self.accepted_quests.remove(&id);
                        if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                            && let Some(obj) = q.as_object_mut()
                        {
                            obj.remove("status");
                        }
                    }
                    self.rev_quests += 1;
                }
            }
            Some("ccqr") => {
                let ok = data.get("bSuccess").is_none_or(|v| val_i64(Some(v)) != 0);
                if ok && let Some(id) = data.get("QuestID").map(|v| val_i64(Some(v))) {
                    self.accepted_quests.remove(&id);
                    if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                        && let Some(obj) = q.as_object_mut()
                    {
                        obj.remove("status");
                    }
                    self.rev_quests += 1;
                }
            }
            Some("updateQuest") => {
                let slot = val_i64(data.get("iIndex"));
                let value = val_i64(data.get("iValue"));
                if let Some((key, idx)) = quest_string_key_and_offset(slot)
                    && (0..36).contains(&value)
                {
                    let ch = if value < 10 {
                        (b'0' + value as u8) as char
                    } else {
                        (b'a' + (value - 10) as u8) as char
                    };
                    let mut chars: Vec<char> =
                        val_str(self.my_obj_data.get(&key)).chars().collect();
                    if chars.len() <= idx {
                        chars.resize(idx + 1, '0');
                    }
                    chars[idx] = ch;
                    self.my_obj_data
                        .insert(key, Value::String(chars.into_iter().collect()));
                }
            }
            Some("dropItem") => {
                if let Some(items) = data.get("items").and_then(Value::as_object) {
                    for (key, item) in items {
                        let id = val_i64(item.get("ItemID"));
                        let id = if id > 0 {
                            id
                        } else {
                            key.parse::<i64>().unwrap_or(0)
                        };
                        if id > 0 {
                            self.pending_drops.insert(id, item.clone());
                        }
                    }
                }
            }
            Some("getDrop") => {
                if val_i64(data.get("bSuccess")) != 0 {
                    let item_id = val_i64(data.get("ItemID"));
                    if item_id > 0 {
                        let mut merged = self
                            .pending_drops
                            .get(&item_id)
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default();
                        if let Some(obj) = data.as_object() {
                            for (k, v) in obj {
                                if !matches!(k.as_str(), "cmd" | "bSuccess" | "sMsg") {
                                    merged.insert(k.clone(), v.clone());
                                }
                            }
                        }
                        self.apply_single_item_grant(&Value::Object(merged));
                    }
                }
            }
            Some("addItems") => {
                self.link.answered("getMapItem", now_ms);
                self.apply_item_grants(data);
            }
            Some("turnIn") => {
                if let Some(items) = data.get("sItems").and_then(Value::as_str) {
                    self.apply_turnin_deductions(items);
                }
                self.rev_items += 1;
                self.rev_temp += 1;
                self.rev_quests += 1;
                self.refresh_quest_statuses();
            }
            Some("enhanceItemShop") | Some("enhanceItemLocal") => {
                let ok = data
                    .get("bSuccess")
                    .or_else(|| data.get("bitSuccess"))
                    .is_none_or(|v| val_i64(Some(v)) != 0);
                if ok {
                    let mut target_ids: Vec<i64> = data
                        .get("ItemIDs")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .map(|v| val_i64(Some(v)))
                                .filter(|&id| id > 0)
                                .collect()
                        })
                        .unwrap_or_default();
                    let single_id = val_i64(data.get("ItemID"));
                    if single_id > 0 && !target_ids.contains(&single_id) {
                        target_ids.push(single_id);
                    }
                    let enh = data.get("enh").unwrap_or(data);
                    let mut updated = false;
                    for target_id in target_ids {
                        if let Some(item) = self
                            .items
                            .iter_mut()
                            .find(|i| val_i64(i.get("ItemID")) == target_id)
                            && let Some(obj) = item.as_object_mut()
                        {
                            let enh_id = val_i64(
                                enh.get("EnhID")
                                    .or_else(|| enh.get("iEnh"))
                                    .or_else(|| data.get("enh").and_then(|e| e.get("ItemID"))),
                            );
                            if enh_id > 0 {
                                obj.insert("EnhID".into(), json!(enh_id));
                                obj.insert("iEnh".into(), json!(enh_id));
                            }
                            if let Some(lvl) = enh.get("EnhLvl").or_else(|| enh.get("iLvl")) {
                                obj.insert("EnhLvl".into(), json!(val_i64(Some(lvl))));
                            }
                            if let Some(pat) = enh
                                .get("EnhPatternID")
                                .or_else(|| enh.get("EnhPID"))
                                .or_else(|| enh.get("PatternID"))
                            {
                                obj.insert("EnhPatternID".into(), json!(val_i64(Some(pat))));
                            }
                            if let Some(dps) = enh.get("EnhDPS").or_else(|| enh.get("iDPS")) {
                                obj.insert("EnhDPS".into(), json!(val_i64(Some(dps))));
                            }
                            if let Some(rty) = enh.get("EnhRty").or_else(|| enh.get("iRty")) {
                                obj.insert("EnhRty".into(), json!(val_i64(Some(rty))));
                            }
                            if let Some(rng) = enh.get("EnhRng") {
                                obj.insert("EnhRng".into(), json!(val_i64(Some(rng))));
                            }
                            let proc_id = val_i64(enh.get("ProcID"));
                            obj.insert("ProcID".into(), json!(proc_id));
                            if let Some(meta) = enh.get("sMeta").and_then(Value::as_str) {
                                obj.insert("sMeta".into(), Value::String(meta.to_owned()));
                            }
                            updated = true;
                        }
                    }
                    if updated {
                        self.rev_items += 1;
                    }
                    let cost = val_i64(data.get("iCost"));
                    if cost > 0 {
                        let key = if val_i64(data.get("bCoins")) != 0 {
                            "intCoins"
                        } else {
                            "intGold"
                        };
                        let cur = val_i64(self.my_obj_data.get(key));
                        self.my_obj_data
                            .insert(key.into(), json!(cur.saturating_sub(cost).max(0)));
                    }
                }
            }
            Some("buyItem") => {
                self.link.answered("buyItem", now_ms);
                // Taken by a refusal too, so no later reply is charged for it.
                let asked = self.shop_buy_item.take();
                if val_i64(data.get("bitSuccess")) == 1 {
                    let bought_id = val_i64(data.get("ItemID"));
                    let bought_qty = val_i64(data.get("iQty")).max(1);
                    let asked = asked.filter(|(id, _)| *id == bought_id).map(|(_, it)| it);
                    // Bought from a shop that isn't loaded: the loaded one's entry still says what
                    // the item is, but not what it cost there (the next `balance` will).
                    let price_known = !matches!(asked, Some(None));
                    let entry = asked
                        .flatten()
                        .or_else(|| self.shop_entry(bought_id, None).cloned());
                    if let Some(mut entry) = entry {
                        // The reply has no price: AQW charges the shop entry's. The materials of a
                        // merge go with the `turnIn` the server sends before this reply.
                        let cost = val_i64(entry.get("iCost")).saturating_mul(bought_qty);
                        if price_known && cost > 0 {
                            let key = if inv_cat::is_ac(&entry) {
                                "intCoins"
                            } else {
                                "intGold"
                            };
                            let cur = val_i64(self.my_obj_data.get(key));
                            self.my_obj_data
                                .insert(key.into(), json!(cur.saturating_sub(cost).max(0)));
                        }
                        if let Some(obj) = entry.as_object_mut() {
                            if let Some(cid) = data.get("CharItemID") {
                                obj.insert("CharItemID".into(), cid.clone());
                            }
                            obj.insert("iQty".into(), json!(bought_qty));
                            obj.remove("iQtyNow");
                        }
                        self.apply_single_item_grant(&entry);
                    }
                    self.rev_items += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some(cmd @ ("xpboost" | "gboost" | "repboost" | "cpboost")) => {
                let counter = match cmd {
                    "xpboost" => "iBoostXP",
                    "gboost" => "iBoostG",
                    "repboost" => "iBoostRep",
                    _ => "iBoostCP",
                };
                if val_str(data.get("op")) == "+" {
                    self.my_obj_data
                        .insert(counter.into(), json!(val_i64(data.get("iSecsLeft"))));
                } else {
                    self.my_obj_data.remove(counter);
                }
            }
            Some("sellItem") => {
                self.link.answered("sellItem", now_ms);
                let char_item_id = val_i64(data.get("CharItemID"));
                let qty_now = val_i64(data.get("iQtyNow"));
                let cost = val_i64(data.get("intAmount"));
                let is_ac = val_i64(data.get("bCoins")) == 1;
                if cost > 0 {
                    let key = if is_ac { "intCoins" } else { "intGold" };
                    let cur = val_i64(self.my_obj_data.get(key));
                    self.my_obj_data
                        .insert(key.into(), json!(cur.saturating_add(cost)));
                }
                if char_item_id > 0 {
                    if qty_now <= 0 {
                        self.items
                            .retain(|it| val_i64(it.get("CharItemID")) != char_item_id);
                    } else if let Some(it) = self
                        .items
                        .iter_mut()
                        .find(|it| val_i64(it.get("CharItemID")) == char_item_id)
                        && let Some(obj) = it.as_object_mut()
                    {
                        obj.insert("iQty".into(), json!(qty_now));
                    }
                    self.rev_items += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some("removeItem") => {
                let item_id = val_i64(data.get("ItemID"));
                let qty_now = data.get("iQtyNow").map(|v| val_i64(Some(v)));
                if item_id > 0 {
                    if qty_now.is_none_or(|q| q <= 0) {
                        self.items.retain(|it| val_i64(it.get("ItemID")) != item_id);
                    } else if let Some(q) = qty_now
                        && let Some(it) = self
                            .items
                            .iter_mut()
                            .find(|it| val_i64(it.get("ItemID")) == item_id)
                        && let Some(obj) = it.as_object_mut()
                    {
                        obj.insert("iQty".into(), json!(q));
                    }
                    self.rev_items += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some("bankFromInv") => {
                let ok = data
                    .get("bSuccess")
                    .or_else(|| data.get("bitSuccess"))
                    .is_none_or(|v| val_i64(Some(v)) != 0);
                if ok {
                    let item_id = val_i64(data.get("ItemID"));
                    if item_id > 0 {
                        let moved = if let Some(pos) = self
                            .items
                            .iter()
                            .position(|it| val_i64(it.get("ItemID")) == item_id)
                        {
                            self.rev_items += 1;
                            Some(self.items.remove(pos))
                        } else if let Some(pos) = self
                            .house_items
                            .iter()
                            .position(|it| val_i64(it.get("ItemID")) == item_id)
                        {
                            self.rev_house += 1;
                            Some(self.house_items.remove(pos))
                        } else {
                            None
                        };
                        if let Some(item) = moved {
                            let non_ac = !inv_cat::is_ac(&item);
                            if push_or_merge_item(&mut self.bank_items, item) && non_ac {
                                self.bank_count = self.bank_count.saturating_add(1);
                            }
                            self.rev_bank += 1;
                            self.refresh_quest_statuses();
                        }
                    }
                }
            }
            Some("bankToInv") => {
                let ok = data
                    .get("bSuccess")
                    .or_else(|| data.get("bitSuccess"))
                    .is_none_or(|v| val_i64(Some(v)) != 0);
                if ok {
                    let item_id = val_i64(data.get("ItemID"));
                    if item_id > 0
                        && let Some(pos) = self
                            .bank_items
                            .iter()
                            .position(|it| val_i64(it.get("ItemID")) == item_id)
                    {
                        let mut item = self.bank_items.remove(pos);
                        if !inv_cat::is_ac(&item) {
                            self.bank_count = self.bank_count.saturating_sub(1).max(0);
                        }
                        if inv_cat::is_house(&item) {
                            push_or_merge_item(&mut self.house_items, item);
                            self.rev_house += 1;
                        } else {
                            sync_item_ienh(&mut item);
                            push_or_merge_item(&mut self.items, item);
                            self.rev_items += 1;
                        }
                        self.rev_bank += 1;
                        self.refresh_quest_statuses();
                    }
                }
            }
            Some("bankSwapInv") => {
                let ok = data
                    .get("bSuccess")
                    .or_else(|| data.get("bitSuccess"))
                    .is_none_or(|v| val_i64(Some(v)) != 0);
                if ok {
                    let inv_id = val_i64(data.get("invItemID"));
                    let bank_id = val_i64(data.get("bankItemID"));
                    let inv_item = (inv_id > 0)
                        .then(|| {
                            self.items
                                .iter()
                                .position(|it| val_i64(it.get("ItemID")) == inv_id)
                                .map(|p| {
                                    self.rev_items += 1;
                                    self.items.remove(p)
                                })
                                .or_else(|| {
                                    self.house_items
                                        .iter()
                                        .position(|it| val_i64(it.get("ItemID")) == inv_id)
                                        .map(|p| {
                                            self.rev_house += 1;
                                            self.house_items.remove(p)
                                        })
                                })
                        })
                        .flatten();
                    let bank_item = (bank_id > 0)
                        .then(|| {
                            self.bank_items
                                .iter()
                                .position(|it| val_i64(it.get("ItemID")) == bank_id)
                                .map(|p| self.bank_items.remove(p))
                        })
                        .flatten();
                    let mut bank_delta: i64 = 0;
                    if let Some(mut it) = bank_item {
                        if !inv_cat::is_ac(&it) {
                            bank_delta -= 1;
                        }
                        if inv_cat::is_house(&it) {
                            push_or_merge_item(&mut self.house_items, it);
                            self.rev_house += 1;
                        } else {
                            sync_item_ienh(&mut it);
                            push_or_merge_item(&mut self.items, it);
                            self.rev_items += 1;
                        }
                    }
                    if let Some(it) = inv_item {
                        let non_ac = !inv_cat::is_ac(&it);
                        if push_or_merge_item(&mut self.bank_items, it) && non_ac {
                            bank_delta += 1;
                        }
                    }
                    if bank_delta != 0 {
                        self.bank_count = self.bank_count.saturating_add(bank_delta).max(0);
                    }
                    self.rev_bank += 1;
                    self.refresh_quest_statuses();
                }
            }
            Some("equipItem") | Some("unequipItem") => {
                let uid = val_i64(data.get("uid"));
                let is_me = uid == 0 || uid == self.uid;
                let equip = cmd == Some("equipItem");
                let item_id = val_i64(data.get("ItemID"));
                let mut slot = val_str(data.get("strES").or_else(|| data.get("sES"))).to_owned();
                if is_me
                    && slot.is_empty()
                    && let Some(found) = self
                        .items
                        .iter()
                        .find(|it| val_i64(it.get("ItemID")) == item_id)
                {
                    slot = val_str(found.get("sES")).to_owned();
                }
                let mut matched_item: Option<Value> = None;
                if is_me {
                    for it in &mut self.items {
                        let id = val_i64(it.get("ItemID"));
                        if let Some(obj) = it.as_object_mut() {
                            if id == item_id {
                                obj.insert("bEquip".into(), json!(i64::from(equip)));
                                matched_item = Some(Value::Object(obj.clone()));
                            } else if equip && !slot.is_empty() && val_str(obj.get("sES")) == slot {
                                obj.insert("bEquip".into(), json!(0));
                            }
                        }
                    }
                    if !slot.is_empty() {
                        if equip {
                            let entry = build_eqp_entry(data, matched_item.as_ref());
                            let eqp = ensure_eqp_map(&mut self.my_obj_data);
                            eqp.insert(slot.clone(), entry);
                        } else if let Some(eqp) = self
                            .my_obj_data
                            .get_mut("eqp")
                            .and_then(Value::as_object_mut)
                        {
                            eqp.remove(&slot);
                        }
                    }
                    self.rev_items += 1;
                }
                if uid > 0
                    && !slot.is_empty()
                    && let Some(avatar) = self.avatars.get_mut(&uid).and_then(Value::as_object_mut)
                {
                    if equip {
                        let entry = build_eqp_entry(data, matched_item.as_ref());
                        let eqp = ensure_eqp_map(avatar);
                        eqp.insert(slot, entry);
                    } else if let Some(eqp) = avatar.get_mut("eqp").and_then(Value::as_object_mut) {
                        eqp.remove(&slot);
                    }
                }
            }
            Some("updateClass") => {
                let uid = val_i64(data.get("uid"));
                if uid == self.uid || uid == 0 {
                    if let Some(name) = data.get("sClassName").and_then(Value::as_str) {
                        self.my_obj_data
                            .insert("strClassName".into(), Value::String(name.to_owned()));
                    }
                    if let Some(cp) = data.get("iCP") {
                        self.set_class_points(val_i64(Some(cp)));
                    }
                    self.rev_items += 1;
                }
            }
            Some("addGoldExp") => {
                if let Some(gold) = data.get("intGold") {
                    let cur = val_i64(self.my_obj_data.get("intGold"));
                    self.my_obj_data.insert(
                        "intGold".into(),
                        json!(cur.saturating_add(val_i64(Some(gold)))),
                    );
                }
                if let Some(exp) = data.get("intExp") {
                    let cur = val_i64(self.my_obj_data.get("intExp"));
                    self.my_obj_data.insert(
                        "intExp".into(),
                        json!(cur.saturating_add(val_i64(Some(exp)))),
                    );
                }
                if let Some(cp) = data.get("iCP") {
                    let add = val_i64(Some(cp));
                    let cur = val_i64(self.my_obj_data.get("iCP"));
                    self.set_class_points(cur.saturating_add(add));
                    self.rev_items += 1;
                }
                let fid = val_i64(data.get("FactionID"));
                let add_rep = val_i64(data.get("iRep"));
                if fid > 0 && add_rep != 0 {
                    for f in &mut self.factions {
                        if val_i64(f.get("FactionID")) == fid {
                            if let Some(obj) = f.as_object_mut() {
                                let next = val_i64(obj.get("iRep")).saturating_add(add_rep);
                                obj.insert("iRep".into(), json!(next));
                            }
                            inv_cat::init_faction(f);
                            break;
                        }
                    }
                }
            }
            Some("levelUp") => {
                if let Some(lvl) = data.get("intLevel") {
                    self.my_obj_data.insert("intLevel".into(), lvl.clone());
                }
                if let Some(xp) = data.get("xp") {
                    self.my_obj_data
                        .insert("intExp".into(), json!(val_i64(Some(xp))));
                }
                if let Some(req) = data.get("intExpToLevel") {
                    self.my_obj_data.insert("intExpToLevel".into(), req.clone());
                }
            }
            Some("setAchievement") => {
                if let Some(field) = data.get("field").and_then(Value::as_str)
                    && let Some(index) = data.get("index").and_then(|v| match v {
                        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
                        Value::String(s) => s.trim().parse::<i64>().ok(),
                        _ => None,
                    })
                {
                    let value = val_i64(data.get("value"));
                    self.set_achievement(field, index, value);
                }
            }
            Some("balance") => {
                for field in ["intGold", "intExp", "intCoins", "iUpgDays"] {
                    if let Some(v) = data.get(field)
                        && !v.is_null()
                    {
                        self.my_obj_data.insert(field.into(), v.clone());
                    }
                }
            }
            Some("loadPrefs") => {
                if let Some(obj) = data
                    .pointer("/result/prefs")
                    .or_else(|| data.get("data"))
                    .and_then(Value::as_object)
                {
                    for (k, v) in obj {
                        self.uo_pref.insert(k.clone(), v.clone());
                    }
                }
            }
            // `pi` (an invite), `ps` (a summon) and `pd` (declined) only ask or tell the player.
            Some("pa") => {
                if self.party_owner.is_empty() {
                    self.party_owner = val_str(data.get("owner")).to_owned();
                }
                if self.party_id == -1
                    && let Some(pid) = opt_i64(data.get("pid"))
                {
                    self.party_id = pid;
                }
                let me = self.me_key();
                for name in data
                    .get("ul")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let name = val_str(Some(name)).to_lowercase();
                    if !name.is_empty() && name != me && !self.party_members.contains(&name) {
                        self.party_members.push(name);
                    }
                }
            }
            Some("pr") => {
                self.set_party_owner(data);
                let name = val_str(data.get("unm")).to_lowercase();
                if !name.is_empty() && name == self.me_key() {
                    self.leave_party();
                } else {
                    self.party_members.retain(|m| *m != name);
                }
            }
            Some("pp") => self.set_party_owner(data),
            Some("pc") => self.leave_party(),
            _ => {}
        }
        events
    }

    fn apply_sact(&mut self, acts: &Value) {
        let cur_class = val_str(self.my_obj_data.get("strClassName")).to_owned();
        if !cur_class.is_empty() {
            self.last_class_name = cur_class;
        }
        if let Some(incoming) = acts.get("active").and_then(Value::as_array) {
            if self.active_skills.len() < 6 {
                self.active_skills.resize(6, Value::Null);
            }
            // A new class keeps the potion you have equipped, off cooldown.
            let has_potion = if let Some(potion) = self.active_skills[5].as_object_mut() {
                potion.insert("ts".into(), json!(0));
                potion.remove("OldCD");
                self.potion_locked_at = None;
                self.clear_skill_tracking(5);
                true
            } else {
                false
            };
            for (i, skill) in incoming.iter().enumerate() {
                let slot = if val_str(skill.get("ref")) == "i1" {
                    5
                } else {
                    i
                };
                if slot >= self.active_skills.len() {
                    continue;
                }
                if slot == 5 && has_potion {
                    continue;
                }
                let prev = &self.active_skills[slot];
                let same_skill = !prev.is_null()
                    && val_str(prev.get("ref")) == val_str(skill.get("ref"))
                    && val_str(prev.get("nam")) == val_str(skill.get("nam"));
                let prev_ts = if same_skill {
                    val_i64(prev.get("ts"))
                } else {
                    0
                };
                let mut next = skill.clone();
                if let Some(obj) = next.as_object_mut() {
                    obj.insert("ts".into(), json!(prev_ts));
                    obj.entry("isOK".to_owned()).or_insert_with(|| json!(true));
                }
                self.active_skills[slot] = next;
                if !same_skill {
                    self.clear_skill_tracking(slot);
                }
            }
        }
        if let Some(passive) = acts.get("passive").and_then(Value::as_array) {
            self.passive_skills = passive.clone();
        }
        if self.enabled_mods.contains("InfiniteRange") {
            self.apply_infinite_range();
        }
    }

    /// Sets `"range": 20000` on every active and passive skill object (matches `Combat.as::infiniteRange`).
    pub fn apply_infinite_range(&mut self) {
        for skill in self
            .active_skills
            .iter_mut()
            .chain(self.passive_skills.iter_mut())
        {
            if let Some(obj) = skill.as_object_mut() {
                obj.insert("range".into(), json!(INFINITE_RANGE));
            }
        }
    }

    fn apply_combat_batch(&mut self, data: &Value, now_ms: i64) {
        if let Some(players) = data.get("p").and_then(Value::as_object) {
            for (uname, patch) in players {
                if let Some(patch_obj) = patch.as_object() {
                    let key = uname.to_lowercase();
                    let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
                    if let Some(obj) = entry.as_object_mut() {
                        for (k, v) in patch_obj {
                            if !v.is_null() {
                                obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                }
            }
        }
        if let Some(mons) = data.get("m").and_then(Value::as_object) {
            for (id_s, patch) in mons {
                if let Ok(mon_map_id) = id_s.parse::<i64>()
                    && let Some(patch_obj) = patch.as_object()
                {
                    self.apply_mon_leaf_update(mon_map_id, patch_obj);
                }
            }
        }
        if let Some(auras) = data.get("a").and_then(Value::as_array) {
            for entry in auras {
                self.apply_aura_event(entry, now_ms);
            }
        }
        if let Some(sarsa) = data.get("sarsa").and_then(Value::as_array) {
            for entry in sarsa {
                self.apply_sars_entry(entry, now_ms);
            }
        }
    }

    /// Processes a standalone `cmd: "sars"` packet or an element of `ct.sarsa`.
    /// Applies any embedded aura events in `"a"` and, when a non-auto skill cast by this player
    /// is rejected (`iRes == 0`), restores that slot's previous `ts` so long cooldowns aren't
    /// stuck locked locally.
    fn apply_sars_entry(&mut self, entry: &Value, now_ms: i64) {
        if let Some(a_list) = entry.get("a").and_then(Value::as_array) {
            for ev in a_list {
                if ev.get("cmd").is_some() {
                    self.apply_aura_event(ev, now_ms);
                }
            }
        }
        if self.uid <= 0 {
            return;
        }
        let caster_uid = val_str(entry.get("cInf"))
            .strip_prefix("p:")
            .and_then(|s| s.parse::<i64>().ok());
        if caster_uid != Some(self.uid) {
            return;
        }
        let Some(act_id) = opt_i64(entry.get("actID")) else {
            return;
        };
        let Some(i_res) = opt_i64(entry.get("iRes")) else {
            return;
        };
        let Some(slot) = self
            .skill_act_ids
            .iter()
            .take(self.active_skills.len())
            .position(|&id| id == Some(act_id))
        else {
            return;
        };
        self.skill_act_ids[slot] = None;
        if self.last_skill_slot == Some(slot) {
            self.last_skill_slot = None;
            self.last_skill_prev_ts = None;
        }
        if i_res == 0
            && !Self::is_auto_skill(&self.active_skills[slot])
            && let Some(obj) = self.active_skills[slot].as_object_mut()
        {
            Self::refund_cooldown(obj, self.skill_prev_ts[slot]);
        }
    }

    fn apply_aura_event(&mut self, ev: &Value, now_ms: i64) {
        let cmd = val_str(ev.get("cmd"));
        if cmd == "clearAuras" {
            self.clear_self_non_persistent_auras();
            return;
        }
        // `aura*` is only AQW's `"* IMMUNE *"` floating combat text (`World/showAuraChange`);
        // it never adds, stacks, or removes any aura.
        if cmd == "aura*" {
            return;
        }
        let target_spec = val_str(ev.get("tInf"));
        // `tInf` can be comma-separated for AoE auras: `"p:42,p:43"` or `"m:1,m:2"`.
        let mut targets = Vec::new();
        for part in target_spec.split(',') {
            let part = part.trim();
            if let Some(rest) = part.strip_prefix("p:")
                && let Ok(uid) = rest.parse::<i64>()
                && uid > 0
                && let Some(name) = self.username_for_uid(uid)
            {
                targets.push(AuraTarget::Player(name));
            } else if let Some(rest) = part.strip_prefix("m:")
                && let Ok(mid) = rest.parse::<i64>()
            {
                targets.push(AuraTarget::Monster(mid));
            }
        }
        if targets.is_empty() {
            return;
        }

        for target in &targets {
            let aura_list: Vec<&Value> =
                if let Some(arr) = ev.get("auras").and_then(Value::as_array) {
                    arr.iter().collect()
                } else if let Some(single) = ev.get("aura") {
                    vec![single]
                } else {
                    continue;
                };

            for aura in aura_list {
                let name = val_str(aura.get("nam")).to_owned();
                if name.is_empty() {
                    continue;
                }
                match cmd {
                    "aura-" | "aura--" => {
                        if let Some(stk) = opt_i64(aura.get("stk")).filter(|&s| s > 0) {
                            self.update_aura_stacks(target, &name, stk, aura.get("dur"), now_ms);
                        } else {
                            self.remove_aura(target, &name);
                        }
                    }
                    "aura=" => {
                        if let Some(stk) = opt_i64(aura.get("stk")) {
                            self.update_aura_stacks(target, &name, stk.max(1), None, now_ms);
                        }
                    }
                    // `aura+p` (class passives) goes to `leaf.passives` in `Game4000r10.swf`,
                    // never `leaf.auras` or `leaf.hudAuras`, and `Auras.as` ignores `passives`.
                    "aura+" | "aura++" => {
                        // Mirror AQW's `World/hudAuraSync`: ignore auras landing on a dead
                        // monster (`intState == 0` or `intHP <= 0`, e.g. on a killing blow in
                        // the same `ct`).
                        if let AuraTarget::Monster(mid) = target
                            && self.mon_tree.get(mid).is_some_and(|m| {
                                opt_i64(m.get("intState")) == Some(0)
                                    || opt_i64(m.get("intHP")).is_some_and(|hp| hp <= 0)
                            })
                        {
                            continue;
                        }
                        self.upsert_aura(target, aura, now_ms);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Mirrors AQW's `clearAuras` handler: drops non-persistent auras on `myAvatar`.
    fn clear_self_non_persistent_auras(&mut self) {
        let me = self.username.to_lowercase();
        if me.is_empty() {
            return;
        }
        if let Some(list) = self.player_auras.get_mut(&me) {
            list.retain(|a| is_truthy_flag(a.get("persist")));
        }
        if let Some(hud) = self.player_hud_auras.get_mut(&me) {
            hud.retain(|_, a| a.persist);
        }
    }

    /// Updates an existing aura's stack count (and optional remaining duration) in both
    /// `hudAuras` and raw `leaf.auras` for `aura=` and partial-stack `aura-`/`aura--`, matching
    /// AQW's `World/hudAuraSync` while keeping raw `is_aura_live` in sync.
    fn update_aura_stacks(
        &mut self,
        target: &AuraTarget,
        name: &str,
        stacks: i64,
        dur: Option<&Value>,
        now_ms: i64,
    ) {
        let stacks = stacks.max(1);
        let dur_sec = dur
            .and_then(|v| val_f64(Some(v)))
            .filter(|&d| d.is_finite() && d > 0.0);
        let name_key = name.to_lowercase();
        let hud_map = match target {
            AuraTarget::Player(k) => self.player_hud_auras.get_mut(k),
            AuraTarget::Monster(id) => self.mon_hud_auras.get_mut(id),
        };
        let mut refreshed_timed = false;
        if let Some(existing) = hud_map.and_then(|m| m.get_mut(&name_key)) {
            existing.stacks = stacks;
            if let Some(dur_sec) = dur_sec
                && existing.end_ms > 0
            {
                existing.end_ms = now_ms.saturating_add((dur_sec * 1000.0) as i64);
                if existing.dur < dur_sec {
                    existing.dur = dur_sec;
                }
                refreshed_timed = true;
            }
        }
        let raw_list = match target {
            AuraTarget::Player(k) => self.player_auras.get_mut(k),
            AuraTarget::Monster(id) => self.mon_auras.get_mut(id),
        };
        if let Some(raw) = raw_list.and_then(|list| {
            list.iter_mut()
                .find(|a| val_str(a.get("nam")).eq_ignore_ascii_case(name))
        }) && let Some(obj) = raw.as_object_mut()
        {
            obj.insert("stk".into(), json!(stacks));
            if refreshed_timed && let Some(dur_sec) = dur_sec {
                obj.insert("ts".into(), json!(now_ms));
                obj.insert("dur".into(), json!(dur_sec));
            }
        }
    }

    /// `World.hudAuraSeed`: the auras that were already on a player or monster you come to see
    /// (`au`: `[name, icon, seconds left, stacks, persist, duration]`). AQW puts them only in the
    /// HUD's (`GetAuraSnapshots`), never in `leaf.auras`.
    fn seed_hud_auras(&mut self, au: &Value, now_ms: i64) -> BTreeMap<String, HudAura> {
        let mut hud = BTreeMap::new();
        for aura in au.as_array().into_iter().flatten() {
            let Some(aura) = aura.as_array().filter(|a| a.len() >= 5) else {
                continue;
            };
            let name = val_str(aura.first()).to_owned();
            if name.is_empty() {
                continue;
            }
            let left = val_f64(aura.get(2)).filter(|&s| s > 0.0).unwrap_or(0.0);
            let total = val_f64(aura.get(5)).unwrap_or(0.0);
            hud.insert(
                name.to_lowercase(),
                HudAura {
                    name,
                    stacks: val_i64(aura.get(3)).max(1),
                    dur: if left > 0.0 { left.max(total) } else { 0.0 },
                    end_ms: if left > 0.0 {
                        now_ms.saturating_add((left * 1000.0) as i64)
                    } else {
                        0
                    },
                    persist: is_truthy_flag(aura.get(4)),
                    icon: val_str(aura.get(1)).to_owned(),
                    desc: String::new(),
                    seq: self.next_aura_seq,
                },
            );
            self.next_aura_seq += 1;
        }
        hud
    }

    fn upsert_aura(&mut self, target: &AuraTarget, aura: &Value, now_ms: i64) {
        let name = val_str(aura.get("nam")).to_owned();
        let name_key = name.to_lowercase();
        let dur_sec = val_f64(aura.get("dur")).filter(|d| *d > 0.0).unwrap_or(0.0);
        let add_val = val_f64(aura.get("val")).unwrap_or(1.0);
        let mut stored = aura.clone();
        if let Some(obj) = stored.as_object_mut() {
            obj.insert("ts".into(), json!(now_ms));
            obj.insert("dur".into(), json!(dur_sec));
            obj.insert("val".into(), json!(add_val));
        }

        let raw_list = match target {
            AuraTarget::Player(k) => self.player_auras.entry(k.clone()).or_default(),
            AuraTarget::Monster(id) => self.mon_auras.entry(*id).or_default(),
        };
        if let Some(existing) = raw_list
            .iter_mut()
            .find(|a| val_str(a.get("nam")).eq_ignore_ascii_case(&name))
        {
            *existing = stored;
        } else {
            raw_list.push(stored);
        }

        // Update AQW 5.0 `hudAuras` stack model (keyed by lowercase name). In
        // `Game4000r10.swf` (`World/hudAuraSync`), `++` is only the `forceShow` flag and both
        // `aura+` and `aura++` set `entry.n = (aura.stk != null) ? int(aura.stk) : 1`.
        let seq = self.next_aura_seq;
        self.next_aura_seq += 1;
        let end_ms = if dur_sec > 0.0 {
            now_ms.saturating_add((dur_sec * 1000.0) as i64)
        } else {
            0
        };
        let stacks = opt_i64(aura.get("stk")).filter(|&s| s > 0).unwrap_or(1);
        let persist = is_truthy_flag(aura.get("persist"));
        let icon = val_str(aura.get("icon")).to_owned();
        let desc = val_str(aura.get("desc")).to_owned();
        let hud_map = match target {
            AuraTarget::Player(k) => self.player_hud_auras.entry(k.clone()).or_default(),
            AuraTarget::Monster(id) => self.mon_hud_auras.entry(*id).or_default(),
        };
        if let Some(existing) = hud_map.get_mut(&name_key) {
            existing.dur = dur_sec;
            existing.end_ms = end_ms;
            existing.persist = persist;
            existing.stacks = stacks;
        } else {
            hud_map.insert(
                name_key,
                HudAura {
                    name,
                    stacks,
                    dur: dur_sec,
                    end_ms,
                    persist,
                    icon,
                    desc,
                    seq,
                },
            );
        }
    }

    fn remove_aura(&mut self, target: &AuraTarget, name: &str) {
        match target {
            AuraTarget::Player(k) => {
                if let Some(list) = self.player_auras.get_mut(k) {
                    list.retain(|a| !val_str(a.get("nam")).eq_ignore_ascii_case(name));
                }
                if let Some(hud) = self.player_hud_auras.get_mut(k) {
                    hud.retain(|k, _| !k.eq_ignore_ascii_case(name));
                }
            }
            AuraTarget::Monster(id) => {
                if let Some(list) = self.mon_auras.get_mut(id) {
                    list.retain(|a| !val_str(a.get("nam")).eq_ignore_ascii_case(name));
                }
                if let Some(hud) = self.mon_hud_auras.get_mut(id) {
                    hud.retain(|k, _| !k.eq_ignore_ascii_case(name));
                }
            }
        }
    }

    fn apply_mon_leaf_update(&mut self, mon_map_id: i64, patch: &Map<String, Value>) {
        let entry = self
            .mon_tree
            .entry(mon_map_id)
            .or_insert_with(|| json!({ "MonMapID": mon_map_id }));
        let mut dead = false;
        if let Some(obj) = entry.as_object_mut() {
            for (k, v) in patch {
                if v.is_null() {
                    continue;
                }
                if matches!(k.as_str(), "intHP" | "intState") {
                    if let Some(n) = opt_i64(Some(v)) {
                        obj.insert(k.clone(), json!(n));
                    }
                    continue;
                }
                obj.insert(k.clone(), v.clone());
            }
            if opt_i64(obj.get("intHP")).is_some_and(|hp| hp <= 0)
                || opt_i64(obj.get("intState")) == Some(0)
            {
                dead = true;
            }
        }
        if dead && self.target_mon_map_id == Some(mon_map_id) {
            self.target_mon_map_id = None;
            self.auto_attacking = false;
        }
        if dead || opt_i64(patch.get("intState")).is_some_and(|s| s != 2) {
            self.mon_auras.remove(&mon_map_id);
            self.mon_hud_auras.remove(&mon_map_id);
        }
    }

    fn apply_item_grants(&mut self, data: &Value) {
        let Some(items) = data.get("items").and_then(Value::as_object) else {
            return;
        };
        for (key, item) in items {
            if val_i64(item.get("ItemID")) > 0 {
                self.apply_single_item_grant(item);
            } else if let Ok(key_id) = key.parse::<i64>()
                && key_id > 0
                && let Some(obj) = item.as_object()
            {
                let mut patched = obj.clone();
                patched.insert("ItemID".into(), json!(key_id));
                self.apply_single_item_grant(&Value::Object(patched));
            }
        }
    }

    /// Applies a client-side item grant (used by `world.myAvatar.addItem`).
    pub fn add_item(&mut self, item: &Value) {
        if item.is_object() {
            self.apply_single_item_grant(item);
        }
    }

    fn apply_single_item_grant(&mut self, item: &Value) {
        let item_id = val_i64(item.get("ItemID"));
        if item_id <= 0 {
            return;
        }
        let is_temp = val_i64(item.get("bTemp")) == 1
            || self
                .temp_items
                .iter()
                .any(|x| val_i64(x.get("ItemID")) == item_id);
        let is_bank = !is_temp && val_i64(item.get("bBank")) == 1;
        let is_house = !is_temp && !is_bank && inv_cat::is_house(item);
        let target_vec = if is_temp {
            self.rev_temp += 1;
            &mut self.temp_items
        } else if is_bank {
            self.rev_bank += 1;
            &mut self.bank_items
        } else if is_house {
            self.rev_house += 1;
            &mut self.house_items
        } else {
            self.rev_items += 1;
            &mut self.items
        };
        let grant = val_i64(item.get("iQty"));
        let now_qty = item.get("iQtyNow").map(|v| val_i64(Some(v)));
        let cap = val_i64(item.get("iStk"));
        if let Some(existing) = target_vec
            .iter_mut()
            .find(|x| val_i64(x.get("ItemID")) == item_id)
            && let Some(obj) = existing.as_object_mut()
        {
            let held = val_i64(obj.get("iQty"));
            // Non-temp `addItems` carries the server's authoritative `iQtyNow`; two drops in
            // the same server tick can both report the same `iQtyNow` (e.g. 9) when only one
            // persisted, so overriding it with `held + grant` desyncs inventory and triggers
            // `Missing Turn In Item` loops. Keep the lagging-`iQtyNow` heuristic for temp items.
            let next = if is_temp {
                inv_cat::stack_after_grant(held, grant, now_qty, cap)
            } else {
                now_qty.unwrap_or_else(|| held.saturating_add(grant))
            };
            obj.insert("iQty".into(), json!(next));
        } else {
            let mut inserted = item.clone();
            if let Some(obj) = inserted.as_object_mut()
                && let Some(q) = now_qty
            {
                obj.insert("iQty".into(), json!(q));
            }
            sync_item_ienh(&mut inserted);
            let new_bank_non_ac = is_bank && !inv_cat::is_ac(&inserted);
            target_vec.push(inserted);
            if new_bank_non_ac {
                self.bank_count = self.bank_count.saturating_add(1);
            }
        }
        self.refresh_quest_statuses();
    }

    /// Seeds `iCP` / `iRank` / `iCurCP` / `iCPToRank` (and `strClassName` if empty) from the
    /// equipped Class item when `iCP == 0` on `loadInventoryBig` / `initInventory`, matching
    /// `Game*.swf` before `updateClass` arrives.
    fn seed_initial_class_points(&mut self) {
        if val_i64(self.my_obj_data.get("iCP")) != 0 {
            return;
        }
        let Some((class_name, cp)) = self.items.iter().find_map(|it| {
            (inv_cat::is_class(it) && is_truthy_flag(it.get("bEquip")))
                .then(|| (val_str(it.get("sName")).to_owned(), val_i64(it.get("iQty"))))
        }) else {
            return;
        };
        if val_str(self.my_obj_data.get("strClassName")).is_empty() && !class_name.is_empty() {
            self.my_obj_data
                .insert("strClassName".into(), Value::String(class_name));
        }
        if cp > 0 || !self.my_obj_data.contains_key("iRank") {
            self.set_class_points(cp.max(0));
        }
    }

    fn set_class_points(&mut self, cp: i64) {
        let thresholds = inv_cat::rank_thresholds();
        let max_cp = thresholds[thresholds.len() - 1];
        let clamped = cp.clamp(0, max_cp);
        let rank = inv_cat::rank_from_points(clamped);
        let idx = (rank.clamp(1, 10) - 1) as usize;
        let cur_cp = clamped - thresholds[idx];
        let cp_to_rank = if rank < 10 {
            thresholds[idx + 1] - thresholds[idx]
        } else {
            0
        };
        self.my_obj_data.insert("iCP".into(), json!(clamped));
        self.my_obj_data.insert("iRank".into(), json!(rank));
        self.my_obj_data.insert("iCurCP".into(), json!(cur_cp));
        self.my_obj_data
            .insert("iCPToRank".into(), json!(cp_to_rank));

        // Keep the active Class inventory item's `iQty` synchronized with cumulative CP so
        // scripts checking non-equipped class ranks via inventory items see earned rank-ups.
        // Match `strClassName` first because AQW sends `updateClass` ~180 ms BEFORE `equipItem`,
        // while `bEquip == 1` still points at the previously equipped class.
        let class_name = val_str(self.my_obj_data.get("strClassName"));
        let by_name = (!class_name.is_empty()).then(|| {
            self.items.iter_mut().find(|it| {
                inv_cat::is_class(it) && val_str(it.get("sName")).eq_ignore_ascii_case(class_name)
            })
        });
        let target = match by_name.flatten() {
            Some(item) => Some(item),
            None => self
                .items
                .iter_mut()
                .find(|it| inv_cat::is_class(it) && val_i64(it.get("bEquip")) == 1),
        };
        if let Some(obj) = target.and_then(Value::as_object_mut) {
            obj.insert("iQty".into(), json!(clamped));
        }
    }

    /// The loaded shop's entry for `item_id`; with several, the one with `shop_item_id`.
    fn shop_entry(&self, item_id: i64, shop_item_id: Option<i64>) -> Option<&Value> {
        self.shop_info
            .as_ref()?
            .get("items")?
            .as_array()?
            .iter()
            .find(|it| {
                item_id > 0
                    && val_i64(it.get("ItemID")) == item_id
                    && shop_item_id.is_none_or(|id| val_i64(it.get("ShopItemID")) == id)
            })
    }

    fn apply_turnin_deductions(&mut self, csv: &str) {
        // Format: "ItemID:qty,ItemID:qty"
        let pairs: Vec<(i64, i64)> = csv
            .split(',')
            .filter_map(|pair| {
                let (id_s, qty_s) = pair.split_once(':')?;
                Some((
                    id_s.trim().parse::<i64>().ok()?,
                    qty_s.trim().parse::<i64>().ok()?,
                ))
            })
            .collect();
        self.apply_turnin_pairs(pairs);
    }

    fn apply_turnin_pairs(&mut self, pairs: impl IntoIterator<Item = (i64, i64)>) {
        let mut items_changed = false;
        let mut temp_changed = false;
        for (id, used) in pairs {
            if used <= 0 {
                continue;
            }
            for (bag, changed) in [
                (&mut self.items, &mut items_changed),
                (&mut self.temp_items, &mut temp_changed),
            ] {
                if let Some(pos) = bag.iter().position(|x| val_i64(x.get("ItemID")) == id) {
                    let left = val_i64(bag[pos].get("iQty")).saturating_sub(used);
                    if left <= 0 && id != inv_cat::KEPT_AT_ZERO {
                        bag.remove(pos);
                        *changed = true;
                    } else if let Some(obj) = bag[pos].as_object_mut() {
                        obj.insert("iQty".into(), json!(left.max(0)));
                        *changed = true;
                    }
                }
            }
        }
        if items_changed {
            self.rev_items += 1;
        }
        if temp_changed {
            self.rev_temp += 1;
        }
    }

    fn username_for_uid(&self, uid: i64) -> Option<String> {
        if uid <= 0 {
            return None;
        }
        if uid == self.uid && !self.username.is_empty() {
            return Some(self.me_key());
        }
        if let Some(av) = self.avatars.get(&uid) {
            let name = val_str(av.get("strUsername"));
            if !name.is_empty() {
                return Some(name.to_lowercase());
            }
        }
        for (key, leaf) in &self.uo_tree {
            if val_i64(leaf.get("entID")) == uid {
                return Some(key.clone());
            }
        }
        None
    }

    /// Puts you in `cell` as `World.moveToCell` does: it lets go of your target every time, also
    /// for the cell you are in.
    fn enter_cell(&mut self, cell: &str, pad: &str) {
        self.str_frame = cell.to_owned();
        self.str_pad = pad.to_owned();
        self.update_my_leaf_cell();
        self.clear_target();
    }

    /// `World.setTarget(null)`.
    pub fn clear_target(&mut self) {
        self.target_mon_map_id = None;
        self.target_player_uid = None;
        self.auto_attacking = false;
    }

    /// Lets go of a targeted player who went to another cell.
    fn drop_target_in_another_cell(&mut self) {
        let Some(uid) = self.target_player_uid.filter(|&uid| uid != self.uid) else {
            return;
        };
        let elsewhere = self
            .username_for_uid(uid)
            .and_then(|name| self.uo_tree.get(&name))
            .and_then(|leaf| leaf.get("strFrame"))
            .and_then(Value::as_str)
            .is_some_and(|cell| !cell.eq_ignore_ascii_case(&self.str_frame));
        if elsewhere {
            self.clear_target();
        }
    }

    fn reset_spawn_point(&mut self) {
        self.spawn_point = ("Enter".into(), "Spawn".into());
    }

    fn leave_party(&mut self) {
        self.party_members.clear();
        self.party_owner.clear();
        self.party_id = -1;
    }

    fn set_party_owner(&mut self, data: &Value) {
        if let Some(owner) = data.get("owner").and_then(Value::as_str) {
            self.party_owner = owner.to_owned();
        }
    }

    fn update_my_leaf_cell(&mut self) {
        let key = self.me_key();
        if key.is_empty() {
            return;
        }
        let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("strFrame".into(), Value::String(self.str_frame.clone()));
            obj.insert("strPad".into(), Value::String(self.str_pad.clone()));
        }
    }

    // ---- Combat, Skills, Auras, Quests helpers (used by bridge.rs) ----

    /// Whether `World.lock[key]` is currently on cooldown at `now_ms`.
    #[must_use]
    pub fn is_action_locked(&self, key: &str, now_ms: i64) -> bool {
        self.locks.get(key).is_some_and(|lock| {
            lock.ts > 0 && lock.cd > 0 && now_ms >= lock.ts && now_ms - lock.ts < lock.cd
        })
    }

    /// Whether the player's own avatar is currently in combat (`intState == 2`).
    #[must_use]
    pub fn is_in_combat(&self) -> bool {
        self.uo_tree
            .get(&self.me_key())
            .is_some_and(|leaf| val_i64(leaf.get("intState")) == 2)
    }

    /// Validates and builds a `%xt%zm%cmd%<room>%goto%<target>%` packet, enforcing AQW's
    /// client-side `World.goto` guards: connected, non-empty non-self target, not loading a map,
    /// not in combat (`intState != 2`), and off the `World.lock["tfer"]` (3000 ms) cooldown.
    pub fn prepare_goto(&mut self, target: &str, now_ms: i64) -> Option<String> {
        let target = target.trim();
        if !self.connected
            || target.is_empty()
            || target.eq_ignore_ascii_case(&self.username)
            || self.map_load_in_progress
            || self.is_in_combat()
            || self.is_action_locked("tfer", now_ms)
        {
            return None;
        }
        let pkt = wire::xt("cmd", &["goto", target], self.cur_room);
        self.on_outgoing(&pkt, now_ms);
        Some(pkt)
    }

    /// Effective haste cooldown multiplier (`1.0 - clamp($tha, -1.0, 0.5)`, matching `Combat.as`).
    /// `$tha` from `stu` already includes active haste auras.
    pub fn haste_multiplier(&self) -> f64 {
        1.0 - self.base_haste.clamp(-1.0, 0.5)
    }

    /// Whether skill `slot` (0..=5) can be used right now: requires a live target, not stunned,
    /// unlocked, enough mana, and off the haste-scaled GCD & per-skill cooldown (matching
    /// `Combat.as` `canUseSkill`, which doesn't look at a potion's lock).
    pub fn can_use_skill(&self, slot: usize, now_ms: i64) -> bool {
        if !self.has_live_target() {
            return false;
        }
        self.skill_usable(slot, now_ms)
    }

    fn skill_usable(&self, slot: usize, now_ms: i64) -> bool {
        let Some(skill) = self.active_skills.get(slot).filter(|v| !v.is_null()) else {
            return false;
        };
        if self.is_player_stunned(now_ms) || (slot == 5 && self.is_potion_locked(now_ms)) {
            return false;
        }
        // Turu: the game keeps what a player casts while the connection is down and sends it all
        // with the resume. A script casts many times a second, for up to two minutes.
        if self.link.is_down() {
            return false;
        }
        if skill.get("isOK").and_then(Value::as_bool) == Some(false)
            || skill.get("lock").and_then(Value::as_bool) == Some(true)
            || skill.get("skillLock").and_then(Value::as_bool) == Some(true)
        {
            return false;
        }
        if !self.has_mana_for(skill) {
            return false;
        }
        self.skill_time_ready(skill, now_ms)
    }

    fn has_mana_for(&self, skill: &Value) -> bool {
        let base_mp = val_i64(skill.get("mp"));
        if base_mp <= 0 {
            return true;
        }
        let Some(cur_mp) = self
            .uo_tree
            .get(&self.me_key())
            .and_then(|l| l.get("intMP"))
            .map(|v| val_i64(Some(v)))
        else {
            return true;
        };
        let eff_mp = ((base_mp as f64) * self.mana_cost_multiplier).round() as i64;
        cur_mp >= eff_mp
    }

    /// Whether an active stun/petrify/paralyze/disable aura (`cat`, as `World.auraCatOf` reads it) is currently locking the player's skills (e.g. Ultra Speaker's `Stasis`).
    fn is_player_stunned(&self, now_ms: i64) -> bool {
        let Some(auras) = self.player_auras.get(&self.me_key()) else {
            return false;
        };
        auras.iter().any(|a| {
            let mut cat = val_str(a.get("cat")).to_lowercase();
            cat.retain(|c| !c.is_whitespace());
            if !matches!(
                cat.as_str(),
                "stun" | "stone" | "paralyze" | "disable" | "disabled" | "freeze"
            ) {
                return false;
            }
            let dur = a.get("dur").and_then(Value::as_f64).unwrap_or(0.0);
            let ts = val_i64(a.get("ts"));
            dur <= 0.0 || ts <= 0 || ts.saturating_add((dur * 1000.0) as i64) > now_ms
        })
    }

    fn is_auto_skill(skill: &Value) -> bool {
        val_str(skill.get("ref")) == "aa"
            || skill.get("auto").and_then(Value::as_bool) == Some(true)
    }

    /// The global cooldown between two non-auto skills, scaled by haste: 1500 ms at none, 750 ms at
    /// the 50% cap, 3000 ms at -100%. AQW's client sets `world.GCD = Math.round(haste multiplier * world.GCDO)` on
    /// every `stu`, so `Combat.as` compares against an already scaled `world.GCD`.
    #[must_use]
    pub fn effective_gcd_ms(&self) -> i64 {
        ((self.gcd_ms as f64) * self.haste_multiplier()).round() as i64
    }

    /// Whether `cd_ms` from `ts` is still running at `now_ms`. A `ts` of 0 (never stamped) or one
    /// in the future (the wall clock went back) doesn't count.
    fn is_cooling_down(ts: i64, cd_ms: i64, now_ms: i64) -> bool {
        ts > 0 && now_ms >= ts && now_ms - ts < cd_ms
    }

    fn skill_time_ready(&self, skill: &Value, now_ms: i64) -> bool {
        let is_auto = Self::is_auto_skill(skill);
        if !is_auto {
            let gcd = self.effective_gcd_ms();
            if Self::is_cooling_down(self.gcd_ts, gcd, now_ms)
                || Self::is_cooling_down(self.slow_down_ts, gcd.max(self.gcd_ms), now_ms)
            {
                return false;
            }
        }
        !self.skill_cooling_down(skill, now_ms)
    }

    /// The skill's own cooldown before haste: `OldCD` is that of the potion last used, while the
    /// slot already holds the next one.
    fn base_cooldown(skill: &Value) -> i64 {
        val_i64(skill.get("OldCD").or_else(|| skill.get("cd")))
    }

    fn skill_cooling_down(&self, skill: &Value, now_ms: i64) -> bool {
        let cd = ((Self::base_cooldown(skill) as f64) * self.haste_multiplier()).round() as i64;
        Self::is_cooling_down(val_i64(skill.get("ts")), cd, now_ms)
    }

    /// Undoes the last cast in `skill`, whose cast before it was at `prev_ts`. After another potion
    /// was equipped (`OldCD`) the slot is ready: neither cast was of this one.
    fn refund_cooldown(skill: &mut Map<String, Value>, prev_ts: i64) {
        let swapped = skill.remove("OldCD").is_some();
        skill.insert("ts".into(), json!(if swapped { 0 } else { prev_ts }));
    }

    /// Holds the potion slot back until the server says what the potion just equipped does, or for
    /// [`POTION_LOCK_MS`]: until then its target and cooldown are guesses.
    pub fn lock_potion(&mut self, now_ms: i64) {
        self.potion_locked_at = Some(now_ms);
    }

    /// `world.lockdownPots`: as in AQW, five seconds without an answer end it at the next cast.
    pub fn potion_locked(&self) -> bool {
        self.potion_locked_at.is_some()
    }

    fn is_potion_locked(&self, now_ms: i64) -> bool {
        // An answer that a lost connection held up may still come.
        self.potion_locked_at.is_some_and(|at| {
            (0..=POTION_LOCK_MS).contains(&now_ms.saturating_sub(at))
                || self.link.is_unsettled(now_ms)
        })
    }

    /// When the potion slot was last used and that potion's cooldown, while it still runs:
    /// equipping a potion doesn't end it.
    pub fn potion_cooldown(&self, now_ms: i64) -> Option<(i64, i64)> {
        let potion = self.active_skills.get(5)?;
        self.skill_cooling_down(potion, now_ms)
            .then(|| (val_i64(potion.get("ts")), Self::base_cooldown(potion)))
    }

    /// How many targets `skill` hits (`World.getRealTgtMax`): `tgtMax`, 1 without one, or
    /// `toggleAoeLimit` while you have the `toggleAoe` aura.
    fn max_targets(&self, skill: &Value, now_ms: i64) -> usize {
        let toggle = val_str(skill.get("toggleAoe"));
        let toggled = !toggle.is_empty()
            && self.player_auras.get(&self.me_key()).is_some_and(|auras| {
                auras
                    .iter()
                    .any(|a| val_str(a.get("nam")) == toggle && is_aura_live(a, now_ms))
            });
        toggled
            .then(|| opt_i64(skill.get("toggleAoeLimit")))
            .flatten()
            .or_else(|| opt_i64(skill.get("tgtMax")))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0)
            .unwrap_or(1)
    }

    /// Attempts to cast skill `slot`, returning the `%xt%zm%gar%...%` packet if ready.
    ///
    /// Unlike [`Self::can_use_skill`], self (`tgt == "s"`) and friendly (`tgt == "f"`) skills may
    /// be cast directly without a live target (matching `Combat.as` `useSkill` / `attackWithoutTarget`).
    pub fn use_skill(&mut self, slot: usize, now_ms: i64) -> Option<String> {
        if slot == 5 && !self.is_potion_locked(now_ms) {
            self.potion_locked_at = None;
        }
        if !self.skill_usable(slot, now_ms) {
            return None;
        }
        let tgt = val_str(self.active_skills[slot].get("tgt"));
        if !matches!(tgt, "s" | "f") && !self.has_live_target() {
            return None;
        }
        let skill_ref = val_str(self.active_skills[slot].get("ref")).to_owned();
        if skill_ref.is_empty() {
            return None;
        }
        // The one aimed at first, then the lowest HP (`World.testAction`).
        let max_targets = self.max_targets(&self.active_skills[slot], now_ms);
        let spec = match tgt {
            "s" => format!("{skill_ref}>p:{}", self.uid),
            "f" => {
                let me = self.me_key();
                let allies: Vec<(i64, i64)> = self
                    .uo_tree
                    .iter()
                    .filter_map(|(name, leaf)| {
                        let (uid, here) = if *name == me {
                            (self.uid, true)
                        } else {
                            let cell = val_str(leaf.get("strFrame"));
                            let here = cell.eq_ignore_ascii_case(&self.str_frame);
                            (val_i64(leaf.get("entID")), here)
                        };
                        let alive = opt_i64(leaf.get("intState")) != Some(0);
                        let hp = opt_i64(leaf.get("intHP")).unwrap_or(i64::MAX);
                        (uid > 0 && here && alive).then_some((hp, uid))
                    })
                    .collect();
                let aimed = self
                    .target_player_uid
                    .filter(|uid| allies.iter().any(|(_, ally)| ally == uid))
                    .or_else(|| (self.uid > 0).then_some(self.uid))?;
                aim_first(aimed, allies, max_targets)
                    .into_iter()
                    .map(|uid| format!("{skill_ref}>p:{uid}"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            _ => {
                if let Some(aimed) = self.target_mon_map_id {
                    let mut others: Vec<(i64, i64)> = Vec::new();
                    if max_targets > 1 {
                        for m in &self.monsters {
                            let id = val_i64(m.get("MonMapID"));
                            if id <= 0
                                || id == aimed
                                || !val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame)
                            {
                                continue;
                            }
                            let leaf = self.mon_tree.get(&id);
                            let hp = leaf.map_or(i64::MAX, |leaf| val_i64(leaf.get("intHP")));
                            let state = leaf.and_then(|leaf| opt_i64(leaf.get("intState")));
                            if hp > 0 && state != Some(0) {
                                others.push((hp, id));
                            }
                        }
                    }
                    aim_first(aimed, others, max_targets)
                        .into_iter()
                        .map(|id| format!("{skill_ref}>m:{id}"))
                        .collect::<Vec<_>>()
                        .join(",")
                } else {
                    let uid = self.target_player_uid?;
                    format!("{skill_ref}>p:{uid}")
                }
            }
        };
        if slot <= 4 && !matches!(tgt, "s" | "f") {
            self.auto_attacking = true;
        }
        self.action_id = if self.action_id >= 250 {
            1
        } else {
            self.action_id + 1
        };
        let is_auto = Self::is_auto_skill(&self.active_skills[slot]);
        // With an `OldCD`, `ts` is the last potion's: this one has no earlier cast.
        let prev_ts = if self.active_skills[slot].get("OldCD").is_some() {
            0
        } else {
            val_i64(self.active_skills[slot].get("ts"))
        };
        if let Some(obj) = self.active_skills[slot].as_object_mut() {
            obj.insert("ts".into(), json!(now_ms));
            obj.insert("actID".into(), json!(self.action_id));
            obj.remove("OldCD");
        }
        if slot < 6 {
            for tracked in &mut self.skill_act_ids {
                if *tracked == Some(self.action_id) {
                    *tracked = None;
                }
            }
            self.skill_act_ids[slot] = Some(self.action_id);
            self.skill_prev_ts[slot] = prev_ts;
        }
        if !is_auto {
            self.gcd_ts = now_ms;
            self.last_skill_slot = Some(slot);
            self.last_skill_prev_ts = Some(prev_ts);
        }
        let act_s = self.action_id.to_string();
        if skill_ref == "i1" {
            let s_arg1 = val_str(self.active_skills[slot].get("sArg1")).to_owned();
            if !s_arg1.is_empty() {
                return Some(wire::xt(
                    "gar",
                    &[act_s.as_str(), spec.as_str(), s_arg1.as_str(), "wvz"],
                    1,
                ));
            }
        }
        Some(wire::xt("gar", &[act_s.as_str(), spec.as_str(), "wvz"], 1))
    }

    /// Clears pending `actID` / previous-`ts` / `last_skill_slot` tracking for `slot` when
    /// that slot's skill object is replaced (`sAct`, `seia`, or `world.equipUseableItem`).
    pub fn clear_skill_tracking(&mut self, slot: usize) {
        if slot < 6 {
            self.skill_act_ids[slot] = None;
            self.skill_prev_ts[slot] = 0;
        }
        if self.last_skill_slot == Some(slot) {
            self.last_skill_slot = None;
            self.last_skill_prev_ts = None;
        }
    }

    /// Handles a server `"Please slow down"` rate-limit warning at `now_ms`.
    ///
    /// Refunds the most recent non-auto skill's per-skill cooldown so a rejected long-cooldown
    /// skill isn't locked out, while stamping `slow_down_ts` and any auto-attack's `ts` with
    /// `now_ms` so the client backs off for a full cooldown instead of immediately re-spamming
    /// the server and triggering a `logoutWarning` spam kick. Stamping `slow_down_ts` even when no
    /// recent skill was recorded is intentional: AQW's slow-down bucket is shared across actions,
    /// so casting into a fresh non-skill slow-down warning can still trigger a spam kick.
    // Turu: at least 1500 ms whatever the haste, so it also covers a haste aura that has just run out,
    // when the server already wants a longer gap than our last `stu` says.
    pub fn refund_last_skill(&mut self, now_ms: i64) {
        self.slow_down_ts = now_ms;
        if let (Some(slot), Some(prev_ts)) =
            (self.last_skill_slot.take(), self.last_skill_prev_ts.take())
            && let Some(skill) = self.active_skills.get_mut(slot)
            && !Self::is_auto_skill(skill)
            && let Some(obj) = skill.as_object_mut()
        {
            Self::refund_cooldown(obj, prev_ts);
            if slot < 6 {
                self.skill_act_ids[slot] = None;
            }
        }
        for skill in &mut self.active_skills {
            if Self::is_auto_skill(skill)
                && let Some(obj) = skill.as_object_mut()
            {
                obj.insert("ts".into(), json!(now_ms));
            }
        }
    }

    pub fn has_live_target(&self) -> bool {
        if let Some(mid) = self.target_mon_map_id {
            return self
                .mon_tree
                .get(&mid)
                .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        }
        if let Some(uid) = self.target_player_uid {
            return self
                .username_for_uid(uid)
                .and_then(|k| self.uo_tree.get(&k))
                .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        }
        false
    }

    pub fn monster_json(&self, mon: &Value) -> Value {
        let mut out = mon.as_object().cloned().unwrap_or_default();
        let mid = val_i64(out.get("MonMapID"));
        if let Some(leaf) = self.mon_tree.get(&mid).and_then(Value::as_object) {
            for field in ["intHP", "intHPMax", "intState"] {
                if let Some(v) = leaf.get(field) {
                    out.insert(field.into(), v.clone());
                }
            }
        }
        Value::Object(out)
    }

    /// Returns whether either `AggroMonsters` or `AggroAllMonsters` is currently enabled.
    #[must_use]
    pub fn is_aggro_enabled(&self) -> bool {
        self.enabled_mods.contains("AggroAllMonsters")
            || self.enabled_mods.contains("AggroMonsters")
    }

    /// Dynamically evaluates live `aggroMon` targets `(cur_room, mon_map_ids)` for the 250 ms
    /// aggro tick (matching `Options.as::onAggro` / `aggroAll` / `playing`).
    ///
    /// Returns `None` when aggro is disabled, disconnected, loading a map, dead (`intState <= 0`),
    /// or no matching monsters exist.
    #[must_use]
    pub fn live_aggro_targets(&self) -> Option<(i64, Vec<i64>)> {
        match self.poll_aggro() {
            crate::socket::AggroPoll::Targets { room, mon_map_ids } => Some((room, mon_map_ids)),
            crate::socket::AggroPoll::Disabled | crate::socket::AggroPoll::Idle => None,
        }
    }

    /// Evaluates the 250 ms aggro tick state, distinguishing `Disabled` (mods off, stop polling)
    /// from `Idle` (mods on, temporarily suppressed by death/map load/empty cell) and `Targets`.
    #[must_use]
    pub fn poll_aggro(&self) -> crate::socket::AggroPoll {
        let aggro_all = self.enabled_mods.contains("AggroAllMonsters");
        let aggro_cell = self.enabled_mods.contains("AggroMonsters");
        if !aggro_all && !aggro_cell {
            return crate::socket::AggroPoll::Disabled;
        }
        if !self.connected || self.map_load_in_progress || self.cur_room <= 0 {
            return crate::socket::AggroPoll::Idle;
        }
        let alive = self
            .uo_tree
            .get(&self.me_key())
            .is_some_and(|leaf| val_i64(leaf.get("intState")) > 0);
        if !alive {
            return crate::socket::AggroPoll::Idle;
        }

        let mut ids = Vec::new();
        for mon in &self.monsters {
            if ids.len() >= MAX_AGGRO_TARGETS {
                break;
            }
            if !aggro_all && !val_str(mon.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) {
                continue;
            }
            let id = val_i64(mon.get("MonMapID"));
            if id > 0 && !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            crate::socket::AggroPoll::Idle
        } else {
            crate::socket::AggroPoll::Targets {
                room: self.cur_room,
                mon_map_ids: ids,
            }
        }
    }

    pub fn available_monsters(&self) -> Vec<Value> {
        self.monsters
            .iter()
            .filter(|m| val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame))
            .map(|m| self.monster_json(m))
            .collect()
    }

    pub fn all_monsters(&self) -> Vec<Value> {
        self.monsters.iter().map(|m| self.monster_json(m)).collect()
    }

    pub fn target_monster(&mut self) -> Value {
        let Some(mid) = self.target_mon_map_id else {
            return json!({});
        };
        let alive = self
            .mon_tree
            .get(&mid)
            .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        if !alive {
            self.target_mon_map_id = None;
            return json!({});
        }
        self.monsters
            .iter()
            .find(|m| val_i64(m.get("MonMapID")) == mid)
            .map(|m| self.monster_json(m))
            .unwrap_or_else(|| json!({}))
    }

    /// Periodic client auto-attack tick (`aa`, slot 0) while `auto_attacking` and targeting a
    /// live enemy, matching AQW's client-side auto-attack timer.
    pub fn tick_auto_attack(&mut self, now_ms: i64) -> Option<String> {
        if !self.connected || !self.auto_attacking {
            return None;
        }
        let alive = self
            .uo_tree
            .get(&self.me_key())
            .is_none_or(|l| val_i64(l.get("intHP")) > 0 && val_i64(l.get("intState")) != 0);
        if !alive || !self.has_live_target() {
            self.auto_attacking = false;
            return None;
        }
        self.use_skill(0, now_ms)
    }

    /// Selects best matching monster in current cell: alive first, lowest HP, lowest `MonMapID`.
    pub fn attack_monster<F: Fn(&Value) -> bool>(&mut self, matcher: F) -> bool {
        let best = self
            .monsters
            .iter()
            .filter(|m| {
                val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) && matcher(m)
            })
            .map(|m| {
                let mid = val_i64(m.get("MonMapID"));
                let hp = self
                    .mon_tree
                    .get(&mid)
                    .map_or(0, |l| val_i64(l.get("intHP")));
                (hp > 0, hp, mid)
            })
            .min_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let Some((alive, _hp, mid)) = best else {
            return false;
        };
        self.target_mon_map_id = Some(mid);
        self.target_player_uid = None;
        self.auto_attacking = alive;
        true
    }

    pub fn attack_player(&mut self, name: &str) -> bool {
        let key = name.to_lowercase();
        let Some(leaf) = self.uo_tree.get(&key) else {
            return false;
        };
        if !val_str(leaf.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) {
            return false;
        }
        let uid = val_i64(leaf.get("entID"));
        if uid <= 0 {
            return false;
        }
        self.target_player_uid = Some(uid);
        self.target_mon_map_id = None;
        self.auto_attacking = true;
        true
    }

    /// `Combat.as` `snapshot(false)` (read-only).
    #[must_use]
    pub fn snapshot(&self) -> Value {
        self.snapshot_inner(Value::Null)
    }

    /// `Combat.as` `snapshot(true)` (clears dead monster target, matching Flash `getTargetMonster`,
    /// and projects `target` to `Monster`'s 9 summary fields).
    pub fn snapshot_with_target(&mut self) -> Value {
        let target = project_target_summary(&self.target_monster());
        self.snapshot_inner(target)
    }

    fn snapshot_inner(&self, target: Value) -> Value {
        let my_leaf = self.uo_tree.get(&self.me_key());
        let state = my_leaf.map_or(0, |l| val_i64(l.get("intState")));
        let loaded = !self.items.is_empty() && !self.map_load_in_progress && self.art_loaded;
        let rank = self
            .my_obj_data
            .get("iRank")
            .cloned()
            .unwrap_or(Value::Null);
        json!({
            "loggedIn": self.connected,
            "world": self.connected || !self.str_map_name.is_empty(),
            "avatar": self.connected || !self.my_obj_data.is_empty(),
            "state": state,
            "loaded": loaded,
            "rank": rank,
            "target": target,
        })
    }

    /// `World.as` `questStates(ids)` (projects each loaded quest to its 5-field summary).
    pub fn quest_states(&self, ids: &[i64]) -> Value {
        let mut out = Map::new();
        for &id in ids {
            let key = id.to_string();
            let quest = self
                .quest_tree
                .get(&key)
                .map_or(Value::Null, |q| project_quest_summary(id, q));
            let in_progress = self.is_quest_in_progress(id);
            out.insert(
                key,
                json!({
                    "inProgress": in_progress,
                    "quest": quest,
                }),
            );
        }
        Value::Object(out)
    }

    pub fn is_quest_in_progress(&self, id: i64) -> bool {
        if self.accepted_quests.contains(&id) {
            return true;
        }
        matches!(
            self.quest_tree
                .get(&id.to_string())
                .and_then(|q| q.get("status"))
                .and_then(Value::as_str),
            Some("p" | "c")
        )
    }

    /// Recomputes `questTree[id].status` (`"c"` when all turn-in requirements are met, else `"p"`)
    /// for every accepted/in-progress quest, matching AQW's `World.checkQuestComplete`.
    fn refresh_quest_statuses(&mut self) {
        let mut changed = false;
        for (id_s, q) in &mut self.quest_tree {
            let id = id_s.parse::<i64>().unwrap_or(0);
            let cur_status = q.get("status").and_then(Value::as_str);
            let active = (id > 0 && self.accepted_quests.contains(&id))
                || matches!(cur_status, Some("p" | "c"));
            if !active {
                continue;
            }
            let met = match q.get("turnin").and_then(Value::as_array) {
                Some(turnins) if !turnins.is_empty() => turnins.iter().all(|req| {
                    let need = val_i64(req.get("iQty"));
                    if need <= 0 {
                        return true;
                    }
                    let item_id = val_i64(req.get("ItemID"));
                    let have = inv_cat::owned(&self.items, item_id)
                        .or_else(|| inv_cat::owned(&self.temp_items, item_id))
                        .or_else(|| inv_cat::owned(&self.house_items, item_id))
                        .map_or(0, |it| val_i64(it.get("iQty")));
                    have >= need
                }),
                _ => true,
            };
            let next_status = if met { "c" } else { "p" };
            if cur_status != Some(next_status)
                && let Some(obj) = q.as_object_mut()
            {
                obj.insert("status".into(), Value::String(next_status.into()));
                changed = true;
            }
        }
        if changed {
            self.rev_quests += 1;
        }
    }

    #[must_use]
    pub fn quest_value(&self, slot: i64) -> i64 {
        let Some((key, offset)) = quest_string_key_and_offset(slot) else {
            return 0;
        };
        let str_quests = val_str(self.my_obj_data.get(&key));
        inv_cat::quest_value(str_quests, offset as i64)
    }

    /// Reads bit `index` (`0..=31`) of achievement bitfield `field` on `myAvatar.objData`
    /// (`world.getAchievement(field, index)`).
    #[must_use]
    pub fn achievement(&self, field: &str, index: i64) -> i64 {
        if field.is_empty() || !(0..=31).contains(&index) {
            return 0;
        }
        let bits = val_i64(self.my_obj_data.get(field)) as u32;
        i64::from((bits >> (index as u32)) & 1)
    }

    /// Updates bit `index` (`0..=31`) of achievement bitfield `field` on `myAvatar.objData`
    /// from an inbound `setAchievement` packet.
    fn set_achievement(&mut self, field: &str, index: i64, value: i64) {
        if field.is_empty() || !(0..=31).contains(&index) {
            return;
        }
        let cur = val_i64(self.my_obj_data.get(field)) as u32;
        let mask = 1_u32 << (index as u32);
        let next = if value != 0 { cur | mask } else { cur & !mask };
        self.my_obj_data.insert(field.to_owned(), json!(next));
    }

    /// Returns cumulative class points (`iQty`) for inventory item `item_id`, or `0` if absent
    /// (`world.myAvatar.getCPByID(itemId)`).
    #[must_use]
    pub fn cp_by_id(&self, item_id: i64) -> i64 {
        if item_id <= 0 {
            return 0;
        }
        self.items
            .iter()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
            .map_or(0, |it| val_i64(it.get("iQty")))
    }

    /// Returns reputation points (`iRep`) for `faction_id`, or `0` if unknown
    /// (`world.myAvatar.getRep(factionId)`).
    #[must_use]
    pub fn faction_rep(&self, faction_id: i64) -> i64 {
        if faction_id <= 0 {
            return 0;
        }
        self.factions
            .iter()
            .find(|f| val_i64(f.get("FactionID")) == faction_id)
            .map_or(0, |f| val_i64(f.get("iRep")))
    }

    /// Returns whether the player's email is verified (`intActivationFlag == 5`,
    /// `world.myAvatar.isEmailVerified()`).
    #[must_use]
    pub fn is_email_verified(&self) -> bool {
        val_i64(self.my_obj_data.get("intActivationFlag")) == 5
    }

    /// `world.maximumQuestTurnIns(questId)`: how often the bags cover `questTree[id].turnin`, up to
    /// 250; 0 when one of its items is equipped.
    // Turu: 1 for a quest that takes no items, where AQW's client answers -1.
    pub fn maximum_quest_turn_ins(&self, id: i64) -> i64 {
        let Some(turnins) = self
            .quest_tree
            .get(&id.to_string())
            .and_then(|q| q.get("turnin"))
            .and_then(Value::as_array)
        else {
            return 1;
        };
        if turnins.is_empty() {
            return 1;
        }
        let mut max_turns = i64::MAX;
        for req in turnins {
            let need = val_i64(req.get("iQty"));
            if need <= 0 {
                continue;
            }
            let item_id = val_i64(req.get("ItemID"));
            let item = inv_cat::owned(&self.items, item_id)
                .or_else(|| inv_cat::owned(&self.temp_items, item_id))
                .or_else(|| inv_cat::owned(&self.house_items, item_id));
            if item.is_some_and(|it| is_truthy_flag(it.get("bEquip"))) {
                return 0;
            }
            let have = item.map_or(0, |it| val_i64(it.get("iQty")).max(0));
            max_turns = max_turns.min(have / need);
        }
        if max_turns == i64::MAX {
            1
        } else {
            max_turns.min(MAX_QUEST_TURN_INS)
        }
    }

    /// Live (non-expired) raw auras for a player.
    pub fn player_auras_live(&self, username: &str, now_ms: i64) -> Vec<Value> {
        let key = username.to_lowercase();
        let Some(list) = self.player_auras.get(&key) else {
            return Vec::new();
        };
        filter_live_auras(list, now_ms)
    }

    /// Live (non-expired) raw auras for a monster by `MonMapID`.
    pub fn monster_auras_by_id(&self, map_id: i64, now_ms: i64) -> Vec<Value> {
        let Some(list) = self.mon_auras.get(&map_id) else {
            return Vec::new();
        };
        filter_live_auras(list, now_ms)
    }

    /// Live raw auras for the first monster in the current cell matching `name`.
    pub fn monster_auras_by_name(&self, name: &str, now_ms: i64) -> Vec<Value> {
        let Some(mon) = self.monsters.iter().find(|m| {
            val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame)
                && val_str(m.get("strMonName")).eq_ignore_ascii_case(name)
        }) else {
            return Vec::new();
        };
        self.monster_auras_by_id(val_i64(mon.get("MonMapID")), now_ms)
    }

    /// `Auras.as` `GetAuraSnapshots(subject)`.
    pub fn aura_snapshots(&self, subject: &str, now_ms: i64) -> Vec<Value> {
        let map = if subject.eq_ignore_ascii_case("Self") {
            self.player_hud_auras.get(&self.me_key())
        } else if let Some(mid) = self.target_mon_map_id {
            self.mon_hud_auras.get(&mid)
        } else if let Some(uid) = self.target_player_uid {
            self.username_for_uid(uid)
                .and_then(|k| self.player_hud_auras.get(&k))
        } else {
            None
        };
        let Some(hud) = map else {
            return Vec::new();
        };
        let mut entries: Vec<&HudAura> = hud.values().collect();
        entries.sort_by_key(|a| a.seq);
        entries
            .into_iter()
            .map(|a| {
                let remaining = if a.end_ms > 0 {
                    (a.end_ms.saturating_sub(now_ms).max(0) as f64) / 1000.0
                } else {
                    0.0
                };
                json!({
                    "dur": a.dur,
                    "nam": a.name,
                    "remaining": remaining,
                    "persist": a.persist,
                    "desc": a.desc,
                    "seq": a.seq,
                    "icon": a.icon,
                    "n": a.stacks,
                })
            })
            .collect()
    }

    /// `Auras.as` `GetAurasValue(subject, name)`.
    #[must_use]
    pub fn aura_value(&self, subject: &str, name: &str, now_ms: i64) -> f64 {
        for aura in self.subject_auras_slice(subject) {
            if is_aura_live(aura, now_ms) && val_str(aura.get("nam")).eq_ignore_ascii_case(name) {
                return val_f64(aura.get("val")).unwrap_or(1.0);
            }
        }
        0.0
    }

    /// `Auras.as` `HasAnyActiveAura(subject, names_csv)`.
    #[must_use]
    pub fn has_any_active_aura(&self, subject: &str, names_csv: &str, now_ms: i64) -> bool {
        let wanted: Vec<&str> = names_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if wanted.is_empty() {
            return false;
        }
        self.subject_auras_slice(subject).iter().any(|a| {
            is_aura_live(a, now_ms) && {
                let nam = val_str(a.get("nam"));
                wanted.iter().any(|w| nam.eq_ignore_ascii_case(w))
            }
        })
    }

    fn subject_auras_slice(&self, subject: &str) -> &[Value] {
        if subject.eq_ignore_ascii_case("Self") {
            self.player_auras
                .get(&self.me_key())
                .map_or(&[], Vec::as_slice)
        } else if let Some(mid) = self.target_mon_map_id {
            self.mon_auras.get(&mid).map_or(&[], Vec::as_slice)
        } else if let Some(uid) = self.target_player_uid {
            self.username_for_uid(uid)
                .and_then(|k| self.player_auras.get(&k))
                .map_or(&[], Vec::as_slice)
        } else {
            &[]
        }
    }
}

const TARGET_SUMMARY_KEYS: [&str; 9] = [
    "MonID",
    "MonMapID",
    "strMonName",
    "sRace",
    "strFrame",
    "intHP",
    "intHPMax",
    "intState",
    "iLvl",
];

fn project_target_summary(value: &Value) -> Value {
    let Some(obj) = value.as_object().filter(|o| !o.is_empty()) else {
        return Value::Null;
    };
    let mut out = Map::new();
    for key in TARGET_SUMMARY_KEYS {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if out.is_empty() {
        Value::Null
    } else {
        Value::Object(out)
    }
}

fn project_quest_summary(id: i64, value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return Value::Null;
    };
    let mut out = Map::new();
    let quest_id = obj
        .get("QuestID")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!(id));
    out.insert("QuestID".to_owned(), quest_id);
    for key in ["sName", "status", "bOnce", "sField"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

fn ensure_eqp_map(obj: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let needs_init = !obj.get("eqp").is_some_and(Value::is_object);
    if needs_init {
        obj.insert("eqp".into(), Value::Object(Map::new()));
    }
    obj.get_mut("eqp")
        .and_then(Value::as_object_mut)
        .expect("eqp initialized as object above")
}

fn build_eqp_entry(data: &Value, item: Option<&Value>) -> Value {
    let mut entry = Map::new();
    for field in ["ItemID", "sFile", "sLink", "sType", "sMeta"] {
        if let Some(v) = data
            .get(field)
            .filter(|v| !v.is_null())
            .or_else(|| item.and_then(|it| it.get(field)).filter(|v| !v.is_null()))
        {
            entry.insert(field.into(), v.clone());
        }
    }
    Value::Object(entry)
}

enum AuraTarget {
    Player(String),
    Monster(i64),
}

/// The IDs a skill hits: `aimed`, then `others` (`(HP, ID)`) from the lowest HP, up to `max`.
fn aim_first(aimed: i64, mut others: Vec<(i64, i64)>, max: usize) -> Vec<i64> {
    others.sort_unstable();
    let mut ids = vec![aimed];
    for (_, id) in others {
        if ids.len() >= max {
            break;
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn is_aura_live(aura: &Value, now_ms: i64) -> bool {
    let dur = aura.get("dur").and_then(Value::as_f64).unwrap_or(0.0);
    let ts = val_i64(aura.get("ts"));
    if dur <= 0.0 || ts <= 0 {
        return true;
    }
    ts.saturating_add((dur * 1000.0) as i64)
        .saturating_add(2000)
        >= now_ms
}

fn filter_live_auras(list: &[Value], now_ms: i64) -> Vec<Value> {
    list.iter()
        .filter(|a| is_aura_live(a, now_ms))
        .cloned()
        .collect()
}

fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

fn opt_i64(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    if let Some(s) = v.as_str()
        && let Ok(n) = s.trim().parse::<i64>()
    {
        return Some(n);
    }
    val_f64(Some(v)).map(|f| f as i64)
}

fn parse_scalar(v: &str) -> Value {
    if v == "true" {
        return Value::Bool(true);
    }
    if v == "false" {
        return Value::Bool(false);
    }
    if let Ok(i) = v.parse::<i64>() {
        return Value::Number(i.into());
    }
    if let Ok(f) = v.parse::<f64>()
        && let Some(n) = serde_json::Number::from_f64(f)
    {
        return Value::Number(n);
    }
    Value::String(v.to_owned())
}

/// Mirrors `EnhID` to `iEnh` on non-Class items when `EnhID > 0` and `iEnh` is absent.
/// Class items deliberately keep `iEnh` unset until explicitly enhanced via `enhanceItemShop` /
/// `enhanceItemLocal` (matching `enhance_equipped.tape.jsonl.gz`).
fn sync_item_ienh(item: &mut Value) {
    if inv_cat::is_class(item) {
        return;
    }
    if let Some(obj) = item.as_object_mut()
        && !obj.contains_key("iEnh")
    {
        let enh_id = val_i64(obj.get("EnhID"));
        if enh_id > 0 {
            obj.insert("iEnh".into(), json!(enh_id));
        }
    }
}

/// Appends `item` to `bag`, or merges `iQty` into an existing stack with the same positive
/// `ItemID`. Returns `true` if a new entry was pushed, `false` if merged into an existing stack.
fn push_or_merge_item(bag: &mut Vec<Value>, item: Value) -> bool {
    let item_id = val_i64(item.get("ItemID"));
    if item_id > 0
        && let Some(existing) = bag
            .iter_mut()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
        && let Some(obj) = existing.as_object_mut()
    {
        let held = val_i64(obj.get("iQty"));
        let moved = val_i64(item.get("iQty")).max(0);
        obj.insert("iQty".into(), json!(held.saturating_add(moved)));
        return false;
    }
    bag.push(item);
    true
}

/// Maps a quest slot index to its `myAvatar.objData` string key (`strQuests`, `strQuests2`, ...)
/// and 0..100 character offset (100 slots per string, matching AQW `World.getQuestValue`).
fn quest_string_key_and_offset(slot: i64) -> Option<(String, usize)> {
    if slot < 0 {
        return None;
    }
    let chunk = slot / 100;
    let offset = (slot % 100) as usize;
    let key = if chunk == 0 {
        "strQuests".to_owned()
    } else {
        format!("strQuests{}", chunk + 1)
    };
    Some((key, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stasis_stone_aura_blocks_can_use_skill_until_expiry_or_removal() {
        let mut w = WorldState::new();
        w.username = "Tester".into();
        w.uid = 42;
        w.uo_tree.insert(
            "tester".into(),
            json!({ "entID": 42, "strUsername": "Tester" }),
        );
        w.mon_tree
            .insert(1, json!({ "intHP": 1000, "intState": 2 }));
        w.target_mon_map_id = Some(1);
        w.active_skills = vec![
            json!({ "ref": "aa", "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
            json!({ "ref": "a1", "tgt": "f", "cd": 4000, "ts": 0, "isOK": true }),
        ];

        assert!(w.can_use_skill(1, 10_000));

        // Apply Ultra Speaker's 6 s Stasis (`cat: "stone"`).
        let stasis = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura+",
                            "tInf": "p:42",
                            "cInf": "m:1",
                            "auras": [{ "nam": "Stasis", "dur": 6, "t": "s", "cat": "stone" }]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&stasis, 10_000);

        // Locked while Stasis is active (and use_skill refuses to stamp cooldown).
        assert!(!w.can_use_skill(1, 10_500));
        assert!(w.use_skill(1, 10_500).is_none());
        assert!(!w.can_use_skill(1, 15_999));

        // Unlocks as soon as Stasis expires at 16_000 ms.
        assert!(w.can_use_skill(1, 16_000));

        // Re-apply and verify early `aura-` removes the lock immediately.
        w.on_packet(&stasis, 20_000);
        assert!(!w.can_use_skill(1, 21_000));
        let remove = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura-",
                            "tInf": "p:42",
                            "aura": { "nam": "Stasis" }
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&remove, 21_500);
        assert!(w.can_use_skill(1, 21_500));
    }

    #[test]
    fn rejects_nan_haste_huge_aura_dur_and_unbounded_tgt_max() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        w.uo_tree.insert(
            "questwalker".into(),
            json!({ "entID": 42, "strUsername": "Questwalker", "strFrame": "Enter", "intState": 1 }),
        );
        // Non-finite `$tha` string must not poison haste_multiplier.
        let stu = wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "stu", "sta": { "$tha": "NaN" } } }
            })
            .to_string(),
        );
        w.on_packet(&stu, 1_000);
        assert!(w.haste_multiplier().is_finite());

        // Huge aura duration must saturate rather than overflow/wrap negative.
        let huge_aura = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura+",
                            "tInf": "p:42",
                            "auras": [{ "nam": "Stasis", "dur": 1e30, "cat": "stone" }]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&huge_aura, 10_000);
        assert!(w.has_any_active_aura("Self", "Stasis", 20_000));
        assert!(w.is_player_stunned(20_000));

        // Huge `tgtMax` must not panic with Vec capacity overflow.
        w.player_auras.clear();
        w.active_skills = vec![json!({
            "ref": "a1", "tgt": "f", "tgtMax": 999_999_999_999i64, "cd": 0, "ts": i64::MIN, "isOK": true
        })];
        assert!(w.use_skill(0, 30_000).is_some());
        assert!(!w.aura_snapshots("Self", -1_000).is_empty());
    }

    #[test]
    fn malformed_player_aura_target_does_not_match_uid_zero() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 0;
        let bad = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura+",
                            "tInf": "p:notanumber",
                            "auras": [{ "nam": "Stasis", "dur": 6, "cat": "stone" }]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&bad, 1_000);
        assert!(!w.has_any_active_aura("Self", "Stasis", 1_000));
    }

    #[test]
    fn debug_redacts_password_and_login_tokens() {
        let mut w = WorldState::new();
        w.set_login(
            "Questwalker",
            "hunter2-secret",
            json!({ "sToken": "tok-secret-123", "unm": "Questwalker" }),
            Vec::new(),
        );
        let dbg = format!("{w:?}");
        assert!(!dbg.contains("hunter2-secret"));
        assert!(!dbg.contains("tok-secret-123"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn slow_down_backs_off_gcd_and_auto_attack_while_refunding_skill_cd() {
        let mut w = WorldState::new();
        w.connected = true;
        w.uid = 42;
        w.target_mon_map_id = Some(28);
        w.mon_tree
            .insert(28, json!({ "intHP": 1000, "intState": 2 }));
        w.active_skills = vec![
            json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
            json!({ "ref": "a1", "tgt": "h", "cd": 6000, "ts": 0, "isOK": true }),
        ];

        assert!(w.use_skill(0, 10_000).is_some());
        assert!(w.use_skill(1, 10_500).is_some());
        assert!(!w.can_use_skill(1, 10_600));

        // Server warns "Please slow down" 500 ms later: skills and auto-attack must back off from
        // the warning timestamp (11_000) instead of clearing GCD to 0 and immediately re-spamming.
        let warn = wire::parse("%xt%warning%-1%Please slow down. Last action was too soon!%");
        w.on_packet(&warn, 11_000);

        // 85 ms later (the next Skill Timer tick): still blocked from 11_000 (1500 ms).
        assert!(!w.can_use_skill(1, 11_085));
        assert!(!w.can_use_skill(1, 12_499));
        // Once the full 1500 ms from 11_000 elapse, slot 1 is ready (its 6000 ms cd was refunded).
        assert!(w.can_use_skill(1, 12_500));

        // Auto-attack also backs off for its full 2000 ms swing from 11_000.
        assert!(!w.can_use_skill(0, 12_999));
        assert!(w.can_use_skill(0, 13_000));

        // A second slow-down with no new skill cast still backs off skills and any auto-attack slot.
        w.active_skills.push(json!({
            "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true
        }));
        w.on_packet(&warn, 14_000);
        assert!(!w.can_use_skill(1, 15_499));
        assert!(w.can_use_skill(1, 15_500));
        assert!(!w.can_use_skill(2, 15_999));
        assert!(w.can_use_skill(2, 16_000));

        // Class swap (`sAct`) between a cast and a late slow-down must not stamp the old skill's
        // `prev_ts` onto the new class's skill in that slot.
        assert!(w.use_skill(1, 20_000).is_some());
        let sact = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": 1,
                    "o": {
                        "cmd": "sAct",
                        "actions": {
                            "active": [
                                {"ref": "aa", "nam": "Auto Attack", "tgt": "h", "cd": 2000, "isOK": true},
                                {"ref": "a1", "nam": "New Class Skill", "tgt": "h", "cd": 6000, "isOK": true}
                            ],
                            "passive": []
                        }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&sact, 20_100);
        assert_eq!(val_i64(w.active_skills[1].get("ts")), 0);
        w.on_packet(&warn, 20_200);
        assert_eq!(val_i64(w.active_skills[1].get("ts")), 0);

        // Disconnect clears GCD and last-skill bookkeeping so a reconnect never inherits stale ts.
        w.on_disconnected("closed");
        assert_eq!(w.gcd_ts, 0);
        assert_eq!(w.slow_down_ts, 0);
        assert_eq!(w.last_skill_slot, None);
        assert_eq!(w.last_skill_prev_ts, None);
    }

    #[test]
    fn disconnect_clears_accepted_quests_and_session_state() {
        let mut w = WorldState::new();
        w.connected = true;
        w.uid = 42;
        w.cur_room = 100;
        w.area_id = 100;
        w.avatar_x = 480;
        w.avatar_y = 320;
        w.popup_label = "Bank".into();
        w.base_haste = 0.3;
        w.action_id = 17;
        w.last_class_name = "Scarlet Sorceress".into();
        w.bank_items.push(json!({ "ItemID": 1 }));
        w.bank_loaded = true;
        w.factions.push(json!({ "FactionID": 12, "iRep": 1600 }));
        w.hair_shop_info = Some(json!({ "ShopID": 1 }));
        w.party_members.push("Questwalker".into());
        w.party_owner = "Questwalker".into();

        // Exercise the real outgoing acceptQuest path (records both accepted_quests and lock ts).
        w.on_outgoing("%xt%zm%acceptQuest%100%802%", 10_000);
        let accept = wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "acceptQuest", "QuestID": 802, "bSuccess": 1 } }
            })
            .to_string(),
        );
        w.on_packet(&accept, 10_000);
        assert!(w.accepted_quests.contains(&802));
        assert_eq!(w.locks.get("acceptQuest").unwrap().ts, 10_000);

        w.on_disconnected("reset");
        assert!(w.accepted_quests.is_empty());
        assert!(w.bank_items.is_empty());
        assert!(!w.bank_loaded);
        assert!(w.factions.is_empty());
        assert!(w.hair_shop_info.is_none());
        assert!(w.party_members.is_empty());
        assert!(w.party_owner.is_empty());
        assert!(w.popup_label.is_empty());
        assert!(w.last_class_name.is_empty());
        assert_eq!(w.uid, 0);
        assert_eq!(w.cur_room, 1);
        assert_eq!(w.area_id, 1);
        assert_eq!(w.avatar_x, 0);
        assert_eq!(w.avatar_y, 0);
        assert_eq!(w.base_haste, 0.0);
        assert_eq!(w.action_id, 0);
        assert!(w.locks.values().all(|l| l.ts == 0));

        // Reloading quest 802 in the new session must not carry a stale `"status": "p"` stamp.
        let get_quests = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "getQuests",
                        "quests": {
                            "802": { "QuestID": 802, "sName": "Experiment 107: Elder's Blood Potion" }
                        }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&get_quests, 20_000);
        assert!(w.quest_tree["802"].get("status").is_none());
        assert!(!w.is_quest_in_progress(802));
    }

    #[test]
    fn on_disconnected_preserves_lost_phrase_for_watchdogs() {
        let mut w = WorldState::new();
        w.on_disconnected("");
        assert_eq!(w.conn_detail_text, "Connection has been lost.");

        w.on_disconnected("read error: Connection reset by peer (os error 104)");
        assert!(w.conn_detail_text.contains("has been lost"));
        assert!(
            w.conn_detail_text
                .contains("read error: Connection reset by peer (os error 104)")
        );

        // Server-full and ban notices must not gain "lost" ahead of `full_message` / ban checks.
        w.on_disconnected("server full: Server is full. Try another server.");
        assert_eq!(
            w.conn_detail_text,
            "server full: Server is full. Try another server."
        );
        assert!(!w.conn_detail_text.contains("lost"));

        w.on_disconnected("Account banned");
        assert_eq!(w.conn_detail_text, "Account banned");
    }

    #[test]
    fn aura_star_is_immune_noop_and_clear_auras_keeps_persistent_self_and_monster_auras() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        w.uo_tree.insert(
            "questwalker".into(),
            json!({ "entID": 42, "strUsername": "Questwalker" }),
        );
        w.target_mon_map_id = Some(1);

        let apply = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [
                            {
                                "cmd": "aura+",
                                "tInf": "p:42",
                                "auras": [
                                    { "nam": "Tonic", "dur": 900, "persist": true, "stk": 1 },
                                    { "nam": "Seared", "dur": 12, "stk": 5 }
                                ]
                            },
                            {
                                "cmd": "aura+",
                                "tInf": "m:1",
                                "auras": [{ "nam": "Focus", "dur": 6 }]
                            }
                        ]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&apply, 10_000);

        // `aura*` (`* IMMUNE *`) must not mutate or remove any aura on self or target.
        let immune = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [
                            { "cmd": "aura*", "tInf": "m:1" },
                            { "cmd": "aura*", "tInf": "p:42", "aura": { "nam": "Seared", "dur": 12 } }
                        ]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&immune, 11_000);
        assert!(w.has_any_active_aura("Target", "Focus", 11_000));
        let self_snaps = w.aura_snapshots("Self", 11_000);
        let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
        assert_eq!(seared["n"], 5);

        // Partial-stack `aura-` lowers stacks without deleting; `aura=` updates stacks only.
        let dec = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "aura-",
                        "tInf": "p:42",
                        "aura": { "nam": "Seared", "stk": 3, "dur": 12 }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&dec, 12_000);
        let self_snaps = w.aura_snapshots("Self", 13_000);
        let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
        assert_eq!(seared["n"], 3);
        assert_eq!(seared["remaining"], 11.0);

        let sync = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "aura=",
                        "tInf": "p:42",
                        "aura": { "nam": "Seared", "stk": 2 }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&sync, 13_000);
        let self_snaps = w.aura_snapshots("Self", 13_000);
        let seared = self_snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
        assert_eq!(seared["n"], 2);
        assert_eq!(seared["remaining"], 11.0);

        // Bare standalone `clearAuras` (no `tInf`) drops non-persistent self auras only.
        let clear = wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "clearAuras" } }
            })
            .to_string(),
        );
        w.on_packet(&clear, 14_000);
        assert!(!w.has_any_active_aura("Self", "Seared", 14_000));
        assert!(w.has_any_active_aura("Self", "Tonic", 14_000));
        assert!(w.has_any_active_aura("Target", "Focus", 14_000));
        let self_snaps = w.aura_snapshots("Self", 14_000);
        assert_eq!(self_snaps.len(), 1);
        assert_eq!(self_snaps[0]["nam"], "Tonic");
        assert_eq!(self_snaps[0]["persist"], true);
        assert_eq!(self_snaps[0]["remaining"], 896.0);
    }

    #[test]
    fn partial_aura_minus_keeps_raw_and_hud_in_sync_and_dead_monster_drops_auras() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        w.uo_tree.insert(
            "questwalker".into(),
            json!({ "entID": 42, "strUsername": "Questwalker" }),
        );
        w.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 1000, "intHPMax": 1000, "intState": 2 }),
        );
        w.target_mon_map_id = Some(1);

        // Apply Seared (12 s, 5 stacks) and a numerically-encoded persistent Elixir (`persist: 1`).
        let apply = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura+",
                            "tInf": "p:42",
                            "auras": [
                                { "nam": "Seared", "dur": 12, "stk": 5 },
                                { "nam": "Elixir", "dur": 900, "persist": 1 }
                            ]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&apply, 10_000);

        // Partial-stack `aura-` with float-string `stk: "3.0"` refreshes both HUD and raw `ts`/`dur`.
        let dec = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "aura-",
                        "tInf": "p:42",
                        "aura": { "nam": "Seared", "stk": "3.0", "dur": 12 }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&dec, 20_000);
        // At t=25 s (past the original 10+12+2=24 s raw expiry), both HUD and raw queries agree.
        assert!(w.has_any_active_aura("Self", "Seared", 25_000));
        let snaps = w.aura_snapshots("Self", 25_000);
        let seared = snaps.iter().find(|a| a["nam"] == "Seared").unwrap();
        assert_eq!(seared["n"], 3);
        assert_eq!(seared["remaining"], 7.0);

        // Malformed `aura=` (`stk: null` / `"bad"`), `intState: null` / `"bad"`, and float-string
        // `intHP: "500.0"` must not clobber state or falsely kill a live monster.
        let malformed = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "m": { "1": { "intState": null } },
                        "a": [
                            { "cmd": "aura=", "tInf": "p:42", "aura": { "nam": "Seared", "stk": null } },
                            { "cmd": "aura=", "tInf": "p:42", "aura": { "nam": "Seared", "stk": "bad" } },
                            { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Focus", "dur": 6 }] }
                        ]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&malformed, 25_000);
        let malformed_mon = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "m": { "1": { "intState": "bad", "intHP": "500.0" } }
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&malformed_mon, 25_500);
        assert_eq!(w.target_mon_map_id, Some(1));
        assert_eq!(w.mon_tree[&1]["intHP"], 500);
        assert_eq!(w.mon_tree[&1]["intState"], 2);
        let snaps = w.aura_snapshots("Self", 25_500);
        assert_eq!(snaps.iter().find(|a| a["nam"] == "Seared").unwrap()["n"], 3);
        assert!(w.has_any_active_aura("Target", "Focus", 25_500));

        // `clearAuras` inside `ct.a` preserves `persist: 1` Elixir and leaves monster Focus intact.
        let ct_clear = wire::parse(
            &json!({
                "t": "xt",
                "b": { "r": -1, "o": { "cmd": "ct", "a": [{ "cmd": "clearAuras" }] } }
            })
            .to_string(),
        );
        w.on_packet(&ct_clear, 26_000);
        assert!(!w.has_any_active_aura("Self", "Seared", 26_000));
        assert!(w.has_any_active_aura("Self", "Elixir", 26_000));
        assert!(w.has_any_active_aura("Target", "Focus", 26_000));

        // Killing blow (`intHP: 0, intState: 0`) plus a trailing aura in the same `ct` must be
        // ignored immediately by the dead-monster guard (verified BEFORE `respawnMon`).
        let kill_tick = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "m": { "1": { "intHP": 0, "intState": 0 } },
                        "a": [{ "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Stale", "dur": 10 }] }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&kill_tick, 27_000);
        assert!(w.monster_auras_by_id(1, 27_000).is_empty());
        assert!(!w.mon_hud_auras.contains_key(&1));

        // `respawnMon` independently clears any active auras still on the monster.
        w.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
        );
        w.target_mon_map_id = Some(1);
        w.on_packet(
            &wire::parse(
                &json!({
                    "t": "xt",
                    "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Stale", "dur": 10 }] } }
                })
                .to_string(),
            ),
            27_500,
        );
        assert!(w.has_any_active_aura("Target", "Stale", 27_500));
        w.on_packet(&wire::parse("%xt%respawnMon%-1%1%"), 28_000);
        assert!(w.monster_auras_by_id(1, 28_000).is_empty());
        assert!(!w.mon_hud_auras.contains_key(&1));
        assert!(!w.has_any_active_aura("Target", "Stale", 28_000));
        assert!(w.aura_snapshots("Target", 28_000).is_empty());

        // `spcs` (phase swap) independently clears active monster auras.
        w.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
        );
        w.target_mon_map_id = Some(1);
        w.on_packet(
            &wire::parse(
                &json!({
                    "t": "xt",
                    "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "PhaseDebuff", "dur": 10 }] } }
                })
                .to_string(),
            ),
            28_500,
        );
        assert!(w.has_any_active_aura("Target", "PhaseDebuff", 28_500));
        w.on_packet(&wire::parse("%xt%spcs%-1%1%99%"), 28_750);
        assert!(w.monster_auras_by_id(1, 28_750).is_empty());
        assert!(!w.mon_hud_auras.contains_key(&1));

        // `intHP: 0` without `intState` also clears monster auras.
        w.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 2 }),
        );
        w.target_mon_map_id = Some(1);
        w.on_packet(
            &wire::parse(
                &json!({
                    "t": "xt",
                    "b": { "r": -1, "o": { "cmd": "aura+", "tInf": "m:1", "auras": [{ "nam": "Focus", "dur": 6 }] } }
                })
                .to_string(),
            ),
            29_000,
        );
        assert!(w.has_any_active_aura("Target", "Focus", 29_000));
        w.on_packet(
            &wire::parse(
                &json!({
                    "t": "xt",
                    "b": { "r": -1, "o": { "cmd": "ct", "m": { "1": { "intHP": 0 } } } }
                })
                .to_string(),
            ),
            29_500,
        );
        w.target_mon_map_id = Some(1);
        assert!(!w.has_any_active_aura("Target", "Focus", 29_500));
    }

    #[test]
    fn aura_plus_plus_without_stk_does_not_climb_and_aura_plus_p_is_ignored() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        w.uo_tree.insert(
            "questwalker".into(),
            json!({ "entID": 42, "strUsername": "Questwalker" }),
        );
        w.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 1000, "intHPMax": 1000, "intState": 2 }),
        );
        w.target_mon_map_id = Some(1);

        // Live Ultra Speaker pattern: `aura++` refreshes Scintillation without `stk`.
        // Neither `hudAuras` stack count nor raw `val` may climb across refreshes.
        let refresh = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura++",
                            "tInf": "m:1",
                            "auras": [{ "nam": "Scintillation", "dur": 24, "t": "s" }]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&refresh, 10_000);
        w.on_packet(&refresh, 15_000);
        w.on_packet(&refresh, 20_000);

        let target_snaps = w.aura_snapshots("Target", 21_000);
        let scint = target_snaps
            .iter()
            .find(|a| a["nam"] == "Scintillation")
            .expect("Scintillation in target hudAuras");
        assert_eq!(scint["n"], 1);
        assert_eq!(scint["remaining"], 23.0);
        let raw_scint = w
            .monster_auras_by_id(1, 21_000)
            .into_iter()
            .find(|a| a["nam"] == "Scintillation")
            .expect("Scintillation in raw monster auras");
        assert_eq!(raw_scint["val"], 1.0);

        // Standalone and combat `aura+p` (class passives) must NOT populate `player_auras`
        // or `player_hud_auras`.
        let standalone_passive = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "aura+p",
                        "tInf": "p:42",
                        "auras": [{ "nam": "Class Passive", "dur": 0 }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&standalone_passive, 21_000);
        let ct_passive = wire::parse(
            &json!({
                "t": "xt",
                "b": {
                    "r": -1,
                    "o": {
                        "cmd": "ct",
                        "a": [{
                            "cmd": "aura+p",
                            "tInf": "p:42",
                            "auras": [{ "nam": "Combat Passive", "dur": 0 }]
                        }]
                    }
                }
            })
            .to_string(),
        );
        w.on_packet(&ct_passive, 21_500);
        assert!(w.aura_snapshots("Self", 21_500).is_empty());
        assert!(w.player_auras_live("Questwalker", 21_500).is_empty());
        assert!(!w.has_any_active_aura("Self", "Class Passive", 21_500));
        assert!(!w.has_any_active_aura("Self", "Combat Passive", 21_500));
    }

    #[test]
    fn goto_enforces_tfer_lock_combat_and_map_load_guards() {
        let mut w = WorldState::new();
        w.connected = true;
        w.username = "Butler".into();
        w.cur_room = 12;
        w.uo_tree.insert(
            "butler".into(),
            json!({ "entID": 7, "strUsername": "Butler", "intState": 1 }),
        );

        // Self / empty / whitespace targets are rejected without stamping tfer.
        assert!(w.prepare_goto("", 10_000).is_none());
        assert!(w.prepare_goto("   ", 10_000).is_none());
        assert!(w.prepare_goto("butler", 10_000).is_none());
        assert_eq!(w.locks.get("tfer").unwrap().ts, 0);

        // In-combat goto is refused without stamping tfer.
        w.uo_tree
            .get_mut("butler")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("intState".into(), json!(2));
        assert!(w.prepare_goto("Master", 10_000).is_none());
        assert_eq!(w.locks.get("tfer").unwrap().ts, 0);

        // Out of combat, but map load in progress -> refused.
        w.uo_tree
            .get_mut("butler")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("intState".into(), json!(1));
        w.map_load_in_progress = true;
        assert!(w.prepare_goto("Master", 10_000).is_none());
        w.map_load_in_progress = false;

        // First goto succeeds and stamps World.lock["tfer"].
        assert_eq!(
            w.prepare_goto("Master", 10_000).as_deref(),
            Some("%xt%zm%cmd%12%goto%Master%")
        );
        assert_eq!(w.locks.get("tfer").unwrap().ts, 10_000);

        // Repeated butler gotos at +500 ms and +2999 ms are dropped by the 3000 ms tfer lock.
        assert!(w.prepare_goto("Master", 10_500).is_none());
        assert!(w.prepare_goto("Master", 12_999).is_none());

        // Allowed again once 3000 ms has elapsed.
        assert_eq!(
            w.prepare_goto("Master", 13_000).as_deref(),
            Some("%xt%zm%cmd%12%goto%Master%")
        );

        // Outgoing `house` packet also stamps tfer and blocks goto for 3000 ms.
        w.on_outgoing("%xt%zm%house%1%Master%", 20_000);
        assert_eq!(w.locks.get("tfer").unwrap().ts, 20_000);
        assert!(w.prepare_goto("Master", 22_000).is_none());
        assert!(w.prepare_goto("Master", 23_000).is_some());
    }

    #[test]
    fn gcd_scales_with_haste_like_the_games_client() {
        let mut w = WorldState::new();
        w.connected = true;
        w.mon_tree
            .insert(1, json!({ "intHP": 5000, "intState": 2 }));
        w.target_mon_map_id = Some(1);
        w.active_skills = vec![
            json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "ts": 0, "isOK": true }),
            json!({ "ref": "a1", "tgt": "h", "cd": 4000, "ts": 0, "isOK": true }),
            json!({ "ref": "a2", "tgt": "h", "cd": 4000, "ts": 0, "isOK": true }),
        ];
        let mut now = 100_000;
        // `$tha` -> `round((1 - clamp($tha, -1, 0.5)) * 1500)`.
        for (tha, gcd) in [
            (0.0, 1500),
            (0.2, 1200),
            (0.125, 1313),
            (0.3332, 1000),
            (0.374, 939),
            (0.375, 938),
            (0.42, 870),
            (0.5, 750),
            (1.113, 750),
            (-0.25, 1875),
            (-1.5, 3000),
        ] {
            let stu = wire::parse(
                &json!({ "t": "xt", "b": { "r": 1, "o": { "cmd": "stu", "sta": { "$tha": tha } } } })
                    .to_string(),
            );
            w.on_packet(&stu, now);
            assert!(w.use_skill(1, now).is_some(), "$tha {tha}");
            assert!(!w.can_use_skill(2, now + gcd - 1), "$tha {tha}");
            assert!(w.can_use_skill(2, now + gcd), "$tha {tha}");
            now += 20_000;
        }

        // Haste that changes during the cooldown applies to the cooldown already running.
        w.base_haste = 0.5;
        assert!(w.use_skill(1, now).is_some());
        w.base_haste = 0.0;
        assert!(!w.can_use_skill(2, now + 1499));
        assert!(w.can_use_skill(2, now + 1500));
        w.base_haste = 0.5;
        assert!(w.can_use_skill(2, now + 750));

        // "Please slow down" holds skills for a full 1500 ms even at the haste cap, and a wall
        // clock set back doesn't stretch that hold.
        now += 20_000;
        w.base_haste = 0.5;
        assert!(w.use_skill(1, now).is_some());
        let warn = wire::parse("%xt%warning%-1%Please slow down. Last action was too soon!%");
        w.on_packet(&warn, now + 100);
        assert!(!w.can_use_skill(2, now + 1599));
        assert!(w.can_use_skill(2, now + 1600));
        assert!(w.can_use_skill(2, now - 1000));

        // A warning after the clock went back holds from its own time, and leaves no hold behind
        // for when the clock catches up with the first warning.
        w.on_packet(&warn, now - 10_000);
        assert!(!w.can_use_skill(2, now - 8501));
        assert!(!w.can_use_skill(0, now - 9001));
        assert!(w.can_use_skill(2, now - 8500));
        assert!(w.can_use_skill(0, now - 9000));
        w.gcd_ts = 0;
        assert!(w.can_use_skill(2, now + 200));

        // Negative haste makes the hold longer: 3000 ms at -100%.
        w.base_haste = -1.0;
        w.on_packet(&warn, now + 20_000);
        assert!(!w.can_use_skill(2, now + 22_999));
        assert!(w.can_use_skill(2, now + 23_000));
    }

    #[test]
    fn no_skill_is_cast_while_the_connection_is_down() {
        let mut w = WorldState::new();
        w.connected = true;
        w.uid = 42;
        w.username = "Support".into();
        w.uo_tree.insert(
            "support".into(),
            json!({ "entID": 42, "strUsername": "Support", "intHP": 3000, "intMP": 100, "intState": 1 }),
        );
        w.active_skills = vec![
            Value::Null,
            json!({ "ref": "a1", "tgt": "s", "cd": 2000, "mp": 0, "ts": 0, "isOK": true }),
        ];
        let mut resume = crate::resume::Resume::default();
        resume.control("~h0123456789abcdef,60000", 10_000);
        resume.dropped(10_000).unwrap();
        w.link.sync(&resume, 10_000);
        assert!(w.use_skill(1, 10_000).is_none());

        resume.dial(10_000).unwrap();
        resume.connected();
        resume.control("~R0", 10_100);
        w.link.sync(&resume, 10_100);
        assert!(w.use_skill(1, 10_100).is_some());
    }

    #[test]
    fn a_potion_waits_for_an_answer_the_connection_held_up() {
        let mut w = WorldState::new();
        w.lock_potion(10_000);
        assert!(w.is_potion_locked(15_000));
        assert!(!w.is_potion_locked(15_001));

        let mut resume = crate::resume::Resume::default();
        resume.control("~h0123456789abcdef,60000", 10_000);
        resume.dropped(11_000).unwrap();
        w.link.sync(&resume, 11_000);
        assert!(w.is_potion_locked(40_000));
        resume.dial(40_000).unwrap();
        resume.connected();
        resume.control("~R0", 40_000);
        w.link.sync(&resume, 40_000);
        assert!(w.is_potion_locked(43_000));
        assert!(!w.is_potion_locked(43_001));
    }

    #[test]
    fn can_use_skill_requires_target_mana_and_haste_scaled_gcd() {
        let mut w = WorldState::new();
        w.connected = true;
        w.uid = 42;
        w.username = "Support".into();
        w.base_haste = 0.50;
        w.uo_tree.insert(
            "support".into(),
            json!({ "entID": 42, "strUsername": "Support", "intHP": 3000, "intMP": 100, "intState": 1, "strFrame": "r2" }),
        );
        w.str_frame = "r2".into();
        w.active_skills = vec![
            json!({ "ref": "aa", "auto": true, "tgt": "h", "cd": 2000, "mp": 0, "ts": 0, "isOK": true }),
            json!({ "ref": "a1", "tgt": "f", "cd": 4000, "mp": 30, "ts": 0, "isOK": true }),
            json!({ "ref": "a2", "tgt": "s", "cd": 6000, "mp": 20, "ts": 0, "isOK": true }),
        ];

        // Without a live target: `can_use_skill` returns false even for friendly/self skills
        // (matching `Combat.as`), while `use_skill` still permits direct self/friendly casts.
        assert!(!w.can_use_skill(1, 10_000));
        assert!(!w.can_use_skill(2, 10_000));
        assert!(w.use_skill(1, 10_000).is_some());

        // With a live target: at 50% haste the GCD is 750 ms.
        w.mon_tree
            .insert(1, json!({ "intHP": 5000, "intState": 2 }));
        w.target_mon_map_id = Some(1);
        assert!(!w.can_use_skill(2, 10_749));
        assert!(w.can_use_skill(2, 10_750));

        // Out of mana blocks both `can_use_skill` and `use_skill`.
        w.uo_tree
            .get_mut("support")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("intMP".into(), json!(15));
        assert!(!w.can_use_skill(2, 11_500));
        assert!(w.use_skill(2, 11_500).is_none());

        // `$cmc: 0.5` halves mana cost (20 -> 10), making 15 MP enough again.
        let stu = wire::parse(
            &json!({ "t": "xt", "b": { "r": 1, "o": { "cmd": "stu", "sta": { "$cmc": 0.5 } } } })
                .to_string(),
        );
        w.on_packet(&stu, 11_500);
        assert!(w.can_use_skill(2, 11_500));
        assert!(w.use_skill(2, 11_500).is_some());

        // Backward wall-clock jump must not stick GCD or per-skill cooldowns.
        assert!(w.can_use_skill(2, 9_000));

        // Disconnect resets mana_cost_multiplier to 1.0.
        w.on_disconnected("closed");
        assert_eq!(w.mana_cost_multiplier, 1.0);
    }

    #[test]
    fn balance_load_prefs_and_equip_item_sync_state() {
        let mut w = WorldState::new();
        w.uid = 17903;
        w.username = "Questwalker".into();
        w.items.push(json!({
            "ItemID": 20664,
            "sES": "he",
            "sName": "Hood",
            "sFile": "items/helms/BOHood.swf",
            "sLink": "BOHood",
            "sType": "Helm",
            "sMeta": "Damage:1.15",
            "bEquip": 0,
        }));
        w.avatars.insert(
            99999,
            json!({ "entID": 99999, "strUsername": "Ally", "eqp": {} }),
        );

        // 1. balance
        let bal = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"balance","intGold":40351,"intExp":13355,"intCoins":200,"iUpgDays":-1}}}"#,
        );
        w.on_packet(&bal, 1000);
        assert_eq!(w.my_obj_data.get("intGold"), Some(&json!(40351)));
        assert_eq!(w.my_obj_data.get("intExp"), Some(&json!(13355)));
        assert_eq!(w.my_obj_data.get("intCoins"), Some(&json!(200)));
        assert_eq!(w.my_obj_data.get("iUpgDays"), Some(&json!(-1)));

        // 2. loadPrefs with result.prefs and fallback data
        let prefs = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadPrefs","success":true,"result":{"costumes":{},"loadouts":{},"prefs":{"bCloak":false,"bHelm":true}}}}}"#,
        );
        w.on_packet(&prefs, 1100);
        assert_eq!(w.uo_pref.get("bCloak"), Some(&json!(false)));
        assert_eq!(w.uo_pref.get("bHelm"), Some(&json!(true)));
        let legacy_prefs =
            wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadPrefs","data":{"bPet":false}}}}"#);
        w.on_packet(&legacy_prefs, 1200);
        assert_eq!(w.uo_pref.get("bPet"), Some(&json!(false)));

        // 3. equipItem / unequipItem for self and another player
        let equip_self = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"equipItem","uid":17903,"strES":"he","ItemID":20664,"sFile":"items/helms/BOHood.swf","sLink":"BOHood","sType":"Helm"}}}"#,
        );
        w.on_packet(&equip_self, 1300);
        assert_eq!(
            path::resolve_path(&w, "world.myAvatar.objData.eqp.he.ItemID"),
            Some(json!(20664))
        );
        assert_eq!(
            path::resolve_path(&w, "world.myAvatar.objData.eqp.he.sMeta"),
            Some(json!("Damage:1.15"))
        );

        let equip_ally = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"equipItem","uid":99999,"strES":"Weapon","ItemID":555,"sFile":"items/swords/Blade.swf","sLink":"Blade","sType":"Sword"}}}"#,
        );
        w.on_packet(&equip_ally, 1400);
        assert_eq!(
            path::resolve_path(&w, "world.avatars.99999.eqp.Weapon.ItemID"),
            Some(json!(555))
        );

        let unequip_self = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"unequipItem","uid":17903,"strES":"he","ItemID":20664}}}"#,
        );
        w.on_packet(&unequip_self, 1500);
        assert_eq!(
            path::resolve_path(&w, "world.myAvatar.objData.eqp.he"),
            None
        );

        let unequip_ally = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"unequipItem","uid":99999,"strES":"Weapon","ItemID":555}}}"#,
        );
        w.on_packet(&unequip_ally, 1600);
        assert_eq!(
            path::resolve_path(&w, "world.avatars.99999.eqp.Weapon"),
            None
        );
    }

    #[test]
    fn quest_status_recomputes_after_deductions_bank_moves_and_house_turnins() {
        let mut w = WorldState::new();
        w.accepted_quests.insert(700);
        w.quest_tree.insert(
            "700".into(),
            json!({
                "QuestID": 700,
                "status": "p",
                "turnin": [{ "ItemID": 100, "iQty": 5 }],
            }),
        );
        w.items.push(json!({
            "ItemID": 100,
            "CharItemID": 9001,
            "sType": "Resource",
            "iQty": 5,
            "iStk": 50,
        }));
        w.refresh_quest_statuses();
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );

        // 1. bankFromInv moves required item out -> status drops to "p" and rev_quests bumps.
        let rev_before = w.rev_quests;
        let bank_from = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankFromInv","bSuccess":1,"ItemID":100}}}"#,
        );
        w.on_packet(&bank_from, 1000);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("p"))
        );
        assert!(w.rev_quests > rev_before);

        // 2. bankToInv brings required item back -> status returns to "c".
        let bank_to = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankToInv","bSuccess":1,"ItemID":100}}}"#,
        );
        w.on_packet(&bank_to, 1100);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );

        // 3. bankSwapInv swaps required item to bank -> "p", and swapping it back -> "c".
        w.bank_items.push(json!({
            "ItemID": 200,
            "CharItemID": 9002,
            "sType": "Sword",
            "iQty": 1,
            "iStk": 1,
        }));
        let swap_out = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankSwapInv","bSuccess":1,"invItemID":100,"bankItemID":200}}}"#,
        );
        w.on_packet(&swap_out, 1200);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("p"))
        );
        let swap_back = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankSwapInv","bSuccess":1,"invItemID":200,"bankItemID":100}}}"#,
        );
        w.on_packet(&swap_back, 1300);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );

        // 4. sellItem reduces qty below required -> "p".
        let sell = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"sellItem","CharItemID":9001,"iQtyNow":4,"intAmount":10,"bCoins":0}}}"#,
        );
        w.on_packet(&sell, 1400);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("p"))
        );

        // Restore qty to 5, then removeItem -> "p".
        w.items[0]
            .as_object_mut()
            .unwrap()
            .insert("iQty".into(), json!(5));
        w.refresh_quest_statuses();
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );
        let remove = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"removeItem","ItemID":100,"iQtyNow":2}}}"#,
        );
        w.on_packet(&remove, 1500);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("p"))
        );

        // 5. A merge purchase's `turnIn` deducts the required material -> "p".
        w.items[0]
            .as_object_mut()
            .unwrap()
            .insert("iQty".into(), json!(5));
        w.refresh_quest_statuses();
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );
        w.shop_info = Some(json!({
            "items": [{
                "ShopItemID": 55,
                "ItemID": 300,
                "sType": "Sword",
                "iQty": 1,
                "iStk": 1,
                "turnin": [{ "ItemID": 100, "iQty": 3 }],
            }]
        }));
        let buy = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"buyItem","bitSuccess":1,"CharItemID":9003,"iQty":1,"ItemID":300,"bBank":0}}}"#,
        );
        w.on_packet(
            &wire::parse(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"turnIn","sItems":"100:3"}}}"#),
            1600,
        );
        w.on_packet(&buy, 1600);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("p"))
        );

        // 6. loadHouseInventory and maximum_quest_turn_ins keep house_items in sync.
        w.accepted_quests.insert(701);
        w.quest_tree.insert(
            "701".into(),
            json!({
                "QuestID": 701,
                "status": "p",
                "turnin": [{ "ItemID": 400, "iQty": 2 }],
            }),
        );
        let load_house = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadHouseInventory","hitems":[{"ItemID":400,"sType":"Wall Item","bHouse":1,"iQty":6,"iStk":10}]}}}"#,
        );
        w.on_packet(&load_house, 1700);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.701.status"),
            Some(json!("c"))
        );
        assert_eq!(w.maximum_quest_turn_ins(701), 3);

        // 7. loadInventoryBig replacing items recomputes active quest status.
        let load_inv = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadInventoryBig","items":[{"ItemID":100,"sType":"Resource","iQty":5,"iStk":50}],"hitems":[]}}}"#,
        );
        w.on_packet(&load_inv, 1800);
        assert_eq!(
            path::resolve_path(&w, "world.questTree.700.status"),
            Some(json!("c"))
        );
        assert_eq!(
            path::resolve_path(&w, "world.questTree.701.status"),
            Some(json!("p"))
        );
    }

    fn json_packet(o: Value) -> Packet {
        wire::parse(&json!({ "t": "xt", "b": { "r": -1, "o": o } }).to_string())
    }

    #[test]
    fn turn_in_bumps_only_the_bags_it_deducts_from() {
        let mut w = WorldState::new();
        w.temp_items
            .push(json!({ "ItemID": 500, "sName": "Temp Essence", "bTemp": 1, "iQty": 5 }));
        w.items
            .push(json!({ "ItemID": 501, "sName": "Bag Token", "sType": "Resource", "iQty": 4 }));

        let (items, temp) = (w.rev_items, w.rev_temp);
        w.apply_turnin_deductions("500:2");
        assert_eq!(w.temp_items[0]["iQty"], 3);
        assert!(w.rev_temp > temp);
        assert_eq!(w.rev_items, items);

        let temp = w.rev_temp;
        w.apply_turnin_deductions("500:3");
        assert!(w.temp_items.is_empty());
        assert!(w.rev_temp > temp);

        let temp = w.rev_temp;
        w.apply_turnin_deductions("501:2");
        assert_eq!(w.items[0]["iQty"], 2);
        assert_eq!(w.rev_temp, temp);
        assert!(w.rev_items > items);
    }

    /// Packet shapes and order as in `merge_buy.tape.jsonl.gz`: the server's `turnIn` takes the
    /// materials, and the `buyItem` reply has no price.
    #[test]
    fn purchases_take_materials_once_and_charge_the_shop_price() {
        let mut w = WorldState::new();
        w.my_obj_data.insert("intGold".into(), json!(5_000));
        w.my_obj_data.insert("intCoins".into(), json!(300));
        w.items
            .push(json!({ "ItemID": 100, "sName": "Souvenir", "sType": "Item", "iQty": 3 }));
        w.on_packet(
            &json_packet(
                json!({ "cmd": "loadShop", "shopinfo": { "ShopID": 9, "items": [
                { "ItemID": 200, "ShopItemID": 1, "iCost": 1000, "bCoins": false, "sType": "Sword",
                  "iQty": 1, "iStk": 1, "turnin": [{ "ItemID": 100, "iQty": 1 }] },
                { "ItemID": 201, "ShopItemID": 2, "iCost": 50, "bCoins": 0, "sType": "Item",
                  "iQty": 1, "iStk": 100 },
                { "ItemID": 201, "ShopItemID": 3, "iCost": 20, "bCoins": true, "sType": "Item",
                  "iQty": 1, "iStk": 100 },
            ] } }),
            ),
            1_000,
        );
        let bought = |id: i64, qty: i64| {
            json_packet(
                json!({ "cmd": "buyItem", "bitSuccess": 1, "CharItemID": id + 9_000,
                "iQty": qty, "ItemID": id, "bBank": 0 }),
            )
        };
        let qty = |w: &WorldState, id: i64| {
            inv_cat::owned(&w.items, id).map_or(0, |it| val_i64(it.get("iQty")))
        };

        // Merge: one material of three, and the entry's gold.
        w.on_outgoing("%xt%zm%buyItem%7%200%9%1%1%", 2_000);
        w.on_packet(
            &json_packet(json!({ "cmd": "turnIn", "sItems": "100:1" })),
            2_100,
        );
        w.on_packet(&bought(200, 1), 2_100);
        assert_eq!((qty(&w, 100), qty(&w, 200)), (2, 1));
        assert_eq!(w.my_obj_data["intGold"], 4_000);

        // The same item sold for ACs under another ShopItemID: the entry that was asked for.
        w.on_outgoing("%xt%zm%buyItem%7%201%9%3%4%", 4_000);
        w.on_packet(&bought(201, 4), 4_100);
        assert_eq!(qty(&w, 201), 4);
        assert_eq!(w.my_obj_data["intCoins"], 220);
        assert_eq!(w.my_obj_data["intGold"], 4_000);

        // A refused purchase takes nothing.
        w.on_outgoing("%xt%zm%buyItem%7%201%9%2%1%", 6_000);
        w.on_packet(
            &json_packet(json!({ "cmd": "buyItem", "bitSuccess": 0, "strMessage": "No" })),
            6_100,
        );
        assert_eq!(w.my_obj_data["intGold"], 4_000);
        assert_eq!(qty(&w, 201), 4);

        // Nor does it leave its entry for a reply nothing was sent for: that takes the shop's
        // first entry of the item (50 gold), not the refused one (20 ACs).
        w.on_outgoing("%xt%zm%buyItem%7%201%9%3%1%", 8_000);
        w.on_packet(
            &json_packet(json!({ "cmd": "buyItem", "bitSuccess": 0, "strMessage": "No" })),
            8_100,
        );
        w.on_packet(&bought(201, 1), 9_000);
        assert_eq!(w.my_obj_data["intGold"], 3_950);
        assert_eq!(w.my_obj_data["intCoins"], 220);

        // Another shop's entry of the same item: the item comes, at a price this shop can't tell.
        for (i, packet) in ["%xt%zm%buyItem%7%201%10%99%1%", "%xt%zm%buyItem%7%201%10%"]
            .into_iter()
            .enumerate()
        {
            w.on_outgoing(packet, 10_000);
            w.on_packet(&bought(201, 1), 10_100);
            assert_eq!(qty(&w, 201), 6 + i as i64, "{packet}");
            assert_eq!(w.my_obj_data["intGold"], 3_950, "{packet}");
            assert_eq!(w.my_obj_data["intCoins"], 220, "{packet}");
        }
    }

    #[test]
    fn partial_stu_keeps_the_other_stats_and_a_new_map_keeps_them_all() {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        let sta = |w: &WorldState| w.uo_tree["questwalker"]["sta"].clone();
        let stu = |sta: Value| json_packet(json!({ "cmd": "stu", "sta": sta }));

        w.on_packet(
            &stu(json!({ "$tha": 0.2, "$cmc": 0.5, "$tcr": 0.1 })),
            1_000,
        );
        w.on_packet(&stu(json!({ "$tcr": 0.4 })), 2_000);
        let merged = json!({ "$tha": 0.2, "$cmc": 0.5, "$tcr": 0.4 });
        assert_eq!(sta(&w), merged);

        w.on_packet(
            &json_packet(
                json!({ "cmd": "moveToArea", "areaId": 7, "strMapName": "yulgar",
                "uoBranch": [
                    { "entID": 42, "strUsername": "Questwalker", "intHP": 900, "intState": 1 },
                    { "entID": 43, "strUsername": "Duskwarden", "intHP": 800, "intState": 1 },
                ] }),
            ),
            3_000,
        );
        assert_eq!(sta(&w), merged);
        assert_eq!(w.uo_tree["questwalker"]["intHP"], 900);
        assert!(w.uo_tree["duskwarden"].get("sta").is_none());

        // Another login starts afresh, also without a disconnect in between.
        w.on_packet(
            &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
            4_000,
        );
        w.on_packet(
            &json_packet(
                json!({ "cmd": "moveToArea", "areaId": 8, "strMapName": "battleon",
                "uoBranch": [{ "entID": 42, "strUsername": "Questwalker", "intHP": 900 }] }),
            ),
            5_000,
        );
        assert!(w.uo_tree["questwalker"].get("sta").is_none());
    }

    #[test]
    fn boost_packets_start_and_end_the_boost_counters() {
        let mut w = WorldState::new();
        for (cmd, counter) in [
            ("xpboost", "iBoostXP"),
            ("gboost", "iBoostG"),
            ("repboost", "iBoostRep"),
            ("cpboost", "iBoostCP"),
        ] {
            w.my_obj_data.insert(counter.into(), json!(0));
            let on = json!({ "cmd": cmd, "op": "+", "iSecsLeft": 967, "bShowShop": false });
            w.on_packet(&json_packet(on), 1_000);
            assert_eq!(w.my_obj_data[counter], 967, "{cmd}");
            w.on_packet(&json_packet(json!({ "cmd": cmd, "op": "-" })), 2_000);
            assert!(!w.my_obj_data.contains_key(counter), "{cmd}");
        }
    }

    /// Questwalker (uid 42) on a map, in `Enter`.
    fn in_game() -> WorldState {
        let mut w = WorldState::new();
        w.username = "Questwalker".into();
        w.uid = 42;
        w.connected = true;
        w.on_packet(&join(json!([me_leaf()])), 1_000);
        w
    }

    fn me_leaf() -> Value {
        json!({ "entID": 42, "strUsername": "Questwalker", "strFrame": "Enter",
            "strPad": "Spawn", "intHP": 900, "intMP": 100, "intState": 1 })
    }

    fn join(users: Value) -> Packet {
        json_packet(json!({
            "cmd": "moveToArea", "areaId": 7, "strMapName": "battleon", "uoBranch": users,
            "mondef": [{ "MonID": 1, "strMonName": "Slime", "intHPMax": 500 }],
            "monmap": [{ "MonID": 1, "MonMapID": 1, "strFrame": "r2" }],
            "monBranch": [{ "MonMapID": 1, "intHP": 500, "intState": 1,
                "au": [["Rage", "ied1", 8, 2, 0, 10]] }],
        }))
    }

    fn cell(w: &WorldState) -> (&str, &str) {
        (&w.str_frame, &w.str_pad)
    }

    #[test]
    fn a_revive_goes_to_the_spawn_point_and_a_new_map_resets_it() {
        let mut w = in_game();
        let revive = wire::parse("%xt%resTimed%-1%");
        w.on_outgoing("%xt%zm%moveToCell%7%r2%Left%", 2_000);
        // The usual case: nothing set a spawn point.
        let events = w.on_packet(&revive, 3_000);
        assert_eq!(cell(&w), ("Enter", "Spawn"));
        assert_eq!(
            events,
            [WorldEvent::CellChanged {
                cell: "Enter".into()
            }]
        );
        assert!(w.on_packet(&revive, 3_000).is_empty(), "already there");

        w.spawn_point = ("r2".into(), "Left".into());
        w.on_packet(&revive, 4_000);
        assert_eq!(cell(&w), ("r2", "Left"));
        assert_eq!(w.uo_tree["questwalker"]["strFrame"], "r2");
        // A cell the server names comes first.
        w.on_packet(&wire::parse("%xt%resTimed%-1%r5%Down%"), 5_000);
        assert_eq!(cell(&w), ("r5", "Down"));

        w.on_packet(&join(json!([me_leaf()])), 6_000);
        w.on_outgoing("%xt%zm%moveToCell%7%r2%Left%", 6_500);
        w.on_packet(&revive, 7_000);
        assert_eq!(cell(&w), ("Enter", "Spawn"));
    }

    #[test]
    fn moving_to_a_cell_lets_go_of_the_target() {
        let aimed = || {
            let mut w = in_game();
            w.target_mon_map_id = Some(1);
            w.auto_attacking = true;
            w
        };
        let let_go = |w: &WorldState| w.target_mon_map_id.is_none() && !w.auto_attacking;

        // Also to the cell you are in.
        for to in ["r3%Left", "Enter%Spawn"] {
            let mut w = aimed();
            w.on_outgoing(&format!("%xt%zm%moveToCell%7%{to}%"), 2_000);
            assert!(let_go(&w), "{to}");
        }
        for packet in [
            "%xt%gtc%-1%r3%Left%",
            "%xt%dungeonMTC%-1%true%r3,Left%",
            "%xt%resTimed%-1%",
            "%xt%uotls%-1%questwalker%strFrame:r3,strPad:Left%",
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"uotls","unm":"questwalker","o":{"strFrame":"r3"}}}}"#,
        ] {
            let mut w = aimed();
            w.on_packet(&wire::parse(packet), 2_000);
            assert!(let_go(&w), "{packet}");
        }
        // Not for a walk within the cell.
        let mut w = aimed();
        w.on_packet(
            &wire::parse("%xt%uotls%-1%questwalker%strFrame:Enter,tx:100,ty:200%"),
            2_000,
        );
        assert!(!let_go(&w));

        // A targeted player is let go of when they leave the cell, not when they walk in it.
        let ally = json!({ "entID": 43, "strUsername": "Ally", "strFrame": "Enter",
            "intHP": 800, "intState": 1 });
        w.on_packet(&join(json!([me_leaf(), ally])), 3_000);
        w.target_player_uid = Some(43);
        w.on_packet(&wire::parse("%xt%uotls%-1%ally%tx:100,ty:200%"), 3_100);
        assert_eq!(w.target_player_uid, Some(43));
        w.on_packet(
            &wire::parse("%xt%uotls%-1%ally%strFrame:r2,strPad:Left%"),
            3_200,
        );
        assert_eq!(w.target_player_uid, None);
    }

    #[test]
    fn auras_already_on_show_in_the_hud_and_yours_stay_across_maps() {
        let mut w = in_game();
        let hud = |w: &WorldState, name: &str, now| {
            w.player_hud_auras
                .get(name)
                .into_iter()
                .flat_map(BTreeMap::values)
                .map(|a| (a.name.clone(), a.stacks, a.dur, a.end_ms - now, a.persist))
                .collect::<Vec<_>>()
        };
        w.on_packet(
            &json_packet(json!({ "cmd": "aura+", "tInf": "p:42",
                "auras": [{ "nam": "Sage Tonic", "val": 3 }] })),
            1_500,
        );
        // Monsters on the map, and you.
        let mut me = me_leaf();
        me["au"] = json!([
            ["Fate", "ict", 26.5, 1, 1, 900],
            ["Endless", "ice", 0, 3, 0],
            ["bad"]
        ]);
        let ally = json!({ "entID": 43, "strUsername": "Ally", "strFrame": "Enter" });
        w.on_packet(&join(json!([me, ally])), 2_000);
        assert_eq!(
            hud(&w, "questwalker", 2_000),
            [
                ("Endless".into(), 3, 0.0, -2_000, false),
                ("Fate".into(), 1, 900.0, 26_500, true),
            ]
        );
        assert_eq!(w.mon_hud_auras[&1]["rage"].stacks, 2);
        assert!(w.uo_tree["questwalker"].get("au").is_none());
        assert!(w.mon_tree[&1].get("au").is_none());
        // `leaf.auras` keeps yours and gets nothing from `au`.
        assert_eq!(w.aura_value("Self", "Sage Tonic", 2_000), 3.0);
        assert!(!w.has_any_active_aura("Self", "Fate", 2_000));

        // Someone coming into view; it replaces what was known of them.
        for (au, stacks) in [(4, 4), (5, 5)] {
            w.on_packet(
                &json_packet(json!({ "cmd": "auSnap", "unm": "Ally",
                    "au": [["Temporal Rift", "i", 6.5, au, 0, 30]] })),
                3_000,
            );
            assert_eq!(
                hud(&w, "ally", 3_000),
                [("Temporal Rift".into(), stacks, 30.0, 6_500, false)]
            );
        }
        w.on_packet(
            &json_packet(json!({ "cmd": "auSnap", "unm": "ally", "au": [] })),
            3_500,
        );
        assert!(hud(&w, "ally", 3_500).is_empty());
        w.on_packet(
            &json_packet(json!({ "cmd": "auSnap", "unm": "Stranger", "au": [] })),
            3_600,
        );
        assert!(!w.player_hud_auras.contains_key("stranger"));

        // Another login doesn't take them over.
        w.on_packet(
            &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
            4_000,
        );
        w.on_packet(&join(json!([me_leaf()])), 5_000);
        assert_eq!(w.aura_value("Self", "Sage Tonic", 5_000), 0.0);
    }

    #[test]
    fn skills_take_the_one_aimed_at_then_the_lowest_hp() {
        let ally = |uid: i64, hp: i64, frame: &str, state: i64| {
            json!({ "entID": uid, "strUsername": format!("Ally{uid}"), "strFrame": frame,
                "intHP": hp, "intState": state })
        };
        let mut w = in_game();
        w.on_packet(
            &join(json!([
                me_leaf(),
                ally(50, 700, "Enter", 1),
                ally(51, 300, "Enter", 2),
                ally(52, 100, "r2", 1),
                ally(53, 0, "Enter", 0),
                ally(54, 500, "Enter", 1),
            ])),
            1_000,
        );
        let mut cast = |target: Option<i64>, skill: Value| {
            w.active_skills = vec![Value::Null, skill];
            w.gcd_ts = 0;
            w.target_player_uid = target;
            let packet = w.use_skill(1, 1_000_000).expect("cast");
            packet
                .split('%')
                .nth(6)
                .unwrap_or_default()
                .replace("a1>p:", "")
        };
        let heal = |max: Value| json!({ "ref": "a1", "tgt": "f", "cd": 0, "tgtMax": max });
        assert_eq!(cast(None, heal(json!(7))), "42,51,54,50");
        assert_eq!(cast(None, heal(json!(3))), "42,51,54");
        assert_eq!(cast(Some(50), heal(json!(3))), "50,51,54");
        // A dead or absent target doesn't count.
        assert_eq!(cast(Some(53), heal(json!(2))), "42,51");
        assert_eq!(cast(Some(52), heal(json!(2))), "42,51");
        // One target without `tgtMax`.
        assert_eq!(cast(None, heal(Value::Null)), "42");
        assert_eq!(
            cast(None, json!({ "ref": "a1", "tgt": "f", "cd": 0 })),
            "42"
        );

        // `toggleAoe` counts while you have its aura.
        let toggled = json!({ "ref": "a1", "tgt": "f", "cd": 0, "tgtMax": 1,
            "toggleAoe": "Radiance", "toggleAoeLimit": 2 });
        assert_eq!(cast(None, toggled.clone()), "42");
        w.player_auras
            .insert("questwalker".into(), vec![json!({ "nam": "Radiance" })]);
        w.active_skills = vec![Value::Null, toggled];
        w.gcd_ts = 0;
        assert!(
            w.use_skill(1, 1_000_000)
                .is_some_and(|p| p.contains("a1>p:42,a1>p:51%"))
        );
    }

    #[test]
    fn stuns_and_mana_block_skills_as_in_the_client() {
        let mut w = in_game();
        w.active_skills = vec![json!({ "ref": "a1", "tgt": "s", "cd": 0, "mp": 15 })];
        for (cat, blocks) in [
            ("stun", true),
            ("stone", true),
            ("paralyze", true),
            ("Disable", true),
            ("dis abled", true),
            ("d", false),
        ] {
            w.player_auras.insert(
                "questwalker".into(),
                vec![json!({ "nam": "X", "cat": cat })],
            );
            assert_eq!(w.skill_usable(0, 5_000), !blocks, "{cat}");
        }
        w.player_auras.clear();
        // 15 * 0.9 = 13.5 costs 14; 15 * 0.95 = 14.25 costs 14.
        for (cmc, mp, enough) in [(0.9, 13, false), (0.9, 14, true), (0.95, 14, true)] {
            w.mana_cost_multiplier = cmc;
            w.uo_tree.get_mut("questwalker").unwrap()["intMP"] = json!(mp);
            assert_eq!(w.skill_usable(0, 5_000), enough, "{cmc} {mp}");
        }
    }

    #[test]
    fn another_potion_waits_for_the_last_ones_cooldown() {
        let mut w = in_game();
        w.active_skills = vec![Value::Null; 6];
        w.active_skills[5] =
            json!({ "ref": "i1", "tgt": "s", "cd": 10_000, "sArg1": "1749", "ts": 0 });
        assert!(w.use_skill(5, 100_000).is_some());
        let seia = json_packet(json!({ "cmd": "seia", "iRes": 1,
            "o": { "cd": 30_000, "tgt": "h", "range": 301 } }));
        w.on_packet(&seia, 104_000);
        // Ten seconds from the cast, as the potion used, not thirty as the one equipped.
        assert_eq!(w.active_skills[5]["cd"], 30_000);
        assert!(!w.skill_usable(5, 109_999));
        assert!(w.skill_usable(5, 110_000));
        // Equipped off cooldown, it is ready at once.
        w.on_packet(&seia, 120_000);
        assert!(w.skill_usable(5, 120_001));
        // Then its own cooldown counts.
        w.target_mon_map_id = Some(1);
        assert!(w.use_skill(5, 121_000).is_some());
        assert!(!w.skill_usable(5, 150_999));

        // A new class keeps the potion, ready, and not the class's empty slot.
        let class = json!({ "ref": "aa", "nam": "Auto Attack", "tgt": "h", "cd": 2000 });
        let slot = json!({ "ref": "i1", "nam": "Potions", "tgt": "f", "cd": 0 });
        for active in [json!([class, slot]), json!([class])] {
            w.active_skills[5]["ts"] = json!(121_000);
            w.on_packet(
                &json_packet(json!({ "cmd": "sAct", "actions": { "active": active } })),
                122_000,
            );
            assert_eq!(w.active_skills[5]["tgt"], "h");
            assert_eq!(w.active_skills[5]["sArg1"], "1749");
            assert!(w.skill_usable(5, 123_000));
        }

        // Nor does another login start with it, or with a party.
        w.party_id = 9;
        w.on_packet(
            &wire::parse("%xt%loginResponse%-1%true%42%Questwalker%"),
            130_000,
        );
        assert!(w.active_skills.is_empty());
        assert_eq!(w.party_id, -1);
    }

    #[test]
    fn an_equipped_potion_waits_for_the_server() {
        let equipped = || {
            let mut w = in_game();
            w.active_skills = vec![Value::Null; 6];
            w.active_skills[0] = json!({ "ref": "aa", "tgt": "s", "cd": 0 });
            w.active_skills[5] = json!({ "ref": "i1", "tgt": "s", "cd": 2_000, "ts": 0 });
            w.lock_potion(100_000);
            assert!(!w.skill_usable(5, 100_000));
            assert!(w.use_skill(5, 100_500).is_none());
            assert!(w.skill_usable(0, 100_500), "only the potion waits");
            w
        };
        // Without a reply it waits five seconds.
        let mut w = equipped();
        assert!(!w.skill_usable(5, 105_000));
        assert!(w.skill_usable(5, 105_001));
        assert!(w.potion_locked());
        assert!(w.use_skill(5, 105_001).is_some());
        assert!(!w.potion_locked());
        // The reply ends the wait, a refusal too, and so does a new class.
        for reply in [
            json!({ "cmd": "seia", "iRes": 1, "o": { "cd": 20_000, "tgt": "s" } }),
            json!({ "cmd": "seia", "iRes": 0 }),
            json!({ "cmd": "sAct", "actions": { "active": [] } }),
        ] {
            let mut w = equipped();
            w.on_packet(&json_packet(reply.clone()), 100_600);
            assert!(w.skill_usable(5, 100_601), "{reply}");
        }
        // Another login doesn't wait for the last one's.
        let mut w = equipped();
        w.on_disconnected("");
        assert!(!w.potion_locked());
        let mut w = equipped();
        let login = wire::parse("%xt%loginResponse%-1%true%42%Questwalker%");
        w.on_packet(&login, 100_700);
        assert!(!w.potion_locked());
    }

    #[test]
    fn a_refused_cast_never_starts_the_next_potions_cooldown() {
        let seia = json_packet(json!({ "cmd": "seia", "iRes": 1, "o": { "cd": 30_000 } }));
        let refuse = |w: &mut WorldState, slow_down: bool, now: i64| {
            if slow_down {
                w.refund_last_skill(now);
            } else {
                let act = w.action_id;
                w.on_packet(
                    &json_packet(json!({ "cmd": "sars", "cInf": "p:42", "a": [],
                        "actID": act, "iRes": 0 })),
                    now,
                );
            }
            // Past the wait after a slow-down, well within thirty seconds.
            assert!(w.skill_usable(5, now + 2_000), "slow down: {slow_down}");
        };
        for slow_down in [false, true] {
            let start = || {
                let mut w = in_game();
                w.active_skills = vec![Value::Null; 6];
                w.active_skills[5] = json!({ "ref": "i1", "tgt": "s", "cd": 2_000, "ts": 0 });
                assert!(w.use_skill(5, 100_000).is_some());
                w
            };
            // The first potion's second cast, refused after the next one was equipped.
            let mut w = start();
            assert!(w.use_skill(5, 103_000).is_some());
            w.on_packet(&seia, 103_100);
            refuse(&mut w, slow_down, 103_200);
            // The next potion's first cast.
            let mut w = start();
            w.on_packet(&seia, 101_000);
            assert!(w.use_skill(5, 103_000).is_some());
            refuse(&mut w, slow_down, 103_100);
        }
    }

    #[test]
    fn party_follows_joins_promotions_and_leaving() {
        let mut w = in_game();
        let party = |w: &WorldState| (w.party_owner.clone(), w.party_id, w.party_members.join(","));
        let none = (String::new(), -1, String::new());
        let mut on = |o: Value| {
            w.on_packet(&json_packet(o), 2_000);
            party(&w)
        };
        // Being invited or summoned joins nothing.
        assert_eq!(on(json!({ "cmd": "pi", "owner": "Ally", "pid": 9 })), none);
        assert_eq!(on(json!({ "cmd": "ps", "unm": "Ally" })), none);
        let joined = |owner: &str, members: &str| (owner.into(), 9, members.into());
        let pa =
            |owner: &str, ul: Value| json!({ "cmd": "pa", "owner": owner, "pid": 9, "ul": ul });
        assert_eq!(
            on(pa("Ally", json!(["Ally", "Questwalker"]))),
            joined("Ally", "ally")
        );
        // Later joins add to the party.
        assert_eq!(
            on(pa("Ally", json!(["Friend", "Ally"]))),
            joined("Ally", "ally,friend")
        );
        assert_eq!(
            on(json!({ "cmd": "ps", "unm": "Friend" })),
            joined("Ally", "ally,friend")
        );
        assert_eq!(
            on(json!({ "cmd": "pp", "owner": "Friend" })),
            joined("Friend", "ally,friend")
        );
        assert_eq!(
            on(json!({ "cmd": "pr", "owner": "Ally", "unm": "Friend", "typ": "l" })),
            joined("Ally", "ally")
        );
        assert_eq!(on(json!({ "cmd": "pc" })), none);
        on(pa("Ally", json!(["Ally"])));
        assert_eq!(
            on(json!({ "cmd": "pr", "owner": "Ally", "unm": "QUESTWALKER", "typ": "k" })),
            none
        );
    }

    #[test]
    fn turn_ins_stop_at_250_and_at_equipped_items() {
        let mut w = in_game();
        w.quest_tree.insert(
            "9".into(),
            json!({ "turnin": [{ "ItemID": 100, "iQty": 2 }] }),
        );
        for (owned, equipped, turn_ins) in [(1, 0, 0), (7, 0, 3), (900, 0, 250), (900, 1, 0)] {
            w.items = vec![json!({ "ItemID": 100, "iQty": owned, "bEquip": equipped })];
            assert_eq!(w.maximum_quest_turn_ins(9), turn_ins, "{owned} {equipped}");
        }
    }

    #[test]
    fn world_event_flash_call_args_match_events_as_json_contract() {
        let cases: &[(WorldEvent, &str, Value)] = &[
            (
                WorldEvent::MapLoaded {
                    map: "battleon".into(),
                },
                "mapLoaded",
                json!({ "map": "battleon" }),
            ),
            (
                WorldEvent::CellChanged { cell: "r2".into() },
                "cellChanged",
                json!({ "cell": "r2" }),
            ),
            (
                WorldEvent::Arrived { x: 250, y: 310 },
                "arrived",
                json!({ "x": 250, "y": 310 }),
            ),
            (
                WorldEvent::World { present: true },
                "world",
                json!({ "present": true }),
            ),
            (
                WorldEvent::Loading { shown: false },
                "loading",
                json!({ "shown": false }),
            ),
            (
                WorldEvent::Kicked { shown: true },
                "kicked",
                json!({ "shown": true }),
            ),
        ];
        for (ev, expected_name, expected_json) in cases {
            let (name, detail) = ev.flash_call_args();
            assert_eq!(name, *expected_name);
            let parsed: Value = serde_json::from_str(&detail).expect("valid JSON detail");
            assert_eq!(parsed, *expected_json);
        }

        // Verify packet transitions populate the matching event payloads.
        let mut w = WorldState::new();
        let login = wire::parse("%xt%loginResponse%-1%true%101%Questwalker%");
        assert_eq!(
            w.on_packet(&login, 1000),
            vec![WorldEvent::World { present: true }]
        );
        let area = wire::parse(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","areaId":42,"strMapName":"battleon","areaName":"battleon-1"}}}"#,
        );
        assert_eq!(
            w.on_packet(&area, 1100),
            vec![
                WorldEvent::MapLoaded {
                    map: "battleon".into()
                },
                WorldEvent::Loading { shown: false },
            ]
        );
        let gtc = wire::parse("%xt%gtc%42%r3%Left%");
        assert_eq!(
            w.on_packet(&gtc, 1200),
            vec![WorldEvent::CellChanged { cell: "r3".into() }]
        );
        let kicked = wire::parse("%xt%multiLoginWarning%-1%");
        assert_eq!(
            w.on_packet(&kicked, 1300),
            vec![WorldEvent::Kicked { shown: true }]
        );
        assert_eq!(
            w.on_disconnected("Connection has been lost."),
            vec![
                WorldEvent::Loading { shown: true },
                WorldEvent::World { present: false },
            ]
        );
    }

    #[test]
    fn exit_area_clears_target_player_uid_and_cross_cleans_maps() {
        let mut w = WorldState::new();
        w.connected = true;
        w.uid = 10;
        w.username = "Questwalker".into();

        // Case 1: full exitArea (uid + name) clears target_player_uid and auto_attacking.
        w.avatars
            .insert(20, json!({ "entID": 20, "strUsername": "Rival" }));
        w.uo_tree.insert(
            "rival".into(),
            json!({ "entID": 20, "strUsername": "Rival", "intHP": 1000 }),
        );
        w.target_player_uid = Some(20);
        w.auto_attacking = true;
        w.on_packet(&wire::parse("%xt%exitArea%-1%20%Rival%"), 1000);
        assert_eq!(w.target_player_uid, None);
        assert!(!w.auto_attacking);
        assert_eq!(path::resolve_path(&w, "world.myAvatar.target"), None);

        // If Rival later re-enters the map, target must stay cleared.
        w.avatars
            .insert(20, json!({ "entID": 20, "strUsername": "Rival" }));
        w.uo_tree.insert(
            "rival".into(),
            json!({ "entID": 20, "strUsername": "Rival", "intHP": 1000 }),
        );
        assert_eq!(path::resolve_path(&w, "world.myAvatar.target"), None);

        // Case 2: uid-only exitArea still removes uo_tree and clears target.
        w.target_player_uid = Some(20);
        w.auto_attacking = true;
        w.on_packet(&wire::parse("%xt%exitArea%-1%20%"), 1100);
        assert!(!w.avatars.contains_key(&20));
        assert!(!w.uo_tree.contains_key("rival"));
        assert_eq!(w.target_player_uid, None);
        assert!(!w.auto_attacking);

        // Case 3: name-only exitArea (uid 0) still removes avatars and clears target.
        w.avatars
            .insert(21, json!({ "entID": 21, "strUsername": "Duelist" }));
        w.uo_tree.insert(
            "duelist".into(),
            json!({ "entID": 21, "strUsername": "Duelist", "intHP": 900 }),
        );
        w.target_player_uid = Some(21);
        w.auto_attacking = true;
        w.on_packet(&wire::parse("%xt%exitArea%-1%0%Duelist%"), 1200);
        assert!(!w.avatars.contains_key(&21));
        assert!(!w.uo_tree.contains_key("duelist"));
        assert_eq!(w.target_player_uid, None);
        assert!(!w.auto_attacking);
    }
}
