//! Auto Attack / Auto Hunt (`turu_bot::auto`) against a fake turu.swf whose monsters live in
//! several cells and die on the first hit.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::auto::{self, AutoMode};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

struct Mon {
    id: i64,
    map_id: i64,
    name: &'static str,
    cell: &'static str,
    hp: i64,
}

impl Mon {
    fn json(&self) -> String {
        format!(
            r#"{{"MonID":{},"MonMapID":{},"strMonName":"{}","strFrame":"{}","intHP":{},"intHPMax":100,"intState":{}}}"#,
            self.id,
            self.map_id,
            self.name,
            self.cell,
            self.hp,
            i64::from(self.hp > 0)
        )
    }
}

/// A logged-in player in `Enter`; attacking a monster of your cell kills it and targets it.
#[derive(Default)]
struct FakeGame {
    values: Mutex<HashMap<String, String>>,
    monsters: Mutex<Vec<Mon>>,
    /// The targeted map ID (shown only while it's alive).
    target: Mutex<Option<i64>>,
    /// Map IDs in the order they died.
    kills: Mutex<Vec<i64>>,
    /// Monsters survive their hits.
    tough: std::sync::atomic::AtomicBool,
    /// Cells jumped to.
    jumps: Mutex<Vec<String>>,
    /// The bot whose skill timer is looked at when Auto reads its target.
    watched: Mutex<std::sync::Weak<Bot>>,
    skills_ran_first: std::sync::atomic::AtomicBool,
}

impl FakeGame {
    fn new(monsters: Vec<Mon>) -> Arc<Self> {
        let game = Self::default();
        for (path, value) in [
            ("world", "{}"),
            ("world.myAvatar", "{}"),
            ("world.myAvatar.dataLeaf.intState", "1"),
            ("world.mapLoadInProgress", "false"),
            ("world.strMapName", "\"battleon\""),
            ("world.strFrame", "\"Enter\""),
            ("world.strPad", "\"Spawn\""),
            ("loginInfo.strUsername", "\"Hero\""),
        ] {
            game.values.lock().insert(path.into(), value.into());
        }
        *game.monsters.lock() = monsters;
        Arc::new(game)
    }

    fn cell(&self) -> String {
        let frame = self.values.lock()["world.strFrame"].clone();
        frame.trim_matches('"').to_owned()
    }

    fn alive(&self, map_id: i64) -> bool {
        self.monsters
            .lock()
            .iter()
            .any(|m| m.map_id == map_id && m.hp > 0)
    }

    /// Kills the first living monster of your cell that `hit` picks.
    fn hit(&self, hit: impl Fn(&Mon) -> bool) -> bool {
        let cell = self.cell();
        let mut monsters = self.monsters.lock();
        let Some(m) = monsters
            .iter_mut()
            .find(|m| m.cell == cell && m.hp > 0 && hit(m))
        else {
            return false;
        };
        *self.target.lock() = Some(m.map_id);
        if self.tough.load(std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        m.hp = 0;
        self.kills.lock().push(m.map_id);
        true
    }
}

fn arg(args: &[FlashArg], i: usize) -> String {
    match args.get(i) {
        Some(FlashArg::String(s)) => s.clone(),
        Some(FlashArg::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.call(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        let a0 = arg(&args, 0);
        Ok(match name {
            "isLoggedIn" => "true".into(),
            "isNull" => (!self.values.lock().contains_key(&a0)).to_string(),
            "getGameObject" | "getGameObjectS" => self
                .values
                .lock()
                .get(&a0)
                .cloned()
                .unwrap_or_else(|| "null".into()),
            "jumpCorrectRoom" => {
                self.jumps.lock().push(a0.clone());
                let mut values = self.values.lock();
                values.insert("world.strFrame".into(), format!("\"{a0}\""));
                values.insert("world.strPad".into(), format!("\"{}\"", arg(&args, 1)));
                "null".into()
            }
            "callGameFunction0" if a0 == "world.cancelTarget" => {
                *self.target.lock() = None;
                "null".into()
            }
            "getMonsters" => {
                let all: Vec<String> = self.monsters.lock().iter().map(Mon::json).collect();
                format!("[{}]", all.join(","))
            }
            "availableMonsters" => {
                let cell = self.cell();
                let here: Vec<String> = self
                    .monsters
                    .lock()
                    .iter()
                    .filter(|m| m.cell == cell && m.hp > 0)
                    .map(Mon::json)
                    .collect();
                format!("[{}]", here.join(","))
            }
            "getTargetMonster" => {
                if let Some(bot) = self.watched.lock().upgrade()
                    && bot.skills.timer_running()
                    && !turu_bot::api::combat::stop_attacking(&bot)
                {
                    self.skills_ran_first
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let target = *self.target.lock();
                self.monsters
                    .lock()
                    .iter()
                    .find(|m| Some(m.map_id) == target && m.hp > 0)
                    .map_or_else(|| "{}".into(), Mon::json)
            }
            "attackMonsterID" => {
                let id: i64 = a0.parse::<f64>().unwrap_or(-1.0) as i64;
                self.hit(|m| m.map_id == id || m.id == id).to_string()
            }
            "attackMonsterName" => self
                .hit(|m| m.name.eq_ignore_ascii_case(a0.trim()))
                .to_string(),
            _ => "null".into(),
        })
    }
}

fn mon(id: i64, map_id: i64, name: &'static str, cell: &'static str) -> Mon {
    Mon {
        id,
        map_id,
        name,
        cell,
        hp: 100,
    }
}

fn new_bot(game: &Arc<FakeGame>) -> Arc<Bot> {
    crate::common::data_dir();
    let bot = Bot::new();
    bot.set_host(Some(game.clone() as Arc<dyn FlashHost>));
    *bot.options.write() = Default::default();
    bot.options.write().action_delay = 10;
    bot.options.write().hunt_delay = 10;
    bot
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Stops it and waits for its thread to finish.
fn stop(bot: &Arc<Bot>) {
    auto::stop(bot);
    wait_for("stopped", || !bot.auto.is_running());
}

#[test]
fn hunt_follows_the_target_across_cells() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "r2"),
        mon(5, 3, "Frogzard", "r2"),
        mon(5, 4, "Frogzard", "r3"),
    ]);
    *game.target.lock() = Some(1);
    let bot = new_bot(&game);

    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![]
    ));
    assert_eq!(bot.auto.mode(), Some(AutoMode::Hunt));
    assert!(!auto::start(
        &bot,
        AutoMode::Attack,
        None,
        "Base".into(),
        vec![]
    ));
    wait_for("every Frogzard dead", || {
        !game.alive(1) && !game.alive(3) && !game.alive(4)
    });
    stop(&bot);

    assert!(game.alive(2), "the Slime isn't hunted");
    let jumps = game.jumps.lock().clone();
    assert!(
        jumps.contains(&"r2".into()) && jumps.contains(&"r3".into()),
        "{jumps:?}"
    );
    assert!(
        !bot.options.read().infinite_range,
        "turned off again when stopped"
    );
    let logs = bot.logs.script.text();
    assert!(
        logs.contains("[Auto Hunt] Hunting for Frogzard"),
        "{logs:?}"
    );
    assert!(logs.contains("[Auto Hunt] Stopped"), "{logs:?}");
}

#[test]
fn hunt_takes_the_manual_map_ids_in_priority_order() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "r2"),
        mon(7, 3, "Bat", "r3"),
    ]);
    let bot = new_bot(&game);

    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![3, 1]
    ));
    wait_for("both dead", || !game.alive(3) && !game.alive(1));
    stop(&bot);

    assert_eq!(*game.kills.lock(), [3, 1]);
    assert!(game.alive(2));
    assert_eq!(game.jumps.lock().first().map(String::as_str), Some("r3"));
}

#[test]
fn hunt_without_a_target_hunts_every_monster_of_the_cell() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "Enter"),
        mon(5, 3, "Frogzard", "r2"),
        mon(6, 4, "Slime", "r3"),
        mon(7, 5, "Bat", "r4"),
    ]);
    let bot = new_bot(&game);

    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![]
    ));
    wait_for("every Frogzard and Slime dead", || {
        (1..=4).all(|id| !game.alive(id))
    });
    stop(&bot);

    assert!(game.alive(5), "the Bat wasn't in your cell");
    let logs = bot.logs.script.text();
    assert!(logs.contains("Hunting for Frogzard|Slime"), "{logs:?}");
}

#[test]
fn stop_ends_a_hunt_with_nothing_to_hunt() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "r2")]);
    let bot = new_bot(&game);

    // Nothing in your cell and no target: it waits for monsters to appear.
    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![]
    ));
    std::thread::sleep(Duration::from_millis(300));
    assert!(bot.auto.is_running());
    stop(&bot);
    assert_eq!(bot.auto.mode(), None);
    assert!(game.alive(1));

    // It can start again after a stop.
    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![1]
    ));
    wait_for("dead", || !game.alive(1));
    stop(&bot);
}

#[test]
fn attack_stays_in_the_cell_and_follows_the_priority() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "Enter"),
        mon(7, 3, "Bat", "r2"),
    ]);
    let bot = new_bot(&game);

    assert!(auto::start(
        &bot,
        AutoMode::Attack,
        None,
        "Base".into(),
        vec![2, 1]
    ));
    assert_eq!(bot.auto.mode(), Some(AutoMode::Attack));
    wait_for("both in the cell dead", || !game.alive(2) && !game.alive(1));
    stop(&bot);

    assert_eq!(*game.kills.lock(), [2, 1]);
    assert!(game.alive(3), "Auto Attack doesn't jump");
    assert!(game.jumps.lock().is_empty());
}

#[test]
fn parses_map_ids() {
    assert_eq!(auto::parse_map_ids("1, 2 3;x;4"), [1, 2, 3, 4]);
    assert!(auto::parse_map_ids("").is_empty());
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn post(url: &str, token: Option<&str>) -> (u16, serde_json::Value) {
    let mut request = crate::common::http().post(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().unwrap();
    let status = response.status().as_u16();
    (
        status,
        serde_json::from_str(&response.text().unwrap()).unwrap(),
    )
}

/// Army's Start/Stop Auto-Attack for All: the control API routes, as a launched client gets
/// them, and through `send_local`, as a tab does.
#[test]
fn control_api_starts_and_stops_auto_attack() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "Enter"),
    ]);
    let bot = new_bot(&game);
    let addr = turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), TOKEN).unwrap();
    let base = format!("http://{addr}");

    assert_eq!(post(&format!("{base}/auto/attack"), None).0, 401);
    assert_eq!(post(&format!("{base}/auto/stop"), None).0, 401);
    assert!(!bot.auto.is_running());

    let (status, body) = post(&format!("{base}/auto/attack?maps=2"), Some(TOKEN));
    assert_eq!(status, 200, "{body}");
    assert_eq!(bot.auto.mode(), Some(AutoMode::Attack));
    wait_for("Slime dead", || !game.alive(2));
    let (status, body) = post(&format!("{base}/auto/attack"), Some(TOKEN));
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("Auto Attack is running already"))
    );
    let (_, status_body) = turu_bot::control_api::local(&bot, false, "/status", &[]);
    assert_eq!(status_body["auto"], "Auto Attack");
    assert_eq!(
        turu_bot::monitor::sample(&bot, false).auto.as_deref(),
        Some("Auto Attack")
    );

    let (status, body) = post(&format!("{base}/auto/stop"), Some(TOKEN));
    assert_eq!(
        (status, &body["stopping"]),
        (200, &serde_json::json!("Auto Attack"))
    );
    wait_for("stopped", || !bot.auto.is_running());
    assert!(game.alive(1), "only the manual map ID was fought");
    let (_, status_body) = turu_bot::control_api::local(&bot, false, "/status", &[]);
    assert_eq!(status_body["auto"], serde_json::Value::Null);
    let wrong = crate::common::http()
        .get(format!("{base}/auto/stop"))
        .bearer_auth(TOKEN)
        .send()
        .unwrap();
    assert_eq!(wrong.status().as_u16(), 405);

    // A tab: the same routes without HTTP.
    use turu_bot::army::{Command, send_local};
    send_local(&bot, &Command::StartAutoAttack).unwrap();
    assert_eq!(bot.auto.mode(), Some(AutoMode::Attack));
    wait_for("Frogzard dead", || !game.alive(1));
    send_local(&bot, &Command::StopAuto).unwrap();
    wait_for("stopped", || !bot.auto.is_running());
    // Stopping when nothing runs is fine.
    send_local(&bot, &Command::StopAuto).unwrap();
}

/// `/auto/hunt` starts Auto Hunt, as the Auto popup's Auto Hunt button does.
#[test]
fn control_api_starts_auto_hunt() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "Enter"),
    ]);
    let bot = new_bot(&game);
    let (status, body) = turu_bot::control_api::local(&bot, true, "/auto/hunt?maps=2", &[]);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["auto"], "Auto Hunt");
    assert_eq!(bot.auto.mode(), Some(AutoMode::Hunt));
    wait_for("Slime dead", || !game.alive(2));
    let (status, _) = turu_bot::control_api::local(&bot, true, "/auto/attack", &[]);
    assert_eq!(status, 409, "one at a time");
    turu_bot::control_api::local(&bot, true, "/auto/stop", &[]);
    wait_for("stopped", || !bot.auto.is_running());
}

/// No Auto Attack while a script runs (the Auto popup greys it out): 409, and nothing starts.
#[test]
fn control_api_refuses_auto_attack_while_a_script_runs() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "Enter")]);
    let bot = new_bot(&game);
    let dir = std::env::temp_dir().join(format!("turu-test-auto-api-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("forever.ts");
    std::fs::write(
        &script,
        "import { bot } from \"turu\";\nexport default function main(): void { for (;;) bot.sleep(20); }\n",
    )
    .unwrap();
    bot.scripts.load(&script);
    turu_bot::script::start_silent(&bot).unwrap();
    wait_for("the script runs", || bot.scripts.is_running());

    let (status, body) = turu_bot::control_api::local(&bot, true, "/auto/attack", &[]);
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("a script is running"))
    );
    let refused = turu_bot::army::send_local(&bot, &turu_bot::army::Command::StartAutoAttack);
    assert_eq!(refused, Err("a script is running".into()));
    assert!(!bot.auto.is_running());
    // Stop Auto-Attack leaves the script alone.
    turu_bot::control_api::local(&bot, true, "/auto/stop", &[]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(bot.scripts.is_running());

    turu_bot::script::stop(&bot);
    wait_for("the script stopped", || !bot.scripts.is_running());
    assert!(game.alive(1));
    let _ = std::fs::remove_dir_all(&dir);
}

fn ct(bot: &Arc<Bot>, data: serde_json::Value) {
    let packet = serde_json::json!({ "params": { "type": "json", "dataObj": data } });
    bot.on_flash_call("pext", vec![packet.to_string().into()]);
}

/// `map_id` in `cell` is about to counter (as recorded).
fn warn_of_counter(bot: &Arc<Bot>, map_id: i64, cell: &str) {
    ct(
        bot,
        serde_json::json!({ "cmd": "ct", "anims": [{
            "cInf": format!("m:{map_id}"), "strFrame": cell,
            "msg": "<mon> prepares a counter attack!!"
        }] }),
    );
}

fn counter_fades(bot: &Arc<Bot>, map_id: i64) {
    ct(
        bot,
        serde_json::json!({ "cmd": "ct", "a": [{
            "cmd": "aura--", "tInf": format!("m:{map_id}"), "aura": { "nam": "Counter Attack" }
        }] }),
    );
}

/// Every way of hunting waits a counter attack out where it is, then hunts on.
#[test]
fn hunts_stay_in_the_cell_during_a_counter_attack() {
    for (target, map_ids) in [(Some(1), vec![]), (None, vec![]), (None, vec![1, 3])] {
        let game = FakeGame::new(vec![
            mon(5, 1, "Frogzard", "Enter"),
            mon(6, 2, "Slime", "Enter"),
            mon(5, 3, "Frogzard", "r2"),
        ]);
        *game.target.lock() = target;
        let bot = new_bot(&game);
        warn_of_counter(&bot, 1, "Enter");
        assert!(
            !turu_bot::api::combat::stop_attacking(&bot),
            "nothing fights"
        );

        let what = format!("target {target:?}, map IDs {map_ids:?}");
        assert!(auto::start(
            &bot,
            AutoMode::Hunt,
            None,
            "Base".into(),
            map_ids
        ));
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            game.kills.lock().is_empty(),
            "{what}: {:?}",
            game.kills.lock()
        );
        assert!(
            game.jumps.lock().is_empty(),
            "{what}: {:?}",
            game.jumps.lock()
        );

        counter_fades(&bot, 1);
        wait_for("both Frogzards dead", || !game.alive(1) && !game.alive(3));
        stop(&bot);
    }
}

/// The pause drops the target, which looks like the end of the fight: the hunt goes back to it.
#[test]
fn a_hunt_goes_back_to_the_monster_that_countered() {
    let game = FakeGame::new(vec![
        mon(5, 1, "Frogzard", "Enter"),
        mon(6, 2, "Slime", "Enter"),
        mon(5, 3, "Frogzard", "r2"),
    ]);
    game.tough.store(true, std::sync::atomic::Ordering::SeqCst);
    let bot = new_bot(&game);
    assert!(auto::start(
        &bot,
        AutoMode::Hunt,
        None,
        "Base".into(),
        vec![]
    ));
    wait_for("the fight in r2", || *game.target.lock() == Some(3));
    std::thread::sleep(Duration::from_millis(100));
    warn_of_counter(&bot, 3, "r2");
    wait_for("the target dropped", || game.target.lock().is_none());
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(*game.target.lock(), None);
    counter_fades(&bot, 3);
    wait_for("the fight again", || *game.target.lock() == Some(3));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(*game.jumps.lock(), ["r2"], "never left");
    stop(&bot);
}

#[test]
fn stopping_in_a_counter_attack_attacks_nothing_and_lets_go() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "Enter")]);
    let bot = new_bot(&game);
    warn_of_counter(&bot, 1, "Enter");
    assert!(auto::start(
        &bot,
        AutoMode::Attack,
        None,
        "Base".into(),
        vec![]
    ));
    wait_for("the pause", || turu_bot::api::combat::stop_attacking(&bot));
    stop(&bot);
    assert!(!turu_bot::api::combat::stop_attacking(&bot));
    std::thread::sleep(Duration::from_millis(100));
    assert!(game.alive(1), "{:?}", game.kills.lock());
}

#[test]
fn the_setting_off_attacks_through_a_counter() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "Enter")]);
    let bot = new_bot(&game);
    bot.settings.write().auto_anti_counter = false;
    // Even with the handler a script left on.
    turu_bot::api::combat::set_counter_attack(&bot, true);
    warn_of_counter(&bot, 1, "Enter");
    assert!(auto::start(
        &bot,
        AutoMode::Attack,
        None,
        "Base".into(),
        vec![1]
    ));
    wait_for("dead", || !game.alive(1));
    stop(&bot);
}

/// The skill timer mustn't cast into a counter attack while Auto still looks for its target.
#[test]
fn the_skills_start_once_the_pause_holds() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "Enter")]);
    *game.target.lock() = Some(1);
    let bot = new_bot(&game);
    *game.watched.lock() = Arc::downgrade(&bot);
    warn_of_counter(&bot, 1, "Enter");
    for mode in [AutoMode::Attack, AutoMode::Hunt] {
        *game.target.lock() = Some(1);
        assert!(auto::start(&bot, mode, None, "Base".into(), vec![]));
        wait_for("the skills", || bot.skills.timer_running());
        assert!(turu_bot::api::combat::stop_attacking(&bot));
        stop(&bot);
        assert!(
            !game
                .skills_ran_first
                .load(std::sync::atomic::Ordering::SeqCst),
            "{mode:?}"
        );
    }
}

/// With the handler an earlier script left on, the counter's end finds nobody fighting.
#[test]
fn a_counter_that_ends_after_auto_stopped_attacks_nothing() {
    let game = FakeGame::new(vec![mon(5, 1, "Frogzard", "Enter")]);
    game.tough.store(true, std::sync::atomic::Ordering::SeqCst);
    let bot = new_bot(&game);
    turu_bot::api::combat::set_counter_attack(&bot, true);
    assert!(auto::start(
        &bot,
        AutoMode::Attack,
        None,
        "Base".into(),
        vec![]
    ));
    wait_for("the fight", || *game.target.lock() == Some(1));
    warn_of_counter(&bot, 1, "Enter");
    wait_for("the target dropped", || game.target.lock().is_none());
    std::thread::sleep(Duration::from_millis(100));
    stop(&bot);
    counter_fades(&bot, 1);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(*game.target.lock(), None);
}
