//! The journal (`turu_bot::journal`) and `/events`' cursors over it (docs/AQW_MCP_PROPOSAL.md,
//! M1a): level-ups and other news reach `/events`, a cursor replays what happened before the
//! stream opened, a reader too far behind is told so, and reads answer while a script is paused.

use parking_lot::Mutex;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Lines};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::journal::{KEPT, RunEnd, RunKind};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn start() -> (Arc<Bot>, String) {
    crate::common::data_dir();
    let bot = Bot::new();
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), TOKEN).unwrap();
    (bot, format!("http://{addr}"))
}

fn pext_json(bot: &Arc<Bot>, data: Value) {
    let packet = json!({ "params": { "type": "json", "dataObj": data } });
    bot.on_flash_call("pext", vec![Value::String(packet.to_string())]);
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

type Stream = Lines<BufReader<reqwest::blocking::Response>>;

fn open(base: &str, query: &str) -> Stream {
    let response = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .get(format!("{base}/events?{query}"))
        .bearer_auth(TOKEN)
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    BufReader::new(response).lines()
}

fn next_frame(lines: &mut Stream) -> (String, Value) {
    loop {
        let line = lines.next().unwrap().unwrap();
        // Comments (the ping) and blank separators.
        let Some(event) = line.strip_prefix("event: ") else {
            continue;
        };
        let data = lines.next().unwrap().unwrap();
        let data = serde_json::from_str(data.strip_prefix("data: ").unwrap()).unwrap();
        return (event.to_owned(), data);
    }
}

/// The next frame other than `script` and `log`.
fn next_news(lines: &mut Stream) -> (String, Value) {
    loop {
        let (event, data) = next_frame(lines);
        if event != "script" && event != "log" && event != "guild" {
            return (event, data);
        }
    }
}

#[test]
fn a_level_up_packet_reaches_the_journal_and_events() {
    let (bot, base) = start();
    let mut stream = open(&base, "logs=");
    assert_eq!(next_frame(&mut stream).0, "script");
    pext_json(
        &bot,
        json!({ "cmd": "levelUp", "xp": 455, "intExpToLevel": 15150, "intLevel": 17 }),
    );
    let (event, data) = next_news(&mut stream);
    assert_eq!(event, "level");
    assert_eq!(
        (&data["level"], &data["expToLevel"]),
        (&json!(17), &json!(15150))
    );
    assert!(data["seq"].is_u64() && data["at"].is_u64());
}

/// Butler's level fake shows the client as level 100 with a `levelUp` of its own, without `xp`:
/// that's not a level-up.
#[test]
fn butlers_level_fake_isnt_a_level_up() {
    crate::common::data_dir();
    let bot = Bot::new();
    let fake: Value = serde_json::from_str(turu_bot::butler::quest_bypass::LEVEL_PACKET).unwrap();
    pext_json(&bot, fake["b"]["o"].clone());
    assert!(
        bot.journal
            .since(0)
            .entries
            .iter()
            .all(|e| e.kind != "level")
    );
}

#[test]
fn since_news_replays_what_happened_before_the_stream() {
    let (bot, base) = start();
    let cursor = bot.journal.next();
    pext_json(
        &bot,
        json!({ "cmd": "moveToArea", "strMapName": "battleon" }),
    );
    let run = turu_bot::runs::Run {
        id: 9,
        kind: RunKind::Script,
        holder: turu_bot::runs::Holder::User,
        what: Some("Quick.ts".into()),
        path: None,
        started: turu_bot::control::ClockTime::default(),
        resumed: false,
    };
    bot.journal.run_ended(&run, &RunEnd::Failed("boom".into()));
    // Opened afterwards, from the cursor taken before: both arrive, in order.
    let mut stream = open(&base, &format!("logs=&since_news={cursor}"));
    let (event, data) = next_news(&mut stream);
    assert_eq!((event.as_str(), &data["map"]), ("map", &json!("battleon")));
    let (event, data) = next_news(&mut stream);
    assert_eq!(event, "run");
    assert_eq!(
        (&data["outcome"], &data["error"]),
        (&json!("failed"), &json!("boom"))
    );
    assert_eq!(data["seq"], cursor + 1);
}

#[test]
fn a_reader_too_far_behind_gets_a_gap_frame() {
    let (bot, base) = start();
    for _ in 0..KEPT + 5 {
        bot.journal.record("death", json!({}));
    }
    let mut stream = open(&base, "logs=&since_news=0");
    let (event, data) = next_news(&mut stream);
    assert_eq!(event, "gap");
    assert_eq!(
        (&data["what"], &data["from"], &data["resumeAt"]),
        (&json!("news"), &json!(0), &json!(5))
    );
    let (event, data) = next_news(&mut stream);
    assert_eq!((event.as_str(), &data["seq"]), ("death", &json!(5)));
}

#[test]
fn since_log_replays_the_script_log_and_needs_one_log() {
    let (bot, base) = start();
    let from = bot.logs.script.since(u64::MAX).1;
    bot.logs.script.push("written before the stream");
    let mut stream = open(&base, &format!("logs=script&since_log={from}"));
    let (event, data) = loop {
        let frame = next_frame(&mut stream);
        if frame.0 != "script" {
            break frame;
        }
    };
    assert_eq!(
        (event.as_str(), &data["text"]),
        ("log", &json!("written before the stream"))
    );

    let refused = crate::common::http()
        .get(format!("{base}/events?logs=script,debug&since_log=0"))
        .bearer_auth(TOKEN)
        .send()
        .unwrap();
    assert_eq!(refused.status().as_u16(), 400);
    let bad = crate::common::http()
        .get(format!("{base}/events?since_news=soon"))
        .bearer_auth(TOKEN)
        .send()
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);
}

#[test]
fn status_answers_the_cursor() {
    let (bot, _base) = start();
    bot.journal.record("death", json!({}));
    let (code, status) = turu_bot::control_api::local(&bot, false, "/status", &[]);
    assert_eq!(code, 200);
    assert_eq!(status["cursor"]["news"], bot.journal.next());
    assert_eq!(status["cursor"]["log"], bot.logs.script.since(u64::MAX).1);
}

/// A logged-in player in a map, enough for `/status`.
#[derive(Default)]
struct Game {
    values: Mutex<HashMap<String, String>>,
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let path = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        Ok(match name {
            "isLoggedIn" => "true".into(),
            "isNull" => (!self.values.lock().contains_key(&path)).to_string(),
            "getGameObject" | "getGameObjectS" => self
                .values
                .lock()
                .get(&path)
                .cloned()
                .unwrap_or_else(|| "null".into()),
            _ => "null".into(),
        })
    }
}

fn write_script(name: &str, body: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("turu-test-journal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join(name);
    std::fs::write(
        &script,
        format!(
            "import {{ bot }} from \"turu\";\nexport default function main(): void {{ {body} }}\n"
        ),
    )
    .unwrap();
    script
}

fn http(method: &str, url: &str) -> (u16, Value) {
    let client = crate::common::http();
    let request = if method == "GET" {
        client.get(url)
    } else {
        client.post(url)
    };
    let response = request.bearer_auth(TOKEN).send().unwrap();
    let code = response.status().as_u16();
    (
        code,
        serde_json::from_str(&response.text().unwrap()).unwrap(),
    )
}

fn runs(bot: &Bot, from: u64) -> Vec<Value> {
    bot.journal
        .since(from)
        .entries
        .into_iter()
        .filter(|e| e.kind == "run")
        .map(|e| e.data)
        .collect()
}

/// A paused script waits in `ScriptControl::check` on its own thread; the control API's handlers
/// run on threads of their own and never wait there.
#[test]
fn reads_answer_while_a_script_is_paused() {
    let (bot, base) = start();
    let game = Arc::new(Game::default());
    for (path, value) in [
        ("world", "{}"),
        ("world.myAvatar", "{}"),
        ("world.strMapName", "\"battleon\""),
        ("world.strFrame", "\"Enter\""),
        ("world.myAvatar.dataLeaf.intLevel", "17"),
    ] {
        game.values.lock().insert(path.into(), value.into());
    }
    bot.set_host(Some(game));
    bot.state.lock().game_loaded = true;
    let script = write_script("paused.ts", "bot.log(\"in main\"); for (;;) bot.sleep(20);");
    bot.scripts.load(&script);
    let cursor = bot.journal.next();
    turu_bot::script::start_silent(&bot).unwrap();
    // In `main` and calling the bot, so the pause parks it in `check`.
    wait_for("main runs", || bot.logs.script.text().contains("in main"));
    turu_bot::script::set_paused(&bot, true);
    std::thread::sleep(Duration::from_millis(200));
    assert!(bot.scripts.is_running());

    let asked = Instant::now();
    let (code, status) = http("GET", &format!("{base}/status"));
    assert_eq!(code, 200);
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "a read waited on the pause"
    );
    assert_eq!(
        (&status["map"], &status["level"]),
        (&json!("battleon"), &json!(17))
    );
    assert_eq!(status["script"]["status"], "[Paused]");

    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());
    let runs = runs(&bot, cursor);
    assert_eq!(runs.len(), 2);
    assert_eq!(
        (&runs[0]["state"], &runs[0]["kind"], &runs[0]["what"]),
        (&json!("started"), &json!("script"), &json!("paused.ts"))
    );
    assert_eq!(
        (&runs[1]["state"], &runs[1]["outcome"]),
        (&json!("ended"), &json!("stopped"))
    );
}

/// The cursor `/script/start` answers is read before the start: a script that fails at once is
/// still seen, start and end, through `/events` opened afterwards.
#[test]
fn a_run_starts_cursor_catches_a_script_that_ends_at_once() {
    let (bot, base) = start();
    let script = write_script("fails.ts", "throw new Error(\"boom\\nsecond line\");");
    let (code, started) = http(
        "POST",
        &format!("{base}/script/start?path={}", script.display()),
    );
    assert_eq!(code, 200, "{started}");
    wait_for("the script ended", || !bot.scripts.is_running());
    let cursor = &started["cursor"];
    let mut stream = open(
        &base,
        &format!(
            "logs=script&since_log={}&since_news={}",
            cursor["log"], cursor["news"]
        ),
    );
    // The log from the cursor: the start's own line comes first.
    let (event, data) = loop {
        let frame = next_frame(&mut stream);
        if frame.0 != "script" {
            break frame;
        }
    };
    assert_eq!(event, "log");
    assert_eq!(data["line"], cursor["log"]);
    assert_eq!(data["text"], "Started script fails.ts");
    let (event, data) = next_news(&mut stream);
    assert_eq!((event.as_str(), &data["state"]), ("run", &json!("started")));
    let (event, data) = next_news(&mut stream);
    assert_eq!(event, "run");
    assert_eq!(
        (&data["state"], &data["outcome"], &data["error"]),
        (&json!("ended"), &json!("failed"), &json!("boom"))
    );
}

#[test]
fn a_finished_script_ends_finished() {
    crate::common::data_dir();
    let bot = Bot::new();
    bot.scripts
        .load(&write_script("done.ts", "bot.log(\"done\");"));
    let cursor = bot.journal.next();
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script ended", || !bot.scripts.is_running());
    let runs = runs(&bot, cursor);
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1]["outcome"], "finished");
}

#[test]
fn snippets_are_runs_and_a_refused_one_isnt() {
    crate::common::data_dir();
    let bot = Bot::new();
    let cursor = bot.journal.next();
    assert_eq!(
        turu_bot::script::run_snippet(&bot, "1 + 1", |_| {}).unwrap(),
        "2"
    );
    assert!(turu_bot::script::run_snippet(&bot, "throw new Error(\"no\")", |_| {}).is_err());
    let runs_now = runs(&bot, cursor);
    assert_eq!(runs_now.len(), 4);
    assert_eq!(
        (&runs_now[0]["kind"], &runs_now[0]["what"]),
        (&json!("snippet"), &Value::Null)
    );
    assert_eq!(runs_now[1]["outcome"], "finished");
    assert_eq!(runs_now[3]["outcome"], "failed");

    // Refused while a script runs: no run.
    bot.scripts
        .load(&write_script("busy.ts", "for (;;) bot.sleep(20);"));
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script runs", || {
        bot.scripts.status() == turu_bot::script::ScriptStatus::Running
    });
    let before = bot.journal.next();
    assert!(turu_bot::script::run_snippet(&bot, "1", |_| {}).is_err());
    assert!(runs(&bot, before).is_empty());
    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());
}

/// Auto's end is recorded before it says it stopped: whoever sees it stopped finds the end.
#[test]
fn auto_records_its_end_before_it_stops() {
    crate::common::data_dir();
    let bot = Bot::new();
    let cursor = bot.journal.next();
    // No game: the first bot call fails.
    assert!(turu_bot::auto::start(
        &bot,
        turu_bot::auto::AutoMode::Attack,
        None,
        "Base".into(),
        Vec::new()
    ));
    wait_for("Auto stopped", || !bot.auto.is_running());
    let runs = runs(&bot, cursor);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(
        (&runs[0]["kind"], &runs[0]["what"]),
        (&json!("auto"), &json!("Auto Attack"))
    );
    assert_eq!(runs[1]["outcome"], "failed");
}

#[test]
fn log_gaps_and_line_numbers() {
    let (bot, base) = start();
    let from = bot.logs.script.since(u64::MAX).1;
    // The script log keeps 5000: the first 10 of these are gone before the stream opens.
    for i in 0..5010 {
        bot.logs.script.push(format!("line {i}"));
    }
    let mut stream = open(&base, &format!("logs=script&since_log={from}"));
    let (event, data) = loop {
        let frame = next_frame(&mut stream);
        if frame.0 != "script" {
            break frame;
        }
    };
    assert_eq!(event, "gap");
    assert_eq!(
        (
            &data["what"],
            &data["type"],
            &data["from"],
            &data["resumeAt"]
        ),
        (
            &json!("log"),
            &json!("script"),
            &json!(from),
            &json!(from + 10)
        )
    );
    let (event, data) = next_frame(&mut stream);
    assert_eq!(
        (event.as_str(), &data["line"], &data["text"]),
        ("log", &json!(from + 10), &json!("line 10"))
    );

    // A cursor from before a restart: past the end.
    let end = bot.logs.script.since(u64::MAX).1;
    let mut stream = open(&base, &format!("logs=script&since_log={}", end + 50));
    let (event, data) = loop {
        let frame = next_frame(&mut stream);
        if frame.0 != "script" {
            break frame;
        }
    };
    assert_eq!(event, "gap");
    assert_eq!(data["resumeAt"], end);
}

/// Auto Attack and Hunt loop until stopped: one that ends by itself ("Log in first") failed.
#[test]
fn auto_that_ends_by_itself_failed() {
    let (bot, base) = start();
    /// Connected, not logged in.
    struct LoggedOut;
    impl FlashHost for LoggedOut {
        fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
            if let Some(answer) =
                turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
            {
                return Ok(answer);
            }
            Ok(if name == "isLoggedIn" {
                "false"
            } else {
                "null"
            }
            .into())
        }
    }
    bot.set_host(Some(Arc::new(LoggedOut)));
    let cursor = bot.journal.next();
    assert!(turu_bot::auto::start(
        &bot,
        turu_bot::auto::AutoMode::Hunt,
        None,
        "Base".into(),
        Vec::new()
    ));
    wait_for("Auto stopped", || !bot.auto.is_running());
    let runs = runs(&bot, cursor);
    assert_eq!(
        (&runs[1]["what"], &runs[1]["outcome"], &runs[1]["error"]),
        (
            &json!("Auto Hunt"),
            &json!("failed"),
            &json!("not logged in")
        )
    );
    // `/auto/hunt` refuses before starting when logged out: no run, nor a cursor.
    let (code, body) = http("POST", &format!("{base}/auto/hunt"));
    assert_eq!((code, &body["code"]), (409, &json!("not_logged_in")));
}

/// Scripts get `levelUp` through `bot.events.on`, with the level and what the next needs.
#[test]
fn scripts_receive_level_up() {
    crate::common::data_dir();
    let bot = Bot::new();
    let packets = bot.clone();
    let sender = std::thread::spawn(move || {
        wait_for("the snippet listens", || {
            packets.logs.script.text().contains("listening")
        });
        pext_json(
            &packets,
            json!({ "cmd": "levelUp", "xp": 10, "intExpToLevel": 200, "intLevel": 3 }),
        );
    });
    let got = turu_bot::script::run_snippet(
        &bot,
        r#"let got: any = null;
bot.events.on("levelUp", (d) => { got = d; });
bot.log("listening");
for (let i = 0; i < 300 && got === null; i++) bot.sleep(10);
JSON.stringify(got)"#,
        |_| {},
    )
    .unwrap();
    sender.join().unwrap();
    let got: String = serde_json::from_str(&got).unwrap();
    let got: Value = serde_json::from_str(&got).unwrap();
    assert_eq!(got, json!({ "level": 3, "expToLevel": 200 }));
}
