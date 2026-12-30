//! End-to-end M3 integration tests for [`ProtocolHost::live_with_config`], [`MapMetaLoader`],
//! `mtcid`, `MapHookTable`, `FlashHost::loaded_swf`, and `Bot` lifecycle events.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use swf::avm2::types::{
    AbcFile, ConstantPool, Index, Method, MethodBody, MethodFlags, Multiname, Namespace, Op, Script,
};
use swf::{
    DoAbc2, DoAbc2Flag, FrameLabel, Header, PlaceObject, PlaceObjectAction, SymbolClassLink, Tag,
    Twips,
};
use turu_bot::Bot;
use turu_bot::control::Topics;
use turu_bot::events::BotEvent;
use turu_bot::host::{FlashArg, FlashHost};
use turu_protocol::SystemClock;
use turu_protocol::bridge::ProtocolHost;
use turu_protocol::driver::LiveConfig;
use turu_protocol::swf_meta::{MapHookTable, SwfFetcher};

fn make_test_map_swf() -> Vec<u8> {
    let mut abc = AbcFile {
        major_version: 46,
        minor_version: 16,
        constant_pool: ConstantPool {
            ints: vec![],
            uints: vec![],
            doubles: vec![],
            strings: vec![
                b"".to_vec(),
                b"moveToCell".to_vec(),
                b"r3".to_vec(),
                b"Left".to_vec(),
            ],
            namespaces: vec![Namespace::Package(Index::new(1))],
            namespace_sets: vec![],
            multinames: vec![Multiname::QName {
                namespace: Index::new(1),
                name: Index::new(2),
            }],
        },
        methods: vec![Method {
            params: vec![],
            return_type: Index::new(0),
            name: Index::new(0),
            flags: MethodFlags::empty(),
            body: Some(Index::new(0)),
        }],
        metadata: vec![],
        instances: vec![],
        classes: vec![],
        scripts: vec![Script {
            init_method: Index::new(0),
            traits: vec![],
        }],
        method_bodies: vec![],
    };

    let mut code = Vec::new();
    let mut writer = swf::avm2::write::Writer::new(&mut code);
    for op in [
        Op::GetLocal { index: 1 },
        Op::PushByte { value: 3 },
        Op::IfStrictNe { offset: 0 },
        Op::GetLocal { index: 0 },
        Op::PushString {
            value: Index::new(3),
        },
        Op::PushString {
            value: Index::new(4),
        },
        Op::CallPropVoid {
            index: Index::new(1),
            num_args: 2,
        },
        Op::ReturnVoid,
    ] {
        writer.write_op(&op).unwrap();
    }
    abc.method_bodies.push(MethodBody {
        method: Index::new(0),
        max_stack: 4,
        num_locals: 2,
        init_scope_depth: 0,
        max_scope_depth: 1,
        code,
        exceptions: vec![],
        traits: vec![],
    });

    let mut abc_bytes = Vec::new();
    swf::avm2::write::Writer::new(&mut abc_bytes)
        .write(abc)
        .unwrap();

    let header = Header {
        compression: swf::Compression::Zlib,
        num_frames: 2,
        ..Header::default_with_swf_version(15)
    };
    let tags = vec![
        Tag::SymbolClass(vec![SymbolClassLink {
            id: 1,
            class_name: swf::SwfStr::from_utf8_str("Pad_1"),
        }]),
        Tag::DoAbc2(DoAbc2 {
            flags: DoAbc2Flag::LAZY_INITIALIZE,
            name: swf::SwfStr::from_utf8_str("map"),
            data: &abc_bytes,
        }),
        Tag::FrameLabel(FrameLabel {
            label: swf::SwfStr::from_utf8_str("Enter"),
            is_anchor: false,
        }),
        Tag::PlaceObject(Box::new(PlaceObject {
            version: 2,
            action: PlaceObjectAction::Place(1),
            depth: 1,
            matrix: Some(swf::Matrix::translate(
                Twips::from_pixels(100.0),
                Twips::from_pixels(200.0),
            )),
            color_transform: None,
            ratio: None,
            name: Some(swf::SwfStr::from_utf8_str("Spawn")),
            clip_depth: None,
            class_name: None,
            filters: None,
            background_color: None,
            clip_actions: None,
            has_image: false,
            is_bitmap_cached: None,
            is_visible: None,
            amf_data: None,
            blend_mode: None,
        })),
        Tag::ShowFrame,
        Tag::FrameLabel(FrameLabel {
            label: swf::SwfStr::from_utf8_str("r3"),
            is_anchor: false,
        }),
        Tag::PlaceObject(Box::new(PlaceObject {
            version: 2,
            action: PlaceObjectAction::Replace(1),
            depth: 1,
            matrix: Some(swf::Matrix::translate(
                Twips::from_pixels(50.0),
                Twips::from_pixels(200.0),
            )),
            color_transform: None,
            ratio: None,
            name: Some(swf::SwfStr::from_utf8_str("Left")),
            clip_depth: None,
            class_name: None,
            filters: None,
            background_color: None,
            clip_actions: None,
            has_image: false,
            is_bitmap_cached: None,
            is_visible: None,
            amf_data: None,
            blend_mode: None,
        })),
        Tag::ShowFrame,
        Tag::End,
    ];
    let mut out = Vec::new();
    swf::write_swf(&header, &tags, &mut out).unwrap();
    out
}

fn read_frame(stream: &mut std::net::TcpStream, buf: &mut Vec<u8>) -> Option<String> {
    let mut tmp = [0u8; 4096];
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == 0) {
            let frame = String::from_utf8_lossy(&buf[..pos]).into_owned();
            buf.drain(..=pos);
            return Some(frame);
        }
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
    }
}

/// The answer to `retrieveUserData` for Questwalker.
fn own_data(uid: i64) -> String {
    json!({ "t": "xt", "b": { "r": -1, "o": {
        "cmd": "initUserData", "uid": uid,
        "data": { "strUsername": "Questwalker", "CharID": 10, "intGold": 5 }
    } } })
    .to_string()
}

fn send_frame(stream: &mut std::net::TcpStream, msg: &str) {
    stream.write_all(msg.as_bytes()).unwrap();
    stream.write_all(&[0]).unwrap();
    stream.flush().unwrap();
}

#[test]
fn live_driver_lifecycle_map_meta_mtcid_hooks_and_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
    let addr = listener.local_addr().unwrap();

    let r3_moves = Arc::new(AtomicUsize::new(0));
    let got_hook_item = Arc::new(AtomicBool::new(false));
    let r3_moves_srv = r3_moves.clone();
    let got_hook_srv = got_hook_item.clone();
    let (joined_tx, joined_rx) = std::sync::mpsc::channel();
    let (door_tx, door_rx) = std::sync::mpsc::channel();
    let (checked_tx, checked_rx) = std::sync::mpsc::channel();

    let server_handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();

        // 1. verChk -> apiOK
        let f1 = read_frame(&mut stream, &mut buf).unwrap();
        assert!(f1.contains("verChk"), "expected verChk, got {f1}");
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );

        // 2. login -> logOK + loginResponse
        let f2 = read_frame(&mut stream, &mut buf).unwrap();
        assert!(f2.contains("login"), "expected login, got {f2}");
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='logOK' r='0'><login n='Questwalker' id='777' mod='0'/></body></msg>",
        );
        send_frame(&mut stream, "%xt%loginResponse%-1%true%777%Questwalker%ok%");

        // 3. firstJoin -> moveToArea + acceptQuest(42) + mtcid(3)
        let f3 = read_frame(&mut stream, &mut buf).unwrap();
        assert!(f3.contains("firstJoin"), "expected firstJoin, got {f3}");

        let move_to_area = json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 1001,
                    "areaName": "testmap-1",
                    "strMapName": "testmap",
                    "strMapFileName": "Test/town-TestMap.swf",
                    "uoBranch": [{
                        "uoName": "questwalker",
                        "strUsername": "Questwalker",
                        "entID": 777,
                        "strFrame": "Enter",
                        "strPad": "Spawn",
                        "intHP": 2000,
                        "intHPMax": 2000,
                        "intMP": 100,
                        "intMPMax": 100,
                        "intState": 1
                    }],
                    "monBranch": [
                        { "MonMapID": 6, "MonID": 1, "intHP": 100, "intHPMax": 100, "intState": 1 },
                        { "MonMapID": 7, "MonID": 1, "intHP": 100, "intHPMax": 100, "intState": 1 }
                    ],
                    "mondef": [],
                    "monmap": [
                        { "MonMapID": 6, "MonID": 1, "strFrame": "r3" },
                        { "MonMapID": 7, "MonID": 1, "strFrame": "r3" }
                    ]
                }
            }
        });
        send_frame(&mut stream, &move_to_area.to_string());

        let accept_quest = json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "acceptQuest",
                    "QuestID": 42,
                    "bSuccess": 1
                }
            }
        });
        send_frame(&mut stream, &accept_quest.to_string());

        send_frame(
            &mut stream,
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iIndex":5,"iValue":2}}}"#,
        );

        // Once the join's own packets are through (its `moveToCell` counts as a cell change too)
        // and the client is ready, send mtcid(3): it alone moves us into r3, whose hook asks for
        // item 999.
        while let Some(pkt) = read_frame(&mut stream, &mut buf) {
            assert!(!pkt.contains("%getMapItem%"), "asked too early: {pkt}");
            if pkt.contains("%retrieveUserData%") {
                send_frame(&mut stream, &own_data(777));
            }
            if pkt.contains("%retrieveInventory%") {
                break;
            }
        }
        joined_tx.send(()).unwrap();
        door_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        send_frame(&mut stream, "%xt%mtcid%1001%3%");

        // Both monsters die, 7 with its item already in the bag; the second packet about the dead
        // monster 6 isn't another death.
        for o in [
            json!({ "cmd": "addItems", "items": { "55": { "ItemID": 55, "bTemp": true, "iQty": 1 } } }),
            json!({ "cmd": "ct", "m": {
                "6": { "intHP": 0, "intState": 0 },
                "7": { "intHP": 0, "intState": 0 }
            } }),
            json!({ "cmd": "ct", "m": { "6": { "intHP": 0 } } }),
        ] {
            let pkt = json!({ "t": "xt", "b": { "r": -1, "o": o } });
            send_frame(&mut stream, &pkt.to_string());
        }

        // Read outbound packets until we see all hook getMapItems.
        let mut asked = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            let Some(pkt) = read_frame(&mut stream, &mut buf) else {
                break;
            };
            if pkt.contains("%moveToCell%") && pkt.contains("%r3%Left%") {
                r3_moves_srv.fetch_add(1, Ordering::SeqCst);
            }
            if pkt.contains("%getMapItem%") && pkt.contains("%999%") {
                got_hook_srv.store(true, Ordering::SeqCst);
            }
            if pkt.contains("%getMapItem%") {
                asked.push(pkt.split('%').nth(5).unwrap_or_default().to_owned());
            }
            if asked.len() >= 3 {
                break;
            }
        }
        assert_eq!(asked, ["999", "994", "998"], "map items asked for");
        // Drop TCP connection to simulate unexpected server disconnect, once the client is done.
        checked_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    });

    let swf_bytes = make_test_map_swf();
    let fetcher: SwfFetcher = Arc::new(move |_url| {
        // Slight delay to prove wait_for_map_meta waits cleanly outside WorldState lock.
        thread::sleep(Duration::from_millis(40));
        Ok(swf_bytes.clone())
    });
    let hooks = MapHookTable::from_json(
        r#"{"maps":{"testmap":{"hooks":[
            {"trigger":"cell_enter","cell":"r3","quest_id":42,"map_item_id":999},
            {"trigger":"monster_death","mon_map_id":6,"quest_id":42,"unless_temp_item":55000,"map_item_id":998},
            {"trigger":"monster_death","mon_map_id":7,"quest_id":42,"unless_temp_item":55,"map_item_id":997},
            {"trigger":"monster_death","mon_map_id":6,"quest_id":43,"map_item_id":996},
            {"trigger":"cell_enter","cell":"r3","quest_value":[5,1],"map_item_id":995},
            {"trigger":"cell_enter","cell":"r3","quest_value":[5,2],"map_item_id":994}
        ]}}}"#,
    )
    .unwrap();

    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1/maps/".into(),
        swf_fetcher: Some(fetcher),
        map_hooks: hooks,
        data_dir: None,
        vparam_override: Some("R9999".into()),
        first_join_delay: Duration::from_millis(20),
        proxy: None,
    };

    let bot = Bot::new();
    let game_loaded = Arc::new(AtomicBool::new(false));
    let conn_lost = Arc::new(AtomicBool::new(false));
    {
        let gl = game_loaded.clone();
        let cl = conn_lost.clone();
        bot.events.subscribe(move |ev| match ev {
            BotEvent::GameLoaded => gl.store(true, Ordering::SeqCst),
            BotEvent::ConnectionLost => cl.store(true, Ordering::SeqCst),
            _ => {}
        });
    }

    let host =
        ProtocolHost::live_with_config(bot.clone(), cfg, Arc::new(SystemClock)).expect("live host");
    bot.set_host(Some(host.clone()));
    host.start();

    // Wait for requestLoadGame -> loadClient -> loaded.
    let start = Instant::now();
    while !game_loaded.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        game_loaded.load(Ordering::SeqCst),
        "GameLoaded event should fire"
    );

    // Seed login credentials & connect to our fake SmartFox server.
    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok_test" }),
        vec![json!({ "sName": "Twig", "sIP": addr.ip().to_string(), "iPort": addr.port() })],
    );
    let clicked = host
        .call("clickServer", vec![FlashArg::String("Twig".into())])
        .unwrap();
    assert_eq!(clicked, "true");

    // Wait until moveToArea arrives and map labels are populated via MapMetaLoader.
    let wait_map = Instant::now();
    let mut labels = String::new();
    while wait_map.elapsed() < Duration::from_secs(4) {
        let map_name = host
            .call(
                "getGameObject",
                vec![FlashArg::String("world.strMapName".into())],
            )
            .unwrap();
        if map_name == "\"testmap\"" {
            labels = host
                .call(
                    "getGameObject",
                    vec![FlashArg::String("world.map.currentScene.labels".into())],
                )
                .unwrap();
            if labels.contains("Enter") && labels.contains("r3") {
                break;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        labels.contains("Enter") && labels.contains("r3"),
        "expected map SWF labels, got {labels}"
    );

    // FlashHost::loaded_swf serves uncompressed FWS bytes for Grabber / /map?items=1.
    let loaded_swf = host
        .loaded_swf("town-TestMap.swf")
        .expect("loaded_swf should return map SWF");
    assert_eq!(&loaded_swf[..3], b"FWS");

    // mtcid(3) moves us before anything else does, and wakes what waits for a cell change.
    joined_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mark = bot.control.mark();
    door_tx.send(()).unwrap();
    let wait_door = Instant::now();
    while !bot.control.fired_since(&mark, Topics::CELL)
        && wait_door.elapsed() < Duration::from_secs(3)
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        bot.control.fired_since(&mark, Topics::CELL),
        "mtcid(3) should say the cell changed"
    );
    {
        let world = host.world();
        let w = world.read();
        assert_eq!((w.str_frame.as_str(), w.str_pad.as_str()), ("r3", "Left"));
    }

    // jumpCorrectRoom auto-corrects nonexistent pad "Right" on "r3" to "Left" (clientOnly=true).
    host.call(
        "jumpCorrectRoom",
        vec![
            FlashArg::String("r3".into()),
            FlashArg::String("Right".into()),
            FlashArg::Bool(true),
            FlashArg::Bool(true),
        ],
    )
    .unwrap();
    assert_eq!(host.world().read().str_pad, "Left");

    // With autoCorrect=false, jumpCorrectRoom keeps the requested pad as-is.
    host.call(
        "jumpCorrectRoom",
        vec![
            FlashArg::String("r3".into()),
            FlashArg::String("CustomPad".into()),
            FlashArg::Bool(false),
            FlashArg::Bool(true),
        ],
    )
    .unwrap();
    assert_eq!(host.world().read().str_pad, "CustomPad");

    checked_tx.send(()).unwrap();
    // Wait for the server thread to observe the cell_enter hook's getMapItem.
    server_handle.join().expect("server thread finished");
    assert_eq!(
        r3_moves.load(Ordering::SeqCst),
        0,
        "mtcid(3) moves only the client: the server has already moved us"
    );
    assert!(
        got_hook_item.load(Ordering::SeqCst),
        "cell_enter hook on r3 should send getMapItem 999"
    );

    // Unexpected server close should fire BotEvent::ConnectionLost.
    let wait_disc = Instant::now();
    while !conn_lost.load(Ordering::SeqCst) && wait_disc.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        conn_lost.load(Ordering::SeqCst),
        "server drop should emit ConnectionLost"
    );

    // Dropping host + bot cleanly shuts down LiveDriver's runtime without panicking.
    bot.set_host(None);
    drop(host);
}

#[test]
fn reset_connection_invalidates_inflight_login_and_disconnects_session() {
    use std::sync::mpsc;

    // 1. Local HTTP auth server that holds the first login request until released, then replies 503.
    let http_listener = TcpListener::bind("127.0.0.1:0").expect("bind fake auth");
    let http_addr = http_listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (responded_tx, responded_rx) = mpsc::channel();
    let http_thread = thread::spawn(move || {
        // First request: hold until test calls resetConnectionState, then return HTTP 503.
        let (mut s1, _) = http_listener.accept().expect("accept auth #1");
        s1.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let mut req_buf = [0u8; 2048];
        let _ = s1.read(&mut req_buf);
        let _ = accepted_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
        let _ = s1.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 11\r\nConnection: close\r\n\r\nUnavailable",
        );
        let _ = s1.flush();
        drop(s1);
        let _ = responded_tx.send(());

        // Second request: succeed immediately with a valid login JSON response.
        let (mut s2, _) = http_listener.accept().expect("accept auth #2");
        s2.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let _ = s2.read(&mut req_buf);
        let body = r#"{"login":{"bSuccess":1,"sToken":"tok_retry","unm":"Questwalker","userid":1},"servers":[{"sName":"Twig","sIP":"127.0.0.1","iPort":5588,"bOnline":1,"iCount":10,"iMax":1000}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = s2.write_all(resp.as_bytes());
        let _ = s2.flush();
    });

    // 2. Local TCP server to verify `resetConnectionState` closes an active session socket.
    let sfs_listener = TcpListener::bind("127.0.0.1:0").expect("bind fake sfs");
    let sfs_addr = sfs_listener.local_addr().unwrap();
    let (sfs_connected_tx, sfs_connected_rx) = mpsc::channel();
    let (sfs_eof_tx, sfs_eof_rx) = mpsc::channel();
    let sfs_thread = thread::spawn(move || {
        let (mut sock, _) = sfs_listener.accept().expect("accept sfs");
        sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut frame_buf = Vec::new();
        let _ = read_frame(&mut sock, &mut frame_buf); // verChk
        send_frame(
            &mut sock,
            "<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        let _ = read_frame(&mut sock, &mut frame_buf); // login
        send_frame(&mut sock, "%xt%loginResponse%-1%true%1%Questwalker%");
        let _ = sfs_connected_tx.send(());
        // Wait until the client closes the socket on `resetConnectionState`.
        let mut buf = [0u8; 256];
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match sock.read(&mut buf) {
                Ok(0) => {
                    let _ = sfs_eof_tx.send(true);
                    return;
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        let _ = sfs_eof_tx.send(false);
    });

    let cfg = LiveConfig {
        auth_base_url: format!("http://{http_addr}"),
        maps_base_url: "http://127.0.0.1:1".into(),
        swf_fetcher: Some(Arc::new(|_| Err("unused".into()))),
        map_hooks: MapHookTable::default(),
        data_dir: None,
        vparam_override: Some("5.33".into()),
        first_join_delay: Duration::from_millis(20),
        proxy: None,
    };
    let bot = Bot::new();
    let host =
        ProtocolHost::live_with_config(bot.clone(), cfg, Arc::new(SystemClock)).expect("live host");
    bot.set_host(Some(host.clone()));

    // Start login #1; wait until the fake HTTP server has received it.
    host.call(
        "callGameFunction",
        vec![
            FlashArg::String("login".into()),
            FlashArg::String("Questwalker".into()),
            FlashArg::String("secret".into()),
        ],
    )
    .unwrap();
    accepted_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("fake auth should receive login #1");

    // Simulate `wait_for_server_list` timing out and calling `resetConnectionState`.
    host.call("resetConnectionState", vec![]).unwrap();

    // Release login #1's late 503 response and give the client task time to observe it.
    let _ = release_tx.send(());
    responded_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("fake auth should finish login #1");
    thread::sleep(Duration::from_millis(150));
    assert!(
        host.world().read().active_modal_message.is_empty(),
        "late 503 after resetConnectionState must not write active_modal_message"
    );

    // Seed a stale modal and verify starting login #2 immediately clears it and succeeds.
    host.world().write().active_modal_message = "stale error".into();
    host.call(
        "callGameFunction",
        vec![
            FlashArg::String("login".into()),
            FlashArg::String("Questwalker".into()),
            FlashArg::String("secret".into()),
        ],
    )
    .unwrap();
    assert!(
        host.world().read().active_modal_message.is_empty(),
        "on_login_requested must immediately clear stale active_modal_message"
    );
    let wait_servers = Instant::now();
    while host.world().read().servers.is_empty() && wait_servers.elapsed() < Duration::from_secs(3)
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(host.world().read().servers.len(), 1);

    // Connect to the fake SmartFox server, then verify `resetConnectionState` closes the TCP socket.
    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok_retry" }),
        vec![
            json!({ "sName": "Twig", "sIP": sfs_addr.ip().to_string(), "iPort": sfs_addr.port() }),
        ],
    );
    assert_eq!(
        host.call("clickServer", vec![FlashArg::String("Twig".into())])
            .unwrap(),
        "true"
    );
    sfs_connected_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("fake sfs should complete loginResponse");

    host.call("resetConnectionState", vec![]).unwrap();
    let got_eof = sfs_eof_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("fake sfs should observe socket result");
    assert!(
        got_eof,
        "resetConnectionState must disconnect the active TCP session"
    );

    http_thread.join().expect("http thread finished");
    sfs_thread.join().expect("sfs thread finished");
    bot.set_host(None);
    drop(host);
}

#[test]
fn initial_area_join_bootstrap_completes_within_relogin_window() {
    /// How long the server takes to answer. The driver checks its delays against the slowest
    /// recorded replies when it's compiled; here only the order counts, not the machine's speed.
    const OWN_DATA_REPLY: Duration = Duration::from_millis(200);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let (boot_tx, boot_rx) = std::sync::mpsc::channel::<(Vec<String>, Duration)>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();

        let _ = read_frame(&mut stream, &mut buf).unwrap();
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );

        let _ = read_frame(&mut stream, &mut buf).unwrap();
        send_frame(&mut stream, "%xt%loginResponse%-1%true%777%Questwalker%");

        let _ = read_frame(&mut stream, &mut buf).unwrap(); // firstJoin
        let join_sent = Instant::now();
        let move_to_area = json!({
            "t": "xt",
            "b": {
                "r": -1,
                "o": {
                    "cmd": "moveToArea",
                    "areaId": 2001,
                    "areaName": "battleon-2",
                    "strMapName": "battleon",
                    "strMapFileName": "town-Battleon.swf",
                    "uoBranch": [{
                        "uoName": "questwalker",
                        "strUsername": "Questwalker",
                        "entID": 777,
                        "strFrame": "Enter",
                        "strPad": "Spawn",
                        "intHP": 2000,
                        "intHPMax": 2000,
                        "intMP": 100,
                        "intMPMax": 100,
                        "intState": 1
                    }],
                    "monBranch": [],
                    "mondef": [],
                    "monmap": []
                }
            }
        });
        send_frame(&mut stream, &move_to_area.to_string());

        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let Some(pkt) = read_frame(&mut stream, &mut buf) else {
                break;
            };
            if let Some(cmd) = pkt.split('%').nth(3)
                && matches!(
                    cmd,
                    "moveToCell" | "retrieveUserDatas" | "retrieveUserData" | "retrieveInventory"
                )
            {
                seen.push(cmd.to_owned());
                if cmd == "retrieveUserData" {
                    let init_user = json!({
                        "t": "xt",
                        "b": {
                            "r": -1,
                            "o": {
                                "cmd": "initUserData",
                                "uid": 777,
                                "data": { "strUsername": "Questwalker", "CharID": 10 }
                            }
                        }
                    });
                    thread::sleep(OWN_DATA_REPLY);
                    send_frame(&mut stream, &init_user.to_string());
                } else if cmd == "retrieveInventory" {
                    let elapsed = join_sent.elapsed();
                    let inv = json!({
                        "t": "xt",
                        "b": {
                            "r": -1,
                            "o": {
                                "cmd": "loadInventoryBig",
                                "items": [{ "ItemID": 1, "sName": "Default Sword", "iQty": 1 }],
                                "hitems": []
                            }
                        }
                    });
                    let _ = boot_tx.send((seen, elapsed));
                    send_frame(&mut stream, &inv.to_string());
                    // Keep socket open until the test finishes checking `player::loaded`.
                    let _ = done_rx.recv_timeout(Duration::from_secs(5));
                    break;
                }
            }
        }
    });

    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1/maps/".into(),
        swf_fetcher: Some(Arc::new(|_| Err("no map swf needed".into()))),
        map_hooks: MapHookTable::default(),
        data_dir: None,
        vparam_override: Some("R9999".into()),
        first_join_delay: Duration::from_millis(20),
        proxy: None,
    };
    let bot = Bot::new();
    let host =
        ProtocolHost::live_with_config(Arc::clone(&bot), cfg, Arc::new(SystemClock)).unwrap();
    bot.set_host(Some(Arc::clone(&host) as Arc<dyn FlashHost>));

    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok_boot" }),
        vec![json!({ "sName": "Gravelyn", "sIP": addr.ip().to_string(), "iPort": addr.port() })],
    );
    assert_eq!(
        host.call("clickServer", vec![FlashArg::String("Gravelyn".into())])
            .unwrap(),
        "true"
    );

    let (seen, elapsed) = boot_rx
        .recv_timeout(Duration::from_secs(4))
        .expect("bootstrap should send retrieveInventory");
    assert_eq!(
        seen,
        vec!["moveToCell", "retrieveUserData", "retrieveInventory",],
        "initial bootstrap packet order"
    );
    assert!(
        elapsed >= OWN_DATA_REPLY + Duration::from_millis(100),
        "retrieveInventory after {elapsed:?}: it must wait for your own data"
    );

    let answered = Instant::now();
    while !turu_bot::api::player::loaded(&bot).unwrap_or(false) {
        assert!(
            answered.elapsed() < Duration::from_secs(5),
            "player.loaded must become true after the bootstrap"
        );
        thread::sleep(Duration::from_millis(20));
    }

    let _ = done_tx.send(());
    server.join().unwrap();
    bot.set_host(None);
    drop(host);
}

/// The maps' own `eventTrigger`: items for dying to a monster, for its falling HP and for enough
/// kills, and the quests a map turns in itself.
#[test]
fn hooks_follow_deaths_hp_and_kills_and_turn_quests_in() {
    /// The account's ID, which `playerDeath` names you by; 777 is only this session's.
    const ACCOUNT: i64 = 70_000_001;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
    let addr = listener.local_addr().unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();
        let json_frame =
            |o: serde_json::Value| json!({ "t": "xt", "b": { "r": -1, "o": o } }).to_string();

        assert!(
            read_frame(&mut stream, &mut buf)
                .unwrap()
                .contains("verChk")
        );
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        assert!(read_frame(&mut stream, &mut buf).unwrap().contains("login"));
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='logOK' r='0'><login n='Questwalker' id='777' mod='0'/></body></msg>",
        );
        send_frame(&mut stream, "%xt%loginResponse%-1%true%777%Questwalker%ok%");
        assert!(
            read_frame(&mut stream, &mut buf)
                .unwrap()
                .contains("firstJoin")
        );

        let me = json!({
            "uoName": "questwalker", "strUsername": "Questwalker", "entID": 777,
            "strFrame": "Enter", "strPad": "Spawn",
            "intHP": 2000, "intHPMax": 2000, "intMP": 100, "intMPMax": 100, "intState": 1
        });
        let monmap = |ids: &[i64]| {
            ids.iter()
                .map(|id| json!({ "MonMapID": id, "MonID": 1, "strFrame": "r3" }))
                .collect::<Vec<_>>()
        };
        let monster = |id: i64| json!({ "MonMapID": id, "MonID": 1, "intHP": 100, "intHPMax": 100, "intState": 1 });
        for o in [
            json!({
                "cmd": "moveToArea", "areaId": 1001, "areaName": "testmap-1",
                "strMapName": "testmap", "strMapFileName": "Test/town-TestMap.swf",
                "uoBranch": [me],
                "monBranch": [monster(6), monster(7), monster(8)],
                "mondef": [],
                "monmap": monmap(&[6, 7, 8])
            }),
            json!({ "cmd": "initUserData", "uid": 777, "data": {
                "strUsername": "Questwalker", "UserID": ACCOUNT
            } }),
            json!({ "cmd": "getQuests", "quests": {
                "42": { "QuestID": 42, "turnin": [{ "ItemID": 78, "iQty": 1 }] },
                "44": { "QuestID": 44, "turnin": [{ "ItemID": 77, "iQty": 1 }] }
            } }),
            json!({ "cmd": "acceptQuest", "QuestID": 42, "bSuccess": 1 }),
            json!({ "cmd": "acceptQuest", "QuestID": 44, "bSuccess": 1 }),
            json!({ "cmd": "acceptQuest", "QuestID": 45, "bSuccess": 1 }),
        ] {
            send_frame(&mut stream, &json_frame(o));
        }
        while let Some(pkt) = read_frame(&mut stream, &mut buf) {
            if pkt.contains("%retrieveInventory%") {
                break;
            }
        }

        let hp = |id: &str, hp: i64| json!({ "cmd": "ct", "m": { id: { "intHP": hp } } });
        let death = |user: i64, mon: i64| json!({ "cmd": "playerDeath", "userID": user, "monPad": mon, "entType": "m" });
        for o in [
            // Somebody else's death, though their account has our session's number.
            death(777, 7),
            death(ACCOUNT, 6),
            // The answer to `getMapItem` 901: what 42 takes.
            json!({ "cmd": "addItems", "items": { "78": { "ItemID": 78, "bTemp": true, "iQty": 1 } } }),
            // Someone turned 45 in before its hook's delay is over.
            json!({ "cmd": "ccqr", "QuestID": 45, "bSuccess": 1 }),
            // 75% isn't below 75% (the death in between marks the time), and below it the hook
            // runs once.
            hp("6", 75),
            death(ACCOUNT, 9),
            hp("6", 74),
            hp("6", 10),
            hp("7", 0),
            // The map is joined again: the kill of 7 no longer counts, and 8, which isn't there
            // any more, didn't die.
            json!({
                "cmd": "moveToArea", "areaId": 1001, "areaName": "testmap-1",
                "strMapName": "testmap", "strMapFileName": "Test/town-TestMap.swf",
                "uoBranch": [me], "monBranch": [monster(6), monster(7)], "mondef": [],
                "monmap": monmap(&[6, 7])
            }),
        ] {
            send_frame(&mut stream, &json_frame(o));
        }
        // Nor did a monster that turns into another one.
        send_frame(&mut stream, "%xt%spcs%-1%7%1%");
        for o in [
            hp("7", 100),
            hp("6", 0),
            death(ACCOUNT, 10),
            hp("6", 100),
            // Both at once, for the same item.
            json!({ "cmd": "ct", "m": { "6": { "intHP": 0 }, "7": { "intHP": 0 } } }),
        ] {
            send_frame(&mut stream, &json_frame(o));
        }

        let mut asked = Vec::new();
        while let Some(pkt) = read_frame(&mut stream, &mut buf) {
            let parts: Vec<&str> = pkt.split('%').collect();
            if matches!(parts.get(3), Some(&("getMapItem" | "tryQuestComplete"))) {
                asked.push(format!("{} {}", parts[3], parts[5..].join("%")));
            }
            // The last one due.
            if pkt.contains("%tryQuestComplete%1001%42%") {
                break;
            }
        }
        asked
    });

    let swf_bytes = make_test_map_swf();
    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1/maps/".into(),
        swf_fetcher: Some(Arc::new(move |_url| Ok(swf_bytes.clone()))),
        map_hooks: MapHookTable::from_json(
            r#"{"maps":{"testmap":{"hooks":[
                {"trigger":"player_death","mon_map_id":6,"quest_id":42,"map_item_id":901,"complete_quest":42,"complete_after_ms":600},
                {"trigger":"player_death","mon_map_id":7,"map_item_id":902},
                {"trigger":"player_death","mon_map_id":6,"complete_quest":43,"complete_item_id":1},
                {"trigger":"player_death","mon_map_id":6,"quest_id":44,"complete_quest":44,"complete_after_ms":300},
                {"trigger":"player_death","mon_map_id":6,"quest_id":45,"complete_quest":45,"complete_after_ms":300},
                {"trigger":"monster_hp","mon_map_id":6,"below_percent":75,"map_item_id":903,"complete_quest":46},
                {"trigger":"monster_death","mon_map_id":6,"min_kills":[[6,7],2],"map_item_id":904},
                {"trigger":"monster_death","mon_map_id":7,"min_kills":[[6,7],2],"map_item_id":904},
                {"trigger":"monster_death","mon_map_id":8,"map_item_id":905},
                {"trigger":"player_death","mon_map_id":9,"map_item_id":906},
                {"trigger":"player_death","mon_map_id":10,"map_item_id":907}
            ]}}}"#,
        )
        .unwrap(),
        data_dir: None,
        vparam_override: Some("R9999".into()),
        first_join_delay: Duration::from_millis(20),
        proxy: None,
    };

    let bot = Bot::new();
    let host =
        ProtocolHost::live_with_config(bot.clone(), cfg, Arc::new(SystemClock)).expect("live host");
    bot.set_host(Some(host.clone()));
    host.start();
    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok_test" }),
        vec![json!({ "sName": "Twig", "sIP": addr.ip().to_string(), "iPort": addr.port() })],
    );
    host.call("clickServer", vec![FlashArg::String("Twig".into())])
        .unwrap();

    assert_eq!(
        server.join().expect("server thread finished"),
        [
            "getMapItem 901%",
            "tryQuestComplete 43%1%false%1%wvz%",
            "getMapItem 906%",
            "getMapItem 903%",
            "tryQuestComplete 46%-1%false%1%wvz%",
            // After joining again.
            "getMapItem 903%",
            "tryQuestComplete 46%-1%false%1%wvz%",
            "getMapItem 907%",
            // It died, so its hook runs again; item 903 was only just asked for.
            "tryQuestComplete 46%-1%false%1%wvz%",
            "getMapItem 904%",
            "tryQuestComplete 42%-1%false%1%wvz%",
        ]
    );
    bot.set_host(None);
}

/// What the game itself sends around a join, in its order (as recorded in `core_story` and
/// `merge_buy`): the players of your cell, one who comes in later, and yourself only once.
#[test]
fn a_join_asks_for_what_the_game_asks_for() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (host_tx, host_rx) = std::sync::mpsc::channel::<Arc<ProtocolHost>>();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();
        let mut next = |stream: &mut std::net::TcpStream| read_frame(stream, &mut buf).unwrap();
        let send = |stream: &mut std::net::TcpStream, o: Value| {
            send_frame(
                stream,
                &json!({ "t": "xt", "b": { "r": -1, "o": o } }).to_string(),
            );
        };
        let player = |uid: i64, name: &str, cell: &str| {
            json!({
                "uoName": name.to_lowercase(), "strUsername": name, "entID": uid,
                "strFrame": cell, "strPad": "Spawn", "intHP": 100, "intState": 1
            })
        };
        let area = |id: i64, name: &str, players: Value| {
            json!({
                "cmd": "moveToArea", "areaId": id, "areaName": format!("{name}-1"),
                "strMapName": name, "strMapFileName": "", "uoBranch": players
            })
        };

        assert!(next(&mut stream).contains("verChk"));
        send_frame(
            &mut stream,
            "<msg t='sys'><body action='apiOK' r='0'></body></msg>",
        );
        assert!(next(&mut stream).contains("login"));
        send_frame(&mut stream, "%xt%loginResponse%-1%true%777%Questwalker%");
        assert_eq!(next(&mut stream), "%xt%zm%firstJoin%1%");
        assert_eq!(next(&mut stream), "%xt%zm%cmd%1%ignoreList%$clearAll%");

        send_frame(
            &mut stream,
            "<msg t='sys'><body action='joinOK' r='2'></body></msg>",
        );
        send(
            &mut stream,
            area(
                2,
                "battleon",
                json!([
                    player(20, "Moonfarer", "Enter"),
                    player(21, "Duskwarden", "Enter2"),
                    player(22, "Dawnrider", "Enter"),
                    player(25, "Stormcaller", "r3"),
                    player(777, "Questwalker", "Enter")
                ]),
            ),
        );
        // The game asks for the war's state before it knows the new room.
        assert_eq!(next(&mut stream), "%xt%zm%loadWarVars%1%");
        assert_eq!(next(&mut stream), "%xt%zm%moveToCell%2%Enter%Spawn%");
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserData%2%777%");
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserDatas%2%20%22%");
        send_frame(&mut stream, &own_data(777));
        assert_eq!(next(&mut stream), "%xt%zm%retrieveInventory%2%777%");
        assert_eq!(next(&mut stream), "%xt%zm%cmd%1%guildrefresh%");
        send(
            &mut stream,
            json!({ "cmd": "loadInventoryBig", "items": [{ "ItemID": 1, "iQty": 1 }] }),
        );
        assert_eq!(next(&mut stream), "%xt%zm%mailList%2%0%");

        // One comes in, then walks about; another goes elsewhere.
        send(
            &mut stream,
            json!({ "cmd": "uotls", "unm": "emberfall", "o": player(23, "Emberfall", "Enter") }),
        );
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserData%2%23%");
        send_frame(
            &mut stream,
            "%xt%uotls%-1%emberfall%strFrame:Enter,strPad:Spawn,tx:5,ty:5%",
        );
        send(
            &mut stream,
            json!({ "cmd": "uotls", "unm": "nightvale", "o": player(24, "Nightvale", "r9") }),
        );
        send_frame(&mut stream, "%xt%server%-1%settled%");

        // Another cell: who is there, once.
        let host = host_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        while !host.world().read().uo_tree.contains_key("nightvale") {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        let jump = |cell: &str| {
            host.call(
                "callGameFunction",
                vec!["world.moveToCell".into(), cell.into(), "Spawn".into()],
            )
            .unwrap();
        };
        jump("Enter2");
        assert_eq!(next(&mut stream), "%xt%zm%moveToCell%2%Enter2%Spawn%");
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserDatas%2%21%");
        jump("Enter");
        assert_eq!(next(&mut stream), "%xt%zm%moveToCell%2%Enter%Spawn%");
        // A move the server isn't told of asks as well.
        host.call(
            "jumpCorrectRoom",
            vec!["r3".into(), "Spawn".into(), false.into(), true.into()],
        )
        .unwrap();
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserDatas%2%25%");

        // The next map: its players, and nothing about yourself.
        send(
            &mut stream,
            area(
                9,
                "yulgar",
                json!([
                    player(20, "Moonfarer", "Enter"),
                    player(777, "Questwalker", "Enter")
                ]),
            ),
        );
        assert_eq!(next(&mut stream), "%xt%zm%moveToCell%9%Enter%Spawn%");
        assert_eq!(next(&mut stream), "%xt%zm%retrieveUserDatas%9%20%");
        // Your data is still there, with where you are now.
        let world = host.world();
        let mut world = world.write();
        assert_eq!(world.my_obj_data["intGold"], 5);
        world.my_obj_data.insert("intGold".into(), json!(6));
        let mine = world.avatar(777).unwrap();
        assert_eq!(
            (&mine["intGold"], &mine["strFrame"]),
            (&json!(6), &json!("Enter"))
        );
    });

    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1/maps/".into(),
        swf_fetcher: Some(Arc::new(|_| Err("no map swf needed".into()))),
        map_hooks: MapHookTable::default(),
        data_dir: None,
        vparam_override: Some("5.33".into()),
        first_join_delay: Duration::from_millis(1),
        proxy: None,
    };
    let bot = Bot::new();
    let host =
        ProtocolHost::live_with_config(Arc::clone(&bot), cfg, Arc::new(SystemClock)).unwrap();
    host.world().write().set_login(
        "Questwalker",
        "secret",
        json!({ "unm": "Questwalker", "sToken": "tok" }),
        vec![json!({ "sName": "Twig", "sIP": addr.ip().to_string(), "iPort": addr.port() })],
    );
    host.call("clickServer", vec!["Twig".into()]).unwrap();
    host_tx.send(Arc::clone(&host)).unwrap();
    server.join().unwrap();
}

/// A login given up before its inventory came leaves nothing for the next one: a map's name left
/// over would keep `loadWarVars` from being asked, a guild `guildrefresh`.
#[test]
fn a_login_given_up_early_leaves_nothing_behind() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let cfg = LiveConfig {
        auth_base_url: "http://127.0.0.1:1".into(),
        maps_base_url: "http://127.0.0.1:1/maps/".into(),
        swf_fetcher: Some(Arc::new(|_| Err("no map swf needed".into()))),
        map_hooks: MapHookTable::default(),
        data_dir: None,
        vparam_override: Some("5.33".into()),
        first_join_delay: Duration::from_millis(1),
        proxy: None,
    };
    let host = ProtocolHost::live_with_config(Bot::new(), cfg, Arc::new(SystemClock)).unwrap();
    {
        let world = host.world();
        let mut world = world.write();
        world.set_login(
            "Questwalker",
            "secret",
            json!({ "unm": "Questwalker", "sToken": "tok" }),
            vec![json!({ "sName": "Twig", "sIP": addr.ip().to_string(), "iPort": addr.port() })],
        );
        world.connected = true;
        world.uid = 777;
        world.str_map_name = "battleon".into();
        world
            .my_obj_data
            .insert("guild".into(), json!({ "Name": "Test Guild" }));
    }
    host.call("resetConnectionState", vec![]).unwrap();
    host.call("clickServer", vec!["Twig".into()]).unwrap();
    let world = host.world();
    let world = world.read();
    assert_eq!(world.str_map_name, "");
    assert!(world.my_obj_data.is_empty());
}
