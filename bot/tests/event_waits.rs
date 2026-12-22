//! Waits that wake on turu.swf's events and the game's packets (docs/HOST_SWF_PROPOSAL.md M5),
//! against a fake game: they wake early, still answer from the game, keep their timeouts, and
//! the perf log says how they went.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::api::{NameOrId, player, wait};
use turu_bot::control::{ScriptControl, Topics, mark_script_thread};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// A logged-in player whose values a test changes.
#[derive(Default)]
struct FakeGame {
    values: Mutex<HashMap<String, String>>,
    scripted: Mutex<HashMap<String, VecDeque<String>>>,
    reads: Mutex<Vec<String>>,
    delays: Mutex<HashMap<String, Duration>>,
    quests_in_progress: Mutex<HashSet<i64>>,
}

impl FakeGame {
    fn set(&self, path: &str, value: &str) {
        self.values.lock().insert(path.into(), value.into());
    }

    fn set_quest_in_progress(&self, id: i64, active: bool) {
        let mut quests = self.quests_in_progress.lock();
        if active {
            quests.insert(id);
        } else {
            quests.remove(&id);
        }
    }

    fn set_delay(&self, path: &str, delay: Duration) {
        self.delays.lock().insert(path.into(), delay);
    }

    fn queue(&self, path: &str, values: &[String]) {
        self.scripted
            .lock()
            .entry(path.into())
            .or_default()
            .extend(values.iter().cloned());
    }

    fn reads_of(&self, path: &str) -> usize {
        self.reads.lock().iter().filter(|p| *p == path).count()
    }
}

impl FlashHost for FakeGame {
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
        if name == "getGameObject" {
            self.reads.lock().push(path.clone());
            if let Some(delay) = self.delays.lock().get(&path).copied() {
                std::thread::sleep(delay);
            }
        }
        let get = |path: &str| {
            if let Some(next) = self
                .scripted
                .lock()
                .get_mut(path)
                .and_then(VecDeque::pop_front)
            {
                return Some(next);
            }
            self.values.lock().get(path).cloned()
        };
        Ok(match name {
            "isLoggedIn" => "true".into(),
            "isNull" => "false".into(),
            "callGameFunction" if path == "world.isQuestInProgress" => {
                let id = match args.get(1) {
                    Some(FlashArg::Number(n)) => *n as i64,
                    _ => 0,
                };
                self.quests_in_progress.lock().contains(&id).to_string()
            }
            "getGameObject" => get(&path).unwrap_or_else(|| match path.as_str() {
                "world.myAvatar.dataLeaf.intState" => "1".into(),
                _ => "null".into(),
            }),
            _ => "null".into(),
        })
    }
}

fn bot() -> (Arc<Bot>, Arc<FakeGame>) {
    crate::common::data_dir();
    let game = Arc::new(FakeGame::default());
    game.set("world.strFrame", "\"Enter\"");
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    (bot, game)
}

/// After `delay`, on another thread, runs `then`.
fn later(delay: Duration, then: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        then();
    })
}

fn event(bot: &Arc<Bot>, name: &str, data: Value) {
    bot.on_flash_call("event", vec![json!(name), json!(data.to_string())]);
}

fn pext_json(bot: &Arc<Bot>, data: Value) {
    let packet = json!({ "params": { "type": "json", "dataObj": data } });
    bot.on_flash_call("pext", vec![Value::String(packet.to_string())]);
}

#[test]
fn a_fire_between_the_look_and_the_sleep_isnt_lost() {
    let control = ScriptControl::default();
    let mark = control.mark();
    control.fire(Topics::CELL);
    let started = Instant::now();
    let woken = control
        .sleep_until(
            control.now() + Duration::from_secs(5),
            Topics::CELL | Topics::MAP,
            &mark,
        )
        .unwrap();
    assert!(woken);
    assert!(started.elapsed() < Duration::from_millis(50));
    // Another topic doesn't wake it.
    let mark = control.mark();
    control.fire(Topics::SIGNALS);
    let woken = control
        .sleep_until(
            control.now() + Duration::from_millis(100),
            Topics::CELL,
            &mark,
        )
        .unwrap();
    assert!(!woken);
    assert!(control.fired_since(&mark, Topics::SIGNALS));
}

#[test]
fn stop_still_wakes_a_script_waiting_on_events() {
    let control = Arc::new(ScriptControl::default());
    let stopper = control.clone();
    let stop = later(Duration::from_millis(100), move || stopper.request_stop());
    mark_script_thread(true);
    let mark = control.mark();
    let started = Instant::now();
    let result = control.sleep_until(control.now() + Duration::from_secs(5), Topics::MAP, &mark);
    mark_script_thread(false);
    stop.join().unwrap();
    assert!(
        matches!(result, Err(turu_bot::BotError::Stopped)),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_buy_wait_returns_with_its_packet() {
    let (bot, _game) = bot();
    let packets = bot.clone();
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let buy = later(Duration::from_millis(150), move || {
        *at.lock() = Some(Instant::now());
        let packet = json!({ "params": { "type": "json", "dataObj": { "cmd": "buyItem", "bitSuccess": 1 } } });
        packets.on_flash_call("pext", vec![Value::String(packet.to_string())]);
    });
    assert!(wait::for_item_buy(&bot, 20).unwrap());
    let returned = Instant::now();
    buy.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(10),
        "{late:?} after the packet"
    );
}

#[test]
fn a_cell_wait_wakes_on_the_event_and_answers_from_the_game() {
    let (bot, game) = bot();
    // The event alone isn't the answer: the cell hasn't changed yet.
    let early = bot.clone();
    let spurious = later(Duration::from_millis(20), move || {
        event(&early, "cellChanged", json!({ "cell": "Enter" }))
    });
    let (moved_bot, moved_game) = (bot.clone(), game.clone());
    let moved = Arc::new(Mutex::new(None));
    let at = moved.clone();
    // Between two of the wait's 100 ms looks.
    let walk = later(Duration::from_millis(150), move || {
        moved_game.set("world.strFrame", "\"r2\"");
        *at.lock() = Some(Instant::now());
        event(&moved_bot, "cellChanged", json!({ "cell": "r2" }));
    });
    assert!(wait::for_cell_change(&bot, "r2").unwrap());
    let returned = Instant::now();
    spurious.join().unwrap();
    walk.join().unwrap();
    let late = returned - moved.lock().unwrap();
    assert!(late < Duration::from_millis(40), "{late:?} after the event");
}

#[test]
fn an_event_wake_doesnt_count_as_a_try() {
    let (bot, _game) = bot();
    // Events every 20 ms for a cell it never reaches: the 25 tries still take ~2.5 s.
    let firing = bot.clone();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = done.clone();
    let noise = std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            event(&firing, "cellChanged", json!({ "cell": "Enter" }));
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let started = Instant::now();
    assert!(!wait::for_cell_change(&bot, "nowhere").unwrap());
    let took = started.elapsed();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    noise.join().unwrap();
    assert!(took >= Duration::from_millis(2400), "{took:?}");
}

#[test]
fn the_perf_log_says_how_waits_went() {
    let (bot, game) = bot();
    game.set("world.strFrame", "\"r2\"");
    assert!(wait::for_cell_change(&bot, "r2").unwrap());
    assert!(!wait::for_item_buy(&bot, 1).unwrap());
    let snapshot = bot.flash.perf().snapshot();
    let row = |name: &str| {
        snapshot
            .waits
            .iter()
            .find(|w| w.wait == name)
            .unwrap_or_else(|| panic!("no {name}: {:?}", snapshot.waits))
            .clone()
    };
    assert_eq!(
        (row("forCellChange").done, row("forCellChange").timed_out),
        (1, 0)
    );
    assert_eq!(
        (row("forItemBuy").done, row("forItemBuy").timed_out),
        (0, 1)
    );
    let report = snapshot.report("tab", 3);
    assert!(report.contains("waits: forCellChange 1x"), "{report}");
    assert!(
        report.contains("forItemBuy 1x") && report.contains("(1 timed out)"),
        "{report}"
    );
}

#[test]
fn for_action_cooldown_returns_immediately_when_already_expired() {
    let (bot, game) = bot();
    bot.control.set_virtual();
    let _participant = bot.control.participate();
    let now = bot.control.unix_ms() as i64;
    game.set(
        "world.lock.rest",
        &json!({ "ts": now - 1000, "cd": 800 }).to_string(),
    );

    let started = bot.control.now();
    assert!(wait::for_action_cooldown(&bot, "rest", 40).unwrap());
    assert_eq!(game.reads_of("world.lock.rest"), 1);
    assert!(bot.control.now().since(started) < Duration::from_millis(50));
}

#[test]
fn for_action_cooldown_sleeps_remaining_duration_in_two_reads() {
    let (bot, game) = bot();
    bot.control.set_virtual();
    let _participant = bot.control.participate();
    let now = bot.control.unix_ms() as i64;
    game.set(
        "world.lock.rest",
        &json!({ "ts": now - 450, "cd": 800 }).to_string(),
    );

    let started = bot.control.now();
    assert!(wait::for_action_cooldown(&bot, "rest", 40).unwrap());
    let elapsed = bot.control.now().since(started);
    assert_eq!(
        game.reads_of("world.lock.rest"),
        2,
        "computed sleep checks once before sleeping and once at wake"
    );
    assert!(
        elapsed >= Duration::from_millis(345) && elapsed < Duration::from_millis(400),
        "elapsed {elapsed:?}"
    );
}

#[test]
fn for_action_cooldown_handles_mid_wait_reset_and_timeout() {
    // Mid-wait reset: game pushes `ts` forward before wake; wait re-reads and finishes cleanly.
    {
        let (bot, game) = bot();
        bot.control.set_virtual();
        let _participant = bot.control.participate();
        let now = bot.control.unix_ms() as i64;
        let reset_lock = json!({ "ts": now + 200, "cd": 500 }).to_string();
        game.queue(
            "world.lock.equipItem",
            &[
                json!({ "ts": now - 500, "cd": 800 }).to_string(),
                reset_lock.clone(),
            ],
        );
        game.set("world.lock.equipItem", &reset_lock);

        let started = bot.control.now();
        assert!(wait::for_action_cooldown(&bot, "equipItem", 40).unwrap());
        let elapsed = bot.control.now().since(started);
        assert_eq!(game.reads_of("world.lock.equipItem"), 3);
        assert!(
            elapsed >= Duration::from_millis(695) && elapsed < Duration::from_millis(750),
            "elapsed {elapsed:?}"
        );
    }

    // Timeout: cooldown exceeds budget -> waits out timeout * 100 ms and returns Ok(false).
    {
        let (bot, game) = bot();
        bot.control.set_virtual();
        let _participant = bot.control.participate();
        let now = bot.control.unix_ms() as i64;
        game.set(
            "world.lock.tfer",
            &json!({ "ts": now, "cd": 5000 }).to_string(),
        );

        let started = bot.control.now();
        assert!(!wait::for_action_cooldown(&bot, "tfer", 5).unwrap());
        let elapsed = bot.control.now().since(started);
        assert_eq!(game.reads_of("world.lock.tfer"), 2);
        assert!(
            elapsed >= Duration::from_millis(500) && elapsed < Duration::from_millis(550),
            "elapsed {elapsed:?}"
        );
    }
}

#[test]
fn stop_interrupts_for_action_cooldown_immediately() {
    let (bot, game) = bot();
    let now = chrono::Utc::now().timestamp_millis();
    game.set(
        "world.lock.rest",
        &json!({ "ts": now, "cd": 10_000 }).to_string(),
    );
    let stopper = bot.control.clone();
    let stop = later(Duration::from_millis(80), move || stopper.request_stop());
    mark_script_thread(true);
    let started = Instant::now();
    let result = wait::for_action_cooldown(&bot, "rest", 40);
    mark_script_thread(false);
    stop.join().unwrap();
    assert!(
        matches!(result, Err(turu_bot::BotError::Stopped)),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn for_action_cooldown_does_not_charge_flash_read_latency_against_timeout() {
    let (bot, game) = bot();
    // Single Flash read (115 ms) exceeds timeout * 100 ms (100 ms sleep budget): after the read,
    // remaining cooldown is ~70 ms <= 100 ms, so the wait still sleeps ~70 ms and succeeds
    // instead of failing after zero sleeps as a wall-clock deadline would.
    game.set_delay("world.lock.loadShop", Duration::from_millis(115));
    let now = chrono::Utc::now().timestamp_millis();
    game.set(
        "world.lock.loadShop",
        &json!({ "ts": now, "cd": 185 }).to_string(),
    );

    assert!(wait::for_action_cooldown(&bot, "loadShop", 1).unwrap());
    assert!(game.reads_of("world.lock.loadShop") >= 2);
}

#[test]
fn drop_and_pickup_waits_wake_on_packets() {
    let (bot, _game) = bot();

    let packets = bot.clone();
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let drop_task = later(Duration::from_millis(30), move || {
        *at.lock() = Some(Instant::now());
        pext_json(
            &packets,
            json!({
                "cmd": "dropItem",
                "items": {
                    "42": { "ItemID": 42, "sName": "Mana Golem Drop", "iQty": 1 }
                }
            }),
        );
    });
    assert!(wait::for_drop(&bot, NameOrId::Id(42), 20).unwrap());
    let returned = Instant::now();
    drop_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(40),
        "for_drop woke {late:?} after dropItem"
    );

    let packets = bot.clone();
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let pickup_task = later(Duration::from_millis(30), move || {
        *at.lock() = Some(Instant::now());
        pext_json(
            &packets,
            json!({
                "cmd": "getDrop",
                "ItemID": 42,
                "bSuccess": 1,
                "iQty": 1
            }),
        );
    });
    assert!(wait::for_pickup(&bot, NameOrId::Id(42), 20).unwrap());
    let returned = Instant::now();
    pickup_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(40),
        "for_pickup woke {late:?} after getDrop"
    );
}

#[test]
fn for_combat_exit_wakes_on_ct_and_invalidates_shared_read_cache() {
    let (bot, game) = bot();
    bot.state.lock().username = Some("Questwalker".into());
    game.set("world.myAvatar.dataLeaf.intState", "2");
    // Populate the 100 ms SHARED_READ cache right before waiting.
    assert!(player::in_combat(&bot).unwrap());

    let (packets, combat_game) = (bot.clone(), game.clone());
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let exit_task = later(Duration::from_millis(25), move || {
        combat_game.set("world.myAvatar.dataLeaf.intState", "1");
        *at.lock() = Some(Instant::now());
        pext_json(
            &packets,
            json!({
                "cmd": "ct",
                "p": {
                    "Questwalker": { "intState": 1, "intHP": 1000 }
                }
            }),
        );
    });
    assert!(wait::for_combat_exit(&bot, 20).unwrap());
    let returned = Instant::now();
    exit_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(40),
        "for_combat_exit woke {late:?} after ct"
    );
}

#[test]
fn quest_and_equip_waits_wake_on_packets() {
    let (bot, game) = bot();

    // for_quest_accept (50 ms poll fallback) wakes immediately on acceptQuest.
    let (packets, quest_game) = (bot.clone(), game.clone());
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let accept_task = later(Duration::from_millis(15), move || {
        quest_game.set_quest_in_progress(7001, true);
        *at.lock() = Some(Instant::now());
        pext_json(&packets, json!({ "cmd": "acceptQuest", "QuestID": 7001 }));
    });
    assert!(wait::for_quest_accept(&bot, 7001, 20).unwrap());
    let returned = Instant::now();
    accept_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(25),
        "for_quest_accept woke {late:?} after acceptQuest"
    );

    // for_quest_complete (50 ms poll fallback) wakes immediately on ccqr.
    let (packets, quest_game) = (bot.clone(), game.clone());
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let complete_task = later(Duration::from_millis(15), move || {
        quest_game.set_quest_in_progress(7001, false);
        *at.lock() = Some(Instant::now());
        pext_json(
            &packets,
            json!({ "cmd": "ccqr", "QuestID": 7001, "bSuccess": 1 }),
        );
    });
    assert!(wait::for_quest_complete(&bot, 7001, 20).unwrap());
    let returned = Instant::now();
    complete_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(25),
        "for_quest_complete woke {late:?} after ccqr"
    );

    // for_item_equip (100 ms poll fallback) wakes immediately on equipItem.
    game.set(
        "world.myAvatar.items",
        &json!([{ "ItemID": 9001, "sName": "Iron Blade", "bEquip": 0 }]).to_string(),
    );
    let (packets, equip_game) = (bot.clone(), game.clone());
    let sent = Arc::new(Mutex::new(None));
    let at = sent.clone();
    let equip_task = later(Duration::from_millis(30), move || {
        equip_game.set(
            "world.myAvatar.items",
            &json!([{ "ItemID": 9001, "sName": "Iron Blade", "bEquip": 1 }]).to_string(),
        );
        *at.lock() = Some(Instant::now());
        pext_json(&packets, json!({ "cmd": "equipItem", "ItemID": 9001 }));
    });
    assert!(wait::for_item_equip(&bot, NameOrId::Id(9001), 20).unwrap());
    let returned = Instant::now();
    equip_task.join().unwrap();
    let late = returned - sent.lock().unwrap();
    assert!(
        late < Duration::from_millis(25),
        "for_item_equip woke {late:?} after equipItem"
    );
}

#[test]
fn equipping_a_potion_waits_until_the_game_lets_it_be_used() {
    use turu_bot::api::inventory;

    // How often `lockdownPots` says the potion is locked, how long that takes.
    for (locked, wait_ms) in [(0, 0), (3, 300), (1_000, 5_000)] {
        let (bot, game) = bot();
        bot.control.set_virtual();
        let _participant = bot.control.participate();
        game.set(
            "world.myAvatar.items",
            &json!([{ "ItemID": 9002, "sName": "Fate Tonic", "bEquip": 1 }]).to_string(),
        );
        game.set("world.lock.equipItem", r#"{"ts":0,"cd":0}"#);
        game.queue("world.lockdownPots", &vec!["true".to_owned(); locked]);
        let started = bot.control.now();
        inventory::equip_usable_item(&bot, NameOrId::Id(9002)).unwrap();
        let elapsed = bot.control.now().since(started);
        assert!(
            elapsed >= Duration::from_millis(wait_ms)
                && elapsed < Duration::from_millis(wait_ms + 500),
            "locked for {locked} looks: {elapsed:?}"
        );
    }
}
