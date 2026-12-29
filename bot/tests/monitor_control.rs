//! The web monitor's Control section (docs/MONITOR_CONTROL_PROPOSAL.md, M2) against a fake game:
//! the control API's routes for moving and fighting by hand, what a snapshot costs, and the same
//! through the monitor, on this computer's tab and on a machine that reports here.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};
use turu_bot::monitor::{Hub, Snapshot};
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

/// What the fake game holds.
struct World {
    logged_in: bool,
    /// Under `world`, as `getGameObject` walks it.
    world: Value,
    /// The skills still cooling down.
    cooling: Vec<i64>,
    /// What's attacked dies at once, so there's no target to see.
    fleeting: bool,
    /// The targeted monster's map ID.
    target: Option<i64>,
    calls: Vec<String>,
}

struct Game(Mutex<World>);

impl World {
    fn monsters(&self) -> Vec<Value> {
        self.world["monsters"].as_array().unwrap().clone()
    }

    fn in_cell(&self) -> Vec<Value> {
        let mut found = self.monsters();
        found.retain(|m| m["strFrame"] == self.world["strFrame"]);
        found
    }

    /// `Combat.as`'s `attack`: alive first, then the least HP. A dead one will do.
    fn attack(&mut self, matches: impl Fn(&Value) -> bool) -> String {
        let hp = |m: &Value| m["intHP"].as_i64().unwrap();
        let best = self
            .in_cell()
            .into_iter()
            .filter(matches)
            .min_by_key(|m| (hp(m) <= 0, hp(m), m["MonMapID"].as_i64()));
        self.target = best.as_ref().and_then(|m| m["MonMapID"].as_i64());
        if self.fleeting {
            self.target = None;
        }
        best.is_some().to_string()
    }

    fn target(&self) -> Value {
        self.monsters()
            .into_iter()
            .find(|m| m["MonMapID"].as_i64() == self.target && m["intHP"].as_i64() > Some(0))
            .unwrap_or(json!({}))
    }

    fn answer(&mut self, name: &str, args: &[FlashArg]) -> String {
        let text = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        match (name, text(0).as_str()) {
            ("isLoggedIn", _) => self.logged_in.to_string(),
            ("isNull", path) => self.walk(path).is_null().to_string(),
            ("getGameObjectS", "loginInfo.strUsername") => json!("Questwalker").to_string(),
            ("getGameObject", path) => self.walk(path).to_string(),
            ("selectArrayObjects", path) => {
                let items = self.walk(path);
                let field = text(1);
                let names = items.as_array().into_iter().flatten();
                Value::Array(names.map(|i| i[field.as_str()].clone()).collect()).to_string()
            }
            ("getMonsters", _) => Value::Array(self.monsters()).to_string(),
            ("availableMonsters", _) => Value::Array(self.in_cell()).to_string(),
            ("getTargetMonster", _) => self.target().to_string(),
            ("attackMonsterName", wanted) => {
                let wanted = wanted.to_lowercase();
                self.attack(|m| {
                    let name = m["strMonName"].as_str().unwrap().to_lowercase();
                    wanted == "*" || name.contains(&wanted)
                })
            }
            ("attackMonsterID", id) => {
                let id: i64 = id.parse().unwrap();
                self.attack(|m| m["MonMapID"] == id || m["MonID"] == id)
            }
            // `Combat.as`: whatever is off cooldown counts as used, target and mana or not.
            ("useSkill", slot) => (!self.cooling.contains(&slot.parse().unwrap())).to_string(),
            ("jumpCorrectRoom", cell) => {
                self.world["strFrame"] = json!(cell);
                self.world["strPad"] = json!(text(1));
                "null".into()
            }
            ("callGameFunction0", "world.cancelTarget") => {
                self.target = None;
                "null".into()
            }
            _ => "null".into(),
        }
    }

    fn walk(&self, path: &str) -> Value {
        let mut parts = path.split('.');
        if parts.next() != Some("world") {
            return Value::Null;
        }
        if let Some(leaf) = path.strip_prefix("world.myAvatar.target.dataLeaf.") {
            return self.target()[leaf].clone();
        }
        parts.fold(self.world.clone(), |at, part| match at.get(part) {
            Some(value) => value.clone(),
            None => Value::Null,
        })
    }
}

impl Game {
    /// Made with Questwalker in Battleon's first cell, with one of each kind of skill.
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(World {
            logged_in: true,
            world: json!({
                "strMapName": "battleon",
                "strAreaName": "battleon-4242",
                "strFrame": "Enter",
                "strPad": "Spawn",
                "areaUsers": ["Questwalker", "Duskwarden"],
                "map": { "currentScene": { "labels": [{ "name": "Enter" }, { "name": "r2" }] } },
                "monsters": [
                    { "MonID": 7, "MonMapID": 1, "strMonName": "Frogzard", "strFrame": "Enter", "intHP": 500, "intHPMax": 500, "intState": 1, "iLvl": 5 },
                    { "MonID": 8, "MonMapID": 2, "strMonName": "Slime", "strFrame": "Enter", "intHP": 0, "intHPMax": 100, "intState": 0, "iLvl": 1 },
                    { "MonID": 1, "MonMapID": 3, "strMonName": "Zard", "strFrame": "r2", "intHP": 90, "intHPMax": 100, "intState": 1, "iLvl": 2 }
                ],
                "actions": { "active": [
                    { "nam": "Auto Attack", "ref": "aa", "tgt": "h", "mp": -15, "cd": 1500, "isOK": true },
                    { "nam": "Dawn Strike", "ref": "a1", "tgt": "h", "mp": 10, "cd": 6000, "isOK": true },
                    { "nam": "Radiant Guard", "ref": "a2", "tgt": "s", "mp": 20, "cd": 8000, "isOK": true },
                    { "nam": "Sunfall", "ref": "a3", "tgt": "h", "mp": 90, "cd": 9000, "isOK": true },
                    { "nam": "Last Light", "ref": "a4", "tgt": "h", "mp": 5, "cd": 9000, "isOK": false },
                    { "nam": "Potions", "ref": "i1", "tgt": "f", "mp": 0, "cd": 60000, "isOK": true }
                ] },
                "myAvatar": {
                    "uid": 10,
                    "dataLeaf": { "intState": 1, "intHP": 2000, "intHPMax": 3000, "intMP": 50, "intMPMax": 100, "intLevel": 42 },
                    "objData": { "intGold": 1234, "intExp": 99 }
                }
            }),
            cooling: Vec::new(),
            fleeting: false,
            target: None,
            calls: Vec::new(),
        })))
    }

    fn edit(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.0.lock());
    }

    /// The calls made by `act`.
    fn calls_of(&self, act: impl FnOnce()) -> Vec<String> {
        self.0.lock().calls.clear();
        act();
        std::mem::take(&mut self.0.lock().calls)
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let first = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            Some(FlashArg::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        // What the bot's own threads ask meanwhile isn't what a test asked for.
        const ITS_OWN: [&str; 6] = [
            "ScriptInterface",
            "Turu Gear",
            "Turu Startup",
            "Turu Monitor",
            "Butler Broadcast",
            "Butler Orders",
        ];
        let asks = std::thread::current();
        if !asks.name().is_some_and(|name| ITS_OWN.contains(&name)) {
            self.0.lock().calls.push(format!("{name} {first}"));
        }
        let single = |n: &str, a: Vec<FlashArg>| self.0.lock().answer(n, &a);
        if let Some(answer) = turu_bot::testing::batched(name, &args, single) {
            return Ok(answer);
        }
        Ok(self.0.lock().answer(name, &args))
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A bot in game, with a data folder of its own.
fn playing() -> (Arc<Bot>, Arc<Game>) {
    crate::common::data_dir();
    let root = std::env::temp_dir().join(format!(
        "turu-test-control-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root });
    // What a move waits after its packet.
    bot.options.write().action_delay = 0;
    let game = Game::new();
    bot.set_host(Some(game.clone()));
    bot.state.lock().game_loaded = true;
    (bot, game)
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The control API of a bot in game, asked over HTTP.
struct Api {
    bot: Arc<Bot>,
    game: Arc<Game>,
    base: String,
}

impl Api {
    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn start() -> Self {
        let (bot, game) = playing();
        let any = "127.0.0.1:0".parse().unwrap();
        let addr = turu_bot::control_api::start(&bot, any, Self::TOKEN).unwrap();
        let base = format!("http://{addr}");
        Self { bot, game, base }
    }

    fn ask(&self, post: bool, route: &str) -> (u16, Value) {
        let url = format!("{}{route}", self.base);
        let client = crate::common::http();
        let request = if post {
            client.post(url)
        } else {
            client.get(url)
        };
        let response = request
            .timeout(Duration::from_secs(60))
            .bearer_auth(Self::TOKEN)
            .send()
            .unwrap();
        let status = response.status().as_u16();
        let text = response.text().unwrap();
        (status, serde_json::from_str(&text).unwrap())
    }

    fn post(&self, route: &str) -> Value {
        let (status, reply) = self.ask(true, route);
        assert_eq!(status, 200, "{route}: {reply}");
        reply
    }

    /// The code of a POST that's refused as `status`.
    fn refused(&self, status: u16, route: &str) -> String {
        let (got, reply) = self.ask(true, route);
        assert_eq!(got, status, "{route}: {reply}");
        reply["code"].as_str().unwrap().to_owned()
    }
}

/// Every route of the Control section answers 409 when not logged in, after its own checks of
/// what it was asked.
#[test]
fn the_routes_need_a_login() {
    let api = Api::start();
    api.game.edit(|w| w.logged_in = false);
    // What was read a moment ago is kept that long.
    eventually("logout", || {
        !turu_bot::api::player::logged_in(&api.bot).unwrap()
    });
    for route in [
        "/map/jump?cell=r2",
        "/player/goto?name=Duskwarden",
        "/player/rest",
        "/combat/attack",
        "/combat/cancel-target",
        "/combat/exit",
        "/skills/use?index=1",
    ] {
        let calls = api.game.calls_of(|| {
            assert_eq!(api.refused(409, route), "not_logged_in", "{route}");
        });
        assert!(calls.iter().all(|c| c == "snapshot "), "{route}: {calls:?}");
    }
    for route in ["/map", "/skills/bar"] {
        let (status, reply) = api.ask(false, route);
        assert_eq!(
            (status, &reply["code"]),
            (409, &json!("not_logged_in")),
            "{route}"
        );
    }
}

#[test]
fn jumps_to_a_cell() {
    let api = Api::start();
    assert_eq!(
        api.post("/map/jump?cell=r2"),
        json!({ "map": "battleon", "cell": "r2", "pad": "Left" })
    );
    assert_eq!(
        api.post("/map/jump?cell=r2&pad=Right"),
        json!({ "map": "battleon", "cell": "r2", "pad": "Right" })
    );
    assert_eq!(api.post("/map/jump?cell=Enter")["pad"], "Spawn");

    assert_eq!(api.refused(400, "/map/jump"), "missing_parameter");
    assert_eq!(api.refused(400, "/map/jump?cell="), "missing_parameter");
    let long = "r".repeat(65);
    let calls = api.game.calls_of(|| {
        for bad in ["r2%25Left", "r2%0A", "r2%00", "%20", long.as_str()] {
            for route in [
                format!("/map/jump?cell={bad}"),
                format!("/map/jump?cell=r2&pad={bad}"),
            ] {
                assert_eq!(api.refused(400, &route), "invalid_parameter", "{route}");
            }
        }
    });
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn rests_and_leaves_combat() {
    let api = Api::start();
    let calls = api.game.calls_of(|| {
        let here = json!({ "map": "battleon", "cell": "Enter", "pad": "Spawn" });
        assert_eq!(api.post("/player/rest"), here);
    });
    let rest = "callGameFunction0 world.rest".to_owned();
    assert!(calls.contains(&rest), "{calls:?}");

    // Out of combat there's nothing to leave.
    let calls = api.game.calls_of(|| {
        assert_eq!(api.post("/combat/exit")["inCombat"], false);
    });
    assert!(!calls.iter().any(|c| c.starts_with("jump")), "{calls:?}");

    api.game.edit(|w| {
        w.world["myAvatar"]["dataLeaf"]["intState"] = json!(2);
        w.target = Some(1);
    });
    // What was read a moment ago counts for 100 ms.
    std::thread::sleep(Duration::from_millis(150));
    let reply = api.post("/combat/exit");
    // The fake's fight never ends, and the answer says so.
    assert_eq!(
        reply,
        json!({ "map": "battleon", "cell": "Enter", "pad": "Spawn", "inCombat": true })
    );
    assert_eq!(api.game.0.lock().target, None);
}

#[test]
fn attacks_one_monster_or_says_why_not() {
    let api = Api::start();
    let frogzard = json!({ "attacked": true, "target": {
        "id": 7, "mapId": 1, "name": "Frogzard", "level": 5, "hp": 500, "maxHp": 500, "alive": true
    } });
    for route in [
        "/combat/attack",
        "/combat/attack?monster=*",
        "/combat/attack?monster=frog",
        "/combat/attack?monster=1",
    ] {
        api.game.edit(|w| w.target = None);
        assert_eq!(api.post(route), frogzard, "{route}");
        assert_eq!(api.game.0.lock().target, Some(1), "{route}");
    }

    // Several map IDs: the first alive here, whatever the page last saw (2 is dead, 3 elsewhere).
    for maps in ["2,1", "3,2,1", "1"] {
        api.game.edit(|w| w.target = None);
        let route = format!("/combat/attack?maps={maps}");
        assert_eq!(api.post(&route), frogzard, "{maps}");
    }
    for bad in ["x", ","] {
        let route = format!("/combat/attack?maps={bad}");
        assert_eq!(api.refused(400, &route), "invalid_parameter", "{bad}");
    }
    for (maps, reason, message) in [
        ("2,3", "monster_dead", "Slime is dead right now"),
        (
            "3,9",
            "no_monster",
            "None of those monsters is in this cell",
        ),
        ("3", "no_monster", "Monster 3 isn't in this cell"),
    ] {
        assert_eq!(
            api.post(&format!("/combat/attack?maps={maps}")),
            json!({ "attacked": false, "reason": reason, "message": message })
        );
    }

    // The host takes 1 for a monster ID too, and picks the one with less HP: the answer names it.
    api.game.edit(|w| {
        w.world["monsters"][2]["strFrame"] = json!("Enter");
    });
    let picked = api.post("/combat/attack?monster=1");
    assert_eq!(picked["target"]["name"], "Zard", "{picked}");
    api.game.edit(|w| {
        w.world["monsters"][2]["strFrame"] = json!("r2");
        w.target = None;
    });

    // One that died as it was attacked: which one that was isn't known, so none is named.
    api.game.edit(|w| w.fleeting = true);
    for route in ["/combat/attack", "/combat/attack?maps=2,1"] {
        assert_eq!(
            api.post(route),
            json!({ "attacked": false, "reason": "monster_dead", "message": "The monster was gone before the attack reached it" }),
            "{route}"
        );
    }
    api.game.edit(|w| w.fleeting = false);

    // Nothing is sent to the game for one that can't be attacked.
    let not = |monster: &str, reason: &str, message: &str| {
        let calls = api.game.calls_of(|| {
            assert_eq!(
                api.post(&format!("/combat/attack?monster={monster}")),
                json!({ "attacked": false, "reason": reason, "message": message })
            );
        });
        assert!(!calls.iter().any(|c| c.starts_with("attack")), "{calls:?}");
    };
    not("Slime", "monster_dead", "Slime is dead right now");
    not("2", "monster_dead", "Slime is dead right now");
    // In another cell.
    not("3", "no_monster", "Monster 3 isn't in this cell");
    not("Dragon", "no_monster", "There's no Dragon in this cell");
    // A number is a map ID: Frogzard's monster ID is none here.
    not("7", "no_monster", "Monster 7 isn't in this cell");
    turu_bot::api::combat::set_stop_attacking(&api.bot, true);
    not(
        "*",
        "held",
        "Attacks are on hold: the monster is countering, or the script stopped them",
    );
    turu_bot::api::combat::set_stop_attacking(&api.bot, false);
    let hp = |hp: i64| {
        api.game
            .edit(|w| w.world["monsters"][0]["intHP"] = json!(hp))
    };
    hp(0);
    not(
        "*",
        "monster_dead",
        "Every monster in this cell is dead right now",
    );
    hp(500);
    api.game.edit(|w| w.world["strFrame"] = json!("r9"));
    not("*", "no_monster", "There's no monster in this cell");
    api.game
        .edit(|w| w.world["myAvatar"]["dataLeaf"]["intState"] = json!(0));
    not("*", "dead", "The character is dead");
    api.game.edit(|w| w.world["myAvatar"] = Value::Null);
    not("*", "loading", "The game is still loading");

    let long = "x".repeat(65);
    for bad in ["a%25b", "a%0Ab", "%20", long.as_str()] {
        assert_eq!(
            api.refused(400, &format!("/combat/attack?monster={bad}")),
            "invalid_parameter",
            "{bad}"
        );
    }
}

#[test]
fn cancels_the_target() {
    let api = Api::start();
    api.post("/combat/attack");
    let calls = api.game.calls_of(|| {
        assert_eq!(api.post("/combat/cancel-target"), json!({ "target": null }));
    });
    for cancelled in ["world.cancelAutoAttack", "world.cancelTarget"] {
        assert!(
            calls.contains(&format!("callGameFunction0 {cancelled}")),
            "{calls:?}"
        );
    }
    assert_eq!(api.game.0.lock().target, None);
}

#[test]
fn lists_the_skill_bar() {
    let api = Api::start();
    let mut bar = Value::Null;
    let calls = api.game.calls_of(|| bar = api.ask(false, "/skills/bar").1);
    // The login check and the bar.
    assert!(calls.len() <= 2, "{calls:?}");
    let empty = |slot: i64| json!({ "slot": slot, "empty": true, "name": "", "mana": 0, "cooldown": 0, "usable": false });
    assert_eq!(
        bar,
        json!({ "slots": [
            { "slot": 1, "empty": false, "name": "Dawn Strike", "mana": 10, "cooldown": 6000, "usable": true, "target": "hostile" },
            { "slot": 2, "empty": false, "name": "Radiant Guard", "mana": 20, "cooldown": 8000, "usable": true, "target": "self" },
            { "slot": 3, "empty": false, "name": "Sunfall", "mana": 90, "cooldown": 9000, "usable": true, "target": "hostile" },
            { "slot": 4, "empty": false, "name": "Last Light", "mana": 5, "cooldown": 9000, "usable": false, "target": "hostile" },
            // The game's stand-in while no potion is equipped.
            empty(5),
        ] })
    );

    // A potion equipped, as the game (its skill's `id`) and the Flashless host have it; a bar
    // that's shorter, or not there yet.
    let fifth = |skill: Value| {
        api.game
            .edit(|w| w.world["actions"]["active"][5] = skill.clone());
        let bar = api.ask(false, "/skills/bar").1;
        (
            bar["slots"][4]["empty"].clone(),
            bar["slots"][4]["name"].clone(),
        )
    };
    assert_eq!(
        fifth(json!({ "nam": "Potions", "ref": "i1", "id": 517, "tgt": "h" })),
        (json!(false), json!("Potions"))
    );
    assert_eq!(
        fifth(json!({ "sName": "Dusk Tonic", "ref": "i1", "sArg1": "99", "tgt": "s" })),
        (json!(false), json!("Dusk Tonic"))
    );
    assert_eq!(fifth(Value::Null), (json!(true), json!("")));
    for active in [json!([null, null]), Value::Null] {
        api.game
            .edit(|w| w.world["actions"]["active"] = active.clone());
        let bar = api.ask(false, "/skills/bar").1;
        assert_eq!(
            bar,
            json!({ "slots": (1..=5).map(empty).collect::<Vec<_>>() })
        );
    }
}

/// The agent fights by hand through the same routes, each press one of its changes.
#[test]
fn the_agent_fights_by_hand_on_its_budget() {
    use turu_bot::agent::Scope;
    let (bot, game) = playing();
    std::fs::write(
        bot.paths.agent_config_file(),
        json!({ "actionsPerMinute": 3 }).to_string(),
    )
    .unwrap();
    let agent = |post: bool, route: &str| {
        turu_bot::control_api::local_as(&bot, Scope::Agent, post, route, b"")
    };
    assert_eq!(
        agent(true, "/combat/attack?monster=frog").1["attacked"],
        true
    );
    assert_eq!(game.0.lock().target, Some(1));
    assert_eq!(agent(true, "/skills/use?index=1").1["used"], true);
    assert_eq!(agent(true, "/combat/cancel-target").0, 200);
    assert_eq!(game.0.lock().target, None);
    let (status, reply) = agent(true, "/skills/use?index=1");
    assert_eq!((status, &reply["code"]), (429, &json!("rate_limited")));
    // Looking at the bar isn't a change.
    let (status, bar) = agent(false, "/skills/bar");
    assert_eq!((status, bar["slots"].as_array().unwrap().len()), (200, 5));
}

#[test]
fn uses_a_skill_or_says_why_not() {
    let api = Api::start();
    for bad in [
        "?index=0",
        "?index=6",
        "?index=-1",
        "?index=x",
        "?index=1.5",
    ] {
        let route = format!("/skills/use{bad}");
        assert_eq!(api.refused(400, &route), "invalid_parameter", "{bad}");
    }
    for missing in ["", "?index="] {
        let route = format!("/skills/use{missing}");
        assert_eq!(api.refused(400, &route), "missing_parameter", "{missing}");
    }

    let used = |slot: i64, name: &str| {
        let calls = api.game.calls_of(|| {
            assert_eq!(
                api.post(&format!("/skills/use?index={slot}")),
                json!({ "slot": slot, "name": name, "used": true })
            );
        });
        // Nothing a skill used by hand needs is read on its own.
        let expected = ["snapshot ", "getMany ", &format!("useSkill {slot}")];
        assert_eq!(calls, expected, "{slot}");
    };
    let not = |slot: i64, name: &str, reason: &str, message: &str| {
        let calls = api.game.calls_of(|| {
            assert_eq!(
                api.post(&format!("/skills/use?index={slot}")),
                json!({ "slot": slot, "name": name, "used": false, "reason": reason, "message": message })
            );
        });
        // Only the cooldown is the game's to tell.
        let asked = calls.iter().any(|c| c.starts_with("useSkill"));
        assert_eq!(asked, reason == "not_ready", "{calls:?}");
    };

    // Without a target: one for yourself goes, one for a monster doesn't.
    used(2, "Radiant Guard");
    not(1, "Dawn Strike", "no_target", "No target");
    not(5, "", "empty_slot", "There's no skill in slot 5");
    api.bot.options.write().attack_without_target = true;
    used(1, "Dawn Strike");
    api.bot.options.write().attack_without_target = false;
    // A dead target is none.
    api.game.edit(|w| w.target = Some(2));
    not(1, "Dawn Strike", "no_target", "No target");
    api.game.edit(|w| w.target = Some(1));
    used(1, "Dawn Strike");

    not(3, "Sunfall", "no_mana", "Not enough mana");
    // 90 at half the cost is 45 of the 50 there are.
    api.game
        .edit(|w| w.world["myAvatar"]["dataLeaf"]["sta"] = json!({ "$cmc": 0.5 }));
    used(3, "Sunfall");
    not(
        4,
        "Last Light",
        "unavailable",
        "Last Light can't be used right now",
    );
    // A lock on it, with `isOK` still true: the game would refuse without a word.
    for lock in ["lock", "skillLock"] {
        api.game
            .edit(|w| w.world["actions"]["active"][2][lock] = json!(true));
        not(
            2,
            "Radiant Guard",
            "unavailable",
            "Radiant Guard can't be used right now",
        );
        assert_eq!(
            api.ask(false, "/skills/bar").1["slots"][1]["usable"],
            json!(false)
        );
        api.game
            .edit(|w| w.world["actions"]["active"][2][lock] = json!(false));
    }
    api.game.edit(|w| w.cooling = vec![2]);
    not(
        2,
        "Radiant Guard",
        "not_ready",
        "Radiant Guard isn't ready yet",
    );
    // A skill the game says nothing of but its name is tried, with a target.
    api.game
        .edit(|w| w.world["actions"]["active"][1] = json!({ "nam": "Dawn Strike" }));
    used(1, "Dawn Strike");

    api.game
        .edit(|w| w.world["myAvatar"]["dataLeaf"]["intState"] = json!(0));
    not(2, "Radiant Guard", "dead", "The character is dead");
    api.game.edit(|w| w.world["myAvatar"] = Value::Null);
    not(2, "Radiant Guard", "loading", "The game is still loading");
}

/// Two switches pressed at once are both kept.
#[test]
fn options_set_at_once_are_all_kept() {
    let (bot, _game) = playing();
    let set = |name: &str, on: bool| {
        let body = json!({ name: on }).to_string();
        let reply = turu_bot::control_api::local(&bot, true, "/game/options", body.as_bytes());
        assert_eq!((reply.0, &reply.1[name]), (200, &json!(on)));
    };
    for round in 0..200 {
        let on = round % 2 == 0;
        std::thread::scope(|scope| {
            for name in ["lagKiller", "hidePlayers", "disableFx", "magnetise"] {
                let set = &set;
                scope.spawn(move || set(name, on));
            }
        });
        let o = bot.opts().clone();
        assert_eq!(
            [o.lag_killer, o.hide_players, o.disable_fx, o.magnetise],
            [on; 4],
            "round {round}"
        );
    }
}

/// A snapshot says whether the bot fights and what it hasn't picked up for no call more.
#[test]
fn a_snapshot_costs_no_more_calls_than_before() {
    let (bot, game) = playing();
    // The calls a snapshot took before it said either (2026-12-20).
    let before = 21;
    let mut snapshot = Snapshot::default();
    let calls = game.calls_of(|| snapshot = Snapshot::read(&bot));
    assert!(!snapshot.in_combat && snapshot.pending_drops == 0);
    assert!(calls.len() <= before, "{calls:#?}");

    game.edit(|w| w.world["myAvatar"]["dataLeaf"]["intState"] = json!(2));
    for id in [100, 101] {
        let item = json!({ "ItemID": id, "sName": format!("Dusk Shard {id}"), "iQty": 3 });
        let item = serde_json::from_value(item).unwrap();
        bot.state.lock().drops.insert(id, item);
    }
    let calls = game.calls_of(|| snapshot = Snapshot::read(&bot));
    assert!(snapshot.playing() && snapshot.in_combat);
    assert_eq!(snapshot.pending_drops, 2);
    assert!(calls.len() <= before, "{calls:#?}");
    let sent = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        (&sent["inCombat"], &sent["pendingDrops"]),
        (&json!(true), &json!(2))
    );
    // One from a Turu before this reads as neither.
    let older: Snapshot = serde_json::from_value(json!({ "name": "Questwalker" })).unwrap();
    assert!(!older.in_combat && older.pending_drops == 0);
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

/// The page's request for a bot.
fn ask(base: &str, bot: &str, post: bool, route: &str, body: &str) -> (u16, Value) {
    let id = bot.replace(':', "%3A").replace(' ', "%20");
    let url = format!("{base}/api/bots/{id}{route}");
    let request = if post {
        crate::common::http()
            .post(url)
            .header(reqwest::header::ORIGIN, base)
            .body(body.to_owned())
    } else {
        crate::common::http().get(url)
    };
    let response = request.timeout(Duration::from_secs(60)).send().unwrap();
    let status = response.status().as_u16();
    let text = response.text().unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// The Control section's reads, which pass with control off too.
fn reads(base: &str, bot: &str) {
    let (status, map) = ask(base, bot, false, "/map", "");
    assert_eq!((status, &map["cells"]), (200, &json!(["Enter", "r2"])));
    assert_eq!(map["monsters"][0]["monsters"][0]["name"], "Frogzard");
    let (status, bar) = ask(base, bot, false, "/skills/bar", "");
    assert_eq!(
        (status, &bar["slots"][0]["name"]),
        (200, &json!("Dawn Strike"))
    );
    let (status, options) = ask(base, bot, false, "/game/options", "");
    assert_eq!((status, &options["walkSpeed"]), (200, &json!(8)));
    for refused in ["/map?items=1", "/map?%69tems=1", "/skills", "/character"] {
        assert_eq!(ask(base, bot, false, refused, "").0, 404, "{refused}");
    }
}

/// Each of the section's commands, with what the page sends.
const COMMANDS: [(&str, &str); 9] = [
    ("/map/jump?cell=r2&pad=Left", ""),
    ("/map/jump?cell=Enter", ""),
    ("/player/goto?name=Duskwarden", ""),
    ("/player/rest", ""),
    ("/combat/attack?monster=1", ""),
    ("/skills/use?index=1", ""),
    ("/combat/cancel-target", ""),
    ("/combat/exit", ""),
    ("/game/options", r#"{"lagKiller":true,"walkSpeed":12}"#),
];

/// All of them done on `bot` through the monitor at `base`, and what a monitor may not do.
fn controls(base: &str, id: &str, bot: &Bot) {
    for (route, body) in COMMANDS {
        let (status, reply) = ask(base, id, true, route, body);
        assert_eq!(status, 200, "{route}: {reply}");
        match route {
            "/combat/attack?monster=1" => assert_eq!(reply["target"]["name"], "Frogzard"),
            "/skills/use?index=1" => assert_eq!(reply["used"], true),
            "/combat/cancel-target" => assert_eq!(reply, json!({ "target": null })),
            "/game/options" => assert_eq!(reply["walkSpeed"], 12),
            _ => assert_eq!(reply["map"], "battleon", "{route}"),
        }
    }
    assert!(bot.opts().lag_killer);
    assert_eq!(bot.opts().walk_speed, 12);

    // A skill that isn't used is no failure: the reason comes through.
    let (status, reply) = ask(base, id, true, "/skills/use?index=1", "");
    assert_eq!((status, &reply["reason"]), (200, &json!("no_target")));
    assert_eq!(ask(base, id, true, "/skills/use?index=6", "").0, 400);

    let server = bot.opts().relogin_server.clone();
    for body in [
        "",
        "{}",
        r#"{"reloginServer":"Yorumi"}"#,
        r#"{"lagKiller":false,"reloginServer":"Yorumi"}"#,
        r#"{"walkSpeed":0}"#,
        r#"{"setFps":241}"#,
    ] {
        assert_eq!(ask(base, id, true, "/game/options", body).0, 404, "{body}");
    }
    assert!(bot.opts().lag_killer);
    assert_eq!(bot.opts().relogin_server, server);
    for route in ["/call", "/snippet", "/script/run-source", "/hunt"] {
        assert_eq!(ask(base, id, true, route, "{}").0, 404, "{route}");
    }
}

#[test]
fn controls_a_bot_of_this_computer() {
    let (bot, _game) = playing();
    let (_server, base) = serve(&bot, true);
    reads(&base, "tab:0");
    controls(&base, "tab:0", &bot);

    // Auto Hunt, on the monsters the page names.
    let (status, reply) = ask(&base, "tab:0", true, "/auto/hunt?maps=1", "");
    assert_eq!(
        (status, &reply["auto"]),
        (200, &json!("Auto Hunt")),
        "{reply}"
    );
    let (status, reply) = ask(&base, "tab:0", true, "/auto/hunt?maps=1", "");
    assert_eq!((status, &reply["code"]), (409, &json!("auto_refused")));
    assert_eq!(ask(&base, "tab:0", true, "/auto/stop", "").0, 200);
    eventually("end of Auto Hunt", || bot.auto.mode().is_none());
}

#[test]
fn shows_but_does_not_move_a_bot_without_allow_control() {
    let (bot, game) = playing();
    let (_server, base) = serve(&bot, false);
    reads(&base, "tab:0");
    for (route, body) in COMMANDS {
        assert_eq!(ask(&base, "tab:0", true, route, body).0, 403, "{route}");
    }
    assert!(!bot.opts().lag_killer);
    assert_eq!(game.0.lock().world["strFrame"], "Enter");
}

/// The same from a machine that reports here, through its next report; with Accept Commands off
/// it's read and nothing more.
#[test]
fn controls_a_bot_of_another_machine() {
    let (here, _) = playing();
    let (_server, base) = serve(&here, true);
    for accept in [true, false] {
        let (bot, game) = playing();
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
        let instance = turu_bot::monitor::push::instance();
        let id = format!("remote:{machine}:{instance}:tab:0");
        eventually("the remote tab", || ask(&base, &id, false, "", "").0 == 200);
        let said = ask(&base, &id, false, "", "").1["capabilities"].clone();
        assert_eq!(said["commands"], accept);
        for feature in ["goto", "fight", "gameOptions"] {
            let features = said["features"].as_array().unwrap();
            assert!(features.contains(&json!(feature)), "{feature}");
        }
        reads(&base, &id);
        if accept {
            controls(&base, &id, &bot);
            continue;
        }
        for (route, body) in COMMANDS {
            assert_eq!(ask(&base, &id, true, route, body).0, 403, "{route}");
        }
        assert!(!bot.opts().lag_killer);
        assert_eq!(game.0.lock().world["strFrame"], "Enter");
    }
    assert!(!here.opts().lag_killer);
}
