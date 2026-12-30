//! The web monitor's Chat (docs/MONITOR_CONTROL_PROPOSAL.md, M4): `POST /chat/send` against a fake
//! game, and the chat read, streamed and said through the monitor, for a bot of this computer and
//! for one of a machine that reports here, with and without its Accept Commands.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Lines};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};
use turu_bot::monitor::{Hub, push};
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError, control_api};

const PUSH_KEY: &str = "push0123456789abcdef0123456789ab";
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A game in room 42 that keeps the packets sent, each with when.
struct Game {
    sent: Mutex<Vec<(Instant, String)>>,
    logged_in: AtomicBool,
    player_packets: bool,
}

impl Game {
    fn packets(&self) -> Vec<String> {
        self.sent.lock().iter().map(|(_, p)| p.clone()).collect()
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let arg = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        Ok(match (name, arg(0).as_str()) {
            ("isLoggedIn", _) => self.logged_in.load(Ordering::Relaxed).to_string(),
            ("getGameObject", "world.curRoom") => "42".into(),
            ("callGameFunction", "sfc.sendString") => {
                self.sent.lock().push((Instant::now(), arg(1)));
                "null".into()
            }
            _ => "null".into(),
        })
    }

    fn player_packets(&self) -> bool {
        self.player_packets
    }
}

fn playing(player_packets: bool) -> (Arc<Bot>, Arc<Game>) {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-monitor-chat-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    let game = Arc::new(Game {
        sent: Mutex::default(),
        logged_in: AtomicBool::new(true),
        player_packets,
    });
    bot.set_host(Some(game.clone()));
    (bot, game)
}

/// What the server's socket would bring.
fn heard(bot: &Arc<Bot>, packet: &str) {
    let mut bytes = packet.as_bytes().to_vec();
    bytes.push(0);
    bot.on_socket(3, Direction::Received, &bytes);
}

fn say(bot: &Arc<Bot>, body: &Value) -> (u16, Value) {
    control_api::local(bot, true, "/chat/send", body.to_string().as_bytes())
}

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

fn url(base: &str, bot: &str, route: &str) -> String {
    format!("{base}/api/bots/{}{route}", bot.replace(':', "%3A"))
}

/// The page's request for a bot: a POST with `body`, else a GET.
fn ask(base: &str, bot: &str, route: &str, body: Option<&Value>) -> (u16, Value) {
    let http = crate::common::http();
    let request = match body {
        Some(body) => http
            .post(url(base, bot, route))
            .header(reqwest::header::ORIGIN, base)
            .body(body.to_string()),
        None => http.get(url(base, bot, route)),
    };
    let response = request.timeout(Duration::from_secs(60)).send().unwrap();
    let status = response.status().as_u16();
    let text = response.text().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

struct Stream(Lines<BufReader<reqwest::blocking::Response>>);

impl Stream {
    fn open(base: &str, bot: &str) -> Self {
        let response = crate::common::http()
            .get(url(base, bot, "/chat/stream"))
            .timeout(Duration::from_secs(30))
            .send()
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        Self(BufReader::new(response).lines())
    }

    /// The next event's read, or `None` once the stream ends.
    fn next(&mut self) -> Option<Value> {
        loop {
            if self.0.next()?.ok()? == "event: chat" {
                let data = self.0.next()?.ok()?;
                return serde_json::from_str(data.strip_prefix("data: ")?).ok();
            }
        }
    }
}

fn texts(read: &Value) -> Vec<&str> {
    let lines = read["lines"].as_array().unwrap();
    lines.iter().map(|l| l["text"].as_str().unwrap()).collect()
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn says_a_line_escaped_where_it_is_told_to() {
    for (body, channel, packet) in [
        (
            json!({ "channel": "zone", "text": "100% <3 & > fine" }),
            "zone",
            "%xt%zm%message%42%100#037: #060:3 #038: #062: fine%zone%",
        ),
        (
            json!({ "channel": "party", "text": "ready" }),
            "party",
            "%xt%zm%message%42%ready%party%",
        ),
        (
            json!({ "text": "/g hi all" }),
            "guild",
            "%xt%zm%message%42%hi all%guild%",
        ),
        (
            json!({ "channel": "whisper", "to": "Moon Farer", "text": "a%b" }),
            "whisper",
            "%xt%zm%whisper%1%a#037:b%Moon Farer%",
        ),
        (
            json!({ "text": "/w Moonfarer over here" }),
            "whisper",
            "%xt%zm%whisper%1%over here%Moonfarer%",
        ),
        // With a channel the text is only text.
        (
            json!({ "channel": "zone", "text": "/w Moonfarer hi" }),
            "zone",
            "%xt%zm%message%42%/w Moonfarer hi%zone%",
        ),
    ] {
        let (bot, game) = playing(true);
        let (status, reply) = say(&bot, &body);
        assert_eq!(
            (status, &reply["channel"]),
            (200, &json!(channel)),
            "{body}"
        );
        assert_eq!(game.packets(), [packet], "{body}");
    }
}

#[test]
fn a_line_it_cannot_say_sends_nothing() {
    let (bot, game) = playing(true);
    for (code, body) in [
        ("invalid_body", json!({})),
        ("invalid_body", json!({ "channel": "zone" })),
        ("invalid_body", json!({ "text": "hi", "packet": "%xt%" })),
        (
            "invalid_parameter",
            json!({ "channel": "zone", "text": " \n" }),
        ),
        (
            "invalid_parameter",
            json!({ "channel": "trade", "text": "hi" }),
        ),
        (
            "invalid_parameter",
            json!({ "channel": "whisper", "text": "hi" }),
        ),
        (
            "invalid_parameter",
            json!({ "channel": "whisper", "to": "Moon%zone", "text": "hi" }),
        ),
        (
            "invalid_parameter",
            json!({ "channel": "zone", "to": "Moonfarer", "text": "hi" }),
        ),
        ("invalid_parameter", json!({ "text": "/ww Moonfarer hi" })),
        (
            "invalid_parameter",
            json!({ "channel": "zone", "text": "a".repeat(600) }),
        ),
    ] {
        let (status, reply) = say(&bot, &body);
        assert_eq!((status, &reply["code"]), (400, &json!(code)), "{body}");
        assert!(!reply["error"].as_str().unwrap().is_empty());
    }
    // Every channel needs a character in the game, a whisper too.
    game.logged_in.store(false, Ordering::Relaxed);
    for body in [
        json!({ "channel": "zone", "text": "hi" }),
        json!({ "text": "/w Moonfarer hi" }),
    ] {
        let (status, reply) = say(&bot, &body);
        assert_eq!((status, &reply["code"]), (409, &json!("not_logged_in")));
    }
    assert!(game.packets().is_empty());
}

/// A long line's pieces and the line after it keep the chat's pace, and a second line waits for
/// nobody: it's refused while the first is on its way.
#[test]
fn the_agents_token_says_nothing() {
    let (bot, game) = playing(true);
    let body = json!({ "channel": "zone", "text": "hi" }).to_string();
    let scope = turu_bot::agent::Scope::Agent;
    let (status, answer) = control_api::local_as(&bot, scope, true, "/chat/send", body.as_bytes());
    assert!((400..500).contains(&status), "{status} {answer}");
    assert_eq!(game.packets(), Vec::<String>::new());
}

#[test]
fn lines_keep_their_distance_and_do_not_mix() {
    let (bot, game) = playing(true);
    let long = json!({ "channel": "zone", "text": "word ".repeat(60) });
    std::thread::scope(|scope| {
        let first = scope.spawn(|| say(&bot, &long));
        eventually("first packet", || !game.packets().is_empty());
        let (status, reply) = say(&bot, &json!({ "channel": "party", "text": "now" }));
        assert_eq!((status, &reply["code"]), (429, &json!("rate_limited")));
        assert!(reply["retryAfter"].as_u64().unwrap() >= 1);
        assert_eq!(first.join().unwrap().0, 200);
    });
    assert_eq!(
        say(&bot, &json!({ "channel": "party", "text": "now" })).0,
        200
    );
    let sent = game.sent.lock();
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert!(sent[..3].iter().all(|(_, p)| p.ends_with("word-%zone%")));
    assert!(sent[3].1.ends_with("%now%party%"));
    for pair in sent.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= turu_bot::chat_pace::GAP - Duration::from_millis(10));
    }
}

/// A paused script, or one just stopped, holds nothing up: the person isn't the script.
#[test]
fn a_paused_or_stopped_script_does_not_hold_a_line_up() {
    let (bot, game) = playing(true);
    let line = json!({ "channel": "zone", "text": "hi" });
    bot.control.set_paused(true);
    assert_eq!(say(&bot, &line).0, 200);
    bot.control.set_paused(false);
    bot.control.request_stop();
    assert_eq!(say(&bot, &line).0, 200);
    assert_eq!(game.packets().len(), 2);
}

/// What the page does with the chat of `bot` as `id` at `base`.
fn reads_and_streams(base: &str, id: &str, bot: &Arc<Bot>) {
    heard(bot, "%xt%chatm%-1%zone~anyone for <b>Ultra</b>?%Moonfarer%");
    let (status, read) = ask(base, id, "/chat?since=0", None);
    assert_eq!((status, &read["available"]), (200, &json!(true)));
    assert_eq!(texts(&read), ["anyone for <b>Ultra</b>?"]);
    let mut stream = Stream::open(base, id);
    assert_eq!(texts(&stream.next().unwrap()), ["anyone for <b>Ultra</b>?"]);
    heard(bot, "%xt%whisper%1%line one#038:%Moonfarer%Questwalker%");
    let read = stream.next().unwrap();
    assert_eq!(texts(&read), ["line one&"]);
    assert_eq!(read["lines"][0]["region"], "whisper");
}

#[test]
fn talks_through_the_monitor_of_this_computer() {
    let (bot, game) = playing(true);
    let (_server, base) = serve(&bot, true);
    reads_and_streams(&base, "tab:0", &bot);
    let line = json!({ "channel": "whisper", "to": "Moonfarer", "text": "on my way" });
    let (status, reply) = ask(&base, "tab:0", "/chat/send", Some(&line));
    assert_eq!(
        (status, &reply["to"]),
        (200, &json!("Moonfarer")),
        "{reply}"
    );
    assert_eq!(game.packets(), ["%xt%zm%whisper%1%on my way%Moonfarer%"]);
    // Why a line can't be said comes through.
    let (status, reply) = ask(
        &base,
        "tab:0",
        "/chat/send",
        Some(&json!({ "text": "/dance" })),
    );
    assert_eq!(status, 400);
    assert!(reply["error"].as_str().unwrap().contains("/dance"));
    for (route, body) in [
        ("/chat/send?text=hi", json!({ "text": "hi" })),
        ("/chat/send", json!({ "text": "hi", "raw": true })),
        ("/chat", json!({ "text": "hi" })),
    ] {
        assert_eq!(ask(&base, "tab:0", route, Some(&body)).0, 404, "{route}");
    }
    assert_eq!(ask(&base, "nobody", "/chat/stream", None).0, 404);
    assert_eq!(game.packets().len(), 1);
}

#[test]
fn a_host_that_cannot_read_chat_says_so_first() {
    let (bot, _game) = playing(false);
    let (_server, base) = serve(&bot, true);
    let read = Stream::open(&base, "tab:0").next().unwrap();
    assert_eq!(read["available"], false);
    assert!(texts(&read).is_empty());
}

#[test]
fn without_allow_control_chat_is_read_and_nothing_is_said() {
    let (bot, game) = playing(true);
    let (_server, base) = serve(&bot, false);
    reads_and_streams(&base, "tab:0", &bot);
    let line = json!({ "channel": "zone", "text": "hi" });
    assert_eq!(ask(&base, "tab:0", "/chat/send", Some(&line)).0, 403);
    assert!(game.packets().is_empty());
}

/// The same from a machine that reports here; with its Accept Commands off its chat is read and
/// nothing is said.
#[test]
fn talks_on_another_machine_that_accepts_commands() {
    let (here, _) = playing(true);
    let (_server, base) = serve(&here, true);
    for accept in [true, false] {
        let (bot, game) = playing(true);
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
        let id = format!("remote:{machine}:{}:tab:0", push::instance());
        eventually("the remote tab", || ask(&base, &id, "", None).0 == 200);
        let features = ask(&base, &id, "", None).1["capabilities"]["features"].clone();
        assert!(features.as_array().unwrap().contains(&json!("chat")));
        reads_and_streams(&base, &id, &bot);
        let line = json!({ "channel": "party", "text": "ready" });
        let (status, _) = ask(&base, &id, "/chat/send", Some(&line));
        assert_eq!(status, if accept { 200 } else { 403 });
        assert_eq!(game.packets().len(), usize::from(accept));
    }
}
