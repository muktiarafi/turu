//! The counter-attack pause (VibeSkua `Combat.StopAttacking`, `EnableCounterHandler`,
//! `UltraBossHelper`) against a fake turu.swf.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// Answers the target; records every call by name and first argument.
#[derive(Default)]
struct FakeGame {
    calls: Mutex<Vec<String>>,
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let first = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        self.calls.lock().push(format!("{name} {first}"));
        Ok(match name {
            "getTargetMonster" => {
                r#"{"MonID": 1, "MonMapID": 9, "strMonName": "Boss", "intHP": 10, "intState": 2}"#
                    .into()
            }
            "attackMonsterID" | "attackMonsterName" => "true".into(),
            _ => "null".into(),
        })
    }
}

fn bot() -> (Arc<Bot>, Arc<FakeGame>) {
    crate::common::data_dir();
    let game = Arc::new(FakeGame::default());
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    (bot, game)
}

fn call(bot: &Arc<Bot>, method: &str, args: Value) -> Value {
    let args = args.as_array().cloned().unwrap_or_default();
    turu_bot::api::dispatch(bot, method, &args).unwrap()
}

fn pext_json(bot: &Arc<Bot>, data: Value) {
    let packet = json!({ "params": { "type": "json", "dataObj": data } });
    bot.on_flash_call("pext", vec![Value::String(packet.to_string())]);
}

fn prepares(bot: &Arc<Bot>) {
    pext_json(
        bot,
        json!({ "cmd": "ct", "anims": [{ "msg": "Ultra Boss prepares a counter attack!" }] }),
    );
}

fn fades(bot: &Arc<Bot>) {
    pext_json(
        bot,
        json!({ "cmd": "ct", "a": [{ "cmd": "aura-", "aura": { "nam": "Counter Attack" } }] }),
    );
}

/// Waits (up to 2 s) until the game saw `call`.
fn wait_for_call(game: &FakeGame, call: &str) {
    let start = Instant::now();
    while !game.calls.lock().iter().any(|c| c == call) {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "no {call}: {:?}",
            game.calls.lock()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn counter_handler_stops_attacks_and_resumes_on_the_target() {
    let (bot, game) = bot();
    assert_eq!(
        call(&bot, "combat.isCounterAttackEnabled", json!([])),
        false
    );
    call(&bot, "combat.enableCounterAttack", json!([]));
    assert_eq!(call(&bot, "combat.isCounterAttackEnabled", json!([])), true);
    assert_eq!(call(&bot, "combat.enableCounterHandler", json!([])), true);

    prepares(&bot);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
    // The work thread saves the target and drops it.
    wait_for_call(&game, "callGameFunction0 world.cancelTarget");
    assert!(
        game.calls
            .lock()
            .iter()
            .any(|c| c == "callGameFunction0 world.cancelAutoAttack")
    );

    // Attacks are refused (and cancel the target) while it's up.
    game.calls.lock().clear();
    assert_eq!(call(&bot, "combat.attack", json!(["Boss"])), false);
    assert_eq!(*game.calls.lock(), ["callGameFunction0 world.cancelTarget"]);

    fades(&bot);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    wait_for_call(&game, "attackMonsterID 9");
    assert_eq!(call(&bot, "combat.attack", json!(["Boss"])), true);
}

#[test]
fn without_the_handler_counter_attacks_change_nothing() {
    let (bot, game) = bot();
    call(&bot, "combat.disableCounterAttack", json!([]));
    prepares(&bot);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    std::thread::sleep(Duration::from_millis(100));
    assert!(game.calls.lock().is_empty(), "{:?}", game.calls.lock());
}

#[test]
fn stop_attacking_is_cleared_by_a_death_and_set_by_hand() {
    let (bot, _) = bot();
    bot.state.lock().username = Some("Hero".into());
    call(&bot, "combat.setAttacksStopped", json!([true]));
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
    pext_json(
        &bot,
        json!({ "cmd": "ct", "p": { "hero": { "intHP": 0 } } }),
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);

    call(&bot, "combat.setStopAttacking", json!([true]));
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
    call(&bot, "combat.setAttacksStopped", json!([false]));
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    assert_eq!(call(&bot, "combat.isCounterAttackActive", json!([])), false);
}

/// Sends the packet an aura change on monster 9 arrives in.
fn aura(bot: &Arc<Bot>, entry: Value) {
    pext_json(bot, json!({ "cmd": "ct", "a": [entry] }));
}

fn count(game: &FakeGame, call: &str) -> usize {
    game.calls.lock().iter().filter(|c| *c == call).count()
}

/// Turu: a boss killed right after its warning sends no end, and VibeSkua kept waiting.
#[test]
fn the_monsters_death_ends_the_pause_without_attacking() {
    let (bot, game) = bot();
    call(&bot, "combat.enableCounterAttack", json!([]));
    pext_json(
        &bot,
        json!({ "cmd": "ct", "anims": [{
            "cInf": "m:9", "strFrame": "r2", "msg": "<mon> prepares a counter attack!!"
        }] }),
    );
    wait_for_call(&game, "callGameFunction0 world.cancelTarget");
    pext_json(
        &bot,
        json!({ "cmd": "ct", "m": { "9": { "intHP": 0, "intState": 0 } } }),
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(count(&game, "attackMonsterID 9"), 0);
}

#[test]
fn a_counter_without_an_end_runs_out_and_attacks_again() {
    let (bot, game) = bot();
    call(&bot, "combat.enableCounterAttack", json!([]));
    aura(
        &bot,
        json!({ "cmd": "aura++", "tInf": "m:9", "auras": [{ "nam": "Counter Attack", "dur": 0.1 }] }),
    );
    wait_for_call(&game, "callGameFunction0 world.cancelTarget");
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
    std::thread::sleep(Duration::from_millis(1700));
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    wait_for_call(&game, "attackMonsterID 9");
}

/// You're told of a counter going on when you join, and jump to its cell afterwards.
#[test]
fn walking_into_a_counter_pauses_and_leaving_it_resumes() {
    let (bot, game) = bot();
    bot.state.lock().username = Some("Questwalker".into());
    call(&bot, "combat.enableCounterAttack", json!([]));
    pext_json(
        &bot,
        json!({
            "cmd": "moveToArea", "strMapName": "doomvaultb",
            "uoBranch": [{ "uoName": "questwalker", "strFrame": "Enter" }],
            "monmap": [{ "MonMapID": 9, "MonID": 1, "strFrame": "r26" }],
            "monBranch": [{ "MonMapID": 9, "au": [["Counter Attack", "", 30, 1, 0, 30]] }]
        }),
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    // turu.swf says so, or the packet the game sent.
    bot.on_flash_call(
        "event",
        vec!["cellChanged".into(), r#"{"cell":"r26"}"#.into()],
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
    bot.on_flash_call("packet", vec!["%xt%zm%moveToCell%3%Enter%Spawn%".into()]);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(count(&game, "attackMonsterID 9"), 0, "left it behind");
}

/// A script that ends the pause itself isn't stopped again by the same counter.
#[test]
fn a_script_can_attack_through_a_counter() {
    let (bot, _) = bot();
    call(&bot, "combat.enableCounterAttack", json!([]));
    prepares(&bot);
    call(&bot, "combat.setStopAttacking", json!([false]));
    aura(
        &bot,
        json!({ "cmd": "aura++", "tInf": "m:9", "auras": [{ "nam": "Counter Attack", "dur": 6 }] }),
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
}

/// Nobody looked at the deadline before the next room: its monster 9 is another one.
#[test]
fn a_counter_that_ran_out_attacks_nothing_in_the_next_room() {
    let (bot, game) = bot();
    call(&bot, "combat.enableCounterAttack", json!([]));
    aura(
        &bot,
        json!({ "cmd": "aura++", "tInf": "m:9", "auras": [{ "nam": "Counter Attack", "dur": 0.1 }] }),
    );
    wait_for_call(&game, "callGameFunction0 world.cancelTarget");
    std::thread::sleep(Duration::from_millis(1700));
    pext_json(
        &bot,
        json!({ "cmd": "moveToArea", "strMapName": "battleon" }),
    );
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(count(&game, "attackMonsterID 9"), 0);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
}

/// Your death ends the counters of then; one that starts while you're dead may outlast it.
#[test]
fn a_counter_that_starts_while_you_are_dead_is_known() {
    let (bot, _) = bot();
    bot.state.lock().username = Some("Questwalker".into());
    call(&bot, "combat.enableCounterAttack", json!([]));
    let tick = json!({
        "cmd": "ct", "p": { "questwalker": { "intHP": 0 } },
        "anims": [{ "cInf": "m:9", "msg": "<mon> prepares a counter attack!!" }]
    });
    pext_json(&bot, tick.clone());
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    pext_json(&bot, tick);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
}

/// The server puts you in a cell in two ways, before turu.swf's next frame tells of it.
#[test]
fn a_cell_the_server_puts_you_in_counts_at_once() {
    let (bot, _) = bot();
    bot.state.lock().username = Some("Questwalker".into());
    call(&bot, "combat.enableCounterAttack", json!([]));
    pext_json(
        &bot,
        json!({ "cmd": "ct", "anims": [{
            "cInf": "m:9", "strFrame": "r2", "msg": "<mon> prepares a counter attack!!"
        }] }),
    );
    pext_json(
        &bot,
        json!({ "cmd": "uotls", "unm": "questwalker", "o": { "strFrame": "Enter" } }),
    );
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), false);
    let packet = json!({ "params": { "type": "str", "dataObj":
        ["uotls", "-1", "questwalker", "intState:1,strFrame:r2,strPad:Left"] } });
    bot.on_flash_call("pext", vec![Value::String(packet.to_string())]);
    assert_eq!(call(&bot, "combat.stopAttacking", json!([])), true);
}
