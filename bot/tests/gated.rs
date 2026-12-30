//! The agent's gated tools (docs/AQW_MCP_PROPOSAL.md, M6), on the world fake (`act`'s): each is
//! refused until its switch is on in `agent.json`; `POST /script/run-source` writes nothing for a
//! bad name or source, runs under the lease and deletes its file; a file left in
//! `scripts/.agent/` can't be run by its path; `POST /snippet` parses before it starts;
//! `POST /relogin` never goes to a crowded server; `POST /inventory/discard` keeps AC, equipped
//! and missing items.

use crate::act::{AGENT, FULL, Turu, start};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Every gated switch off but those named.
fn switches(turu: &Turu, on: &[&str]) {
    let mut config = json!({ "actionsPerMinute": 1000, "joinEverySeconds": 0 });
    for key in on {
        config[*key] = json!(true);
    }
    std::fs::write(turu.bot.paths.agent_config_file(), config.to_string()).unwrap();
}

const ALL: &[&str] = &[
    "allowSell",
    "allowDiscard",
    "allowRelogin",
    "allowPackets",
    "allowFlashCalls",
    "allowSnippets",
    "allowRunGoal",
    "allowSendChat",
];

/// The files under `scripts/.agent/`.
fn goal_files(turu: &Turu) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(&turu.bot.paths.scripts_dir().join(".agent"), &mut files);
    files
}

/// The run's result, waiting up to 20 s for its end.
fn result(turu: &Turu, run: &Value) -> Value {
    let id = run["run"]["id"].as_u64().expect("a run");
    let start = Instant::now();
    loop {
        let (code, reply) =
            turu.request(AGENT, "GET", &format!("/runs/result?id={id}&wait=5"), None);
        if code == 200 && reply["done"] == true {
            return reply;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{reply}");
    }
}

fn wait_idle(turu: &Turu) {
    let start = Instant::now();
    while !turu.bot.runs.all().is_empty()
        || turu.bot.scripts.is_running()
        || turu.bot.scripts.is_snippet_running()
    {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn each_gated_tool_is_refused_until_its_switch_is_on() {
    let turu = start();
    switches(&turu, &[]);
    let calls = [
        ("shops.sellItem", json!(["Fine Thread"]), "allowSell"),
        ("send.packet", json!(["%xt%zm%cmd%1%"]), "allowPackets"),
        ("send.clientPacket", json!(["{}", "json"]), "allowPackets"),
        (
            "flash.get",
            json!(["world.myAvatar.uid"]),
            "allowFlashCalls",
        ),
        (
            "flash.getMany",
            json!([{ "uid": "world.myAvatar.uid" }]),
            "allowFlashCalls",
        ),
        (
            "flash.set",
            json!(["world.myAvatar.uid", 1]),
            "allowFlashCalls",
        ),
        (
            "flash.call",
            json!(["isFavoriteItem", 1]),
            "allowFlashCalls",
        ),
        (
            "flash.callGameFunction",
            json!(["world.getMapName"]),
            "allowFlashCalls",
        ),
        ("send.chat", json!(["zone", "hi"]), "allowSendChat"),
        ("send.tryChat", json!(["zone", "hi"]), "allowSendChat"),
        ("send.whisper", json!(["Moonfarer", "hi"]), "allowSendChat"),
    ];
    for (method, args, key) in &calls {
        let (code, reply) = turu.call_as(AGENT, method, args.clone());
        assert_eq!(
            (code, reply["code"].as_str()),
            (403, Some("not_allowed")),
            "{method}"
        );
        assert!(reply["error"].as_str().unwrap().contains(key), "{reply}");
    }
    let routes = [
        ("/relogin?server=Yorumi", None, "allowRelogin"),
        (
            "/inventory/discard?item=Fine%20Thread",
            None,
            "allowDiscard",
        ),
        (
            "/snippet",
            Some(json!({ "source": "1 + 1" })),
            "allowSnippets",
        ),
        (
            "/script/run-source",
            Some(json!({ "name": "Goal", "source": "export default function main(): void {}" })),
            "allowRunGoal",
        ),
    ];
    for (route, body, key) in &routes {
        let (code, reply) = turu.request(AGENT, "POST", route, body.clone());
        assert_eq!(
            (code, reply["code"].as_str()),
            (403, Some("not_allowed")),
            "{route}"
        );
        assert!(reply["error"].as_str().unwrap().contains(key), "{reply}");
    }
    assert!(goal_files(&turu).is_empty());
    // One switch turns on its own tools only.
    switches(&turu, &["allowFlashCalls"]);
    let reply = turu.agent("flash.get", json!(["world.myAvatar.items"]));
    assert!(reply["value"].is_array(), "{reply}");
    let (code, _) = turu.call_as(AGENT, "send.packet", json!(["%xt%zm%cmd%1%"]));
    assert_eq!(code, 403);
    let lines = turu.bot.logs.script.since(0).0;
    assert!(
        lines
            .iter()
            .any(|l| l.text == "[agent] POST /call flash.get"),
        "{lines:?}"
    );
    // A sale count the game shouldn't be sent is refused before the game is.
    switches(&turu, &["allowSell"]);
    for quantity in [0, -5] {
        let (code, reply) = turu.call_as(AGENT, "shops.sellItem", json!(["Fine Thread", quantity]));
        assert_eq!(
            (code, reply["code"].as_str()),
            (400, Some("invalid_parameter")),
            "{reply}"
        );
    }
    // The full token's `/call` runs them whatever agent.json says.
    switches(&turu, &[]);
    let (code, reply) = turu.call_as(FULL, "flash.get", json!(["world.myAvatar.uid"]));
    assert_eq!(code, 200, "{reply}");
}

#[test]
fn a_goal_with_a_bad_name_or_source_writes_nothing() {
    let turu = start();
    switches(&turu, ALL);
    let fine = "export default function main(): void {}";
    for (name, source) in [
        ("../Escape", fine),
        ("a/b", fine),
        ("a\\b", fine),
        (".hidden", fine),
        ("", fine),
        ("Goal.ts", fine),
        (&"x".repeat(65), fine),
        ("Goal", "export default function main( {"),
        ("Goal", "   "),
        ("Goal", &"a".repeat(16 * 1024 + 1)),
    ] {
        let (code, reply) = turu.request(
            AGENT,
            "POST",
            "/script/run-source",
            Some(json!({ "name": name, "source": source })),
        );
        assert_eq!(
            (code, reply["code"].as_str()),
            (400, Some("invalid_parameter")),
            "{name:?}: {reply}"
        );
    }
    // The body's shape: a snippet's fields are refused.
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/script/run-source",
        Some(json!({ "name": "Goal", "source": fine, "timeout": 5 })),
    );
    assert_eq!((code, reply["code"].as_str()), (400, Some("invalid_body")));
    assert!(goal_files(&turu).is_empty());
    assert!(turu.bot.runs.all().is_empty());
}

#[test]
fn a_goal_runs_as_a_script_and_its_file_goes() {
    let turu = start();
    switches(&turu, ALL);
    let (code, run) = turu.request(
        AGENT,
        "POST",
        "/script/run-source",
        Some(json!({
            "name": "Questwalker-Goal_1",
            "source": "import { bot } from \"turu\";\nexport default function main(): void { bot.log(\"the goal ran\"); }\n"
        })),
    );
    assert_eq!(code, 200, "{run}");
    assert_eq!(run["run"]["holder"], "agent");
    let done = result(&turu, &run);
    assert_eq!(done["outcome"], "finished", "{done}");
    wait_idle(&turu);
    assert!(goal_files(&turu).is_empty(), "{:?}", goal_files(&turu));
    let lines = turu.bot.logs.script.since(0).0;
    assert!(
        lines.iter().any(|l| l.text.contains("the goal ran")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.text == "[agent] POST /script/run-source"),
        "{lines:?}"
    );
}

#[test]
fn a_goal_waits_its_turn_under_the_lease() {
    let turu = start();
    switches(&turu, ALL);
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
    for (route, body) in [
        (
            "/script/run-source",
            json!({ "name": "Goal", "source": "export default function main(): void {}" }),
        ),
        ("/snippet", json!({ "source": "1 + 1" })),
    ] {
        let (code, reply) = turu.request(AGENT, "POST", route, Some(body));
        assert_eq!(
            (code, reply["code"].as_str()),
            (409, Some("busy")),
            "{route}: {reply}"
        );
    }
    assert!(goal_files(&turu).is_empty());
    turu_bot::script::stop(&turu.bot);
    wait_idle(&turu);
}

#[test]
fn a_file_left_in_the_goals_folder_isnt_run_by_its_path() {
    let turu = start();
    switches(&turu, ALL);
    let dir = turu
        .bot
        .paths
        .scripts_dir()
        .join(".agent")
        .join("questwalker");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("Left.ts"),
        "export default function main(): void {}\n",
    )
    .unwrap();
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/script/start",
        Some(json!({ "path": ".agent/questwalker/Left.ts" })),
    );
    assert_eq!(
        (code, reply["code"].as_str()),
        (403, Some("not_allowed")),
        "{reply}"
    );
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/script/load?path=.agent/questwalker/Left.ts",
        None,
    );
    assert_eq!(
        (code, reply["code"].as_str()),
        (403, Some("not_allowed")),
        "{reply}"
    );
    // Nor is its top level run to read its options.
    let (code, reply) = turu.request(
        AGENT,
        "GET",
        "/scripts/info?path=.agent/questwalker/Left.ts",
        None,
    );
    assert_eq!(
        (code, reply["code"].as_str()),
        (403, Some("not_allowed")),
        "{reply}"
    );
    assert!(turu.bot.runs.all().is_empty());
}

#[test]
fn a_snippet_parses_before_it_starts_and_answers_its_value() {
    let turu = start();
    switches(&turu, ALL);
    for body in [
        json!({ "source": "let = ;" }),
        json!({ "source": "1 + 1", "timeout": 3 }),
        json!({ "source": "" }),
    ] {
        let (code, reply) = turu.request(AGENT, "POST", "/snippet", Some(body.clone()));
        assert_eq!(
            (code, reply["code"].as_str()),
            (400, Some("invalid_parameter")),
            "{body}: {reply}"
        );
    }
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/snippet",
        Some(json!({ "name": "x", "source": "1" })),
    );
    assert_eq!((code, reply["code"].as_str()), (400, Some("invalid_body")));
    assert!(turu.bot.runs.all().is_empty());
    let (code, run) = turu.request(
        AGENT,
        "POST",
        "/snippet",
        Some(json!({ "source": "bot.log(\"snippet said\"); 20 + 22", "timeout": 30 })),
    );
    assert_eq!(code, 200, "{run}");
    assert_eq!(
        (run["deadline"].as_u64(), &run["run"]["what"]),
        (Some(30), &json!("snippet"))
    );
    let done = result(&turu, &run);
    assert_eq!(done["outcome"], "finished", "{done}");
    assert_eq!(done["value"], 42, "{done}");
    assert!(
        done["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap_or_default().contains("snippet said")),
        "{done}"
    );
    wait_idle(&turu);
}

#[test]
fn the_agents_relogin_never_goes_to_a_crowded_server() {
    let turu = start();
    switches(&turu, ALL);
    for server in ["Twilly", "artix", "Alteon (2)"] {
        let (code, reply) = turu.request(AGENT, "POST", &format!("/relogin?server={server}"), None);
        assert_eq!(
            (code, reply["code"].as_str()),
            (409, Some("relogin_server")),
            "{server}: {reply}"
        );
    }
    // No server named goes to the Relogin Server, which must be a quiet one.
    turu.bot.options.write().relogin_server = "Twilly".into();
    let (code, reply) = turu.request(AGENT, "POST", "/relogin", None);
    assert_eq!(
        (code, reply["code"].as_str()),
        (409, Some("relogin_server")),
        "{reply}"
    );
    // An empty or blank `server` is no server: the Relogin Server (crowded here) again.
    for route in [
        "/relogin?server=",
        "/relogin?server=%20%20",
        "/relogin?server=&server=Yorumi",
    ] {
        let (code, reply) = turu.request(AGENT, "POST", route, None);
        assert_eq!(
            (code, reply["code"].as_str()),
            (409, Some("relogin_server")),
            "{route}: {reply}"
        );
    }
    turu.bot.options.write().relogin_server = String::new();
    let (code, reply) = turu.request(AGENT, "POST", "/relogin", None);
    assert_eq!(
        (code, reply["code"].as_str()),
        (409, Some("relogin_server")),
        "{reply}"
    );
}

#[test]
fn discarding_keeps_ac_equipped_and_missing_items() {
    let turu = start();
    switches(&turu, ALL);
    let mut items: Vec<Value> = turu
        .bot
        .flash
        .get_opt("world.myAvatar.items")
        .unwrap()
        .unwrap_or_default();
    for (id, name, coins, equipped) in [
        (83001, "Questwalker Token", 1, 0),
        (83002, "Questwalker Blade", 0, 1),
        (83003, "Questwalker Junk", 0, 0),
    ] {
        items.push(
            json!({ "ItemID": id, "CharItemID": id, "sName": name, "iQty": 3,
            "iStk": 10, "sType": "Item", "bEquip": equipped, "bCoins": coins }),
        );
    }
    turu.set("world.myAvatar.items", Value::Array(items));
    for (item, why) in [
        ("Questwalker Token", "AC item"),
        ("Questwalker Blade", "equipped"),
        ("No Such Thing", "no such item"),
    ] {
        let (code, reply) = turu.request(
            AGENT,
            "POST",
            &format!("/inventory/discard?item={}", item.replace(' ', "%20")),
            None,
        );
        assert_eq!(
            (code, reply["code"].as_str()),
            (400, Some("invalid_parameter")),
            "{item}: {reply}"
        );
        assert!(reply["error"].as_str().unwrap().contains(why), "{reply}");
    }
    for quantity in [0, 4, -1] {
        let (code, _) = turu.request(
            AGENT,
            "POST",
            &format!("/inventory/discard?item=Questwalker%20Junk&quantity={quantity}"),
            None,
        );
        assert_eq!(code, 400, "{quantity}");
    }
    // Without the player's ID the packet would be wrong: refused.
    turu.set("world.myAvatar.uid", json!(0));
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/inventory/discard?item=Questwalker%20Junk&quantity=2",
        None,
    );
    assert_eq!(code, 400, "{reply}");
    assert!(
        reply["error"].as_str().unwrap().contains("player's ID"),
        "{reply}"
    );
    turu.set("world.myAvatar.uid", json!(4242));
    // The world fake doesn't take items away: the answer says it isn't done.
    let (code, reply) = turu.request(
        AGENT,
        "POST",
        "/inventory/discard?item=Questwalker%20Junk&quantity=2",
        None,
    );
    assert_eq!(code, 200, "{reply}");
    assert_eq!(
        (
            &reply["name"],
            &reply["discarded"],
            &reply["quantityNow"],
            &reply["done"]
        ),
        (
            &json!("Questwalker Junk"),
            &json!(2),
            &json!(3),
            &json!(false)
        ),
        "{reply}"
    );
}
