//! The Monster HUD through the packets as the player reports them, and its reads of a fake game
//! for what they don't say: Ultra Gramiel's room (players made up), the boss and its two Grace
//! Crystals, which the HUD pairs, calls Left and Right by where they stand, and times once one
//! breaks.

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::monster_hud::{CellView, FocusView, GroupState};
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

#[derive(Default)]
struct Game {
    calls: Mutex<Vec<String>>,
    /// Crystal 3 died before the HUD was switched on, and the game writes its IDs as strings.
    late: bool,
}

impl FlashHost for Game {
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
        Ok(match (name, first.as_str()) {
            ("getMonsters", _) if self.late => r#"[
                {"MonID": 9002, "MonMapID": 2, "strMonName": "Grace Crystal", "strFrame": "Boss",
                 "intHP": 120, "intHPMax": 400, "intState": 2},
                {"MonID": 9002, "MonMapID": 3, "strMonName": "Grace Crystal", "strFrame": "Boss",
                 "intHP": 0, "intHPMax": 400, "intState": 0}]"#
                .into(),
            ("selectArrayObjects", "world.monsters") if self.late => r#"["1", "2", "3"]"#.into(),
            ("getMonsters", _) => r#"[
                {"MonID": 9001, "MonMapID": 1, "strMonName": "Gramiel the Graceful", "strFrame": "Boss",
                 "intHP": 7500000, "intHPMax": 7500000, "intState": 1},
                {"MonID": 9002, "MonMapID": 2, "strMonName": "Grace Crystal", "strFrame": "Boss",
                 "intHP": 380, "intHPMax": 400, "intState": 2},
                {"MonID": 9002, "MonMapID": 3, "strMonName": "Grace Crystal", "strFrame": "Boss",
                 "intHP": 400, "intHPMax": 400, "intState": 1}]"#
                .into(),
            ("getGameObject", "world.strFrame") => "\"Boss\"".into(),
            ("selectArrayObjects", "world.monsters") => "[1, 2, 3]".into(),
            ("getGameObject", "world.monsters.1.pMC.x") => "640".into(),
            ("getGameObject", "world.monsters.2.pMC.x") => "310".into(),
            _ => "null".into(),
        })
    }

    fn player_packets(&self) -> bool {
        true
    }
}

fn bot() -> (Arc<Bot>, Arc<Game>) {
    bot_with(Game::default())
}

fn bot_with(game: Game) -> (Arc<Bot>, Arc<Game>) {
    crate::common::data_dir();
    let game = Arc::new(game);
    let bot = Bot::new();
    bot.set_host(Some(game.clone()));
    bot.state.lock().username = Some("Questwalker".into());
    turu_bot::monster_hud::set_shown(&bot, true);
    (bot, game)
}

fn receive(bot: &Arc<Bot>, json: &str) {
    bot.on_socket(7, Direction::Received, json.as_bytes());
    bot.on_socket(7, Direction::Received, b"\0");
}

fn send(bot: &Arc<Bot>, packet: &str) {
    bot.on_socket(7, Direction::Sent, packet.as_bytes());
    bot.on_socket(7, Direction::Sent, b"\0");
}

/// The HUD's view once `ready` holds (packets are handled off this thread), else the last one.
fn view_when(bot: &Bot, ready: impl Fn(&Option<CellView>) -> bool) -> Option<CellView> {
    let start = Instant::now();
    loop {
        let view = bot.monster_hud.snapshot(Instant::now());
        if ready(&view) || start.elapsed() > Duration::from_secs(2) {
            return view;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const ROOM: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","strMapName":"ultragramiel","strMapFileName":"ultragramiel.swf",
    "monmap":[{"MonMapID":1,"MonID":9001,"strFrame":"Boss"},{"MonMapID":2,"MonID":9002,"strFrame":"Boss"},
              {"MonMapID":3,"MonID":9002,"strFrame":"Boss"}],
    "mondef":[{"MonID":9001,"strMonName":"Gramiel the Graceful"},{"MonID":9002,"strMonName":"Grace Crystal"}],
    "monBranch":[{"MonMapID":1,"intHP":7500000,"intHPMax":7500000,"intState":1},
                 {"MonMapID":2,"intHP":400,"intHPMax":400,"intState":1},
                 {"MonMapID":3,"intHP":400,"intHPMax":400,"intState":1}],
    "uoBranch":[{"uoName":"questwalker","strUsername":"Questwalker","strFrame":"Enter","entID":70171}]}}}"#;

#[test]
fn packets_keep_the_crystals_gap_and_time_the_first_break() {
    let (bot, _) = bot();
    receive(&bot, ROOM);
    // You walk in to the fight.
    send(&bot, "%xt%zm%moveToCell%1%Boss%Left%");
    let view = view_when(&bot, |v| v.as_ref().is_some_and(|v| v.rows.len() == 3)).unwrap();
    assert_eq!(view.groups.len(), 1);
    send(&bot, "%xt%zm%gar%1%177%aa>m:3%wvz%");
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"2":{"intHP":290},"3":{"intHP":256,"intState":2}}}}}"#,
    );
    let view = view_when(&bot, |v| {
        v.as_ref()
            .is_some_and(|v| matches!(v.groups[0].state, GroupState::Gap { gap: 34, .. }))
    })
    .unwrap();
    assert_eq!(
        view.groups[0].state,
        GroupState::Gap {
            gap: 34,
            wide: true,
            higher: Some(2)
        }
    );
    assert!(view.rows[2].target);

    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0,"intState":0}}}}}"#,
    );
    let view = view_when(&bot, |v| v.as_ref().is_some_and(|v| v.alive == 2)).unwrap();
    assert!(matches!(
        view.groups[0].state,
        GroupState::Broke { ago: Some(_) }
    ));
}

/// Taunts reach the HUD from `ct`, `cb` and an aura packet sent alone, with Target Auras off.
#[test]
fn a_taunt_shows_on_its_crystal_with_target_auras_off() {
    let (bot, _) = bot();
    assert!(!bot.target_auras.is_active());
    receive(&bot, ROOM);
    send(&bot, "%xt%zm%moveToCell%1%Boss%Left%");
    let focus = |ready: fn(&[Option<FocusView>]) -> bool| {
        let rows = |v: &Option<CellView>| -> Vec<Option<FocusView>> {
            v.iter().flat_map(|v| &v.rows).map(|r| r.focus).collect()
        };
        let view = view_when(&bot, |v| {
            let rows = rows(v);
            rows.len() == 3 && ready(&rows)
        });
        let rows = rows(&view);
        assert!(rows.len() == 3 && ready(&rows), "{rows:?}");
    };
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"2":{"intHP":390,"intState":2}},"a":[{"cmd":"aura+","tInf":"m:2","cInf":"p:70171","auras":[{"nam":"Focus","dur":6,"t":"s"}]}]}}}"#,
    );
    focus(|f| matches!(f, [None, Some(FocusView::On { time: Some(_) }), None]));
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"cb","m":{"3":{"intState":2}},"a":[{"cmd":"aura+","tInf":"m:3","cInf":"p:70171","auras":[{"nam":"Focus","dur":6,"t":"s"}]}]}}}"#,
    );
    focus(|f| matches!(f[2], Some(FocusView::On { .. })));
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"aura-","tInf":"m:2","aura":{"nam":"Focus"}}}}"#,
    );
    focus(|f| {
        matches!(
            f,
            [
                None,
                Some(FocusView::Off { .. }),
                Some(FocusView::On { .. })
            ]
        )
    });
}

#[test]
fn switched_on_in_the_room_it_reads_the_monsters_and_where_the_crystals_stand() {
    let (bot, game) = bot();
    assert!(bot.monster_hud.refresh_due());
    bot.monster_hud.refresh(&bot).unwrap();
    let view = bot.monster_hud.snapshot(Instant::now()).unwrap();
    assert_eq!(view.cell, "Boss");
    let tags: Vec<_> = view.rows.iter().map(|r| r.tag.as_deref()).collect();
    assert_eq!(tags, [None, Some("Right"), Some("Left")]);
    assert_eq!(
        view.groups[0].state,
        GroupState::Gap {
            gap: 20,
            wide: false,
            higher: Some(3)
        }
    );
    assert!(!bot.monster_hud.refresh_due());
    // The boss has no pair: only the crystals' places were read.
    let calls = game.calls.lock();
    assert!(
        calls
            .iter()
            .any(|c| c == "getGameObject world.monsters.2.pMC.x")
    );
    assert!(
        !calls
            .iter()
            .any(|c| c == "getGameObject world.monsters.0.pMC.x")
    );
}

#[test]
fn a_wipe_brings_the_crystals_back_by_string_mtls() {
    let (bot, _) = bot();
    receive(&bot, ROOM);
    send(&bot, "%xt%zm%moveToCell%1%Boss%Left%");
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"2":{"intHP":0,"intState":0},"3":{"intHP":0,"intState":0}}}}}"#,
    );
    let view = view_when(&bot, |v| v.as_ref().is_some_and(|v| v.alive == 1)).unwrap();
    assert_eq!(view.groups[0].state, GroupState::Down);
    receive(&bot, "%xt%mtls%-1%2%intHP:400,intState:1%");
    receive(&bot, "%xt%mtls%-1%3%intState:1%");
    let view = view_when(&bot, |v| v.as_ref().is_some_and(|v| v.alive == 3)).unwrap();
    assert_eq!(view.alive, 3);
    assert_eq!(view.rows[2].hp, Some(400));
}

#[test]
fn a_crystal_dead_before_the_hud_has_no_made_up_time_and_string_ids_still_place() {
    let (bot, _) = bot_with(Game {
        late: true,
        ..Game::default()
    });
    bot.monster_hud.refresh(&bot).unwrap();
    let view = bot.monster_hud.snapshot(Instant::now()).unwrap();
    assert_eq!(view.groups[0].state, GroupState::Broke { ago: None });
    let tags: Vec<_> = view.rows.iter().map(|r| r.tag.as_deref()).collect();
    assert_eq!(tags, [Some("Right"), Some("Left")]);
}
