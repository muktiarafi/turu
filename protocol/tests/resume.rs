//! A session that outlives its connection, against a fake server that drops it.

use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use turu_bot::Bot;
use turu_bot::capture::{Interceptor, MessageInfo};
use turu_bot::events::BotEvent;
use turu_bot::host::{FlashArg, FlashHost};
use turu_protocol::bridge::ProtocolHost;
use turu_protocol::driver::LiveConfig;
use turu_protocol::resume::{ENDED, NOT_RESTORED, REFUSED};
use turu_protocol::socket::{PacketHook, PacketSource, Session, SessionConfig, SessionEvent};
use turu_protocol::swf_meta::MapHookTable;
use turu_protocol::wire::Packet;
use turu_protocol::{ManualClock, SystemClock};

const TOKEN: &str = "0123456789abcdef";
const WAIT: Duration = Duration::from_secs(5);

struct Server(TcpListener);

/// One connection, as the server sees it.
struct Conn {
    sock: TcpStream,
    buf: Vec<u8>,
}

impl Server {
    fn new() -> (Self, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        (Self(listener), port)
    }

    fn accept(&self) -> Conn {
        self.0.set_nonblocking(true).unwrap();
        let start = Instant::now();
        loop {
            if let Ok((sock, _)) = self.0.accept() {
                sock.set_nonblocking(false).unwrap();
                sock.set_read_timeout(Some(WAIT)).unwrap();
                return Conn {
                    sock,
                    buf: Vec::new(),
                };
            }
            assert!(start.elapsed() < WAIT, "nobody connected");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_nobody_connects(&self) {
        self.0.set_nonblocking(true).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(self.0.accept().is_err(), "connected again");
    }

    /// Accepts and logs in, with a token when `grace_ms` isn't 0, up to `firstJoin`.
    fn log_in(&self, grace_ms: i64) -> Conn {
        let mut conn = self.accept();
        assert!(conn.next().contains("rs='1'"));
        if grace_ms > 0 {
            conn.send(&format!("~h{TOKEN},{grace_ms}"));
        }
        conn.send("<msg t='sys'><body action='apiOK' r='0'></body></msg>");
        assert!(conn.next().contains("action='login'"));
        conn.send("%xt%loginResponse%-1%true%77%Questwalker%");
        assert_eq!(conn.next(), "%xt%zm%firstJoin%1%");
        assert_eq!(conn.next(), "%xt%zm%cmd%1%ignoreList%$clearAll%");
        conn
    }
}

impl Conn {
    fn send(&mut self, message: &str) {
        self.sock.write_all(message.as_bytes()).unwrap();
        self.sock.write_all(&[0]).unwrap();
    }

    /// The next message, whatever it is; `None` once the client closed.
    fn raw(&mut self) -> Option<String> {
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(end) = self.buf.iter().position(|&b| b == 0) {
                let message = self.buf.drain(..=end).collect::<Vec<u8>>();
                return Some(String::from_utf8_lossy(&message[..end]).into_owned());
            }
            match self.sock.read(&mut chunk) {
                Ok(0) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return None,
                Err(e) => panic!("no message from the client: {e}"),
            }
        }
    }

    /// The next message but for the counts, which come every tick.
    fn next(&mut self) -> String {
        loop {
            let message = self.raw().expect("client closed the connection");
            if !message.starts_with("~a") {
                return message;
            }
        }
    }

    /// Everything until the client closes, but for the counts.
    fn rest(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.raw())
            .filter(|m| !m.starts_with("~a"))
            .collect()
    }
}

fn config(port: u16) -> SessionConfig {
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(1);
    cfg.resume_tick = Duration::from_millis(20);
    cfg
}

struct Client {
    session: Session,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    clock: Arc<ManualClock>,
    _dir: tempfile::TempDir,
}

fn test_bot() -> (Arc<Bot>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let bot = Bot::with_paths(turu_bot::paths::Paths {
        root: dir.path().to_path_buf(),
    });
    (bot, dir)
}

impl Client {
    fn connect(port: u16) -> Self {
        let (bot, dir) = test_bot();
        Self::connect_as(bot, dir, port)
    }

    fn connect_as(bot: Arc<Bot>, dir: tempfile::TempDir, port: u16) -> Self {
        let clock = Arc::new(ManualClock::new(1_000_000));
        let (tx, events) = mpsc::unbounded_channel();
        let session = Session::connect_with_clock(bot, config(port), clock.clone(), Some(tx))
            .expect("connect");
        Self {
            session,
            events,
            clock,
            _dir: dir,
        }
    }

    fn wait<T>(&mut self, what: &str, mut pick: impl FnMut(SessionEvent) -> Option<T>) -> T {
        let start = Instant::now();
        while start.elapsed() < WAIT {
            match self.events.try_recv() {
                Ok(event) => {
                    if let Some(found) = pick(event) {
                        return found;
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("never saw {what}");
    }

    fn closed(&mut self) -> String {
        self.wait("the end", |ev| match ev {
            SessionEvent::Disconnected(why) => Some(why),
            _ => None,
        })
    }

    /// The next `server` text, which must come before any disconnect.
    fn heard(&mut self) -> String {
        self.wait("a server message", |ev| match ev {
            SessionEvent::Packet(Packet::Xt { cmd, args, .. }) if cmd == "server" => {
                args.first().cloned()
            }
            SessionEvent::Disconnected(why) => panic!("disconnected: {why}"),
            _ => None,
        })
    }

    fn link_down(&mut self) {
        self.wait("the drop", |ev| {
            matches!(ev, SessionEvent::LinkDown(_)).then_some(())
        });
    }

    fn link_up(&mut self) -> usize {
        self.wait("the resume", |ev| match ev {
            SessionEvent::LinkUp { resent } => Some(resent),
            SessionEvent::Disconnected(why) => panic!("disconnected: {why}"),
            _ => None,
        })
    }
}

fn shop(id: i64) -> String {
    format!("%xt%zm%loadShop%1%{id}%")
}

/// Notes every message `Bot` is shown, drops some and edits none.
#[derive(Default)]
struct Watch(parking_lot::Mutex<Vec<String>>);

impl Interceptor for Watch {
    fn intercept(&self, message: &mut MessageInfo, _outbound: bool) {
        self.0.lock().push(message.content.clone());
        if message.content.contains("DROP_ME") {
            message.send = false;
        }
    }
}

#[test]
fn a_dropped_connection_loses_and_repeats_nothing() {
    let (server, port) = Server::new();
    let (bot, dir) = test_bot();
    let watch = Arc::new(Watch::default());
    bot.capture.start();
    bot.capture.add_interceptor(watch.clone());
    let sent = Arc::new(parking_lot::Mutex::new(Vec::new()));
    bot.events.subscribe({
        let sent = sent.clone();
        move |ev| {
            if let BotEvent::PacketSent(packet) = ev {
                sent.lock().push(packet.clone());
            }
        }
    });

    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect_as(bot.clone(), dir, port));
        let mut conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();

        // apiOK, loginResponse, then: dropped by the capture, empty, and one heard.
        conn.send("%xt%server%-1%DROP_ME%");
        conn.send("");
        conn.send("%xt%server%-1%one%");
        assert_eq!(client.heard(), "one");

        // login, firstJoin, ignoreList, then two shops; the capture keeps the third back.
        client.session.send(shop(1)).unwrap();
        client.session.send("%xt%zm%message%1%DROP_ME%").unwrap();
        client.session.send(shop(2)).unwrap();
        assert_eq!(conn.next(), shop(1));
        assert_eq!(conn.next(), shop(2));
        conn.send("~a4");
        // Half a message is lost with the connection: the server sends it whole again.
        conn.sock.write_all(b"%xt%server%-1%two").unwrap();
        drop(conn);
        client.link_down();
        client.session.send(shop(3)).unwrap();

        let mut conn = server.accept();
        let ask = conn.next();
        let fields: Vec<&str> = ask.split(',').collect();
        assert_eq!(fields[0], format!("~r{TOKEN}"));
        assert_eq!((fields[1], fields[3]), ("5", "1"), "{ask}");
        // It has the first shop, not the second.
        conn.send("~R4");
        assert_eq!(conn.next(), "~s4");
        assert_eq!(conn.next(), shop(2));
        assert_eq!(conn.next(), shop(3));
        conn.send("%xt%server%-1%two%");
        assert_eq!(client.heard(), "two");

        // Again, on the same session.
        conn.send("~a6");
        drop(conn);
        let mut conn = server.accept();
        assert_eq!(conn.next(), format!("~r{TOKEN},6,6,2"));
        conn.send("~R6");
        assert_eq!(conn.next(), "~s6");
        assert_eq!(client.link_up(), 0);

        client.session.send(shop(4)).unwrap();
        assert_eq!(conn.next(), shop(4));
        client.session.disconnect();
        assert_eq!(conn.rest(), ["%xt%zm%cmd%1%logout%", "~b"]);
        server.assert_nobody_connects();
    });

    // Bot saw each message once, and none of the connection's own.
    let seen = watch.0.lock();
    assert!(seen.iter().all(|m| !m.contains(TOKEN)), "{seen:?}");
    let sent = sent.lock();
    for id in 1..=4 {
        let times = sent.iter().filter(|p| **p == shop(id)).count();
        assert_eq!(times, 1, "shop {id}: {sent:?}");
    }
}

#[test]
fn a_server_without_resume_disconnects_as_before() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let conn = server.log_in(0);
        let mut client = connecting.join().unwrap();
        drop(conn);
        assert_eq!(client.closed(), "server closed connection");
        server.assert_nobody_connects();
    });
}

#[test]
fn a_refused_session_is_lost() {
    // What the server answers `~r` with, and whether it's told the client gave up.
    for (answer, bye) in [
        ("~x", false),
        ("~R99", true),
        ("%xt%server%-1%hello%", true),
    ] {
        let (server, port) = Server::new();
        std::thread::scope(|scope| {
            let connecting = scope.spawn(|| Client::connect(port));
            let conn = server.log_in(60_000);
            let mut client = connecting.join().unwrap();
            drop(conn);
            let mut conn = server.accept();
            assert!(conn.next().starts_with("~r"));
            conn.send(answer);
            let rest = conn.rest();
            assert_eq!(rest, if bye { vec!["~b"] } else { vec![] }, "{answer}");
            assert_eq!(client.closed(), REFUSED, "{answer}");
        });
    }
}

#[test]
fn a_server_that_stays_away_is_given_up() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();
        drop(server);
        drop(conn);
        client.link_down();
        client.clock.advance(50_000);
        std::thread::sleep(Duration::from_millis(100));
        assert!(client.events.try_recv().is_err(), "gave up too soon");
        client.clock.advance(12_000);
        assert_eq!(client.closed(), NOT_RESTORED);
    });
}

#[test]
fn a_session_the_server_ended_stays_ended() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let mut conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();
        conn.send("~e");
        drop(conn);
        assert_eq!(client.closed(), ENDED);
        server.assert_nobody_connects();
    });
}

#[test]
fn a_silent_connection_is_pinged_then_replaced() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let mut conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();
        client.clock.advance(4_000);
        assert_eq!(conn.next(), "~p");
        conn.send("~q");
        std::thread::sleep(Duration::from_millis(100));
        client.clock.advance(4_000);
        assert_eq!(conn.next(), "~p", "the answer counted as life");
        for _ in 0..2 {
            std::thread::sleep(Duration::from_millis(100));
            client.clock.advance(2_000);
        }
        client.link_down();
        let mut conn = server.accept();
        assert!(conn.next().starts_with("~r"));
        conn.send("~R2");
        assert_eq!(conn.next(), "~s2");
        client.link_up();
    });
}

/// Something that came while the actor was busy counts, though the check for silence is due too.
#[test]
fn an_unread_message_keeps_a_connection_from_being_dropped() {
    let (server, port) = Server::new();
    let clock = Arc::new(ManualClock::new(1_000_000));
    let (tx, mut events) = mpsc::unbounded_channel();
    let (busy_tx, busy) = std::sync::mpsc::channel();
    let (go_on, go_on_rx) = std::sync::mpsc::channel::<()>();
    let go_on_rx = parking_lot::Mutex::new(go_on_rx);
    let hook: PacketHook = Arc::new(move |_, source| {
        if source == PacketSource::Injected {
            let _ = busy_tx.send(());
            let _ = go_on_rx.lock().recv_timeout(WAIT);
        }
    });
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| {
            let (bot, dir) = test_bot();
            let cfg = config(port);
            let session =
                Session::connect_with_hook(bot, cfg, clock.clone(), Some(tx), Some(hook)).unwrap();
            (session, dir)
        });
        let mut conn = server.log_in(60_000);
        let (session, _dir) = connecting.join().unwrap();
        // The read and the check are ready together, and either may go first.
        for _ in 0..8 {
            clock.advance(3_000);
            std::thread::sleep(Duration::from_millis(60));
            clock.advance(3_000);
            assert_eq!(conn.next(), "~p");
            session.inject_client_packet("%xt%server%-1%busy%").unwrap();
            busy.recv_timeout(WAIT).unwrap();
            clock.advance(2_500);
            conn.send("~q");
            std::thread::sleep(Duration::from_millis(60));
            go_on.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(60));
        }
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, SessionEvent::LinkDown(_)), "{event:?}");
        }
    });
}

#[test]
fn disconnecting_while_the_connection_is_down_is_quick() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();
        drop(conn);
        client.link_down();
        // Connected again but not taken back yet: the server is told to forget it.
        let mut conn = server.accept();
        assert!(conn.next().starts_with("~r"));
        let start = Instant::now();
        client.session.disconnect();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(conn.rest(), ["~b"]);
    });
}

#[test]
fn a_login_that_drops_fails_at_once() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| {
            let (bot, _dir) = test_bot();
            Session::connect(bot, config(port), None).map(|_| ())
        });
        let mut conn = server.accept();
        conn.next();
        conn.send(&format!("~h{TOKEN},60000"));
        conn.send("<msg t='sys'><body action='apiOK' r='0'></body></msg>");
        conn.next();
        drop(conn);
        assert!(connecting.join().unwrap().is_err());
        server.assert_nobody_connects();
    });
}

#[test]
fn a_server_that_confirms_nothing_ends_the_resume_not_the_session() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let mut conn = server.log_in(60_000);
        let mut client = connecting.join().unwrap();
        let long = |i: usize| format!("%xt%zm%message%1%{i}{}%", "x".repeat(60_000));
        for i in 0..5 {
            client.session.send(long(i)).unwrap();
        }
        for i in 0..4 {
            assert_eq!(conn.next(), long(i));
        }
        assert_eq!(conn.next(), "~o");
        assert_eq!(conn.next(), long(4));
        client.session.send(shop(1)).unwrap();
        assert_eq!(conn.next(), shop(1));
        drop(conn);
        assert_eq!(client.closed(), "server closed connection");
        server.assert_nobody_connects();
    });
}

#[test]
fn control_messages_cant_be_sent_from_outside() {
    let (server, port) = Server::new();
    std::thread::scope(|scope| {
        let connecting = scope.spawn(|| Client::connect(port));
        let mut conn = server.log_in(60_000);
        let client = connecting.join().unwrap();
        assert!(client.session.send("~b").is_err());
        client.session.send(shop(1)).unwrap();
        assert_eq!(conn.next(), shop(1));
    });
}

/// The whole client over a drop: its world stays, nothing says it disconnected, and a purchase
/// a script tries again in the meantime is made once.
#[test]
fn the_world_stays_and_a_purchase_is_made_once() {
    let (server, port) = Server::new();
    let bot = Bot::new();
    let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
    bot.events.subscribe({
        let lost = lost.clone();
        move |ev| {
            if matches!(ev, BotEvent::ConnectionLost) {
                lost.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    });
    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1".into(),
        swf_fetcher: Some(Arc::new(|_| Err("unused".into()))),
        map_hooks: MapHookTable::default(),
        data_dir: None,
        vparam_override: Some("5.33".into()),
        first_join_delay: Duration::from_millis(1),
        proxy: None,
    };
    let host = ProtocolHost::live_with_config(bot.clone(), cfg, Arc::new(SystemClock)).unwrap();
    bot.set_host(Some(host.clone()));
    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok" }),
        vec![json!({ "sName": "Twig", "sIP": "127.0.0.1", "iPort": port })],
    );
    host.call("clickServer", vec![FlashArg::String("Twig".into())])
        .unwrap();
    let mut conn = server.log_in(60_000);
    conn.send(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadShop","shopinfo":{"ShopID":12,"items":[{"ItemID":300,"ShopItemID":900,"sName":"Test Blade"}]}}}}"#,
    );
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < WAIT, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    until("shop", &|| host.world().read().shop_info.is_some());

    drop(conn);
    until("down", &|| host.world().read().link.is_down());
    let buy = || {
        host.call(
            "buyItemByID",
            vec![
                FlashArg::Number(300.0),
                FlashArg::Number(900.0),
                FlashArg::Number(1.0),
            ],
        )
        .unwrap();
    };
    buy();
    buy();
    {
        let world = host.world();
        let world = world.read();
        assert!(world.connected && world.shop_info.is_some() && world.uid == 77);
        assert!(!world.conn_detail_visible);
    }

    let mut conn = server.accept();
    let ask = conn.next();
    assert!(ask.starts_with(&format!("~r{TOKEN},3,")), "{ask}");
    conn.send("~R3");
    assert_eq!(conn.next(), "~s3");
    assert_eq!(conn.next(), "%xt%zm%buyItem%1%300%12%900%1%");
    until("up", &|| !host.world().read().link.is_down());
    buy();
    // What comes next is this, not a second purchase.
    host.call(
        "callGameFunction",
        vec![
            FlashArg::String("sfc.sendString".into()),
            FlashArg::String(shop(5)),
        ],
    )
    .unwrap();
    assert_eq!(conn.next(), shop(5));
    conn.send("~a4");
    conn.send(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"buyItem","bitSuccess":0}}}"#);
    conn.send("%xt%server%-1%after%");
    // Answered: the next one is a new purchase.
    let start = Instant::now();
    conn.sock
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let mut buys = 0;
    while buys == 0 && start.elapsed() < WAIT {
        std::thread::sleep(Duration::from_millis(50));
        buy();
        let mut chunk = [0u8; 4096];
        if let Ok(n) = conn.sock.read(&mut chunk) {
            buys += String::from_utf8_lossy(&chunk[..n])
                .matches("buyItem")
                .count();
        }
    }
    assert_eq!(buys, 1);
    assert!(!lost.load(std::sync::atomic::Ordering::SeqCst));
    bot.set_host(None);
    drop(host);
}
