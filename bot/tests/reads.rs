//! The control API's aggregated reads (`turu_bot::reads`, docs/AQW_MCP_PROPOSAL.md M2):
//! `/character`, `/inventory`, `/map`, `/quests`, `/quests/data`, `/scripts/search`,
//! `/scripts/info` and `/cbo`, against a fake game. Each reply reads back into its
//! `turu_api_types` type without losing a field; they answer while a script is paused; the agent
//! token reaches them, and `POST /cbo` is under the agent's lease.

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use turu_bot::control_api::Tokens;
use turu_bot::quest_cache::{Fetched, QuestSource};
use turu_bot::repo::{self, Index, Remote, ScriptInfo, ScriptRepo};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

/// The game: `getGameObject` paths and their JSON, `getMany` built from them, quests the server
/// "has" (loaded into `world.questTree` on `world.showQuests`), and the calls made.
#[derive(Default)]
struct Game {
    values: Mutex<HashMap<String, String>>,
    server_quests: Mutex<HashMap<i64, Value>>,
    calls: Mutex<Vec<String>>,
}

impl Game {
    fn set(&self, path: &str, value: Value) {
        self.values.lock().insert(path.into(), value.to_string());
    }

    fn count(&self, name: &str) -> usize {
        self.calls
            .lock()
            .iter()
            .filter(|c| c.starts_with(name))
            .count()
    }

    fn answer(&self, name: &str, args: &[FlashArg]) -> String {
        let text = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let values = self.values.lock();
        match name {
            "isLoggedIn" => "true".into(),
            "isNull" => (!values.contains_key(&text(0))).to_string(),
            // As the game resolves a path: into a stored value's fields too.
            "getGameObject" | "getGameObjectS" => resolve(&values, &text(0)),
            // `selectArrayObjects(path, field)`: each item's field.
            "selectArrayObjects" => {
                let items: Value =
                    serde_json::from_str(&resolve(&values, &text(0))).unwrap_or(Value::Null);
                let picked: Vec<Value> = items
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|i| i.get(text(1)).cloned().unwrap_or(Value::Null))
                            .collect()
                    })
                    .unwrap_or_default();
                Value::Array(picked).to_string()
            }
            "getMonsters" => values.get("@monsters").cloned().unwrap_or("[]".into()),
            "inventoryBagUsedSlots" => "3".into(),
            "callGameFunction" if text(0) == "world.showQuests" => {
                drop(values);
                let ids: Vec<i64> = text(1).split(',').filter_map(|i| i.parse().ok()).collect();
                let mut tree: serde_json::Map<String, Value> = self
                    .values
                    .lock()
                    .get("world.questTree")
                    .and_then(|t| serde_json::from_str(t).ok())
                    .unwrap_or_default();
                for id in ids {
                    if let Some(quest) = self.server_quests.lock().get(&id) {
                        tree.insert(id.to_string(), quest.clone());
                        self.set(&format!("world.questTree.{id}"), quest.clone());
                    }
                }
                self.set("world.questTree", Value::Object(tree));
                "null".into()
            }
            "callGameFunction" if text(0) == "world.isQuestInProgress" => "false".into(),
            "callGameFunction" => "0".into(),
            _ => "null".into(),
        }
    }
}

/// `path`'s value: stored as it is, or a field (`a.b.c`) inside one stored under a shorter path.
fn resolve(values: &HashMap<String, String>, path: &str) -> String {
    if let Some(value) = values.get(path) {
        return value.clone();
    }
    let mut prefix = path;
    while let Some((head, _)) = prefix.rsplit_once('.') {
        prefix = head;
        if let Some(stored) = values.get(prefix) {
            let mut value: Value = serde_json::from_str(stored).unwrap_or(Value::Null);
            for field in path[prefix.len() + 1..].split('.') {
                value = value.get(field).cloned().unwrap_or(Value::Null);
            }
            return value.to_string();
        }
    }
    "null".into()
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let first = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        self.calls.lock().push(format!("{name} {first}"));
        if let Some(answer) = turu_bot::testing::batched(name, &args, |n, a| self.answer(n, &a)) {
            return Ok(answer);
        }
        Ok(self.answer(name, &args))
    }

    fn loaded_swf(&self, _path: &str) -> Option<Vec<u8>> {
        Some(b"FWS".to_vec())
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A bot with a data folder of its own, logged in as Questwalker in Battleon, and its API.
fn start() -> (Arc<Bot>, Arc<Game>, String) {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-reads-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    let game = Arc::new(Game::default());
    for (path, value) in [
        ("world", json!({})),
        ("world.myAvatar", json!({})),
        ("loginInfo.strUsername", json!("Questwalker")),
        ("world.myAvatar.objData.strUsername", json!("Questwalker")),
        ("world.myAvatar.dataLeaf.intLevel", json!(42)),
        ("world.myAvatar.dataLeaf.intState", json!(1)),
        ("world.myAvatar.objData.intExp", json!(1500)),
        ("world.myAvatar.objData.intExpToLevel", json!(9000)),
        ("world.myAvatar.objData.intGold", json!(123456)),
        ("world.myAvatar.dataLeaf.intHP", json!(2500)),
        ("world.myAvatar.dataLeaf.intHPMax", json!(3000)),
        ("world.myAvatar.dataLeaf.intMP", json!(80)),
        ("world.myAvatar.dataLeaf.intMPMax", json!(100)),
        ("world.myAvatar.objData.iUpgDays", json!(-1)),
        ("world.myAvatar.objData.iRank", json!(7)),
        ("world.myAvatar.objData.iCurCP", json!(300)),
        ("world.myAvatar.objData.iCPToRank", json!(1000)),
        ("world.myAvatar.objData.iBoostXP", json!(25)),
        ("world.myAvatar.objData.iBagSlots", json!(40)),
        ("world.myAvatar.objData.iBankSlots", json!(100)),
        ("world.myAvatar.objData.iHouseSlots", json!(20)),
        ("world.myAvatar.iBankCount", json!(12)),
        ("world.strMapName", json!("battleon")),
        ("world.strAreaName", json!("battleon-4242")),
        ("world.strFrame", json!("Enter")),
        ("world.strPad", json!("Spawn")),
        ("world.areaUsers", json!(["Questwalker", "Lorekeeper"])),
        (
            "world.map.currentScene.labels",
            json!([{ "name": "Enter" }, { "name": "r2" }]),
        ),
        (
            "world.myAvatar.factions",
            json!([{ "FactionID": 2, "sName": "Good", "iRank": 4, "iRep": 9000, "iSpillRep": 500, "iRepToRank": 2000 }]),
        ),
        (
            "world.myAvatar.items",
            json!([
                { "ItemID": 1, "sName": "Warrior", "iQty": 1, "sType": "Class", "bEquip": 1, "sDesc": "Long text a player wrote" },
                { "ItemID": 2, "sName": "Default Sword", "iQty": 1, "sType": "Sword", "bEquip": 1 },
                { "ItemID": 100, "sName": "Dragon Scale", "iQty": 3, "iStk": 10, "sType": "Item" },
                { "ItemID": 101, "sName": "Treasure Potion", "iQty": 1, "sType": "Item", "bCoins": 1 }
            ]),
        ),
        (
            "world.myAvatar.tempitems",
            json!([{ "ItemID": 200, "sName": "Slime Sample", "iQty": 2, "bTemp": 1 }]),
        ),
        ("world.myAvatar.houseitems", json!([])),
        (
            "world.bankinfo.items",
            json!([{ "ItemID": 300, "sName": "Banked Blade", "iQty": 1 }]),
        ),
        (
            "@monsters",
            json!([
                { "MonID": 7, "MonMapID": 1, "strMonName": "Frogzard", "strFrame": "r2", "intHP": 500, "intHPMax": 500, "intState": 1, "iLvl": 5 },
                { "MonID": 7, "MonMapID": 2, "strMonName": "Frogzard", "strFrame": "r2", "intHP": 0, "intHPMax": 500, "intState": 0, "iLvl": 5 },
                { "MonID": 8, "MonMapID": 3, "strMonName": "Slime", "strFrame": "r3", "intHP": 100, "intHPMax": 100, "intState": 1, "iLvl": 1 }
            ]),
        ),
    ] {
        game.set(path, value);
    }
    bot.set_host(Some(game.clone()));
    bot.state.lock().game_loaded = true;
    let tokens = Tokens {
        full: FULL.into(),
        agent: Some(AGENT.into()),
    };
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), tokens).unwrap();
    (bot, game, format!("http://{addr}"))
}

fn call(method: &str, url: &str, token: &str, body: Option<Value>) -> (u16, Value) {
    let client = crate::common::http();
    let request = match method {
        "GET" => client.get(url),
        _ => client
            .post(url)
            .body(body.map_or_else(String::new, |b| b.to_string())),
    };
    let response = request
        .timeout(Duration::from_secs(30))
        .bearer_auth(token)
        .send()
        .unwrap();
    let code = response.status().as_u16();
    let text = response.text().unwrap();
    (
        code,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn get(base: &str, route: &str) -> (u16, Value) {
    call("GET", &format!("{base}{route}"), FULL, None)
}

/// A 200 answer, read into `T` and checked to keep every field.
fn typed<T: DeserializeOwned + serde::Serialize>(answer: (u16, Value)) -> T {
    let (code, body) = answer;
    assert_eq!(code, 200, "{body}");
    let parsed: T = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), body);
    parsed
}

#[test]
fn character_reads_the_character_in_two_game_calls() {
    let (bot, game, base) = start();
    // Wait for `background::timer`'s initial login pass (`player_reading` + `on_login`) so its
    // first `getMany` / `selectArrayObjectsWhere` doesn't race with `GET /character`.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !bot.state.lock().catching_packets && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        bot.state.lock().catching_packets,
        "background timer didn't finish initial login pass"
    );
    game.calls.lock().clear();
    let c: turu_api_types::Character = typed(get(&base, "/character"));
    // One read for the values, one filtered read for the equipped items, and not the whole
    // inventory.
    assert_eq!(game.count("getMany"), 1, "{:?}", game.calls.lock());
    assert_eq!(
        game.count("selectArrayObjectsWhere"),
        1,
        "{:?}",
        game.calls.lock()
    );
    assert_eq!(game.count("getGameObject world.myAvatar.items"), 0);
    assert_eq!(
        (c.username.as_str(), c.level, c.xp, c.xp_to_level, c.gold),
        ("Questwalker", 42, 1500, 9000, 123456)
    );
    assert_eq!(
        (c.health, c.max_health, c.mana, c.max_mana),
        (2500, 3000, 80, 100)
    );
    assert!(!c.member);
    let class = c.class.unwrap();
    assert_eq!(
        (class.name.as_str(), class.rank, class.points),
        ("Warrior", 7, 300)
    );
    assert_eq!(c.equipped.len(), 2);
    assert_eq!(
        (
            c.factions[0].name.as_str(),
            c.factions[0].rank,
            c.factions[0].remaining_rep
        ),
        ("Good", 4, 1500)
    );
    assert_eq!(c.boosts.len(), 1);
    assert_eq!(c.boosts, ["xp"]);
    // Item descriptions are anyone's text: not passed on.
    let (_, raw) = get(&base, "/character");
    assert!(!raw.to_string().contains("Long text"));
}

#[test]
fn reads_need_a_character_in_game() {
    let (bot, _game, base) = start();
    bot.set_host(Some(Arc::new(Game::default())));
    for route in ["/character", "/inventory", "/map", "/quests", "/cbo"] {
        let (code, body) = get(&base, route);
        assert_eq!(
            (code, body["code"].as_str()),
            (409, Some("not_logged_in")),
            "{route}"
        );
    }
}

#[test]
fn inventory_never_loads_the_bank() {
    let (bot, game, base) = start();
    game.calls.lock().clear();
    let inv: turu_api_types::Inventory = typed(get(&base, "/inventory"));
    let bag = inv.inventory.unwrap();
    assert_eq!((bag.slots, bag.used, bag.items.len()), (Some(40), 3, 4));
    assert_eq!(inv.temp.unwrap().items[0].name, "Slime Sample");
    let bank = inv.bank.unwrap();
    assert_eq!(
        (bank.loaded, bank.items.len(), bank.used),
        (Some(false), 0, 12)
    );
    assert_eq!(game.count("callGameFunction"), 0, "{:?}", game.calls.lock());

    // Once the bank was loaded this session, its items are read.
    bot.state.lock().bank_loaded = true;
    let inv: turu_api_types::Inventory = typed(get(&base, "/inventory?container=bank"));
    assert!(inv.inventory.is_none());
    assert_eq!(inv.bank.unwrap().items[0].name, "Banked Blade");

    let inv: turu_api_types::Inventory =
        typed(get(&base, "/inventory?container=inventory&q=dragon"));
    let bag = inv.inventory.unwrap();
    assert_eq!((bag.matched, bag.items[0].id), (1, 100));
    let inv: turu_api_types::Inventory = typed(get(&base, "/inventory?q=101"));
    assert!(inv.inventory.unwrap().items[0].ac);

    let (code, body) = get(&base, "/inventory?container=pockets");
    assert_eq!(
        (code, body["code"].as_str()),
        (400, Some("invalid_parameter"))
    );
}

#[test]
fn inventory_reports_and_searches_enhancement_names() {
    let (bot, game, base) = start();
    bot.state.lock().bank_loaded = true;
    game.set(
        "world.bankinfo.items",
        json!([
            {
                "ItemID": 301,
                "sName": "Necrotic Sword of Doom",
                "iQty": 1,
                "sType": "Sword",
                "sES": "Weapon",
                "bCoins": 1,
                "EnhLvl": 100,
                "EnhPatternID": 9,
                "ProcID": 14
            },
            {
                "ItemID": 302,
                "sName": "Vainglory Cloak",
                "iQty": 1,
                "sType": "Cape",
                "sES": "ba",
                "EnhLvl": 100,
                "EnhPatternID": 24,
                "ProcID": 0
            },
            {
                "ItemID": 303,
                "sName": "Mystery Blade",
                "iQty": 1,
                "sType": "Sword",
                "sES": "Weapon",
                "EnhLvl": 100,
                "EnhPatternID": 999,
                "ProcID": 0
            },
            {
                "ItemID": 304,
                "sName": "Strange Resource",
                "iQty": 5,
                "sType": "Item",
                "sES": "None",
                "EnhLvl": 1,
                "EnhPatternID": 1,
                "ProcID": 0
            }
        ]),
    );

    let inv: turu_api_types::Inventory = typed(get(&base, "/inventory?container=bank"));
    let bank = inv.bank.unwrap();
    assert_eq!(bank.items[0].enhancement, "Dauntless");
    assert_eq!(bank.items[1].enhancement, "Vainglory");
    assert_eq!(bank.items[2].enhancement, "");
    assert_eq!(
        bank.items[3].enhancement, "",
        "non-wearable items must not report enhancement names"
    );

    let filtered: turu_api_types::Inventory =
        typed(get(&base, "/inventory?container=bank&q=dauntless"));
    let bank = filtered.bank.unwrap();
    assert_eq!(bank.matched, 1);
    assert_eq!(bank.items[0].id, 301);

    let by_label: turu_api_types::Inventory = typed(get(
        &base,
        "/inventory?container=bank&q=Lv%20100%20Dauntless",
    ));
    let bank = by_label.bank.unwrap();
    assert_eq!(bank.matched, 1);
    assert_eq!(bank.items[0].id, 301);

    let by_cat: turu_api_types::Inventory = typed(get(&base, "/inventory?container=bank&q=cape"));
    let bank = by_cat.bank.unwrap();
    assert_eq!(bank.matched, 1);
    assert_eq!(bank.items[0].id, 302);

    let non_wearable_enh: turu_api_types::Inventory =
        typed(get(&base, "/inventory?container=bank&q=adventurer"));
    assert_eq!(non_wearable_enh.bank.unwrap().matched, 0);

    let unknown_q: turu_api_types::Inventory =
        typed(get(&base, "/inventory?container=bank&q=unknown"));
    assert_eq!(unknown_q.bank.unwrap().matched, 0);
}

/// The stub the frontend's SWF reader stands in for: map item 5001, for quest 2566.
fn stub_scanner(_swf: &[u8]) -> Result<Vec<(i64, i64)>, String> {
    Ok(vec![(5001, 2566)])
}

#[test]
fn map_groups_monsters_by_cell_and_reads_items_on_request() {
    let (bot, game, base) = start();
    let m: turu_api_types::MapInfo = typed(get(&base, "/map"));
    assert_eq!(
        (m.map.as_str(), m.room.as_str(), m.cell.as_str()),
        ("battleon", "battleon-4242", "Enter")
    );
    assert_eq!(m.cells, ["Enter", "r2"]);
    assert_eq!((m.player_count, m.players.is_none()), (2, true));
    assert_eq!(m.monsters.len(), 2);
    assert_eq!(
        (m.monsters[0].cell.as_str(), m.monsters[0].monsters.len()),
        ("r2", 2)
    );
    assert!(!m.monsters[0].monsters[1].alive);
    assert!(m.map_items.is_none());

    let m: turu_api_types::MapInfo = typed(get(&base, "/map?players=1&items=1"));
    assert_eq!(m.players.unwrap(), ["Questwalker", "Lorekeeper"]);
    assert!(m.map_items.is_none());
    assert!(m.map_items_error.is_some());

    *bot.read_hooks.map_item_scanner.write() = Some(&stub_scanner);
    bot.state.lock().map_file_path = Some("Battleon/town-Battleon-7Nov23.swf".into());
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?items=1"));
    assert_eq!(
        m.map_items.unwrap(),
        [turu_api_types::MapItemRow {
            id: 5001,
            quest_id: 2566
        }]
    );
    assert!(m.map_shops.is_none() && m.map_shops_error.is_none());

    let m: turu_api_types::MapInfo = typed(get(&base, "/map?shops=1"));
    assert!(m.map_items.is_none() && m.map_shops.is_none());
    assert!(m.map_shops_error.is_some());
    *bot.read_hooks.map_shop_scanner.write() = Some(&|_| Ok(vec![250, 2455]));
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?shops=1"));
    let shops = m.map_shops.unwrap();
    assert_eq!(
        shops,
        [
            turu_api_types::MapShopRow {
                id: 250,
                name: String::new()
            },
            turu_api_types::MapShopRow {
                id: 2455,
                name: String::new()
            },
        ]
    );
    // Once a shop is loaded in this client, `/map?shops=1` carries its name.
    let packet = json!({ "params": { "type": "json", "dataObj": { "cmd": "loadShop", "shopinfo": {
        "ShopID": "250", "sName": "Blacksmith", "items": [] } } } });
    bot.on_flash_call("pext", vec![Value::String(packet.to_string())]);
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?shops=1"));
    assert_eq!(m.map_shops.unwrap()[0].name, "Blacksmith");

    // Invalid boolean query returns 400.
    assert_eq!(get(&base, "/map?shops=maybe").0, 400);

    // An empty map is remembered per-bot so it isn't scanned a second time, without leaking to
    // another bot with its own scanner hook.
    static EMPTY_SCANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    EMPTY_SCANS.store(0, std::sync::atomic::Ordering::SeqCst);
    bot.state.lock().map_file_path = Some("Empty/town-Empty-reads.swf".into());
    *bot.read_hooks.map_shop_scanner.write() = Some(&|_| {
        EMPTY_SCANS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    });
    let m1: turu_api_types::MapInfo = typed(get(&base, "/map?shops=1"));
    let m2: turu_api_types::MapInfo = typed(get(&base, "/map?shops=1"));
    assert_eq!(m1.map_shops.unwrap(), []);
    assert_eq!(m2.map_shops.unwrap(), []);
    assert_eq!(EMPTY_SCANS.load(std::sync::atomic::Ordering::SeqCst), 1);

    let (other_bot, _other_game, other_base) = start();
    other_bot.state.lock().map_file_path = Some("Empty/town-Empty-reads.swf".into());
    *other_bot.read_hooks.map_shop_scanner.write() = Some(&|_| Ok(vec![777]));
    let other_m: turu_api_types::MapInfo = typed(get(&other_base, "/map?shops=1"));
    assert_eq!(
        other_m.map_shops.unwrap(),
        [turu_api_types::MapShopRow {
            id: 777,
            name: String::new()
        }]
    );

    // `/map?quests=1`: errors without a scanner, returns map quests with names from questTree,
    // rejects invalid boolean values, and negative-caches empty maps per bot.
    assert!(m.map_quests.is_none() && m.map_quests_error.is_none());
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?quests=1"));
    assert!(m.map_quests.is_none() && m.map_quests_error.is_some());
    bot.state.lock().map_file_path = Some("Battleon/town-Battleon-7Nov23.swf".into());
    *bot.read_hooks.map_quest_scanner.write() = Some(&|_| Ok(vec![2566, 9999]));
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?quests=1"));
    assert_eq!(
        m.map_quests.unwrap(),
        [
            turu_api_types::MapQuestRow {
                id: 2566,
                name: String::new()
            },
            turu_api_types::MapQuestRow {
                id: 9999,
                name: String::new()
            },
        ]
    );
    // Once a quest is loaded in `world.questTree`, `/map?quests=1` carries its name.
    game.server_quests
        .lock()
        .insert(2566, quest(2566, "Scales for the Smith"));
    let _loaded: turu_api_types::Quests = typed(get(&base, "/quests?id=2566"));
    let m: turu_api_types::MapInfo = typed(get(&base, "/map?quests=1"));
    assert_eq!(m.map_quests.unwrap()[0].name, "Scales for the Smith");
    assert_eq!(get(&base, "/map?quests=maybe").0, 400);

    static EMPTY_QUEST_SCANS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    EMPTY_QUEST_SCANS.store(0, std::sync::atomic::Ordering::SeqCst);
    bot.state.lock().map_file_path = Some("Empty/town-Empty-quests.swf".into());
    *bot.read_hooks.map_quest_scanner.write() = Some(&|_| {
        EMPTY_QUEST_SCANS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    });
    let m1: turu_api_types::MapInfo = typed(get(&base, "/map?quests=1"));
    let m2: turu_api_types::MapInfo = typed(get(&base, "/map?quests=1"));
    assert_eq!(m1.map_quests.unwrap(), []);
    assert_eq!(m2.map_quests.unwrap(), []);
    assert_eq!(
        EMPTY_QUEST_SCANS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    other_bot.state.lock().map_file_path = Some("Empty/town-Empty-quests.swf".into());
    *other_bot.read_hooks.map_quest_scanner.write() = Some(&|_| Ok(vec![8154]));
    let other_m: turu_api_types::MapInfo = typed(get(&other_base, "/map?quests=1"));
    assert_eq!(
        other_m.map_quests.unwrap(),
        [turu_api_types::MapQuestRow {
            id: 8154,
            name: String::new()
        }]
    );
}

fn quest(id: i64, name: &str) -> Value {
    json!({
        "QuestID": id, "sName": name, "iLvl": 5, "bUpg": 0, "bOnce": 0,
        "iSlot": -1, "iValue": 0, "sField": "", "iIndex": -1,
        "oItems": { "100": { "ItemID": 100, "sName": "Dragon Scale", "iQty": 1 } },
        "turnin": [{ "ItemID": 100, "iQty": 5 }],
        "oRewards": { "itemsS": { "500": { "ItemID": 500, "sName": "Hero's Cape", "iQty": 1 } } },
        // As the game sends it: IDs, quantities and rates, no names.
        "reward": [{ "ItemID": 500, "iQty": 1, "iType": 0, "iRate": 40 }]
    })
}

#[test]
fn quests_are_loaded_then_read_with_what_you_have() {
    let (_bot, game, base) = start();
    game.server_quests
        .lock()
        .insert(2566, quest(2566, "Scales for the Smith"));
    let q: turu_api_types::Quests = typed(get(&base, "/quests?id=2566"));
    assert!(q.missing.is_empty());
    let quest = &q.quests[0];
    assert_eq!(
        (quest.id, quest.name.as_str(), quest.unlocked),
        (2566, "Scales for the Smith", true)
    );
    assert_eq!(
        (quest.requirements[0].quantity, quest.requirements[0].have),
        (5, 3)
    );
    assert_eq!(
        (quest.rewards[0].name.as_str(), quest.rewards[0].rate),
        ("Hero's Cape", Some(40.0))
    );
    assert_eq!(game.count("callGameFunction world.showQuests"), 1);

    // Asked twice in one call, answered once.
    let q: turu_api_types::Quests = typed(get(&base, "/quests?id=2566,2566"));
    assert_eq!(q.quests.len(), 1);

    // Without IDs: the quests in progress (none here).
    let q: turu_api_types::Quests = typed(get(&base, "/quests"));
    assert!(q.quests.is_empty());

    let (code, _) = get(&base, "/quests?id=1,2,3,4,5,6,7,8,9,10,11");
    assert_eq!(code, 400);
    let (code, _) = get(&base, "/quests?id=abc");
    assert_eq!(code, 400);
}

/// `QuestData.json` as the community file has it.
fn quest_data() -> Value {
    json!([
        { "ID": 2566, "Name": "Scales for the Smith", "Level": 5, "Gold": 100, "XP": 50,
          "Requirements": [{ "ItemID": 100, "sName": "Dragon Scale", "iQty": 5 }],
          "Rewards": [{ "ItemID": 500, "sName": "Hero's Cape", "iQty": 1, "bUpg": "1" }],
          "SimpleRewards": [{ "ItemID": 500, "iQty": 1, "iRate": 25.0 }] },
        { "ID": 5601, "Name": "Glacera Unlocked", "Level": 30 },
        { "ID": 7000, "Name": "Smith's Second Errand", "Level": 10 }
    ])
}

/// A quest source that counts its downloads and takes its time, so two bots overlap.
struct SlowSource {
    fetches: AtomicUsize,
}

impl QuestSource for SlowSource {
    fn fetch(&self, _etag: Option<&str>) -> Result<Fetched, String> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        Ok(Fetched::File {
            body: quest_data().to_string().into_bytes(),
            etag: None,
        })
    }
}

#[test]
fn quest_data_answers_by_id_and_name() {
    let (bot, _game, base) = start();
    std::fs::write(bot.paths.quest_data_file(), quest_data().to_string()).unwrap();
    let q: turu_api_types::QuestIndex = typed(get(&base, "/quests/data?id=2566"));
    assert_eq!((q.total, q.matched, q.downloaded), (3, 1, false));
    let found = &q.quests[0];
    assert_eq!((found.gold, found.requirements[0].quantity), (100, 5));
    assert_eq!(
        (found.rewards[0].name.as_str(), found.rewards[0].rate),
        ("Hero's Cape", Some(25.0))
    );
    assert!(found.rewards[0].member, "the reward's flags are kept");
    let q: turu_api_types::QuestIndex = typed(get(&base, "/quests/data?q=smith"));
    assert_eq!(q.matched, 2);
    let (code, body) = get(&base, "/quests/data");
    assert_eq!(
        (code, body["code"].as_str()),
        (400, Some("invalid_parameter"))
    );

    // The file changed: read again.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(bot.paths.quest_data_file(), "[]").unwrap();
    let q: turu_api_types::QuestIndex = typed(get(&base, "/quests/data?q=smith"));
    assert_eq!((q.total, q.matched), (0, 0));
}

/// Without the file, the first read downloads it; two bots sharing the data folder starting
/// cold at once download it once.
#[test]
fn quest_data_is_downloaded_once_when_missing() {
    let dir = tempfile::tempdir().unwrap();
    let paths = turu_bot::paths::Paths {
        root: dir.path().to_owned(),
    };
    let source = Arc::new(SlowSource {
        fetches: AtomicUsize::new(0),
    });
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let (paths, source) = (paths.clone(), source.clone());
            std::thread::spawn(move || {
                turu_bot::reads::quest_index(&paths, source.as_ref(), &[5601], None)
                    .map_err(|e| format!("{e:?}"))
                    .unwrap()
            })
        })
        .collect();
    let answers: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(source.fetches.load(Ordering::SeqCst), 1);
    assert_eq!(answers.iter().filter(|a| a.downloaded).count(), 1);
    for answer in answers {
        assert_eq!(answer.quests[0].name, "Glacera Unlocked");
    }
    assert!(paths.quest_data_file().is_file());
}

/// A repository of three scripts and a library, with what each farms.
struct FakeRemote {
    index: Index,
    files: HashMap<String, String>,
}

impl Remote for FakeRemote {
    fn index(&self, _etag: Option<&str>) -> Result<repo::Fetched, String> {
        Ok(repo::Fetched::Index {
            body: serde_json::to_vec(&self.index).unwrap(),
            etag: None,
        })
    }

    fn file(&self, _commit: &str, path: &str) -> Result<Vec<u8>, String> {
        self.files
            .get(path)
            .map(|s| s.as_bytes().to_vec())
            .ok_or_else(|| "404".into())
    }

    fn archive(&self, _commit: &str) -> Result<Vec<u8>, String> {
        Err("no archive".into())
    }
}

const GOLD_SCRIPT: &str = "// name: Gold Farm\n// description: Farms gold in a quiet map\n// tags: gold, farm\nimport { bot, defineScriptOptions, option } from \"turu\";\nexport const scriptOptions = defineScriptOptions(\"GoldFarm\", [option.int(\"amount\", \"Gold\", \"How much\", 1000)]);\nexport default function main(): void { bot.log(\"gold\"); }\n";

fn repo_for(bot: &Bot) -> Arc<ScriptRepo> {
    let script = |path: &str, name: &str, tags: &[&str], maps: &[&str], library: bool| {
        Arc::new(ScriptInfo {
            path: path.into(),
            name: name.into(),
            description: format!("{name}, for the tests"),
            tags: tags.iter().map(|t| (*t).into()).collect(),
            maps: maps.iter().map(|m| (*m).into()).collect(),
            library,
            sha256: repo::sha256(GOLD_SCRIPT.as_bytes()),
            size: GOLD_SCRIPT.len() as u64,
            ..ScriptInfo::default()
        })
    };
    let index = Index {
        version: repo::INDEX_VERSION,
        commit: "abc123".into(),
        generated: "2026-11-29T00:00:00Z".into(),
        scripts: vec![
            script(
                "farm/GoldFarm.ts",
                "Gold Farm",
                &["gold", "farm"],
                &["battleon"],
                false,
            ),
            script(
                "farm/XPFarm.ts",
                "XP Farm",
                &["xp", "farm"],
                &["icestormarena"],
                false,
            ),
            script(
                "nation/Supplies.ts",
                "Supplies",
                &["nation", "farm"],
                &["tercessuinotlim"],
                false,
            ),
            script(
                "core/CoreBots.ts",
                "CoreBots",
                &["farm"],
                &["battleon"],
                true,
            ),
        ],
    };
    let files = HashMap::from([
        ("farm/GoldFarm.ts".to_owned(), GOLD_SCRIPT.to_owned()),
        (
            repo::CORE_DOCS.to_owned(),
            "# Core\n`Farm.gold(amount)`\n".to_owned(),
        ),
    ]);
    let repo = ScriptRepo::new(bot.paths.clone(), Box::new(FakeRemote { index, files }));
    *bot.read_hooks.script_repo.write() = Some(repo.clone());
    repo
}

#[test]
fn script_search_combines_its_filters() {
    let (bot, _game, base) = start();
    repo_for(&bot);
    // The index is fetched on the first search (never fetched before).
    let s: turu_api_types::ScriptSearch = typed(get(&base, "/scripts/search?tag=farm"));
    assert_eq!((s.matched, s.commit.as_str()), (3, "abc123"));
    assert!(
        s.scripts.iter().all(|r| r.path != "core/CoreBots.ts"),
        "libraries aren't listed"
    );
    let s: turu_api_types::ScriptSearch =
        typed(get(&base, "/scripts/search?tag=farm&map=Battleon"));
    assert_eq!(s.scripts.len(), 1);
    assert_eq!(
        (s.scripts[0].path.as_str(), s.scripts[0].status.as_str()),
        ("farm/GoldFarm.ts", "not_downloaded")
    );
    let s: turu_api_types::ScriptSearch =
        typed(get(&base, "/scripts/search?q=farm&category=nation"));
    assert_eq!(s.matched, 1);
    let s: turu_api_types::ScriptSearch = typed(get(&base, "/scripts/search?tag=farm&limit=1"));
    assert_eq!((s.matched, s.scripts.len()), (3, 1));
}

#[test]
fn script_info_reads_options_once_downloaded() {
    let (bot, _game, base) = start();
    repo_for(&bot);
    let _: turu_api_types::ScriptSearch = typed(get(&base, "/scripts/search"));
    let info: turu_api_types::ScriptDetails = typed(get(&base, "/scripts/info?path=farm/GoldFarm"));
    assert_eq!(
        (info.script.name.as_str(), info.maps.as_slice()),
        ("Gold Farm", ["battleon".to_owned()].as_slice())
    );
    assert!(info.options.is_none());
    assert!(info.options_note.unwrap().contains("download=1"));

    let info: turu_api_types::ScriptDetails =
        typed(get(&base, "/scripts/info?path=farm/GoldFarm.ts&download=1"));
    assert_eq!(info.script.status, "up_to_date");
    let options = info.options.unwrap();
    assert_eq!(options["categories"][0]["options"][0]["name"], "amount");
    assert_eq!(options["categories"][0]["options"][0]["value"], 1000);

    for path in ["../secret", "/etc/passwd", "farm/../../x"] {
        let (code, _) = get(&base, &format!("/scripts/info?path={path}"));
        assert!(code == 400 || code == 404, "{path}: {code}");
    }
    let (code, body) = get(&base, "/scripts/info?path=farm/Nothing");
    assert_eq!((code, body["code"].as_str()), (404, Some("no_script")));
}

#[test]
fn cbo_reads_and_sets_keys_on_one_line_each() {
    let (bot, _game, base) = start();
    let c: turu_api_types::Cbo = typed(get(&base, "/cbo"));
    assert_eq!((c.username.as_str(), c.exists), ("Questwalker", false));
    assert_eq!(c.file, "options/CBO_Storage(Questwalker).txt");

    let set = |body: Value| call("POST", &format!("{base}/cbo"), FULL, Some(body));
    let c: turu_api_types::Cbo = typed(set(
        json!({ "SoloClassSelect": "Warrior", "PrivateRooms": true }),
    ));
    assert_eq!(c.entries["SoloClassSelect"], "Warrior");
    assert_eq!(c.entries["PrivateRooms"], "True");
    let c: turu_api_types::Cbo = typed(set(
        json!({ "PrivateRooms": null, "FarmClassSelect": "Warrior" }),
    ));
    assert!(!c.entries.contains_key("PrivateRooms") && c.exists);

    // Nothing that would write another key, and nothing at all when one is refused.
    for body in [
        json!({ "SoloClassSelect": "Rogue\nPublicDifficult: True" }),
        json!({ "SoloClassSelect": "Rogue: x" }),
        json!({ "Bad Key": "x" }),
        json!({ "SoloClassSelect": "Rogue", "Nested": { "a": 1 } }),
        json!(["not", "an", "object"]),
    ] {
        let (code, _) = set(body.clone());
        assert_eq!(code, 400, "{body}");
    }
    let text = std::fs::read_to_string(bot.paths.cbo_file("Questwalker")).unwrap();
    assert_eq!(text, "SoloClassSelect: Warrior\nFarmClassSelect: Warrior\n");
}

fn script(bot: &Bot, name: &str, body: &str) -> std::path::PathBuf {
    let path = bot.paths.scripts_dir().join(name);
    std::fs::write(
        &path,
        format!(
            "import {{ bot }} from \"turu\";\nexport default function main(): void {{ {body} }}\n"
        ),
    )
    .unwrap();
    path
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The agent reaches every read; `POST /cbo` is a change under its lease (refused while the
/// user's script runs), and the reads answer during a paused script.
#[test]
fn the_agent_reads_any_time_and_sets_cbo_under_the_lease() {
    let (bot, _game, base) = start();
    std::fs::write(bot.paths.quest_data_file(), quest_data().to_string()).unwrap();
    repo_for(&bot);
    let agent = |method: &str, route: &str, body: Option<Value>| {
        call(method, &format!("{base}{route}"), AGENT, body)
    };
    let path = script(
        &bot,
        "paused.ts",
        "bot.log(\"in main\"); for (;;) bot.sleep(20);",
    );
    bot.scripts.load(&path);
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("main runs", || bot.logs.script.text().contains("in main"));
    turu_bot::script::set_paused(&bot, true);
    std::thread::sleep(Duration::from_millis(200));

    for route in [
        "/character",
        "/inventory",
        "/map",
        "/quests",
        "/quests/data?id=2566",
        "/scripts/search?q=gold",
        "/scripts/info?path=farm/GoldFarm",
        "/cbo",
    ] {
        let asked = Instant::now();
        let (code, body) = agent("GET", route, None);
        assert_eq!(code, 200, "{route}: {body}");
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "{route} waited on the pause"
        );
    }
    let (code, body) = agent(
        "POST",
        "/cbo",
        Some(json!({ "SoloClassSelect": "Warrior" })),
    );
    assert_eq!((code, body["code"].as_str()), (409, Some("busy")));

    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());
    let (code, body) = agent(
        "POST",
        "/cbo",
        Some(json!({ "SoloClassSelect": "Warrior" })),
    );
    assert_eq!(code, 200, "{body}");
    assert!(bot.logs.script.text().contains("[agent] POST /cbo"));
}

/// While something runs, a quest the client hasn't loaded isn't loaded for a read: the script's
/// quest packets come first. It's answered as missing, with why.
#[test]
fn quests_arent_loaded_under_a_running_script() {
    let (bot, game, base) = start();
    game.server_quests
        .lock()
        .insert(2566, quest(2566, "Scales for the Smith"));
    let path = script(&bot, "busy.ts", "for (;;) bot.sleep(20);");
    bot.scripts.load(&path);
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script runs", || !bot.runs.all().is_empty());
    let asked = Instant::now();
    let q: turu_api_types::Quests = typed(get(&base, "/quests?id=2566"));
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert_eq!(
        (q.quests.len(), q.missing.as_slice()),
        (0, [2566].as_slice())
    );
    assert!(q.note.unwrap().contains("something runs"));
    assert_eq!(game.count("callGameFunction world.showQuests"), 0);
    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());
}

/// The replies the API had before M2 read into their types too, and a refusal into `ApiError`.
#[test]
fn status_log_and_errors_read_into_their_types() {
    let (bot, _game, base) = start();
    let status: turu_api_types::Status = typed(get(&base, "/status"));
    let place = status.place.unwrap();
    assert_eq!(
        (status.logged_in, place.map.as_str(), place.level),
        (Some(true), "battleon", 42)
    );
    bot.log("Farming gold".to_owned());
    let page: turu_api_types::LogPage = typed(get(&base, "/log?type=script&since=0"));
    assert!(page.lines.iter().any(|l| l.text.contains("Farming gold")));
    assert_eq!(page.next, page.lines.len() as u64);

    // Before the game loads: no `loggedIn`, no place.
    bot.state.lock().game_loaded = false;
    let status: turu_api_types::Status = typed(get(&base, "/status"));
    assert!(status.logged_in.is_none() && status.place.is_none());

    let (code, body) = get(&base, "/inventory?container=pockets");
    assert_eq!(code, 400);
    let error: turu_api_types::ApiError = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(serde_json::to_value(&error).unwrap(), body);
    assert_eq!(error.code, "invalid_parameter");
}

/// `download=1` writes scripts: for the agent it's a change, refused under the user's run and
/// logged; without it, a read.
#[test]
fn an_agents_script_download_is_under_the_lease() {
    let (bot, _game, base) = start();
    repo_for(&bot);
    let agent = |route: &str| call("GET", &format!("{base}{route}"), AGENT, None);
    let path = script(&bot, "busy.ts", "for (;;) bot.sleep(20);");
    bot.scripts.load(&path);
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script runs", || !bot.runs.all().is_empty());
    let (code, body) = agent("/scripts/info?path=farm/GoldFarm.ts&download=1");
    assert_eq!((code, body["code"].as_str()), (409, Some("busy")), "{body}");
    let (code, _) = agent("/scripts/info?path=farm/GoldFarm.ts");
    assert_eq!(code, 200);
    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());

    let (code, body) = agent("/scripts/info?path=farm/GoldFarm.ts&download=1");
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["status"], "up_to_date");
    assert!(bot.logs.script.text().contains("[agent] GET /scripts/info"));
}

/// An old CoreBots key is set by its new name, and a key the file has twice ends up once.
#[test]
fn cbo_keeps_one_of_each_key() {
    let (bot, _game, base) = start();
    let file = bot.paths.cbo_file("Questwalker");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "SoloClassSelect: Rogue\nPrivateRooms: True\nSoloClassSelect: Mage\n",
    )
    .unwrap();
    let set = |body: Value| call("POST", &format!("{base}/cbo"), FULL, Some(body));
    let c: turu_api_types::Cbo = typed(set(
        json!({ "SoloClassSelect": "Warrior", "HelmDodgeSelect": "Hood" }),
    ));
    assert_eq!(c.entries["SoloClassSelect"], "Warrior");
    assert_eq!(c.entries["Helm3Select"], "Hood");
    assert!(!c.entries.contains_key("HelmDodgeSelect"));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        text,
        "SoloClassSelect: Warrior\nPrivateRooms: True\nHelm3Select: Hood\n"
    );
    let (code, body) = set(json!(["not", "an", "object"]));
    assert_eq!((code, body["code"].as_str()), (400, Some("invalid_body")));
}

/// `/scripts/core-docs` fetches the reference at the index's commit (the index first, when never
/// fetched), keeps it, and answers the kept copy when a later fetch fails.
#[test]
fn core_docs_are_fetched_with_the_index_and_kept() {
    let (bot, _game, base) = start();
    repo_for(&bot);
    let docs: turu_api_types::CoreDocs = typed(get(&base, "/scripts/core-docs"));
    assert_eq!(docs.commit, "abc123");
    assert!(docs.text.contains("Farm.gold"), "{}", docs.text);
    assert!(bot.paths.root.join("scripts-core-api.json").is_file());
    // A repository without the file, at another commit: the kept copy answers.
    let mut index = Index {
        version: repo::INDEX_VERSION,
        commit: "def456".into(),
        ..Index::default()
    };
    index.generated = "2026-11-30T00:00:00Z".into();
    let empty = ScriptRepo::new(
        bot.paths.clone(),
        Box::new(FakeRemote {
            index,
            files: HashMap::new(),
        }),
    );
    empty.refresh().unwrap();
    *bot.read_hooks.script_repo.write() = Some(empty);
    let docs: turu_api_types::CoreDocs = typed(get(&base, "/scripts/core-docs"));
    assert_eq!(docs.commit, "abc123", "the older copy");
}

/// `/script/start`'s JSON form downloads the script first (with `download`), saves its options
/// and starts it; one not in the repository starts and downloads nothing.
#[test]
fn a_json_start_downloads_the_script_first() {
    let (bot, _game, base) = start();
    repo_for(&bot);
    let start = |body: Value| call("POST", &format!("{base}/script/start"), FULL, Some(body));
    let (code, body) = start(json!({ "path": "farm/Nowhere", "download": true }));
    assert_eq!((code, &body["code"]), (404, &json!("no_script")), "{body}");
    assert!(bot.scripts.loaded().is_none());

    let (code, body) = start(json!({ "path": "farm/GoldFarm", "download": true,
                                     "options": { "amount": 5 } }));
    assert_eq!(code, 200, "{body}");
    // As turu-mcp's `run_script` reads it, every field kept.
    let started: turu_api_types::ScriptStarted = typed((code, body.clone()));
    assert_eq!(started.options, "saved");
    assert!(started.run.id > 0, "{body}");
    assert_eq!(
        (started.run.kind.as_str(), started.run.holder.as_str()),
        ("script", "user"),
        "{body}"
    );
    assert_eq!(started.run.what.as_deref(), Some("GoldFarm.ts"));
    assert_eq!(
        serde_json::to_value(started.cursor).unwrap(),
        body["cursor"]
    );
    assert!(bot.paths.scripts_dir().join("farm/GoldFarm.ts").is_file());
    let started = Instant::now();
    while bot.scripts.is_running() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the script didn't end"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(bot.logs.script.text().contains("gold"));
    let saved = std::fs::read_to_string(bot.paths.script_options_file("GoldFarm")).unwrap();
    assert!(saved.contains("amount=5"), "{saved}");
}
