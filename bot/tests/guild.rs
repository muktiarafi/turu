//! The guild roster (`turu_bot::guild`, docs/PROPOSAL of turu-guild, G0) and saying things in
//! the game's chat (`send.chat`, `send.whisper`):
//!
//! * The roster comes from the server's socket only (the login's own `initUserData`, then
//!   `updateGuild`), never the host SWF's `pext`; a new login, a logout, a lost connection and a
//!   closed socket clear it.
//! * `GET /guild` serves it to the full token, never the agent's; `/events` sends a `guild`
//!   frame at the start and on each change, on the user's streams only.
//! * `send.chat` and `send.whisper` escape and split the text; the agent calls them only with
//!   `allowSendChat`; a long line's packets are spaced on the bot's clock.

use parking_lot::Mutex;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Lines};
use std::sync::Arc;
use std::time::Duration;
use turu_bot::control_api::Tokens;
use turu_bot::events::BotEvent;
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A logged-in game, in room 42 at first, that keeps the packets sent to the server.
struct Game {
    sent: Mutex<Vec<String>>,
    room: std::sync::atomic::AtomicU32,
    /// Paused once the room is asked for.
    pauses: Mutex<Option<Arc<turu_bot::control::ScriptControl>>>,
    player_packets: bool,
}

impl Default for Game {
    fn default() -> Self {
        Self {
            sent: Mutex::default(),
            room: 42.into(),
            pauses: Mutex::default(),
            player_packets: true,
        }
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
            ("isLoggedIn", _) => "true".into(),
            ("getGameObject", "world.curRoom") => {
                if let Some(control) = self.pauses.lock().take() {
                    control.set_paused(true);
                }
                self.room
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .to_string()
            }
            ("callGameFunction", "sfc.sendString") => {
                self.sent.lock().push(arg(1));
                "null".into()
            }
            _ => "null".into(),
        })
    }

    fn player_packets(&self) -> bool {
        self.player_packets
    }
}

struct Turu {
    bot: Arc<Bot>,
    game: Arc<Game>,
    base: String,
}

fn start() -> Turu {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-guild-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    let game = Arc::new(Game::default());
    bot.set_host(Some(game.clone()));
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

fn agent_config(bot: &Bot, config: &Value) {
    std::fs::write(bot.paths.agent_config_file(), config.to_string()).unwrap();
}

/// What the server's socket would bring.
fn said(bot: &Arc<Bot>, packet: &str) {
    said_on(bot, 3, packet);
}

fn said_on(bot: &Arc<Bot>, socket: u64, packet: &str) {
    let mut bytes = packet.as_bytes().to_vec();
    bytes.push(0);
    bot.on_socket(socket, Direction::Received, &bytes);
}

fn update_guild(guild: &Value) -> String {
    json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "updateGuild", "guild": guild}}}).to_string()
}

fn dawnwatch() -> String {
    update_guild(&json!({
        "Name": "Dawnwatch",
        "ul": [
            {"userName": "Moonfarer", "Rank": 3, "Server": "Yorumi"},
            {"userName": "Lumenward", "Rank": 1, "Server": "Offline"},
        ]
    }))
}

fn request(
    base: &str,
    token: &str,
    method: &str,
    route: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let client = crate::common::http();
    let request = match method {
        "GET" => client.get(format!("{base}{route}")),
        _ => client.post(format!("{base}{route}")),
    };
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(body.to_string()),
        None => request,
    };
    let response = request.bearer_auth(token).send().unwrap();
    let code = response.status().as_u16();
    (
        code,
        serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
    )
}

fn call(turu: &Turu, token: &str, method: &str, args: Value) -> (u16, Value) {
    request(
        &turu.base,
        token,
        "POST",
        "/call",
        Some(json!({ "method": method, "args": args })),
    )
}

type Stream = Lines<BufReader<reqwest::blocking::Response>>;

fn open(base: &str, token: &str) -> Stream {
    let response = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .get(format!("{base}/events"))
        .bearer_auth(token)
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    BufReader::new(response).lines()
}

/// The next frame of the kinds asked for, or `None` once the stream ends (or times out).
fn next_of(lines: &mut Stream, kinds: &[&str]) -> Option<(String, Value)> {
    loop {
        let line = lines.next()?.ok()?;
        let Some(event) = line.strip_prefix("event: ") else {
            continue;
        };
        let data = lines.next()?.ok()?;
        let data: Value = serde_json::from_str(data.strip_prefix("data: ")?).ok()?;
        if kinds.contains(&event) {
            return Some((event.to_owned(), data));
        }
    }
}

const LOGIN: &str = "%xt%loginResponse%-1%true%1%Questwalker%";

/// A way a session ends or begins, by name.
type SessionEnd<'a> = (&'a str, Box<dyn Fn() + 'a>);

const MAP_YULGAR: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","strMapName":"yulgar","strMapFileName":"yulgar.swf"}}}"#;

#[test]
fn the_roster_comes_from_the_socket_and_ends_with_the_session() {
    let turu = start();
    let bot = &turu.bot;
    let (code, reply) = request(&turu.base, FULL, "GET", "/guild", None);
    assert_eq!(code, 200, "{reply}");
    assert_eq!(
        reply,
        json!({"available": true, "received": false, "guild": null, "members": []})
    );
    // A `pext` (what a script's client packet reaches) is never the roster, whether the host
    // reports the player's packets or the pext is all it has.
    let pext = json!({"params": {"type": "json", "dataObj":
        {"cmd": "updateGuild", "guild": {"Name": "Fakes", "ul": [{"userName": "Faker", "Rank": 3}]}}}});
    for player_packets in [true, false] {
        let other = Bot::new();
        other.set_host(Some(Arc::new(Game {
            player_packets,
            ..Game::default()
        })));
        other.on_flash_call("pext", vec![json!(pext.to_string())]);
        assert!(!other.guild.roster().received, "{player_packets}");
    }
    bot.on_flash_call("pext", vec![json!(pext.to_string())]);
    assert!(!bot.guild.roster().received);

    said(bot, &dawnwatch());
    let (_, reply) = request(&turu.base, FULL, "GET", "/guild", None);
    assert_eq!(reply["received"], true);
    assert_eq!(reply["guild"], "Dawnwatch");
    assert_eq!(
        reply["members"],
        json!([
            {"name": "Moonfarer", "rank": 3, "server": "Yorumi"},
            {"name": "Lumenward", "rank": 1, "server": "Offline"},
        ])
    );
    let typed: turu_api_types::GuildRoster = serde_json::from_value(reply).unwrap();
    assert_eq!(typed.members.len(), 2);

    // Each way a session ends or begins clears it.
    let ends: [SessionEnd; 5] = [
        (
            "login",
            Box::new(|| said(bot, "%xt%loginResponse%-1%true%1%Questwalker%")),
        ),
        (
            "closed socket",
            Box::new(|| {
                said(bot, "%xt%loginResponse%-1%true%1%Questwalker%");
                said(bot, &dawnwatch());
                bot.on_socket_closed(3);
            }),
        ),
        ("logout", Box::new(|| bot.events.emit(BotEvent::Logout))),
        (
            // Logout or Change Server in the game: then its socket's close resumes nothing.
            "in-game exit",
            Box::new(|| {
                bot.on_socket(3, Direction::Sent, b"%xt%zm%eLO%1%\0");
                bot.on_socket_closed(3);
                said_on(bot, 7, &dawnwatch());
            }),
        ),
        (
            "lost connection",
            Box::new(|| bot.events.emit(BotEvent::ConnectionLost)),
        ),
    ];
    for (what, end) in ends {
        said(bot, LOGIN);
        said(bot, &dawnwatch());
        assert!(bot.guild.roster().received, "{what}");
        end();
        assert_eq!(
            bot.guild.roster(),
            turu_bot::guild::Roster::default(),
            "{what} keeps the roster"
        );
    }

    // A relogin's new socket: the old one's close, reported late, keeps the new roster.
    said_on(bot, 3, LOGIN);
    said_on(bot, 4, LOGIN);
    said_on(bot, 3, &dawnwatch());
    assert!(!bot.guild.roster().received, "the old socket's late roster");
    said_on(bot, 4, &dawnwatch());
    bot.on_socket_closed(3);
    assert!(bot.guild.roster().received, "another socket's close");
    bot.on_socket_closed(4);
    assert!(!bot.guild.roster().received, "the session's own socket");
    // The client carries the session on over a new socket, with no new login.
    said_on(bot, 4, &dawnwatch());
    assert!(!bot.guild.roster().received, "the closed socket's");
    said_on(bot, 6, &dawnwatch());
    assert!(
        bot.guild.roster().received,
        "a reconnect's socket resumes the session"
    );
    bot.on_socket_closed(6);
    assert!(!bot.guild.roster().received, "the resumed session's socket");

    // A failed login starts no session: its socket's roster isn't taken.
    said_on(bot, 5, "%xt%loginResponse%-1%false%-1%%Invalid login%");
    said_on(bot, 5, &dawnwatch());
    assert!(!bot.guild.roster().received, "a failed login's socket");

    // A packet after the session ended isn't taken; leaving the guild is: received, no guild.
    said_on(bot, 4, &dawnwatch());
    assert!(
        !bot.guild.roster().received,
        "a late packet after the session's end"
    );
    said(bot, LOGIN);
    said(bot, &update_guild(&Value::Null));
    let (_, reply) = request(&turu.base, FULL, "GET", "/guild", None);
    assert_eq!(
        (&reply["received"], &reply["guild"]),
        (&json!(true), &Value::Null)
    );
}

/// The server's `initUserData` for user `uid`, its record holding `guild` (when not null).
fn init_user_data(uid: i64, guild: Value) -> String {
    let mut data = json!({"strUsername": "Questwalker", "intLevel": 100});
    if !guild.is_null() {
        data["guild"] = guild;
    }
    json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "initUserData", "uid": uid,
        "strFrame": "Enter", "strPad": "Spawn", "data": data}}})
    .to_string()
}

#[test]
fn the_logins_own_record_fills_the_roster_before_any_update_guild() {
    let turu = start();
    let bot = &turu.bot;
    let roster = json!({"Name": "Dawnwatch", "ul": [
        {"userName": "Moonfarer", "Rank": 3, "Server": "Yorumi"},
        {"userName": "Lumenward", "Rank": 2, "Server": "Offline"},
    ]});
    // Before any login, whose record is whose isn't known.
    said(bot, &init_user_data(18290, roster.clone()));
    assert!(!bot.guild.roster().received, "no login seen");

    said(bot, "%xt%loginResponse%-1%true%18290%Questwalker%Welcome!%");
    // Another player in the room: their guild's name only, and never a roster.
    said(
        bot,
        &init_user_data(12190, json!({"Name": "Lord Of Order"})),
    );
    said(bot, &init_user_data(12191, roster.clone()));
    // The same id on another socket (an old session's) isn't this one's.
    said_on(bot, 9, &init_user_data(18290, roster.clone()));
    assert!(!bot.guild.roster().received);

    // A script's client packet reaches the client as a `pext`, never the roster.
    let pext = json!({"params": {"type": "json", "dataObj": serde_json::from_str::<Value>(
        &init_user_data(18290, roster.clone())).unwrap()["b"]["o"]}});
    bot.on_flash_call("pext", vec![json!(pext.to_string())]);
    assert!(!bot.guild.roster().received, "a pext");

    // The room's records together (`initUserDatas`), the own one among them.
    let many = json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "initUserDatas", "a": [
        {"uid": 12190, "data": {"strUsername": "Astra", "guild": {"Name": "Lord Of Order"}}},
        {"uid": 18290, "data": {"strUsername": "Questwalker", "guild": roster.clone()}},
    ]}}});
    said(bot, &many.to_string());
    let (_, reply) = request(&turu.base, FULL, "GET", "/guild", None);
    assert_eq!(reply["received"], true, "{reply}");
    assert_eq!(reply["guild"], "Dawnwatch");
    assert_eq!(
        reply["members"],
        json!([
            {"name": "Moonfarer", "rank": 3, "server": "Yorumi"},
            {"name": "Lumenward", "rank": 2, "server": "Offline"},
        ])
    );
    // A later `updateGuild` replaces it whole.
    said(
        bot,
        &update_guild(&json!({"Name": "Dawnwatch", "ul": [{"userName": "Astra", "Rank": 1}]})),
    );
    assert_eq!(bot.guild.roster().guild.unwrap().members[0].name, "Astra");

    // A relogin clears it, and only the new session's id fills it again; the record of a
    // character in no guild says so.
    said(bot, "%xt%loginResponse%-1%true%18291%Questwalker%Welcome!%");
    said(bot, &init_user_data(18290, roster));
    assert!(!bot.guild.roster().received, "the last session's id");
    said(bot, &init_user_data(18291, Value::Null));
    let (_, reply) = request(&turu.base, FULL, "GET", "/guild", None);
    assert_eq!(
        (&reply["received"], &reply["guild"]),
        (&json!(true), &Value::Null)
    );
}

#[test]
fn the_agent_never_reads_the_roster() {
    let turu = start();
    agent_config(&turu.bot, &json!({"allowChat": true}));
    said(&turu.bot, &dawnwatch());
    let (code, reply) = request(&turu.base, AGENT, "GET", "/guild", None);
    assert_eq!(
        (code, &reply["code"]),
        (403, &json!("not_allowed")),
        "{reply}"
    );
    // Its stream carries no guild frame: the next news after the start is the map.
    let mut stream = open(&turu.base, AGENT);
    next_of(&mut stream, &["script"]).unwrap();
    said(
        &turu.bot,
        &update_guild(&json!({"Name": "Other", "ul": []})),
    );
    said(&turu.bot, MAP_YULGAR);
    let (event, _) = next_of(&mut stream, &["guild", "map"]).unwrap();
    assert_eq!(event, "map");
}

#[test]
fn the_users_stream_says_when_the_roster_becomes_available() {
    let turu = start();
    turu.bot.set_host(None);
    let mut stream = open(&turu.base, FULL);
    let (_, first) = next_of(&mut stream, &["guild"]).unwrap();
    assert_eq!(first["available"], false);
    turu.bot.set_host(Some(turu.game.clone()));
    let (_, attached) = next_of(&mut stream, &["guild"]).unwrap();
    assert_eq!(
        (&attached["available"], &attached["received"]),
        (&json!(true), &json!(false))
    );
}

#[test]
fn the_users_stream_sends_the_roster_at_the_start_and_on_each_change() {
    let turu = start();
    let mut stream = open(&turu.base, FULL);
    let (_, first) = next_of(&mut stream, &["guild"]).unwrap();
    assert_eq!(first["received"], false);
    said(&turu.bot, &dawnwatch());
    let (_, update) = next_of(&mut stream, &["guild"]).unwrap();
    assert_eq!(update["members"][0]["name"], "Moonfarer");
    // The same roster again is no change; a logout is.
    said(&turu.bot, &dawnwatch());
    turu.bot.events.emit(BotEvent::Logout);
    let (_, cleared) = next_of(&mut stream, &["guild"]).unwrap();
    assert_eq!(
        (&cleared["received"], &cleared["members"]),
        (&json!(false), &json!([]))
    );
}

#[test]
fn chat_and_whispers_are_escaped_and_the_agent_needs_allow_send_chat() {
    let turu = start();
    let (code, reply) = call(&turu, FULL, "send.chat", json!(["zone", "100% <3 & ok"]));
    assert_eq!(code, 200, "{reply}");
    let (code, reply) = call(&turu, FULL, "send.chat", json!(["guild", "hi all"]));
    assert_eq!(code, 200, "{reply}");
    let (code, reply) = call(
        &turu,
        FULL,
        "send.whisper",
        json!([" Moonfarer ", "on my way"]),
    );
    assert_eq!(code, 200, "{reply}");
    assert_eq!(
        *turu.game.sent.lock(),
        [
            "%xt%zm%message%42%100#037: #060:3 #038: ok%zone%",
            "%xt%zm%message%42%hi all%guild%",
            "%xt%zm%whisper%1%on my way%Moonfarer%",
        ]
    );
    turu.game.sent.lock().clear();

    // Refused before anything is sent: a bad channel, a name that can't be one field, no text.
    for (method, args) in [
        ("send.chat", json!(["world", "hi"])),
        ("send.chat", json!(["zone", " \n "])),
        ("send.whisper", json!(["Moon%farer", "hi"])),
        ("send.whisper", json!(["Moon\u{0}farer", "hi"])),
        ("send.whisper", json!(["", "hi"])),
    ] {
        let (code, reply) = call(&turu, FULL, method, args.clone());
        assert_ne!(code, 200, "{method} {args}: {reply}");
    }
    assert!(turu.game.sent.lock().is_empty());

    // The agent: refused until allowSendChat, apart from allowChat (a read).
    agent_config(
        &turu.bot,
        &json!({"allowChat": true, "actionsPerMinute": 1000}),
    );
    for method in ["send.chat", "send.tryChat", "send.whisper"] {
        let args = if method == "send.whisper" {
            json!(["Moonfarer", "hi"])
        } else {
            json!(["zone", "hi"])
        };
        let (code, reply) = call(&turu, AGENT, method, args);
        assert_eq!(
            (code, reply["code"].as_str()),
            (403, Some("not_allowed")),
            "{method}"
        );
        assert!(reply["error"].as_str().unwrap().contains("allowSendChat"));
    }
    agent_config(
        &turu.bot,
        &json!({"allowSendChat": true, "actionsPerMinute": 1000}),
    );
    let (code, reply) = call(&turu, AGENT, "send.chat", json!(["party", "ready"]));
    assert_eq!(code, 200, "{reply}");
    assert_eq!(*turu.game.sent.lock(), ["%xt%zm%message%42%ready%party%"]);
}

#[test]
fn a_long_lines_packets_are_spaced_on_the_bots_clock() {
    crate::common::data_dir();
    let game = Arc::new(Game::default());
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    bot.control.set_virtual();
    let _participant = bot.control.participate();
    let started = bot.control.now();
    let real = std::time::Instant::now();
    let text = "word ".repeat(100);
    turu_bot::api::send::chat(&bot, turu_bot::api::send::Channel::Zone, &text).unwrap();
    let sent = game.sent.lock().clone();
    assert_eq!(sent.len(), 4);
    assert!(
        sent.iter()
            .all(|p| p.starts_with("%xt%zm%message%42%") && p.ends_with("-%zone%"))
    );
    // Three gaps, on the virtual clock: no real second went by.
    // (The game calls take a few virtual milliseconds of their own.)
    let took = bot.control.now().since(started);
    let gaps = turu_bot::chat_pace::GAP * 3;
    assert!(
        took >= gaps && took < gaps + Duration::from_millis(100),
        "{took:?}"
    );
    assert!(real.elapsed() < Duration::from_secs(1));
}

/// A bot whose clock is virtual, the test's thread on it.
fn paced() -> (Arc<Bot>, Arc<Game>, turu_bot::control::Participant) {
    crate::common::data_dir();
    let game = Arc::new(Game::default());
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    bot.control.set_virtual();
    let participant = bot.control.participate();
    (bot, game, participant)
}

#[test]
fn everything_said_shares_one_pace() {
    use turu_bot::api::send::{self, Channel};
    let (bot, game, _participant) = paced();
    let started = bot.control.now();
    let took = || bot.control.now().since(started);
    let near = |ms: u64| {
        let (took, want) = (took(), Duration::from_millis(ms));
        assert!(
            took >= want && took < want + Duration::from_millis(100),
            "{took:?}, not {want:?}"
        );
    };
    send::chat(&bot, Channel::Zone, "one").unwrap();
    near(0);
    send::whisper(&bot, "Moonfarer", "two").unwrap();
    near(900);
    let typed = turu_bot::chat::saying(Some("party"), None, "three").unwrap();
    send::by_hand(&bot, &typed).unwrap();
    near(1800);
    // The fourth of the window, then the fifth waits it out.
    send::chat(&bot, Channel::Guild, "four").unwrap();
    near(2700);
    send::chat(&bot, Channel::Zone, "five").unwrap();
    near(10_500);
    assert_eq!(game.sent.lock().len(), 5);
}

#[test]
fn try_chat_says_a_line_now_or_not_at_all() {
    use turu_bot::api::send::{self, Channel};
    let (bot, game, _participant) = paced();
    let started = bot.control.now();
    assert!(send::try_chat(&bot, Channel::Zone, "taunt 1").unwrap());
    assert!(!send::try_chat(&bot, Channel::Zone, "taunt 2").unwrap());
    let took = bot.control.now().since(started);
    assert!(took < Duration::from_millis(100), "{took:?}");
    assert_eq!(*game.sent.lock(), ["%xt%zm%message%42%taunt 1%zone%"]);
    bot.control.sleep(turu_bot::chat_pace::GAP).unwrap();
    assert!(send::try_chat(&bot, Channel::Zone, "taunt 3").unwrap());
    // More than one packet's text is an error, whether or not there's a slot.
    assert!(send::try_chat(&bot, Channel::Zone, &"a".repeat(151)).is_err());
    assert_eq!(game.sent.lock().len(), 2);
}

/// Paused while its line is on its way, a script still sends it: others wait for that.
#[test]
fn a_script_paused_as_it_speaks_keeps_nobody_back() {
    use turu_bot::api::send::{self, Channel};
    crate::common::data_dir();
    let game = Arc::new(Game::default());
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    *game.pauses.lock() = Some(bot.control.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let script = bot.clone();
    std::thread::spawn(move || {
        turu_bot::control::mark_script_thread(true);
        let said = send::try_chat(&script, Channel::Zone, "taunt");
        tx.send((said, turu_bot::control::is_script_thread()))
    });
    let (said, still_script) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the line goes out");
    assert!(said.unwrap() && still_script && bot.control.is_paused());
    let typed = turu_bot::chat::saying(Some("zone"), None, "hi").unwrap();
    send::by_hand(&bot, &typed).unwrap();
    assert_eq!(game.sent.lock().len(), 2);
}

/// A line that waited through a map change says the room it's sent in.
#[test]
fn a_line_that_waited_goes_to_the_room_of_then() {
    use turu_bot::api::send::{self, Channel};
    let (bot, game, _participant) = paced();
    send::chat(&bot, Channel::Zone, "one").unwrap();
    let joining = {
        let (bot, game) = (bot.clone(), game.clone());
        let place = bot.control.participate_for_new_thread();
        std::thread::spawn(move || {
            let _place = place.enter();
            bot.control.sleep(Duration::from_millis(300)).unwrap();
            game.room.store(43, std::sync::atomic::Ordering::Relaxed);
        })
    };
    send::chat(&bot, Channel::Zone, "two").unwrap();
    joining.join().unwrap();
    assert_eq!(
        *game.sent.lock(),
        ["%xt%zm%message%42%one%zone%", "%xt%zm%message%43%two%zone%"]
    );
}

/// A run's result, waiting up to 20 s for its end.
fn result(turu: &Turu, token: &str, id: u64) -> (u16, Value) {
    let start = std::time::Instant::now();
    loop {
        let reply = request(
            &turu.base,
            token,
            "GET",
            &format!("/runs/result?id={id}&wait=5"),
            None,
        );
        if reply.0 != 200 || reply.1["done"] == true {
            return reply;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{reply:?}");
    }
}

fn snippet(turu: &Turu, source: &str) -> u64 {
    let (code, reply) = request(
        &turu.base,
        FULL,
        "POST",
        "/snippet",
        Some(json!({ "source": source })),
    );
    assert_eq!(code, 200, "{reply}");
    reply["run"]["id"].as_u64().unwrap()
}

#[test]
fn scripts_read_chat_and_the_roster_and_say_things() {
    let turu = start();
    said(&turu.bot, LOGIN);
    said(&turu.bot, &dawnwatch());
    said(&turu.bot, "%xt%chatm%-1%zone~go%Moonfarer%");
    let id = snippet(
        &turu,
        r#"
        const read = bot.chat.since(0);
        bot.send.chat("zone", "ready 100%");
        bot.send.whisper("Moonfarer", "<3");
        const late = bot.send.tryChat("zone", "too soon");
        [late, read.lines.length, read.lines[0].text, read.cursor === bot.chat.end(),
         bot.guild.roster.guild, bot.guild.isMember(" moonFARER "), bot.guild.rankOf("Astra"),
         bot.guild.members.length]
        "#,
    );
    let (code, reply) = result(&turu, FULL, id);
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["outcome"], "finished", "{reply}");
    assert_eq!(
        reply["value"],
        json!([false, 1, "go", true, "Dawnwatch", true, null, 2])
    );
    assert_eq!(
        *turu.game.sent.lock(),
        [
            "%xt%zm%message%42%ready 100#037:%zone%",
            "%xt%zm%whisper%1%#060:3%Moonfarer%",
        ]
    );
}

#[test]
fn the_user_reads_its_runs_results_and_the_agent_doesnt() {
    let turu = start();
    let id = snippet(&turu, "throw new Error('lost Moonfarer')");
    let (code, reply) = result(&turu, FULL, id);
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["outcome"], "failed");
    assert!(reply["error"].as_str().unwrap().contains("lost Moonfarer"));
    let (code, reply) = result(&turu, AGENT, id);
    assert_eq!(
        (code, &reply["code"]),
        (404, &json!("no_result")),
        "{reply}"
    );
}

#[test]
fn stop_ends_a_long_line_between_its_packets() {
    let turu = start();
    let id = snippet(&turu, r#"bot.send.chat("zone", "word ".repeat(100))"#);
    let start = std::time::Instant::now();
    while turu.game.sent.lock().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    let (code, reply) = request(&turu.base, FULL, "POST", "/stop?wait=5", None);
    assert_eq!(code, 200, "{reply}");
    let (_, reply) = result(&turu, FULL, id);
    assert_eq!(reply["outcome"], "stopped", "{reply}");
    let sent = turu.game.sent.lock().len();
    assert!((1..4).contains(&sent), "{sent} of 4 packets went out");
}
