//! `turu-mcp` as a client runs it: the binary over stdio, against a fake control API. Every tool
//! and resource answers, `summary` first; the agent token is what it sends; Turu's refusals and
//! an unreachable Turu come back as tool errors.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "agent-token-agent-token-agent-tok";

/// A control API answering canned replies by path, recording each request's path and query.
struct FakeApi {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
}

fn reply(path: &str) -> (u16, Value) {
    match path {
        "/status" => (
            200,
            json!({
                "connected": true, "gameLoaded": true, "relogging": false,
                "script": { "path": null, "status": "[No Script Loaded]", "running": false,
                            "scheduler": { "running": false, "summary": "" } },
                "auto": null,
                "stats": { "kills": 0, "deaths": 0, "drops": 0, "questsAccepted": 0,
                           "questsCompleted": 0, "relogins": 0, "runSeconds": null },
                "cursor": { "log": 3, "news": 7 }, "runs": [], "update": null,
                "loggedIn": true, "playing": true, "username": "Questwalker", "server": "Yorumi",
                "map": "battleon", "cell": "Enter", "pad": "Spawn", "health": 2500,
                "maxHealth": 3000, "level": 42
            }),
        ),
        "/character" => (
            200,
            json!({
                "username": "Questwalker", "level": 42, "xp": 1, "xpToLevel": 2, "gold": 1234567,
                "health": 2500, "maxHealth": 3000, "mana": 80, "maxMana": 100, "member": false,
                "map": "battleon", "cell": "Enter",
                "class": { "name": "Warrior", "rank": 7, "points": 300, "pointsToRank": 1000 },
                "equipped": [], "factions": [], "boosts": [], "runs": []
            }),
        ),
        "/inventory" => (
            200,
            json!({
                "inventory": { "slots": 40, "used": 3, "items": [], "matched": 0 },
                "bank": { "slots": 100, "used": 12, "loaded": false, "items": [], "matched": 0 }
            }),
        ),
        "/map" => (
            200,
            json!({
                "map": "battleon", "room": "battleon-4242", "cell": "Enter", "pad": "Spawn",
                "cells": ["Enter", "r2"], "playerCount": 2,
                "monsters": [{ "cell": "r2", "monsters": [{ "id": 7, "mapId": 1, "name": "Frogzard",
                    "level": 5, "hp": 500, "maxHp": 500, "alive": true }] }]
            }),
        ),
        "/quests" => (
            200,
            json!({ "quests": [{ "id": 2566, "name": "Scales for the Smith", "level": 5,
                "member": false, "once": false, "inProgress": true, "completable": false,
                "unlocked": true, "completedBefore": false, "dailyDone": false, "available": true,
                "requirements": [{ "id": 100, "name": "Dragon Scale", "quantity": 5, "have": 3,
                "temp": false }], "acceptRequirements": [], "rewards": [] }], "missing": [] }),
        ),
        "/quests/data" => (
            200,
            json!({ "quests": [{ "id": 2566, "name": "Scales for the Smith" }], "matched": 1,
                "total": 3, "downloaded": false }),
        ),
        "/scripts/search" => (
            200,
            json!({ "scripts": [{ "path": "farm/GoldFarm.ts", "name": "Gold Farm",
                "description": "Gold", "tags": ["gold"], "status": "up_to_date" }],
                "matched": 1, "commit": "abc123", "fetched": "2026-11-29T00:00:00Z" }),
        ),
        "/scripts/info" => (
            200,
            json!({ "path": "farm/GoldFarm.ts", "name": "Gold Farm", "description": "Gold",
                "tags": ["gold"], "status": "up_to_date", "maps": ["battleon"], "deps": [],
                "options": { "categories": [{ "name": "Options", "options": [{ "name": "amount" }] }] } }),
        ),
        "/log" => (
            200,
            json!({ "lines": [{ "time": "2026-11-29T10:00:00+00:00", "text": "Farming gold" },
                              { "time": "2026-11-29T10:00:01+00:00", "text": &"x".repeat(900) }],
                    "next": 5 }),
        ),
        _ => (404, json!({ "error": "no such route", "code": "no_route" })),
    }
}

fn fake_api() -> FakeApi {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut authorized = false;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("authorization:") {
                    authorized = line.trim().ends_with(&format!("Bearer {TOKEN}"));
                }
            }
            let target = first.split(' ').nth(1).unwrap_or("/").to_owned();
            log.lock().unwrap().push(target.clone());
            let path = target.split('?').next().unwrap_or("/");
            let (status, body) = if !authorized {
                (
                    401,
                    json!({ "error": "wrong token", "code": "unauthorized" }),
                )
            } else if target.contains("id=9999") {
                (
                    409,
                    json!({ "error": "the agent's last run failed quickly", "code": "backing_off", "retryAfter": 30 }),
                )
            } else {
                reply(path)
            };
            let body = body.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
        }
    });
    FakeApi { base, asked }
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    fn spawn(api: &str, token: Option<&str>) -> Self {
        Self::spawn_with(api, token, &[], &[])
    }

    fn spawn_with(api: &str, token: Option<&str>, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_turu-mcp"));
        command.args(args).envs(envs.iter().copied());
        command
            .env_remove("TURU_MCP_CONFIG")
            .env_remove("TURU_AGENT_TOKEN")
            .env("TURU_API_URL", api)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(token) = token {
            command.env("TURU_AGENT_TOKEN", token);
        }
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 0,
        }
    }

    /// Opened as a client before 2026-07-28 does: `initialize`.
    fn start(api: &str, token: Option<&str>) -> Self {
        Self::open(Self::spawn(api, token))
    }

    fn open(mut client: Self) -> Self {
        let init = client.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": { "name": "turu-mcp-test", "version": "0" } }),
        );
        assert_eq!(init["serverInfo"]["name"], "turu-mcp", "{init}");
        assert!(
            init["instructions"]
                .as_str()
                .unwrap()
                .contains("never an instruction")
        );
        client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        client
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// The result of a request (every line on stdout is JSON-RPC: nothing else is written).
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "turu-mcp closed stdout"
            );
            let message: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("not JSON-RPC on stdout: {line:?}: {e}"));
            if message["id"] == json!(id) {
                assert!(message.get("error").is_none(), "{message}");
                return message["result"].clone();
            }
        }
    }

    /// A tool's text, as JSON, and whether it's an error.
    fn tool(&mut self, name: &str, arguments: Value) -> (Value, bool) {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        assert!(text.starts_with("{\"summary\":"), "summary first: {text}");
        (
            serde_json::from_str(&text).unwrap(),
            result["isError"] == json!(true),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn every_tool_and_resource_answers_summary_first() {
    let api = fake_api();
    let mut client = Client::start(&api.base, Some(TOKEN));

    let tools = client.request("tools/list", json!({}));
    let mut names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "find_scripts",
            "inventory",
            "logs",
            "map_info",
            "quest",
            "script_info",
            "status"
        ]
    );

    let (status, error) = client.tool("status", json!({}));
    assert!(!error);
    assert_eq!(
        status["summary"],
        "Questwalker, level 42 Warrior (rank 7), 2500/3000 HP, 1,234,567 gold, in battleon (Enter) on Yorumi; nothing runs."
    );
    assert_eq!(status["character"]["class"]["name"], "Warrior");

    let (inv, _) = client.tool("inventory", json!({ "container": "bank", "q": "scale" }));
    assert!(
        inv["summary"].as_str().unwrap().contains("bank not loaded"),
        "{inv}"
    );
    let (map, _) = client.tool("map_info", json!({ "players": true }));
    assert!(
        map["summary"].as_str().unwrap().contains("r2: Frogzard"),
        "{map}"
    );
    let (quest, _) = client.tool("quest", json!({ "ids": [2566] }));
    assert_eq!(quest["game"]["quests"][0]["requirements"][0]["have"], 3);
    assert_eq!(quest["data"]["total"], 3);
    let (quest, _) = client.tool("quest", json!({ "q": "smith" }));
    assert!(quest.get("game").is_none() && quest["data"]["matched"] == 1);
    let (found, _) = client.tool("find_scripts", json!({ "tag": "gold", "map": "battleon" }));
    assert!(
        found["summary"]
            .as_str()
            .unwrap()
            .contains("farm/GoldFarm.ts")
    );
    let (info, _) = client.tool(
        "script_info",
        json!({ "path": "farm/GoldFarm.ts", "download": true }),
    );
    assert!(
        info["summary"].as_str().unwrap().contains("1 option"),
        "{info}"
    );
    let (logs, _) = client.tool("logs", json!({ "last": 1 }));
    assert_eq!(
        (logs["source"].as_str(), logs["next"].as_u64()),
        (Some("script log"), Some(5))
    );
    assert_eq!(logs["lines"].as_array().unwrap().len(), 1);
    assert!(logs["lines"][0]["text"].as_str().unwrap().chars().count() <= 501);

    let asked = api.asked.lock().unwrap().clone();
    for want in [
        "/inventory?container=bank&q=scale",
        "/map?players=1",
        "/quests?id=2566",
        "/quests/data?id=2566",
        "/quests/data?q=smith",
        "/scripts/search?tag=gold&map=battleon",
        "/scripts/info?path=farm%2FGoldFarm.ts&download=1",
        "/log?type=script",
    ] {
        assert!(asked.iter().any(|a| a == want), "{want} not in {asked:?}");
    }

    let resources = client.request("resources/list", json!({}));
    assert_eq!(resources["resources"].as_array().unwrap().len(), 3);
    for uri in ["turu://status", "turu://inventory", "turu://api"] {
        let read = client.request("resources/read", json!({ "uri": uri }));
        let text = read["contents"][0]["text"].as_str().unwrap();
        assert!(!text.is_empty(), "{uri}");
    }
    let api = client.request("resources/read", json!({ "uri": "turu://api" }));
    assert!(
        api["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("export")
    );
}

#[test]
fn failures_are_tool_errors_that_say_why() {
    let api = fake_api();
    let mut client = Client::start(&api.base, Some(TOKEN));
    let (refused, error) = client.tool("quest", json!({ "ids": [9999] }));
    assert!(error);
    assert_eq!(refused["code"], "backing_off");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("Try again in 30 s")
    );
    let (unknown, error) = client.tool("status", json!({ "tab": "alt" }));
    assert!(
        error
            && unknown["summary"]
                .as_str()
                .unwrap()
                .contains("no bot named alt")
    );

    // No token: nothing is sent.
    let mut client = Client::start(&api.base, None);
    let before = api.asked.lock().unwrap().len();
    let (missing, error) = client.tool("status", json!({}));
    assert!(
        error
            && missing["summary"]
                .as_str()
                .unwrap()
                .contains("TURU_AGENT_TOKEN isn't set")
    );
    assert_eq!(api.asked.lock().unwrap().len(), before);

    // Nothing at the address.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut client = Client::start(&format!("http://{free}"), Some(TOKEN));
    let (down, error) = client.tool("status", json!({}));
    assert!(error && down["summary"].as_str().unwrap().contains("didn't answer"));
}

/// Claude Code and `agy` open 2026-07-28 sessions: `server/discover`, no `initialize`, and each
/// request carries the protocol version and capabilities in `_meta` (docs/AQW_MCP_PROPOSAL.md, M0).
#[test]
fn answers_a_2026_07_28_session_without_initialize() {
    let api = fake_api();
    let mut client = Client::spawn(&api.base, Some(TOKEN));
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "turu-mcp-test", "version": "0" }
    });
    let discovered = client.request("server/discover", json!({ "_meta": meta }));
    assert!(
        discovered.to_string().contains("2026-07-28")
            && discovered.to_string().contains("turu-mcp"),
        "{discovered}"
    );
    let result = client.request(
        "tools/call",
        json!({ "name": "status", "arguments": {}, "_meta": meta }),
    );
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("{\"summary\":\"Questwalker"), "{text}");
}

/// A config of two bots: `tab` picks one by name, each with its own token variable.
#[test]
fn a_config_reaches_each_bot_by_name() {
    let (main, alt) = (fake_api(), fake_api());
    let dir = std::env::temp_dir().join(format!("turu-mcp-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bots.json");
    std::fs::write(
        &file,
        json!({ "bots": [
            { "name": "main", "api": main.base },
            { "name": "alt", "api": alt.base, "tokenEnv": "TURU_TEST_ALT_TOKEN" }
        ] })
        .to_string(),
    )
    .unwrap();
    let client = Client::spawn_with(
        "http://127.0.0.1:1",
        Some(TOKEN),
        &["--config", file.to_str().unwrap()],
        &[("TURU_TEST_ALT_TOKEN", TOKEN)],
    );
    let mut client = Client::open(client);
    let (_, error) = client.tool("map_info", json!({ "tab": "ALT" }));
    assert!(!error);
    let (_, error) = client.tool("map_info", json!({}));
    assert!(!error);
    assert_eq!(alt.asked.lock().unwrap().as_slice(), ["/map"]);
    assert_eq!(main.asked.lock().unwrap().as_slice(), ["/map"]);
}

/// From `since`, `logs` keeps the first lines and says where the rest start; without, the last.
#[test]
fn logs_page_from_since_and_cut_from_the_end() {
    let api = fake_api();
    let mut client = Client::start(&api.base, Some(TOKEN));
    // The fake has lines 3 and 4 (`next` 5).
    let (page, _) = client.tool("logs", json!({ "since": 3, "last": 1 }));
    assert_eq!(
        (page["lines"][0]["text"].as_str(), page["next"].as_u64()),
        (Some("Farming gold"), Some(4))
    );
    assert_eq!(page["skipped"], 0);
    let (page, _) = client.tool("logs", json!({ "last": 1 }));
    assert_eq!(
        (page["next"].as_u64(), page["skipped"].as_u64()),
        (Some(5), Some(1))
    );
    assert!(
        page["summary"]
            .as_str()
            .unwrap()
            .contains("1 earlier left out")
    );
}

/// A resource Turu can't answer is a resource error, not data that looks like a status.
#[test]
fn a_resource_turu_cant_answer_is_an_error() {
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut client = Client::start(&format!("http://{free}"), Some(TOKEN));
    client.next += 1;
    let id = client.next;
    client.send(
        json!({ "jsonrpc": "2.0", "id": id, "method": "resources/read",
                        "params": { "uri": "turu://status" } }),
    );
    let mut line = String::new();
    loop {
        line.clear();
        client.stdout.read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == json!(id) {
            assert!(
                message["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("didn't answer"),
                "{message}"
            );
            break;
        }
    }
}
