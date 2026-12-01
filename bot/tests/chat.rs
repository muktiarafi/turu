//! The game's chat (`turu_bot::chat`, docs/AQW_MCP_PROPOSAL.md M8): lines come from the server's
//! socket only, never the host SWF's `pext` (which a script's client packet reaches too); the
//! agent reads them (`/chat`, `/events?chat=1`) only while `agent.json` turns `allowChat` on, its
//! plain `/events` carries none, and a stream it opened ends once the switch is off. The full
//! token reads them always.

use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Lines};
use std::sync::Arc;
use std::time::Duration;
use turu_bot::control_api::Tokens;
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A host that answers every call with nothing, reporting its player's packets or not.
struct Host {
    player_packets: bool,
}

impl FlashHost for Host {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        Ok("null".into())
    }

    fn player_packets(&self) -> bool {
        self.player_packets
    }
}

/// A bot with its own data folder, a host that reports its packets, and its API.
fn start() -> (Arc<Bot>, String) {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-chat-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    bot.set_host(Some(Arc::new(Host {
        player_packets: true,
    })));
    let tokens = Tokens {
        full: FULL.into(),
        agent: Some(AGENT.into()),
    };
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), tokens).unwrap();
    (bot, format!("http://{addr}"))
}

fn allow_chat(bot: &Bot, on: bool) {
    std::fs::write(
        bot.paths.agent_config_file(),
        json!({ "allowChat": on }).to_string(),
    )
    .unwrap();
}

/// What the server's socket would bring.
fn said(bot: &Arc<Bot>, packet: &str) {
    let mut bytes = packet.as_bytes().to_vec();
    bytes.push(0);
    bot.on_socket(3, Direction::Received, &bytes);
}

fn get(base: &str, token: &str, route: &str) -> (u16, Value) {
    let response = Client::new()
        .get(format!("{base}{route}"))
        .bearer_auth(token)
        .send()
        .unwrap();
    let code = response.status().as_u16();
    (
        code,
        serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
    )
}

type Stream = Lines<BufReader<reqwest::blocking::Response>>;

fn open(base: &str, token: &str, query: &str) -> Stream {
    let response = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .get(format!("{base}/events?{query}"))
        .bearer_auth(token)
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    BufReader::new(response).lines()
}

/// Reads up to the stream's first `script` frame: it has started.
fn started(lines: &mut Stream) {
    loop {
        let line = lines.next().unwrap().unwrap();
        if line == "event: script" {
            return;
        }
    }
}

/// The next frame other than `script` and `log`, or `None` once the stream ends.
fn next_news(lines: &mut Stream) -> Option<(String, Value)> {
    loop {
        let line = lines.next()?.ok()?;
        let Some(event) = line.strip_prefix("event: ") else {
            continue;
        };
        let data = lines.next()?.ok()?;
        let data: Value = serde_json::from_str(data.strip_prefix("data: ")?).ok()?;
        if event != "script" && event != "log" && event != "guild" {
            return Some((event.to_owned(), data));
        }
    }
}

#[test]
fn chat_comes_from_the_servers_socket_and_not_the_swfs_pext() {
    for player_packets in [true, false] {
        crate::common::data_dir();
        let bot = Bot::new();
        bot.set_host(Some(Arc::new(Host { player_packets })));
        // As a script's `send.clientMessage` would make it, with any sender it likes.
        let pext = json!({"params": {"type": "str",
            "dataObj": ["chatm", "-1", "zone~stop now", "Moonfarer"]}});
        bot.on_flash_call("pext", vec![json!(pext.to_string())]);
        assert!(
            bot.chat.since(0, 50).lines.is_empty(),
            "a pext isn't chat (player packets: {player_packets})"
        );
    }
    let (bot, _) = start();
    said(&bot, "%xt%chatm%-1%zone~hello there%Moonfarer%1234%-1%0%");
    said(&bot, "%xt%whisper%1%follow me%Moonfarer%Questwalker%");
    let lines = bot.chat.since(0, 50).lines;
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0].sender.as_str(), lines[0].text.as_str()),
        ("Moonfarer", "hello there")
    );
    assert_eq!(lines[1].region, turu_bot::chat::Region::Whisper);
}

#[test]
fn the_agent_reads_chat_only_with_allow_chat() {
    let (bot, base) = start();
    said(&bot, "%xt%whisper%1%stop%Moonfarer%Questwalker%");

    let (code, reply) = get(&base, AGENT, "/chat");
    assert_eq!(
        (code, &reply["code"]),
        (403, &json!("not_allowed")),
        "{reply}"
    );
    assert!(reply["error"].as_str().unwrap().contains("allowChat"));
    for query in ["chat=1", "chat=1&since_chat=0", "since_chat=0"] {
        let (code, reply) = get(&base, AGENT, &format!("/events?{query}"));
        assert_eq!(
            (code, &reply["code"]),
            (403, &json!("not_allowed")),
            "{query}"
        );
    }

    // The full token reads it always.
    let (code, reply) = get(&base, FULL, "/chat");
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["lines"][0]["sender"], "Moonfarer");
    assert_eq!(reply["lines"][0]["region"], "whisper");
    assert_eq!(reply["cursor"], 1);
    assert_eq!(reply["available"], true);

    allow_chat(&bot, true);
    let (code, reply) = get(&base, AGENT, "/chat?since=0");
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["lines"][0]["text"], "stop");
    let mut stream = open(&base, AGENT, "chat=1&since_chat=0");
    let (event, data) = next_news(&mut stream).unwrap();
    assert_eq!((event.as_str(), &data["text"]), ("chat", &json!("stop")));
}

#[test]
fn chat_off_is_off_and_a_bad_value_is_refused() {
    let (bot, base) = start();
    // Off asks for nothing gated: the agent's plain stream opens without allowChat.
    let mut stream = open(&base, AGENT, "chat=false");
    started(&mut stream);
    let (code, reply) = get(&base, FULL, "/events?chat=maybe");
    assert_eq!(
        (code, &reply["code"]),
        (400, &json!("invalid_parameter")),
        "{reply}"
    );
    // The full token's chat=false carries no chat either.
    let mut stream = open(&base, FULL, "chat=false");
    started(&mut stream);
    said(&bot, "%xt%chatm%-1%zone~not asked for%Moonfarer%");
    said(&bot, MAP_YULGAR);
    let (event, _) = next_news(&mut stream).unwrap();
    assert_eq!(event, "map");
    said(&bot, MAP_BATTLEON);
    let (event, data) = next_news(&mut stream).unwrap();
    assert_eq!((event.as_str(), &data["map"]), ("map", &json!("battleon")));
}

#[test]
fn chat_pages_and_says_where_reading_resumes() {
    let (bot, base) = start();
    for n in 0..3 {
        said(&bot, &format!("%xt%chatm%-1%zone~line {n}%Moonfarer%"));
    }
    let (_, reply) = get(&base, FULL, "/chat?since=1&limit=1");
    assert_eq!(reply["lines"].as_array().unwrap().len(), 1);
    assert_eq!(reply["lines"][0]["text"], "line 1");
    assert_eq!(reply["cursor"], 2);
    assert_eq!(reply["gap"], Value::Null);
    // From before a restart: past the end.
    let (_, reply) = get(&base, FULL, "/chat?since=40");
    assert_eq!(reply["gap"], json!({ "from": 40, "resumeAt": 3 }));
    assert_eq!(reply["cursor"], 3);
    let (code, _) = get(&base, FULL, "/chat?limit=0");
    assert_eq!(code, 400);
    let (code, _) = get(&base, FULL, "/chat?limit=301");
    assert_eq!(code, 400);
}

const MAP_YULGAR: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","strMapName":"yulgar","strMapFileName":"yulgar.swf"}}}"#;
const MAP_BATTLEON: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","strMapName":"battleon","strMapFileName":"battleon.swf"}}}"#;

#[test]
fn the_agents_plain_events_carry_no_chat() {
    let (bot, base) = start();
    allow_chat(&bot, true);
    let mut stream = open(&base, AGENT, "");
    started(&mut stream);
    said(&bot, "%xt%chatm%-1%zone~not for you%Moonfarer%");
    said(&bot, MAP_YULGAR);
    // A read sends the journal's news before any chat: past the first map, a chat line sent
    // with it would be next, before the second map.
    let (event, _) = next_news(&mut stream).unwrap();
    assert_eq!(event, "map");
    said(&bot, MAP_BATTLEON);
    let (event, data) = next_news(&mut stream).unwrap();
    assert_eq!((event.as_str(), &data["map"]), ("map", &json!("battleon")));
}

#[test]
fn the_agents_chat_stream_ends_once_allow_chat_is_off() {
    let (bot, base) = start();
    allow_chat(&bot, true);
    let mut stream = open(&base, AGENT, "chat=1");
    started(&mut stream);
    said(&bot, "%xt%chatm%-1%zone~first%Moonfarer%");
    let (event, data) = next_news(&mut stream).unwrap();
    assert_eq!((event.as_str(), &data["text"]), ("chat", &json!("first")));
    allow_chat(&bot, false);
    said(&bot, "%xt%chatm%-1%zone~second%Moonfarer%");
    assert_eq!(
        next_news(&mut stream),
        None,
        "no chat once the switch is off"
    );
}
