//! `POST /call` and M3a's engine gaps (docs/AQW_MCP_PROPOSAL.md, M3a), on the world fake: the
//! method list for both tokens; reads while something runs, changes refused then; buying by
//! `shopItemId`, the AC rule at the purchase (a free AC-flagged item passes, a shop changed after
//! it was viewed is judged as it is); no class banked where the inventory has pools; abandoning a
//! quest; banking misc AC items; the agent's `/stop` ending the helpers it started; and a
//! scripted agent's short loop: move, accept, a map item, turn in, buy, bank.

use parking_lot::Mutex;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use turu_bot::control_api::Tokens;
use turu_bot::world_fake::{ShopStock, WorldFake};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

pub(crate) const FULL: &str = "full-token-full-token-full-token-0";
pub(crate) const AGENT: &str = "agent-token-agent-token-agent-tok";

/// The world fake, with the game's inventory pools (`hasInventoryCategories`, which the tape
/// didn't record) switched on or off, and the purchases' arguments kept.
struct Game {
    world: Arc<WorldFake>,
    pools: AtomicBool,
    bought: Mutex<Vec<String>>,
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if name == "hasInventoryCategories" {
            return Ok(self.pools.load(Ordering::Relaxed).to_string());
        }
        if name.starts_with("buyItemBy") {
            let shown: Vec<String> = args
                .iter()
                .map(|a| match a {
                    FlashArg::String(s) => s.clone(),
                    FlashArg::Number(n) => n.to_string(),
                    _ => String::new(),
                })
                .collect();
            self.bought
                .lock()
                .push(format!("{name}({})", shown.join(",")));
        }
        self.world.call(name, args)
    }
}

pub(crate) struct Turu {
    pub(crate) bot: Arc<Bot>,
    game: Arc<Game>,
    base: String,
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A bot on the world fake (from `bank_moves`' tape, a shop that sells "Fine Thread" for nothing),
/// with its API, an agent budget that doesn't get in the way and a quiet relogin server.
pub(crate) fn start() -> Turu {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-act-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("agent.json"),
        json!({ "actionsPerMinute": 1000, "joinEverySeconds": 0 }).to_string(),
    )
    .unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    let tape = turu_bot::tape::read(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/tapes/bank_moves.tape.jsonl.gz"
    )))
    .unwrap();
    let world = Arc::new(WorldFake::from_tape(&tape).with_shops(HashMap::from([(
        1700,
        ShopStock {
            items: Vec::new(),
            materials: Vec::new(),
            sold: vec![(81000, "Fine Thread".to_owned())],
        },
    )])));
    world.attach(&bot);
    let game = Arc::new(Game {
        world,
        pools: AtomicBool::new(false),
        bought: Mutex::new(Vec::new()),
    });
    bot.set_host(Some(game.clone()));
    {
        let mut options = bot.options.write();
        options.action_delay = 0;
        options.relogin_server = "Yorumi".into();
    }
    let tokens = Tokens {
        full: FULL.into(),
        agent: Some(AGENT.into()),
    };
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), tokens).unwrap();
    Turu {
        bot,
        game,
        base: format!("http://{addr}"),
    }
}

impl Turu {
    pub(crate) fn request(
        &self,
        token: &str,
        method: &str,
        route: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let client = Client::new();
        let url = format!("{}{route}", self.base);
        let request = match method {
            "GET" => client.get(url),
            _ => client
                .post(url)
                .body(body.map_or_else(String::new, |b| b.to_string())),
        };
        let response = request.bearer_auth(token).send().unwrap();
        let code = response.status().as_u16();
        let text = response.text().unwrap();
        (
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    pub(crate) fn call_as(&self, token: &str, method: &str, args: Value) -> (u16, Value) {
        self.request(
            token,
            "POST",
            "/call",
            Some(json!({ "method": method, "args": args })),
        )
    }

    /// The agent's `/call`, which must answer 200.
    pub(crate) fn agent(&self, method: &str, args: Value) -> Value {
        let (code, reply) = self.call_as(AGENT, method, args.clone());
        assert_eq!(code, 200, "{method} {args}: {reply}");
        reply
    }

    pub(crate) fn set(&self, path: &str, value: Value) {
        self.bot.flash.set(path, value).unwrap();
    }

    fn held(&self, path: &str, name: &str) -> i64 {
        let items: Vec<Value> = self.bot.flash.get_opt(path).unwrap().unwrap_or_default();
        items
            .iter()
            .filter(|i| i["sName"].as_str() == Some(name))
            .map(|i| i["iQty"].as_i64().unwrap_or(1))
            .sum()
    }
}

/// A shop with these items (`ItemID`, `ShopItemID`, name, `bCoins`, `iCost`).
fn shop(items: &[(i64, i64, &str, bool, i64)]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|(id, shop_item_id, name, coins, cost)| {
            json!({ "ItemID": id, "ShopItemID": shop_item_id, "sName": name, "iQty": 1,
                    "iStk": 10, "sType": "Item", "bCoins": i64::from(*coins), "iCost": cost,
                    "bUpg": 0, "turnin": [], "sFaction": "None", "iReqRep": 0, "iLvl": 1 })
        })
        .collect();
    json!({ "ShopID": 1701, "sName": "Questwalker's Stall", "items": items })
}

#[test]
fn call_runs_only_its_list_for_either_token() {
    let turu = start();
    for token in [AGENT, FULL] {
        // The gated methods (`send.packet`, `send.chat`, `send.whisper`, `flash.*`,
        // `shops.sellItem`) are tests/gated.rs'.
        for method in [
            "kill.forItem",
            "options.set",
            "map.join",
            "stop",
            "servers.relogin",
        ] {
            let (code, reply) = turu.call_as(token, method, json!([]));
            assert_eq!(
                (code, reply["code"].as_str()),
                (403, Some("not_allowed")),
                "{method}"
            );
        }
        let (code, reply) = turu.request(token, "POST", "/call", Some(json!({ "args": [] })));
        assert_eq!((code, reply["code"].as_str()), (400, Some("invalid_body")));
    }
    assert_eq!(
        turu.agent("map.name", json!([]))["value"],
        json!("whitemap")
    );
    // The agent's game changes are in the script log, by method.
    turu.agent("quests.registered", json!([]));
    turu.agent("drops.add", json!([["Fine Thread"]]));
    let lines = turu.bot.logs.script.since(0).0;
    assert!(
        lines
            .iter()
            .any(|l| l.text == "[agent] POST /call drops.add"),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|l| l.text.contains("quests.registered")));
}

/// The script API's jump checks its cell and pad itself, whoever calls it: a null byte or `%`
/// would end the game's packet or add fields to it.
#[test]
fn a_jump_cant_carry_packet_fields() {
    let turu = start();
    for args in [json!(["r1\0%xt%zm%x%", "Left"]), json!(["r1", "Left%x"])] {
        let (code, reply) = turu.call_as(AGENT, "map.jump", args.clone());
        assert_eq!(
            (code, &reply["code"]),
            (400, &json!("invalid_parameter")),
            "{args}: {reply}"
        );
    }
}

/// A goto to your own name is refused, whatever its spelling.
#[test]
fn a_goto_to_yourself_is_refused() {
    let turu = start();
    turu.set("loginInfo.strUsername", json!("Questwalker"));
    for token in [AGENT, FULL] {
        let (code, reply) = turu.request(token, "POST", "/player/goto?name=questwalker", None);
        assert_eq!(
            (code, &reply["code"]),
            (400, &json!("invalid_parameter")),
            "{reply}"
        );
        assert!(
            reply["error"].as_str().unwrap().contains("that's you"),
            "{reply}"
        );
    }
}

/// The script API's joins, jumps and gotos check their text themselves, so a script (or a route
/// that skips its own check) can't put `%` or a null byte into the game's packets.
#[test]
fn the_script_apis_moves_cant_carry_packet_fields() {
    let turu = start();
    let dir = turu.bot.paths.scripts_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Moves.ts");
    std::fs::write(
        &path,
        r#"import { bot } from "turu";
export default function main(): void {
    const moves: [string, () => void][] = [
        ["join map", () => bot.map.join("battleon\u0000%xt%zm%x%")],
        ["join cell", () => bot.map.join("battleon", "Enter%x")],
        ["join pad", () => bot.map.join("battleon", "Enter", "Spawn\r")],
        ["jump", () => bot.map.jump("r1%x")],
        ["goto", () => bot.player.goto("Lore%keeper")],
    ];
    for (const [what, move] of moves) {
        try {
            move();
            console.log(`${what}: sent`);
        } catch (e) {
            console.log(`${what}: refused`);
        }
    }
}
"#,
    )
    .unwrap();
    turu.bot.scripts.load(&path);
    turu_bot::script::start_silent(&turu.bot).unwrap();
    let start = Instant::now();
    loop {
        let text = turu.bot.logs.script.text();
        if text.contains("goto: ") {
            for what in ["join map", "join cell", "join pad", "jump", "goto"] {
                assert!(text.contains(&format!("{what}: refused")), "{what}: {text}");
            }
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn reads_answer_while_the_users_script_runs_and_changes_are_busy() {
    let turu = start();
    let dir = turu.bot.paths.scripts_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Wait.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\nexport default function main(): void { while (!bot.shouldExit) bot.sleep(50); }\n",
    )
    .unwrap();
    turu.bot.scripts.load(&path);
    turu_bot::script::start_silent(&turu.bot).unwrap();
    let start = Instant::now();
    while turu.bot.runs.all().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(turu.agent("player.level", json!([]))["failed"], false);
    let (code, reply) = turu.call_as(AGENT, "quests.accept", json!([2566]));
    assert_eq!(
        (code, reply["code"].as_str()),
        (409, Some("busy")),
        "{reply}"
    );
    // The user's own `/call` isn't under the lease.
    let (code, _) = turu.call_as(FULL, "drops.add", json!([["Fine Thread"]]));
    assert_eq!(code, 200);
    turu_bot::script::stop(&turu.bot);
}

#[test]
fn buying_takes_the_named_entry_and_refuses_ac_at_the_purchase() {
    let turu = start();
    turu.set(
        "world.shopinfo",
        shop(&[
            (81001, 1, "Bronze Sword", false, 0),
            (81002, 2, "Bronze Sword", false, 0),
            (81003, 3, "Gem of Patience", true, 0),
            (81004, 4, "Gem of Haste", true, 500),
        ]),
    );
    let (_, view) = turu.request(AGENT, "GET", "/shop", None);
    assert_eq!(view["items"].as_array().unwrap().len(), 4, "{view}");
    assert_eq!(view["items"][3]["ac"], true);

    // By name with a `shopItemId`: that entry, by its item ID.
    let reply = turu.agent("shops.buyItem", json!(["Bronze Sword", -1, 2]));
    assert_eq!(reply["value"], true, "{reply}");
    assert_eq!(
        turu.game.bought.lock().last().unwrap(),
        "buyItemByID(81002,2,-1)"
    );
    // A free item flagged AC passes; one that costs AC doesn't, for the agent.
    assert_eq!(
        turu.agent("shops.buyItem", json!(["Gem of Patience"]))["value"],
        true
    );
    let (code, reply) = turu.call_as(AGENT, "shops.buyItem", json!(["Gem of Haste"]));
    assert_eq!((code, reply["code"].as_str()), (403, Some("not_allowed")));
    assert!(
        reply["error"].as_str().unwrap().contains("500 AC"),
        "{reply}"
    );

    // The shop changed after it was viewed: the item is judged as it is at the purchase.
    turu.set(
        "world.shopinfo",
        shop(&[(81003, 3, "Gem of Patience", true, 250)]),
    );
    let (code, _) = turu.call_as(AGENT, "shops.buyItem", json!([81003]));
    assert_eq!(code, 403);
    let bought = turu.game.bought.lock().len();
    // The user's token isn't held back.
    let (code, reply) = turu.call_as(FULL, "shops.buyItem", json!([81003]));
    assert_eq!(
        (code, reply["value"].as_bool()),
        (200, Some(true)),
        "{reply}"
    );
    assert_eq!(turu.game.bought.lock().len(), bought + 1);
    // The user's buy by name with a `shopItemId` takes that entry too (scripts' `buyItem`).
    turu.set(
        "world.shopinfo",
        shop(&[
            (81001, 1, "Bronze Sword", false, 0),
            (81002, 2, "Bronze Sword", false, 0),
            (81004, 4, "Gem of Haste", true, 500),
        ]),
    );
    let (code, reply) = turu.call_as(FULL, "shops.buyItem", json!(["Bronze Sword", -1, 2]));
    assert_eq!(
        (code, reply["value"].as_bool()),
        (200, Some(true)),
        "{reply}"
    );
    assert_eq!(
        turu.game.bought.lock().last().unwrap(),
        "buyItemByID(81002,2,-1)"
    );
    // `agent.json` can allow AC.
    std::fs::write(
        turu.bot.paths.agent_config_file(),
        json!({ "actionsPerMinute": 1000, "joinEverySeconds": 0, "allowAcBuy": true }).to_string(),
    )
    .unwrap();
    assert_eq!(
        turu.agent("shops.buyItem", json!(["Gem of Haste"]))["value"],
        true
    );
    // Nothing in the shop by that name: a failure, not an error.
    let reply = turu.agent("shops.buyItem", json!(["Nothing Here"]));
    assert_eq!(
        (&reply["value"], &reply["failed"]),
        (&json!(false), &json!(true))
    );
}

#[test]
fn a_class_isnt_banked_where_the_inventory_has_pools() {
    let turu = start();
    let mut items: Vec<Value> = turu
        .bot
        .flash
        .get_opt("world.myAvatar.items")
        .unwrap()
        .unwrap_or_default();
    items.push(
        json!({ "ItemID": 82000, "CharItemID": 82000, "sName": "Questwalker Class",
        "iQty": 1, "iStk": 1, "sType": "Class", "bEquip": 0, "bCoins": 0 }),
    );
    turu.set("world.myAvatar.items", Value::Array(items));
    turu.game.pools.store(true, Ordering::Relaxed);
    let reply = turu.agent("inventory.toBank", json!(["Questwalker Class"]));
    assert_eq!(
        (&reply["value"], &reply["failed"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(turu.held("world.myAvatar.items", "Questwalker Class"), 1);
    // Without pools it goes.
    turu.game.pools.store(false, Ordering::Relaxed);
    let reply = turu.agent("inventory.toBank", json!(["Questwalker Class"]));
    assert_eq!(reply["value"], true, "{reply}");
    assert_eq!(turu.held("world.myAvatar.items", "Questwalker Class"), 0);
}

#[test]
fn misc_ac_items_are_banked_but_what_is_used_or_kept() {
    let turu = start();
    let username = turu_bot::api::player::username(&turu.bot).unwrap();
    let cbo = turu.bot.paths.cbo_file(&username);
    std::fs::create_dir_all(cbo.parent().unwrap()).unwrap();
    std::fs::write(&cbo, "FarmClassSelect: Kept Token\n").unwrap();
    let item = |id: i64, name: &str, kind: &str, extra: Value| {
        let mut item = json!({ "ItemID": id, "CharItemID": id, "sName": name, "iQty": 1,
            "iStk": 99, "sType": kind, "bEquip": 0, "bCoins": 1, "EnhLvl": 0 });
        item.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        item
    };
    turu.set(
        "world.myAvatar.items",
        json!([
            item(83001, "Old Note", "Note", json!({})),
            item(83002, "Spare Resource", "Resource", json!({})),
            item(83003, "Worn Item", "Item", json!({ "bEquip": 1 })),
            item(
                83004,
                "Enhanced Item",
                "Item",
                json!({ "EnhLvl": 5, "EnhPatternID": 3 })
            ),
            item(83005, "Kept Token", "Item", json!({})),
            item(18927, "Treasure Potion", "Item", json!({})),
            item(83006, "Gold Thing", "Note", json!({ "bCoins": 0 })),
            item(83007, "AC Sword", "Sword", json!({})),
            item(83008, "Meta Item", "Item", json!({ "sMeta": "Boost:5" })),
        ]),
    );
    let reply = turu.agent("bank.depositACMisc", json!([]));
    assert_eq!(
        reply["value"],
        json!(["Old Note", "Spare Resource"]),
        "{reply}"
    );
    assert_eq!(turu.held("world.myAvatar.items", "Old Note"), 0);
    assert_eq!(turu.held("world.myAvatar.items", "Kept Token"), 1);
    assert_eq!(turu.held("world.bankinfo.items", "Old Note"), 1);
}

#[test]
fn a_quest_is_abandoned() {
    let turu = start();
    turu.agent("quests.accept", json!([4777]));
    assert_eq!(
        turu.agent("quests.isInProgress", json!([4777]))["value"],
        true
    );
    let (code, _) = turu.request(AGENT, "POST", "/quest/register?id=4777", None);
    assert_eq!(code, 200);
    assert_eq!(
        turu.agent("quests.registered", json!([]))["value"],
        json!([4777])
    );
    let reply = turu.agent("quests.abandon", json!([4777]));
    assert_eq!(reply["value"], true, "{reply}");
    assert_eq!(
        turu.agent("quests.registered", json!([]))["value"],
        json!([])
    );
    assert_eq!(
        turu.agent("quests.isInProgress", json!([4777]))["value"],
        false
    );
    // Not in progress: nothing to abandon.
    assert_eq!(turu.agent("quests.abandon", json!([4777]))["failed"], true);
}

#[test]
fn the_agents_stop_ends_the_helpers_it_started() {
    let turu = start();
    turu.agent("drops.start", json!([]));
    assert!(turu.bot.drops.running());
    let (code, reply) = turu.request(AGENT, "POST", "/stop", None);
    assert_eq!(
        (code, &reply["helpers"]),
        (200, &json!(["drops"])),
        "{reply}"
    );
    assert!(!turu.bot.drops.running());
    // The user's Stop ends them too.
    turu.agent("drops.start", json!([]));
    let (code, _) = turu.request(FULL, "POST", "/script/stop", None);
    assert_eq!(code, 200);
    assert!(!turu.bot.drops.running());
    // Registering a quest starts its turn-ins and the drop grabber: both the agent's.
    let (code, _) = turu.request(AGENT, "POST", "/quest/register?id=4777", None);
    assert_eq!(code, 200);
    let (_, reply) = turu.request(AGENT, "POST", "/stop", None);
    assert_eq!(reply["helpers"], json!(["drops", "quests"]), "{reply}");
    assert!(turu.bot.quests.registered().is_empty() && !turu.bot.drops.running());
    // A grabber the user started isn't the agent's to stop.
    turu.bot.drops.start(&turu.bot);
    let (_, reply) = turu.request(AGENT, "POST", "/stop", None);
    assert_eq!(reply["helpers"], json!([]));
    assert!(turu.bot.drops.running());
    turu.bot.drops.stop();
}

/// The agent plays a short loop by hand: joins a map, accepts a quest, picks up the map item it
/// needs, turns it in, loads a shop and buys, and banks what it bought.
#[test]
fn a_scripted_agent_moves_quests_buys_and_banks() {
    let turu = start();
    let (code, place) = turu.request(AGENT, "POST", "/map/join?map=battleon", None);
    assert_eq!(
        (code, place["map"].as_str()),
        (200, Some("battleon")),
        "{place}"
    );
    let jumped = turu.agent("map.jump", json!(["r2", "Left"]));
    assert_eq!(jumped["failed"], false);
    assert_eq!(turu.agent("player.cell", json!([]))["value"], "r2");

    // As an agent would: read the quest first (which loads it into the client).
    let (code, quest) = turu.request(AGENT, "GET", "/quests?id=4777", None);
    assert_eq!(code, 200, "{quest}");
    assert_eq!(turu.agent("quests.accept", json!([4777]))["value"], true);
    turu.agent("map.getMapItem", json!([1]));
    assert_eq!(
        turu.held("world.myAvatar.tempitems", "Item for quest 4777"),
        1
    );
    let done = turu.agent("quests.complete", json!([4777]));
    assert_eq!(done["value"], true, "{done}");
    assert_eq!(
        turu.agent("quests.isInProgress", json!([4777]))["value"],
        false
    );

    assert_eq!(turu.agent("shops.load", json!([1700]))["value"], true);
    let (_, view) = turu.request(AGENT, "GET", "/shop", None);
    assert_eq!(view["items"][0]["name"], "Fine Thread", "{view}");
    assert_eq!(
        turu.agent("shops.buyItem", json!(["Fine Thread", 1]))["value"],
        true
    );
    assert_eq!(turu.held("world.myAvatar.items", "Fine Thread"), 1);
    assert_eq!(
        turu.agent("inventory.toBank", json!(["Fine Thread"]))["value"],
        true
    );
    assert_eq!(turu.held("world.bankinfo.items", "Fine Thread"), 1);
    assert_eq!(turu.held("world.myAvatar.items", "Fine Thread"), 0);
}

#[test]
fn skill_sets_are_listed_by_class() {
    let turu = start();
    let (code, all) = turu.request(AGENT, "GET", "/skills", None);
    assert_eq!(code, 200);
    assert!(all["matched"].as_u64().unwrap() > 1, "{all}");
    let first = all["sets"][0]["class"].as_str().unwrap().to_lowercase();
    assert!(!all["sets"][0]["modes"].as_array().unwrap().is_empty());
    let query = format!("/skills?class={}", first.replace(' ', "%20"));
    let (_, some) = turu.request(AGENT, "GET", &query, None);
    let sets = some["sets"].as_array().unwrap();
    assert!(!sets.is_empty());
    assert!(
        sets.iter()
            .all(|s| s["class"].as_str().unwrap().to_lowercase().contains(&first)),
        "{some}"
    );
    let (_, none) = turu.request(AGENT, "GET", "/skills?class=nothing-like-this", None);
    assert_eq!(none["matched"], 0);
}

#[test]
fn the_agent_uses_only_boosts_of_the_inventory() {
    let turu = start();
    turu.set(
        "world.myAvatar.items",
        json!([
            { "ItemID": 84001, "CharItemID": 84001, "sName": "Wheel Ticket", "iQty": 3,
              "iStk": 99, "sType": "ServerUse", "bCoins": 1 },
            { "ItemID": 84002, "CharItemID": 84002, "sName": "Gold Boost! (20 min)", "iQty": 1,
              "iStk": 99, "sType": "ServerUse", "bCoins": 1 }
        ]),
    );
    let (code, reply) = turu.call_as(AGENT, "boosts.useBoost", json!([84001]));
    assert_eq!(
        (code, reply["code"].as_str()),
        (403, Some("not_allowed")),
        "{reply}"
    );
    assert_eq!(
        turu.agent("boosts.useBoost", json!([84002]))["failed"],
        false
    );
    assert_eq!(
        turu.agent("boosts.getBoostId", json!(["Gold", true]))["value"],
        84002
    );
    // A boost only in the bank: the agent's search doesn't reach it (its move would retry).
    turu.set(
        "world.bankinfo.items",
        json!([{ "ItemID": 84003, "CharItemID": 84003, "sName": "Experience Boost! (1 hr)",
                 "iQty": 1, "iStk": 99, "sType": "ServerUse", "bCoins": 1 }]),
    );
    turu.bot.state.lock().bank_loaded = true;
    assert_eq!(
        turu.agent("boosts.getBoostId", json!(["Experience", true]))["value"],
        0
    );
    assert_eq!(
        turu.held("world.bankinfo.items", "Experience Boost! (1 hr)"),
        1
    );
}
