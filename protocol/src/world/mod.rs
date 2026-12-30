//! In-memory AQW client state model (`WorldState`), kept in sync from SmartFoxServer packets.

mod area;
mod auras;
mod bank;
pub mod inv_cat;
mod inventory;
mod monsters;
pub mod path;
mod quests;
mod shop;
mod skills;

use crate::resume::LinkState;
use crate::wire::{self, Packet};
use inv_cat::{val_i64, val_str};
use monsters::project_target_summary;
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
    // Turu: the game's is 1900, set only when its 2 s `restTimer` ends, and `World.rest` does
    // nothing meanwhile. One lock for both, so that whoever waits for it can rest again.
    ("rest", 2000),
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
    /// Whether you stand in the map's cell, so the players in it are asked about.
    cell_ready: bool,
    /// The players whose data was asked for since joining the map, you among them.
    asked_players: BTreeSet<i64>,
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
    /// The ranges Infinite Range took the place of, by slot, to give back when it's turned off.
    active_ranges: skills::SavedRanges,
    passive_ranges: skills::SavedRanges,
    pub gcd_ts: i64,
    /// Unscaled global cooldown (the client's `world.GCDO`); see [`Self::effective_gcd_ms`].
    pub gcd_ms: i64,
    /// When the server last warned "Please slow down": non-auto skills hold from here for
    /// `gcd_ms` unscaled, or for the scaled cooldown when negative haste makes that longer.
    pub slow_down_ts: i64,
    pub base_haste: f64,
    pub mana_cost_multiplier: f64,
    /// The `actID` of the next cast (`World.actionID`): from 0 to 250, then 0 again.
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
            cell_ready: false,
            asked_players: BTreeSet::new(),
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
            active_ranges: BTreeMap::new(),
            passive_ranges: BTreeMap::new(),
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
        self.forget_asked_players();
        self.monsters.clear();
        self.mon_def.clear();
        self.mon_tree.clear();
        self.player_auras.clear();
        self.mon_auras.clear();
        self.player_hud_auras.clear();
        self.mon_hud_auras.clear();
        self.clear_skills();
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
        self.expire_skill_locks(now_ms);
        let events = match packet {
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
        };
        self.unlock_skills_if_dead();
        events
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
            "loginResponse" => self.on_login_response(args, &mut events),
            "uotls" => self.on_uotls_xt(args, &mut events),
            "mtls" => self.on_mtls_xt(args),
            "respawnMon" => self.on_respawn_mon(args),
            "spcs" => self.on_spcs(args),
            "gtc" => self.on_gtc(args, &mut events),
            "resTimed" => self.on_res_timed(args, &mut events),
            "dungeonMTC" => self.on_dungeon_mtc(args, &mut events),
            "exitArea" => self.on_exit_area(args),
            "multiLoginWarning" => {
                self.kicked = true;
                self.active_modal_message =
                    "Your account has been logged in from another location.".into();
                events.push(WorldEvent::Kicked { shown: true });
            }
            "gMOTD" => self.on_guild_motd(args.first().map(|motd| json!(motd))),
            "server" | "warning" => {
                let text = args.join(" ");
                if wire::is_slow_down(&text) {
                    self.refund_last_skill(now_ms);
                }
                if cmd == "warning" {
                    self.link.answered_all(now_ms);
                }
            }
            _ => {}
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
            Some("moveToArea") => self.on_move_to_area(room, data, now_ms, &mut events),
            Some("uotls") => self.on_uotls_json(data, &mut events),
            Some("auSnap") => self.on_au_snap(data, now_ms),
            Some("mtls") => self.on_mtls_json(data),
            Some("initUserData") => self.on_init_user_data(data),
            Some("initUserDatas") => self.on_init_user_datas(data),
            Some("stu") => self.on_stu(data),
            Some("loadFactions") => self.on_load_factions(data),
            Some("addFaction") => self.on_add_faction(data),
            Some("seia") => self.on_seia(data, now_ms),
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
            Some("loadInventoryBig") => self.on_load_inventory_big(data),
            Some("initInventory") => self.on_init_inventory(data),
            Some("loadHouseInventory") => self.on_load_house_inventory(data),
            Some("loadBank") => self.on_load_bank(data),
            Some("loadShop") => self.on_load_shop(data),
            Some("loadHairShop") => self.on_load_hair_shop(data),
            Some("getQuests") | Some("getQuests2") => self.on_get_quests(data),
            Some("acceptQuest") => self.on_accept_quest(data),
            Some("ccqr") => self.on_ccqr(data),
            Some("updateQuest") => self.on_update_quest(data),
            Some("dropItem") => self.on_drop_item(data),
            Some("getDrop") => self.on_get_drop(data),
            Some("addItems") => {
                self.link.answered("getMapItem", now_ms);
                self.apply_item_grants(data);
            }
            Some("forceAddItem") => self.apply_item_grants(data),
            Some("powerGem") => self.on_power_gem(data),
            Some("Wheel") => self.on_wheel(data),
            Some(cmd @ ("buyBagSlots" | "buyBankSlots" | "buyHouseSlots" | "buyLoadoutSlots")) => {
                self.on_buy_slots(cmd, data)
            }
            Some("getAdReward") => self.on_ad_reward(data),
            Some("genderSwap") => self.on_gender_swap(data),
            Some("turnIn") => self.on_turn_in(data),
            Some("enhanceItemShop") | Some("enhanceItemLocal") => self.on_enhance_item(data),
            Some("buyItem") => self.on_buy_item(data, now_ms),
            Some(cmd @ ("xpboost" | "gboost" | "repboost" | "cpboost")) => self.on_boost(cmd, data),
            Some("sellItem") => self.on_sell_item(data, now_ms),
            Some("removeItem") => self.on_remove_item(data),
            Some("bankFromInv") => self.on_bank_from_inv(data),
            Some("bankToInv") => self.on_bank_to_inv(data),
            Some("bankSwapInv") => self.on_bank_swap_inv(data),
            Some("equipItem") => self.on_equip_item(data, true),
            Some("unequipItem") => self.on_equip_item(data, false),
            Some("updateClass") => self.on_update_class(data),
            Some("addGoldExp") => self.on_add_gold_exp(data),
            Some("levelUp") => self.on_level_up(data),
            Some("setAchievement") => self.on_set_achievement(data),
            Some("balance") => self.on_balance(data),
            Some("loadPrefs") => self.on_load_prefs(data),
            Some("updateGuild") => self.set_my_guild(data.get("guild")),
            Some("ga") => self.on_guild_add(data),
            Some("gr" | "guildDelete") => self.on_guild_remove(data),
            Some("gc") => self.on_guild_create(data),
            Some("gMOTD") => self.on_guild_motd(data.pointer("/MOTD/0").cloned()),
            // `pi` (an invite), `ps` (a summon) and `pd` (declined) only ask or tell the player.
            Some("pa") => self.on_party_add(data),
            Some("pr") => self.on_party_remove(data),
            Some("pp") => self.set_party_owner(data),
            Some("pc") => self.leave_party(),
            _ => {}
        }
        events
    }

    /// `loginResponse`: whether the game server let you in.
    fn on_login_response(&mut self, args: &[String], events: &mut Vec<WorldEvent>) {
        if args.first().map(String::as_str) == Some("true") {
            self.uid = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            if let Some(name) = args.get(2).filter(|s| !s.is_empty()) {
                self.username = name.clone();
            }
            self.connected = true;
            // A login that was reset before its inventory came may not have gone through
            // `on_disconnected`: nothing of that session's may carry over.
            self.uo_tree.clear();
            self.forget_asked_players();
            self.player_auras.clear();
            self.player_hud_auras.clear();
            self.clear_skills();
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

    /// `loadPrefs`.
    fn on_load_prefs(&mut self, data: &Value) {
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

/// Whether the server did what you asked: `bSuccess` or `bitSuccess`, yes for a reply with neither.
fn reply_ok(data: &Value) -> bool {
    data.get("bSuccess")
        .or_else(|| data.get("bitSuccess"))
        .is_none_or(|v| val_i64(Some(v)) != 0)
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
