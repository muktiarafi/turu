//! The web monitor's Vault (docs/MONITOR_CONTROL_PROPOSAL.md, M3) against a fake game: the control
//! API's routes for the bag, the bank, loadouts, drops and quests, and the same through the
//! monitor, with and without the answer it asks the person at the machine for.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};
use turu_bot::loadouts::{self, Loadout};
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};
use turu_bot::monitor::{Hub, push};
use turu_bot::{Bot, FlashArg, FlashHost, HostError, control_api, script};

/// What the fake game holds.
struct World {
    logged_in: bool,
    inventory: Vec<Value>,
    bank: Vec<Value>,
    temp: Vec<Value>,
    bag_full: bool,
    /// `world.questTree`.
    quests: Value,
    /// The quest whose turn-in the game refuses.
    stubborn: Option<i64>,
    /// What falls while the next pickup is on its way.
    falls: Option<(i64, &'static str)>,
    packets: Vec<String>,
    calls: Vec<String>,
}

struct Game {
    world: Mutex<World>,
    bot: OnceLock<Weak<Bot>>,
}

fn item(id: i64, name: &str, category: &str, slot: &str) -> Value {
    json!({
        "ItemID": id, "CharItemID": id * 10, "sName": name, "sType": category, "sES": slot,
        "bEquip": false, "iQty": 1, "iStk": 1
    })
}

fn with(mut item: Value, more: Value) -> Value {
    for (key, value) in more.as_object().unwrap() {
        item[key] = value.clone();
    }
    item
}

impl World {
    fn packet(&mut self, bot: &Bot, packet: &str) {
        self.packets.push(packet.to_owned());
        let parts: Vec<&str> = packet.split('%').collect();
        let id = || parts[5].parse::<i64>().unwrap();
        let at = |list: &[Value], id: i64| list.iter().position(|i| i["ItemID"] == id);
        match parts.get(3).copied() {
            Some("equipItem") => {
                let slot = at(&self.inventory, id()).map(|i| self.inventory[i]["sES"].clone());
                for i in &mut self.inventory {
                    if Some(&i["sES"]) == slot.as_ref() {
                        i["bEquip"] = json!(i["ItemID"] == id());
                    }
                }
            }
            Some("bankToInv") => {
                if let Some(i) = at(&self.bank, id()) {
                    self.inventory.push(self.bank.remove(i));
                }
            }
            Some("bankFromInv") => {
                if let Some(i) = at(&self.inventory, id()) {
                    self.bank.push(self.inventory.remove(i));
                }
            }
            // The game's answers do this (`packets.rs`).
            Some("loadBank") => bot.state.lock().bank_loaded = true,
            Some("getDrop") => {
                bot.state.lock().drops.remove(&id());
                if let Some((id, name)) = self.falls.take() {
                    drop_items(bot, &[(id, name)]);
                }
            }
            _ => {}
        }
    }

    fn answer(&mut self, bot: &Bot, name: &str, args: &[FlashArg]) -> String {
        let text = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        match (name, text(0).as_str()) {
            ("isLoggedIn", _) => self.logged_in.to_string(),
            ("callGameFunction", "sfc.sendString") => {
                self.packet(bot, &text(1));
                "true".into()
            }
            ("callGameFunction", "world.isQuestInProgress") => {
                (!self.quests[text(1)]["status"].is_null()).to_string()
            }
            ("callGameFunction", "world.acceptQuest") => {
                self.quests[text(1)]["status"] = json!("p");
                "null".into()
            }
            ("callGameFunction", "world.tryQuestComplete") => {
                if self.stubborn != text(1).parse().ok() {
                    self.quests[text(1)]["status"] = Value::Null;
                }
                "null".into()
            }
            ("callGameFunction", "world.abandonQuest") => {
                self.quests[text(1)]["status"] = Value::Null;
                "null".into()
            }
            ("callGameFunction", _) => "true".into(),
            ("inventoryHasSpaceFor", _) => (!self.bag_full).to_string(),
            ("hasInventoryCategories", _) => "true".into(),
            ("rejectExcept", _) => "true".into(),
            ("inventoryBagUsedSlots", _) => self.inventory.len().to_string(),
            ("isNull", path) => self.get(path).is_null().to_string(),
            ("getGameObject" | "getGameObjectS", path) => self.get(path).to_string(),
            _ => "null".into(),
        }
    }

    fn get(&self, path: &str) -> Value {
        match path {
            "loginInfo.strUsername" => json!("Questwalker"),
            "world.myAvatar.items" => self.inventory.clone().into(),
            "world.myAvatar.tempitems" => self.temp.clone().into(),
            "world.bankinfo.items" => self.bank.clone().into(),
            "world.curRoom" => json!(7),
            "world" | "world.myAvatar" => json!({}),
            "world.myAvatar.dataLeaf.intState" => json!(1),
            "world.myAvatar.dataLeaf.intLevel" => json!(100),
            "world.myAvatar.objData.iBagSlots" => json!(40),
            "world.myAvatar.objData.iBankSlots" => json!(100),
            "world.myAvatar.iBankCount" => json!(self.bank.len()),
            "world.strMapName" => json!("battleon"),
            "world.questTree" => self.quests.clone(),
            _ => match path.strip_prefix("world.questTree.") {
                Some(rest) => rest
                    .split('.')
                    .fold(self.quests.clone(), |at, part| at[part].clone()),
                None => Value::Null,
            },
        }
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let bot = self.bot.get().and_then(Weak::upgrade).expect("the bot");
        if let Some(FlashArg::String(first)) = args.first() {
            self.world.lock().calls.push(first.clone());
        }
        let single = |n: &str, a: Vec<FlashArg>| self.world.lock().answer(&bot, n, &a);
        if let Some(answer) = turu_bot::testing::batched(name, &args, single) {
            return Ok(answer);
        }
        Ok(self.world.lock().answer(&bot, name, &args))
    }
}

fn quest(id: i64, name: &str, status: Option<&str>) -> Value {
    json!({
        "QuestID": id, "sName": name, "iLvl": 5, "bUpg": 0, "bOnce": 0, "status": status,
        "iSlot": -1, "iValue": 0, "sField": "", "iIndex": -1,
        "oItems": { "100": { "ItemID": 100, "sName": "Dusk Shard", "iQty": 1 } },
        "turnin": [{ "ItemID": 100, "iQty": 5 }],
        "oRewards": { "itemsC": { "500": { "ItemID": 500, "sName": "Dusk Cape", "iQty": 1 } } },
        "reward": [{ "ItemID": 500, "iQty": 1, "iType": 0, "iRate": 40 }]
    })
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A bot in game, with a data folder of its own.
fn playing() -> (Arc<Bot>, Arc<Game>) {
    crate::common::data_dir();
    let root = std::env::temp_dir().join(format!(
        "turu-test-vault-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root });
    bot.options.write().action_delay = 0;
    let worn = json!({ "bEquip": true });
    let game = Arc::new(Game {
        world: Mutex::new(World {
            logged_in: true,
            inventory: vec![
                with(item(1, "Legion Revenant", "Class", "ar"), worn.clone()),
                with(item(2, "Necrotic Sword", "Sword", "Weapon"), worn),
                item(3, "Dusk Blade", "Sword", "Weapon"),
                with(
                    item(100, "Dusk Shard", "Item", "None"),
                    json!({ "bCoins": 1, "iQty": 3, "iStk": 100 }),
                ),
                item(5, "Void Highlord", "Class", "ar"),
            ],
            bank: vec![item(4, "Hollowborn Reaper", "Cape", "ba")],
            temp: vec![with(
                item(200, "Slime Sample", "Item", "None"),
                json!({ "bTemp": 1, "iQty": 2, "iStk": 5 }),
            )],
            bag_full: false,
            quests: json!({
                "10": quest(10, "Shards for the Smith", Some("p")),
                "11": quest(11, "Ready to Hand In", Some("c")),
                "12": quest(12, "Not Started", None)
            }),
            stubborn: None,
            falls: None,
            packets: Vec::new(),
            calls: Vec::new(),
        }),
        bot: OnceLock::new(),
    });
    game.bot.set(Arc::downgrade(&bot)).ok();
    bot.set_host(Some(game.clone()));
    bot.state.lock().game_loaded = true;
    std::fs::write(
        bot.paths.quest_data_file(),
        json!([
            { "ID": 10, "Name": "Shards for the Smith", "Level": 5 },
            { "ID": 11, "Name": "Ready to Hand In", "Level": 5 },
            { "ID": 12, "Name": "Not Started", "Level": 5 }
        ])
        .to_string(),
    )
    .unwrap();
    (bot, game)
}

fn drop_items(bot: &Bot, items: &[(i64, &str)]) {
    for (id, name) in items {
        let item = serde_json::from_value(item(*id, name, "Item", "None")).unwrap();
        bot.state.lock().drops.insert(*id, item);
    }
}

fn get(bot: &Arc<Bot>, route: &str) -> Value {
    let (status, reply) = control_api::local(bot, false, route, b"");
    assert_eq!(status, 200, "{route}: {reply}");
    reply
}

fn post(bot: &Arc<Bot>, route: &str) -> Value {
    let (status, reply) = control_api::local(bot, true, route, b"");
    assert_eq!(status, 200, "{route}: {reply}");
    reply
}

/// The code of a POST that's refused as `status`.
fn refused(bot: &Arc<Bot>, status: u16, route: &str) -> String {
    let (got, reply) = control_api::local(bot, true, route, b"");
    assert_eq!(got, status, "{route}: {reply}");
    reply["code"].as_str().unwrap().to_owned()
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run_a_script(bot: &Arc<Bot>, dir: &Path) {
    let path = dir.join("Farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\nexport default function main(): void { while (true) bot.sleep(50); }\n",
    )
    .unwrap();
    bot.scripts.load(&path);
    script::start_silent(bot).unwrap();
    eventually("script", || {
        bot.scripts.status() == script::ScriptStatus::Running
    });
}

fn names(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap();
    list.iter().map(|v| v.as_str().unwrap()).collect()
}

#[test]
fn items_move_between_the_bag_and_the_bank() {
    let (bot, game) = playing();
    // Never loaded: the bank's items aren't known, and the bag says what can be worn.
    let bag = get(&bot, "/inventory?container=inventory&full=1");
    let slot = |id: i64| {
        let items = bag["inventory"]["items"].as_array().unwrap();
        items.iter().find(|i| i["id"] == id).unwrap()["slot"].clone()
    };
    assert_eq!(
        (slot(1), slot(3), slot(100)),
        (json!("Class"), json!("Weapon"), Value::Null)
    );
    assert_eq!(
        get(&bot, "/inventory?container=bank")["bank"]["loaded"],
        false
    );

    let moved = post(&bot, "/inventory/to-bank?item=100");
    assert_eq!(moved, json!({ "moved": true, "item": "Dusk Shard" }));
    let packets = std::mem::take(&mut game.world.lock().packets);
    assert!(packets[0].contains("%loadBank%"), "{packets:?}");
    assert_eq!(packets[1], "%xt%zm%bankFromInv%7%100%1000%");
    let moved = post(&bot, "/bank/to-inventory?item=Dusk%20Shard");
    assert_eq!(moved["moved"], true, "{moved}");

    for (route, reason) in [
        ("/inventory/to-bank?item=999", "no_item"),
        ("/inventory/to-bank?item=2", "equipped"),
        ("/inventory/to-bank?item=5", "not_bankable"),
        ("/bank/to-inventory?item=100", "no_item"),
    ] {
        let reply = post(&bot, route);
        assert_eq!(reply["reason"], reason, "{route}: {reply}");
        assert_eq!(reply["moved"], false);
        assert!(!reply["message"].as_str().unwrap().is_empty());
    }
    game.world.lock().bag_full = true;
    let reply = post(&bot, "/bank/to-inventory?item=4");
    assert_eq!(reply["reason"], "bag_full");
    assert_eq!(
        refused(&bot, 400, "/bank/to-inventory"),
        "missing_parameter"
    );

    let banked = post(&bot, "/bank/deposit-ac-misc");
    assert_eq!(banked, json!({ "banked": ["Dusk Shard"], "left": 0 }));
}

/// The agent token reaches the vault's checked routes (`turu-mcp`'s tools use them) under its
/// rules: each is refused while the user's script runs, a quest that isn't in the quest data is
/// never asked of the server, and giving up the last quest it registered ends its turn-ins.
#[test]
fn the_agent_uses_the_vault_under_its_rules() {
    use turu_bot::agent::Scope;
    let (bot, game) = playing();
    std::fs::write(
        bot.paths.agent_config_file(),
        json!({ "actionsPerMinute": 1000 }).to_string(),
    )
    .unwrap();
    let agent =
        |post: bool, route: &str| control_api::local_as(&bot, Scope::Agent, post, route, b"");
    let done = |post: bool, route: &str| {
        let (status, reply) = agent(post, route);
        assert_eq!(status, 200, "{route}: {reply}");
        reply
    };
    let mut farm = Loadout::default().renamed("Farm");
    farm.weapon = "Dusk Blade".into();
    loadouts::save(
        &loadouts::path_for(&bot.paths.loadouts_dir(), "Questwalker"),
        &[farm],
    )
    .unwrap();

    drop_items(
        &bot,
        &[(300, "Slime Drop"), (301, "Old Boot"), (302, "Late Find")],
    );
    assert_eq!(done(false, "/drops")["items"].as_array().unwrap().len(), 3);
    // Several at once, one of them twice and one that isn't there.
    let reply = done(true, "/drops/pickup?ids=300,301,300,9");
    assert_eq!(names(&reply["picked"]), ["Slime Drop", "Old Boot"]);
    assert_eq!(reply["left"][0]["item"], "9");
    assert_eq!(
        names(&done(true, "/drops/reject-all?ids=302")["rejected"]),
        ["Late Find"]
    );

    assert_eq!(
        done(true, "/inventory/to-bank?item=1")["reason"],
        "equipped"
    );
    assert_eq!(done(true, "/inventory/to-bank?item=100")["moved"], true);
    assert_eq!(done(true, "/bank/to-inventory?item=100")["moved"], true);
    assert_eq!(
        done(false, "/loadouts")["loadouts"][0]["id"],
        "account:Farm"
    );
    assert_eq!(
        names(&done(true, "/loadout/equip?name=Farm")["equipped"]),
        ["Dusk Blade"]
    );
    // It can't write over the user's sets.
    assert_eq!(agent(true, "/loadout/save?name=Farm&replace=1").0, 403);

    game.world.lock().calls.clear();
    let reply = done(true, "/quests/accept?id=999999");
    assert_eq!(reply["reason"], "no_quest", "{reply}");
    let calls = std::mem::take(&mut game.world.lock().calls);
    assert!(
        !calls
            .iter()
            .any(|c| c.contains("showQuests") || c.contains("acceptQuest")),
        "{calls:?}"
    );
    assert_eq!(done(true, "/quests/complete?id=10")["reason"], "not_ready");

    // Its registered quest and the turn-ins are its helpers: given up, they aren't any more, so a
    // quest the user registers afterwards outlives its `/stop`.
    done(true, "/quest/register?id=10&known=1");
    assert_eq!(done(true, "/quests/abandon?id=10")["done"], true);
    assert!(bot.quests.registered().is_empty());
    post(&bot, "/quest/register?id=11&known=1");
    done(true, "/stop");
    assert_eq!(bot.quests.registered(), [11]);
    post(&bot, "/quest/unregister?id=11");

    let root = bot.paths.root.clone();
    run_a_script(&bot, &root);
    let packets = game.world.lock().packets.len();
    for route in [
        "/drops/pickup?ids=300",
        "/drops/pickup-all",
        "/drops/reject-all",
        "/quests/accept?id=12",
        "/quests/complete?id=11",
        "/quests/abandon?id=11",
        "/inventory/to-bank?item=100",
        "/bank/to-inventory?item=4",
        "/loadout/equip?name=Farm",
        "/skills/use?index=1",
        "/combat/attack",
        "/combat/cancel-target",
    ] {
        let (status, reply) = agent(true, route);
        assert_eq!((status, &reply["code"]), (409, &json!("busy")), "{route}");
        let sep = if route.contains('?') { '&' } else { '?' };
        let (status, _) = agent(true, &format!("{route}{sep}stop=1"));
        assert_eq!(status, 403, "{route}");
    }
    assert!(bot.scripts.is_running());
    assert_eq!(game.world.lock().packets.len(), packets);
    for route in ["/drops", "/loadouts"] {
        done(false, route);
    }
}

/// What moves gear waits for a script to be stopped; drops and quests go on beside it.
#[test]
fn gear_waits_for_a_script_and_drops_do_not() {
    let (bot, game) = playing();
    let root = bot.paths.root.clone();
    let mut farm = Loadout::default().renamed("Farm");
    farm.weapon = "Dusk Blade".into();
    loadouts::save(
        &loadouts::path_for(&bot.paths.loadouts_dir(), "Questwalker"),
        &[farm],
    )
    .unwrap();
    let gear = [
        "/equip?item=3",
        "/bank/load",
        "/inventory/to-bank?item=100",
        "/bank/to-inventory?item=4",
        "/bank/deposit-ac-misc",
        "/loadout/equip?name=Farm",
    ];
    run_a_script(&bot, &root);
    for route in gear {
        assert_eq!(refused(&bot, 409, route), "script_running", "{route}");
    }
    assert!(game.world.lock().packets.is_empty());
    drop_items(&bot, &[(300, "Slime Drop")]);
    assert_eq!(
        names(&post(&bot, "/drops/pickup?id=300")["picked"]),
        ["Slime Drop"]
    );
    assert_eq!(post(&bot, "/quests/abandon?id=10")["done"], true);
    assert!(bot.scripts.is_running());
    for route in gear {
        if !bot.scripts.is_running() {
            run_a_script(&bot, &root);
        }
        let sep = if route.contains('?') { '&' } else { '?' };
        let reply = post(&bot, &format!("{route}{sep}stop=1"));
        assert_eq!(reply["stoppedScript"], "Farm.ts", "{route}: {reply}");
        assert!(!bot.scripts.is_running(), "{route}: it stays stopped");
    }
}

#[test]
fn drops_are_picked_up_or_rejected() {
    let (bot, game) = playing();
    drop_items(
        &bot,
        &[(300, "Slime Drop"), (301, "Old Boot"), (302, "Late Find")],
    );
    let drops = get(&bot, "/drops");
    assert_eq!(drops["items"].as_array().unwrap().len(), 3);
    assert_eq!(
        (&drops["running"], &drops["acceptAc"]),
        (&json!(false), &json!(false))
    );

    let reply = post(&bot, "/drops/pickup?id=300");
    assert_eq!(
        reply,
        json!({ "picked": ["Slime Drop"], "rejected": [], "left": [] })
    );
    // Gone already: said, with nothing sent.
    let sent = game.world.lock().packets.len();
    let reply = post(&bot, "/drops/pickup?id=300");
    assert_eq!(reply["left"][0]["reason"], "isn't on the ground any more");
    assert_eq!(game.world.lock().packets.len(), sent);

    assert_eq!(
        refused(&bot, 400, "/drops/pickup?id=1&ids=2"),
        "invalid_parameter"
    );
    assert_eq!(
        refused(&bot, 400, "/drops/pickup?ids=1,x"),
        "invalid_parameter"
    );
    assert_eq!(refused(&bot, 400, "/drops/pickup"), "missing_parameter");

    // What fell since the person looked stays.
    let reply = post(&bot, "/drops/reject-all?ids=300,301");
    assert_eq!(names(&reply["rejected"]), ["Old Boot"]);
    assert_eq!(get(&bot, "/drops")["items"][0]["name"], "Late Find");
    assert_eq!(
        refused(&bot, 400, "/drops/reject-all?ids=1,x"),
        "invalid_parameter"
    );

    game.world.lock().bag_full = true;
    let reply = post(&bot, "/drops/pickup-all");
    assert_eq!(
        reply["left"],
        json!([{ "item": "Late Find", "reason": "the bag has no room for it" }])
    );
    game.world.lock().bag_full = false;
    assert_eq!(
        names(&post(&bot, "/drops/pickup-all")["picked"]),
        ["Late Find"]
    );
    assert_eq!(get(&bot, "/drops")["items"], json!([]));
}

/// A quest is looked up before the server is asked for it: an ID that doesn't exist disconnects.
#[test]
fn quests_are_looked_up_accepted_and_handed_in() {
    let (bot, game) = playing();
    let quests = get(&bot, "/quests");
    let ids: Vec<_> = quests["quests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["id"].clone())
        .collect();
    assert_eq!(ids, [10, 11]);
    assert_eq!(quests["quests"][0]["requirements"][0]["have"], 3);

    let act = |route: &str| {
        game.world.lock().calls.clear();
        let reply = post(&bot, route);
        let calls = std::mem::take(&mut game.world.lock().calls);
        (reply, calls)
    };
    let (reply, calls) = act("/quests/accept?id=999999");
    assert_eq!(reply["reason"], "no_quest", "{reply}");
    assert!(
        !calls
            .iter()
            .any(|c| c.contains("showQuests") || c.contains("acceptQuest")),
        "{calls:?}"
    );
    assert_eq!(
        refused(&bot, 400, "/quest/register?id=999999&known=1"),
        "invalid_parameter"
    );
    assert!(bot.quests.registered().is_empty());

    assert_eq!(act("/quests/accept?id=10").0["reason"], "in_progress");
    let (reply, _) = act("/quests/accept?id=12");
    assert_eq!(
        reply,
        json!({ "id": 12, "name": "Not Started", "done": true })
    );
    assert_eq!(act("/quests/abandon?id=12").0["done"], true);
    assert_eq!(act("/quests/abandon?id=12").0["reason"], "not_in_progress");

    let (reply, calls) = act("/quests/complete?id=10");
    assert_eq!(reply["reason"], "not_ready");
    assert_eq!(
        reply["message"],
        "Shards for the Smith isn't ready to turn in: 3 of 5 Dusk Shard"
    );
    assert!(
        !calls.iter().any(|c| c.contains("tryQuestComplete")),
        "{calls:?}"
    );
    assert_eq!(
        refused(&bot, 400, "/quests/complete?id=11&reward=7"),
        "invalid_parameter"
    );
    game.world.lock().stubborn = Some(11);
    assert_eq!(act("/quests/complete?id=11").0["reason"], "refused");
    game.world.lock().stubborn = None;
    assert_eq!(act("/quests/complete?id=11&reward=500").0["done"], true);

    post(&bot, "/quest/register?id=10&known=1");
    assert_eq!(get(&bot, "/quests")["registered"], json!([10]));
    post(&bot, "/quest/unregister?id=10");
    assert!(bot.quests.registered().is_empty());
}

#[test]
fn loadouts_of_the_account_the_army_and_corebots() {
    let (bot, _game) = playing();
    let named = |name: &str, weapon: &str| {
        let mut l = Loadout::default().renamed(name);
        l.weapon = weapon.into();
        l
    };
    let own = loadouts::path_for(&bot.paths.loadouts_dir(), "Questwalker");
    loadouts::save(&own, &[named("Farm", "Dusk Blade")]).unwrap();
    loadouts::save(
        &bot.paths.army_loadouts_file(),
        &[named("farm", "Necrotic Sword"), named("Boss", "Lost Axe")],
    )
    .unwrap();
    let cbo = bot.paths.cbo_file("Questwalker");
    std::fs::create_dir_all(cbo.parent().unwrap()).unwrap();
    std::fs::write(
        cbo,
        "SoloClassSelect: Legion Revenant\nSoloEquipCheck: True\nWeapon1Select: Necrotic Sword\n\
         FarmClassSelect: [Current]\nFarmEquipCheck: False\nWeapon2Select: Dusk Blade\n\
         BossClassSelect: Void Highlord\nBossEquipCheck: False\nCape4Select: Hollowborn Reaper\n",
    )
    .unwrap();

    let reply = get(&bot, "/loadouts");
    let rows = reply["loadouts"].as_array().unwrap();
    let ids: Vec<_> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["account:Farm", "army:Boss", "cbo:Solo", "cbo:Boss"]);
    assert_eq!(rows[0]["overridesArmy"], true);
    assert_eq!(
        rows[0]["items"],
        json!([{ "slot": "Weapon", "name": "Dusk Blade", "place": "bag" }])
    );
    assert_eq!(rows[1]["items"][0]["place"], "unknown");
    assert_eq!(rows[2]["worn"], true);
    assert_eq!(
        rows[3]["items"].as_array().unwrap().len(),
        1,
        "the role's gear is off"
    );

    // A plain name is the account's first; a prefix reaches the army's.
    let report = post(&bot, "/loadout/equip?name=farm");
    assert_eq!(
        (&report["source"], &report["name"]),
        (&json!("account"), &json!("Farm"))
    );
    assert_eq!(names(&report["equipped"]), ["Dusk Blade"]);
    let report = post(&bot, "/loadout/equip?name=army%3AFarm");
    assert_eq!(names(&report["equipped"]), ["Necrotic Sword"]);
    let report = post(&bot, "/loadout/equip?name=Boss");
    assert_eq!(
        (&report["source"], names(&report["missing"])),
        (&json!("army"), vec!["Lost Axe"])
    );
    let report = post(&bot, "/loadout/equip?name=cbo%3ABoss");
    assert_eq!(names(&report["equipped"]), ["Void Highlord"]);
    assert_eq!(
        refused(&bot, 404, "/loadout/equip?name=Nothing"),
        "no_loadout"
    );

    // Saving asks before it replaces one, and a name another source's prefix has is refused.
    let saved = post(&bot, "/loadout/save?name=Mine");
    assert_eq!(
        saved,
        json!({ "saved": true, "name": "Mine", "source": "account" })
    );
    let saved = post(&bot, "/loadout/save?name=mine");
    assert_eq!(
        (&saved["saved"], &saved["reason"]),
        (&json!(false), &json!("exists"))
    );
    assert_eq!(
        post(&bot, "/loadout/save?name=mine&replace=1")["saved"],
        true
    );
    assert_eq!(post(&bot, "/loadout/save?name=Mine&to=army")["saved"], true);
    let list = loadouts::load(&own).unwrap();
    assert_eq!(
        list.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["Farm", "Mine"]
    );
    assert_eq!(list[1].class, "Void Highlord");
    for bad in ["army%3AMine", "Currently%20Equipped", "a%0Ab"] {
        let route = format!("/loadout/save?name={bad}");
        assert_eq!(refused(&bot, 400, &route), "invalid_parameter", "{bad}");
    }

    // A file that can't be read is said, and not written over.
    std::fs::write(&own, "not json").unwrap();
    let reply = get(&bot, "/loadouts");
    assert_eq!(reply["problems"].as_array().unwrap().len(), 1, "{reply}");
    let (status, _) = control_api::local(&bot, true, "/loadout/save?name=Mine", b"");
    assert_eq!(status, 500);
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "not json");
}

/// Two clients that save at once both keep theirs.
#[test]
fn loadouts_saved_at_once_are_all_kept() {
    let (bot, _game) = playing();
    std::thread::scope(|scope| {
        for i in 0..6 {
            let bot = &bot;
            scope.spawn(move || {
                let saved = post(bot, &format!("/loadout/save?name=Set{i}&to=army"));
                assert_eq!(saved["saved"], true, "{saved}");
            });
        }
    });
    assert_eq!(
        loadouts::load(&bot.paths.army_loadouts_file())
            .unwrap()
            .len(),
        6
    );
}

/// Accept AC Drops picks the AC ones up first, and what falls while it waits for that stays.
#[test]
fn a_drop_that_fell_meanwhile_isnt_rejected() {
    let (bot, game) = playing();
    bot.options.write().accept_ac_drops = true;
    drop_items(&bot, &[(301, "Old Boot")]);
    let coins = with(item(300, "AC Gem", "Item", "None"), json!({ "bCoins": 1 }));
    let coins = serde_json::from_value(coins).unwrap();
    bot.state.lock().drops.insert(300, coins);
    game.world.lock().falls = Some((302, "Late Find"));
    let reply = post(&bot, "/drops/reject-all?ids=300,301");
    assert_eq!(names(&reply["picked"]), ["AC Gem"], "{reply}");
    assert_eq!(names(&reply["rejected"]), ["Old Boot"]);
    assert_eq!(get(&bot, "/drops")["items"][0]["name"], "Late Find");
}

/// A script that waits for a relogin isn't stopped for gear that can't be changed anyway.
#[test]
fn nothing_is_stopped_while_logged_out() {
    let (bot, game) = playing();
    run_a_script(&bot, &bot.paths.root);
    game.world.lock().logged_in = false;
    // What was read a moment ago is kept that long.
    eventually("logout", || {
        !turu_bot::api::player::logged_in(&bot).unwrap()
    });
    for route in ["/equip?item=3&stop=1", "/bank/load?stop=1"] {
        assert_eq!(refused(&bot, 409, route), "not_logged_in", "{route}");
        assert!(bot.scripts.is_running(), "{route}");
    }
    assert_eq!(
        refused(&bot, 409, "/quest/register?id=10&known=1"),
        "not_logged_in"
    );
    assert!(bot.quests.registered().is_empty());
}

/// `stop=1` stops a playlist too, says what was running, and nothing starts again after.
#[test]
fn a_playlist_is_stopped_and_named() {
    let (bot, _game) = playing();
    let path = bot.paths.root.join("Farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\nexport default function main(): void { while (true) bot.sleep(50); }\n",
    )
    .unwrap();
    bot.scheduler.add(&path).unwrap();
    bot.scheduler.start(&bot).unwrap();
    eventually("script", || bot.scripts.is_running());
    assert_eq!(refused(&bot, 409, "/equip?item=3"), "script_running");
    let reply = post(&bot, "/equip?item=3&stop=1");
    assert_eq!(reply["stoppedScript"], "Farm.ts", "{reply}");
    assert!(!bot.scheduler.is_running() && !bot.scripts.is_running());
}

/// The Loadouts Manager sets a broken file aside, not one another client was writing.
#[test]
fn a_file_that_reads_again_isnt_set_aside() {
    let (bot, _game) = playing();
    let file = bot.paths.army_loadouts_file();
    let bad = file.with_extension("json.bad");
    loadouts::save(&file, &[Loadout::default().renamed("Farm")]).unwrap();
    let list = loadouts::load_or_set_aside(&bot.paths, &file, &bad).unwrap();
    assert!(list.len() == 1 && file.exists() && !bad.exists());
    std::fs::write(&file, "[{").unwrap();
    assert!(loadouts::load_or_set_aside(&bot.paths, &file, &bad).is_err());
    assert!(!file.exists() && bad.exists());
}

#[test]
fn the_vault_needs_a_login() {
    let (bot, game) = playing();
    game.world.lock().logged_in = false;
    for route in ["/inventory", "/gear", "/drops", "/quests", "/loadouts"] {
        let (status, reply) = control_api::local(&bot, false, route, b"");
        assert_eq!(
            (status, &reply["code"]),
            (409, &json!("not_logged_in")),
            "{route}"
        );
    }
    for route in [
        "/inventory/to-bank?item=100",
        "/bank/deposit-ac-misc",
        "/loadout/equip?name=Farm",
        "/loadout/save?name=Farm",
        "/drops/pickup?id=1",
        "/drops/pickup-all",
        "/drops/reject-all",
        "/quests/accept?id=12",
        "/quests/complete?id=10",
        "/quests/abandon?id=10",
    ] {
        assert_eq!(refused(&bot, 409, route), "not_logged_in", "{route}");
    }
}

// --- through the monitor -----------------------------------------------------------------

const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

fn hub_of(bot: &Arc<Bot>) -> Arc<Hub> {
    let bot = bot.clone();
    let hub = Hub::new(None);
    hub.set_tabs(Arc::new(move || {
        vec![Source {
            id: "tab:0".into(),
            label: "Tab 1".into(),
            bot: bot.clone(),
        }]
    }));
    hub.refresh_tabs();
    hub.start();
    hub
}

fn serve(bot: &Arc<Bot>, allow_control: bool) -> (Server, String) {
    let server = Server::start(
        "127.0.0.1:0".parse().unwrap(),
        Key::new("0123456789abcdef0123456789abcdef".into()),
        Key::new(PUSH_KEY.into()),
        hub_of(bot),
        "test".into(),
        allow_control,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    (server, base)
}

fn ask(base: &str, path: &str, post: bool) -> (u16, Value) {
    let url = format!("{base}{path}");
    let request = if post {
        crate::common::http()
            .post(url)
            .header(reqwest::header::ORIGIN, base)
    } else {
        crate::common::http().get(url)
    };
    let response = request.timeout(Duration::from_secs(60)).send().unwrap();
    let status = response.status().as_u16();
    let text = response.text().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

const READS: [&str; 5] = [
    "/inventory?container=inventory&full=1",
    "/gear",
    "/loadouts",
    "/drops",
    "/quests",
];
/// `/quest/register` is refused for what it asks: the hub adds `known=1`.
const COMMANDS: [&str; 7] = [
    "/inventory/to-bank?item=100",
    "/bank/to-inventory?item=100",
    "/equip?item=3",
    "/drops/pickup-all",
    "/quests/complete?id=11",
    "/quest/register?id=10",
    "/loadout/save?name=Mine",
];

fn offers(capabilities: &Value, feature: &str) -> bool {
    let features = capabilities["features"].as_array().unwrap();
    features.contains(&json!(feature))
}

#[test]
fn the_monitor_changes_gear_with_allow_control() {
    let (bot, _game) = playing();
    // Reads come through without it.
    let (server, base) = serve(&bot, false);
    let at = |route: &str| format!("/api/bots/tab%3A0{route}");
    let said = ask(&base, "/api/state", false).1["capabilities"].clone();
    assert!(offers(&said, "vault") && said["commands"] == false);
    for route in READS {
        assert_eq!(ask(&base, &at(route), false).0, 200, "{route}");
    }
    for route in COMMANDS {
        assert_eq!(ask(&base, &at(route), true).0, 403, "{route}");
    }
    assert_eq!(ask(&base, &at("/quests/data?id=12"), false).0, 403);
    assert_eq!(ask(&base, &at("/quests?id=12"), false).0, 404);
    assert!(bot.quests.registered().is_empty());

    server.set_allow_control(true);
    for route in COMMANDS {
        let (status, reply) = ask(&base, &at(route), true);
        assert_eq!(status, 200, "{route}: {reply}");
    }
    assert_eq!(bot.quests.registered(), [10]);
    let (status, found) = ask(&base, &at("/quests/data?id=12"), false);
    assert_eq!(
        (status, &found["quests"][0]["name"]),
        (200, &json!("Not Started"))
    );
    // Not for another site's page: a browser says where a GET comes from.
    let from = |site: &str| {
        let request = crate::common::http()
            .get(format!("{base}{}", at("/quests/data?id=12")))
            .header("sec-fetch-site", site);
        request.send().unwrap().status().as_u16()
    };
    assert_eq!((from("same-origin"), from("cross-site")), (200, 403));
    // An ID the game doesn't have never becomes a registered quest.
    assert_eq!(ask(&base, &at("/quest/register?id=999999"), true).0, 400);
    assert_eq!(bot.quests.registered(), [10]);
}

/// Another machine's own person decides, whatever this one's said.
#[test]
fn a_machine_that_reports_decides_for_itself() {
    let (here, _) = playing();
    let (server, base) = serve(&here, true);
    for accept in [true, false] {
        let (bot, game) = playing();
        let machine = if accept { "vps-1" } else { "vps-2" };
        let _reporter = Reporter::start(
            hub_of(&bot),
            ReportTo {
                url: base.clone(),
                push_key: PUSH_KEY.into(),
                machine: machine.into(),
                accept_commands: accept,
                allow_raw_packets: false,
                version: "test".into(),
            },
        )
        .unwrap();
        let id = format!(
            "/api/bots/remote%3A{machine}%3A{}%3Atab%3A0",
            push::instance()
        );
        eventually("the remote tab", || ask(&base, &id, false).0 == 200);
        let said = ask(&base, &id, false).1["capabilities"].clone();
        assert!(offers(&said, "vault"));
        assert_eq!(said["commands"], accept);
        assert_eq!(
            ask(
                &base,
                &format!("{id}/inventory?container=inventory&full=1"),
                false
            )
            .0,
            200
        );
        let (status, reply) = ask(&base, &format!("{id}/equip?item=3"), true);
        if accept {
            assert_eq!(
                (status, names(&reply["equipped"])),
                (200, vec!["Dusk Blade"])
            );
            // This machine's Allow Control comes first, for a lookup that may download too.
            let lookup = format!("{id}/quests/data?id=12");
            assert_eq!(ask(&base, &lookup, false).0, 200);
            server.set_allow_control(false);
            assert_eq!(ask(&base, &lookup, false).0, 403);
            server.set_allow_control(true);
        } else {
            assert_eq!(status, 403, "{reply}");
            let lookup = format!("{id}/quests/data?id=12");
            assert_eq!(ask(&base, &lookup, false).0, 403);
            assert!(game.world.lock().packets.is_empty());
        }
    }
}
