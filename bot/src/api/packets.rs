//! Incoming extension packets (`pext`) and outgoing packets (`packet`) -> state and events
//! (VibeSkua `ScriptInterface.HandleFlashCall`, cases `pext` and `packet`).
//!
//! Both run on the player's thread while it is locked: they only update [`GameState`],
//! emit events and post [`Work`]. They never call Flash or block.
//!
//! [`GameState`]: crate::state::GameState

use crate::Bot;
use crate::control::Topics;
use crate::counter_attack::{self, Change};
use crate::events::{BotEvent, Work};
use crate::models::{ItemBase, ShopInfo};
use crate::state::{AcceptSent, TurnInSent};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// A server packet: `{ params: { type: "json" | "str", dataObj } }`.
pub fn on_extension_packet(bot: &Arc<Bot>, packet: Value) {
    let params = packet.get("params");
    let kind = params.and_then(|p| p.get("type")).and_then(Value::as_str);
    let data = params
        .and_then(|p| p.get("dataObj"))
        .unwrap_or(&Value::Null);
    match kind {
        Some("json") => on_json(bot, data),
        Some("str") => on_str(bot, data),
        _ => {}
    }
    bot.events.emit(BotEvent::ExtensionPacket(packet));
}

fn on_json(bot: &Arc<Bot>, data: &Value) {
    let Some(cmd) = data.get("cmd").and_then(Value::as_str) else {
        return;
    };
    match cmd {
        // Turu: VibeSkua raises no event on a level-up; `/events` reports it.
        // `{"cmd":"levelUp","xp":455,"intExpToLevel":15150,"intLevel":17}`.
        // Butler's level fake (`quest_bypass::LEVEL_PACKET`) has no `xp`: not a level-up.
        "levelUp" if data.get("xp").is_some() => {
            if let Some(level) = num(data.get("intLevel")) {
                bot.events.emit(BotEvent::LevelUp {
                    level,
                    exp_to_level: num(data.get("intExpToLevel")).unwrap_or(0),
                });
            }
        }
        "event" => {
            if let Some(zone) = data
                .get("args")
                .and_then(|a| a.get("zoneSet"))
                .and_then(Value::as_str)
            {
                bot.events.emit(BotEvent::RunToArea {
                    zone: zone.to_owned(),
                });
            }
        }
        "moveToArea" => {
            let map = text(data.get("strMapName"));
            {
                let mut state = bot.state.lock();
                state.map_file_path = Some(text(data.get("strMapFileName")));
                state.map_name = Some(map.clone());
                state.last_map = Some(map.clone());
            }
            // A new room: the Player HUD takes its players from the packet.
            if bot.settings.read().show_player_hud {
                let me = bot.state.lock().username.clone();
                let branch: Vec<Value> = match data.get("uoBranch") {
                    Some(Value::Array(players)) => players.clone(),
                    Some(Value::Object(players)) => players.values().cloned().collect(),
                    _ => Vec::new(),
                };
                bot.vitals.on_room(&branch, me.as_deref());
            } else if bot.vitals.is_active() {
                bot.vitals.clear();
            }
            // The Target Auras HUD: a new room, its players' IDs (the auras name their casters so).
            if bot.target_auras.is_active() {
                let branch: Vec<Value> = match data.get("uoBranch") {
                    Some(Value::Array(players)) => players.clone(),
                    Some(Value::Object(players)) => players.values().cloned().collect(),
                    _ => Vec::new(),
                };
                bot.target_auras.on_room(&branch);
            }
            // The Monster HUD: the room's monsters and your cell.
            if bot.monster_hud.is_active() {
                let me = bot.state.lock().username.clone();
                bot.monster_hud.on_room(data, me.as_deref());
            }
            let me = bot.state.lock().username.clone();
            super::combat::on_room(bot, data, me.as_deref());
            bot.events.emit(BotEvent::MapChanged { map });
            bot.control.fire(Topics::MAP | Topics::MONSTERS);
        }
        "ct" => on_combat_tick(bot, data),
        "cb" => {
            if bot.target_auras.is_active() {
                if let Some(auras) = data.get("a").and_then(Value::as_array) {
                    bot.target_auras.on_auras(auras, std::time::Instant::now());
                }
                if let Some(monsters) = data.get("m").and_then(Value::as_object) {
                    bot.target_auras.on_monsters(monsters);
                }
            }
            monster_hud_combat(bot, data);
            bot.control.fire(Topics::COMBAT);
        }
        // A player arriving (their whole entry) or their max HP changing with their gear.
        "uotls" => {
            let name = data.get("unm").and_then(Value::as_str);
            let fields = data.get("o").and_then(Value::as_object);
            if bot.vitals.is_active()
                && let (Some(name), Some(fields)) = (name, fields)
            {
                bot.vitals.on_object(name, fields);
            }
            if bot.target_auras.is_active()
                && let (Some(name), Some(fields)) = (name, fields)
            {
                bot.target_auras.on_player(name, fields);
            }
            let is_me = name.is_some_and(|n| {
                bot.state
                    .lock()
                    .username
                    .as_deref()
                    .is_some_and(|u| u.eq_ignore_ascii_case(n))
            });
            if is_me {
                crate::events::forget_shared_reads(bot);
                if let Some(cell) = fields
                    .and_then(|f| f.get("strFrame"))
                    .and_then(Value::as_str)
                {
                    super::combat::on_cell(bot, cell);
                }
                if bot.monster_hud.is_active()
                    && let Some(fields) = fields
                {
                    // A respawn can carry both: the state first, then the cell it puts you in.
                    if let Some(state) = num(fields.get("intState")) {
                        bot.monster_hud.on_my_state(state);
                    }
                    if let Some(cell) = fields.get("strFrame").and_then(Value::as_str) {
                        bot.monster_hud.on_my_cell(cell);
                    }
                }
                let topics = if fields.is_some_and(|f| f.contains_key("strFrame")) {
                    Topics::SELF | Topics::CELL
                } else {
                    Topics::SELF
                };
                bot.control.fire(topics);
            }
        }
        // The players' classes (the Player HUD): the room's once you are in it, and a change.
        "initUserData" | "initUserDatas" | "updateClass" if bot.vitals.is_active() => {
            let class = |user: &Value, class: Option<&Value>| {
                if let (Some(uid), Some(class)) =
                    (num(user.get("uid")), class.and_then(Value::as_str))
                {
                    bot.vitals.on_class(uid, class);
                }
            };
            match cmd {
                "updateClass" => class(data, data.get("sClassName")),
                "initUserData" => class(data, data.pointer("/data/strClassName")),
                _ => {
                    for user in data
                        .get("a")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        class(user, user.pointer("/data/strClassName"));
                    }
                }
            }
            if cmd == "updateClass" {
                // As without the HUD (below).
                bot.control.fire(Topics::ITEMS);
            }
        }
        // A monster's HP and max, its respawn (the Target Auras and Monster HUDs).
        "mtls" => {
            if (bot.target_auras.is_active() || bot.monster_hud.is_active())
                && let (Some(id), Some(fields)) = (
                    num(data.get("id")),
                    data.get("o").and_then(Value::as_object),
                )
            {
                if bot.target_auras.is_active() {
                    bot.target_auras.on_monster(id, fields);
                }
                if bot.monster_hud.is_active() {
                    bot.monster_hud.on_monster(id, fields);
                }
            }
            bot.control.fire(Topics::MONSTERS | Topics::COMBAT);
        }
        // An aura change sent alone, not in a `ct` (`aura*` is only `* IMMUNE *` floating text).
        "aura+" | "aura++" | "aura-" | "aura--" | "aura=" => {
            if let Some(change) = counter_attack::aura_change(data) {
                on_counter_change(bot, &change);
            }
            if bot.target_auras.is_active() {
                bot.target_auras
                    .on_auras(std::slice::from_ref(data), std::time::Instant::now());
            }
            if bot.monster_hud.is_active() {
                bot.monster_hud
                    .on_auras(std::slice::from_ref(data), std::time::Instant::now());
            }
        }
        "sellItem" => {
            {
                let mut state = bot.state.lock();
                state.signals.item_sold = true;
                // A slot may have freed up: the pickup loop tries refused drops again.
                state.refused_drops.clear();
            }
            bot.events.emit(BotEvent::ItemSold {
                char_item_id: num(data.get("CharItemID")).unwrap_or_default(),
                quantity_sold: num(data.get("iQty")).unwrap_or_default(),
                quantity_now: num(data.get("iQtyNow")).unwrap_or_default(),
                cost: num(data.get("intAmount")).unwrap_or_default(),
                is_ac: num(data.get("bCoins")) == Some(1),
            });
            bot.control.fire(Topics::SIGNALS | Topics::ITEMS);
        }
        "buyItem" => {
            if num(data.get("bitSuccess")) == Some(1) {
                {
                    let mut state = bot.state.lock();
                    state.signals.item_bought = true;
                    state.refused_drops.clear();
                }
                bot.events.emit(BotEvent::ItemBought);
                bot.control.fire(Topics::SIGNALS | Topics::ITEMS);
            }
        }
        "dropItem" => {
            let Some(item) = first_item(data.get("items")) else {
                return;
            };
            bot.state.lock().add_drop(item.clone());
            bot.events.emit(BotEvent::ItemDropped { item });
            bot.control.fire(Topics::DROPS);
        }
        "addItems" => {
            // The packet only carries the quantities; the item itself is looked up in the
            // inventory / temp inventory / bank on the bot's thread (that calls Flash).
            let Some((key, value)) = data
                .get("items")
                .and_then(Value::as_object)
                .and_then(|o| o.iter().next())
            else {
                return;
            };
            let Ok(item_id) = key.trim().parse::<i64>() else {
                return;
            };
            let mut fallback: ItemBase = serde_json::from_value(value.clone()).unwrap_or_default();
            if fallback.id == 0 {
                fallback.id = item_id;
            }
            let quantity_now = num(value.get("iQtyNow")).unwrap_or(fallback.quantity);
            bot.events.post(Work::ItemAdded {
                item_id,
                quantity_now,
                fallback: Box::new(fallback),
            });
            bot.control.fire(Topics::ITEMS);
        }
        "getDrop" => {
            let item_id = num(data.get("ItemID")).unwrap_or_default();
            let accepted = num(data.get("bSuccess")) == Some(1);
            {
                let mut state = bot.state.lock();
                let free = state.pickups_sent.remove(&item_id);
                if accepted {
                    let quantity = num(data.get("iQty")).unwrap_or_default();
                    state.stats.gameplay.record_item_pickup(quantity);
                    state.stats.drops += quantity.max(0) as u64;
                    // Only an accepted pickup leaves the drop stack (VibeSkua `PickupResult`).
                    state.refused_drops.remove(&item_id);
                    state.drops.remove(&item_id);
                } else {
                    state.refused_drops.insert(item_id, free.unwrap_or(0));
                }
            }
            if truthy(data.get("bBank")) {
                bot.state.lock().refused_drops.clear();
                bot.events.post(Work::BankItemAdded {
                    item_id,
                    quantity_now: num(data.get("iQtyNow")).unwrap_or_default(),
                });
            }
            bot.control.fire(if accepted {
                Topics::DROPS | Topics::ITEMS
            } else {
                Topics::DROPS
            });
        }
        "addGoldExp" => {
            if data.get("typ").and_then(Value::as_str) == Some("m") {
                let map_id = num(data.get("id")).unwrap_or_default();
                bot.state.lock().stats.kills += 1;
                bot.events.emit(BotEvent::MonsterKilled { map_id });
                bot.control.fire(Topics::COMBAT);
            }
        }
        "ccqr" => {
            let quest_id = num(data.get("QuestID")).unwrap_or_default();
            let succeeded = num(data.get("bSuccess")) == Some(1);
            let (sent, turn_in_pair) = {
                let mut state = bot.state.lock();
                let sent = state.unanswered_turn_ins.remove(&quest_id);
                if succeeded {
                    state.stats.quests_completed += 1;
                    // Do NOT remove `unanswered_accepts`: on Ruffle (`player_packets`),
                    // `Game*.swf`'s `ccqr` handler runs before `on_socket(Direction::Received)`,
                    // so an AQW Lite `bReaccept` sent inside `ccqr` has already inserted its fresh
                    // `unanswered_accepts` entry before this handler executes.
                    state.refused_accepts.remove(&quest_id);
                    state.server_accepted_quests.remove(&quest_id);
                    (sent, None)
                } else {
                    (sent, state.turn_ins_sent.get(&quest_id).copied())
                }
            };
            let after = sent.as_ref().map(after_text).unwrap_or_default();
            if succeeded {
                tracing::debug!("ccqr: quest {quest_id} turned in{after}");
                bot.logs
                    .debug
                    .push(format!("Quest {quest_id}: turned in{after}."));
                bot.events.emit(BotEvent::QuestTurnedIn { quest_id });
            } else {
                // Turu: a refused turn-in was silent, which left scripts' watchdogs guessing
                // ("completable without a turn-in").
                let apart = match turn_in_pair {
                    Some((Some(earlier), latest)) => format!(
                        "; its last two attempts were sent {} ms apart",
                        latest.since(earlier).as_millis()
                    ),
                    _ => String::new(),
                };
                let mut reply = data.clone();
                if let Value::Object(fields) = &mut reply {
                    fields.remove("rewardObj");
                }
                let mut reply = reply.to_string();
                reply.truncate(300);
                tracing::debug!("ccqr: quest {quest_id} refused{after}{apart}: {reply}");
                bot.note(format!(
                    "Quest {quest_id}: the server refused the turn-in{after}{apart}. Reply: {reply}"
                ));
            }
            bot.control.fire(Topics::QUESTS);
        }
        "acceptQuest" => {
            let quest_id = num(data.get("QuestID")).unwrap_or_default();
            // Absent `bSuccess` counts as accepted (matches `protocol/src/world/quests.rs` and
            // `bot/tests/event_waits.rs`).
            let accepted = data
                .get("bSuccess")
                .is_none_or(|v| num(Some(v)).is_some_and(|n| n != 0));
            if quest_id > 0 {
                let mut state = bot.state.lock();
                state.unanswered_accepts.remove(&quest_id);
                let entry = state.accept_replies.entry(quest_id).or_default();
                entry.seq = entry.seq.wrapping_add(1);
                entry.accepted = accepted;
                if accepted {
                    state.refused_accepts.remove(&quest_id);
                    state.server_accepted_quests.insert(quest_id);
                } else {
                    state.server_accepted_quests.remove(&quest_id);
                    state.refused_accepts.insert(quest_id);
                }
            }
            if accepted {
                tracing::debug!("acceptQuest: quest {quest_id} accepted");
            } else {
                let mut reply = data.to_string();
                reply.truncate(300);
                tracing::debug!("acceptQuest: quest {quest_id} refused: {reply}");
                bot.note(format!(
                    "Quest {quest_id}: the server refused the accept. Reply: {reply}"
                ));
            }
            bot.control.fire(Topics::QUESTS);
        }
        "getQuests" | "getQuests2" | "updateQuest" => {
            bot.control.fire(Topics::QUESTS);
        }
        "turnIn" => {
            bot.control.fire(Topics::ITEMS | Topics::QUESTS);
        }
        "removeItem" | "equipItem" | "unequipItem" | "wearItem" | "unwearItem" | "updateClass"
        | "loadInventoryBig" | "initInventory" | "bankFromInv" | "bankToInv" | "bankSwapInv" => {
            bot.control.fire(Topics::ITEMS);
        }
        "loadBank" => {
            {
                let mut state = bot.state.lock();
                state.bank_loaded = true;
                state.bank_loaded_at = Some(crate::gear::now_ms());
                state.signals.bank_loaded = true;
            }
            bot.events.emit(BotEvent::BankLoaded);
            bot.control.fire(Topics::SIGNALS);
        }
        "loadShop" => {
            let shop = data.get("shopinfo").and_then(ShopInfo::from_packet);
            let mut new_name = None;
            {
                let mut state = bot.state.lock();
                state.shop_loaded_at = Some(bot.control.now());
                if let Some(shop) = shop {
                    // Once a session: a script may load the same shop hundreds of times.
                    let known = |s: &ShopInfo| s.id == shop.id && s.name == shop.name;
                    if !shop.name.is_empty() && !state.loaded_shops.iter().any(known) {
                        new_name = Some((shop.id, shop.name.clone()));
                    }
                    state.loaded_shops.retain(|s| s.id != shop.id);
                    state.loaded_shops.push(shop);
                }
            }
            if let Some((id, name)) = new_name {
                crate::map_shops::remember_name(bot, id, name);
            }
            bot.events.emit(BotEvent::ShopLoaded);
        }
        _ => {}
    }
}

/// `ct`/`cb` for the Monster HUD: the taunts on the room's monsters, then their HP (so a monster
/// dying in the packet dies with its taunt).
fn monster_hud_combat(bot: &Bot, data: &Value) {
    if !bot.monster_hud.is_active() {
        return;
    }
    if let Some(auras) = data.get("a").and_then(Value::as_array) {
        bot.monster_hud.on_auras(auras, std::time::Instant::now());
    }
    if let Some(monsters) = data.get("m").and_then(Value::as_object) {
        bot.monster_hud.on_monsters(monsters);
    }
}

/// `ct`: our HP at 0 is a death; the counter attack animation / aura is a counter attack.
fn on_combat_tick(bot: &Arc<Bot>, data: &Value) {
    if bot.vitals.is_active()
        && let Some(players) = data.get("p").and_then(Value::as_object)
    {
        bot.vitals.on_combat(players);
    }
    if bot.target_auras.is_active() {
        if let Some(auras) = data.get("a").and_then(Value::as_array) {
            bot.target_auras.on_auras(auras, std::time::Instant::now());
        }
        if let Some(monsters) = data.get("m").and_then(Value::as_object) {
            bot.target_auras.on_monsters(monsters);
        }
    }
    monster_hud_combat(bot, data);
    let username = bot.state.lock().username.clone();
    let me = username.and_then(|name| {
        let players = data.get("p")?.as_object()?;
        players
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(&name))
            .map(|(_, v)| v)
    });
    let has_me = me.is_some();
    // The Monster HUD reads the room when you come back to life (the spawn cell).
    if bot.monster_hud.is_active()
        && let Some(me) = me
    {
        if num(me.get("intHP")) == Some(0) {
            bot.monster_hud.on_my_state(0);
        } else if let Some(state) = num(me.get("intState")) {
            bot.monster_hud.on_my_state(state);
        }
    }
    if let Some(me) = me
        && me.get("intHP").is_some()
        && num(me.get("intHP")) == Some(0)
    {
        // Combat packets repeat while we stay dead: only the first one is a death.
        let first = {
            let mut state = bot.state.lock();
            let first = !state.player_dead;
            if first {
                state.stats.deaths += 1;
            }
            state.player_dead = true;
            first
        };
        // Turu: VibeSkua looks at none of these while you're dead; a counter attack that starts
        // then may still be going on when you're back. Scripts aren't told, as there.
        for change in counter_attack::changes(data) {
            super::combat::on_counter_attack(bot, &change);
        }
        if first {
            super::combat::player_died(bot);
            bot.events.emit(BotEvent::PlayerDeath);
        }
    } else {
        if has_me {
            bot.state.lock().player_dead = false;
        }
        for change in counter_attack::changes(data) {
            on_counter_change(bot, &change);
        }
    }
    if has_me {
        crate::events::forget_shared_reads(bot);
        bot.control.fire(Topics::COMBAT | Topics::SELF);
    } else {
        bot.control.fire(Topics::COMBAT);
    }
}

/// A counter attack's change: the pause, and the event of its warning and its end.
fn on_counter_change(bot: &Bot, change: &Change) {
    super::combat::on_counter_attack(bot, change);
    match change {
        Change::Warned(..) => bot.events.emit(BotEvent::CounterAttack { faded: false }),
        Change::Faded(_) => bot.events.emit(BotEvent::CounterAttack { faded: true }),
        // Turu: scripts hear of the warning and the end only, as in VibeSkua.
        Change::Started(..) | Change::Died(_) => {}
    }
}

fn on_str(bot: &Arc<Bot>, data: &Value) {
    let field = |i: usize| data.get(i).map(|v| text(Some(v))).unwrap_or_default();
    match field(0).as_str() {
        "uotls" => {
            let who = field(2);
            let update = field(3);
            if bot.vitals.is_active() {
                bot.vitals.on_update(&who, &update);
            }
            let is_me = bot
                .state
                .lock()
                .username
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(&who));
            if is_me {
                let value = |key: &str| {
                    update
                        .split(',')
                        .filter_map(|p| p.split_once(':'))
                        .find(|(k, _)| *k == key)
                        .map(|(_, v)| v.trim())
                };
                let hud = bot.monster_hud.is_active();
                // A respawn can carry both: the state first, then the cell it puts you in.
                if hud && let Some(state) = value("intState").and_then(|v| v.parse().ok()) {
                    bot.monster_hud.on_my_state(state);
                }
                if let Some(cell) = value("strFrame") {
                    super::combat::on_cell(bot, cell);
                    if hud {
                        bot.monster_hud.on_my_cell(cell);
                    }
                }
                let afk = update == "afk:true";
                bot.state.lock().afk = afk;
                if afk {
                    bot.events.emit(BotEvent::PlayerAfk);
                }
                crate::events::forget_shared_reads(bot);
                let topics = if update.split(',').any(|p| p.starts_with("strFrame:")) {
                    Topics::SELF | Topics::CELL
                } else {
                    Topics::SELF
                };
                bot.control.fire(topics);
            }
        }
        "mtls" | "respawnMon" | "spcs" => {
            // `mtls`, -1, the map ID, `intHP:400,intState:1,...`: string monster updates (respawn
            // or combat reset); `respawnMon`/`spcs` make the Monster HUD read the room again.
            if field(0) == "mtls" && bot.target_auras.is_active() {
                bot.target_auras.on_monster_text(&field(2), &field(3));
            }
            if bot.monster_hud.is_active() {
                if field(0) == "mtls" {
                    bot.monster_hud.on_monster_text(&field(2), &field(3));
                } else {
                    bot.monster_hud.on_respawn();
                }
            }
            bot.control.fire(Topics::MONSTERS | Topics::COMBAT)
        }
        "gtc" | "dungeonMTC" => bot.control.fire(Topics::CELL),
        // `exitArea`, -1, the player's ID, their name: they left the room.
        "exitArea" => {
            if bot.vitals.is_active() {
                bot.vitals.on_leave(&field(3));
            }
        }
        "loginResponse" => {
            let username = field(4);
            super::combat::left_game(bot);
            {
                let mut state = bot.state.lock();
                state.reset_session();
                state.intentional_logout = false;
                state.player_dead = false;
                if !username.is_empty() {
                    state.set_username(username.clone());
                }
            }
            if !username.is_empty() {
                bot.servers.forget_login_info_unless(&username);
            }
            // VibeSkua clears the custom name and guild on every login. Never block here:
            // a script thread may hold the options lock while it waits on Flash.
            if let Some(mut options) = bot.options.try_write() {
                options.custom_name.clear();
                options.custom_guild.clear();
            }
            bot.events.emit(BotEvent::Login { username });
            crate::events::forget_shared_reads(bot);
            bot.control.fire(Topics::SESSION);
        }
        "popup" => tracing::debug!("popup packet: {data}"),
        // Turu: the server's messages and warnings, which give the reason when it refuses
        // something (a turn-in, a join, ...).
        kind @ ("warning" | "server") => {
            let text: Vec<String> = data
                .as_array()
                .map(|fields| fields.iter().skip(2).map(|v| text(Some(v))).collect())
                .unwrap_or_default();
            bot.note(format!("Server {kind}: {}", text.join(" ").trim()));
        }
        _ => {}
    }
}

/// "; sent 12 ms after a turn-in of quest 2857" when another quest's turn-in went out shortly
/// before this one (Turu: the server may drop a turn-in sent right after another).
fn after_text(sent: &TurnInSent) -> String {
    match sent.after {
        Some((quest, gap)) if gap < Duration::from_secs(10) => format!(
            "; sent {} ms after a turn-in of quest {quest}",
            gap.as_millis()
        ),
        _ => String::new(),
    }
}

/// A client packet: `%xt%zm%cmd%room%...%`.
pub fn on_packet_sent(bot: &Arc<Bot>, packet: &str) {
    // VibeSkua: `Split('%', RemoveEmptyEntries)`.
    let parts: Vec<&str> = packet.split('%').filter(|p| !p.is_empty()).collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or_default();
    match part(2) {
        "eLO" | "eLO2" | "eSL" | "eSL2" => {
            bot.logs.debug.push(format!(
                "In-game exit packet ({}) detected. Disarming auto re-login.",
                part(2)
            ));
            bot.state.lock().intentional_logout = true;
            // The session ends here: its socket's close mustn't leave it to be resumed.
            bot.guild.end_session();
            crate::api::servers::cancel_relogin(bot);
            crate::script::stop(bot);
        }
        // An attack you sent (`gar`, room, action ID, `a1>m:1,...`): the Target Auras HUD follows
        // the monster it hits.
        "gar" => {
            if bot.target_auras.is_active() {
                bot.target_auras.on_attack(part(5));
            }
            if bot.monster_hud.is_active() {
                bot.monster_hud.on_attack(part(5));
            }
        }
        "moveToCell" => {
            super::combat::on_cell(bot, part(4));
            // The server tells the others, not you: the Player HUD learns your cell here.
            if bot.vitals.is_active() {
                bot.vitals.on_my_cell(part(4));
            }
            if bot.monster_hud.is_active() {
                bot.monster_hud.on_my_cell(part(4));
            }
            let map = bot.state.lock().map_name.clone().unwrap_or_default();
            bot.events.emit(BotEvent::CellChanged {
                map,
                cell: part(4).to_owned(),
                pad: part(5).to_owned(),
            });
            bot.control.fire(Topics::CELL);
        }
        "buyItem" => bot.events.emit(BotEvent::TryBuyItem {
            shop_id: part(5).parse().unwrap_or_default(),
            item_id: part(4).parse().unwrap_or_default(),
            shop_item_id: part(6).parse().unwrap_or_default(),
        }),
        "tryQuestComplete" => {
            let quest_id = part(4).parse().unwrap_or_default();
            let now = bot.control.now();
            let unanswered = {
                let mut state = bot.state.lock();
                let earlier = state
                    .turn_ins_sent
                    .get(&quest_id)
                    .map(|(_, latest)| *latest);
                state.turn_ins_sent.insert(quest_id, (earlier, now));
                let after = state
                    .last_turn_in
                    .filter(|(quest, _)| *quest != quest_id)
                    .map(|(quest, at)| (quest, now.since(at)));
                state.last_turn_in = Some((quest_id, now));
                state.last_quest_packet = Some(now);
                state
                    .unanswered_turn_ins
                    .insert(quest_id, TurnInSent { at: now, after })
            };
            // Turu: a turn-in the server drops without a `ccqr` was silent too.
            if let Some(sent) = unanswered {
                bot.note(format!(
                    "Quest {quest_id}: no reply to the turn-in sent {} ms before this one{}.",
                    now.since(sent.at).as_millis(),
                    after_text(&sent)
                ));
            }
        }
        "getQuests" => bot.state.lock().last_get_quests = Some(bot.control.now()),
        "acceptQuest" => {
            let quest_id = part(4).parse().unwrap_or_default();
            let now = bot.control.now();
            let unanswered = {
                let mut state = bot.state.lock();
                state.stats.quests_accepted += 1;
                state.last_quest_packet = Some(now);
                if quest_id > 0 {
                    state.refused_accepts.remove(&quest_id);
                    state
                        .unanswered_accepts
                        .insert(quest_id, AcceptSent { at: now })
                } else {
                    None
                }
            };
            // Turu: an accept the server drops without a reply leaves the client showing the quest
            // in progress while quest-gated drops never drop.
            if let Some(sent) = unanswered {
                bot.note(format!(
                    "Quest {quest_id}: no reply to the accept sent {} ms before this one.",
                    now.since(sent.at).as_millis()
                ));
            }
            bot.events.emit(BotEvent::QuestAccepted { quest_id });
        }
        // An auto-relogin's own logout.
        "cmd" if part(4) == "logout" && bot.servers.is_relogging() => {
            bot.state.lock().clear_quest_tracking();
        }
        "cmd" if part(4) == "logout" => {
            let intentional = {
                let mut state = bot.state.lock();
                state.drops.clear();
                state.clear_quest_tracking();
                state.intentional_logout
            };
            bot.events.emit(BotEvent::Logout);
            if intentional {
                bot.logs
                    .debug
                    .push("Intentional logout confirmed. Auto re-login skipped.");
                crate::api::servers::cancel_relogin(bot);
            } else if crate::api::servers::begin_logout(bot, true) {
                bot.logs
                    .debug
                    .push("Server logout command detected. Triggering auto re-login.");
            } else {
                bot.logs
                    .debug
                    .push("Server logout command detected. Auto re-login skipped.");
            }
            crate::events::forget_shared_reads(bot);
            bot.control.fire(Topics::SESSION);
        }
        _ => {}
    }
    bot.events.emit(BotEvent::PacketSent(packet.to_owned()));
}

/// The first item of an `items` object (`{ "<ItemID>": { ...item } }`).
fn first_item(items: Option<&Value>) -> Option<ItemBase> {
    let (key, value) = items?.as_object()?.iter().next()?;
    let mut item: ItemBase = serde_json::from_value(value.clone()).ok()?;
    if item.id == 0 {
        item.id = key.trim().parse().unwrap_or_default();
    }
    Some(item)
}

/// A number, numeric string or bool as an integer (the game mixes them).
pub(crate) fn num(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64)),
        Value::String(s) => {
            let trimmed = s.trim();
            trimmed.parse::<i64>().ok().or_else(|| {
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|f| f.is_finite())
                    .map(|f| f as i64)
            })
        }
        Value::Bool(b) => Some(*b as i64),
        _ => None,
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true" | "True"),
        other => num(other).is_some_and(|n| n != 0),
    }
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}
