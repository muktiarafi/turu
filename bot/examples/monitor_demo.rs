//! Turu Monitor & Control with made-up bots, to see the page without a game: two machines, a bot
//! that stalled, one that failed, one logged out, and one from its last run.
//!
//! `cargo run -p turu_bot --example monitor_demo [port]`, then <http://127.0.0.1:9121>. Commands
//! are answered but change nothing beyond the demo.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turu_bot::monitor::Hub;
use turu_bot::monitor::hub::{CommandResult, Report};
use turu_bot::monitor::server::{Key, Server};

const MINUTE: u64 = 60_000;
const GB: u64 = 1 << 30;
const MB: u64 = 1 << 20;

/// A made-up bot: its machine, id there, label, character, script, minutes it has run, gold and
/// kills a minute, and how it is.
struct Demo(
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u64,
    u64,
    u64,
    How,
);

#[derive(Clone, Copy, PartialEq)]
enum How {
    Running,
    /// Runs, but has gained nothing for this many minutes.
    Stalled(u64),
    Failed,
    Paused,
    Relogging,
    LoggedOut,
    AutoAttack,
    Idle,
}

const HOME: &str = "Study PC";
const VPS: &str = "vps-1";
const MAPS: [&str; 3] = ["tercessuinotlim-7731", "battleon-1", "icestormarena-4402"];

const BOTS: [Demo; 10] = [
    Demo(
        HOME,
        "tab:0",
        "Tab 1",
        "Questwalker",
        Some("SuppliesToSpinTheWheel"),
        372,
        6970,
        5,
        How::Running,
    ),
    Demo(
        HOME,
        "tab:1",
        "Tab 2",
        "Duskwarden",
        Some("EmblemofNulgath"),
        96,
        900,
        7,
        How::Failed,
    ),
    Demo(
        HOME,
        "tab:2",
        "Tab 3",
        "Miravane",
        Some("GoldFarm"),
        185,
        20_075,
        11,
        How::Running,
    ),
    Demo(
        HOME,
        "tab:3",
        "Tab 4",
        "Tinderfox",
        Some("SwagTokenA"),
        161,
        18,
        4,
        How::Stalled(24),
    ),
    Demo(
        HOME,
        "army:oak",
        "Oakhollow",
        "Oakhollow",
        Some("Leveling"),
        48,
        1605,
        6,
        How::Paused,
    ),
    Demo(
        VPS,
        "army:grim",
        "Grimlark",
        "Grimlark",
        Some("InfiniteLegionDarkCaster"),
        570,
        4381,
        8,
        How::Running,
    ),
    Demo(
        VPS,
        "army:pell",
        "Pellwyn",
        "Pellwyn",
        Some("DirtyDeedsDoneDirtCheapWithAVeryLongScriptNameIndeed"),
        317,
        3140,
        5,
        How::Relogging,
    ),
    Demo(
        VPS,
        "army:ash",
        "Ashenfold",
        "Ashenfold",
        Some("CombatTrophy"),
        82,
        911,
        3,
        How::Running,
    ),
    Demo(
        VPS,
        "army:kest",
        "Kestrelle",
        "Kestrelle",
        None,
        40,
        1183,
        6,
        How::AutoAttack,
    ),
    Demo(
        VPS,
        "army:fenn",
        "Fennimore",
        "Fennimore",
        Some("TheEdgeOfAnEra"),
        0,
        0,
        0,
        How::LoggedOut,
    ),
];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Kills (or gold, with its own rate) after `minute` minutes: uneven, the same each time.
fn gained(rate: u64, minutes: u64, seed: u64) -> u64 {
    (0..minutes)
        .map(|m| {
            let wobble = (m * 7919 + seed * 104_729) % 11;
            rate * (6 + wobble) / 11
        })
        .sum()
}

fn snapshot(bot: &Demo, seed: u64, how: How, started: u64) -> Value {
    let Demo(_, _, _, name, script, ran, gold, kills, _) = *bot;
    let minutes = ran + (now() - started) / MINUTE;
    let earning = match how {
        How::Stalled(since) => ran - since,
        How::Failed => ran - 14,
        How::Running | How::AutoAttack => minutes,
        _ => ran,
    };
    let (gold, kills) = (gained(gold, earning, seed), gained(kills, earning, seed));
    let running = matches!(
        how,
        How::Running | How::Stalled(_) | How::Paused | How::Relogging
    );
    let status = match how {
        How::Failed => "[Error]",
        How::Paused => "[Paused]",
        _ if running => "[Running]",
        _ => "[Stopped]",
    };
    let state = match how {
        How::LoggedOut => "loggedOut",
        How::Relogging => "loading",
        _ => "playing",
    };
    let beat = now() / 2000 + seed;
    json!({
        "name": name,
        "state": state,
        "relogging": how == How::Relogging,
        "script": { "name": script, "path": null, "status": status, "running": running },
        "auto": (how == How::AutoAttack).then_some("Auto Attack"),
        "server": "Galanoth",
        "map": MAPS[seed as usize % 3],
        "roomId": 7731,
        "cell": "m2",
        "pad": "Left",
        "level": 100,
        "gold": 61_204_880 + gold,
        "coins": 1250,
        "xp": kills * 4400,
        "hp": { "cur": 3000 + (beat * 37 % 2230), "max": 5230 },
        "mp": { "cur": 40 + (beat * 13 % 60), "max": 100 },
        "target": (state == "playing" && how != How::Failed && how != How::Idle)
            .then(|| json!({ "name": "Nulgath Larva", "hp": 62_000 - beat * 3100 % 62_000, "maxHp": 62_000 })),
        "stats": {
            "kills": kills, "deaths": seed % 3, "drops": kills / 160, "questsAccepted": kills / 50,
            "questsCompleted": kills / 50, "relogins": seed % 2,
            "runSeconds": (running || how == How::Failed).then_some(minutes * 60),
        },
        "session": running.then(|| json!({ "seconds": minutes * 60, "gold": gold, "xp": kills * 4400 })),
        "class": "LightCaster",
        "equipment": ["LightCaster", "Necrotic Sword of Doom", "Ascended Paragon Helm", "Dragonheart Cape"],
        "quests": ["Supplies to Spin The Wheel of Chance", "The Assistant"],
        "inventory": { "items": 231, "used": 214, "slots": 300 },
        "sampledAt": now(),
    })
}

fn events(seed: u64, how: How) -> Value {
    let at = |minutes: u64| now() - minutes * MINUTE;
    let mut list = vec![
        json!({ "at": at(52), "kind": "scriptStarted", "text": "Started" }),
        json!({ "at": at(46 - seed), "kind": "drop", "text": "Unidentified 13 x1" }),
        json!({ "at": at(21 + seed), "kind": "drop", "text": "Dark Crystal Shard x2" }),
        json!({ "at": at(8 + seed), "kind": "drop", "text": "Tainted Gem x3" }),
    ];
    if seed % 3 == 1 {
        list.push(json!({ "at": at(17), "kind": "death", "text": "Died" }));
    }
    match how {
        How::Failed => list.push(json!({ "at": at(14), "kind": "scriptError", "text": "Not enough Unidentified 13: quest 2857 can't be turned in" })),
        How::Relogging => list.push(json!({ "at": at(0), "kind": "relogin", "text": "Disconnected, relogging" })),
        _ => {}
    }
    list.sort_by_key(|event| event["at"].as_u64());
    for (seq, event) in list.iter_mut().enumerate() {
        event["seq"] = json!(seq);
    }
    Value::Array(list)
}

/// Six hours of points, as they'd be in `monitor.json`.
fn history(bot: &Demo, seed: u64) -> Value {
    let Demo(.., ran, gold, kills, how) = *bot;
    let quiet = match how {
        How::Stalled(minutes) => minutes,
        How::Failed => 14,
        _ => 0,
    };
    let points = (1..=ran.min(359)).rev().map(|ago| {
        let minute = (ran - ago).min(ran - quiet);
        let kills = gained(kills, minute, seed);
        json!({
            "at": now() - ago * MINUTE, "gold": 61_204_880 + gained(gold, minute, seed),
            "xp": kills * 4400, "kills": kills, "drops": kills / 160,
        })
    });
    points.collect()
}

fn saved(bot: &Demo, seed: u64, how: How, started: u64) -> Value {
    let Demo(machine, _, label, ..) = *bot;
    let snapshot = snapshot(bot, seed, how, started);
    let stats = &snapshot["stats"];
    let gains = match how {
        How::Stalled(minutes) => json!({
            "since": now() - minutes * MINUTE, "at": now(), "runSeconds": stats["runSeconds"],
            "counters": [stats["kills"], stats["drops"], stats["questsCompleted"], snapshot["gold"], snapshot["xp"]],
        }),
        _ => Value::Null,
    };
    json!({
        "label": label, "machine": machine, "lastSeen": now(), "events": events(seed, how),
        "history": history(bot, seed), "gains": gains, "snapshot": snapshot,
    })
}

fn resources(machine: &str) -> Value {
    let (os, version, cores, total, free, cpu) = if machine == VPS {
        (
            "linux",
            "Debian GNU/Linux 12 (bookworm) in a container",
            2,
            4 * GB,
            290 * MB,
            71.0,
        )
    } else {
        (
            "windows",
            "Windows 11 (build 22631)",
            12,
            24 * GB,
            9 * GB,
            38.0,
        )
    };
    let base = if machine == VPS { 520 } else { 912 };
    let hour: Vec<_> = (1..=60u64)
        .rev()
        .map(|ago| {
            json!([
                now() - ago * MINUTE,
                (base - ago * 3 + ago * ago % 17) * MB,
                free + ago * MB / 4
            ])
        })
        .collect();
    let container = (machine == VPS).then(|| json!({ "used": 1700 * MB, "limit": 2 * GB }));
    json!({
        "at": now(),
        "machine": {
            "os": os, "osVersion": version, "cores": cores, "cpuPercent": cpu,
            "memoryTotal": total, "memoryAvailable": free,
        },
        "process": {
            "cpuPercent": 34.0, "rss": base * MB, "peakRss": (base + 80) * MB, "container": container,
        },
        "history": hour,
    })
}

/// What the control API would answer, and what it does to the bot.
fn answer(route: &str, body: &str, how: &mut How, options: &mut Value) -> Value {
    let path = route.split('?').next().unwrap_or_default();
    *how = match path {
        "/script/start" | "/script/resume" => How::Running,
        "/script/pause" => How::Paused,
        "/script/stop" | "/auto/stop" | "/login" => How::Idle,
        "/auto/attack" => How::AutoAttack,
        "/logout" => How::LoggedOut,
        _ => *how,
    };
    match path {
        "/script/options" => {
            let set: Value = serde_json::from_str(body).unwrap_or_default();
            let mut saved = false;
            for category in options["categories"].as_array_mut().into_iter().flatten() {
                for option in category["options"].as_array_mut().into_iter().flatten() {
                    let name = option["name"].as_str().unwrap_or_default().to_owned();
                    if !set[&name].is_null() {
                        option["value"] = set[&name].clone();
                        saved = true;
                    }
                }
            }
            if saved {
                options["options"] = json!("saved");
            }
            options.clone()
        }
        "/log" => {
            let since = route
                .split("since=")
                .nth(1)
                .and_then(|n| n.split('&').next())
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
            let next = now() / 5000;
            let from = if since == 0 { next - 40 } else { since };
            let lines: Vec<_> = (from..next)
                .map(|n| json!({ "time": n * 5000, "text": format!("Killing Nulgath Larva for Tainted Gem ({}/25)", n % 25) }))
                .collect();
            json!({ "lines": lines, "next": next })
        }
        _ => json!({ "ok": true }),
    }
}

fn script_options() -> Value {
    json!({
        "script": "nation/SuppliesToSpinTheWheel.ts", "options": "defaults",
        "file": "SuppliesToSpinTheWheel.cfg",
        "categories": [{ "name": "Options", "options": [
            { "name": "maxUni", "displayName": "Unidentified 13 to farm", "description": "Stops at this many", "kind": "int", "value": 13 },
            { "name": "sellMems", "displayName": "Sell member items", "description": "Sells what only members can use", "kind": "bool", "value": true },
            { "name": "reward", "displayName": "Reward", "description": "What to take from each turn-in", "kind": "choice", "value": "Tainted_Gem", "choices": ["Tainted_Gem", "Dark_Crystal_Shard", "Diamond_of_Nulgath"] },
            { "name": "room", "displayName": "Room number", "description": "", "kind": "string", "value": "7731" },
        ] }],
    })
}

fn main() {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(9121u16);
    let started = now();
    let mut how: Vec<How> = BOTS.iter().map(|b| b.8).collect();
    let mut options = vec![script_options(); BOTS.len()];

    // What an earlier run would have saved, so the hours are there at once.
    let dir = std::env::temp_dir().join(format!("turu-monitor-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let file = dir.join("monitor.json");
    let mut list: Vec<Value> = (0..BOTS.len())
        .map(|i| saved(&BOTS[i], i as u64, how[i], started))
        .collect();
    let gone = Demo(
        HOME,
        "tab:9",
        "Tab 5",
        "Wrenlow",
        Some("Leveling"),
        120,
        800,
        4,
        How::Idle,
    );
    let mut gone = saved(&gone, 4, How::Idle, started);
    gone["lastSeen"] = json!(now() - 190 * MINUTE);
    list.push(gone);
    std::fs::write(&file, serde_json::to_vec(&list).expect("JSON")).expect("the saved bots");
    let hub = Hub::new(Some(file));
    let _ = std::fs::remove_dir_all(&dir);

    let key = || Key::new("demo-demo-demo-demo-demo-demo-demo".into());
    let allow_control = !std::env::args().any(|a| a == "--read-only");
    let server = Server::start(
        ([127, 0, 0, 1], port).into(),
        key(),
        key(),
        hub.clone(),
        env!("CARGO_PKG_VERSION").into(),
        allow_control,
    )
    .expect("the server");
    println!("http://{}", server.addr());

    let mut results: HashMap<&str, Vec<CommandResult>> = HashMap::new();
    let mut first = true;
    loop {
        for machine in [HOME, VPS] {
            let bots: Vec<Value> = BOTS
                .iter()
                .enumerate()
                .filter(|(_, b)| b.0 == machine)
                .map(|(i, b)| {
                    let seed = i as u64;
                    let process = b.1.starts_with("army:").then(|| {
                        json!({ "cpuPercent": 12.5 + seed as f64, "rss": (310 + seed * 9) * MB, "peakRss": (380 + seed * 9) * MB })
                    });
                    json!({
                        "id": b.1, "label": b.2, "snapshot": snapshot(b, seed, how[i], started),
                        "events": if first { events(seed, how[i]) } else { json!([]) },
                        "next": 8, "process": process,
                    })
                })
                .collect();
            let report: Report = serde_json::from_value(json!({
                "machine": machine, "instance": "demo", "version": "demo", "host": machine,
                "resources": resources(machine), "bots": bots,
                "results": results.remove(machine).unwrap_or_default(),
            }))
            .expect("a report");
            hub.record_report(report);
            for command in hub.take_commands(machine, "demo") {
                let Some(i) = BOTS
                    .iter()
                    .position(|b| b.0 == machine && b.1 == command.bot)
                else {
                    continue;
                };
                println!("{} {} {}", BOTS[i].3, command.route, command.body);
                let body = answer(&command.route, &command.body, &mut how[i], &mut options[i]);
                results.entry(machine).or_default().push(CommandResult {
                    seq: command.seq,
                    status: 200,
                    body,
                });
            }
        }
        first = false;
        std::thread::sleep(Duration::from_millis(500));
    }
}
