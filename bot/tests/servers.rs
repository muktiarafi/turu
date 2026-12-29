//! `bot.servers` and auto-relogin against a fake turu.swf whose login screen and servers work.

use parking_lot::Mutex;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use turu_bot::api::servers::{self, Preferences};
use turu_bot::events::BotEvent;
use turu_bot::models::Server;
use turu_bot::{Bot, FlashArg, FlashHost, HostError};

fn server(name: &str, ip: &str) -> Server {
    Server {
        name: name.into(),
        ip: ip.into(),
        port: 5588,
        online: true,
        player_count: 10,
        max_players: 1000,
        ..Default::default()
    }
}

fn names(servers: &[Server]) -> Vec<&str> {
    servers.iter().map(|s| s.name.as_str()).collect()
}

const PREFS: Preferences = Preferences {
    any: false,
    relogin_server: "Twilly",
    last_ip: "1.1.1.1",
    fallback: true,
};

#[test]
fn candidates_skip_unusable_servers_once_per_name() {
    let mut offline = server("Artix", "1.1.1.1");
    offline.online = false;
    let mut full = server("Galanoth", "2.2.2.2");
    full.player_count = 1000;
    let mut member = server("Gravelyn", "3.3.3.3");
    member.upgrade = true;
    let cached = [
        offline,
        full,
        member.clone(),
        server("Class Test Realm", "4.4.4.4"),
        server("Twilly", "5.5.5.5"),
    ];
    let listed = [server("twilly", "5.5.5.5"), server("Safiria", "6.6.6.6")];

    let free = servers::relogin_candidates(&cached, &listed, true);
    assert_eq!(names(&free), ["Twilly", "Safiria"]);
    let members = servers::relogin_candidates(&cached, &listed, false);
    // A member gets into a full server.
    assert_eq!(
        names(&members),
        ["Galanoth", "Gravelyn", "Twilly", "Safiria"]
    );
    assert_eq!(
        servers::blacklist_reason(&member, true),
        Some("member-only")
    );
}

#[test]
fn selection_prefers_the_requested_server_then_relogin_server() {
    let candidates = [
        server("Artix", "1.1.1.1"),
        server("Twilly", "2.2.2.2"),
        server("Safiria", "3.3.3.3"),
    ];
    let pick = |preferred| {
        servers::select_server(&candidates, preferred, None, &PREFS)
            .unwrap()
            .name
    };
    assert_eq!(pick(Some("safiria")), "Safiria");
    assert_eq!(pick(None), "Twilly");
    assert_eq!(pick(Some("Nowhere")), "Twilly");

    let any = Preferences { any: true, ..PREFS };
    let other = servers::select_server(&candidates, None, None, &any).unwrap();
    assert_eq!(other.name, "Twilly", "AutoReloginAny skips the last IP");
    assert_eq!(servers::select_server(&[], None, None, &PREFS), None);
}

#[test]
fn without_fallback_selection_keeps_the_chosen_servers() {
    let candidates = [server("Artix", "1.1.1.1"), server("Safiria", "3.3.3.3")];
    let strict = Preferences {
        fallback: false,
        ..PREFS
    };
    let mut attempted = HashSet::from(["safiria".to_owned()]);
    let pick = servers::select_server(&candidates, Some("Safiria"), Some(&mut attempted), &strict);
    assert_eq!(
        pick.unwrap().name,
        "Safiria",
        "tried again after a failed attempt"
    );
    assert_eq!(
        servers::select_server(&candidates, None, None, &strict),
        None,
        "Twilly isn't listed: wait instead of taking the first server"
    );
    assert_eq!(
        servers::select_server(&candidates, None, None, &PREFS)
            .unwrap()
            .name,
        "Artix"
    );
}

#[test]
fn selection_tries_each_server_then_starts_over() {
    let candidates = [server("Artix", "1.1.1.1"), server("Twilly", "2.2.2.2")];
    let mut attempted = HashSet::new();
    let mut picks = Vec::new();
    for _ in 0..3 {
        let s = servers::select_server(&candidates, Some("Artix"), Some(&mut attempted), &PREFS)
            .unwrap();
        attempted.insert(s.name.to_lowercase());
        picks.push(s.name);
    }
    assert_eq!(picks, ["Artix", "Twilly", "Artix"]);
}

#[test]
fn server_reads_game_and_script_names() {
    let game: Server = serde_json::from_value(json!({
        "sName": "Twilly", "sIP": "2.2.2.2", "iPort": "5588", "bOnline": "1",
        "iCount": 12, "iMax": 1000, "bUpg": 0, "sLang": "en", "iChat": 2, "iLevel": 0
    }))
    .unwrap();
    assert!(game.online && !game.upgrade);
    assert_eq!((game.port, game.player_count), (5588, 12));
    let script: Server = serde_json::from_value(serde_json::to_value(&game).unwrap()).unwrap();
    assert_eq!(script, game);
    let back: serde_json::Value = serde_json::from_str(&game.to_game_json()).unwrap();
    assert_eq!(back["sIP"], "2.2.2.2");
    assert_eq!(back["bOnline"], 1);
}

/// The game, logged in on Artix. `login` shows the server list; `clickServer`,
/// `connectToServer` and `connectTo` log in; logging out and disconnecting leave the world.
#[derive(Default)]
struct FakeGame {
    values: Mutex<HashMap<String, String>>,
    calls: Mutex<Vec<(String, Vec<FlashArg>)>>,
    logged_in: AtomicBool,
    /// Server clicks that connect but never get into the world.
    stuck_connects: std::sync::atomic::AtomicUsize,
    /// Servers whose click shows "Server is Full!" instead of connecting.
    full: Mutex<HashSet<String>>,
    /// When `gotoAndPlay("Login")` was called: the Login frame shows `LOGIN_FRAME` later, as
    /// the client's next frame (headless, 2 a second), and a `login` before then is lost.
    login_frame_at: Mutex<Option<Instant>>,
    /// `login`s that came before the Login frame showed.
    lost_logins: std::sync::atomic::AtomicUsize,
    /// When true, `"holdStopping"` blocks until released (for testing in-flight `scriptStopping`).
    hold_stopping: AtomicBool,
    /// The relogin thread's next call to this blocks, as while the player's thread is busy, until
    /// it's cleared: a call's name, or the path `isNull` asks about.
    hold_relogin: Mutex<Option<&'static str>>,
    /// The relogin thread waits in the `hold_relogin` call.
    relogin_held: AtomicBool,
}

const LOGIN_FRAME: Duration = Duration::from_millis(300);

const LIST: &str = r#"[{"sName":"Artix","sIP":"1.1.1.1","iPort":5588,"bOnline":1,"iCount":5,"iMax":1000},
    {"sName":"Twilly","sIP":"2.2.2.2","iPort":5588,"bOnline":1,"iCount":5,"iMax":1000}]"#;

impl FakeGame {
    fn new() -> Arc<Self> {
        let game = Self::default();
        for (path, value) in [
            ("loginInfo.strUsername", "\"Hero\""),
            ("loginInfo.strPassword", "\"secret\""),
            ("serialCmd.servers", LIST),
            ("objLogin.iUpgDays", "-1"),
        ] {
            game.set(path, value);
        }
        game.enter_world();
        Arc::new(game)
    }

    fn set(&self, path: &str, raw: &str) {
        self.values.lock().insert(path.to_owned(), raw.to_owned());
    }

    fn enter_world(&self) {
        *self.login_frame_at.lock() = None;
        self.logged_in.store(true, Ordering::SeqCst);
        self.set("world", "{}");
        self.set("world.myAvatar", "{}");
        self.set("world.myAvatar.dataLeaf.intState", "1");
        self.set("mcLogin.visible", "false");
        self.values.lock().remove("mcConnDetail.stage");
    }

    fn leave_world(&self) {
        self.logged_in.store(false, Ordering::SeqCst);
        let mut values = self.values.lock();
        values.remove("world");
        values.remove("world.myAvatar");
    }

    fn calls_to(&self, name: &str) -> Vec<Vec<FlashArg>> {
        self.calls
            .lock()
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, a)| a.clone())
            .collect()
    }

    fn game_functions(&self) -> Vec<String> {
        self.calls_to("callGameFunction")
            .into_iter()
            .map(|a| arg(&a, 0))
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
    /// Records the engine's calls, not the single reads a batched one is answered from, nor the
    /// monitor's samples: `cargo test` runs the control API's and monitor's tests in this
    /// process too, and their requests have every bot's monitor read the game for a while.
    fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        if std::thread::current().name() != Some("Turu Monitor") {
            self.calls.lock().push((name.to_owned(), args.clone()));
        }
        if std::thread::current().name() == Some("Relogin") {
            while self
                .hold_relogin
                .lock()
                .is_some_and(|held| held == name || (name == "isNull" && held == arg(&args, 0)))
            {
                self.relogin_held.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(answer) =
            turu_bot::testing::batched(name, &args, |n, a| self.answer(n, a).unwrap_or_default())
        {
            return Ok(answer);
        }
        self.answer(name, args)
    }
}

impl FakeGame {
    /// The client was sent to the Login frame and hasn't drawn it yet.
    fn login_frame_pending(&self) -> bool {
        self.login_frame_at
            .lock()
            .is_some_and(|at| at.elapsed() < LOGIN_FRAME)
    }

    fn answer(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
        let a0 = arg(&args, 0);
        let get = |path: &str| {
            self.values
                .lock()
                .get(path)
                .cloned()
                .unwrap_or_else(|| "null".into())
        };
        Ok(match name {
            "isLoggedIn" => self.logged_in.load(Ordering::SeqCst).to_string(),
            "isNull" => (!self.values.lock().contains_key(&a0)).to_string(),
            "getGameObject" if a0 == "mcLogin.visible" && self.login_frame_pending() => {
                "null".into()
            }
            "getGameObject" | "getGameObjectS" => get(&a0),
            "getActiveModalMessage" => get("modal"),
            "killLoginModals" => {
                let mut values = self.values.lock();
                values.remove("modal");
                values.remove("mcConnDetail.stage");
                values.remove("mcConnDetail.txtDetail.text");
                "null".into()
            }
            "isKicked" => (get("mcLogin.warning.visible") == "true").to_string(),
            "callGameFunction0" if a0 == "world.myAvatar.pMC.artLoaded" => get(&a0),
            "resetConnectionState" => {
                self.leave_world();
                let mut values = self.values.lock();
                values.remove("mcConnDetail.stage");
                values.remove("mcConnDetail.txtDetail.text");
                "null".into()
            }
            "holdStopping" => {
                while self.hold_stopping.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                "null".into()
            }
            // The loading screen, then the server's answer on it (it stays until a login gets in).
            "clickServer" if self.full.lock().contains(&a0) => {
                self.set("mcConnDetail.stage", "{}");
                self.set(
                    "mcConnDetail.txtDetail.text",
                    "\"Server is full. Try another server\"",
                );
                "true".into()
            }
            "clickServer" | "connectToServer" => {
                let stuck = self
                    .stuck_connects
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok();
                if !stuck {
                    self.enter_world();
                }
                "true".into()
            }
            "callGameFunction" => {
                match a0.as_str() {
                    "login" if self.login_frame_pending() => {
                        self.lost_logins.fetch_add(1, Ordering::SeqCst);
                    }
                    "gotoAndPlay" if arg(&args, 1) == "Login" => {
                        *self.login_frame_at.lock() = Some(Instant::now());
                        self.set("mcLogin.visible", "true");
                    }
                    "login" => {
                        self.set("mcLogin.visible", "true");
                        self.set("mcLogin.sl.iList", "{}");
                        self.set("mcLogin.sl.iList.numChildren", "2");
                    }
                    "logout" | "sfc.disconnect" => self.leave_world(),
                    "connectTo" => self.enter_world(),
                    _ => {}
                }
                "null".into()
            }
            _ => "null".into(),
        })
    }
}

fn new_bot(game: &Arc<FakeGame>) -> Arc<Bot> {
    crate::common::data_dir();
    let bot = Bot::new();
    bot.set_host(Some(game.clone() as Arc<dyn FlashHost>));
    *bot.options.write() = Default::default();
    bot.servers
        .set_fetcher(|| Ok(serde_json::from_str(LIST).unwrap()));
    bot
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// The game's client sends `%xt%zm%cmd%1%logout%` when the server logs you out.
fn server_logout(bot: &Arc<Bot>, game: &FakeGame) {
    game.leave_world();
    bot.on_flash_call("packet", vec![json!("%xt%zm%cmd%1%logout%")]);
}

#[test]
fn auto_relogin_logs_back_in_after_a_server_logout() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.options.write().auto_relogin = true;
    let triggered = Arc::new(Mutex::new(Vec::new()));
    let seen = triggered.clone();
    bot.events.subscribe(move |e| {
        if let BotEvent::ReloginTriggered { was_kicked } = e {
            seen.lock().push(*was_kicked);
        }
    });

    server_logout(&bot, &game);
    assert!(bot.servers.is_relogging());
    assert!(
        wait_until(Duration::from_secs(10), || !bot.servers.is_relogging()),
        "the relogin didn't finish"
    );

    assert!(game.logged_in.load(Ordering::SeqCst));
    let login = game
        .calls_to("callGameFunction")
        .into_iter()
        .find(|a| arg(a, 0) == "login")
        .expect("logged in");
    assert_eq!(
        (arg(&login, 1), arg(&login, 2)),
        ("Hero".into(), "secret".into())
    );
    // No server asked for: the Relogin Server option (Twilly).
    assert_eq!(arg(&game.calls_to("clickServer")[0], 0), "Twilly");
    assert_eq!(*triggered.lock(), [false]);
    assert_eq!(bot.state.lock().stats.relogins, 1);
}

/// The server's `loginResponse` for `username`.
fn login_response(bot: &Arc<Bot>, username: &str) {
    let data = json!(["loginResponse", "-1", "true", "1", username, "message"]);
    let packet = json!({ "params": { "type": "str", "dataObj": data } });
    bot.on_flash_call("pext", vec![json!(packet.to_string())]);
}

/// The relogin's `login` call, after the first `skip` logins.
fn relogin_credentials(game: &FakeGame, skip: usize) -> (String, String) {
    let login = game
        .calls_to("callGameFunction")
        .into_iter()
        .filter(|a| arg(a, 0) == "login")
        .nth(skip)
        .expect("logged in");
    (arg(&login, 1), arg(&login, 2))
}

/// An account the bot logged in with a password (`bot.army.login`) is the one relogins use, not
/// the game's remembered login screen account; another account's login forgets it.
#[test]
fn auto_relogin_uses_the_account_the_bot_logged_in() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.options.write().auto_relogin = true;
    turu_bot::api::dispatch(&bot, "servers.login", &[json!("Alt"), json!("alt-pass")]).unwrap();
    login_response(&bot, "alt");

    server_logout(&bot, &game);
    assert!(wait_until(Duration::from_secs(10), || !bot
        .servers
        .is_relogging()));
    assert_eq!(
        relogin_credentials(&game, 1),
        ("Alt".into(), "alt-pass".into())
    );

    // The game's account logged in by hand: relogins go back to it.
    login_response(&bot, "Hero");
    server_logout(&bot, &game);
    assert!(wait_until(Duration::from_secs(10), || !bot
        .servers
        .is_relogging()));
    assert_eq!(
        relogin_credentials(&game, 2),
        ("Hero".into(), "secret".into())
    );
}

/// The password of whoever is asked for, never the one the login screen remembers of another.
#[test]
fn a_password_is_only_its_own_accounts() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let of = |name: &str| servers::password_of(&bot, name).unwrap();
    assert_eq!(of(" hero"), Some("secret".into()));
    assert_eq!(of("Alt"), None);
    servers::set_login_info(&bot, "Alt", "alt-pass");
    assert_eq!(of("alt"), Some("alt-pass".into()));
    assert_eq!(of("Hero"), Some("secret".into()));
    assert_eq!(of("Questwalker"), None);
}

#[test]
fn intentional_logout_doesnt_relogin() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.options.write().auto_relogin = true;

    servers::logout(&bot).unwrap();
    bot.on_flash_call("packet", vec![json!("%xt%zm%cmd%1%logout%")]);
    assert!(!bot.servers.is_relogging());
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!game.logged_in.load(Ordering::SeqCst));
    assert!(!game.game_functions().contains(&"login".to_owned()));
    assert!(bot.state.lock().intentional_logout);
}

#[test]
fn server_logout_log_reflects_auto_relogin_setting() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.options.write().auto_relogin = false;

    server_logout(&bot, &game);
    assert!(!bot.servers.is_relogging());
    let debug: Vec<String> = bot
        .logs
        .debug
        .snapshot()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        debug
            .iter()
            .any(|l| l == "Server logout command detected. Auto re-login skipped."),
        "expected skipped log when auto_relogin is off; got: {debug:?}"
    );
    assert!(
        !debug
            .iter()
            .any(|l| l.contains("Triggering auto re-login.")),
        "must not claim auto re-login was triggered when off; got: {debug:?}"
    );

    // With auto_relogin enabled, the server logout log reports triggering auto re-login.
    let game2 = FakeGame::new();
    let bot2 = new_bot(&game2);
    bot2.options.write().auto_relogin = true;
    server_logout(&bot2, &game2);
    let debug2: Vec<String> = bot2
        .logs
        .debug
        .snapshot()
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert!(
        debug2
            .iter()
            .any(|l| l == "Server logout command detected. Triggering auto re-login."),
        "expected triggering log when auto_relogin is on; got: {debug2:?}"
    );
    servers::cancel_relogin(&bot2);
}

/// Clicking Logout in the game: the click arrives while the world is still up, the connection
/// closes a moment later.
#[test]
fn logout_clicked_in_game_isnt_relogged_by_the_watchdog() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_watchdog = true;
    }
    bot.on_flash_call("loaded", vec![]);
    assert!(wait_until(Duration::from_secs(2), || bot
        .state
        .lock()
        .in_game));

    bot.on_flash_call("packet", vec![json!("%xt%zm%cmd%1%logout%")]);
    bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
    // The watchdog ticks while the world is still up.
    std::thread::sleep(Duration::from_millis(300));
    assert!(bot.state.lock().intentional_logout);

    game.leave_world();
    bot.on_flash_call("connectionLost", vec![]);
    // The watchdog sees the world gone (only a login after that is a new one), and leaves it.
    assert!(wait_until(Duration::from_secs(5), || !bot
        .state
        .lock()
        .in_game));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!bot.servers.is_relogging());
    assert!(!game.game_functions().contains(&"login".to_owned()));

    // Logging in again re-arms it.
    game.enter_world();
    assert!(wait_until(Duration::from_secs(2), || !bot
        .state
        .lock()
        .intentional_logout));
}

/// Clicking Logout while an auto-relogin is in the middle of a call to the game: the relogin, about
/// to disconnect, mustn't take the click back (the watchdog would then relog you).
#[test]
fn a_logout_clicked_during_a_relogins_call_stays_intentional() {
    // Its last look at the game before it logs out, and before an attempt's own logout.
    for (held, after_disconnect) in [("isKicked", false), ("sfc", true)] {
        let game = FakeGame::new();
        game.set("sfc", "{}");
        game.set("sfc.isConnected", "true");
        let bot = new_bot(&game);
        bot.options.write().auto_relogin = true;
        if !after_disconnect {
            *game.hold_relogin.lock() = Some(held);
        }

        server_logout(&bot, &game);
        assert!(bot.servers.is_relogging());
        if after_disconnect {
            // In the wait between the disconnect and the first attempt.
            assert!(wait_until(Duration::from_secs(5), || bot
                .logs
                .script
                .text()
                .contains("for re-login.")));
            *game.hold_relogin.lock() = Some(held);
        }
        assert!(
            wait_until(Duration::from_secs(10), || game
                .relogin_held
                .load(Ordering::SeqCst)),
            "the relogin never got to {held}"
        );
        bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
        *game.hold_relogin.lock() = None;

        assert!(
            wait_until(Duration::from_secs(10), || bot
                .logs
                .script
                .text()
                .contains("Auto re-login cancelled.")),
            "{held}: {}",
            bot.logs.script.text()
        );
        assert!(bot.state.lock().intentional_logout, "{held}");
        assert!(!bot.servers.is_relogging(), "{held}");
        assert!(
            !game.game_functions().contains(&"login".to_owned()),
            "{held}"
        );
    }
}

#[test]
fn lost_connection_needs_the_watchdog() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_watchdog = false;
    }
    game.leave_world();
    bot.on_flash_call("connectionLost", vec![]);
    assert!(!bot.servers.is_relogging());

    bot.options.write().relogin_watchdog = true;
    bot.on_flash_call("connectionLost", vec![]);
    assert!(bot.servers.is_relogging());
    // Clicking Logout in the game cancels it.
    bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
    assert!(!bot.servers.is_relogging());
}

/// "Stop and start" during a relogin that holds no script: no script can start then, so nothing is
/// stopped for it.
#[test]
fn nothing_is_stopped_for_a_start_a_relogin_refuses() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_watchdog = true;
    }
    let script = bot.paths.scripts_dir().join("during-a-relogin.ts");
    std::fs::create_dir_all(bot.paths.scripts_dir()).unwrap();
    std::fs::write(&script, "export default function main(): void {}\n").unwrap();
    let snippet = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let wait = "while (!bot.shouldExit) bot.sleep(20);";
            let _ = turu_bot::script::run_snippet(&bot, wait, |_| {});
        })
    };
    assert!(wait_until(Duration::from_secs(5), || !bot
        .runs
        .all()
        .is_empty()));
    game.leave_world();
    bot.on_flash_call("connectionLost", vec![]);
    assert!(bot.servers.is_relogging());
    let start = "/script/start?path=during-a-relogin&stop=1";
    let (status, reply) = turu_bot::control_api::local(&bot, true, start, b"");
    assert_eq!(status, 409, "{reply}");
    assert!(bot.scripts.is_snippet_running(), "{reply}");
    assert!(bot.scripts.loaded().is_none());

    bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
    turu_bot::script::stop_snippet(&bot);
    snippet.join().unwrap();
}

#[test]
fn scripted_relogin_picks_the_named_server_and_restores_auto_relogin() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.options.write().auto_relogin = true;

    let relogged = turu_bot::api::dispatch(&bot, "servers.relogin", &[json!("twil")]).unwrap();
    assert_eq!(relogged, json!(true));
    let connect = game.calls_to("connectToServer");
    let sent: serde_json::Value = serde_json::from_str(&arg(&connect[0], 0)).unwrap();
    assert_eq!(sent["sName"], "Twilly");
    assert!(bot.opts().auto_relogin);
    assert_eq!(bot.state.lock().stats.relogins, 1);
    assert_eq!(
        turu_bot::api::dispatch(&bot, "servers.cachedServers", &[]).unwrap()[1]["name"],
        "Twilly"
    );
}

/// A relogin from the world waits for the Login frame before it logs in: a `login` before the
/// frame shows is lost, and the server list never comes (seen in game, headless at 2 frames a
/// second).
#[test]
fn relogin_logs_in_once_the_login_screen_shows() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    let relogged = turu_bot::api::dispatch(&bot, "servers.relogin", &[json!("Twilly")]).unwrap();
    assert_eq!(relogged, json!(true));
    assert_eq!(game.lost_logins.load(Ordering::SeqCst), 0);
    assert!(game.game_functions().contains(&"login".to_owned()));
}

#[test]
fn startup_logs_in_once_the_game_has_loaded() {
    let game = FakeGame::new();
    game.leave_world();
    let bot = new_bot(&game);
    turu_bot::startup::configure(
        &bot,
        turu_bot::startup::Startup {
            username: Some("Alt".into()),
            password: Some("pw".into()),
            server: Some("Artix".into()),
            ..Default::default()
        },
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !game.game_functions().contains(&"login".to_owned()),
        "waits for the game"
    );

    bot.on_flash_call("loaded", vec![]);
    assert!(wait_until(Duration::from_secs(10), || game
        .logged_in
        .load(Ordering::SeqCst)));
    let login = game
        .calls_to("callGameFunction")
        .into_iter()
        .find(|a| arg(a, 0) == "login")
        .expect("logged in");
    assert_eq!(
        (arg(&login, 1), arg(&login, 2)),
        ("Alt".into(), "pw".into())
    );
    assert_eq!(arg(&game.calls_to("clickServer")[0], 0), "Artix");
    // Relogins go back to it.
    assert_eq!(bot.opts().relogin_server, "Artix");
    // Relogins use the same login.
    assert_eq!(
        turu_bot::api::servers::cached_username(&bot)
            .unwrap()
            .as_deref(),
        Some("Alt")
    );
}

/// `--run-script` starts the script once the player has finished loading (its inventory and
/// avatar), not as soon as it is alive: `map.join` does nothing before then.
#[test]
fn startup_starts_the_script_once_the_player_has_loaded() {
    let game = FakeGame::new();
    game.leave_world();
    let bot = new_bot(&game);
    let dir = std::env::temp_dir().join(format!("turu-test-startup-load-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("main.ts");
    std::fs::write(
        &script,
        "import { bot } from \"turu\";\nexport default function main(): void { bot.log(`loaded: ${bot.player.loaded}`); }\n",
    )
    .unwrap();
    turu_bot::startup::configure(
        &bot,
        turu_bot::startup::Startup {
            username: Some("Alt".into()),
            password: Some("pw".into()),
            server: Some("Artix".into()),
            script: Some(script),
            run_script: true,
            options_storage: Some("startup-load".into()),
            ..Default::default()
        },
    );
    bot.on_flash_call("loaded", vec![]);
    assert!(wait_until(Duration::from_secs(10), || game
        .logged_in
        .load(Ordering::SeqCst)));
    // Logged in and alive, but the inventory hasn't come.
    std::thread::sleep(Duration::from_millis(2000));
    assert!(!bot.scripts.is_running(), "{}", bot.logs.script.text());
    assert!(!bot.logs.script.text().contains("loaded:"));

    game.set("world.myAvatar.items.length", "6");
    game.set("world.mapLoadInProgress", "false");
    game.set("world.myAvatar.pMC.artLoaded", "true");
    assert!(
        wait_until(Duration::from_secs(5), || bot
            .logs
            .script
            .text()
            .contains("loaded: true")),
        "{}",
        bot.logs.script.text()
    );
}

#[test]
fn a_stuck_message_on_the_login_screen_logs_out_only_once() {
    let game = FakeGame::new();
    game.leave_world();
    // A login that never finished leaves its message up.
    game.set("mcConnDetail.stage", "{}");
    game.set(
        "mcConnDetail.txtDetail.text",
        "\"Authenticating Account Info...\"",
    );
    let bot = new_bot(&game);
    bot.options.write().load_timeout = 200;
    bot.state.lock().game_loaded = true;
    // `game.logout()` takes no arguments: `callGameFunction0`.
    let logouts = || {
        game.calls_to("callGameFunction0")
            .iter()
            .filter(|a| arg(a, 0) == "logout")
            .count()
    };
    assert!(wait_until(Duration::from_secs(5), || logouts() == 1));
    // Several more LoadTimeouts: the message stays, and so does the login screen.
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(logouts(), 1);
}

#[test]
fn the_timer_checks_less_often_in_game_but_still_catches_logins_at_once() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    bot.state.lock().game_loaded = true;
    let catches = || game.calls_to("catchPackets").len();
    assert!(wait_until(Duration::from_secs(2), || catches() == 1));

    // In game: "still in game?" once a second, not every 20 ms tick: turu.swf's `world` event
    // says when it changes.
    let world_checks = || {
        game.calls_to("isNull")
            .iter()
            .filter(|a| arg(a, 0) == "world")
            .count()
    };
    // Over two and a half seconds, not one: the last check was the login's own tick, a little
    // before `catchPackets` was seen, so the next is due about when a one-second window closes.
    let before = world_checks();
    std::thread::sleep(Duration::from_millis(2500));
    let checks = world_checks() - before;
    assert!(
        (2..=3).contains(&checks),
        "{checks} checks in two and a half seconds"
    );

    // A logout with its `world` event is noticed at once.
    game.leave_world();
    bot.on_flash_call("event", vec![json!("world"), json!("{\"present\":false}")]);
    assert!(wait_until(Duration::from_millis(200), || !bot
        .state
        .lock()
        .in_game));
    game.enter_world();
    assert!(wait_until(Duration::from_secs(1), || catches() == 2));

    // One whose event got lost, within the fallback's second.
    game.leave_world();
    assert!(wait_until(Duration::from_millis(1500), || !bot
        .state
        .lock()
        .in_game));

    // Out of game it checks every tick: the next login gets `catchPackets` right away.
    game.enter_world();
    let started = Instant::now();
    assert!(wait_until(Duration::from_secs(1), || catches() == 3));
    assert!(
        started.elapsed() < Duration::from_millis(250),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_kick_is_checked_on_turu_swfs_event_not_every_second() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        // Only the kick check, not the watchdog, may notice it.
        o.relogin_watchdog = false;
    }
    bot.state.lock().game_loaded = true;
    assert!(wait_until(Duration::from_secs(2), || game
        .calls_to("catchPackets")
        .len()
        == 1));
    let kick_checks = || game.calls_to("isKicked").len();

    // Without turu.swf's `kicked` event: no asking every second (the fallback is 10 s).
    std::thread::sleep(Duration::from_millis(300));
    let before = kick_checks();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(kick_checks(), before);

    // Kicked: the login screen's warning, and its event, relog at once.
    game.leave_world();
    game.set("mcLogin.warning.visible", "true");
    bot.on_flash_call("event", vec![json!("kicked"), json!("{\"shown\":true}")]);
    assert!(wait_until(Duration::from_millis(500), || bot
        .servers
        .is_relogging()));
    assert!(bot.logs.script.text().contains("Player kick detected"));
    bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
}

#[test]
fn a_login_that_retries_keeps_its_server_and_isnt_raced_by_the_watchdog() {
    let game = FakeGame::new();
    game.leave_world();
    // The first connect never gets into the world: the attempt times out.
    game.stuck_connects.store(1, Ordering::SeqCst);
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_watchdog = true;
        o.login_timeout = 300;
        o.relogin_try_delay = 0;
    }
    let login = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let ctx = turu_bot::api::servers::Ctx::new(&bot);
            turu_bot::api::servers::ensure_relogin(&ctx, Some("Twilly")).unwrap()
        })
    };
    assert!(wait_until(Duration::from_secs(5), || !game
        .calls_to("clickServer")
        .is_empty()));
    // The login counts as a relogin under way, so the game's `connectionLost` (which follows
    // its own disconnect between attempts) doesn't start another one.
    assert!(bot.servers.is_relogging());
    bot.on_flash_call("connectionLost", vec![]);

    assert!(login.join().unwrap(), "logged in on the second attempt");
    let clicks: Vec<String> = game
        .calls_to("clickServer")
        .iter()
        .map(|a| arg(a, 0))
        .collect();
    assert_eq!(
        clicks,
        ["Twilly", "Twilly"],
        "stays on the requested server"
    );
    let log = bot.logs.script.text();
    assert!(!log.contains("Auto re-login triggered"), "{log}");
    assert!(
        log.contains("failed on Twilly (connected: false, avatar state: 0, world: false)"),
        "{log}"
    );
    assert!(!bot.servers.is_relogging(), "the mark goes with the login");
}

/// Picking a full server by hand: the server turns the login down and the connection drops.
/// That's the user's to retry, not the watchdog's.
#[test]
fn a_login_from_the_server_list_that_fails_isnt_relogged() {
    let game = FakeGame::new();
    game.leave_world();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_watchdog = true;
        o.load_timeout = 200;
    }
    bot.on_flash_call("loaded", vec![]);

    // Server list, a pick, the loading screen, then the server's answer on it.
    bot.on_flash_call("userIntentionalAction", vec![json!("selectServer")]);
    assert!(bot.state.lock().hand_login);
    game.set("mcConnDetail.stage", "{}");
    game.set(
        "mcConnDetail.txtDetail.text",
        "\"Server is full. Try another server\"",
    );
    bot.on_flash_call("connectionLost", vec![]);
    // Several LoadTimeouts: the message is the user's to read, not a stuck load.
    std::thread::sleep(Duration::from_millis(1000));
    assert!(!bot.servers.is_relogging());
    assert!(!game.game_functions().contains(&"login".to_owned()));
    assert!(
        !game
            .calls_to("callGameFunction0")
            .iter()
            .any(|a| arg(a, 0) == "logout"),
        "not thrown out of the server list"
    );
    let log = bot.logs.script.text();
    assert!(log.contains("Not relogging: pick another server."), "{log}");
    assert!(!log.contains("Auto re-login triggered"), "{log}");
    assert!(!log.contains("Stuck on the loading screen"), "{log}");

    // Back: the login screen, with its warning up (what the kick check reads as a kick).
    game.values.lock().remove("mcConnDetail.stage");
    game.set("mcLogin.warning.visible", "true");
    bot.on_flash_call("event", vec![json!("kicked"), json!("{\"shown\":true}")]);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!bot.servers.is_relogging());
    assert!(!game.game_functions().contains(&"login".to_owned()));
    game.set("mcLogin.warning.visible", "false");

    // The next pick gets in: from then on the watchdog relogs a lost connection.
    game.enter_world();
    assert!(wait_until(Duration::from_secs(2), || !bot
        .state
        .lock()
        .hand_login));
    game.leave_world();
    bot.on_flash_call("connectionLost", vec![]);
    assert!(bot.servers.is_relogging());
    bot.on_flash_call("userIntentionalAction", vec![json!("logout")]);
}

#[test]
fn a_relogin_moves_on_from_a_full_server_at_once() {
    let game = FakeGame::new();
    game.leave_world();
    game.full.lock().insert("Artix".into());
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.login_timeout = 15000;
        o.relogin_try_delay = 0;
    }
    let ctx = turu_bot::api::servers::Ctx::new(&bot);
    let started = Instant::now();
    assert!(turu_bot::api::servers::ensure_relogin(&ctx, Some("Artix")).unwrap());
    let clicks: Vec<String> = game
        .calls_to("clickServer")
        .iter()
        .map(|a| arg(a, 0))
        .collect();
    assert_eq!(
        clicks,
        ["Artix", "Twilly"],
        "the full server isn't tried again"
    );
    let log = bot.logs.script.text();
    assert!(
        log.contains("Artix is full ('Server is full. Try another server')"),
        "{log}"
    );
    // Not the 15 s world timeout: only the 4 s backoff between attempts.
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

/// The full server's message is still on the loading screen when the next server is tried:
/// it isn't that server's.
#[test]
fn a_full_message_left_from_the_last_attempt_isnt_the_next_servers() {
    let game = FakeGame::new();
    game.leave_world();
    game.full.lock().insert("Artix".into());
    // Twilly's first connect doesn't get in, with Artix's message still up.
    game.stuck_connects.store(1, Ordering::SeqCst);
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.login_timeout = 300;
        o.relogin_try_delay = 0;
    }
    let ctx = turu_bot::api::servers::Ctx::new(&bot);
    assert!(turu_bot::api::servers::ensure_relogin(&ctx, Some("Artix")).unwrap());
    let clicks: Vec<String> = game
        .calls_to("clickServer")
        .iter()
        .map(|a| arg(a, 0))
        .collect();
    assert_eq!(clicks, ["Artix", "Twilly", "Twilly"]);
    let log = bot.logs.script.text();
    assert!(!log.contains("Twilly is full"), "{log}");
}

/// Retry Relogin: once Relogin Tries attempts fail, the relogin waits to try again instead of
/// giving up for good (a network drop of a few minutes ended unattended runs); something else
/// can end the wait. Off, it gives up after one round, as VibeSkua does.
#[test]
fn a_failed_auto_relogin_waits_to_try_again() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_tries = 1;
        o.login_timeout = 300;
        o.relogin_try_delay = 0;
    }
    game.stuck_connects.store(100, Ordering::SeqCst);
    // A running script, as in an unattended run: the relogin stops it, and a stopping script
    // turns Auto Relogin off (`reset_after_script`), which must not end the retries.
    start_farming(&bot, "retry");
    server_logout(&bot, &game);
    assert!(
        wait_until(Duration::from_secs(10), || bot
            .servers
            .is_waiting_to_retry()),
        "{}",
        bot.logs.script.text()
    );
    assert!(!bot.scripts.is_running());
    assert!(!bot.opts().auto_relogin);
    let log = bot.logs.script.text();
    assert!(
        log.contains("Re-login failed; trying again in 1 min (Retry Relogin)."),
        "{log}"
    );
    servers::cancel_relogin(&bot);
    assert!(wait_until(Duration::from_secs(2), || !bot
        .servers
        .is_relogging()));
    assert!(!bot.servers.is_waiting_to_retry());

    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.retry_relogin = false;
    }
    server_logout(&bot, &game);
    assert!(wait_until(Duration::from_secs(10), || !bot
        .servers
        .is_relogging()));
    let log = bot.logs.script.text();
    assert_eq!(log.matches("trying again in").count(), 1, "{log}");
    assert!(
        log.contains("Re-login was cancelled or unsuccessful."),
        "{log}"
    );
}

/// How many times the farming script has started (it logs "farming" once per start).
fn farming_starts(bot: &Bot) -> usize {
    bot.logs.script.text().matches("farming").count()
}

/// Starts a script that logs "farming" and runs until stopped, as an unattended run does. It
/// never turns Auto Relogin on itself.
fn start_farming(bot: &Arc<Bot>, name: &str) {
    let dir = std::env::temp_dir().join(format!("turu-test-servers-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\nexport default function main(): void {\n    bot.log(\"farming\");\n    while (true) bot.sleep(20);\n}\n",
    )
    .unwrap();
    bot.scripts.load(&path);
    turu_bot::script::start_silent(bot).unwrap();
    assert!(wait_until(Duration::from_secs(10), || farming_starts(bot) == 1));
}

/// The script the relogin restarts runs with Auto Relogin on, though stopping it turned the
/// option off: a drop right after the relogin (before the script turns it on again) relogs
/// and restarts it again instead of leaving it logged out.
#[test]
fn a_drop_right_after_a_relogin_relogs_again() {
    let game = FakeGame::new();
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_try_delay = 0;
    }
    start_farming(&bot, "again");

    server_logout(&bot, &game);
    assert!(
        wait_until(Duration::from_secs(10), || farming_starts(&bot) == 2
            && !bot.servers.is_relogging()),
        "{}",
        bot.logs.script.text()
    );
    assert!(bot.opts().auto_relogin);

    server_logout(&bot, &game);
    assert!(
        wait_until(Duration::from_secs(10), || farming_starts(&bot) == 3
            && !bot.servers.is_relogging()),
        "{}",
        bot.logs.script.text()
    );
    assert_eq!(bot.state.lock().stats.relogins, 2);
    assert!(bot.scripts.is_running());
    turu_bot::script::stop(&bot);
}

#[test]
fn starting_a_script_is_refused_while_auto_relogin_is_active() {
    let game = FakeGame::new();
    game.leave_world();
    game.stuck_connects.store(1, Ordering::SeqCst);
    let bot = new_bot(&game);
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.login_timeout = 300;
        o.relogin_try_delay = 0;
    }
    let dir = std::env::temp_dir().join(format!(
        "turu-test-servers-relog-refuse-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\nexport default function main(): void {\n    bot.log(\"farming\");\n}\n",
    )
    .unwrap();
    bot.scripts.load(&path);

    let login = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let ctx = turu_bot::api::servers::Ctx::new(&bot);
            turu_bot::api::servers::ensure_relogin(&ctx, Some("Twilly")).unwrap()
        })
    };
    assert!(wait_until(Duration::from_secs(5), || !game
        .calls_to("clickServer")
        .is_empty()));
    assert!(bot.servers.is_relogging());

    let err = turu_bot::script::start_silent(&bot).unwrap_err();
    assert!(err.contains("auto-relogin"), "{err}");
    assert!(!bot.scripts.is_running());

    assert!(login.join().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_relogin_skips_script_stopping_handler_and_restarts_script() {
    let game = FakeGame::new();
    game.set("loginInfo.strUsername", "\"Questwalker\"");
    let bot = new_bot(&game);
    bot.servers.set_fetcher(|| {
        Ok(vec![
            server("Safiria", "6.6.6.6"),
            server("Yorumi", "7.7.7.7"),
        ])
    });
    game.set(
        "serialCmd.servers",
        r#"[{"sName":"Safiria","sIP":"6.6.6.6","iPort":5588,"bOnline":1,"iCount":5,"iMax":1000}]"#,
    );
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_server = "Safiria".into();
        o.relogin_try_delay = 0;
    }

    let dir = std::env::temp_dir().join(format!(
        "turu-test-servers-skip-stopping-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\n\
         export default function main(): void {\n\
             bot.events.on(\"scriptStopping\", () => {\n\
                 bot.log(\"stopping-handler-ran\");\n\
                 while (true) bot.sleep(100);\n\
             });\n\
             bot.log(\"farming\");\n\
             while (true) bot.sleep(20);\n\
         }\n",
    )
    .unwrap();
    bot.scripts.load(&path);
    turu_bot::script::start_silent(&bot).unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        farming_starts(&bot) == 1
    }));

    server_logout(&bot, &game);
    assert!(
        wait_until(Duration::from_secs(10), || {
            farming_starts(&bot) == 2 && !bot.servers.is_relogging()
        }),
        "{}",
        bot.logs.script.text()
    );
    let log = bot.logs.script.text();
    assert!(
        !log.contains("stopping-handler-ran"),
        "scriptStopping should be skipped during auto-relogin: {log}"
    );
    assert!(game.logged_in.load(Ordering::SeqCst));
    assert_eq!(game.lost_logins.load(Ordering::SeqCst), 0);

    turu_bot::script::stop(&bot);
    assert!(wait_until(Duration::from_secs(5), || {
        bot.control.request_stop();
        !bot.scripts.is_running()
    }));
    assert!(!bot.servers.stopping_for_relogin.load(Ordering::Acquire));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_relogin_interrupts_in_flight_script_stopping_handler() {
    let game = FakeGame::new();
    game.set("loginInfo.strUsername", "\"Questwalker\"");
    game.hold_stopping.store(true, Ordering::Release);
    let bot = new_bot(&game);
    bot.servers.set_fetcher(|| {
        Ok(vec![
            server("Safiria", "6.6.6.6"),
            server("Yorumi", "7.7.7.7"),
        ])
    });
    game.set(
        "serialCmd.servers",
        r#"[{"sName":"Safiria","sIP":"6.6.6.6","iPort":5588,"bOnline":1,"iCount":5,"iMax":1000}]"#,
    );
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_server = "Safiria".into();
        o.relogin_try_delay = 0;
    }

    let dir = std::env::temp_dir().join(format!(
        "turu-test-servers-inflight-stopping-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("farm.ts");
    std::fs::write(
        &path,
        "import { bot } from \"turu\";\n\
         export default function main(): void {\n\
             bot.events.on(\"scriptStopping\", () => {\n\
                 bot.log(\"in-stopping\");\n\
                 bot.flash.call(\"holdStopping\");\n\
                 while (true) bot.sleep(50);\n\
             });\n\
             bot.log(\"farming\");\n\
             while (true) bot.sleep(20);\n\
         }\n",
    )
    .unwrap();
    bot.scripts.load(&path);
    turu_bot::script::start_silent(&bot).unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        farming_starts(&bot) == 1
    }));

    // Enter script_stopping and pause inside holdStopping before auto-relogin triggers.
    turu_bot::script::stop(&bot);
    assert!(wait_until(Duration::from_secs(5), || {
        bot.logs.script.text().contains("in-stopping") && !game.calls_to("holdStopping").is_empty()
    }));
    assert!(bot.scripts.is_running());

    server_logout(&bot, &game);
    // Wait until auto_relogin has sent its initial t=0 stop and entered the wait loop, then
    // clear the stop flag (simulating script_stopping's reset) so only the FORCE_STOP_AFTER
    // re-stop can interrupt the in-flight handler.
    assert!(wait_until(Duration::from_secs(5), || {
        bot.servers.is_relogging()
            && bot.servers.stopping_for_relogin.load(Ordering::Acquire)
            && bot.should_exit()
    }));
    bot.control.reset();
    let released_at = Instant::now();
    game.hold_stopping.store(false, Ordering::Release);

    assert!(
        wait_until(Duration::from_secs(10), || {
            !bot.servers.is_relogging() && game.logged_in.load(Ordering::SeqCst)
        }),
        "{}",
        bot.logs.script.text()
    );
    assert!(
        released_at.elapsed() >= Duration::from_millis(1000),
        "expected auto_relogin to wait for FORCE_STOP_AFTER before forcing stop"
    );
    assert_eq!(bot.state.lock().stats.relogins, 1);

    turu_bot::script::stop(&bot);
    assert!(wait_until(Duration::from_secs(5), || {
        bot.control.request_stop();
        !bot.scripts.is_running()
    }));
    assert!(!bot.servers.stopping_for_relogin.load(Ordering::Acquire));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_restore_failure_detail_triggers_relogin_and_waits_for_login_screen() {
    let game = FakeGame::new();
    game.set("loginInfo.strUsername", "\"Questwalker\"");
    let bot = new_bot(&game);
    bot.servers.set_fetcher(|| {
        Ok(vec![
            server("Safiria", "6.6.6.6"),
            server("Yorumi", "7.7.7.7"),
        ])
    });
    game.set(
        "serialCmd.servers",
        r#"[{"sName":"Safiria","sIP":"6.6.6.6","iPort":5588,"bOnline":1,"iCount":5,"iMax":1000}]"#,
    );
    {
        let mut o = bot.options.write();
        o.auto_relogin = true;
        o.relogin_server = "Safiria".into();
        o.relogin_try_delay = 0;
    }
    bot.on_flash_call("loaded", vec![]);

    game.leave_world();
    game.set("mcConnDetail.stage", "{}");
    game.set(
        "mcConnDetail.txtDetail.text",
        "\"Connection to the server was lost and your session could not be restored. Please log in again.\"",
    );

    assert!(
        wait_until(Duration::from_secs(10), || {
            game.logged_in.load(Ordering::SeqCst) && !bot.servers.is_relogging()
        }),
        "{}",
        bot.logs.script.text()
    );
    assert_eq!(game.lost_logins.load(Ordering::SeqCst), 0);
    assert_eq!(bot.state.lock().stats.relogins, 1);
    assert_eq!(servers::conn_detail(&bot), "null");
}
