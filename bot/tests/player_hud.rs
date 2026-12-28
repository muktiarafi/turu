//! The Player HUD's classes through the packets as the player reports them, and its reads of a fake
//! game when it is switched on in a room already entered (players made up).

use parking_lot::Mutex;
use std::sync::Arc;
use turu_bot::control::Topics;
use turu_bot::player_packets::Direction;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

/// What happens elsewhere (a packet, a switch) while the game answers a read.
type Meanwhile = Box<dyn FnOnce() + Send>;

/// Three players in the room; the game has your class and Moonfarer's, and not yet Astra's.
#[derive(Default)]
struct Game {
    /// Run once, as a path starting so is read.
    meanwhile: Mutex<Option<(&'static str, Meanwhile)>>,
    /// The paths read, but for the batches.
    read: Mutex<Vec<String>>,
}

impl FlashHost for Game {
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
        self.read.lock().push(path.to_owned());
        let due = self
            .meanwhile
            .lock()
            .take_if(|(start, _)| path.starts_with(*start));
        if let Some((_, run)) = due {
            run();
        }
        Ok(match path {
            "world.areaUsers" => r#"["questwalker", "moonfarer", "astra"]"#,
            "world.uoTree.questwalker.entID" => "70171",
            "world.uoTree.moonfarer.entID" => "70177",
            "world.uoTree.astra.entID" => "70186",
            p if p.starts_with("world.uoTree.") && p.ends_with(".strFrame") => "\"Enter\"",
            p if p.starts_with("world.uoTree.") && p.contains(".intHP") => "2000",
            "world.myAvatar.objData.strClassName" => "\"Legion Revenant\"",
            "world.avatars.70177.objData.strClassName" => "\"Lord of Order\"",
            _ => "null",
        }
        .into())
    }

    fn player_packets(&self) -> bool {
        true
    }
}

/// A session with the HUD switched on, in game.
fn hud_on() -> (Arc<Bot>, Arc<Game>) {
    crate::common::data_dir();
    let bot = Bot::new();
    let game = Arc::new(Game::default());
    bot.set_host(Some(game.clone()));
    bot.state.lock().username = Some("Questwalker".into());
    bot.settings.write().show_player_hud = true;
    (bot, game)
}

fn receive(bot: &Arc<Bot>, json: &str) {
    bot.on_socket(7, Direction::Received, json.as_bytes());
    bot.on_socket(7, Direction::Received, b"\0");
}

/// You and Moonfarer in a room, as the server says it when you enter.
const ROOM: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","strMapName":"battleon","strMapFileName":"battleon.swf","uoBranch":[
    {"uoName":"questwalker","entID":70171,"strFrame":"Enter","intHP":10,"intHPMax":20,"intState":1},
    {"uoName":"moonfarer","entID":70177,"strFrame":"Enter","intHP":10,"intHPMax":20,"intState":1}]}}}"#;

/// The players' classes, you first.
#[track_caller]
fn assert_classes(bot: &Bot, wanted: &[Option<&str>]) {
    let players = bot.vitals.snapshot().map(|r| r.players).unwrap_or_default();
    let got: Vec<_> = players.iter().map(|p| p.class.as_deref()).collect();
    assert_eq!(got, wanted);
}

#[test]
fn the_rooms_user_data_and_class_changes_say_the_classes() {
    let (bot, _) = hud_on();
    receive(&bot, ROOM);
    assert_classes(&bot, &[None, None]);
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","uid":70171,"strFrame":"Enter","data":{"strUsername":"Questwalker","strClassName":"Legion Revenant"}}}}"#,
    );
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserDatas","a":[{"uid":70177,"data":{"strUsername":"Moonfarer","strClassName":"StoneCrusher"}}]}}}"#,
    );
    assert_classes(&bot, &[Some("Legion Revenant"), Some("StoneCrusher")]);
    let mark = bot.control.mark();
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateClass","uid":70177,"sClassName":"Lord of Order","sClassCat":"C2","iCP":302500}}}"#,
    );
    assert_classes(&bot, &[Some("Legion Revenant"), Some("Lord of Order")]);
    assert!(
        bot.control.fired_since(&mark, Topics::ITEMS),
        "the waits for an equip still wake"
    );
}

#[test]
fn switched_on_in_a_room_it_reads_the_classes_from_the_avatars() {
    let (bot, _) = hud_on();
    bot.vitals.refresh(&bot).unwrap();
    // You, Astra (whose avatar has no data yet), Moonfarer.
    assert_classes(
        &bot,
        &[Some("Legion Revenant"), None, Some("Lord of Order")],
    );
    assert!(!bot.vitals.refresh_due(), "an unknown class isn't polled");
    // A later read doesn't put back what a packet changed.
    bot.vitals.on_class(70177, "ArchPaladin");
    bot.vitals.refresh(&bot).unwrap();
    assert_classes(&bot, &[Some("Legion Revenant"), None, Some("ArchPaladin")]);
}

/// The HUD switched on just before a room: the server gave your class at login and won't again.
#[test]
fn a_room_entered_without_your_class_looks_the_classes_up() {
    let (bot, game) = hud_on();
    receive(&bot, ROOM);
    assert!(bot.vitals.refresh_due());
    bot.vitals.refresh(&bot).unwrap();
    assert_classes(&bot, &[Some("Legion Revenant"), Some("Lord of Order")]);
    assert!(!bot.vitals.refresh_due());
    assert!(
        game.read.lock().iter().all(|p| p.ends_with("strClassName")),
        "the packet gave the room itself"
    );
    // The next room: yours is known, the others' come by packet.
    receive(&bot, ROOM);
    assert!(!bot.vitals.refresh_due());
}

#[test]
fn a_read_overtaken_by_the_switch_a_room_or_a_departure_is_dropped() {
    const CLASSES: &str = "world.myAvatar.";
    // Switched off as the classes, or the room, are read: nothing is left for the next time.
    for reading in [CLASSES, "world.uoTree."] {
        let (bot, game) = hud_on();
        let other = bot.clone();
        *game.meanwhile.lock() = Some((reading, Box::new(move || other.vitals.clear())));
        bot.vitals.refresh(&bot).unwrap();
        assert!(!bot.vitals.is_active(), "{reading}");
        receive(&bot, ROOM);
        assert_classes(&bot, &[None, None]);
    }
    // Another room, as the old one is read: the new one stays.
    let (bot, game) = hud_on();
    let other = bot.clone();
    *game.meanwhile.lock() = Some(("world.uoTree.", Box::new(move || receive(&other, ROOM))));
    bot.vitals.refresh(&bot).unwrap();
    assert_classes(&bot, &[None, None]);
    assert!(bot.vitals.refresh_due(), "its classes are still to look up");
    // Moonfarer leaves as the classes are read, and is back with another one.
    let (bot, game) = hud_on();
    receive(&bot, ROOM);
    let other = bot.clone();
    *game.meanwhile.lock() = Some((
        CLASSES,
        Box::new(move || other.vitals.on_leave("moonfarer")),
    ));
    bot.vitals.refresh(&bot).unwrap();
    assert_classes(&bot, &[Some("Legion Revenant")]);
    receive(
        &bot,
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"uotls","unm":"moonfarer","o":{"uoName":"moonfarer","entID":70177,"strFrame":"Enter","intHP":10,"intHPMax":20,"intState":1}}}}"#,
    );
    assert_classes(&bot, &[Some("Legion Revenant"), None]);
}
