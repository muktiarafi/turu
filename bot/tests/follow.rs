//! `POST /follow` (`turu_bot::routines::Follow`, docs/AQW_MCP_PROPOSAL.md M8) on the world fake,
//! with another player the test moves: a jump to their cell, a goto when they aren't in the room,
//! "lost" after 4 gotos that didn't find them, the lease held while it follows, your own name
//! refused, bad names refused before the agent's budget, and its start spaced as a join.

use parking_lot::Mutex;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};
use turu_bot::control_api::Tokens;
use turu_bot::world_fake::WorldFake;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const FULL: &str = "full-token-full-token-full-token-0";
const AGENT: &str = "agent-token-agent-token-agent-tok";

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The world fake, and Moonfarer: where they stand in your room (`other`), where a goto finds
/// them (`found_by_goto`), the gotos and jumps the bot made, and at each goto the bot's clock and
/// whether its skills ran.
struct Room {
    world: Arc<WorldFake>,
    other: Mutex<Option<(String, String)>>,
    found_by_goto: Mutex<Option<(String, String)>>,
    moves: Mutex<Vec<String>>,
    bot: OnceLock<Weak<Bot>>,
    gotos: Mutex<Vec<(Duration, bool)>>,
}

impl FlashHost for Room {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let text = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        match name {
            "getGameObjectKey" if text(0) == "world.uoTree" && text(1) == "moonfarer" => {
                return Ok(match &*self.other.lock() {
                    Some((cell, pad)) => json!({ "uoName": "moonfarer", "strFrame": cell,
                                                 "strPad": pad, "intHP": 1000 })
                    .to_string(),
                    None => "null".into(),
                });
            }
            "callGameFunction" if text(0) == "world.goto" => {
                self.moves.lock().push(format!("goto {}", text(1)));
                if let Some(bot) = self.bot.get().and_then(Weak::upgrade) {
                    let at = bot.control.now().since_start();
                    self.gotos.lock().push((at, bot.skills.timer_running()));
                }
                if let Some(at) = self.found_by_goto.lock().clone() {
                    *self.other.lock() = Some(at);
                }
                return Ok("null".into());
            }
            "jumpCorrectRoom" => self
                .moves
                .lock()
                .push(format!("jump {} {}", text(0), text(1))),
            _ => {}
        }
        self.world.call(name, args)
    }
}

struct Turu {
    bot: Arc<Bot>,
    room: Arc<Room>,
    base: String,
}

/// A bot on the world fake (`bank_moves`' tape) logged in as Questwalker, with `agent` as its
/// `agent.json` and a quiet relogin server.
fn start(agent: Value) -> Turu {
    crate::common::data_dir();
    let dir = std::env::temp_dir().join(format!(
        "turu-test-follow-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("agent.json"), agent.to_string()).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir });
    let tape = turu_bot::tape::read(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/tapes/bank_moves.tape.jsonl.gz"
    )))
    .unwrap();
    let world = Arc::new(WorldFake::from_tape(&tape).with_shops(HashMap::new()));
    world.attach(&bot);
    let room = Arc::new(Room {
        world,
        other: Mutex::new(None),
        found_by_goto: Mutex::new(None),
        moves: Mutex::new(Vec::new()),
        bot: OnceLock::new(),
        gotos: Mutex::new(Vec::new()),
    });
    let _ = room.bot.set(Arc::downgrade(&bot));
    bot.set_host(Some(room.clone()));
    {
        let mut options = bot.options.write();
        options.action_delay = 0;
        options.relogin_server = "Yorumi".into();
    }
    bot.flash
        .set("loginInfo.strUsername", json!("Questwalker"))
        .unwrap();
    let tokens = Tokens {
        full: FULL.into(),
        agent: Some(AGENT.into()),
    };
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), tokens).unwrap();
    Turu {
        bot,
        room,
        base: format!("http://{addr}"),
    }
}

fn quick() -> Value {
    json!({ "actionsPerMinute": 1000, "joinEverySeconds": 0 })
}

impl Turu {
    fn post(&self, token: &str, route: &str) -> (u16, Value) {
        let response = Client::new()
            .post(format!("{}{route}", self.base))
            .bearer_auth(token)
            .send()
            .unwrap();
        let code = response.status().as_u16();
        (
            code,
            serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
        )
    }

    fn get(&self, route: &str) -> Value {
        let response = Client::new()
            .get(format!("{}{route}", self.base))
            .bearer_auth(FULL)
            .send()
            .unwrap();
        serde_json::from_str(&response.text().unwrap()).unwrap()
    }

    /// Starts a follow of Moonfarer as the agent; its run's number.
    fn follow(&self, query: &str) -> u64 {
        let (code, reply) = self.post(AGENT, &format!("/follow?player=Moonfarer{query}"));
        assert_eq!(code, 200, "{reply}");
        reply["run"]["id"].as_u64().unwrap()
    }

    fn moves(&self) -> Vec<String> {
        self.room.moves.lock().clone()
    }

    /// The run's result once it has ended.
    fn ended(&self, run: u64) -> Value {
        let start = Instant::now();
        loop {
            let result = self.get(&format!("/runs/result?id={run}"));
            if result["done"] == true {
                return result;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{result}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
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

#[test]
fn a_follow_jumps_to_the_players_cell_and_holds_the_lease() {
    let turu = start(quick());
    *turu.room.other.lock() = Some(("r7".into(), "Right".into()));
    let run = turu.follow("&timeout=60");
    wait_for("the jump to Moonfarer's cell", || {
        turu.moves().contains(&"jump r7 Right".to_owned())
    });
    assert!(!turu.moves().iter().any(|m| m.starts_with("goto")));
    // A run holds the lease: an equip waits for it to end.
    let (code, reply) = turu.post(AGENT, "/equip?item=Fine%20Thread");
    assert_eq!((code, &reply["code"]), (409, &json!("busy")), "{reply}");
    let (code, _) = turu.post(AGENT, "/stop");
    assert_eq!(code, 200);
    let result = turu.ended(run);
    assert_eq!(
        (&result["what"], &result["outcome"]),
        (&json!("follow"), &json!("stopped"))
    );
}

#[test]
fn a_follow_goes_to_the_player_when_they_leave_the_room() {
    let turu = start(quick());
    *turu.room.found_by_goto.lock() = Some(("r3".into(), "Left".into()));
    let run = turu.follow("&timeout=60");
    wait_for("the goto, then the jump", || {
        turu.moves() == ["goto Moonfarer", "jump r3 Left"]
    });
    let (code, _) = turu.post(AGENT, "/stop");
    assert_eq!(code, 200);
    turu.ended(run);
}

#[test]
fn a_follow_gives_up_on_a_player_it_cant_find() {
    let turu = start(quick());
    // Sleeps take no time: the gotos' 5 s spacing and the follow's deadline are the bot's clock.
    turu.bot.control.set_virtual();
    let run = turu.follow("&timeout=600");
    let result = turu.ended(run);
    assert_eq!(result["outcome"], "failed", "{result}");
    let error = result["error"].as_str().unwrap();
    assert!(error.contains("lost Moonfarer"), "{error}");
    assert_eq!(turu.moves(), vec!["goto Moonfarer"; 4]);
    // At least 5 s apart on the bot's clock.
    let gotos = turu.room.gotos.lock().clone();
    for pair in gotos.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= Duration::from_secs(5), "{gotos:?}");
    }
    // A lost player isn't a failure the agent backs off from: it may follow again at once.
    let (code, reply) = turu.post(AGENT, "/follow?player=Moonfarer&timeout=600");
    assert_eq!(code, 200, "{reply}");
    let (code, _) = turu.post(AGENT, "/stop");
    assert_eq!(code, 200);
}

#[test]
fn a_follows_gotos_are_spaced_as_the_agents_joins_when_further_apart() {
    let turu = start(json!({ "actionsPerMinute": 1000, "joinEverySeconds": 12 }));
    turu.bot.control.set_virtual();
    let run = turu.follow("&timeout=600");
    turu.ended(run);
    let gotos = turu.room.gotos.lock().clone();
    assert_eq!(gotos.len(), 4);
    for pair in gotos.windows(2) {
        assert!(
            pair[1].0 - pair[0].0 >= Duration::from_secs(12),
            "{gotos:?}"
        );
    }
}

#[test]
fn a_fighting_follow_stops_its_skills_before_it_goes() {
    let turu = start(quick());
    *turu.room.other.lock() = Some(("r7".into(), "Right".into()));
    let run = turu.follow("&fight=true&timeout=60");
    wait_for("the jump, then the skills", || {
        turu.moves().contains(&"jump r7 Right".to_owned()) && turu.bot.skills.timer_running()
    });
    // Moonfarer leaves; a goto finds them in r3.
    *turu.room.found_by_goto.lock() = Some(("r3".into(), "Left".into()));
    *turu.room.other.lock() = None;
    wait_for("the goto", || !turu.room.gotos.lock().is_empty());
    assert!(
        !turu.room.gotos.lock()[0].1,
        "the skills ran during the goto"
    );
    wait_for("the jump to r3 and the skills again", || {
        turu.moves().contains(&"jump r3 Left".to_owned()) && turu.bot.skills.timer_running()
    });
    let (code, _) = turu.post(AGENT, "/stop");
    assert_eq!(code, 200);
    turu.ended(run);
}

#[test]
fn a_follow_refuses_yourself_and_bad_names_and_is_spaced_as_a_join() {
    let turu = start(json!({ "actionsPerMinute": 1000, "joinEverySeconds": 60 }));
    for token in [AGENT, FULL] {
        for route in [
            "/follow?player=questwalker",
            "/player/goto?name=Questwalker",
        ] {
            let (code, reply) = turu.post(token, route);
            assert_eq!((code, &reply["code"]), (400, &json!("invalid_parameter")));
            assert!(
                reply["error"].as_str().unwrap().contains("that's you"),
                "{reply}"
            );
        }
    }
    // Refused before the budget: none of these takes the join slot.
    for route in [
        "/follow",
        "/follow?player=Moon%25farer",
        "/follow?player=Moon%00farer",
        "/follow?player=%20%20",
        &format!("/follow?player={}", "x".repeat(41)),
        "/follow?player=Moonfarer&timeout=5",
        "/follow?player=Moonfarer&timeout=soon",
        "/follow?player=Moonfarer&fight=yes",
    ] {
        let (code, reply) = turu.post(AGENT, route);
        assert_eq!(code, 400, "{route}: {reply}");
    }
    let (code, reply) = turu.post(AGENT, "/player/goto?name=Moonfarer");
    assert_eq!(code, 200, "the bad follows took no join: {reply}");
    let (code, reply) = turu.post(AGENT, "/follow?player=Moonfarer");
    assert_eq!(
        (code, &reply["code"]),
        (429, &json!("rate_limited")),
        "{reply}"
    );
}
