//! The web monitor over real HTTP, with a bot whose game isn't connected.

use reqwest::blocking::Client;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::monitor::Hub;
use turu_bot::monitor::hub::Source;
use turu_bot::monitor::push::{ReportTo, Reporter};
use turu_bot::monitor::server::{Key, Server};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const PUSH_KEY: &str = "fedcba9876543210fedcba9876543210";

fn start() -> (Arc<Bot>, Server, String) {
    start_with(true)
}

fn start_with(allow_control: bool) -> (Arc<Bot>, Server, String) {
    crate::common::data_dir();
    let bot = Bot::new();
    let tab = bot.clone();
    let hub = Hub::new(None);
    hub.set_tabs(Arc::new(move || {
        vec![Source {
            id: "tab:0".into(),
            label: "Tab 1".into(),
            bot: tab.clone(),
        }]
    }));
    hub.refresh_tabs();
    hub.start();
    let server = Server::start(
        "127.0.0.1:0".parse().unwrap(),
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        hub,
        "test".into(),
        allow_control,
    )
    .unwrap();
    let base = format!("http://{}", server.addr());
    (bot, server, base)
}

fn post(url: &str, origin: Option<&str>, key: Option<&str>) -> (u16, Value) {
    let mut request = crate::common::http().post(url);
    if let Some(origin) = origin {
        request = request.header(reqwest::header::ORIGIN, origin);
    }
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = request.send().unwrap();
    let status = response.status().as_u16();
    (
        status,
        serde_json::from_str(&response.text().unwrap()).unwrap_or(Value::Null),
    )
}

fn get(url: &str, host: Option<&str>, key: Option<&str>) -> (u16, String) {
    let mut request = crate::common::http().get(url);
    if let Some(host) = host {
        request = request.header(reqwest::header::HOST, host);
    }
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = request.send().unwrap();
    (response.status().as_u16(), response.text().unwrap())
}

#[test]
fn serves_the_page_to_anyone_and_the_state_with_the_key() {
    let (_bot, _server, base) = start();
    let (status, page) = get(&format!("{base}/"), Some("my-pc.tail1234.ts.net"), None);
    assert_eq!(status, 200);
    assert!(page.contains("<title>Turu Monitor &amp; Control</title>"));

    // A browser on this computer needs no key.
    let (status, body) = get(&format!("{base}/api/state"), None, None);
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["version"], "test");
    assert_eq!(state["bots"][0]["id"], "tab:0");
    assert_eq!(state["bots"][0]["label"], "Tab 1");
    assert_eq!(state["bots"][0]["hour"].as_array().unwrap().len(), 30);
    assert_eq!(state["capabilities"]["commands"], true);

    // A proxy (Tailscale Serve) or a rebound DNS name connects from loopback with another host.
    let other = Some("my-pc.tail1234.ts.net");
    assert_eq!(get(&format!("{base}/api/state"), other, None).0, 401);
    assert_eq!(
        get(
            &format!("{base}/api/state"),
            other,
            Some("wrong-key-wrong-key")
        )
        .0,
        401
    );
    assert_eq!(get(&format!("{base}/api/state"), other, Some(KEY)).0, 200);

    let deleted = crate::common::http()
        .delete(format!("{base}/api/state"))
        .send()
        .unwrap();
    assert_eq!(deleted.status().as_u16(), 405);
    assert_eq!(get(&format!("{base}/api/nothing"), None, None).0, 404);
}

/// Every file the page names is served, with the type `nosniff` asks for, and nothing in the page
/// needs what its policy refuses.
#[test]
fn serves_the_pages_files() {
    let (_bot, _server, base) = start();
    let fetch = |path: &str| {
        let response = crate::common::http()
            .get(format!("{base}{path}"))
            .header(reqwest::header::HOST, "my-pc.tail1234.ts.net")
            .send()
            .unwrap();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_owned())
                .unwrap_or_default()
        };
        let (kind, policy) = (header("content-type"), header("content-security-policy"));
        let status = response.status().as_u16();
        (status, kind, policy, response.bytes().unwrap().to_vec())
    };
    let (_, _, policy, page) = fetch("/");
    assert!(policy.contains("script-src 'self'") && !policy.contains("unsafe"));
    let page = String::from_utf8(page).unwrap();
    let http_urls = regex::Regex::new(r#"(?i)http://[^\s"'`<>\\)]*"#).unwrap();
    let style_tag = regex::Regex::new(r"(?i)<style\b").unwrap();
    let inline_style = regex::Regex::new(r"(?i)\sstyle\s*=").unwrap();
    let script_tags = regex::Regex::new(r"(?is)<script\b([^>]*)>(.*?)</script>").unwrap();
    let local_script_src = regex::Regex::new(r#"(?i)(?:^|\s)src=["']/assets/[^"']+["']"#).unwrap();
    assert!(!style_tag.is_match(&page), "index.html contains <style>");
    assert!(
        !inline_style.is_match(&page),
        "index.html contains inline style="
    );
    assert!(
        http_urls.find(&page).is_none(),
        "index.html contains http:// URL"
    );
    let mut script_count = 0usize;
    for cap in script_tags.captures_iter(&page) {
        script_count += 1;
        let attrs = &cap[1];
        let body = &cap[2];
        assert!(
            body.trim().is_empty(),
            "index.html contains inline script body"
        );
        assert!(
            local_script_src.is_match(attrs),
            "index.html <script> must load a local /assets/ file: {attrs}"
        );
    }
    assert!(script_count > 0, "index.html missing module script tag");

    let names = regex::Regex::new(
        r#"(?:(?:from|import) ["']|(?:src=|href=|"src": ?|url\()["']?)(\.?/[^"')\s]+)"#,
    )
    .unwrap();
    let named = |text: &str| -> Vec<String> {
        names
            .captures_iter(text)
            .map(|c| c[1].to_owned())
            .filter(|n| n.len() > 1)
            .map(|n| match n.strip_prefix("./") {
                Some(file) => format!("/assets/{file}"),
                None => n,
            })
            .collect()
    };
    let mut waiting = named(&page);
    // Registered by the page, from the root: there it looks after all of it.
    waiting.push("/sw.js".into());
    // W3C XML/DOM namespace URIs required verbatim by DOM APIs (`createElementNS` / `setAttributeNS`)
    // inside Svelte 5's runtime. Allowed in JS only; never network URLs.
    const ALLOWED_JS_HTTP_NAMESPACES: [&str; 4] = [
        "http://www.w3.org/1999/xhtml",
        "http://www.w3.org/1999/xlink",
        "http://www.w3.org/2000/svg",
        "http://www.w3.org/1998/Math/MathML",
    ];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(path) = waiting.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let (status, kind, _, bytes) = fetch(&path);
        assert_eq!(status, 200, "{path}");
        let wanted = match path.rsplit('.').next().unwrap() {
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "woff2" => "font/woff2",
            "png" => "image/png",
            "svg" => "image/svg+xml",
            "txt" => "text/plain; charset=utf-8",
            "webmanifest" => "application/manifest+json",
            other => panic!("{path}: what type is .{other}?"),
        };
        assert_eq!(kind, wanted, "{path}");
        assert!(!bytes.is_empty(), "{path}");
        if matches!(path.rsplit('.').next(), Some("js" | "css" | "webmanifest")) {
            let text = String::from_utf8(bytes).unwrap();
            // The policy blocks both, without a word but in the console.
            assert!(!text.contains("style=\""), "{path} writes an inline style");
            let allow_dom_ns = path.ends_with(".js");
            let bad_http: Vec<&str> = http_urls
                .find_iter(&text)
                .map(|m| m.as_str())
                .filter(|url| !allow_dom_ns || !ALLOWED_JS_HTTP_NAMESPACES.contains(url))
                .collect();
            assert!(
                bad_http.is_empty(),
                "{path} contains disallowed http:// URL(s): {bad_http:?}"
            );
            waiting.extend(named(&text));
        }
    }
    for path in [
        "/assets/app.js",
        "/assets/style.css",
        "/assets/archivo.woff2",
        "/assets/archivo-OFL.txt",
        "/manifest.webmanifest",
    ] {
        assert!(seen.contains(path), "{path} is named nowhere: {seen:?}");
    }
    // Only the listed files.
    for path in [
        "/assets/",
        "/assets/nothing.js",
        "/assets/..%2findex.html",
        "/style.css",
    ] {
        let response = crate::common::http()
            .get(format!("{base}{path}"))
            .send()
            .unwrap();
        assert_eq!(response.status().as_u16(), 404, "{path}");
    }
    // reqwest resolves `..` before it asks; a request written by hand doesn't.
    let mut raw = std::net::TcpStream::connect(base.strip_prefix("http://").unwrap()).unwrap();
    raw.write_all(
        b"GET /assets/../index.html HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .unwrap();
    let mut answer = Vec::new();
    raw.read_to_end(&mut answer).unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 404"));
}

#[test]
fn streams_snapshots_while_watched() {
    let (_bot, _server, base) = start();
    let response = Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap()
        .get(format!("{base}/api/events"))
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    // The stream makes the sampler read the bot; its snapshot shows up within a few frames.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut lines = BufReader::new(response).lines();
    let snapshot = loop {
        assert!(Instant::now() < deadline, "no snapshot in the stream");
        let line = lines.next().unwrap().unwrap();
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        let state: Value = serde_json::from_str(data).unwrap();
        let snapshot = &state["bots"][0]["snapshot"];
        if !snapshot.is_null() {
            break snapshot.clone();
        }
    };
    assert_eq!(snapshot["state"], "notLoaded");
    assert_eq!(snapshot["script"]["running"], false);
}

#[test]
fn takes_commands_from_its_own_page_or_with_the_key() {
    let (bot, _server, base) = start();
    let own = base.as_str();
    let stop = format!("{base}/api/bots/tab%3A0/script/stop");
    let (status, body) = post(&stop, Some(own), None);
    assert_eq!(
        (status, &body["running"]),
        (200, &serde_json::json!(false)),
        "{body}"
    );
    // Another site's page, or a request with neither Origin nor key, is refused.
    assert_eq!(post(&stop, Some("https://evil.example"), None).0, 403);
    assert_eq!(post(&stop, Some("https://evil.example"), Some(KEY)).0, 403);
    assert_eq!(post(&stop, None, None).0, 403);
    assert_eq!(post(&stop, None, Some(KEY)).0, 200);

    // The control API's own refusals come through.
    let pause = format!("{base}/api/bots/tab:0/script/pause");
    assert_eq!(post(&pause, Some(own), None).0, 409);
    // Only the listed routes.
    assert_eq!(
        post(&format!("{base}/api/bots/tab:0/options"), Some(own), None).0,
        404
    );
    assert_eq!(
        post(
            &format!("{base}/api/bots/tab:9/script/stop"),
            Some(own),
            None
        )
        .0,
        404
    );
    assert_eq!(
        post(&format!("{base}/api/bots/tab:0/forget"), Some(own), None).0,
        409
    );

    // Logs and details.
    bot.log("hello from the monitor");
    let (status, body) = get(
        &format!("{base}/api/bots/tab:0/log?type=script"),
        None,
        None,
    );
    assert_eq!(status, 200);
    let log: Value = serde_json::from_str(&body).unwrap();
    let lines = log["lines"].as_array().unwrap();
    assert!(lines.iter().any(|l| l["text"] == "hello from the monitor"));
    assert_eq!(
        get(
            &format!("{base}/api/bots/tab:0/log?type=packet"),
            None,
            None
        )
        .0,
        400
    );
    let (status, body) = get(&format!("{base}/api/bots/tab:0"), None, None);
    assert_eq!(status, 200);
    let detail: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(detail["kind"], "tab");
    assert!(detail["events"].is_array() && detail["history"].is_array());
}

#[test]
fn refuses_commands_without_allow_control() {
    let (_bot, _server, base) = start_with(false);
    let (status, body) = get(&format!("{base}/api/state"), None, None);
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["allowControl"],
        false
    );
    let stop = format!("{base}/api/bots/tab:0/script/stop");
    assert_eq!(post(&stop, Some(&base), Some(KEY)).0, 403);
}

#[test]
fn frees_its_port_when_dropped() {
    let (_bot, server, _base) = start();
    let addr = server.addr();
    drop(server);
    let again = Server::start(
        addr,
        Key::new(KEY.into()),
        Key::new(PUSH_KEY.into()),
        Hub::new(None),
        "test".into(),
        true,
    );
    assert!(again.is_ok(), "{:?}", again.err());
    drop(again);
    let short = Server::start(
        addr,
        Key::new("short".into()),
        Key::new(PUSH_KEY.into()),
        Hub::new(None),
        "".into(),
        true,
    );
    assert!(short.is_err());
}

/// A real `turu` client launched by Army reaches the hub through its `/snapshot`. Needs the
/// app built: `TURU_EXE=target/debug/turu cargo test -p turu_bot --test monitor -- --ignored`.
#[test]
#[ignore = "launches the turu app (TURU_EXE)"]
fn army_clients_reach_the_hub() {
    let exe = std::env::var("TURU_EXE").expect("TURU_EXE: the turu app to launch");
    let hub = Hub::new(None);
    let army = turu_bot::army::Army::new(exe.into());
    army.set_hub(hub.clone());
    let client = army
        .launch(turu_bot::army::Launch {
            username: "monitortest".into(),
            headless: true,
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let snapshot = loop {
        if let Some(snapshot) = hub.army_snapshot("monitortest") {
            break snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "no snapshot: {:?}",
            client.state()
        );
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(client.state().answered);
    let view = hub
        .views()
        .into_iter()
        .find(|v| v.id == "army:monitortest")
        .unwrap();
    assert!(view.online);
    // Its own process: read by the client, so a separate one from this test's.
    eventually("the client's process reading", || {
        hub.views()
            .into_iter()
            .find(|v| v.id == "army:monitortest")
            .and_then(|v| v.process)
            .is_some_and(|p| p.rss > 1 << 20)
    });
    assert!(matches!(
        hub.control("army:monitortest"),
        Some(turu_bot::monitor::hub::Control::Army(..))
    ));
    drop(snapshot);
    army.close("monitortest");
    assert!(hub.views().is_empty());
}

/// Waits up to 20 s for `check`.
fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A remote machine's hub with one tab, reporting to the monitor at `base`.
fn remote(base: &str, accept_commands: bool) -> (Arc<Bot>, Arc<Hub>, Reporter) {
    let bot = Bot::new();
    let tab = bot.clone();
    let hub = Hub::new(None);
    hub.set_tabs(Arc::new(move || {
        vec![Source {
            id: "tab:0".into(),
            label: "Tab 1".into(),
            bot: tab.clone(),
        }]
    }));
    hub.start();
    let reporter = Reporter::start(
        hub.clone(),
        ReportTo {
            url: format!("{base}/"),
            push_key: PUSH_KEY.into(),
            machine: "vps 1".into(),
            accept_commands,
            allow_raw_packets: false,
            version: "test".into(),
        },
    )
    .unwrap();
    (bot, hub, reporter)
}

#[test]
fn remote_machines_report_and_take_commands() {
    let (_bot, _server, base) = start();
    let (remote_bot, _remote_hub, reporter) = remote(&base, true);
    remote_bot.log("hello from the vps");
    let id = format!("remote:vps 1:{}:tab:0", turu_bot::monitor::push::instance());
    let id = id.as_str();
    eventually("the remote tab on the page", || {
        let (_, body) = get(&format!("{base}/api/state"), None, None);
        let state: Value = serde_json::from_str(&body).unwrap();
        state["bots"].as_array().unwrap().iter().any(|b| {
            b["id"] == id
                && b["online"] == true
                && b["machine"] == "vps 1"
                && !b["snapshot"].is_null()
        })
    });
    assert!(reporter.status().error.is_none());

    // It runs on this computer, so its process joins this machine's line, and the machine's
    // hour has both.
    let prefix = format!("remote:vps 1:{}:", turu_bot::monitor::push::instance());
    eventually("the reporting process on this machine", || {
        let (_, body) = get(&format!("{base}/api/state"), None, None);
        let state: Value = serde_json::from_str(&body).unwrap();
        let machines = state["machines"].as_array().unwrap();
        machines.len() == 1
            && machines[0]["turu"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == prefix.as_str())
            && machines[0]["turu"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"].is_null())
    });
    // No host named.
    let (status, _) = get(&format!("{base}/api/machines/history"), None, None);
    assert_eq!(status, 404);
    let (status, body) = get(&format!("{base}/api/machines/this/history"), None, None);
    assert_eq!(status, 200, "{body}");
    let history: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(history["turu"].as_array().unwrap().len(), 2, "{history}");
    assert_eq!(
        get(&format!("{base}/api/machines/nowhere/history"), None, None).0,
        404
    );

    // A command makes the round trip: queued here, run there, answered with the next report.
    let url = format!(
        "{base}/api/bots/{}/script/stop",
        id.replace(':', "%3A").replace(' ', "%20")
    );
    let started = Instant::now();
    let (status, body) = post(&url, Some(&base), None);
    assert_eq!(
        (status, &body["running"]),
        (200, &serde_json::json!(false)),
        "{body}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "took {:?}",
        started.elapsed()
    );
    // So does the log.
    let (status, body) = get(
        &format!("{base}/api/bots/{}/log", id.replace(' ', "%20")),
        None,
        None,
    );
    assert_eq!(status, 200);
    assert!(body.contains("hello from the vps"));
}

#[test]
fn remote_commands_need_accept_commands() {
    let (_bot, _server, base) = start();
    let (_remote_bot, _hub, _reporter) = remote(&base, false);
    let id = format!(
        "remote%3Avps%201%3A{}%3Atab%3A0",
        turu_bot::monitor::push::instance()
    );
    eventually("the remote tab", || {
        get(&format!("{base}/api/bots/{id}"), None, None).0 == 200
    });
    let (_, body) = get(&format!("{base}/api/bots/{id}"), None, None);
    let detail: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(detail["capabilities"]["commands"], false, "{body}");
    let (status, body) = post(
        &format!("{base}/api/bots/{id}/script/stop"),
        Some(&base),
        None,
    );
    assert_eq!(status, 403, "{body}");
    // Reading the log still works.
    assert_eq!(get(&format!("{base}/api/bots/{id}/log"), None, None).0, 200);
}

#[test]
fn reports_need_the_push_key() {
    let (_bot, _server, base) = start();
    let report = |key: &str| {
        Client::new()
            .post(format!("{base}/api/ingest"))
            .bearer_auth(key)
            .body(r#"{"machine":"x","bots":[]}"#)
            .send()
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(report(KEY), 401, "the view key isn't the push key");
    assert_eq!(report("wrong-wrong-wrong-wrong"), 401);
    assert_eq!(report(PUSH_KEY), 200);
    // The push key doesn't open the page's routes.
    let other = Some("my-pc.tail1234.ts.net");
    assert_eq!(
        get(&format!("{base}/api/state"), other, Some(PUSH_KEY)).0,
        401
    );
}

/// `/api/events` sends the state only when it changed: no two frames in a row are the same but
/// for the clock.
#[test]
fn streams_the_state_only_when_it_changes() {
    let (_bot, _server, base) = start();
    let response = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap()
        .get(format!("{base}/api/events"))
        .send()
        .unwrap();
    let mut lines = BufReader::new(response).lines();
    let without_clock = |data: &str| {
        let mut state: Value = serde_json::from_str(data).unwrap();
        state["now"] = Value::Null;
        state["uptimeSeconds"] = Value::Null;
        state
    };
    let mut frames = Vec::new();
    while frames.len() < 3 {
        let line = lines.next().unwrap().unwrap();
        if let Some(data) = line.strip_prefix("data: ") {
            frames.push(without_clock(data));
        }
    }
    assert_ne!(frames[0], frames[1]);
    assert_ne!(frames[1], frames[2]);
}

/// A bot's log as it's written, from the line asked for.
#[test]
fn streams_a_bots_log() {
    let (bot, _server, base) = start();
    bot.logs.script.push("before the stream");
    let (status, _) = get(&format!("{base}/api/bots/nobody/log/stream"), None, None);
    assert_eq!(status, 404);
    let (status, _) = get(
        &format!("{base}/api/bots/tab%3A0/log/stream?type=packet"),
        None,
        None,
    );
    assert_eq!(status, 400);
    let response = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .get(format!(
            "{base}/api/bots/tab%3A0/log/stream?type=script&since=0"
        ))
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut lines = BufReader::new(response).lines();
    let mut next_lines = || loop {
        let line = lines.next().unwrap().unwrap();
        if line == "event: lines" {
            let data = lines.next().unwrap().unwrap();
            let reply: Value = serde_json::from_str(data.strip_prefix("data: ").unwrap()).unwrap();
            break reply["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| l["text"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
        }
    };
    assert_eq!(next_lines(), ["before the stream"]);
    bot.logs.script.push("while streaming");
    assert_eq!(next_lines(), ["while streaming"]);
}

/// A tab in another process of the window (a shell's client, docs/TAB_PROCESSES_PROPOSAL.md, M5):
/// the hub polls its control API, shows it as a tab, passes commands on, shows it offline as soon
/// as it stops answering, and drops it when it's no longer listed.
#[test]
fn peers_are_polled_through_their_control_api() {
    use turu_bot::monitor::hub::{Control, Kind, PeerSource};
    crate::common::data_dir();
    let token = "0123456789abcdef0123456789abcdef".to_owned();
    let bot = turu_bot::Bot::new();
    let api =
        turu_bot::control_api::start(&bot, "127.0.0.1:0".parse().unwrap(), token.clone()).unwrap();
    let hub = turu_bot::monitor::Hub::new(None);
    let listed = Arc::new(parking_lot::Mutex::new(vec![PeerSource {
        id: "tab:2".into(),
        label: "Tab 2".into(),
        api,
        token,
        agent_token: None,
    }]));
    let peers = listed.clone();
    hub.set_peers(Arc::new(move || peers.lock().clone()));
    let started = std::time::Instant::now();
    while !hub.online("tab:2") {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the peer was never polled"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let view = hub.views().into_iter().find(|v| v.id == "tab:2").unwrap();
    assert_eq!(view.kind, Kind::Tab);
    assert_eq!(view.label, "Tab 2");
    assert!(hub.snapshot("tab:2").is_some());
    // A command reaches it: reading its Script Options (no script loaded).
    let control = hub.control("tab:2").unwrap();
    assert!(matches!(control, Control::Peer { .. }));
    let (status, _) = hub.run(control, false, "/script/options", b"");
    assert_ne!(status, 403);

    // Its client exits (the shell keeps listing the down tab at its old address): offline at the
    // next poll, not after `OFFLINE_AFTER_MS` (15 s).
    let dead = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    listed.lock()[0].api = dead;
    let started = std::time::Instant::now();
    while hub.online("tab:2") {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "a down peer stayed online"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        hub.views().iter().any(|v| v.id == "tab:2"),
        "a down tab stays listed"
    );

    listed.lock().clear();
    let started = std::time::Instant::now();
    while hub.views().iter().any(|v| v.id == "tab:2") {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the peer was kept"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
