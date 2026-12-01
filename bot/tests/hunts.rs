//! M3b (docs/AQW_MCP_PROPOSAL.md): snippets as runs, `POST /hunt` and `POST /enhance`, on the
//! world fake. A snippet run's value comes back as JSON and as the Console's text; a hunt past its
//! deadline is stopped, frees the lease, stops its skills and drops, and doesn't back the agent
//! off; the Console's snippets keep what they start; an enhance run holds the lease, then loads
//! the script that was loaded before again and deletes its enhancer.

use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::control_api::Tokens;
use turu_bot::runs::Holder;
use turu_bot::script::snippet::{self, SnippetRun};
use turu_bot::world_fake::WorldFake;

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

struct Turu {
    bot: Arc<Bot>,
    base: String,
}

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A bot on the world fake (`bank_moves`' tape), with its API, a budget that doesn't get in the
/// way and a quiet relogin server.
fn start() -> Turu {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-hunts-{}-{}",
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
    let world = Arc::new(WorldFake::from_tape(&tape).with_shops(HashMap::new()));
    world.attach(&bot);
    bot.set_host(Some(world));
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
        base: format!("http://{addr}"),
    }
}

impl Turu {
    fn request(&self, token: &str, method: &str, route: &str) -> (u16, Value) {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap();
        let url = format!("{}{route}", self.base);
        let request = match method {
            "GET" => client.get(url),
            _ => client.post(url),
        };
        let response = request.bearer_auth(token).send().unwrap();
        let code = response.status().as_u16();
        let text = response.text().unwrap();
        (
            code,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Waits for run `id`'s result through `/runs/result`, as `turu-mcp` does.
    fn result(&self, id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let (code, result) =
                self.request(AGENT, "GET", &format!("/runs/result?id={id}&wait=5"));
            assert_eq!(code, 200, "{result}");
            if result["done"] == true || Instant::now() > deadline {
                // Every field reads back as the type `turu-mcp` reads.
                let typed: turu_api_types::RunResult =
                    serde_json::from_value(result.clone()).unwrap();
                assert_eq!(serde_json::to_value(&typed).unwrap(), result);
                return result;
            }
        }
    }
}

/// A snippet run's result, straight from the engine.
fn run_snippet(bot: &Arc<Bot>, source: &str) -> turu_api_types::RunResult {
    let run = snippet::start(
        bot,
        SnippetRun {
            source: source.into(),
            what: None,
            holder: Holder::Agent,
            deadline: Some(Duration::from_secs(20)),
            after: None,
        },
    )
    .unwrap();
    let result = bot
        .runs
        .result(run.id, Duration::from_secs(20), None)
        .unwrap();
    assert!(result.done, "{result:?}");
    result
}

#[test]
fn a_snippet_runs_value_comes_back_as_json_and_text() {
    let turu = start();
    let bot = &turu.bot;
    let result = run_snippet(bot, "bot.log(\"hi\");\n({ a: 1, b: [true] })");
    assert_eq!(result.outcome, "finished");
    assert_eq!(result.value, Some(json!({ "a": 1, "b": [true] })));
    assert_eq!(result.logs, ["hi"]);
    for (source, display) in [
        ("undefined", "undefined"),
        ("new Error(\"no\")", "Error: no"),
        ("const o: any = {}; o.self = o; o", "[object Object]"),
        ("10n ** 20n", "100000000000000000000n"),
    ] {
        let result = run_snippet(bot, source);
        assert_eq!(
            (result.value, result.display.as_deref()),
            (None, Some(display)),
            "{source}"
        );
    }
    let result = run_snippet(bot, "throw new Error(\"boom\")");
    assert_eq!(
        (result.outcome.as_str(), result.error.as_deref()),
        ("failed", Some("boom"))
    );
    assert!(!bot.scripts.is_snippet_running() && bot.runs.all().is_empty());
}

#[test]
fn an_agents_snippet_cleans_up_and_the_consoles_doesnt() {
    let turu = start();
    let bot = &turu.bot;
    let result = run_snippet(bot, "bot.drops.add(\"Frog Leg\"); bot.drops.start(); 1");
    assert_eq!(result.outcome, "finished");
    assert!(!bot.drops.running(), "the agent's snippet stops its drops");
    // The Console's, as before: what it starts keeps running.
    turu_bot::script::run_snippet(bot, "bot.drops.start(); 1", |_| {}).unwrap();
    assert!(bot.drops.running());
    bot.drops.stop();
}

#[test]
fn a_snippet_is_refused_while_a_script_or_snippet_runs() {
    let turu = start();
    let bot = &turu.bot;
    let long = || SnippetRun {
        source: "while (true) { bot.sleep(100); }".into(),
        what: None,
        holder: Holder::Agent,
        deadline: Some(Duration::from_secs(30)),
        after: None,
    };
    let run = snippet::start(bot, long()).unwrap();
    assert!(snippet::start(bot, long()).is_err());
    turu_bot::runs::stop_agents_extra(bot);
    let result = bot
        .runs
        .result(run.id, Duration::from_secs(10), None)
        .unwrap();
    assert_eq!(result.outcome, "stopped", "the user's Stop ends it");
    assert!(!bot.control.should_exit(), "Stop is reset for the next run");
}

/// A hunt for a monster that isn't there runs to its deadline: stopped as `timedOut`, the lease
/// free again, its skills and drops stopped, and no back-off for the next hunt.
#[test]
fn a_hunt_past_its_deadline_is_stopped_and_frees_the_lease() {
    let turu = start();
    let (code, started) = turu.request(
        AGENT,
        "POST",
        "/hunt?monster=Nobody%20Here&item=Frog%20Leg&quantity=2&timeout=5",
    );
    assert_eq!(code, 200, "{started}");
    assert_eq!(
        (
            &started["run"]["kind"],
            &started["run"]["holder"],
            &started["run"]["what"]
        ),
        (&json!("snippet"), &json!("agent"), &json!("hunt"))
    );
    assert_eq!(started["deadline"], 5);
    let typed: turu_api_types::RunStarted = serde_json::from_value(started.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), started);
    // Busy meanwhile.
    std::thread::sleep(Duration::from_millis(500));
    assert!(turu.bot.drops.running(), "the hunt takes its item's drops");
    assert!(
        turu.bot.skills.timer_running(),
        "the hunt starts the class's skills"
    );
    let (code, busy) = turu.request(AGENT, "POST", "/map/join?map=battleon");
    assert_eq!((code, busy["code"].as_str()), (409, Some("busy")), "{busy}");
    let id = started["run"]["id"].as_u64().unwrap();
    let result = turu.result(id);
    assert_eq!(result["outcome"], "timedOut", "{result}");
    assert_eq!(
        (
            &result["hunt"]["item"],
            &result["hunt"]["wanted"],
            &result["hunt"]["quantity"]
        ),
        (&json!("Frog Leg"), &json!(2), &json!(0)),
        "{result}"
    );
    assert!(turu.bot.runs.all().is_empty());
    assert!(!turu.bot.drops.running() && !turu.bot.skills.timer_running());
    assert!(!turu.bot.control.should_exit());
    // Not a failure: the next hunt isn't held back.
    let (code, again) = turu.request(AGENT, "POST", "/hunt?monster=Nobody&count=3&timeout=5");
    assert_eq!(code, 200, "{again}");
    let result = turu.result(again["run"]["id"].as_u64().unwrap());
    assert_eq!(
        (
            &result["outcome"],
            &result["hunt"]["kills"],
            &result["hunt"]["count"]
        ),
        (&json!("timedOut"), &json!(0), &json!(3)),
        "{result}"
    );
}

#[test]
fn a_hunt_checks_its_fields_and_the_lease() {
    let turu = start();
    for (route, code) in [
        ("/hunt", "missing_parameter"),
        ("/hunt?monster=X&item=Y&count=2", "invalid_parameter"),
        ("/hunt?monster=X&timeout=1801", "invalid_parameter"),
        ("/hunt?monster=X&count=lots", "invalid_parameter"),
        ("/hunt?monster=X&temp=maybe", "invalid_parameter"),
        ("/hunt?monster=X&temp=1", "invalid_parameter"),
    ] {
        let (status, reply) = turu.request(AGENT, "POST", route);
        assert_eq!(reply["code"], code, "{route}: {status} {reply}");
    }
    // The agent stops its own hunt; `/runs/result` knows only these runs.
    let (_, started) = turu.request(AGENT, "POST", "/hunt?monster=Nobody&timeout=60");
    let id = started["run"]["id"].as_u64().unwrap();
    let (code, stopped) = turu.request(AGENT, "POST", "/stop?wait=10");
    assert_eq!(code, 200, "{stopped}");
    assert_eq!(turu.result(id)["outcome"], "stopped");
    let (code, none) = turu.request(AGENT, "GET", "/runs/result?id=999");
    assert_eq!((code, none["code"].as_str()), (404, Some("no_result")));
}

/// An enhance run holds the lease while CoreAdvanced's enhancer runs, then says what the item
/// has, loads the script loaded before again and deletes the enhancer.
#[test]
fn an_enhance_run_holds_the_lease_and_puts_things_back() {
    let turu = start();
    let bot = &turu.bot;
    let (code, refused) = turu.request(AGENT, "POST", "/enhance?item=Anything&type=Lucky");
    assert_eq!(
        (code, refused["code"].as_str()),
        (404, Some("no_script")),
        "{refused}"
    );
    let scripts = bot.paths.scripts_dir();
    std::fs::create_dir_all(scripts.join("core")).unwrap();
    std::fs::write(
        scripts.join("core/CoreAdvanced.ts"),
        "import { bot } from \"turu\";\n\
         export class CoreAdvanced {\n\
         \x20   enhanceItem(item: string, type: number, options: object): void {\n\
         \x20       bot.log(`enhancing ${item} as ${type}: ${JSON.stringify(options)}`);\n\
         \x20       bot.sleep(1500);\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    std::fs::write(
        scripts.join("Mine.ts"),
        "export default function main() {}\n",
    )
    .unwrap();
    bot.scripts.load(&scripts.join("Mine.ts"));
    let loaded = bot.scripts.loaded();
    let items: Vec<Value> = bot.flash.get_opt("world.myAvatar.items").unwrap().unwrap();
    let item = items[0]["sName"].as_str().unwrap().to_owned();
    let (code, refused) = turu.request(AGENT, "POST", "/enhance?item=X&type=Shiny");
    assert_eq!(
        (code, refused["code"].as_str()),
        (400, Some("invalid_parameter"))
    );
    let (code, started) = turu.request(
        AGENT,
        "POST",
        &format!("/enhance?item={}&type=lucky", urlencode(&item)),
    );
    assert_eq!(code, 200, "{started}");
    assert_eq!(started["run"]["kind"], "script");
    let (code, busy) = turu.request(AGENT, "POST", "/map/join?map=battleon");
    assert_eq!((code, busy["code"].as_str()), (409, Some("busy")), "{busy}");
    let result = turu.result(started["run"]["id"].as_u64().unwrap());
    assert_eq!(result["outcome"], "finished", "{result}");
    assert_eq!(
        (&result["enhance"]["item"], &result["enhance"]["wanted"]),
        (&json!(item), &json!("Lucky")),
        "{result}"
    );
    assert!(
        bot.logs
            .script
            .text()
            .contains("as 9: {\"bypassDisableAutoEnhance\":true}")
    );
    assert_eq!(
        bot.scripts.loaded(),
        loaded,
        "the user's script is loaded again"
    );
    let left: Vec<_> = std::fs::read_dir(bot.paths.agent_runs_dir())
        .unwrap()
        .collect();
    assert!(left.is_empty(), "the enhancer is deleted");
}

fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The deadline runs on the bot's clock: on a virtual one a long deadline passes at once, and
/// the run ends `timedOut` with the lease free.
#[test]
fn a_snippets_deadline_runs_on_the_bots_clock() {
    let turu = start();
    let bot = &turu.bot;
    bot.control.set_virtual();
    let run = snippet::start(
        bot,
        SnippetRun {
            source: "while (true) { bot.sleep(1000); }".into(),
            what: Some("hunt".into()),
            holder: Holder::Agent,
            deadline: Some(Duration::from_secs(3600)),
            after: None,
        },
    )
    .unwrap();
    let result = bot
        .runs
        .result(run.id, Duration::from_secs(20), None)
        .unwrap();
    assert_eq!(result.outcome, "timedOut", "{result:?}");
    assert!(bot.runs.all().is_empty() && !bot.control.should_exit());
}

/// The Console shows what it showed before M3b (`frontend/src/models/console.rs` prints this).
#[test]
fn the_consoles_text_is_unchanged() {
    let turu = start();
    let bot = &turu.bot;
    for (source, text) in [
        ("undefined", "undefined"),
        ("new Error(\"no\")", "Error: no"),
        ("const o: any = {}; o.self = o; o", "[object Object]"),
        ("10n", "10n"),
        ("(() => 1)", "() => 1"),
        ("({ a: 1 })", "{\n  \"a\": 1\n}"),
        ("\"text\"", "\"text\""),
    ] {
        assert_eq!(
            turu_bot::script::run_snippet(bot, source, |_| {}).unwrap(),
            text,
            "{source}"
        );
    }
}

/// An enhance refused because something runs loads nothing and leaves no file; one that ran
/// isn't among the recent scripts.
#[test]
fn a_refused_enhance_leaves_the_script_loader_alone() {
    let turu = start();
    let bot = &turu.bot;
    let scripts = bot.paths.scripts_dir();
    std::fs::create_dir_all(scripts.join("core")).unwrap();
    std::fs::write(
        scripts.join("core/CoreAdvanced.ts"),
        "export class CoreAdvanced { enhanceItem(item: string, type: number, options: object): void {} }\n",
    )
    .unwrap();
    std::fs::write(
        scripts.join("Mine.ts"),
        "export default function main() {}\n",
    )
    .unwrap();
    bot.scripts.load(&scripts.join("Mine.ts"));
    let loaded = bot.scripts.loaded();
    let items: Vec<Value> = bot.flash.get_opt("world.myAvatar.items").unwrap().unwrap();
    let item = urlencode(items[0]["sName"].as_str().unwrap());
    // The full token isn't held off by the lease: the start itself refuses.
    let (_, hunt) = turu.request(AGENT, "POST", "/hunt?monster=Nobody&timeout=30");
    let (code, refused) = turu.request(FULL, "POST", &format!("/enhance?item={item}&type=Lucky"));
    assert_eq!(
        (code, refused["code"].as_str()),
        (409, Some("script_refused")),
        "{refused}"
    );
    assert_eq!(bot.scripts.loaded(), loaded);
    let left = std::fs::read_dir(bot.paths.agent_runs_dir()).map_or(0, |d| d.count());
    assert_eq!(left, 0, "no enhancer is left behind");
    turu.request(AGENT, "POST", "/stop?wait=10");
    assert_eq!(
        turu.result(hunt["run"]["id"].as_u64().unwrap())["outcome"],
        "stopped"
    );
    let (code, started) = turu.request(AGENT, "POST", &format!("/enhance?item={item}&type=Lucky"));
    assert_eq!(code, 200, "{started}");
    assert_eq!(
        turu.result(started["run"]["id"].as_u64().unwrap())["outcome"],
        "finished"
    );
    let recent = std::fs::read_to_string(bot.paths.quick_scripts_file()).unwrap_or_default();
    assert!(!recent.contains("Enhance-"), "{recent}");
    assert_eq!(bot.scripts.loaded(), loaded);
}
