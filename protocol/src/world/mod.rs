//! In-memory AQW client state model (`WorldState`), kept in sync from SmartFoxServer packets.

mod area;
mod auras;
pub mod inv_cat;
mod inventory;
mod monsters;
pub mod path;
mod quests;
mod skills;

use crate::resume::LinkState;
use crate::wire::{self, Packet};
use inv_cat::{val_i64, val_str};
use inventory::{build_eqp_entry, ensure_eqp_map, push_or_merge_item, sync_item_ienh};
use monsters::project_target_summary;
use quests::quest_string_key_and_offset;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub use auras::HudAura;
pub use monsters::MAX_AGGRO_TARGETS;
pub use skills::INFINITE_RANGE;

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

    /// Whether `World.lock[key]` is currently on cooldown at `now_ms`.
    #[must_use]
    pub fn is_action_locked(&self, key: &str, now_ms: i64) -> bool {
        self.locks.get(key).is_some_and(|lock| {
            lock.ts > 0 && lock.cd > 0 && now_ms >= lock.ts && now_ms - lock.ts < lock.cd
        })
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

    /// Returns whether the player's email is verified (`intActivationFlag == 5`,
    /// `world.myAvatar.isEmailVerified()`).
    #[must_use]
    pub fn is_email_verified(&self) -> bool {
        val_i64(self.my_obj_data.get("intActivationFlag")) == 5
    }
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

#[cfg(test)]
mod tests;
