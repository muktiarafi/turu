//! map / combat / kill / monsters / options against a fake turu.swf.

use crate::common;

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use turu_bot::api::{NameOrId, kill, map, monsters, options, quests};
use turu_bot::models::Monster;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// A logged-in, alive player in `battleon`. `getGameObject` reads `values` (missing paths
/// are null), and a few callbacks change them like the game would.
#[derive(Default)]
struct FakeGame {
    values: Mutex<HashMap<String, String>>,
    calls: Mutex<Vec<(String, Vec<FlashArg>)>>,
}

impl FakeGame {
    fn new() -> Arc<Self> {
        let game = Self::default();
        for (path, value) in [
            ("world", "{}"),
            ("world.myAvatar", "{}"),
            ("world.myAvatar.dataLeaf.intState", "1"),
            ("world.myAvatar.items", "[{\"ItemID\":1}]"),
            ("world.mapLoadInProgress", "false"),
            ("world.strMapName", "\"battleon\""),
            ("world.strFrame", "\"Enter\""),
            ("world.strPad", "\"Spawn\""),
            ("world.curRoom", "5"),
            ("world.lock.tfer", "{\"ts\":0,\"cd\":1000}"),
            ("loginInfo.strUsername", "\"Hero\""),
            ("getTargetMonster", "{}"),
            (
                "availableMonsters",
                r#"[{"MonID":5,"MonMapID":3,"strMonName":"Frogzard","strFrame":"Enter","intHP":100,"intHPMax":100,"intState":1}]"#,
            ),
        ] {
            game.set(path, value);
        }
        Arc::new(game)
    }

    fn set(&self, path: &str, raw: &str) {
        self.values.lock().insert(path.to_owned(), raw.to_owned());
    }

    fn get(&self, path: &str) -> String {
        self.values
            .lock()
            .get(path)
            .cloned()
            .unwrap_or_else(|| "null".into())
    }

    fn calls_to(&self, name: &str) -> Vec<Vec<FlashArg>> {
        self.calls
            .lock()
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, a)| a.clone())
            .collect()
    }

    fn packets(&self) -> Vec<String> {
        self.calls_to("callGameFunction")
            .into_iter()
            .filter(|a| a.first() == Some(&FlashArg::String("sfc.sendString".into())))
            .filter_map(|a| match a.get(1) {
                Some(FlashArg::String(s)) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
}

fn arg(args: &[FlashArg], i: usize) -> String {
    match args.get(i) {
        Some(FlashArg::String(s)) => s.clone(),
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
        self.calls.lock().push((name.to_owned(), args.clone()));
        let a0 = arg(&args, 0);
        Ok(match name {
            "isLoggedIn" => "true".into(),
            "isNull" => (!self.values.lock().contains_key(&a0)).to_string(),
            "getGameObject" | "getGameObjectS" => {
                let whole = [
                    ("world.myAvatar.items", self.get("world.myAvatar.items")),
                    ("world.questTree", self.get("world.questTree")),
                ];
                common::sub_path(&a0, &whole).unwrap_or_else(|| self.get(&a0))
            }
            "callGameFunction0" if a0 == "world.myAvatar.pMC.artLoaded" => "true".into(),
            "callGameFunction0" if a0 == "world.cHandle.isPending" => self.get(&a0),
            "callGameFunction0" if a0 == "world.cHandle.cancel" => {
                self.set("world.cHandle.isPending", "false");
                "null".into()
            }
            "callGameFunction" if a0 == "sfc.sendString" => {
                // %xt%zm%cmd%room%tfer%user%map%cell%pad%
                let packet = arg(&args, 1);
                let parts: Vec<&str> = packet.split('%').collect();
                if parts.get(5) == Some(&"tfer") {
                    let map = parts[7].split('-').next().unwrap_or_default();
                    self.set("world.strMapName", &format!("\"{map}\""));
                }
                "null".into()
            }
            "jumpCorrectRoom" => {
                self.set("world.strFrame", &format!("\"{a0}\""));
                self.set("world.strPad", &format!("\"{}\"", arg(&args, 1)));
                "null".into()
            }
            "attackMonsterName" | "attackMonsterID" => "true".into(),
            "getTargetMonster" | "availableMonsters" | "getMonsters" => self.get(name),
            _ => "null".into(),
        })
    }
}

fn new_bot(game: &Arc<FakeGame>) -> Arc<Bot> {
    crate::common::data_dir();
    let bot = Bot::new();
    bot.set_host(Some(game.clone() as Arc<dyn FlashHost>));
    *bot.options.write() = Default::default();
    bot.options.write().action_delay = 10;
    bot
}

#[test]
fn private_room_names() {
    assert_eq!(map::private_room_name("battleon", false, 4242), "battleon");
    assert_eq!(
        map::private_room_name("battleon", true, 4242),
        "battleon-4242"
    );
    assert_eq!(
        map::private_room_name("battleon", true, 0),
        "battleon-100000"
    );
    assert_eq!(
        map::private_room_name("battleon-7", true, 4242),
        "battleon-7"
    );
    assert_eq!(
        map::private_room_name("battleon-1e9", false, -1),
        "battleon-100000"
    );
}

#[test]
fn join_uses_a_private_room_and_jumps() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.private_rooms = true;
        o.private_number = 4242;
    }
    map::join(&bot, "Yulgar", "Room", "Left", false, true).unwrap();

    assert_eq!(
        game.packets(),
        ["%xt%zm%cmd%5%tfer%Hero%Yulgar-4242%Room%Left%"]
    );
    let jumps = game.calls_to("jumpCorrectRoom");
    assert_eq!(jumps.len(), 1);
    assert_eq!(arg(&jumps[0], 0), "Room");
    assert_eq!(bot.state.lock().last_map.as_deref(), Some("Yulgar"));
}

#[test]
fn update_quest_with_a_slot_sends_the_client_packet() {
    // VibeSkua `UpdateQuest(value, slot)`, as DragonOfTime calls it.
    let game = FakeGame::new();
    let bot = new_bot(&game);
    quests::update_quest_slot(&bot, 9, 159).unwrap();

    let sent = game.calls_to("sendClientPacket");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        arg(&sent[0], 0),
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":9,"iIndex":159}}}"#
    );
    assert_eq!(arg(&sent[0], 1), "json");
}

#[test]
fn join_skips_the_current_map() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    map::join(&bot, "battleon", "Enter", "Spawn", false, true).unwrap();
    // In any case.
    map::join(&bot, "BattleOn", "Enter", "Spawn", false, true).unwrap();
    assert!(game.packets().is_empty());
}

#[test]
fn kill_attacks_by_name_or_map_id_until_no_target() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    kill::monster(&bot, NameOrId::Name("frogzard")).unwrap();
    kill::monster(&bot, NameOrId::Id(3)).unwrap();
    assert_eq!(arg(&game.calls_to("attackMonsterName")[0], 0), "frogzard");
    assert_eq!(game.calls_to("attackMonsterID")[0], [FlashArg::Number(3.0)]);
    assert!(!game.calls_to("getTargetMonster").is_empty());
    assert!(monsters::exists(&bot, NameOrId::Name("*")).unwrap());
    assert!(monsters::exists(&bot, NameOrId::Id(5)).unwrap());
    assert!(!monsters::exists(&bot, NameOrId::Name("Slime")).unwrap());
}

#[test]
fn living_monster_cells() {
    let mon = |id, map_id, name: &str, cell: &str, hp| Monster {
        id,
        map_id,
        name: name.into(),
        cell: cell.into(),
        hp,
        max_hp: 100,
        state: if hp > 0 { 1 } else { 0 },
        ..Default::default()
    };
    let all = [
        mon(1, 1, "Frogzard", "r2", 100),
        mon(1, 2, "Frogzard", "r3", 0),
        mon(1, 3, "Big Frogzard", "r4", 100),
        mon(2, 4, "Slime", "r2", 100),
        mon(2, 5, "Slime", "r5", 100),
    ];
    assert_eq!(
        monsters::living_cells_in(&all, NameOrId::Name("frogzard")),
        ["r2"]
    );
    // Resolved to MonID 1: every monster of that type.
    assert_eq!(
        monsters::living_data_leaf_cells_in(&all, NameOrId::Name("Frogzard")),
        ["r2", "r4"]
    );
    assert_eq!(
        monsters::living_data_leaf_cells_in(&all, NameOrId::Name("*")),
        ["r2", "r4", "r5"]
    );
    assert_eq!(
        monsters::living_cells_in(&all, NameOrId::Id(2)),
        ["r2", "r5"]
    );
}

#[test]
fn options_send_toggles_once_and_repeat_ticks() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let strings = |names: &[&str]| -> Vec<Vec<FlashArg>> {
        names
            .iter()
            .map(|n| vec![FlashArg::String((*n).into())])
            .collect()
    };
    let speeds = |game: &FakeGame| -> Vec<FlashArg> {
        game.calls_to("keepWalkSpeed")
            .into_iter()
            .map(|a| a[0].clone())
            .collect()
    };
    {
        let mut o = bot.options.write();
        o.hide_players = true;
        o.lag_killer = true;
        o.walk_speed = 12;
        o.magnetise = true;
        o.aggro_monsters = true;
        o.aggro_all_monsters = true;
    }
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    // What VibeSkua re-applies on every pass, turu.swf keeps applied: each asked once.
    assert_eq!(
        game.calls_to("modEnable"),
        strings(&[
            "LagKiller",
            "HidePlayers",
            "Magnetise",
            "AggroMonsters",
            "AggroAllMonsters",
            "UntargetLite"
        ])
    );
    assert!(game.calls_to("modDisable").is_empty());
    assert!(game.calls_to("killLag").is_empty());
    assert!(game.calls_to("magnetize").is_empty());
    let aggro_calls = game
        .calls_to("callGameFunction")
        .into_iter()
        .chain(game.calls_to("callGameFunction0"))
        .filter(|a| arg(a, 0).contains("aggro") || arg(a, 0).starts_with("sfc."))
        .count();
    assert_eq!(aggro_calls, 0);
    assert_eq!(speeds(&game), [FlashArg::Number(12.0)]);
    assert!(
        game.calls_to("setGameObject")
            .iter()
            .all(|a| arg(a, 0) != "world.WALKSPEED")
    );

    {
        let mut o = bot.options.write();
        o.hide_players = false;
        o.lag_killer = false;
        o.walk_speed = 8;
        o.magnetise = false;
        o.aggro_monsters = false;
        o.aggro_all_monsters = false;
    }
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(
        game.calls_to("modDisable"),
        strings(&[
            "LagKiller",
            "HidePlayers",
            "Magnetise",
            "AggroMonsters",
            "AggroAllMonsters"
        ])
    );
    assert_eq!(
        speeds(&game),
        [FlashArg::Number(12.0), FlashArg::Number(8.0)]
    );

    // On, a relogin, and turned off before its first pass: the SWF, which outlived the login,
    // is still told, once.
    {
        let mut o = bot.options.write();
        o.aggro_all_monsters = true;
        o.walk_speed = 15;
    }
    options::apply(&bot).unwrap();
    bot.state.lock().reset_session();
    {
        let mut o = bot.options.write();
        o.aggro_all_monsters = false;
        o.walk_speed = 8;
    }
    options::apply(&bot).unwrap();
    bot.state.lock().reset_session();
    options::apply(&bot).unwrap();
    let aggro_offs = game
        .calls_to("modDisable")
        .iter()
        .filter(|a| arg(a, 0) == "AggroAllMonsters")
        .count();
    assert_eq!(aggro_offs, 2);
    assert_eq!(speeds(&game).last(), Some(&FlashArg::Number(8.0)));
    assert_eq!(speeds(&game).len(), 4);
}

/// Out of game (the login screen), the module is switched alone, so it can mask the login
/// fields; in game the pass knows it was sent.
#[test]
fn streamer_mode_reaches_the_login_screen() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let streamer = |calls: Vec<Vec<FlashArg>>| {
        calls
            .into_iter()
            .filter(|a| arg(a, 0) == "StreamerMode")
            .count()
    };
    bot.options.write().streamer_mode = true;
    options::apply_out_of_game(&bot).unwrap();
    options::apply_out_of_game(&bot).unwrap();
    assert_eq!(streamer(game.calls_to("modEnable")), 1);
    assert!(
        !game
            .calls_to("modEnable")
            .iter()
            .any(|a| arg(a, 0) == "HidePlayers"),
        "nothing else out of game"
    );
    options::apply(&bot).unwrap();
    assert_eq!(streamer(game.calls_to("modEnable")), 1, "not again in game");
    bot.options.write().streamer_mode = false;
    options::apply_out_of_game(&bot).unwrap();
    assert_eq!(streamer(game.calls_to("modDisable")), 1);
}

#[test]
fn out_of_game_restores_fps_after_hidden_tab_disconnect() {
    let game = FakeGame::new();
    game.set("stage.frameRate", "30");
    let bot = new_bot(&game);

    // Hidden while in game drops stage.frameRate to 2 FPS.
    bot.state.lock().hidden_tab = true;
    options::apply(&bot).unwrap();
    assert_eq!(frame_rates(&game), vec![2.into()]);

    // Tab drops to login screen and returns to foreground: apply_out_of_game restores 30 FPS,
    // even if a session reset cleared `options_applied` meanwhile.
    bot.state.lock().reset_session();
    bot.state.lock().hidden_tab = false;
    options::apply_out_of_game(&bot).unwrap();
    assert_eq!(frame_rates(&game), vec![2.into(), 30.into()]);
}

#[test]
fn streamer_mode_is_turu_swfs_module_and_gives_custom_names_back() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let streamer = |calls: Vec<Vec<FlashArg>>| {
        calls
            .into_iter()
            .filter(|a| arg(a, 0) == "StreamerMode")
            .count()
    };
    let name_sets = |game: &FakeGame| -> Vec<FlashArg> {
        game.calls_to("setGameObject")
            .into_iter()
            .filter(|a| arg(a, 0) == "world.myAvatar.pMC.pname.ti.text")
            .map(|a| a[1].clone())
            .collect()
    };
    {
        let mut o = bot.options.write();
        o.streamer_mode = true;
        o.custom_name = "Custom".into();
    }
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    // Hide Players comes with it; turu.swf keeps the names covered (one call, not one a pass),
    // over the custom name.
    assert_eq!(streamer(game.calls_to("modEnable")), 1);
    assert!(
        game.calls_to("modEnable")
            .iter()
            .any(|a| arg(a, 0) == "HidePlayers")
    );
    assert!(name_sets(&game).is_empty());

    // Off: the module gives the names back, Hide Players goes as it was, and the custom name
    // applies again.
    bot.options.write().streamer_mode = false;
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(
        game.calls_to("modDisable"),
        [
            [FlashArg::String("HidePlayers".into())],
            [FlashArg::String("StreamerMode".into())]
        ]
    );
    assert_eq!(
        name_sets(&game).last(),
        Some(&FlashArg::String("Custom".into()))
    );

    // On, a relogin, and turned off before the first pass: the SWF, which outlived the login,
    // is still told.
    bot.options.write().streamer_mode = true;
    options::apply(&bot).unwrap();
    bot.state.lock().reset_session();
    bot.options.write().streamer_mode = false;
    options::apply(&bot).unwrap();
    assert_eq!(streamer(game.calls_to("modDisable")), 2);
    // And not again once it knows.
    bot.state.lock().reset_session();
    options::apply(&bot).unwrap();
    assert_eq!(streamer(game.calls_to("modDisable")), 2);
}

/// Skip Cutscenes is turu.swf's to keep applied: it takes a cutscene's overlay off, shows the
/// world again unless Lag Killer hides it, and cancels a cutscene the game is waiting to show
/// (lichwar's intro). The engine only switches it, on a change.
#[test]
fn skip_cutscenes_is_switched_in_turu_swf() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let switched = |game: &FakeGame, call: &str| -> usize {
        game.calls_to(call)
            .iter()
            .filter(|a| arg(a, 0) == "SkipCutscenes")
            .count()
    };
    bot.options.write().skip_cutscenes = true;
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(switched(&game, "modEnable"), 1, "once");
    assert!(game.calls_to("skipCutscenes").is_empty(), "the SWF skips");
    assert!(
        game.calls_to("callGameFunction0")
            .iter()
            .all(|a| arg(a, 0) != "world.cHandle.isPending"),
        "and cancels, not the engine"
    );
    bot.options.write().skip_cutscenes = false;
    options::apply(&bot).unwrap();
    assert_eq!(switched(&game, "modDisable"), 1);
}

#[test]
fn a_stopping_script_shows_the_world() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    options::apply(&bot).unwrap();
    // A stopping script shows the world even when Lag Killer was never on: the module is
    // turned off once.
    assert!(game.calls_to("modDisable").is_empty());
    bot.state.lock().options_applied.restore_world();
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(
        game.calls_to("modDisable"),
        [[FlashArg::String("LagKiller".into())]]
    );
}

/// The frame rates the bot set on the stage.
fn frame_rates(game: &FakeGame) -> Vec<FlashArg> {
    game.calls_to("setGameObject")
        .into_iter()
        .filter(|a| arg(a, 0) == "stage.frameRate")
        .map(|a| a[1].clone())
        .collect()
}

#[test]
fn set_fps_zero_leaves_the_game_frame_rate_alone() {
    let game = FakeGame::new();
    game.set("stage.frameRate", "40");
    let bot = new_bot(&game);
    options::apply(&bot).unwrap();
    assert!(frame_rates(&game).is_empty());

    // Headless Mode drops to 2 and gives back the rate the game had.
    bot.options.write().headless_mode = true;
    options::apply(&bot).unwrap();
    bot.options.write().headless_mode = false;
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(
        frame_rates(&game),
        [FlashArg::Number(2.0), FlashArg::Number(40.0)]
    );

    // A Set FPS above 0 is forced once.
    bot.options.write().set_fps = 30;
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(frame_rates(&game).last(), Some(&FlashArg::Number(30.0)));
    assert_eq!(frame_rates(&game).len(), 3);
}

#[test]
fn hidden_tabs_slow_down_and_come_back() {
    let game = FakeGame::new();
    game.set("stage.frameRate", "24");
    game.set("stage.quality", "\"MEDIUM\"");
    let bot = new_bot(&game);
    options::apply(&bot).unwrap();

    // VibeSkua's tabbed host: a hidden tab runs at 2 FPS. Its quality stays (it isn't drawn).
    bot.state.lock().hidden_tab = true;
    options::apply(&bot).unwrap();
    options::apply(&bot).unwrap();
    assert_eq!(frame_rates(&game), [FlashArg::Number(2.0)]);
    assert!(qualities(&game).is_empty());

    // Headless Mode while hidden only lowers the quality; shown again, the tab stays slowed by
    // it.
    bot.options.write().headless_mode = true;
    options::apply(&bot).unwrap();
    bot.state.lock().hidden_tab = false;
    options::apply(&bot).unwrap();
    assert_eq!(frame_rates(&game), [FlashArg::Number(2.0)]);
    assert_eq!(qualities(&game), ["LOW"]);

    // Neither: the rate and quality from before.
    bot.options.write().headless_mode = false;
    options::apply(&bot).unwrap();
    assert_eq!(
        frame_rates(&game),
        [FlashArg::Number(2.0), FlashArg::Number(24.0)]
    );
    assert_eq!(qualities(&game), ["LOW", "MEDIUM"]);
}

fn qualities(game: &FakeGame) -> Vec<String> {
    game.calls_to("setGameObject")
        .into_iter()
        .filter(|a| arg(a, 0) == "stage.quality")
        .map(|a| arg(&a, 1))
        .collect()
}

#[test]
fn options_skip_flash_calls_when_unchanged() {
    let game = FakeGame::new();
    game.set("stage.frameRate", "24");
    let bot = new_bot(&game);

    // First pass needs to run (UntargetLite + initial fields).
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    // Steady-state second pass must make zero Flash calls (not even player::playing).
    let calls_before = game.calls.lock().len();
    options::apply(&bot).unwrap();
    assert_eq!(game.calls.lock().len(), calls_before);

    // Streamer Mode on: custom_name/custom_guild stay unapplied while masked, so steady-state
    // must still settle to needs_apply == false even if custom_name/custom_guild change.
    bot.options.write().streamer_mode = true;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));
    {
        let mut o = bot.options.write();
        o.custom_name = "Questwalker".into();
        o.custom_guild = "Turu".into();
    }
    assert!(!options::needs_apply(&bot));
    let calls_before = game.calls.lock().len();
    options::apply(&bot).unwrap();
    assert_eq!(game.calls.lock().len(), calls_before);

    // Turning Streamer Mode off restores custom names and settles again.
    bot.options.write().streamer_mode = false;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));
    assert!(
        game.calls_to("setGameObject")
            .iter()
            .any(|a| arg(a, 0) == "world.myAvatar.pMC.pname.tg.text" && arg(a, 1) == "Turu")
    );

    // Headless Mode on: settles to needs_apply == false with zero Flash calls on repeat.
    bot.options.write().headless_mode = true;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));
    let calls_before = game.calls.lock().len();
    options::apply(&bot).unwrap();
    assert_eq!(game.calls.lock().len(), calls_before);
    bot.options.write().headless_mode = false;
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    // Changing hidden_tab, set_fps, walk_speed, or restore_world wakes needs_apply.
    bot.state.lock().hidden_tab = true;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    bot.state.lock().hidden_tab = false;
    bot.options.write().set_fps = 60;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    bot.options.write().walk_speed = 12;
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    bot.state.lock().options_applied.restore_world();
    assert!(options::needs_apply(&bot));
    options::apply(&bot).unwrap();
    assert!(!options::needs_apply(&bot));

    // Fresh login while not yet playing (!alive): early return must leave needs_apply == true so
    // the next pass retries once playing.
    let loading_game = FakeGame::new();
    loading_game.set("world.myAvatar.dataLeaf.intState", "0");
    let loading_bot = new_bot(&loading_game);
    assert!(options::needs_apply(&loading_bot));
    options::apply(&loading_bot).unwrap();
    assert!(loading_game.calls_to("modEnable").is_empty());
    assert!(options::needs_apply(&loading_bot));
    loading_game.set("world.myAvatar.dataLeaf.intState", "1");
    std::thread::sleep(std::time::Duration::from_millis(120));
    options::apply(&loading_bot).unwrap();
    assert!(!options::needs_apply(&loading_bot));

    // Out-of-game steady state makes zero Flash calls.
    bot.state.lock().reset_session();
    let calls_before = game.calls.lock().len();
    options::apply_out_of_game(&bot).unwrap();
    assert_eq!(game.calls.lock().len(), calls_before);
}
