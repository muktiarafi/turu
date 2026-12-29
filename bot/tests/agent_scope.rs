//! The control API's agent scope (`turu_bot::agent`, docs/AQW_MCP_PROPOSAL.md M1b): the agent
//! token reaches only its routes; it's refused while anything runs, over its budget, after a
//! quick failure, and without a quiet Relogin Server; its `/stop` ends only its own runs; runs
//! carry their number and holder; a relogin keeps a run; a shell forwards the agent as the agent.
//! The full token keeps today's rules throughout.

use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::control_api::Tokens;
use turu_bot::journal::{RunEnd, RunKind};
use turu_bot::runs::Holder;

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

fn tokens() -> Tokens {
    Tokens {
        full: FULL.into(),
        agent: Some(AGENT.into()),
    }
}

/// A bot with its own data folder (so `agent.json` and the options are its own), and its API.
fn start() -> (Arc<Bot>, String) {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-agent-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir.clone() });
    let addr =
        turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), tokens()).unwrap();
    (bot, format!("http://{addr}"))
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn call(method: &str, url: &str, token: &str, body: Option<Value>) -> (u16, Value) {
    let client = crate::common::http();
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

fn agent(method: &str, base: &str, route: &str) -> (u16, Value) {
    call(method, &format!("{base}{route}"), AGENT, None)
}

fn full(method: &str, base: &str, route: &str, body: Option<Value>) -> (u16, Value) {
    call(method, &format!("{base}{route}"), FULL, body)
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

fn script(bot: &Bot, name: &str, body: &str) -> std::path::PathBuf {
    let dir = bot.paths.scripts_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "import {{ bot }} from \"turu\";\nexport default function main(): void {{ {body} }}\n"
        ),
    )
    .unwrap();
    path
}

fn quiet_server(base: &str) {
    let (code, _) = full(
        "POST",
        base,
        "/game/options",
        Some(json!({ "reloginServer": "Yorumi" })),
    );
    assert_eq!(code, 200);
}

fn runs(bot: &Bot) -> Vec<Value> {
    bot.journal
        .since(0)
        .entries
        .into_iter()
        .filter(|e| e.kind == "run")
        .map(|e| e.data)
        .collect()
}

#[test]
fn the_agent_token_reaches_only_its_routes() {
    let (_bot, base) = start();
    assert_eq!(agent("GET", &base, "/status").0, 200);
    assert_eq!(
        call(
            "GET",
            &format!("{base}/status"),
            "wrong-wrong-wrong-wrong-wrong-wrong",
            None
        )
        .0,
        401
    );
    for (method, route) in [
        ("GET", "/scheduler"),
        ("POST", "/scheduler/start"),
        ("GET", "/models/scripts"),
        ("POST", "/update"),
        ("POST", "/packet/send"),
        ("GET", "/butler"),
        ("GET", "/snapshot"),
        ("POST", "/script/stop"),
        ("POST", "/relogin"),
        ("POST", "/logout"),
        ("GET", "/log?type=debug"),
        ("GET", "/log?type=packet"),
        ("GET", "/events?logs=debug"),
        ("GET", "/events?logs=script,packet"),
        ("GET", "/events?models=scripts"),
    ] {
        let (code, body) = agent(method, &base, route);
        assert_eq!(
            (code, &body["code"]),
            (403, &json!("not_allowed")),
            "{method} {route}"
        );
    }
    assert_eq!(agent("GET", &base, "/log?type=script").0, 200);
    // The full token still reaches them.
    assert_eq!(full("GET", &base, "/scheduler", None).0, 200);
}

#[test]
fn the_agent_is_refused_while_the_users_script_runs_and_the_user_isnt() {
    let (bot, base) = start();
    quiet_server(&base);
    bot.scripts
        .load(&script(&bot, "users.ts", "for (;;) bot.sleep(20);"));
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script runs", || bot.scripts.is_running());
    let (code, body) = agent("POST", &base, "/map/join?map=battleon");
    assert_eq!((code, &body["code"]), (409, &json!("busy")));
    assert_eq!(body["runs"][0]["holder"], "user");
    assert_eq!(body["runs"][0]["what"], "users.ts");
    // The user's own join isn't refused for running (it fails for want of a game instead).
    let (code, body) = full("POST", &base, "/map/join?map=battleon", None);
    assert_ne!(body["code"], "busy", "{code} {body}");
    // The agent's /stop doesn't touch the user's run.
    let (code, body) = agent("POST", &base, "/stop");
    assert_eq!((code, &body["code"]), (409, &json!("not_yours")));
    assert!(bot.scripts.is_running());
    // The user's does.
    let (code, _) = full("POST", &base, "/stop?wait=5", None);
    assert_eq!(code, 200);
    assert!(!bot.scripts.is_running());
}

#[test]
fn the_agent_needs_a_quiet_relogin_server() {
    let (bot, base) = start();
    bot.scripts.load(&script(&bot, "x.ts", "bot.log(\"ran\");"));
    // The default Relogin Server is Twilly.
    let (code, body) = agent("POST", &base, "/script/start");
    assert_eq!((code, &body["code"]), (409, &json!("relogin_server")));
    assert_eq!(agent("POST", &base, "/login").1["code"], "relogin_server");
    for options in [
        json!({ "reloginServer": "Artix" }),
        json!({ "reloginServer": "alteon (2)" }),
        json!({ "reloginFallback": true }),
        json!({ "autoReloginAny": true }),
    ] {
        let (code, body) = call(
            "POST",
            &format!("{base}/game/options"),
            AGENT,
            Some(options.clone()),
        );
        assert_eq!(
            (code, &body["code"]),
            (409, &json!("relogin_server")),
            "{options}"
        );
    }
    let (code, _) = call(
        "POST",
        &format!("{base}/game/options"),
        AGENT,
        Some(json!({ "reloginServer": "Yorumi" })),
    );
    assert_eq!(code, 200);
    // Relogin Fallback turned on by the user: the agent's runs are refused again.
    full(
        "POST",
        &base,
        "/game/options",
        Some(json!({ "reloginFallback": true })),
    );
    assert_eq!(
        agent("POST", &base, "/script/start").1["code"],
        "relogin_server"
    );
}

#[test]
fn the_agents_run_is_numbered_held_and_stopped_by_its_stop() {
    let (bot, base) = start();
    quiet_server(&base);
    bot.scripts
        .load(&script(&bot, "agents.ts", "for (;;) bot.sleep(20);"));
    let (code, started) = agent("POST", &base, "/script/start");
    assert_eq!(code, 200, "{started}");
    assert_eq!(started["run"]["holder"], "agent");
    let id = started["run"]["id"].as_u64().unwrap();
    let (_, status) = agent("GET", &base, "/status");
    assert_eq!(
        (&status["runs"][0]["id"], &status["runs"][0]["holder"]),
        (&json!(id), &json!("agent"))
    );
    // Busy with its own run too.
    assert_eq!(
        agent("POST", &base, "/map/join?map=battleon").1["code"],
        "busy"
    );
    let (code, stopped) = agent("POST", &base, "/stop?wait=5");
    assert_eq!(code, 200);
    assert_eq!(stopped["stopping"][0]["id"], id);
    assert_eq!(stopped["running"], json!([]));
    let runs = runs(&bot);
    assert_eq!(runs.len(), 2);
    assert_eq!(
        (&runs[0]["runId"], &runs[0]["holder"]),
        (&json!(id), &json!("agent"))
    );
    assert_eq!(
        (&runs[1]["state"], &runs[1]["outcome"]),
        (&json!("ended"), &json!("stopped"))
    );
    assert!(
        bot.logs
            .script
            .text()
            .contains("[agent] POST /script/start")
    );
}

#[test]
fn the_users_stop_script_ends_the_agents_runs() {
    let (bot, base) = start();
    quiet_server(&base);
    bot.scripts
        .load(&script(&bot, "agents.ts", "for (;;) bot.sleep(20);"));
    assert_eq!(agent("POST", &base, "/script/start").0, 200);
    let (code, _) = full("POST", &base, "/script/stop", None);
    assert_eq!(code, 200);
    wait_for("the script stopped", || !bot.scripts.is_running());
    // The agent's script held by an auto-relogin: Stop Script ends it, and no restart follows.
    turu_bot::runs::started(&bot, RunKind::Script, Some("Farm.ts"), Holder::Agent);
    turu_bot::runs::ended(&bot, RunKind::Script, &RunEnd::Relogin);
    assert_eq!(full("POST", &base, "/script/stop", None).0, 200);
    assert!(bot.runs.all().is_empty());
    assert!(
        bot.runs.take_abandoned(),
        "the relogin's restart is skipped"
    );
    // The user's own held script is left to the relogin, as before.
    turu_bot::runs::started(&bot, RunKind::Script, Some("Mine.ts"), Holder::User);
    turu_bot::runs::ended(&bot, RunKind::Script, &RunEnd::Relogin);
    assert_eq!(full("POST", &base, "/script/stop", None).0, 200);
    assert!(!bot.runs.take_abandoned());
    assert!(bot.runs.suspended().is_some());
}

/// Anything that runs holds the agent off, whoever's it is and whatever kind.
#[test]
fn every_kind_of_run_holds_the_agent_off() {
    let (bot, base) = start();
    for (kind, end) in [
        (RunKind::Snippet, RunEnd::Finished),
        (RunKind::Auto, RunEnd::Stopped),
        (RunKind::Script, RunEnd::Relogin),
    ] {
        turu_bot::runs::started(&bot, kind, None, Holder::User);
        let (code, body) = agent("POST", &base, "/map/house");
        assert_eq!((code, &body["code"]), (409, &json!("busy")), "{kind:?}");
        turu_bot::runs::ended(&bot, kind, &end);
    }
    // The suspended script holds it while its relogin is about to restart it.
    bot.runs.restart_pending(true);
    assert_eq!(agent("POST", &base, "/map/house").1["code"], "busy");
    // With no relogin left to resume it, it's ended: it doesn't hold the agent off for good.
    bot.runs.restart_pending(false);
    assert_ne!(agent("POST", &base, "/map/house").1["code"], "busy");
    assert!(bot.runs.all().is_empty());
    let last = bot
        .journal
        .since(0)
        .entries
        .into_iter()
        .rfind(|e| e.kind == "run")
        .unwrap();
    assert_eq!(
        (&last.data["state"], &last.data["outcome"]),
        (&json!("ended"), &json!("stopped"))
    );
}

/// The agent's Stop is one flag with everyone's: it isn't sent while the user's run goes too.
#[test]
fn the_agents_stop_waits_out_the_users_run() {
    let (bot, base) = start();
    turu_bot::runs::started(&bot, RunKind::Auto, Some("Auto Hunt"), Holder::Agent);
    turu_bot::runs::started(&bot, RunKind::Script, Some("Mine.ts"), Holder::User);
    let (code, body) = agent("POST", &base, "/stop");
    assert_eq!((code, &body["code"]), (409, &json!("not_yours")));
    turu_bot::runs::ended(&bot, RunKind::Script, &RunEnd::Finished);
    let (code, body) = agent("POST", &base, "/stop");
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["stopping"][0]["kind"], "auto");
}

#[test]
fn the_agent_cant_reach_a_crowded_server_any_way() {
    let (_bot, base) = start();
    quiet_server(&base);
    let (code, body) = agent("POST", &base, "/login?server=Artix");
    assert_eq!((code, &body["code"]), (409, &json!("relogin_server")));
    assert_eq!(
        agent("POST", &base, "/login?server=%20twilly").1["code"],
        "relogin_server"
    );
    for options in [
        json!({ "reloginServer": " Twilly" }),
        json!({ "reloginServer": "\tArtix" }),
    ] {
        let (code, body) = call(
            "POST",
            &format!("{base}/game/options"),
            AGENT,
            Some(options.clone()),
        );
        assert_eq!(
            (code, &body["code"]),
            (409, &json!("relogin_server")),
            "{options}"
        );
    }
    // Auto Relogin over a crowded Relogin Server set by the user.
    full(
        "POST",
        &base,
        "/game/options",
        Some(json!({ "reloginServer": "Alteon" })),
    );
    let (code, body) = call(
        "POST",
        &format!("{base}/game/options"),
        AGENT,
        Some(json!({ "autoRelogin": true })),
    );
    assert_eq!((code, &body["code"]), (409, &json!("relogin_server")));
}

#[test]
fn the_agent_never_stops_or_configures_the_users_script() {
    let (bot, base) = start();
    quiet_server(&base);
    for route in [
        "/equip?item=Sword&stop=1",
        "/bank/load?stop=true",
        "/script/load?path=inside&stop=1",
        "/script/start?stop=1",
        "/inventory/to-bank?item=Sword&stop=1",
        "/bank/to-inventory?item=Sword&stop=1",
        "/loadout/equip?name=Farm&stop=1",
    ] {
        let (code, body) = agent("POST", &base, route);
        assert_eq!(
            (code, &body["code"]),
            (403, &json!("not_allowed")),
            "{route}"
        );
    }
    // The user's loaded script from outside the scripts folder: the agent can't start it.
    let outside = bot.paths.root.join("users.ts");
    std::fs::write(&outside, "export default function main(): void {}\n").unwrap();
    bot.scripts.load(&outside);
    let (code, body) = agent("POST", &base, "/script/start");
    assert_eq!((code, &body["code"]), (403, &json!("not_allowed")));
    // configure=1 is ignored for the agent: no Script Options window, where the user gets one.
    std::fs::create_dir_all(bot.paths.scripts_dir()).unwrap();
    let path = bot.paths.scripts_dir().join("options.ts");
    std::fs::write(
        &path,
        "import { bot, option } from \"turu\";\n\
         export const scriptOptions = { storage: \"agent-test\", options: [option.bool(\"Fast\", \"Fast\", \"\", false)] };\n\
         export default function main(): void { for (;;) bot.sleep(20); }\n",
    )
    .unwrap();
    bot.scripts.set_interactive(true);
    bot.scripts.load(&path);
    let (code, body) = agent("POST", &base, "/script/start?configure=1");
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["optionsWindow"], false);
    agent("POST", &base, "/stop?wait=5");
    bot.scripts.load(&path);
    let (code, body) = full("POST", &base, "/script/start?configure=1", None);
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["optionsWindow"], true, "the user's start may show it");
    full("POST", &base, "/stop?wait=5", None);
}

#[test]
fn a_quick_failure_backs_the_agent_off() {
    let (bot, base) = start();
    quiet_server(&base);
    bot.scripts
        .load(&script(&bot, "fails.ts", "throw new Error(\"no\");"));
    assert_eq!(agent("POST", &base, "/script/start").0, 200);
    wait_for("the script ended", || !bot.scripts.is_running());
    let (code, body) = agent("POST", &base, "/script/start");
    assert_eq!((code, &body["code"]), (429, &json!("backing_off")));
    assert!(body["retryAfter"].as_u64().unwrap() > 0);
    // The user isn't held back.
    assert_eq!(full("POST", &base, "/script/start", None).0, 200);
}

#[test]
fn the_budget_counts_the_agents_changes() {
    let (bot, base) = start();
    std::fs::write(bot.paths.agent_config_file(), r#"{"actionsPerMinute": 2}"#).unwrap();
    let path = script(&bot, "x.ts", "");
    let load = format!("/script/load?path={}", path.display());
    assert_eq!(agent("POST", &base, &load).0, 200);
    assert_eq!(agent("POST", &base, &load).0, 200);
    let (code, body) = agent("POST", &base, &load);
    assert_eq!((code, &body["code"]), (429, &json!("rate_limited")));
    assert!(body["retryAfter"].as_u64().unwrap() > 0);
    // Reads aren't counted, nor the user's changes.
    assert_eq!(agent("GET", &base, "/status").0, 200);
    assert_eq!(full("POST", &base, &load, None).0, 200);
}

/// Every move into another room is spaced as a join, whichever route makes it.
#[test]
fn gotos_and_house_joins_are_spaced_as_joins() {
    for (first, second) in [
        ("/map/join?map=battleon", "/player/goto?name=Lorekeeper"),
        ("/player/goto?name=Lorekeeper", "/map/house"),
    ] {
        let (_bot, base) = start();
        // The first goes through (it may still fail: this bot isn't logged in).
        assert_ne!(agent("POST", &base, first).0, 429, "{first}");
        let (code, body) = agent("POST", &base, second);
        assert_eq!(
            (code, &body["code"]),
            (429, &json!("rate_limited")),
            "{second}"
        );
        assert!(
            body["error"].as_str().unwrap().contains("joins are"),
            "{body}"
        );
    }
}

/// What a move puts in a packet (a goto's name, a join's map, cell and pad, a hunt's map) can't
/// add fields or end the packet: refused for either token before anything is sent, and the
/// agent's refused moves cost it no join.
#[test]
fn a_moves_text_cant_carry_packet_fields() {
    let (_bot, base) = start();
    let refused = |path: &str, code: &str| {
        for (status, body) in [agent("POST", &base, path), full("POST", &base, path, None)] {
            assert_eq!(
                (&body["code"], status),
                (&json!(code), 400),
                "{path}: {body}"
            );
        }
    };
    for name in [
        "Lorekeeper%25x",
        "Lorekeeper%00",
        "%20",
        "Lore%0Akeeper",
        &"a".repeat(65),
    ] {
        refused(&format!("/player/goto?name={name}"), "invalid_parameter");
    }
    refused("/player/goto", "missing_parameter");
    refused("/player/goto?name=", "missing_parameter");
    refused("/map/join?map=battleon%00%25xt", "invalid_parameter");
    refused("/map/join?map=battleon&cell=Enter%25x", "invalid_parameter");
    refused("/map/join?map=battleon&pad=Spawn%0D", "invalid_parameter");
    refused("/map/join?cell=Enter", "missing_parameter");
    // None of them took the join: a good move still goes through.
    assert_ne!(agent("POST", &base, "/player/goto?name=Lorekeeper").0, 429);
}

/// A hunt's map, cell and pad go into the game's join and jump packets: refused like a join's.
#[test]
fn a_hunts_places_cant_carry_packet_fields() {
    let (_bot, base) = start();
    quiet_server(&base);
    for query in ["map=battleon%00x", "cell=r1%25x", "pad=Left%0A"] {
        let path = format!("/hunt?monster=Frogzard&{query}");
        let (status, body) = agent("POST", &base, &path);
        assert_eq!(
            (status, &body["code"]),
            (400, &json!("invalid_parameter")),
            "{path}: {body}"
        );
    }
    // None of them took the join.
    assert_ne!(agent("POST", &base, "/player/goto?name=Lorekeeper").0, 429);
}

/// One agent change at a time: a second waits for the first.
#[test]
fn the_agents_changes_go_one_at_a_time() {
    let (bot, base) = start();
    let path = script(&bot, "x.ts", "");
    let gate = bot.runs.agent_gate();
    let url = format!("{base}/script/load?path={}", path.display());
    let request = std::thread::spawn(move || call("POST", &url, AGENT, None).0);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!request.is_finished(), "it didn't wait its turn");
    drop(gate);
    assert_eq!(request.join().unwrap(), 200);
}

/// An auto-relogin's stop suspends the script's run; its restart resumes it with the same
/// number and holder, only for the same script. Driven through the script's own start and stop,
/// with the relogin's flag (`servers.stopping_for_relogin`) standing in for the relogin.
#[test]
fn a_relogin_keeps_the_run() {
    use std::sync::atomic::Ordering;
    let (bot, base) = start();
    quiet_server(&base);
    let farm = script(&bot, "Farm.ts", "for (;;) bot.sleep(20);");
    bot.scripts.load(&farm);
    let (code, started) = agent("POST", &base, "/script/start");
    assert_eq!(code, 200, "{started}");
    let id = started["run"]["id"].as_u64().unwrap();
    let relogin_stops = |bot: &Bot| {
        bot.servers
            .stopping_for_relogin
            .store(true, Ordering::Release);
        turu_bot::script::stop(bot);
        wait_for("the script stopped", || !bot.scripts.is_running());
        bot.servers
            .stopping_for_relogin
            .store(false, Ordering::Release);
    };
    relogin_stops(&bot);
    assert!(bot.runs.active().is_empty());
    assert_eq!(bot.runs.suspended().map(|r| r.id), Some(id));
    // The restart resumes it: the same number, still the agent's.
    turu_bot::script::restart_after_relogin(&bot, Some(id)).unwrap();
    wait_for("it runs again", || bot.scripts.is_running());
    let run = bot.runs.of(RunKind::Script).unwrap();
    assert_eq!((run.id, run.holder, run.resumed), (id, Holder::Agent, true));
    // Again, but another script is loaded meanwhile: no resume, nothing starts.
    relogin_stops(&bot);
    bot.scripts.load(&script(&bot, "Other.ts", ""));
    assert!(turu_bot::script::restart_after_relogin(&bot, Some(id)).is_err());
    assert!(!bot.scripts.is_running());
    turu_bot::runs::relogin_gave_up(&bot, Some(id));
    let runs = runs(&bot);
    let states: Vec<_> = runs.iter().map(|r| r["state"].as_str().unwrap()).collect();
    assert_eq!(
        states,
        ["started", "suspended", "started", "suspended", "ended"]
    );
    assert!(
        runs.iter()
            .all(|r| r["runId"] == id && r["holder"] == "agent")
    );
    assert_eq!(runs[2]["resumed"], true);
    assert_eq!(runs[4]["outcome"], "stopped");
    assert!(bot.runs.all().is_empty());
}

/// A start that's refused isn't a quick failure: no back-off.
#[test]
fn a_refused_start_doesnt_back_off() {
    let (bot, base) = start();
    quiet_server(&base);
    let (code, body) = agent("POST", &base, "/script/start");
    assert_eq!(
        (code, &body["code"]),
        (409, &json!("script_refused")),
        "nothing loaded"
    );
    assert_eq!(bot.runs.backoff_left(bot.control.now()), None);
    bot.scripts.load(&script(&bot, "ok.ts", ""));
    assert_eq!(agent("POST", &base, "/script/start").0, 200);
}

/// A shell passes the agent's requests on with the tab's agent token, so the tab's client applies
/// the agent's rules; a tab without one refuses the agent.
#[test]
fn a_shell_forwards_the_agent_as_the_agent() {
    crate::common::data_dir();
    let tab = Bot::new();
    let tab_full = "tab-full-tab-full-tab-full-tab-full";
    let tab_agent = "tab-agent-tab-agent-tab-agent-tab-a";
    let tab_api = turu_bot::control_api::start(
        &tab,
        "127.0.0.1:0".parse().unwrap(),
        Tokens {
            full: tab_full.into(),
            agent: Some(tab_agent.into()),
        },
    )
    .unwrap();
    let second = Bot::new();
    let second_api =
        turu_bot::control_api::start(&second, "127.0.0.1:0".parse().unwrap(), tab_full).unwrap();
    let peers = vec![
        turu_bot::monitor::hub::PeerSource {
            id: "tab:1".into(),
            label: "Hero".into(),
            api: tab_api,
            token: tab_full.into(),
            agent_token: Some(tab_agent.into()),
        },
        turu_bot::monitor::hub::PeerSource {
            id: "tab:2".into(),
            label: "Sidekick".into(),
            api: second_api,
            token: tab_full.into(),
            agent_token: None,
        },
    ];
    let shell = turu_bot::control_api::start_forwarding(
        Arc::new(move || peers.clone()),
        "127.0.0.1:0".parse().unwrap(),
        tokens(),
    )
    .unwrap();
    let base = format!("http://{shell}");
    // The agent reaches the tab as the agent: the tab refuses what the agent can't do.
    assert_eq!(agent("GET", &base, "/status").0, 200);
    assert_eq!(agent("GET", &base, "/scheduler").1["code"], "not_allowed");
    // A gated tool through a tab is the tab's to refuse (its agent.json has no switch on).
    let (code, body) = agent("POST", &base, "/tabs/1/inventory/discard?item=x");
    assert_eq!(
        (code, &body["code"]),
        (403, &json!("not_allowed")),
        "{body}"
    );
    assert!(
        body["error"].as_str().unwrap().contains("allowDiscard"),
        "{body}"
    );
    // The user reaches it as the user.
    assert_eq!(full("GET", &base, "/scheduler", None).0, 200);
    // A tab without an agent token refuses the agent at the shell.
    let (code, body) = agent("GET", &base, "/tabs/2/status");
    assert_eq!((code, &body["code"]), (403, &json!("not_allowed")));
    assert_eq!(full("GET", &base, "/tabs/2/status", None).0, 200);
}

#[test]
fn an_agent_token_like_the_full_one_is_refused() {
    crate::common::data_dir();
    let bot = Bot::new();
    let same = Tokens {
        full: FULL.into(),
        agent: Some(FULL.into()),
    };
    assert!(turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), same).is_err());
    let short = Tokens {
        full: FULL.into(),
        agent: Some("short".into()),
    };
    assert!(turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), short).is_err());
}

/// The agent runs scripts from the scripts folder only, not any file a path reaches.
#[test]
fn the_agent_runs_scripts_from_the_scripts_folder_only() {
    let (bot, base) = start();
    quiet_server(&base);
    // The scripts folder exists, so `../outside` resolves through it.
    let inside = script(&bot, "inside.ts", "");
    let outside = bot.paths.root.join("outside.ts");
    std::fs::write(&outside, "export default function main(): void {}\n").unwrap();
    for route in ["/script/load", "/script/start"] {
        let (code, body) = agent(
            "POST",
            &base,
            &format!("{route}?path={}", outside.display()),
        );
        assert_eq!(
            (code, &body["code"]),
            (403, &json!("not_allowed")),
            "{route}"
        );
        let (code, body) = agent("POST", &base, &format!("{route}?path=../outside"));
        assert_eq!(
            (code, &body["code"]),
            (403, &json!("not_allowed")),
            "{route} ../"
        );
    }
    assert_eq!(
        agent(
            "POST",
            &base,
            &format!("/script/load?path={}", inside.display())
        )
        .0,
        200
    );
    assert_eq!(agent("POST", &base, "/script/load?path=inside").0, 200);
    // The user still can.
    assert_eq!(
        full(
            "POST",
            &base,
            &format!("/script/load?path={}", outside.display()),
            None
        )
        .0,
        200
    );
}

/// `/stop` of a run an auto-relogin holds ends it, and the relogin's restart then starts
/// nothing: for the agent's run with either token, and for the user's with the full one.
#[test]
fn stop_ends_a_suspended_run_for_good() {
    use std::sync::atomic::Ordering;
    let (bot, base) = start();
    quiet_server(&base);
    let farm = script(&bot, "Farm.ts", "for (;;) bot.sleep(20);");
    let suspend = |bot: &Bot| {
        bot.servers
            .stopping_for_relogin
            .store(true, Ordering::Release);
        turu_bot::script::stop(bot);
        wait_for("the script stopped", || !bot.scripts.is_running());
        bot.servers
            .stopping_for_relogin
            .store(false, Ordering::Release);
        bot.runs.suspended().unwrap().id
    };
    for (starter, stopper) in [(AGENT, AGENT), (AGENT, FULL), (FULL, FULL)] {
        bot.scripts.load(&farm);
        let (code, body) = call("POST", &format!("{base}/script/start"), starter, None);
        assert_eq!(code, 200, "{body}");
        let id = suspend(&bot);
        // Held while its relogin is about to restart it, so nothing heals it meanwhile.
        bot.runs.restart_pending(true);
        let (code, body) = call("POST", &format!("{base}/stop?wait=2"), stopper, None);
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["stopping"][0]["id"], id);
        assert!(bot.runs.all().is_empty());
        assert!(turu_bot::script::restart_after_relogin(&bot, Some(id)).is_err());
        assert!(!bot.scripts.is_running());
        assert!(bot.runs.take_abandoned(), "the restart is skipped");
        bot.runs.restart_pending(false);
    }
}

/// A script in the bot's scripts folder declaring options saved in `storage`.
fn options_script(bot: &Bot, storage: &str) -> std::path::PathBuf {
    let dir = bot.paths.scripts_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Opts.ts");
    std::fs::write(
        &path,
        format!(
            r#"import {{ bot, defineScriptOptions, option }} from "turu";
export const scriptOptions = defineScriptOptions("{storage}", [
    option.bool("Buy", "Buy potions", "Buys them first"),
    option.int("Count", "How many", "", 3),
]);
export default function main(): void {{ bot.log(`buy=${{bot.config.get("Buy")}} count=${{bot.config.get("Count")}}`); }}
"#
        ),
    )
    .unwrap();
    path
}

/// `POST /script/start`'s JSON form: a bad path, field or option starts, loads and saves
/// nothing; a good one saves the options, loads and starts in one request.
#[test]
fn script_start_takes_a_json_body_in_one_step() {
    let (bot, base) = start();
    let storage = format!("StartBody{}", std::process::id());
    options_script(&bot, &storage);
    let file = bot.paths.script_options_file(&storage);
    let start = |body: Value| full("POST", &base, "/script/start", Some(body));
    let nothing_happened = |bot: &Bot| {
        assert!(bot.scripts.loaded().is_none(), "a script was loaded");
        assert!(!file.exists(), "options were saved");
        assert!(runs(bot).is_empty(), "a run started");
    };
    for (body, code) in [
        (
            json!({ "path": "Opts", "options": { "Buy": true, "Count": "many" } }),
            "invalid_body",
        ),
        (
            json!({ "path": "Opts", "options": { "Nope": 1 } }),
            "invalid_body",
        ),
        (json!({ "path": "Opts", "colour": "red" }), "invalid_body"),
        (json!({ "path": "Missing" }), "no_script"),
        (json!({ "download": true }), "invalid_body"),
        (json!({ "options": { "Buy": true } }), "no_script"),
    ] {
        let (status, answer) = start(body.clone());
        assert_eq!(
            (status >= 400, &answer["code"]),
            (true, &json!(code)),
            "{body}: {answer}"
        );
        nothing_happened(&bot);
    }
    // The path in the query and in the body.
    let (status, answer) = full(
        "POST",
        &base,
        "/script/start?path=Opts",
        Some(json!({ "path": "Opts" })),
    );
    assert_eq!((status, &answer["code"]), (400, &json!("invalid_body")));
    nothing_happened(&bot);

    let (status, answer) = start(json!({ "path": "Opts", "options": { "Buy": true } }));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["options"], "saved");
    assert_eq!(answer["run"]["holder"], "user");
    wait_for("the script finished", || !bot.scripts.is_running());
    assert!(bot.logs.script.text().contains("buy=true count=3"));
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("Options:Buy=True")
    );

    // Without a path: the loaded script, its options put back to their defaults first.
    let (status, answer) = start(json!({ "resetOptions": true, "options": { "Count": 5 } }));
    assert_eq!(status, 200, "{answer}");
    wait_for("the script finished", || !bot.scripts.is_running());
    assert!(bot.logs.script.text().contains("buy=false count=5"));
    let _ = std::fs::remove_file(&file);
}

/// The agent's path is checked in the body as in the query: never a script outside the scripts
/// folder.
#[test]
fn the_agent_starts_nothing_outside_the_scripts_folder_through_the_body() {
    let (bot, base) = start();
    quiet_server(&base);
    let outside = bot.paths.root.join("Outside.ts");
    std::fs::write(
        &outside,
        "import { bot } from \"turu\";\nexport default function main(): void { bot.log(\"out\"); }\n",
    )
    .unwrap();
    let (code, body) = call(
        "POST",
        &format!("{base}/script/start"),
        AGENT,
        Some(json!({ "path": outside.display().to_string() })),
    );
    assert_eq!(
        (code, &body["code"]),
        (403, &json!("not_allowed")),
        "{body}"
    );
    assert!(bot.scripts.loaded().is_none());
    // Inside, it runs as the agent's.
    script(&bot, "Inside.ts", "bot.log(\"in\");");
    let (code, body) = call(
        "POST",
        &format!("{base}/script/start"),
        AGENT,
        Some(json!({ "path": "Inside" })),
    );
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["run"]["holder"], "agent");
}

/// The agent's script runs leave their outcome at `/runs/result`, so a restarted `turu-mcp`
/// finds how its job ended; the user's don't.
#[test]
fn the_agents_scripts_leave_their_outcome() {
    let (bot, base) = start();
    quiet_server(&base);
    script(&bot, "Fails.ts", "throw new Error(\"no potions\");");
    script(&bot, "Ends.ts", "bot.log(\"done\");");
    let run_of = |path: &str, token: &str| {
        let (code, body) = call(
            "POST",
            &format!("{base}/script/start"),
            token,
            Some(json!({ "path": path })),
        );
        assert_eq!(code, 200, "{body}");
        let id = body["run"]["id"].as_u64().unwrap();
        wait_for("the script ended", || !bot.scripts.is_running());
        id
    };
    let id = run_of("Fails", AGENT);
    let (code, result) = agent("GET", &base, &format!("/runs/result?id={id}&wait=5"));
    assert_eq!(code, 200, "{result}");
    assert_eq!(
        (
            &result["done"],
            &result["kind"],
            &result["what"],
            &result["outcome"]
        ),
        (
            &json!(true),
            &json!("script"),
            &json!("Fails.ts"),
            &json!("failed")
        )
    );
    assert!(
        result["error"].as_str().unwrap().contains("no potions"),
        "{result}"
    );

    // The user's start isn't held back by the agent's back-off.
    let user = run_of("Ends", FULL);
    let (code, result) = agent("GET", &base, &format!("/runs/result?id={user}"));
    assert_eq!((code, &result["code"]), (404, &json!("no_result")));
}
