//! Integration tests for `turu_protocol` against an in-process fake SmartFoxServer.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use turu_bot::Bot;
use turu_bot::capture::{Interceptor, MessageInfo};
use turu_bot::events::BotEvent;
use turu_protocol::socket::{AggroPoll, AggroProvider, Session, SessionConfig, SessionEvent};
use turu_protocol::wire::Packet;
use turu_protocol::{ManualClock, ProtocolError, SystemClock};

fn read_frame(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).expect("read from client");
        assert!(n > 0, "client disconnected before NUL frame terminator");
        if byte[0] == 0 {
            break;
        }
        buf.push(byte[0]);
    }
    String::from_utf8(buf).expect("UTF-8 frame")
}

fn write_frame(stream: &mut TcpStream, raw: &[u8]) {
    stream.write_all(raw).expect("write frame");
    stream.write_all(&[0]).expect("write NUL");
    stream.flush().expect("flush");
}

fn test_bot() -> (Arc<Bot>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let bot = Bot::with_paths(turu_bot::paths::Paths {
        root: dir.path().to_path_buf(),
    });
    (bot, dir)
}

fn subscribe_bot_events(bot: &Bot) -> std::sync::mpsc::Receiver<BotEvent> {
    let (tx, rx) = std::sync::mpsc::channel();
    bot.events.subscribe(move |ev| {
        let _ = tx.send(ev.clone());
    });
    rx
}

#[test]
fn protocol_crate_has_no_ruffle_core_or_gui_dependencies() {
    let manifest = include_str!("../Cargo.toml");
    let code_lines: String = manifest
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in ["ruffle_core", "wgpu", "egui", "winit", "cpal", "fontconfig"] {
        assert!(
            !code_lines.contains(forbidden),
            "protocol/Cargo.toml must not depend on {forbidden}"
        );
    }
}

#[test]
fn handshake_compressed_packets_and_bot_on_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();

    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();

        let ver = read_frame(&mut sock);
        assert!(ver.contains("action='verChk'"), "expected verChk: {ver}");
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );

        let login = read_frame(&mut sock);
        assert!(
            login.contains("SPIDER#0001~Questwalker~5.01"),
            "expected nick with vParam: {login}"
        );
        assert!(login.contains("secret-tok"), "expected token: {login}");
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%4242%Questwalker%");

        let first_join = read_frame(&mut sock);
        assert_eq!(first_join, "%xt%zm%firstJoin%1%");
        assert_eq!(read_frame(&mut sock), "%xt%zm%cmd%1%ignoreList%$clearAll%");

        // Send AQW 5.0 'Z'-compressed moveToArea packet.
        let area_json = r#"{"t":"xt","b":{"r":9,"o":{"cmd":"moveToArea","strMapName":"battleon","areaName":"battleon-1"}}}"#;
        let compressed = turu_bot::capture::pack(area_json);
        write_frame(&mut sock, &compressed);

        let logout = read_frame(&mut sock);
        assert_eq!(logout, "%xt%zm%cmd%1%logout%");
    });

    let (bot, _dir) = test_bot();
    let bot_events = subscribe_bot_events(&bot);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "secret-tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(10);

    let session = Session::connect(bot, cfg, Some(ev_tx)).expect("connect");

    // Wait for moveToArea on both SessionEvent and Bot::events (via Bot::on_socket).
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut saw_session_area = false;
    while std::time::Instant::now() < deadline && !saw_session_area {
        match ev_rx.try_recv() {
            Ok(SessionEvent::Packet(Packet::Json {
                cmd: Some(cmd),
                room: Some(9),
                ..
            })) if cmd == "moveToArea" => saw_session_area = true,
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert!(saw_session_area, "never saw compressed moveToArea packet");

    let mut saw_bot_pext = false;
    while let Ok(ev) = bot_events.try_recv() {
        if let BotEvent::ExtensionPacket(v) = ev
            && v["params"]["dataObj"]["cmd"] == "moveToArea"
        {
            saw_bot_pext = true;
            break;
        }
    }
    assert!(saw_bot_pext, "Bot::on_socket did not emit moveToArea pext");

    session.disconnect();
    server.join().expect("server thread");
}

struct DropAndEdit;

impl Interceptor for DropAndEdit {
    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if !outbound && message.content.contains("DROP_ME") {
            message.send = false;
        }
        if outbound && message.content.contains("ORIG_CELL") {
            message.content = message.content.replace("ORIG_CELL", "EDITED_CELL");
        }
    }
}

#[test]
fn capture_proxy_edits_and_drops_packets() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();

    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ver = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _login = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%1%Questwalker%");
        let _first_join = read_frame(&mut sock);
        let _ignore_list = read_frame(&mut sock);

        // Send one packet that interceptor drops and one it keeps.
        write_frame(&mut sock, b"%xt%server%-1%DROP_ME%");
        write_frame(&mut sock, b"%xt%server%-1%KEEP_ME%");

        let moved = read_frame(&mut sock);
        assert_eq!(moved, "%xt%zm%moveToCell%1%EDITED_CELL%Left%");
    });

    let (bot, _dir) = test_bot();
    bot.capture.start();
    bot.capture.add_interceptor(Arc::new(DropAndEdit));
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);

    let session = Session::connect(bot, cfg, Some(ev_tx)).expect("connect");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut saw_keep = false;
    while std::time::Instant::now() < deadline && !saw_keep {
        match ev_rx.try_recv() {
            Ok(SessionEvent::Packet(Packet::Xt { cmd, args, .. })) if cmd == "server" => {
                assert_ne!(
                    args.first().map(String::as_str),
                    Some("DROP_ME"),
                    "dropped packet leaked through"
                );
                if args.first().map(String::as_str) == Some("KEEP_ME") {
                    saw_keep = true;
                }
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert!(saw_keep, "never received KEEP_ME");

    session
        .send("%xt%zm%moveToCell%1%ORIG_CELL%Left%")
        .expect("send");
    server.join().expect("server thread");
    session.disconnect();
}

#[test]
fn api_ko_and_server_full_fail_connect() {
    // 1. apiKO -> VersionRejected
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiKO' r='0'></body></msg>",
        );
    });
    let (bot, _dir) = test_bot();
    let cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    assert!(matches!(
        Session::connect(bot, cfg, None),
        Err(ProtocolError::VersionRejected)
    ));
    server.join().unwrap();

    // 2. loginResponse false with "full" -> ServerFull
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"%xt%loginResponse%-1%false%-1%Questwalker%Server is full%",
        );
    });
    let (bot, _dir) = test_bot();
    let cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    assert!(matches!(
        Session::connect(bot, cfg, None),
        Err(ProtocolError::ServerFull(_))
    ));
    server.join().unwrap();
}

#[test]
fn slow_down_afk_postpone_and_local_client_packet_injection() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();

    let (afk_tx, afk_rx) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%1%Questwalker%");
        let _ = read_frame(&mut sock); // firstJoin
        let _ = read_frame(&mut sock); // ignoreList

        write_frame(
            &mut sock,
            b"%xt%warning%-1%Please slow down. Last action was too soon!%",
        );
        write_frame(&mut sock, b"%xt%uotls%-1%Questwalker%afk:true%");

        // Client must automatically send afk:false.
        let afk_clear = read_frame(&mut sock);
        assert_eq!(afk_clear, "%xt%zm%afk%1%false%");
        let _ = afk_tx.send(());

        let logout = read_frame(&mut sock);
        assert_eq!(logout, "%xt%zm%cmd%1%logout%");
    });

    let (bot, _dir) = test_bot();
    let bot_events = subscribe_bot_events(&bot);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);
    cfg.slow_send_gap_ms = 20;

    let session = Session::connect(bot, cfg, Some(ev_tx)).expect("connect");

    // Local client packet injection reaches Bot::on_socket without hitting TCP.
    session
        .inject_client_packet(r#"{"t":"xt","b":{"r":1,"o":{"cmd":"localInjected"}}}"#)
        .expect("inject");

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut saw_slow = false;
    let mut saw_injected = false;
    while std::time::Instant::now() < deadline && !(saw_slow && saw_injected) {
        while let Ok(ev) = ev_rx.try_recv() {
            if matches!(ev, SessionEvent::SlowedDown(_)) {
                saw_slow = true;
            }
        }
        while let Ok(ev) = bot_events.try_recv() {
            if let BotEvent::ExtensionPacket(v) = ev
                && v["params"]["dataObj"]["cmd"] == "localInjected"
            {
                saw_injected = true;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_slow, "never saw SlowedDown event");
    assert!(saw_injected, "local injected packet did not reach Bot");
    afk_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server never received afk:false");

    session.disconnect();
    server.join().unwrap();
}

#[test]
fn liveness_probe_disconnects_silent_server() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();

    let (load_shop_tx, load_shop_rx) = std::sync::mpsc::channel::<()>();
    let (probe_tx, probe_rx) = std::sync::mpsc::channel::<String>();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%77%Questwalker%");
        let _ = read_frame(&mut sock); // firstJoin
        let _ = read_frame(&mut sock); // ignoreList
        let _ = read_frame(&mut sock); // loadShop (reply-expecting)
        let _ = load_shop_tx.send(());
        // Stay silent; expect retrieveUserData liveness probe.
        let probe = read_frame(&mut sock);
        let _ = probe_tx.send(probe);
        // Keep socket open without replying until client drops it.
        let mut buf = [0u8; 64];
        let _ = sock.read(&mut buf);
    });

    let (bot, _dir) = test_bot();
    let clock = Arc::new(ManualClock::new(10_000));
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);
    cfg.liveness_await_ms = 25_000;
    cfg.liveness_probe_ms = 10_000;

    let session =
        Session::connect_with_clock(bot, cfg, clock.clone(), Some(ev_tx)).expect("connect");
    session.send("%xt%zm%loadShop%1%12%").expect("send");
    load_shop_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server never received loadShop");

    // Advance past await threshold -> triggers retrieveUserData probe on next tick.
    clock.advance(26_000);
    let probe = probe_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("expected liveness probe");
    assert_eq!(probe, "%xt%zm%retrieveUserData%1%77%");

    // Advance past probe timeout -> actor disconnects.
    clock.advance(11_000);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut disconnected = false;
    while std::time::Instant::now() < deadline && !disconnected {
        match ev_rx.try_recv() {
            Ok(SessionEvent::Disconnected(reason)) if reason.contains("liveness") => {
                disconnected = true;
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    assert!(disconnected, "expected liveness disconnect");
    drop(session);
    server.join().unwrap();
}

#[test]
fn log_ko_and_handshake_timeout_fail_cleanly() {
    // 1. logKO -> LoginFailed
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='logKO' r='0'></body></msg>",
        );
    });
    let (bot, _dir) = test_bot();
    let cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    assert!(matches!(
        Session::connect(bot, cfg, None),
        Err(ProtocolError::LoginFailed(_))
    ));
    server.join().unwrap();

    // 2. Hostile server trickling NUL bytes must still hit handshake timeout (no starvation).
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        for _ in 0..40 {
            if sock.write_all(&[0u8; 32]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let (bot, _dir) = test_bot();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.connect_timeout = Duration::from_millis(150);
    assert!(matches!(
        Session::connect(bot, cfg, None),
        Err(ProtocolError::Timeout(_))
    ));
    server.join().unwrap();
}

#[test]
fn split_and_coalesced_frames_aggro_timer_and_nul_validation() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (aggro_tx, aggro_rx) = std::sync::mpsc::channel::<String>();

    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%1%Questwalker%");
        let _ = read_frame(&mut sock); // firstJoin
        let _ = read_frame(&mut sock); // ignoreList

        // Split one frame across two writes, then coalesce two frames into one write.
        sock.write_all(b"%xt%server%-1%SPLIT_").unwrap();
        sock.flush().unwrap();
        std::thread::sleep(Duration::from_millis(15));
        sock.write_all(b"FRAME%\0%xt%server%-1%COALESCED_A%\0%xt%server%-1%COALESCED_B%\0")
            .unwrap();
        sock.flush().unwrap();

        // Expect aggroMon from set_aggro_targets.
        let aggro = read_frame(&mut sock);
        let _ = aggro_tx.send(aggro);
        let _ = read_frame(&mut sock); // logout
    });

    let (bot, _dir) = test_bot();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);
    let session = Session::connect(bot, cfg, Some(ev_tx)).expect("connect");

    // Reject embedded NUL bytes on both send and inject_client_packet.
    assert!(matches!(
        session.send("%xt%zm%bad\0%1%"),
        Err(ProtocolError::Invalid(_))
    ));
    assert!(matches!(
        session.inject_client_packet("%xt%bad\0%"),
        Err(ProtocolError::Invalid(_))
    ));

    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline && seen.len() < 3 {
        if let Ok(SessionEvent::Packet(Packet::Xt { cmd, args, .. })) = ev_rx.try_recv()
            && cmd == "server"
            && let Some(msg) = args.first()
        {
            seen.push(msg.clone());
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert_eq!(seen, vec!["SPLIT_FRAME", "COALESCED_A", "COALESCED_B"]);

    session.set_aggro_targets(vec![3, 4]).expect("aggro");
    let aggro = aggro_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("aggroMon");
    assert_eq!(aggro, "%xt%zm%aggroMon%1%3%4%");
    session.set_aggro_targets(vec![]).expect("stop aggro");

    session.disconnect();
    server.join().unwrap();
}

#[test]
fn drop_does_not_deadlock_when_command_channel_is_flooded() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%1%Questwalker%");
        let mut buf = [0u8; 256];
        while sock.read(&mut buf).unwrap_or(0) > 0 {}
    });

    let (bot, _dir) = test_bot();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);
    let session = Session::connect(bot, cfg, None).expect("connect");

    // Flood beyond CMD_CHANNEL_CAP; drop must still finish promptly.
    for i in 0..600 {
        let _ = session.send(format!("%xt%zm%gar%1%{i}%a1>m:1%wvz%"));
    }
    let start = std::time::Instant::now();
    drop(session);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "Session::drop stalled when command channel was flooded"
    );
    server.join().unwrap();
}

#[test]
fn dynamic_aggro_provider_updates_across_cells_and_stops_when_disabled() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let (aggro_tx, aggro_rx) = std::sync::mpsc::channel::<String>();

    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_frame(&mut sock);
        write_frame(
            &mut sock,
            b"<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock);
        write_frame(&mut sock, b"%xt%loginResponse%-1%true%42%Questwalker%");
        let _ = read_frame(&mut sock); // firstJoin
        let _ = read_frame(&mut sock); // ignoreList

        let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            match sock.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    if byte[0] == 0 {
                        if let Ok(frame) = String::from_utf8(std::mem::take(&mut buf))
                            && frame.contains("%aggroMon%")
                        {
                            let _ = aggro_tx.send(frame);
                        }
                    } else {
                        buf.push(byte[0]);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    });

    let (bot, _dir) = test_bot();
    let mut cfg = SessionConfig::new("127.0.0.1", port, "Questwalker", "tok", "5.01");
    cfg.first_join_delay = Duration::from_millis(5);
    cfg.normal_send_gap_ms = 20;

    let clock = Arc::new(SystemClock);
    let poll_count = Arc::new(AtomicUsize::new(0));
    let targets = Arc::new(parking_lot::Mutex::new(AggroPoll::Targets {
        room: 7,
        mon_map_ids: vec![1, 2],
    }));
    let provider_targets = Arc::clone(&targets);
    let provider_polls = Arc::clone(&poll_count);
    let provider: AggroProvider = Arc::new(move || {
        provider_polls.fetch_add(1, Ordering::SeqCst);
        provider_targets.lock().clone()
    });

    let session =
        Session::connect_with_hooks(bot, cfg, clock, None, None, Some(provider)).expect("connect");

    session.set_aggro_enabled(true).expect("enable aggro");
    let first = aggro_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first aggroMon");
    assert_eq!(first, "%xt%zm%aggroMon%7%1%2%");

    // Mutate targets dynamically (simulating a cell jump) without re-calling `set_aggro_enabled`.
    *targets.lock() = AggroPoll::Targets {
        room: 7,
        mon_map_ids: vec![3, 4],
    };
    let second = aggro_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("second aggroMon");
    assert_eq!(second, "%xt%zm%aggroMon%7%3%4%");

    // Verify `set_aggro_enabled(false)` stops both provider polling and wire `aggroMon` sends
    // even while `targets` still holds active monsters.
    *targets.lock() = AggroPoll::Targets {
        room: 7,
        mon_map_ids: vec![5, 6],
    };
    session.set_aggro_enabled(false).expect("disable aggro");
    std::thread::sleep(Duration::from_millis(60));
    while aggro_rx.try_recv().is_ok() {}
    let polls_after_disable = poll_count.load(Ordering::SeqCst);
    assert!(
        aggro_rx.recv_timeout(Duration::from_millis(400)).is_err(),
        "unexpected aggroMon received after set_aggro_enabled(false)"
    );
    assert_eq!(
        poll_count.load(Ordering::SeqCst),
        polls_after_disable,
        "aggro_provider should not be polled while disabled"
    );

    // Verify `AggroPoll::Disabled` self-heals a raced `set_aggro_enabled(true)` by stopping
    // the 250 ms timer after observing `Disabled`.
    *targets.lock() = AggroPoll::Disabled;
    session.set_aggro_enabled(true).expect("re-enable aggro");
    std::thread::sleep(Duration::from_millis(350));
    let polls_after_self_heal = poll_count.load(Ordering::SeqCst);
    assert!(
        polls_after_self_heal > polls_after_disable,
        "provider should have been polled at least once to observe Disabled"
    );
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(
        poll_count.load(Ordering::SeqCst),
        polls_after_self_heal,
        "timer should stop polling after observing AggroPoll::Disabled"
    );

    session.disconnect();
    server.join().unwrap();
}
