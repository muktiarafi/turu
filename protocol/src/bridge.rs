//! [`ProtocolHost`]: implements [`turu_bot::host::FlashHost`] over [`WorldState`] and a
//! [`PacketSink`] (live SmartFoxServer [`crate::socket::Session`] or a test/tape sink).

use crate::swf_meta::DEFAULT_MAP_WAIT_TIMEOUT;
use crate::wire::{self, Packet};
use crate::world::{WorldEvent, WorldState, inv_cat, path};
use crate::{Clock, SystemClock};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use turu_bot::host::{FlashArg, FlashHost, HostError};

/// Every callback `host/as3/turu/host/*.as` exposes (68 total), enforced by
/// `protocol/tests/parity.rs`.
pub const CALLBACKS: &[&str] = &[
    // Items.as (8)
    "hasInventoryCategories",
    "inventoryBagUsedSlots",
    "inventoryHasSpaceFor",
    "isFavoriteItem",
    "getUnmetPurchaseRequirements",
    "buyItemByName",
    "buyItemByID",
    "rejectExcept",
    // Auras.as (7)
    "GetPlayerAura",
    "GetMonsterAuraByID",
    "GetMonsterAuraByName",
    "GetAuraSnapshots",
    "GetAurasValue",
    "HasAnyActiveAura",
    "GetAuraIcon",
    // Main.as (5)
    "loadClient",
    "setBackgroundValues",
    "hostInfo",
    "setPacketCapture",
    "catchPackets",
    // Levers.as (1)
    "setLever",
    // Options.as (6)
    "disableDeathAd",
    "killLag",
    "skipCutscenes",
    "modEnable",
    "modDisable",
    "keepWalkSpeed",
    // World.as (9)
    "isLoggedIn",
    "isKicked",
    "gender",
    "getAvatar",
    "getActiveModalMessage",
    "questStates",
    "walkTo",
    "jumpCorrectRoom",
    "sendClientPacket",
    // GameCalls.as (13)
    "isNull",
    "getGameObject",
    "getGameObjectS",
    "getGameObjectKey",
    "getArrayObject",
    "selectArrayObjects",
    "selectArrayObjectsWhere",
    "getMany",
    "setGameObject",
    "setGameObjectKey",
    "deleteGameObjectKey",
    "callGameFunction",
    "callGameFunction0",
    // Servers.as (6)
    "clickServer",
    "connectToServer",
    "killLoginModals",
    "resetConnectionState",
    "loadPolicyFile",
    "loadPolicyFiles",
    // Events.as (1)
    "setFrameReport",
    // Combat.as (12)
    "availableMonsters",
    "getMonsters",
    "getTargetMonster",
    "canUseSkill",
    "snapshot",
    "attackMonsterName",
    "attackMonsterID",
    "attackPlayer",
    "untargetSelf",
    "useSkill",
    "infiniteRange",
    "magnetize",
];

/// Outbound transport actions produced by [`ProtocolHost`] callbacks.
pub trait PacketSink: Send + Sync {
    fn send_packet(&self, packet: String);
    /// Injects a synthetic server-to-client packet. Returns `true` if the sink owns applying it
    /// to `WorldState` (live `Session` runs its synchronous packet hook), or `false` if
    /// [`ProtocolHost`] should apply it directly (offline/test sinks).
    fn inject_client_packet(&self, packet: String) -> bool;
    fn set_aggro_enabled(&self, _enabled: bool) {}
    fn on_world_events(&self, _events: &[WorldEvent]) {}
    fn on_login_requested(&self, _username: String, _password: String) {}
    fn on_connect_server(&self, _server: Value) {}
    fn on_logout_requested(&self) {}
    fn on_reset_connection(&self) {}
    fn on_start(&self) {}
    fn on_load_client(&self) {}
    fn load_map_meta(&self, _map_name: &str, _file_name: &str) {}
    fn wait_for_map_meta(&self, _file_name: &str, _timeout: Duration) {}
    fn loaded_swf(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
}

/// No-op / recording sink for offline tests and tape-replay parity checks.
#[derive(Debug, Default)]
pub struct RecordingSink {
    pub sent: Mutex<Vec<String>>,
    pub injected: Mutex<Vec<String>>,
    pub events: Mutex<Vec<WorldEvent>>,
    pub loaded_maps: Mutex<Vec<(String, String)>>,
    pub waited_maps: Mutex<Vec<String>>,
    pub aggro_enabled: Mutex<Vec<bool>>,
    pub connects: Mutex<Vec<Value>>,
}

impl PacketSink for RecordingSink {
    fn send_packet(&self, packet: String) {
        self.sent.lock().push(packet);
    }

    fn inject_client_packet(&self, packet: String) -> bool {
        self.injected.lock().push(packet);
        false
    }

    fn on_connect_server(&self, server: Value) {
        self.connects.lock().push(server);
    }

    fn set_aggro_enabled(&self, enabled: bool) {
        self.aggro_enabled.lock().push(enabled);
    }

    fn on_world_events(&self, events: &[WorldEvent]) {
        self.events.lock().extend(events.iter().cloned());
    }

    fn load_map_meta(&self, map_name: &str, file_name: &str) {
        self.loaded_maps
            .lock()
            .push((map_name.to_owned(), file_name.to_owned()));
    }

    fn wait_for_map_meta(&self, file_name: &str, _timeout: Duration) {
        self.waited_maps.lock().push(file_name.to_owned());
    }
}

/// Revision-keyed JSON cache for large reads (`items`, `tempitems`, `houseitems`, `bank`,
/// `questTree`, `shopinfo`).
#[derive(Default)]
struct ReadCache {
    entries: HashMap<String, (u64, String)>,
}

/// Flashless implementation of [`turu_bot::host::FlashHost`].
pub struct ProtocolHost {
    world: Arc<RwLock<WorldState>>,
    clock: Arc<dyn Clock>,
    sink: Arc<dyn PacketSink>,
    cache: Mutex<ReadCache>,
    loaded_swfs: RwLock<BTreeMap<String, Vec<u8>>>,
}

impl std::fmt::Debug for ProtocolHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtocolHost").finish_non_exhaustive()
    }
}

impl ProtocolHost {
    pub fn new(sink: Arc<dyn PacketSink>) -> Self {
        Self::with_clock(sink, Arc::new(SystemClock))
    }

    pub fn with_clock(sink: Arc<dyn PacketSink>, clock: Arc<dyn Clock>) -> Self {
        Self::with_world_and_clock(Arc::new(RwLock::new(WorldState::new())), sink, clock)
    }

    pub fn with_world_and_clock(
        world: Arc<RwLock<WorldState>>,
        sink: Arc<dyn PacketSink>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            world,
            clock,
            sink,
            cache: Mutex::new(ReadCache::default()),
            loaded_swfs: RwLock::new(BTreeMap::new()),
        }
    }

    /// Starts the startup handshake (`Bot::on_flash_call("requestLoadGame", &[])`).
    pub fn start(&self) {
        self.sink.on_start();
    }

    /// Waits for in-flight map SWF metadata if `map_labels` is empty and a map file is active.
    /// Always runs outside any `WorldState` lock.
    fn maybe_wait_for_map_meta(&self) {
        let pending_file = {
            let w = self.world.read();
            if w.map_labels.is_empty() && !w.str_map_file_name.is_empty() {
                Some(w.str_map_file_name.clone())
            } else {
                None
            }
        };
        if let Some(file_name) = pending_file {
            self.sink
                .wait_for_map_meta(&file_name, DEFAULT_MAP_WAIT_TIMEOUT);
        }
    }

    pub fn world(&self) -> &Arc<RwLock<WorldState>> {
        &self.world
    }

    /// Applies an inbound SmartFoxServer [`Packet`] to `WorldState` and emits any wake events
    /// **after** releasing the write lock.
    pub fn apply_packet(&self, packet: &Packet) {
        let now = self.clock.now_ms();
        let events = {
            let mut w = self.world.write();
            w.on_packet(packet, now)
        };
        if !events.is_empty() {
            self.sink.on_world_events(&events);
        }
    }

    /// Applies an outbound `%xt%zm%...` packet to `WorldState`.
    pub fn apply_outgoing(&self, msg: &str) {
        let now = self.clock.now_ms();
        self.world.write().on_outgoing(msg, now);
    }

    /// Marks the session disconnected and notifies wake listeners.
    pub fn apply_disconnected(&self, reason: &str) {
        let events = {
            let mut w = self.world.write();
            w.on_disconnected(reason)
        };
        if !events.is_empty() {
            self.sink.on_world_events(&events);
        }
    }

    /// Caches an uncompressed map SWF (for `FlashHost::loaded_swf` and `/map?items=1`).
    pub fn insert_loaded_swf(&self, path: String, swf_bytes: Vec<u8>) {
        self.loaded_swfs.write().insert(path, swf_bytes);
    }

    fn rev_for_path(w: &WorldState, path_str: &str) -> Option<u64> {
        match path_str {
            "world.myAvatar.items" | "world.myAvatar.items.length" => Some(w.rev_items),
            "world.myAvatar.tempitems" => Some(w.rev_temp),
            "world.myAvatar.houseitems" => Some(w.rev_house),
            "world.bankinfo.items" => Some(w.rev_bank),
            "world.questTree" => Some(w.rev_quests),
            "world.shopinfo" => Some(w.rev_shop),
            "world.map.currentScene.labels" => Some(w.rev_map),
            _ => None,
        }
    }

    fn get_game_object(&self, path_str: &str) -> String {
        if path_str.starts_with("world.map.currentScene") {
            self.maybe_wait_for_map_meta();
        }
        let w = self.world.read();
        let rev = Self::rev_for_path(&w, path_str);
        if let Some(rev) = rev {
            let cache = self.cache.lock();
            if let Some((cached_rev, cached_json)) = cache.entries.get(path_str)
                && *cached_rev == rev
            {
                return cached_json.clone();
            }
        }
        let result = match path::resolve_path(&w, path_str) {
            Some(v) => v.to_string(),
            None => "null".into(),
        };
        if let Some(rev) = rev {
            self.cache
                .lock()
                .entries
                .insert(path_str.to_owned(), (rev, result.clone()));
        }
        result
    }

    fn call_game_function(&self, fn_path: &str, args: &[FlashArg]) -> String {
        let now = self.clock.now_ms();
        match fn_path {
            "world.myAvatar.pMC.artLoaded" => {
                return self.world.read().art_loaded.to_string();
            }
            "world.isQuestInProgress" => {
                let id = arg_i64(args, 0);
                return self.world.read().is_quest_in_progress(id).to_string();
            }
            "world.getQuestValue" => {
                let slot = arg_i64(args, 0);
                return self.world.read().quest_value(slot).to_string();
            }
            "world.getAchievement" => {
                let field = arg_str(args, 0);
                let index = arg_i64_or(args, 1, -1);
                return self.world.read().achievement(&field, index).to_string();
            }
            "world.myAvatar.getCPByID" => {
                let item_id = arg_i64(args, 0);
                return self.world.read().cp_by_id(item_id).to_string();
            }
            "world.myAvatar.getRep" => {
                let faction_id = arg_i64(args, 0);
                return self.world.read().faction_rep(faction_id).to_string();
            }
            "world.myAvatar.isEmailVerified" => {
                return self.world.read().is_email_verified().to_string();
            }
            "world.testAction" => {
                if let Some(action) = parse_json_arg(args, 0) {
                    let skill_ref = inv_cat::val_str(action.get("ref"));
                    if !skill_ref.is_empty() {
                        let pkt = {
                            let mut w = self.world.write();
                            let slot = match skill_ref {
                                "aa" => Some(0),
                                "a1" => Some(1),
                                "a2" => Some(2),
                                "a3" => Some(3),
                                "a4" => Some(4),
                                "i1" => Some(5),
                                other => w
                                    .active_skills
                                    .iter()
                                    .position(|s| inv_cat::val_str(s.get("ref")) == other),
                            };
                            slot.and_then(|s| w.use_skill(s, now))
                        };
                        if let Some(pkt) = pkt {
                            self.sink.send_packet(pkt);
                        }
                    }
                }
                return "null".into();
            }
            "world.loadHouseInventory" => {
                let pkt = {
                    let mut w = self.world.write();
                    if w.connected && w.cur_room > 0 && w.uid > 0 {
                        let uid_s = w.uid.to_string();
                        let pkt = wire::xt("retrieveInventory", &[uid_s.as_str()], w.cur_room);
                        w.on_outgoing(&pkt, now);
                        Some(pkt)
                    } else {
                        None
                    }
                };
                if let Some(pkt) = pkt {
                    self.sink.send_packet(pkt);
                }
                return "null".into();
            }
            "world.loadMap" => {
                let raw_path = arg_str(args, 0);
                if let Some(clean_file) = crate::swf_meta::sanitize_map_file_name(&raw_path) {
                    let map_name = {
                        let mut w = self.world.write();
                        w.str_map_file_name = clean_file.clone();
                        w.map_labels.clear();
                        w.map_pads.clear();
                        w.rev_map = w.rev_map.wrapping_add(1);
                        w.str_map_name.clone()
                    };
                    self.sink.load_map_meta(&map_name, &clean_file);
                    self.sink
                        .wait_for_map_meta(&clean_file, DEFAULT_MAP_WAIT_TIMEOUT);
                }
                return "null".into();
            }
            "world.myAvatar.addItem" => {
                if let Some(item) = parse_json_arg(args, 0) {
                    self.world.write().add_item(&item);
                }
                return "null".into();
            }
            "world.maximumQuestTurnIns" => {
                let id = arg_i64(args, 0);
                return self.world.read().maximum_quest_turn_ins(id).to_string();
            }
            "loaderInfo.applicationDomain.hasDefinition" => {
                let name = arg_str(args, 0);
                let has = matches!(name.as_ref(), "InvCat" | "liteAssets.draw.FavStore");
                return has.to_string();
            }
            "loaderInfo.applicationDomain.getDefinition" => {
                let name = arg_str(args, 0);
                if name == "InvCat" {
                    let misc_slots = self.world.read().misc_slots;
                    return json!({
                        "MISC_SLOTS": misc_slots,
                        "MISC_TYPES": inv_cat::MISC_TYPES,
                    })
                    .to_string();
                }
                return "null".into();
            }
            "sfc.sendString" | "sfc.sendJson" => {
                let pkt = arg_str(args, 0);
                if !pkt.is_empty() {
                    {
                        let mut w = self.world.write();
                        if !w.link.request_raw(&pkt, now) {
                            return "null".into();
                        }
                        w.on_outgoing(&pkt, now);
                    }
                    self.sink.send_packet(pkt.into_owned());
                }
                return "null".into();
            }
            "world.moveToCell" => {
                let cell = arg_str(args, 0);
                let pad = arg_str_or(args, 1, "Spawn");
                let (pkt, events) = {
                    let mut w = self.world.write();
                    let pkt = wire::xt("moveToCell", &[cell.as_ref(), pad.as_ref()], w.cur_room);
                    let changed = w.str_frame != cell;
                    w.on_outgoing(&pkt, now);
                    let events = if changed {
                        vec![WorldEvent::CellChanged {
                            cell: w.str_frame.clone(),
                        }]
                    } else {
                        Vec::new()
                    };
                    (pkt, events)
                };
                self.sink.send_packet(pkt);
                if !events.is_empty() {
                    self.sink.on_world_events(&events);
                }
                return "null".into();
            }
            "world.goto" => {
                let target = arg_str(args, 0);
                let pkt = self.world.write().prepare_goto(&target, now);
                if let Some(pkt) = pkt {
                    self.sink.send_packet(pkt);
                }
                return "null".into();
            }
            "world.rest" => {
                let pkt = {
                    let mut w = self.world.write();
                    let pkt = wire::xt("restRequest", &[], w.cur_room);
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.cancelTarget" => {
                let mut w = self.world.write();
                w.clear_target();
                return "null".into();
            }
            "world.cancelAutoAttack" => {
                self.world.write().auto_attacking = false;
                return "null".into();
            }
            "world.exitCombat" => {
                let mut w = self.world.write();
                w.clear_target();
                let room = w.cur_room;
                let cell = w.str_frame.clone();
                let pad = w.str_pad.clone();
                drop(w);
                let pkt = wire::xt("moveToCell", &[cell.as_str(), pad.as_str()], room);
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.showQuests" => {
                let raw = arg_str(args, 0);
                let ids: Vec<String> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| s.parse::<i64>().is_ok_and(|id| id > 0))
                    .map(str::to_owned)
                    .collect();
                if !ids.is_empty() {
                    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                    let pkt = {
                        let mut w = self.world.write();
                        let pkt = wire::xt("getQuests", &refs, w.cur_room);
                        w.on_outgoing(&pkt, now);
                        pkt
                    };
                    self.sink.send_packet(pkt);
                }
                return "null".into();
            }
            "world.acceptQuest" => {
                let id_num = arg_i64(args, 0);
                let id = id_num.to_string();
                let pkt = {
                    let mut w = self.world.write();
                    // Match `Game*.swf`: calling `acceptQuest` for a quest already in progress is
                    // a no-op and sends no duplicate packet.
                    if w.is_quest_in_progress(id_num) {
                        return "null".into();
                    }
                    let pkt = wire::xt("acceptQuest", &[id.as_str()], w.cur_room);
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.abandonQuest" => {
                let id = arg_i64(args, 0);
                let mut w = self.world.write();
                w.accepted_quests.remove(&id);
                if let Some(q) = w.quest_tree.get_mut(&id.to_string())
                    && let Some(obj) = q.as_object_mut()
                {
                    obj.remove("status");
                }
                w.rev_quests += 1;
                return "null".into();
            }
            "world.getQuests" => {
                let ids: Vec<String> = args
                    .iter()
                    .filter_map(|a| match a {
                        FlashArg::Number(n) if n.is_finite() => Some((*n as i64).to_string()),
                        FlashArg::String(s) if !s.is_empty() => Some(s.clone()),
                        FlashArg::List(list) => {
                            let joined: Vec<String> = list
                                .iter()
                                .filter_map(|x| match x {
                                    FlashArg::Number(n) if n.is_finite() => {
                                        Some((*n as i64).to_string())
                                    }
                                    FlashArg::String(s) => Some(s.clone()),
                                    _ => None,
                                })
                                .collect();
                            (!joined.is_empty()).then(|| joined.join("%"))
                        }
                        _ => None,
                    })
                    .collect();
                if !ids.is_empty() {
                    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                    let pkt = {
                        let mut w = self.world.write();
                        let pkt = wire::xt("getQuests", &refs, w.cur_room);
                        w.on_outgoing(&pkt, now);
                        pkt
                    };
                    self.sink.send_packet(pkt);
                }
                return "null".into();
            }
            "world.tryQuestComplete" => {
                let qid = arg_i64(args, 0).to_string();
                let item_id = arg_i64_or(args, 1, -1).to_string();
                let special = if arg_bool(args, 2) { "true" } else { "false" };
                let qty = arg_i64_or(args, 3, 1).max(1).to_string();
                let pkt = {
                    let mut w = self.world.write();
                    let pkt = wire::xt(
                        "tryQuestComplete",
                        &[qid.as_str(), item_id.as_str(), special, qty.as_str(), "wvz"],
                        w.cur_room,
                    );
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.getMapItem" => {
                let id = arg_i64(args, 0).to_string();
                let pkt = {
                    let mut w = self.world.write();
                    let pkt = wire::xt("getMapItem", &[id.as_str()], w.cur_room);
                    if !w.link.request(&pkt, now) {
                        return "null".into();
                    }
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.sendLoadShopRequest" => {
                let id = arg_i64(args, 0).to_string();
                let pkt = {
                    let mut w = self.world.write();
                    let pkt = wire::xt("loadShop", &[id.as_str()], w.cur_room);
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.sendLoadHairShopRequest" => {
                let id = arg_i64(args, 0).to_string();
                let pkt = {
                    let mut w = self.world.write();
                    let pkt = wire::xt("loadHairShop", &[id.as_str()], w.cur_room);
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.sendLoadBankRequest" => {
                let pkt = {
                    let mut w = self.world.write();
                    if w.popup_label.is_empty() {
                        w.popup_label = "Init".into();
                    }
                    let pkt = wire::xt("loadBank", &["All"], w.cur_room);
                    w.on_outgoing(&pkt, now);
                    pkt
                };
                self.sink.send_packet(pkt);
                return "null".into();
            }
            "world.toggleBank" => {
                let mut w = self.world.write();
                w.popup_label = if w.popup_label == "Bank" {
                    String::new()
                } else if w.bank_loaded {
                    "Bank".into()
                } else {
                    "Init".into()
                };
                return "null".into();
            }
            "world.equipUseableItem" => {
                if let Some(item) = parse_json_arg(args, 0) {
                    let item_id = inv_cat::val_i64(item.get("ItemID"));
                    if item_id > 0 {
                        let pkt = {
                            let mut w = self.world.write();
                            let arg_s_link = inv_cat::val_str(item.get("sLink")).to_owned();
                            let arg_s_meta = inv_cat::val_str(item.get("sMeta")).to_owned();
                            let cooling = w.potion_cooldown(now);
                            let mut skill = item;
                            if let Some(obj) = skill.as_object_mut() {
                                let name_lower = inv_cat::val_str(obj.get("sName")).to_lowercase();
                                let default_tgt = if name_lower.contains("enrage") {
                                    "h"
                                } else {
                                    "s"
                                };
                                obj.insert("ref".into(), Value::String("i1".into()));
                                obj.insert("sArg1".into(), Value::String(item_id.to_string()));
                                obj.entry("tgt".to_owned())
                                    .or_insert_with(|| Value::String(default_tgt.into()));
                                if let Some((ts, cd)) = cooling {
                                    obj.insert("ts".into(), json!(ts));
                                    obj.insert("OldCD".into(), json!(cd));
                                } else {
                                    obj.insert("ts".into(), json!(0));
                                    obj.remove("OldCD");
                                }
                                obj.entry("isOK".to_owned()).or_insert_with(|| json!(true));
                                obj.entry("cd".to_owned()).or_insert_with(|| json!(2000));
                            }
                            w.set_potion_skill(skill);
                            if cooling.is_none() {
                                w.clear_skill_tracking(5);
                            }
                            w.keep_infinite_range();
                            // AQW's `World.equipUseableItem` marks the consumable `bEquip = 1`
                            // locally and sends `%xt%zm%geia%<room>%<sLink>%<sMeta>%<ItemID>%`
                            // to bind it to action slot `i1`.
                            let mut s_link = String::new();
                            let mut s_meta = String::new();
                            for it in &mut w.items {
                                let id = inv_cat::val_i64(it.get("ItemID"));
                                if let Some(obj) = it.as_object_mut() {
                                    let is_usable = inv_cat::val_str(obj.get("sType"))
                                        .eq_ignore_ascii_case("Item")
                                        && !inv_cat::val_str(obj.get("sLink"))
                                            .eq_ignore_ascii_case("none");
                                    if id == item_id {
                                        obj.insert("bEquip".into(), json!(1));
                                        s_link = inv_cat::val_str(obj.get("sLink")).to_owned();
                                        s_meta = inv_cat::val_str(obj.get("sMeta")).to_owned();
                                    } else if is_usable && inv_cat::val_i64(obj.get("bEquip")) != 0
                                    {
                                        obj.insert("bEquip".into(), json!(0));
                                    }
                                }
                            }
                            if s_link.is_empty() {
                                s_link = arg_s_link;
                                s_meta = arg_s_meta;
                            }
                            w.rev_items += 1;
                            let id_s = item_id.to_string();
                            let pkt = if !s_link.is_empty() && !s_link.eq_ignore_ascii_case("none")
                            {
                                w.lock_potion(now);
                                wire::xt(
                                    "geia",
                                    &[s_link.as_str(), s_meta.as_str(), id_s.as_str()],
                                    w.cur_room,
                                )
                            } else {
                                wire::xt("equipItem", &[id_s.as_str()], w.cur_room)
                            };
                            w.on_outgoing(&pkt, now);
                            pkt
                        };
                        self.sink.send_packet(pkt);
                    }
                }
                return "null".into();
            }
            "world.reloadCurrentMap" => {
                let pkt = {
                    let mut w = self.world.write();
                    if w.str_area_name.is_empty() {
                        None
                    } else {
                        let pkt = wire::xt(
                            "cmd",
                            &["tfer", w.username.as_str(), w.str_area_name.as_str()],
                            w.cur_room,
                        );
                        w.on_outgoing(&pkt, now);
                        Some(pkt)
                    }
                };
                if let Some(pkt) = pkt {
                    self.sink.send_packet(pkt);
                }
                return "null".into();
            }
            "world.setSpawnPoint" => {
                let cell = arg_str(args, 0);
                let pad = arg_str(args, 1);
                if !cell.is_empty() && !pad.is_empty() {
                    self.world.write().spawn_point = (cell.into_owned(), pad.into_owned());
                }
                return "null".into();
            }
            "sfc.disconnect" => {
                self.sink.on_logout_requested();
                self.apply_disconnected("disconnected");
                return "null".into();
            }
            "world.toggleMonsters" => {
                let mut w = self.world.write();
                w.monsters_hidden = !w.monsters_hidden;
                return "null".into();
            }
            "login" => {
                let user = arg_str(args, 0);
                let pass = arg_str(args, 1);
                self.sink
                    .on_login_requested(user.into_owned(), pass.into_owned());
                return "null".into();
            }
            "logout" => {
                let room = self.world.read().cur_room;
                self.sink.send_packet(wire::xt("cmd", &["logout"], room));
                self.sink.on_logout_requested();
                return "null".into();
            }
            "connectTo" => {
                if let Some(first) = args.first() {
                    let server_val = match first {
                        FlashArg::String(ip) => {
                            let port = arg_i64_or(args, 1, 5588);
                            let name = self
                                .world
                                .read()
                                .servers
                                .iter()
                                .find(|s| inv_cat::val_str(s.get("sIP")) == ip)
                                .map(|s| inv_cat::val_str(s.get("sName")).to_owned())
                                .unwrap_or_default();
                            json!({ "sName": name, "sIP": ip, "iPort": port })
                        }
                        other => flash_arg_to_json(other),
                    };
                    self.world.write().set_server(server_val.clone());
                    self.sink.on_connect_server(server_val);
                }
                return "null".into();
            }
            "gotoAndPlay" => {
                if arg_str(args, 0).eq_ignore_ascii_case("Login") {
                    let mut w = self.world.write();
                    w.mc_login_visible = true;
                    w.conn_detail_visible = false;
                }
                return "null".into();
            }
            // Visual-only game functions (Cosmetics, Butler antilag, UI helpers): clean no-ops.
            "world.approachTarget"
            | "world.myAvatar.unloadMovieAtES"
            | "world.destroyPet"
            | "world.destroyPetMC"
            | "world.myAvatar.unloadPet"
            | "world.myAvatar.pMC.updateColor"
            | "world.myAvatar.pMC.draw"
            | "showCharPage" => return "null".into(),
            _ => {}
        }
        // Fallback: ActionScript allows reading a property via CallGameFunction.
        if args.is_empty()
            && let Some(val) = path::resolve_path(&self.world.read(), fn_path)
        {
            return val.to_string();
        }
        "null".into()
    }

    fn connect_checked(&self, server: Value) {
        let eligible = {
            let mut w = self.world.write();
            w.active_modal_message.clear();
            w.conn_detail_text.clear();
            match check_server_eligibility(&server, &w.obj_login) {
                Ok(()) => {
                    w.set_server(server.clone());
                    true
                }
                Err(msg) => {
                    w.active_modal_message = msg.into();
                    w.conn_detail_text = msg.into();
                    false
                }
            }
        };
        if eligible {
            self.sink.on_connect_server(server);
        }
    }
}

/// Checks AQW's stock `ServerList.onServerClick` / `Servers.as::connectChecked` preconditions
/// before opening a game-server TCP socket.
///
/// Returns `Ok(())` when the account may connect to `server`, or `Err(modal_message)` carrying
/// the exact stock AQW modal/notify text when connection should be rejected locally.
pub fn check_server_eligibility(server: &Value, login: &Value) -> Result<(), &'static str> {
    if server
        .get("bOnline")
        .is_some_and(|v| !inv_cat::is_truthy_flag(Some(v)))
    {
        return Err("Server currently offline!");
    }
    if server.get("iMax").is_some()
        && inv_cat::val_i64(server.get("iCount")) >= inv_cat::val_i64(server.get("iMax"))
    {
        return Err("Server is Full!");
    }
    let chat = inv_cat::val_i64(server.get("iChat"));
    if chat > 0 && inv_cat::is_truthy_flag(login.get("bCCOnly")) {
        return Err("Account Restricted to Moglin Sage Server Only.");
    }
    let upg_days = login
        .get("iUpgDays")
        .map_or(-1, |v| inv_cat::val_i64(Some(v)));
    if chat > 0
        && login
            .get("iAge")
            .is_some_and(|v| inv_cat::val_i64(Some(v)) < 13)
        && upg_days < 0
    {
        return Err(
            "Ask your parent to upgrade your account in order to play on chat enabled servers.",
        );
    }
    if inv_cat::is_truthy_flag(server.get("bUpg")) && upg_days < 0 {
        return Err(
            "Member Server! Do you want to upgrade your account to access this premium server now?",
        );
    }
    if inv_cat::val_i64(server.get("iMax")) % 2 > 0 {
        return Err("Testing Server! Do you want to switch to the testing game client?");
    }
    if inv_cat::val_i64(server.get("iLevel")) > 0
        && login
            .get("iEmailStatus")
            .is_some_and(|v| inv_cat::val_i64(Some(v)) <= 2)
    {
        return Err("This server requires a confirmed email address.");
    }
    Ok(())
}

impl FlashHost for ProtocolHost {
    fn player_packets(&self) -> bool {
        true
    }

    fn async_outgoing_packets(&self) -> bool {
        true
    }

    fn loaded_swf(&self, path_suffix: &str) -> Option<Vec<u8>> {
        {
            let map = self.loaded_swfs.read();
            if let Some(bytes) = map.get(path_suffix) {
                return Some(bytes.clone());
            }
            if let Some(bytes) = map
                .iter()
                .find(|(k, _)| k.ends_with(path_suffix))
                .map(|(_, v)| v.clone())
            {
                return Some(bytes);
            }
        }
        self.sink.loaded_swf(path_suffix)
    }

    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let now = self.clock.now_ms();
        let reply = match name {
            "hostInfo" => json!({
                "name": "turu-protocol",
                "version": 11,
                "features": ["errors", "packetCapture", "events"],
                "callbacks": CALLBACKS,
            })
            .to_string(),
            // GameCalls.as
            "isNull" => {
                let p = arg_str(&args, 0);
                let is_null = matches!(
                    path::resolve_path(&self.world.read(), &p),
                    None | Some(Value::Null)
                );
                is_null.to_string()
            }
            "getGameObject" => self.get_game_object(&arg_str(&args, 0)),
            "getGameObjectS" => {
                match path::resolve_static_path(&self.world.read(), &arg_str(&args, 0)) {
                    Some(v) => v.to_string(),
                    None => "null".into(),
                }
            }
            "getGameObjectKey" => {
                let p = arg_str(&args, 0);
                let k = arg_str(&args, 1);
                match path::resolve_key(&self.world.read(), &p, &k) {
                    Some(v) => v.to_string(),
                    None => "null".into(),
                }
            }
            "getArrayObject" => {
                let p = arg_str(&args, 0);
                let idx = arg_i64(&args, 1);
                let full = format!("{p}.{idx}");
                self.get_game_object(&full)
            }
            "selectArrayObjects" => {
                let p = arg_str(&args, 0);
                let sel = arg_str(&args, 1);
                if p == "world.map.currentScene.labels" {
                    self.maybe_wait_for_map_meta();
                }
                match path::select_array_objects(&self.world.read(), &p, &sel) {
                    Some(v) => Value::Array(v).to_string(),
                    None => String::new(),
                }
            }
            "selectArrayObjectsWhere" => {
                let p = arg_str(&args, 0);
                let filter = arg_object_map(&args, 1);
                if p == "world.map.currentScene.labels" {
                    self.maybe_wait_for_map_meta();
                }
                match path::select_array_objects_where(&self.world.read(), &p, &filter) {
                    Some(v) => Value::Array(v).to_string(),
                    None => String::new(),
                }
            }
            "getMany" => {
                let map = arg_string_map(&args, 0);
                if map
                    .values()
                    .any(|p| p.starts_with("world.map.currentScene"))
                {
                    self.maybe_wait_for_map_meta();
                }
                path::get_many(&self.world.read(), &map).to_string()
            }
            "setGameObject" => {
                let p = arg_str(&args, 0);
                let val = args.get(1).map(flash_arg_to_json).unwrap_or(Value::Null);
                path::set_path(&mut self.world.write(), &p, val);
                "null".into()
            }
            "setGameObjectKey" => {
                let p = arg_str(&args, 0);
                let k = arg_str(&args, 1);
                let val = args.get(2).map(flash_arg_to_json).unwrap_or(Value::Null);
                path::set_key(&mut self.world.write(), &p, &k, val);
                "null".into()
            }
            "deleteGameObjectKey" => {
                let p = arg_str(&args, 0);
                let k = arg_str(&args, 1);
                path::delete_key(&mut self.world.write(), &p, &k);
                "null".into()
            }
            "callGameFunction" => {
                let fn_path = arg_str(&args, 0);
                let fn_args = args.get(1..).unwrap_or(&[]);
                self.call_game_function(&fn_path, fn_args)
            }
            "callGameFunction0" => {
                let fn_path = arg_str(&args, 0);
                self.call_game_function(&fn_path, &[])
            }
            // Combat.as
            "snapshot" => {
                if arg_bool(&args, 0) {
                    self.world.write().snapshot_with_target().to_string()
                } else {
                    self.world.read().snapshot().to_string()
                }
            }
            "availableMonsters" => Value::Array(self.world.read().available_monsters()).to_string(),
            "getMonsters" => Value::Array(self.world.read().all_monsters()).to_string(),
            "getTargetMonster" => self.world.write().target_monster().to_string(),
            "canUseSkill" => {
                let slot = usize::try_from(arg_i64(&args, 0)).unwrap_or(usize::MAX);
                self.world.read().can_use_skill(slot, now).to_string()
            }
            "useSkill" => {
                let slot = usize::try_from(arg_i64(&args, 0)).unwrap_or(usize::MAX);
                let pkt = self.world.write().use_skill(slot, now);
                if let Some(pkt) = pkt {
                    self.sink.send_packet(pkt);
                    "true".into()
                } else {
                    "false".into()
                }
            }
            "attackMonsterName" => {
                let wanted = arg_str(&args, 0).to_lowercase();
                let ok = self.world.write().attack_monster(|m| {
                    wanted == "*"
                        || inv_cat::val_str(m.get("strMonName"))
                            .to_lowercase()
                            .contains(&wanted)
                });
                ok.to_string()
            }
            "attackMonsterID" => {
                let wanted = arg_i64(&args, 0);
                let ok = self.world.write().attack_monster(|m| {
                    inv_cat::val_i64(m.get("MonMapID")) == wanted
                        || inv_cat::val_i64(m.get("MonID")) == wanted
                });
                ok.to_string()
            }
            "attackPlayer" => {
                let name = arg_str(&args, 0);
                self.world.write().attack_player(&name).to_string()
            }
            "untargetSelf" => {
                let mut w = self.world.write();
                if w.target_player_uid == Some(w.uid) {
                    w.target_player_uid = None;
                }
                "null".into()
            }
            "infiniteRange" => {
                self.world.write().apply_infinite_range();
                "null".into()
            }
            "magnetize" => "null".into(),
            // Auras.as
            "GetPlayerAura" => {
                let user = arg_str(&args, 0);
                Value::Array(self.world.read().player_auras_live(&user, now)).to_string()
            }
            "GetMonsterAuraByID" => {
                let id = arg_i64(&args, 0);
                Value::Array(self.world.read().monster_auras_by_id(id, now)).to_string()
            }
            "GetMonsterAuraByName" => {
                let mon_name = arg_str(&args, 0);
                Value::Array(self.world.read().monster_auras_by_name(&mon_name, now)).to_string()
            }
            "GetAuraSnapshots" => {
                let subject = arg_str(&args, 0);
                Value::Array(self.world.read().aura_snapshots(&subject, now)).to_string()
            }
            "GetAurasValue" => {
                let subject = arg_str(&args, 0);
                let aura_name = arg_str(&args, 1);
                self.world
                    .read()
                    .aura_value(&subject, &aura_name, now)
                    .to_string()
            }
            "HasAnyActiveAura" => {
                let subject = arg_str(&args, 0);
                let names = arg_str(&args, 1);
                self.world
                    .read()
                    .has_any_active_aura(&subject, &names, now)
                    .to_string()
            }
            "GetAuraIcon" => String::new(),
            // Items.as
            "hasInventoryCategories" => "true".into(),
            "inventoryBagUsedSlots" => inv_cat::count_bag(&self.world.read().items).to_string(),
            "inventoryHasSpaceFor" => {
                let item = parse_json_arg(&args, 0);
                let qty = arg_i64_or(&args, 1, 1);
                let mode = if arg_bool(&args, 2) {
                    inv_cat::SpaceMode::Purchase
                } else {
                    inv_cat::SpaceMode::Direct
                };
                let outgoing = parse_json_arg(&args, 3);
                let w = self.world.read();
                let ok = item.is_some_and(|it| {
                    inv_cat::has_space_for(
                        &w.items,
                        &w.house_items,
                        inv_cat::SpaceCheck {
                            item: &it,
                            qty,
                            mode,
                            outgoing: outgoing.as_ref(),
                            caps: inv_cat::SlotCaps {
                                bag: inv_cat::val_i64(w.my_obj_data.get("iBagSlots")),
                                misc: w.misc_slots,
                                house: inv_cat::val_i64(w.my_obj_data.get("iHouseSlots")),
                            },
                        },
                    )
                });
                ok.to_string()
            }
            "isFavoriteItem" => "false".into(),
            "getUnmetPurchaseRequirements" => {
                let id = arg_i64(&args, 0);
                let raw_shop_item_id = arg_i64_or(&args, 1, -1);
                let shop_item_id = (raw_shop_item_id != -1).then_some(raw_shop_item_id);
                let qty = arg_i64_or(&args, 2, -1);
                let w = self.world.read();
                let shop_items = w
                    .shop_info
                    .as_ref()
                    .and_then(|s| s.get("items"))
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let str_quests = inv_cat::val_str(w.my_obj_data.get("strQuests"));
                let unmet = inv_cat::unmet_purchase_requirements(
                    shop_items,
                    &w.items,
                    str_quests,
                    id,
                    shop_item_id,
                    qty,
                );
                json!(unmet).to_string()
            }
            "buyItemByName" => {
                let wanted = arg_str(&args, 0).to_lowercase();
                let qty = arg_i64_or(&args, 1, -1);
                self.send_buy_matching(
                    |it| inv_cat::val_str(it.get("sName")).to_lowercase() == wanted,
                    qty,
                    now,
                );
                "null".into()
            }
            "buyItemByID" => {
                let id = arg_i64(&args, 0);
                let shop_item_id = arg_i64_or(&args, 1, -1);
                let qty = arg_i64_or(&args, 2, -1);
                self.send_buy_matching(
                    |it| {
                        inv_cat::val_i64(it.get("ItemID")) == id
                            && (shop_item_id == -1
                                || inv_cat::val_i64(it.get("ShopItemID")) == shop_item_id)
                    },
                    qty,
                    now,
                );
                "null".into()
            }
            "rejectExcept" => "true".into(),
            // World.as
            "isLoggedIn" => self.world.read().connected.to_string(),
            "isKicked" => self.world.read().kicked.to_string(),
            "gender" => match self.world.read().my_obj_data.get("strGender") {
                Some(Value::String(s)) if !s.is_empty() => json!(s.to_uppercase()).to_string(),
                _ => "null".into(),
            },
            "getAvatar" => {
                let uid = arg_i64(&args, 0);
                self.world
                    .read()
                    .avatars
                    .get(&uid)
                    .map_or_else(|| "null".into(), Value::to_string)
            }
            "getActiveModalMessage" => self.world.read().active_modal_message.clone(),
            "questStates" => {
                let ids = arg_i64_list(&args, 0);
                self.world.read().quest_states(&ids).to_string()
            }
            "walkTo" => {
                let x = arg_i64(&args, 0);
                let y = arg_i64(&args, 1);
                let sp_arg = arg_i64_or(&args, 2, 8);
                let (room, sp, moved) = {
                    let mut w = self.world.write();
                    let moved = w.avatar_x != x || w.avatar_y != y;
                    w.avatar_x = x;
                    w.avatar_y = y;
                    let sp = if sp_arg == 8 {
                        w.walk_speed.round() as i64
                    } else {
                        sp_arg
                    };
                    (w.cur_room, sp, moved)
                };
                let xs = x.to_string();
                let ys = y.to_string();
                let sps = sp.to_string();
                self.sink.send_packet(wire::xt(
                    "mv",
                    &[xs.as_str(), ys.as_str(), sps.as_str()],
                    room,
                ));
                if moved {
                    self.sink.on_world_events(&[WorldEvent::Arrived { x, y }]);
                }
                "null".into()
            }
            "jumpCorrectRoom" => {
                let cell = arg_str(&args, 0);
                let wanted_pad = arg_str(&args, 1);
                let auto_correct = arg_bool_or(&args, 2, true);
                let client_only = arg_bool(&args, 3);
                if auto_correct {
                    self.maybe_wait_for_map_meta();
                }
                let (pkt, changed_cell) = {
                    let mut w = self.world.write();
                    let pad = if auto_correct
                        && let Some(pads) = w.map_pads.get(&cell.to_ascii_lowercase())
                        && !pads.is_empty()
                    {
                        pick_pad(pads, &cell, &wanted_pad)
                    } else if wanted_pad.is_empty() {
                        "Spawn".to_owned()
                    } else {
                        wanted_pad.into_owned()
                    };
                    let pkt = wire::xt("moveToCell", &[cell.as_ref(), pad.as_str()], w.cur_room);
                    let changed = w.str_frame != cell;
                    w.on_outgoing(&pkt, now);
                    (pkt, changed.then(|| w.str_frame.clone()))
                };
                if !client_only {
                    self.sink.send_packet(pkt);
                }
                if let Some(cell) = changed_cell {
                    self.sink
                        .on_world_events(&[WorldEvent::CellChanged { cell }]);
                }
                "null".into()
            }
            "sendClientPacket" => {
                let pkt = arg_str(&args, 0);
                let kind = arg_str_or(&args, 1, "str");
                if !pkt.is_empty() && !kind.eq_ignore_ascii_case("xml") {
                    let applied_by_sink = self.sink.inject_client_packet(pkt.as_ref().to_owned());
                    if !applied_by_sink {
                        self.apply_packet(&wire::parse(&pkt));
                    }
                }
                "null".into()
            }
            // Servers.as
            "clickServer" => {
                let wanted = arg_str(&args, 0).to_lowercase();
                let found = self
                    .world
                    .read()
                    .servers
                    .iter()
                    .find(|s| {
                        inv_cat::val_str(s.get("sName"))
                            .to_lowercase()
                            .contains(&wanted)
                    })
                    .cloned();
                if let Some(s) = found {
                    self.connect_checked(s);
                    "true".into()
                } else {
                    "false".into()
                }
            }
            "connectToServer" => {
                if let Some(s) = parse_json_arg(&args, 0) {
                    self.connect_checked(s);
                    "true".into()
                } else {
                    "false".into()
                }
            }
            "killLoginModals" => {
                let mut w = self.world.write();
                w.active_modal_message.clear();
                w.conn_detail_visible = false;
                w.conn_detail_text.clear();
                "null".into()
            }
            "resetConnectionState" => {
                self.sink.on_reset_connection();
                let mut w = self.world.write();
                w.connected = false;
                w.conn_detail_visible = false;
                w.conn_detail_text.clear();
                w.active_modal_message.clear();
                w.mc_login_visible = true;
                "null".into()
            }
            // Options.as
            "modEnable" => {
                let module = arg_str(&args, 0);
                match module.as_ref() {
                    "AggroMonsters" | "AggroAllMonsters" => {
                        self.world.write().enabled_mods.insert(module.to_string());
                        self.sink.set_aggro_enabled(true);
                    }
                    "InfiniteRange" => {
                        let mut w = self.world.write();
                        w.enabled_mods.insert(module.to_string());
                        w.keep_infinite_range();
                    }
                    "UntargetLite" => {
                        let mut w = self.world.write();
                        w.enabled_mods.insert(module.to_string());
                        w.lite_pref
                            .insert("bUntargetDead".into(), Value::Bool(true));
                        w.lite_pref
                            .insert("bUntargetSelf".into(), Value::Bool(true));
                    }
                    _ => {}
                }
                "null".into()
            }
            "modDisable" => {
                let module = arg_str(&args, 0);
                let still_aggro = {
                    let mut w = self.world.write();
                    w.enabled_mods.remove(module.as_ref());
                    if module == "InfiniteRange" {
                        w.end_infinite_range();
                    }
                    w.is_aggro_enabled()
                };
                if matches!(module.as_ref(), "AggroMonsters" | "AggroAllMonsters") {
                    self.sink.set_aggro_enabled(still_aggro);
                }
                "null".into()
            }
            "keepWalkSpeed" => {
                if let Some(FlashArg::Number(sp)) = args.first()
                    && sp.is_finite()
                    && *sp > 0.0
                {
                    self.world.write().walk_speed = *sp;
                }
                "null".into()
            }
            "disableDeathAd" => {
                let disable = arg_bool(&args, 0);
                self.world
                    .write()
                    .user_pref
                    .insert("bDeathAd".into(), Value::Bool(!disable));
                "null".into()
            }
            "killLag" => {
                let kill = arg_bool(&args, 0);
                self.world.write().world_visible = !kill;
                "null".into()
            }
            // Lifecycle
            "loadClient" => {
                self.sink.on_load_client();
                "null".into()
            }
            // Visual / lifecycle no-ops
            "setBackgroundValues"
            | "setPacketCapture"
            | "catchPackets"
            | "skipCutscenes"
            | "loadPolicyFile"
            | "loadPolicyFiles"
            | "setFrameReport"
            | "setLever" => "null".into(),
            _ => "null".into(),
        };
        Ok(reply)
    }
}

impl ProtocolHost {
    fn send_buy_matching<F: Fn(&Value) -> bool>(&self, matcher: F, qty: i64, now_ms: i64) {
        let (room, shop_id, item_id, shop_item_id) = {
            let w = self.world.read();
            let Some(si) = w.shop_info.as_ref() else {
                return;
            };
            let shop_id = inv_cat::val_i64(si.get("ShopID"));
            let Some(item) = si
                .get("items")
                .and_then(Value::as_array)
                .and_then(|arr| arr.iter().find(|it| matcher(it)))
            else {
                return;
            };
            (
                w.cur_room,
                shop_id,
                inv_cat::val_i64(item.get("ItemID")),
                inv_cat::val_i64(item.get("ShopItemID")),
            )
        };
        let iid = item_id.to_string();
        let sid = shop_id.to_string();
        let siid = shop_item_id.to_string();
        let pkt = if qty > 0 {
            let qs = qty.to_string();
            wire::xt(
                "buyItem",
                &[iid.as_str(), sid.as_str(), siid.as_str(), qs.as_str()],
                room,
            )
        } else {
            wire::xt(
                "buyItem",
                &[iid.as_str(), sid.as_str(), siid.as_str()],
                room,
            )
        };
        {
            let mut w = self.world.write();
            if !w.link.request(&pkt, now_ms) {
                return;
            }
            w.on_outgoing(&pkt, now_ms);
        }
        self.sink.send_packet(pkt);
    }
}

/// Whether `n` is a finite integral `f64` strictly representable as `i64`
/// (`i64::MAX as f64` rounds up to `2^63`, so the upper bound must be strict `<`).
fn is_exact_i64(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n >= i64::MIN as f64 && n < i64::MAX as f64
}

fn flash_arg_to_json(arg: &FlashArg) -> Value {
    match arg {
        FlashArg::Null => Value::Null,
        FlashArg::Bool(b) => Value::Bool(*b),
        FlashArg::Number(n) => {
            if is_exact_i64(*n) {
                json!(*n as i64)
            } else {
                json!(*n)
            }
        }
        FlashArg::String(s) => Value::String(s.clone()),
        FlashArg::List(items) => Value::Array(items.iter().map(flash_arg_to_json).collect()),
        FlashArg::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), flash_arg_to_json(v)))
                .collect(),
        ),
    }
}

fn arg_str(args: &[FlashArg], idx: usize) -> Cow<'_, str> {
    match args.get(idx) {
        Some(FlashArg::String(s)) => Cow::Borrowed(s.as_str()),
        Some(FlashArg::Number(n)) => {
            if is_exact_i64(*n) {
                Cow::Owned((*n as i64).to_string())
            } else {
                Cow::Owned(n.to_string())
            }
        }
        Some(FlashArg::Bool(b)) => Cow::Borrowed(if *b { "true" } else { "false" }),
        _ => Cow::Borrowed(""),
    }
}

fn arg_str_or<'a>(args: &'a [FlashArg], idx: usize, default: &'a str) -> Cow<'a, str> {
    let s = arg_str(args, idx);
    if s.is_empty() {
        Cow::Borrowed(default)
    } else {
        s
    }
}

fn arg_i64(args: &[FlashArg], idx: usize) -> i64 {
    arg_i64_or(args, idx, 0)
}

fn arg_i64_or(args: &[FlashArg], idx: usize, default: i64) -> i64 {
    match args.get(idx) {
        Some(FlashArg::Number(n)) if n.is_finite() => *n as i64,
        Some(FlashArg::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        Some(FlashArg::Bool(b)) => i64::from(*b),
        _ => default,
    }
}

fn arg_bool(args: &[FlashArg], idx: usize) -> bool {
    arg_bool_or(args, idx, false)
}

fn arg_bool_or(args: &[FlashArg], idx: usize, default: bool) -> bool {
    match args.get(idx) {
        Some(FlashArg::Bool(b)) => *b,
        Some(FlashArg::Number(n)) => !n.is_nan() && *n != 0.0,
        Some(FlashArg::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => default,
    }
}

/// Auto-corrects a jump pad against a cell's known pads (matching `World.as` / `map_pads::pick`):
/// exact match (case-insensitive) -> `"Spawn"` for `"Enter"` -> `"Left"` -> `pads[0]`.
fn pick_pad(pads: &[String], cell: &str, wanted: &str) -> String {
    if !wanted.is_empty()
        && let Some(exact) = pads.iter().find(|p| p.eq_ignore_ascii_case(wanted))
    {
        return exact.clone();
    }
    if cell.eq_ignore_ascii_case("Enter")
        && let Some(spawn) = pads.iter().find(|p| p.eq_ignore_ascii_case("Spawn"))
    {
        return spawn.clone();
    }
    if let Some(left) = pads.iter().find(|p| p.eq_ignore_ascii_case("Left")) {
        return left.clone();
    }
    pads.first().cloned().unwrap_or_else(|| "Spawn".to_owned())
}

fn parse_json_arg(args: &[FlashArg], idx: usize) -> Option<Value> {
    match args.get(idx)? {
        FlashArg::String(s) if !s.is_empty() => serde_json::from_str(s).ok(),
        other @ (FlashArg::Object(_) | FlashArg::List(_)) => Some(flash_arg_to_json(other)),
        _ => None,
    }
}

fn arg_object_map(args: &[FlashArg], idx: usize) -> BTreeMap<String, Value> {
    match args.get(idx) {
        Some(FlashArg::Object(map)) => map
            .iter()
            .map(|(k, v)| (k.clone(), flash_arg_to_json(v)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

fn arg_string_map(args: &[FlashArg], idx: usize) -> BTreeMap<String, String> {
    match args.get(idx) {
        Some(FlashArg::Object(map)) => map
            .iter()
            .filter_map(|(k, v)| match v {
                FlashArg::String(s) => Some((k.clone(), s.clone())),
                _ => None,
            })
            .collect(),
        _ => BTreeMap::new(),
    }
}

fn arg_i64_list(args: &[FlashArg], idx: usize) -> Vec<i64> {
    match args.get(idx) {
        Some(FlashArg::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                FlashArg::Number(n) if n.is_finite() => Some(*n as i64),
                FlashArg::String(s) => s.trim().parse::<i64>().ok(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_i64_and_non_finite_flash_args_are_handled_safely() {
        assert!(is_exact_i64(42.0));
        assert!(is_exact_i64(i64::MIN as f64));
        assert!(!is_exact_i64(i64::MAX as f64)); // 2^63 is out of i64 range
        assert!(!is_exact_i64(1e20));
        assert!(!is_exact_i64(f64::NAN));
        assert!(!is_exact_i64(f64::INFINITY));

        assert_eq!(arg_i64_or(&[FlashArg::Number(f64::NAN)], 0, 7), 7);
        assert_eq!(arg_i64_or(&[FlashArg::Number(f64::INFINITY)], 0, 7), 7);
        assert!(!arg_bool_or(&[FlashArg::Number(f64::NAN)], 0, true));
        assert!(arg_bool_or(&[FlashArg::Number(1.0)], 0, false));
        assert_eq!(
            arg_i64_list(
                &[FlashArg::List(vec![
                    FlashArg::Number(1.0),
                    FlashArg::Number(f64::NAN),
                    FlashArg::Number(f64::INFINITY),
                ])],
                0,
            ),
            vec![1]
        );
        assert_eq!(pick_pad(&[], "Enter", ""), "Spawn");
    }

    #[test]
    fn check_server_eligibility_matches_servers_as_rules() {
        let base_server = json!({
            "sName": "Twig",
            "sIP": "127.0.0.1",
            "iPort": 5588,
            "bOnline": 1,
            "iCount": 200,
            "iMax": 1500,
            "iChat": 2,
            "bUpg": 0,
            "iLevel": 1,
        });
        let base_login = json!({
            "unm": "Questwalker",
            "bCCOnly": 0,
            "iAge": 20,
            "iUpgDays": -1,
            "iEmailStatus": 5,
        });

        assert_eq!(check_server_eligibility(&base_server, &base_login), Ok(()));

        // 1. Offline
        let mut s = base_server.clone();
        s["bOnline"] = json!(0);
        assert_eq!(
            check_server_eligibility(&s, &base_login),
            Err("Server currently offline!")
        );

        // 2. Full
        let mut s = base_server.clone();
        s["iCount"] = json!(1500);
        assert_eq!(
            check_server_eligibility(&s, &base_login),
            Err("Server is Full!")
        );

        // 3. Canned-chat-only account on chat-enabled server
        let mut l = base_login.clone();
        l["bCCOnly"] = json!(1);
        assert_eq!(
            check_server_eligibility(&base_server, &l),
            Err("Account Restricted to Moglin Sage Server Only.")
        );
        let mut cc_server = base_server.clone();
        cc_server["iChat"] = json!(0);
        assert_eq!(check_server_eligibility(&cc_server, &l), Ok(()));

        // 4. Under-13 non-member on chat-enabled server
        let mut l = base_login.clone();
        l["iAge"] = json!(12);
        l["iUpgDays"] = json!(-1);
        assert_eq!(
            check_server_eligibility(&base_server, &l),
            Err(
                "Ask your parent to upgrade your account in order to play on chat enabled servers."
            )
        );
        l["iUpgDays"] = json!(10);
        assert_eq!(check_server_eligibility(&base_server, &l), Ok(()));

        // 5. Member-only server
        let mut s = base_server.clone();
        s["bUpg"] = json!(1);
        assert_eq!(
            check_server_eligibility(&s, &base_login),
            Err(
                "Member Server! Do you want to upgrade your account to access this premium server now?"
            )
        );
        let mut member_login = base_login.clone();
        member_login["iUpgDays"] = json!(30);
        assert_eq!(check_server_eligibility(&s, &member_login), Ok(()));

        // 6. Testing server (odd iMax)
        let mut s = base_server.clone();
        s["iMax"] = json!(1501);
        assert_eq!(
            check_server_eligibility(&s, &base_login),
            Err("Testing Server! Do you want to switch to the testing game client?")
        );

        // 7. Unconfirmed email on iLevel > 0 server
        let mut l = base_login.clone();
        l["iEmailStatus"] = json!(2);
        assert_eq!(
            check_server_eligibility(&base_server, &l),
            Err("This server requires a confirmed email address.")
        );

        // Minimal synthetic fixtures omitting optional metadata still pass.
        assert_eq!(
            check_server_eligibility(
                &json!({ "sName": "Twig", "sIP": "127.0.0.1", "iPort": 5588 }),
                &json!({ "unm": "Questwalker", "sToken": "tok" })
            ),
            Ok(())
        );
    }

    #[test]
    fn click_and_connect_server_reject_ineligible_without_connecting() {
        let sink = Arc::new(RecordingSink::default());
        let host = ProtocolHost::new(sink.clone());
        let world = host.world();
        world.write().set_login(
            "Questwalker",
            "secret",
            json!({
                "unm": "Questwalker",
                "sToken": "tok",
                "bCCOnly": 0,
                "iAge": 20,
                "iUpgDays": -1,
                "iEmailStatus": 5,
            }),
            vec![json!({
                "sName": "Twig",
                "sIP": "127.0.0.1",
                "iPort": 5588,
                "bOnline": 1,
                "iCount": 1500,
                "iMax": 1500,
                "iChat": 2,
                "bUpg": 0,
                "iLevel": 1,
            })],
        );

        // Full server via clickServer sets modal/detail and does not connect.
        assert_eq!(
            host.call("clickServer", vec![FlashArg::String("Twig".into())])
                .unwrap(),
            "true"
        );
        assert!(sink.connects.lock().is_empty());
        assert_eq!(
            host.call("getActiveModalMessage", vec![]).unwrap(),
            "Server is Full!"
        );
        assert_eq!(world.read().conn_detail_text, "Server is Full!");

        // Member server via connectToServer also fails fast without connecting.
        let member_server = json!({
            "sName": "Swordhaven",
            "sIP": "127.0.0.1",
            "iPort": 5588,
            "bOnline": 1,
            "iCount": 100,
            "iMax": 1500,
            "iChat": 2,
            "bUpg": 1,
            "iLevel": 1,
        });
        assert_eq!(
            host.call(
                "connectToServer",
                vec![FlashArg::String(member_server.to_string())]
            )
            .unwrap(),
            "true"
        );
        assert!(sink.connects.lock().is_empty());
        assert_eq!(
            host.call("getActiveModalMessage", vec![]).unwrap(),
            "Member Server! Do you want to upgrade your account to access this premium server now?"
        );

        // Eligible server clears stale modal and connects.
        let ok_server = json!({
            "sName": "Twig",
            "sIP": "127.0.0.1",
            "iPort": 5588,
            "bOnline": 1,
            "iCount": 200,
            "iMax": 1500,
            "iChat": 2,
            "bUpg": 0,
            "iLevel": 1,
        });
        assert_eq!(
            host.call(
                "connectToServer",
                vec![FlashArg::String(ok_server.to_string())]
            )
            .unwrap(),
            "true"
        );
        assert_eq!(sink.connects.lock().len(), 1);
        assert!(
            host.call("getActiveModalMessage", vec![])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn walk_to_emits_arrived_event_on_position_change() {
        let sink = Arc::new(RecordingSink::default());
        let host = ProtocolHost::new(sink.clone());
        host.world().write().cur_room = 42;

        host.call(
            "walkTo",
            vec![
                FlashArg::Number(320.0),
                FlashArg::Number(240.0),
                FlashArg::Number(8.0),
            ],
        )
        .unwrap();
        assert_eq!(host.world().read().avatar_x, 320);
        assert_eq!(host.world().read().avatar_y, 240);
        assert_eq!(*sink.sent.lock(), vec!["%xt%zm%mv%42%320%240%8%"]);
        assert_eq!(
            *sink.events.lock(),
            vec![WorldEvent::Arrived { x: 320, y: 240 }]
        );

        // Walking to the same coordinates sends mv without a redundant Arrived event.
        sink.events.lock().clear();
        host.call(
            "walkTo",
            vec![
                FlashArg::Number(320.0),
                FlashArg::Number(240.0),
                FlashArg::Number(12.0),
            ],
        )
        .unwrap();
        assert!(sink.events.lock().is_empty());
        assert_eq!(sink.sent.lock().last().unwrap(), "%xt%zm%mv%42%320%240%12%");
    }

    #[test]
    fn accept_quest_is_noop_when_already_in_progress() {
        let sink = Arc::new(RecordingSink::default());
        let host = ProtocolHost::new(sink.clone());
        host.world().write().cur_room = 42;

        host.call(
            "callGameFunction",
            vec![
                FlashArg::String("world.acceptQuest".into()),
                8543_i64.into(),
            ],
        )
        .unwrap();
        assert_eq!(*sink.sent.lock(), vec!["%xt%zm%acceptQuest%42%8543%"]);

        // Second accept while already in progress sends no duplicate packet.
        host.call(
            "callGameFunction",
            vec![
                FlashArg::String("world.acceptQuest".into()),
                8543_i64.into(),
            ],
        )
        .unwrap();
        assert_eq!(sink.sent.lock().len(), 1);

        // After abandoning, accept sends a fresh packet.
        host.call(
            "callGameFunction",
            vec![
                FlashArg::String("world.abandonQuest".into()),
                8543_i64.into(),
            ],
        )
        .unwrap();
        host.call(
            "callGameFunction",
            vec![
                FlashArg::String("world.acceptQuest".into()),
                8543_i64.into(),
            ],
        )
        .unwrap();
        assert_eq!(sink.sent.lock().len(), 2);
    }
}
