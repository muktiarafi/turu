//! Monitor & Control M6 over real HTTP: opt-in Raw Packet sender (`Allow Raw Packets` on hub and
//! reporting machines) and host self-update (`POST /api/host/update`).

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use turu_bot::monitor::Hub;
use turu_bot::monitor::host::{HostCapabilities, HostControl, HostReply};
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{self, ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

struct PacketGame {
    logged_in: AtomicBool,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl PacketGame {
    fn new(logged_in: bool) -> Arc<Self> {
        Arc::new(Self {
            logged_in: AtomicBool::new(logged_in),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().clone()
    }
}

impl FlashHost for PacketGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let strings: Vec<String> = args
            .iter()
            .map(|a| match a {
                FlashArg::String(s) => s.clone(),
                _ => String::new(),
            })
            .collect();
        let arg0 = strings.first().map(String::as_str).unwrap_or_default();
        Ok(match (name, arg0) {
            ("isLoggedIn", _) => self.logged_in.load(Ordering::Relaxed).to_string(),
            ("getGameObject", "world.myAvatar.objData.strUsername") => r#""Questwalker""#.into(),
            ("getGameObject", "world.strMapName") => r#""battleon""#.into(),
            ("getGameObject", "world.strFrame") => r#""Enter""#.into(),
            ("getGameObject", "world.strPad") => r#""Spawn""#.into(),
            ("callGameFunction", _) | ("sendClientPacket", _) => {
                self.calls.lock().push((name.to_owned(), strings));
                "null".into()
            }
            _ => "null".into(),
        })
    }
}

fn playing_bot() -> (Arc<Bot>, Arc<PacketGame>) {
    let game = PacketGame::new(true);
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    (bot, game)
}

fn hub_of(bot: &Arc<Bot>) -> Arc<Hub> {
    let hub = Hub::new(None);
    let tab = bot.clone();
    hub.set_tabs(Arc::new(move || {
        vec![Source {
            id: "tab:0".into(),
            label: "Tab 1".into(),
            bot: tab.clone(),
        }]
    }));
    hub.start();
    hub
}

fn client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
}

fn get(base: &str, path: &str) -> (u16, Value) {
    let r = client()
        .get(format!("{base}{path}"))
        .bearer_auth(KEY)
        .send()
        .unwrap();
    let status = r.status().as_u16();
    let text = r.text().unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, body)
}

fn post(base: &str, path: &str, payload: Option<&Value>) -> (u16, Value) {
    let mut req = client().post(format!("{base}{path}")).bearer_auth(KEY);
    if let Some(body) = payload {
        req = req
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(body).unwrap());
    }
    let r = req.send().unwrap();
    let status = r.status().as_u16();
    let text = r.text().unwrap_or_default();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, body)
}

fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn raw_packet_sender_requires_opt_in_and_validates_payload() {
    let (bot, game) = playing_bot();
    let hub = hub_of(&bot);
    let server = Server::start(
        ([127, 0, 0, 1], 0).into(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub,
        "test".into(),
        true,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    eventually("tab:0 online", || get(&base, "/api/bots/tab%3A0").0 == 200);

    // Off by default even with Allow Control on.
    let (_, state) = get(&base, "/api/state");
    assert_eq!(state["capabilities"]["commands"], json!(true));
    assert_eq!(state["capabilities"]["allowRawPackets"], json!(false));

    let pkt = json!({ "packet": "%xt%zm%cmd%1%hello%", "target": "server", "kind": "String" });
    let (code, body) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&pkt));
    assert_eq!(code, 403, "expected 403 while off: {body}");

    // Enable Allow Raw Packets.
    server.set_allow_raw_packets(true);
    let (_, state) = get(&base, "/api/state");
    assert_eq!(state["capabilities"]["allowRawPackets"], json!(true));

    // Rejects query parameters, unknown fields, empty packet, newlines, bad target/kind.
    let (code, _) = post(&base, "/api/bots/tab%3A0/packet/send?x=1", Some(&pkt));
    assert_eq!(code, 404);
    let (code, _) = post(
        &base,
        "/api/bots/tab%3A0/packet/send",
        Some(&json!({ "packet": "%xt%a%", "extra": 1 })),
    );
    assert_eq!(code, 404);
    for bad in [
        json!({ "packet": "   " }),
        json!({ "packet": "%xt%a%\n%xt%b%" }),
        json!({ "packet": "%xt%a%\0" }),
        json!({ "packet": "%xt%a%", "target": "other" }),
        json!({ "packet": "%xt%a%", "target": "server", "kind": "json" }),
        json!({ "packet": "%xt%a%", "target": "client", "kind": "Xt" }),
    ] {
        let (code, body) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&bad));
        assert_eq!(code, 400, "expected 400 for {bad}: {body}");
    }

    // Valid server String packet.
    let (code, body) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&pkt));
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["sent"], json!(true));
    assert_eq!(body["target"], json!("server"));
    assert_eq!(body["kind"], json!("String"));
    let calls = game.calls();
    assert!(
        calls.iter().any(|(name, args)| name == "callGameFunction"
            && args.first().map(String::as_str) == Some("sfc.sendString")
            && args.get(1).map(String::as_str) == Some("%xt%zm%cmd%1%hello%")),
        "expected sfc.sendString call, got {calls:?}"
    );

    // Valid client JSON packet (also checks case-insensitive kind normalization).
    let client_pkt = json!({
        "packet": "{\"t\":\"xt\",\"b\":{\"r\":-1,\"o\":{}}}",
        "target": "client",
        "kind": "Json"
    });
    let (code, body) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&client_pkt));
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["target"], json!("client"));
    assert_eq!(body["kind"], json!("json"));
    let calls = game.calls();
    assert!(
        calls.iter().any(|(name, args)| name == "sendClientPacket"
            && args.first().map(String::as_str)
                == Some("{\"t\":\"xt\",\"b\":{\"r\":-1,\"o\":{}}}")
            && args.get(1).map(String::as_str) == Some("json")),
        "expected sendClientPacket call, got {calls:?}"
    );

    // Logged out returns 409 (sleep past the short shared-read cache).
    game.logged_in.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(250));
    let (code, body) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&pkt));
    assert_eq!(code, 409, "expected 409 when logged out: {body}");
    game.logged_in.store(true, Ordering::Relaxed);

    // Turning Allow Control off disables raw packets too.
    server.set_allow_control(false);
    let (_, state) = get(&base, "/api/state");
    assert_eq!(state["capabilities"]["allowRawPackets"], json!(false));
    let (code, _) = post(&base, "/api/bots/tab%3A0/packet/send", Some(&pkt));
    assert_eq!(code, 403);
}

#[test]
fn raw_packet_sender_requires_opt_in_on_reporting_machine() {
    let hub = Hub::new(None);
    hub.start();
    let server = Server::start(
        ([127, 0, 0, 1], 0).into(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub,
        "test".into(),
        true,
    )
    .unwrap();
    server.set_allow_raw_packets(true);
    let base = format!("http://{}", server.addr());

    for allow_raw in [false, true] {
        let (bot, game) = playing_bot();
        let machine = if allow_raw { "vps-raw" } else { "vps-safe" };
        let _reporter = Reporter::start(
            hub_of(&bot),
            ReportTo {
                url: base.clone(),
                push_key: PUSH_KEY.into(),
                machine: machine.into(),
                accept_commands: true,
                allow_raw_packets: allow_raw,
                version: "test".into(),
            },
        )
        .unwrap();
        let id = format!(
            "/api/bots/remote%3A{machine}%3A{}%3Atab%3A0",
            push::instance()
        );
        eventually("remote bot", || get(&base, &id).0 == 200);
        let (_, detail) = get(&base, &id);
        assert_eq!(detail["capabilities"]["allowRawPackets"], json!(allow_raw));

        let pkt = json!({ "packet": "%xt%zm%hi%1%", "target": "server", "kind": "String" });
        let (code, body) = post(&base, &format!("{id}/packet/send"), Some(&pkt));
        if allow_raw {
            assert_eq!(code, 200, "{body}");
            assert!(
                game.calls()
                    .iter()
                    .any(|(name, _)| name == "callGameFunction")
            );
        } else {
            assert_eq!(code, 403, "expected remote refusal: {body}");
            assert!(
                game.calls()
                    .iter()
                    .all(|(name, _)| name != "callGameFunction")
            );
        }
    }
}

struct UpdateHost {
    can_install: bool,
    calls: Mutex<Vec<bool>>,
}

impl HostControl for UpdateHost {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities::default()
    }

    fn update_status(&self) -> Option<Value> {
        Some(json!({
            "version": "v0.5.0",
            "current": "0.4.0",
            "url": "https://github.com/muktiarafi/turu/releases/tag/v0.5.0",
            "canInstall": self.can_install,
            "install": { "state": "idle" },
        }))
    }

    fn install_update(&self, stop_running: bool) -> Option<HostReply> {
        self.calls.lock().push(stop_running);
        if !self.can_install {
            return Some((409, json!({ "error": "This client can't update itself." })));
        }
        Some((202, json!({ "updating": "Downloading Turu v0.5.0…" })))
    }
}

#[test]
fn host_update_route_respects_allow_control_and_stop_flag() {
    let hub = Hub::new(None);
    let host = Arc::new(UpdateHost {
        can_install: true,
        calls: Mutex::new(Vec::new()),
    });
    hub.set_host(host.clone());
    hub.start();
    let server = Server::start(
        ([127, 0, 0, 1], 0).into(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub,
        "test".into(),
        false,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());

    let (code, state) = get(&base, "/api/state");
    assert_eq!(code, 200);
    assert_eq!(state["update"]["version"], json!("v0.5.0"));
    assert_eq!(state["update"]["canInstall"], json!(true));

    // Refused while Allow Control is off.
    let (code, _) = post(&base, "/api/host/update", None);
    assert_eq!(code, 403);
    assert!(host.calls.lock().is_empty());

    // Allowed when Allow Control is on; passes stop=1 through.
    server.set_allow_control(true);
    let (code, body) = post(&base, "/api/host/update", None);
    assert_eq!(code, 202, "{body}");
    assert_eq!(body["updating"], json!("Downloading Turu v0.5.0…"));

    let (code, body) = post(&base, "/api/host/update?stop=1", None);
    assert_eq!(code, 202, "{body}");
    assert_eq!(*host.calls.lock(), vec![false, true]);
}

#[test]
fn hub_update_without_host_override_refuses_when_no_update_and_counts_live_scripts() {
    let (bot, _game) = playing_bot();
    let hub = hub_of(&bot);
    let server = Server::start(
        ([127, 0, 0, 1], 0).into(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub.clone(),
        "test".into(),
        true,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    eventually("tab:0 registered", || {
        get(&base, "/api/bots/tab%3A0").0 == 200
    });

    // Without a host override and with no available update, Hub::install_update returns 409.
    let (code, body) = post(&base, "/api/host/update", None);
    assert_eq!(code, 409, "expected 409 when no update available: {body}");
    assert_eq!(body["code"], json!("no_update"));

    // Live in-process running script is detected immediately via Bot (not waiting for snapshot).
    assert_eq!(hub.running_local_scripts(), 0);
    let dir = std::env::temp_dir().join(format!("turu-m6-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let script_path = dir.join("spin.ts");
    std::fs::write(&script_path, "for (;;) { bot.sleep(50); }").unwrap();
    bot.scripts.load(&script_path);
    turu_bot::script::start(&bot).unwrap();
    eventually("script running", || bot.scripts.is_running());
    assert_eq!(hub.running_local_scripts(), 1);
    turu_bot::script::stop(&bot);
    eventually("script stopped", || !bot.scripts.is_running());
    assert_eq!(hub.running_local_scripts(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
