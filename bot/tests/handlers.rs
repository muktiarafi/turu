//! `bot.handlers` in real TypeScript scripts, against a fake game.

use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::script::{self, ScriptStatus};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// Answers the paths the scripts read, like turu.swf would.
struct FakeGame;

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let path = match args.first() {
            Some(FlashArg::String(s)) => s.as_str(),
            _ => "",
        };
        Ok(match (name, path) {
            ("isLoggedIn", _) => "true".into(),
            _ => "null".into(),
        })
    }
}

/// A fight: logged in and in combat, one "Boss" in the cell, alive for [`FIGHT`] after the
/// attack, then gone.
#[derive(Default)]
struct FightGame {
    ends: parking_lot::Mutex<Option<Instant>>,
}

const FIGHT: Duration = Duration::from_millis(1500);

impl FlashHost for FightGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let path = match args.first() {
            Some(FlashArg::String(s)) => s.as_str(),
            _ => "",
        };
        Ok(match (name, path) {
            ("isLoggedIn", _) => "true".into(),
            ("isNull", _) => "false".into(),
            ("getGameObject", "world.myAvatar.dataLeaf.intState") => "2".into(),
            ("getGameObject", "world.myAvatar.items.length") => "1".into(),
            _ => return Ok(self.fight(name)),
        })
    }
}

impl FightGame {
    fn fight(&self, name: &str) -> String {
        const BOSS: &str =
            r#"{"MonID": 1, "MonMapID": 9, "strMonName": "Boss", "intHP": 10, "intState": 2}"#;
        match name {
            "availableMonsters" => format!("[{BOSS}]"),
            "attackMonsterName" | "attackMonsterID" => {
                self.ends
                    .lock()
                    .get_or_insert_with(|| Instant::now() + FIGHT);
                "true".into()
            }
            "getTargetMonster" => match *self.ends.lock() {
                Some(ends) if Instant::now() < ends => BOSS.into(),
                _ => "null".into(),
            },
            _ => "null".into(),
        }
    }
}

/// Writes `source` as the script's main file, runs it to its end and returns the bot.
fn run(name: &str, source: &str) -> Arc<Bot> {
    run_on(name, source, Arc::new(FakeGame))
}

fn run_on(name: &str, source: &str, game: Arc<dyn FlashHost>) -> Arc<Bot> {
    let dir = std::env::temp_dir().join(format!("turu-handlers-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::common::data_dir();
    std::fs::write(dir.join("main.ts"), source).unwrap();

    let bot = Bot::new();
    bot.set_host(Some(game));
    bot.scripts.load(&dir.join("main.ts"));
    script::start(&bot).unwrap();

    let start = Instant::now();
    while bot.scripts.is_running() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "script didn't finish"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    bot
}

/// The number the script logged after `label` (`bot.log(\`{label} {n}\`)`).
fn logged_number(log: &str, label: &str) -> i64 {
    let line = log
        .lines()
        .find(|l| l.contains(&format!("{label} ")))
        .unwrap_or_else(|| panic!("no `{label}` line in:\n{log}"));
    let rest = &line[line.find(&format!("{label} ")).unwrap() + label.len() + 1..];
    rest.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
fn a_handler_runs_during_a_sleep() {
    let bot = run(
        "sleep",
        r#"import { bot } from "turu";
export default function main(): void {
    let ticks = 0;
    bot.handlers.register("count", 20, () => { ticks++; });
    bot.sleep(500);
    bot.handlers.clear();
    bot.log(`ticks ${ticks}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert!(logged_number(&log, "ticks") >= 2, "{log}");
    assert_eq!(bot.scripts.status(), ScriptStatus::Loaded, "{log}");
}

/// A 100 ms `bot.sleep` (one slice) used to hold a 20 ms handler for all of it, so a fight loop
/// polling every 100 ms stepped CoreTasks' skill loop at 100 ms instead of 20 ms.
#[test]
fn a_handler_keeps_its_interval_during_a_sleep() {
    let bot = run(
        "interval",
        r#"import { bot } from "turu";
export default function main(): void {
    let ticks = 0;
    bot.handlers.register("count", 20, () => { ticks++; });
    const started = Date.now();
    for (let i = 0; i < 5; i++) bot.sleep(100);
    const elapsed = Date.now() - started;
    bot.handlers.clear();
    bot.log(`ticks ${ticks}`);
    bot.log(`elapsed ${elapsed}`);
}
"#,
    );

    let log = bot.logs.script.text();
    // About 25 at 20 ms; at most 5 when each sleep held the handlers.
    assert!(logged_number(&log, "ticks") >= 12, "{log}");
    // Ending early doesn't shorten the sleep.
    assert!(logged_number(&log, "elapsed") >= 490, "{log}");
}

#[test]
fn a_handler_runs_after_a_bot_call() {
    let bot = run(
        "after-call",
        r#"import { bot } from "turu";
export default function main(): void {
    let runs = 0;
    bot.handlers.once("first", 20, () => { runs++; });
    bot.sleep(100);
    bot.log(`runs ${runs}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert_eq!(logged_number(&log, "runs"), 1, "{log}");
}

#[test]
fn a_once_handler_runs_one_time() {
    let bot = run(
        "once",
        r#"import { bot } from "turu";
export default function main(): void {
    let runs = 0;
    bot.handlers.once("once", 20, () => { runs++; });
    bot.sleep(400);
    bot.log(`runs ${runs}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert_eq!(logged_number(&log, "runs"), 1, "{log}");
}

#[test]
fn returning_false_removes_the_handler() {
    let bot = run(
        "false",
        r#"import { bot } from "turu";
export default function main(): void {
    let runs = 0;
    bot.handlers.register("stop-me", 20, () => {
        runs++;
        return false;
    });
    bot.sleep(400);
    bot.log(`runs ${runs}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert_eq!(logged_number(&log, "runs"), 1, "{log}");
}

#[test]
fn remove_stops_a_handler() {
    let bot = run(
        "remove",
        r#"import { bot } from "turu";
export default function main(): void {
    let runs = 0;
    bot.handlers.register("gone", 20, () => { runs++; });
    const removed = bot.handlers.remove("gone");
    bot.sleep(300);
    bot.log(`runs ${runs} removed ${removed}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert_eq!(logged_number(&log, "runs"), 0, "{log}");
    assert!(log.contains("removed true"), "{log}");
}

#[test]
fn a_failing_handler_is_logged_and_the_others_still_run() {
    let bot = run(
        "failing",
        r#"import { bot } from "turu";
export default function main(): void {
    let runs = 0;
    bot.handlers.register("broken", 20, () => { throw new Error("boom"); });
    bot.handlers.register("fine", 20, () => { runs++; });
    bot.sleep(300);
    bot.log(`runs ${runs}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert!(log.contains(r#"Handler "broken" failed: boom"#), "{log}");
    assert!(logged_number(&log, "runs") >= 1, "{log}");
    assert_eq!(bot.scripts.status(), ScriptStatus::Loaded, "{log}");
}

#[test]
fn stopping_from_a_handler_stops_the_script() {
    let bot = run(
        "stop",
        r#"import { bot } from "turu";
export default function main(): void {
    bot.handlers.register("stopper", 20, () => { bot.stop(); });
    bot.sleep(5000);
    bot.log("not reached");
}
"#,
    );

    let log = bot.logs.script.text();
    assert!(!log.contains("not reached"), "{log}");
    assert!(log.contains("stopped"), "{log}");
    assert_eq!(bot.scripts.status(), ScriptStatus::Loaded, "{log}");
}

/// Counts the handler's runs while one bot call is blocked in an engine wait. The flag is
/// cleared after the call, so the runs `call()` makes after its reply count too: one or two.
const COUNT_DURING_WAIT: &str = r#"import { bot } from "turu";
export default function main(): void {
    let inWait = false;
    let during = 0;
    bot.handlers.register("count", 50, () => { if (inWait) during++; });
    inWait = true;
    const done = WAIT;
    inWait = false;
    bot.handlers.clear();
    bot.log(`during ${during} done ${done}`);
}
"#;

/// docs/EVENT_WAITS_PROPOSAL.md, phase 5: a wait that sleeps on topics (`sleep_until`).
#[test]
fn a_handler_runs_during_a_long_engine_wait() {
    // "nowhere" never loads: five 100 ms tries.
    let source = COUNT_DURING_WAIT.replace("WAIT", r#"bot.wait.forMapLoad("nowhere", 5)"#);
    let bot = run("map-load", &source);

    let log = bot.logs.script.text();
    // About 10 at 50 ms; at most 2 when the wait held the handlers.
    assert!(logged_number(&log, "during") >= 5, "{log}");
    assert!(log.contains("done false"), "{log}");
}

/// A wait that polls through `bot.sleep` (`wait::until`).
#[test]
fn a_handler_runs_during_a_polling_engine_wait() {
    // The fake game has no `world.lock`: the cooldown never ends.
    let source = COUNT_DURING_WAIT.replace("WAIT", r#"bot.wait.forActionCooldown("buyItem", 5)"#);
    let bot = run("cooldown", &source);

    let log = bot.logs.script.text();
    assert!(logged_number(&log, "during") >= 5, "{log}");
    assert!(log.contains("done false"), "{log}");
}

#[test]
fn stopping_from_a_handler_ends_an_engine_wait() {
    let started = Instant::now();
    let bot = run(
        "stop-in-wait",
        r#"import { bot } from "turu";
export default function main(): void {
    bot.handlers.register("stopper", 50, () => { bot.stop(); });
    bot.wait.forMapLoad("nowhere", 100);
    bot.log("not reached");
}
"#,
    );

    let log = bot.logs.script.text();
    assert!(!log.contains("not reached"), "{log}");
    // The wait alone lasts 10 s.
    assert!(started.elapsed() < Duration::from_secs(3), "{log}");
    assert_eq!(bot.scripts.status(), ScriptStatus::Loaded, "{log}");
}

/// A handler that waits doesn't let others run inside it: one that falls due meanwhile runs
/// after it.
#[test]
fn a_handler_in_an_engine_wait_runs_no_other_handler_inside_it() {
    let bot = run(
        "nested",
        r#"import { bot } from "turu";
export default function main(): void {
    let depth = 0;
    let deepest = 0;
    let fast = 0;
    let slow = 0;
    const enter = () => { depth++; deepest = Math.max(deepest, depth); };
    bot.handlers.register("slow", 50, () => {
        enter();
        slow++;
        bot.wait.forActionCooldown("buyItem", 2);
        depth--;
    });
    bot.handlers.register("fast", 20, () => { enter(); fast++; depth--; });
    bot.wait.forMapLoad("nowhere", 8);
    bot.handlers.clear();
    bot.log(`deepest ${deepest} fast ${fast} slow ${slow}`);
}
"#,
    );

    let log = bot.logs.script.text();
    assert_eq!(logged_number(&log, "deepest"), 1, "{log}");
    assert!(logged_number(&log, "slow") >= 2, "{log}");
    assert!(logged_number(&log, "fast") >= 2, "{log}");
    assert_eq!(bot.scripts.status(), ScriptStatus::Loaded, "{log}");
}

/// The headline case: a handler keeps its interval through `kill.monster` (its action delay and
/// the death wait, which has no timeout).
#[test]
fn a_handler_runs_during_kill_monster() {
    let source = COUNT_DURING_WAIT
        .replace("50, ", "20, ")
        .replace("WAIT", r#"(bot.kill.monster("Boss"), true)"#);
    let started = Instant::now();
    let bot = run_on("kill", &source, Arc::new(FightGame::default()));

    let log = bot.logs.script.text();
    // The kill lasts the fight (1.5 s) plus a poll: about 75 runs at 20 ms. The action delay
    // (800 ms) alone gives about 40; at most 2 when the kill held the handlers.
    assert!(started.elapsed() >= FIGHT, "{log}");
    assert!(logged_number(&log, "during") >= 50, "{log}");
    assert!(log.contains("done true"), "{log}");
}
