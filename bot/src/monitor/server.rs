//! The web monitor's HTTP server: the page, the hub's entries, and commands for them.
//!
//! | Route | What |
//! |---|---|
//! | `GET /`, `/assets/<name>`, `/manifest.webmanifest`, `/sw.js` | The page (`bot/assets/monitor/`, built in), its manifest, for installing it as an app, and the service worker phones need to show its notifications. |
//! | `GET /api/state` | Every entry (latest snapshot, recent events), this machine's CPU and memory and Turu's (`machines`), Turu's version and uptime, a newer Turu (`update`, or null), whether control is allowed, and what this Turu can do (`capabilities`). |
//! | `GET /api/events` | Server-Sent Events: the same state as an `event: state` when it changes (looked at every second), and a comment every 15 s. The page keeps its clock running between them. |
//! | `GET /api/machines/<host>/history` | A machine's last hour, a point a minute, by its `host` in the state's `machines` (`this` for this one): `points` (`[[at, all of Turu's memory there, available memory], ...]`) and each Turu process's own (`turu`: `id`, `points`). |
//! | `GET /api/bots/<id>` | One entry with all its events and its history. |
//! | `GET /api/bots/<id>/log?type=script\|debug[&since=]` | Its log lines from number `since` (the control API's `/log`). |
//! | `GET /api/bots/<id>/log/stream?type=script\|debug[&since=]` | Server-Sent Events: the same lines as `event: lines` (`lines`, `next`) as they're logged, read every half second, until the bot goes. |
//! | `GET /api/bots/<id>/chat[?since=][&limit=]` | What the game's chat says to it (the control API's `/chat`). |
//! | `GET /api/bots/<id>/chat/stream` | Server-Sent Events: the same as `event: chat`: first every line kept (none, with `available` false, from a host that can't read chat), then the new ones as they're said, read every half second. It ends when the bot goes or its chat starts over, so a page that opens it again shows what the first event has. |
//! | `GET /api/bots/<id>/script/options` | Its loaded script's Script Options (the control API's `/script/options`). |
//! | `GET /api/bots/<id>/scripts/search[?q=][&category=][&status=][&sort=][&offset=][&limit=][&details=1]`, `/scripts/info?path=` | Its machine's Search Scripts and one script of it (the control API's; `path` in the scripts folder, and `info` downloads nothing). |
//! | `GET /api/bots/<id>/map[?players=1]`, `/skills/bar`, `/game/options` | Its map's cells and monsters (never the map's items, whose read may download its SWF), its action bar and its bot options (the control API's). |
//! | `POST /api/bots/<id>/scripts/refresh` | Control: fetch its script list now. |
//! | `POST /api/bots/<id>/script/load?path=[&download=1][&stop=1]` | Control: load a script of its scripts folder, downloaded first. `/script/start` takes the same in its JSON form (`{path, download, options, resetOptions}`). |
//! | `POST /api/bots/<id>/script/options[?reset=1]` | Control: set and save them (body as the control API's). |
//! | `POST /api/bots/<id>/script/start\|stop\|pause\|resume`, `/login`, `/logout`, `/relogin[?server=]`, `/map/join?map=[&cell=][&pad=]`, `/map/jump?cell=[&pad=]`, `/map/house`, `/player/goto?name=`, `/player/rest`, `/auto/attack`, `/auto/hunt`, `/auto/stop`, `/combat/attack[?monster=][&maps=]`, `/combat/cancel-target`, `/combat/exit`, `/skills/use?index=` | Control: the control API's route of that name, for a tab or an Army client. |
//! | `POST /api/bots/<id>/game/options` | Control: set bot options, only those the page shows (`hub::OPTION_SWITCHES`, `hub::OPTION_NUMBERS`). |
//! | `POST /api/bots/<id>/chat/send` | Control: say something in the game's chat (body as the control API's: `{channel, to, text}`). |
//! | `POST /api/bots/<id>/forget` | Control: drops an offline entry. |
//! | `POST /api/ingest` | Another machine's [`Report`] (needs the push key, nothing else does). The reply carries the commands waiting for it, held up to 4 s for one to come. |
//!
//! The `api` routes need the key (`Authorization: Bearer <key>`), except for a browser on this
//! computer: a loopback connection whose `Host` is a loopback name. Tailscale Serve and other
//! proxies connect from loopback too, but with their own host name, so they need the key; so
//! does a page that rebinds its DNS name to 127.0.0.1. A POST also needs Allow Control, and
//! either an `Origin` that is the page's own (no other site can send one) or the key. The push
//! key only lets a machine report its bots and pick up their commands.

use super::hub::{
    Capabilities, Hub, Report, ReportReply, allowed_route, machine_name, needs_control,
};
use super::{Serving, Watching, touch};
use crate::control_api::{authorized, saved_token};
use crate::paths::Paths;
use http_body_util::channel::Channel;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HOST, HeaderMap, HeaderValue, ORIGIN};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use parking_lot::RwLock;
use serde::Serialize;
use serde_json::json;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

const PAGE: &str = include_str!("../../assets/monitor/index.html");
const SCRIPT: &str = "text/javascript; charset=utf-8";

/// A file of the page: its path, its content type, and itself.
macro_rules! asset {
    ($path:literal, $kind:expr, $file:literal) => {
        (
            $path,
            $kind,
            include_bytes!(concat!("../../assets/monitor/", $file)).as_slice(),
        )
    };
}

/// What the page loads besides itself. Its modules import each other from here (a test follows
/// the imports).
const ASSETS: [(&str, &str, &[u8]); 29] = [
    asset!("/assets/style.css", "text/css; charset=utf-8", "style.css"),
    asset!("/assets/app.js", SCRIPT, "app.js"),
    asset!("/assets/api.js", SCRIPT, "api.js"),
    asset!("/assets/bot.js", SCRIPT, "bot.js"),
    asset!("/assets/butler.js", SCRIPT, "butler.js"),
    asset!("/assets/charts.js", SCRIPT, "charts.js"),
    asset!("/assets/chat.js", SCRIPT, "chat.js"),
    asset!("/assets/commands.js", SCRIPT, "commands.js"),
    asset!("/assets/control.js", SCRIPT, "control.js"),
    asset!("/assets/fleet.js", SCRIPT, "fleet.js"),
    asset!("/assets/launch.js", SCRIPT, "launch.js"),
    asset!("/assets/machines.js", SCRIPT, "machines.js"),
    asset!("/assets/model.js", SCRIPT, "model.js"),
    asset!("/assets/news.js", SCRIPT, "news.js"),
    asset!("/assets/notify.js", SCRIPT, "notify.js"),
    asset!("/assets/options.js", SCRIPT, "options.js"),
    asset!("/assets/picker.js", SCRIPT, "picker.js"),
    asset!("/assets/queue.js", SCRIPT, "queue.js"),
    asset!("/assets/scheduler.js", SCRIPT, "scheduler.js"),
    asset!("/assets/ui.js", SCRIPT, "ui.js"),
    asset!("/assets/vault.js", SCRIPT, "vault.js"),
    // At the root: a service worker looks after the pages beside and under it.
    asset!("/sw.js", SCRIPT, "sw.js"),
    asset!("/assets/archivo.woff2", "font/woff2", "archivo.woff2"),
    asset!(
        "/assets/archivo-OFL.txt",
        "text/plain; charset=utf-8",
        "archivo-OFL.txt"
    ),
    asset!("/assets/icon.svg", "image/svg+xml", "icon.svg"),
    asset!("/assets/icon-192.png", "image/png", "icon-192.png"),
    asset!("/assets/icon-512.png", "image/png", "icon-512.png"),
    asset!(
        "/assets/icon-maskable-512.png",
        "image/png",
        "icon-maskable-512.png"
    ),
    asset!(
        "/assets/icon-apple-180.png",
        "image/png",
        "icon-apple-180.png"
    ),
];
const MANIFEST: &str = include_str!("../../assets/monitor/manifest.webmanifest");
/// Everything from here and nothing inline: a name or a script's text that got into the markup
/// can't run or restyle the page.
const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    font-src 'self'; img-src 'self' data:; manifest-src 'self'; connect-src 'self'; \
    base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
/// How often `/api/events` looks for a change.
const STREAM_EVERY: Duration = Duration::from_secs(1);
/// How often a stream sends a comment when nothing changes (so proxies keep it open, and a
/// browser that left is noticed).
const STREAM_PING: Duration = Duration::from_secs(15);
/// How often `/log/stream` and `/chat/stream` ask for new lines.
const LOG_EVERY: Duration = Duration::from_millis(500);
/// How often the accept loop and the streams look at the stop flag.
const STOP_CHECK: Duration = Duration::from_millis(250);
/// How long `/api/ingest` holds its reply waiting for a command.
const INGEST_HOLD: Duration = Duration::from_secs(4);
/// Reports larger than this are refused.
const MAX_REPORT: usize = 4 * 1024 * 1024;
/// Command bodies (Script Options values) larger than this are refused.
const MAX_COMMAND: usize = 64 * 1024;

/// The key other devices need; it can change while the server runs.
#[derive(Default)]
pub struct Key(RwLock<String>);

impl Key {
    pub fn new(key: String) -> Arc<Self> {
        Arc::new(Self(RwLock::new(key)))
    }

    pub fn get(&self) -> String {
        self.0.read().clone()
    }

    pub fn set(&self, key: String) {
        *self.0.write() = key;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct State {
    version: String,
    uptime_seconds: u64,
    /// The server's clock, for the page's "seconds ago".
    now: u64,
    allow_control: bool,
    /// What this Turu lets the page do with its own bots; a reported bot carries its machine's.
    capabilities: Capabilities,
    /// A newer Turu (`crate::updates::status_json`), or null.
    update: serde_json::Value,
    bots: Vec<super::hub::View>,
    /// This machine's CPU and memory, and Turu's (`resources::MachineView`).
    machines: Vec<super::resources::MachineView>,
}

struct Shared {
    key: Arc<Key>,
    push_key: Arc<Key>,
    hub: Arc<Hub>,
    version: String,
    allow_control: AtomicBool,
    allow_raw_packets: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn state(&self) -> String {
        self.state_with_clock(true)
    }

    /// The state, with the clock or without it: what changed, for `/api/events`. Without, `now`
    /// and `uptimeSeconds` are 0, and so is an online bot's `lastSeen`, which moves every second
    /// and which the page shows only once the bot is offline; machine readings lose their time
    /// and their small moves ([`MachineView::steady`](super::resources::MachineView::steady)).
    fn state_with_clock(&self, clock: bool) -> String {
        let mut bots = self.hub.views();
        let mut machines = self.hub.machines();
        if !clock {
            for bot in bots.iter_mut().filter(|b| b.online) {
                bot.last_seen = 0;
            }
            machines.iter_mut().for_each(|m| m.steady());
        }
        let allow_control = self.allow_control.load(Ordering::Relaxed);
        let allow_raw_packets = self.allow_raw_packets.load(Ordering::Relaxed);
        let state = State {
            version: self.version.clone(),
            uptime_seconds: if clock {
                self.hub.uptime().as_secs()
            } else {
                0
            },
            now: if clock { super::snapshot::now_ms() } else { 0 },
            allow_control,
            capabilities: self.hub.capabilities(allow_control, allow_raw_packets),
            update: self.hub.update_status(),
            bots,
            machines,
        };
        serde_json::to_string(&state).unwrap_or_else(|_| "{}".into())
    }
}

/// The running server; stops when dropped.
pub struct Server {
    addr: SocketAddr,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// Keeps the bots' history going while nobody watches.
    _serving: Serving,
}

impl Server {
    /// Listens on `addr` on a thread of its own. The keys can change while it runs
    /// ([`new_key`]), and so can whether commands are allowed ([`Server::set_allow_control`]).
    pub fn start(
        addr: SocketAddr,
        key: Arc<Key>,
        push_key: Arc<Key>,
        hub: Arc<Hub>,
        version: String,
        allow_control: bool,
    ) -> Result<Self, String> {
        if key.get().len() < 16 || push_key.get().len() < 16 {
            return Err("the monitor keys must be at least 16 characters".into());
        }
        let listener = std::net::TcpListener::bind(addr)
            .map_err(|e| format!("couldn't listen on {addr}: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            key,
            push_key,
            hub,
            version,
            allow_control: AtomicBool::new(allow_control),
            allow_raw_packets: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let serving = shared.clone();
        let thread = std::thread::Builder::new()
            .name("Turu Monitor Server".into())
            .spawn(move || {
                runtime.block_on(serve(listener, serving));
                // Not dropped: that would wait for every command under way, up to two minutes for
                // one to a machine that's gone (an open log or chat asks it all the time).
                runtime.shutdown_background();
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            addr,
            shared,
            thread: Some(thread),
            _serving: Serving::new(),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn set_allow_control(&self, allow: bool) {
        self.shared.allow_control.store(allow, Ordering::Relaxed);
    }

    pub fn set_allow_raw_packets(&self, allow: bool) {
        self.shared
            .allow_raw_packets
            .store(allow, Ordering::Relaxed);
    }
}

impl Drop for Server {
    /// Closes the listener and every stream before returning, so the port can be used again.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The key in the data folder's `monitor-key`, made the first time.
pub fn load_key(paths: &Paths) -> Result<String, String> {
    saved_token(&paths.monitor_key_file())
}

/// The push key in `monitor-push-key`, made the first time.
pub fn load_push_key(paths: &Paths) -> Result<String, String> {
    saved_token(&paths.monitor_push_key_file())
}

/// Replaces the key: every device has to be given the new one.
pub fn new_key(paths: &Paths) -> Result<String, String> {
    replace_key(&paths.monitor_key_file())
}

/// Replaces the push key: every reporting machine has to be given the new one.
pub fn new_push_key(paths: &Paths) -> Result<String, String> {
    replace_key(&paths.monitor_push_key_file())
}

fn replace_key(file: &std::path::Path) -> Result<String, String> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{}: {e}", file.display()));
        }
        _ => {}
    }
    saved_token(file)
}

async fn serve(listener: std::net::TcpListener, shared: Arc<Shared>) {
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(e) => {
            tracing::error!("Monitor: {e}");
            return;
        }
    };
    while !shared.stop.load(Ordering::Relaxed) {
        let (stream, peer) = match tokio::time::timeout(STOP_CHECK, listener.accept()).await {
            Err(_) => continue,
            Ok(Ok(accepted)) => accepted,
            Ok(Err(e)) => {
                tracing::debug!("Monitor accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                let shared = shared.clone();
                async move { Ok::<_, Infallible>(handle(shared, peer, request).await) }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

type Body = BoxBody<Bytes, Infallible>;

fn full(body: impl Into<Bytes>) -> Body {
    Full::new(body.into()).boxed()
}

fn reply(status: StatusCode, content_type: &'static str, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    response
}

fn error(status: StatusCode, message: &str) -> Response<Body> {
    let body = serde_json::json!({ "error": message }).to_string();
    reply(status, "application/json", full(body))
}

/// The page and its files, which anyone may read: they hold nothing of the bots.
fn page(path: &str) -> Option<Response<Body>> {
    match path {
        "/" | "/index.html" => {
            let mut response = reply(StatusCode::OK, "text/html; charset=utf-8", full(PAGE));
            let headers = response.headers_mut();
            headers.insert(
                "content-security-policy",
                HeaderValue::from_static(PAGE_POLICY),
            );
            headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
            Some(response)
        }
        "/manifest.webmanifest" => Some(reply(
            StatusCode::OK,
            "application/manifest+json",
            full(MANIFEST),
        )),
        _ => {
            let (_, kind, file) = ASSETS.iter().find(|(name, ..)| *name == path)?;
            let mut response = reply(StatusCode::OK, kind, full(*file));
            if path == "/assets/archivo.woff2" {
                // The one large file, and one that doesn't change. The rest are asked for each
                // time, so a page never mixes two versions of Turu.
                response.headers_mut().insert(
                    CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=604800"),
                );
            }
            Some(response)
        }
    }
}

async fn handle(
    shared: Arc<Shared>,
    peer: SocketAddr,
    request: Request<Incoming>,
) -> Response<Body> {
    let path = request.uri().path().to_owned();
    let post = request.method() == Method::POST;
    if post && path == "/api/ingest" {
        return ingest(shared, request).await;
    }
    if !post && request.method() != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED, "GET or POST only");
    }
    if !post && let Some(response) = page(&path) {
        return response;
    }
    if !path.starts_with("/api/") {
        return error(StatusCode::NOT_FOUND, "no such route");
    }
    let headers = request.headers();
    let keyed = authorized(headers, &shared.key.get());
    let local = peer.ip().is_loopback() && loopback_host(headers);
    if !keyed && !local {
        return error(StatusCode::UNAUTHORIZED, "missing or wrong monitor key");
    }
    touch();
    if post {
        if !shared.allow_control.load(Ordering::Relaxed) {
            return error(
                StatusCode::FORBIDDEN,
                "Allow Control is off in Options > Application",
            );
        }
        // Another site's page can POST here, but not with our Origin or the key.
        let same_origin = match headers.get(ORIGIN) {
            Some(origin) => same_origin(origin, headers),
            None => keyed,
        };
        if !same_origin {
            return error(
                StatusCode::FORBIDDEN,
                "commands come from the monitor's own page",
            );
        }
    }
    // Looking a quest up may download the quest data, so another site's page can't have it done. A
    // browser sends no Origin with a GET, but says where it comes from.
    let elsewhere = |site: &HeaderValue| site != "same-origin" && site != "none";
    if path.ends_with("/quests/data") && headers.get("sec-fetch-site").is_some_and(elsewhere) {
        return error(
            StatusCode::FORBIDDEN,
            "that comes from the monitor's own page",
        );
    }
    let query = request.uri().query().unwrap_or_default().to_owned();
    match (post, path.as_str()) {
        (false, "/api/state") => reply(StatusCode::OK, "application/json", full(shared.state())),
        (false, "/api/events") => events(shared),
        (false, path) if let Some(host) = history_host(path) => {
            let host = percent_decode(host);
            let host = if host == "this" {
                super::resources::host_id()
            } else {
                host
            };
            match shared.hub.machine_history(&host) {
                Some(history) => json_reply(StatusCode::OK, &history),
                None => error(StatusCode::NOT_FOUND, "no such machine"),
            }
        }
        (_, path) if path.starts_with("/api/host/") => {
            let tail = &path["/api/host".len()..];
            let body = if post {
                match Limited::new(request.into_body(), MAX_COMMAND)
                    .collect()
                    .await
                {
                    Ok(body) => body.to_bytes(),
                    Err(_) => {
                        return error(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "the body is too large or was cut off",
                        );
                    }
                }
            } else {
                Bytes::new()
            };
            host_route(&shared, post, tail, &query, body).await
        }
        (_, path) => match path.strip_prefix("/api/bots/") {
            Some(rest) => {
                let body = if post {
                    match Limited::new(request.into_body(), MAX_COMMAND)
                        .collect()
                        .await
                    {
                        Ok(body) => body.to_bytes(),
                        Err(_) => {
                            return error(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "the body is too large or was cut off",
                            );
                        }
                    }
                } else {
                    Bytes::new()
                };
                bot_route(&shared, post, rest, &query, body).await
            }
            None => error(StatusCode::NOT_FOUND, "no such route"),
        },
    }
}

/// `GET /api/events`: the state when it changes, until the browser goes.
fn events(shared: Arc<Shared>) -> Response<Body> {
    let (mut tx, body) = Channel::<Bytes, Infallible>::new(2);
    tokio::spawn(async move {
        let _watching = Watching::new();
        if tx
            .send_data(Bytes::from_static(b"retry: 3000\n\n"))
            .await
            .is_err()
        {
            return;
        }
        let mut next = tokio::time::Instant::now();
        let (mut last, mut sent) = (String::new(), tokio::time::Instant::now());
        while !shared.stop.load(Ordering::Relaxed) {
            if tokio::time::Instant::now() >= next {
                next = tokio::time::Instant::now() + STREAM_EVERY;
                let now = shared.state_with_clock(false);
                let frame = if now != last {
                    last = now;
                    Some(format!("event: state\ndata: {}\n\n", shared.state()))
                } else if sent.elapsed() >= STREAM_PING {
                    Some(": ping\n\n".to_owned())
                } else {
                    None
                };
                if let Some(frame) = frame {
                    sent = tokio::time::Instant::now();
                    // Fails once the browser has gone.
                    if tx.send_data(Bytes::from(frame)).await.is_err() {
                        return;
                    }
                }
            }
            let wait = next.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(STOP_CHECK.min(wait)).await;
        }
    });
    reply(StatusCode::OK, "text/event-stream", body.boxed())
}

/// `/api/bots/<id>[/...]`.
async fn bot_route(
    shared: &Arc<Shared>,
    post: bool,
    rest: &str,
    query: &str,
    body: Bytes,
) -> Response<Body> {
    let (id, tail) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let id = percent_decode(id);
    let hub = &shared.hub;
    match (post, tail) {
        (false, "") => match hub.detail(&id) {
            Some(detail) => json_reply(StatusCode::OK, &detail),
            None => error(StatusCode::NOT_FOUND, "no such bot"),
        },
        (true, "/forget") => {
            if hub.forget(&id) {
                json_reply(StatusCode::OK, &json!({ "forgotten": id }))
            } else {
                error(StatusCode::CONFLICT, "only an offline bot can be forgotten")
            }
        }
        (true, "/focus") => run_blocking_reply(hub.clone(), move |hub| hub.focus_bot(&id)).await,
        (true, "/close") => run_blocking_reply(hub.clone(), move |hub| hub.close_bot(&id)).await,
        (true, "/restart") => {
            run_blocking_reply(hub.clone(), move |hub| hub.restart_bot(&id)).await
        }
        (false, "/log") => {
            let kind = query_value(query, "type").unwrap_or_else(|| "script".into());
            if kind != "script" && kind != "debug" {
                return error(StatusCode::BAD_REQUEST, "type is script or debug");
            }
            let since = query_value(query, "since")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let route = format!("/log?type={kind}&since={since}");
            forward(hub, &id, false, route, Bytes::new()).await
        }
        (false, "/log/stream") => {
            let kind = query_value(query, "type").unwrap_or_else(|| "script".into());
            if kind != "script" && kind != "debug" {
                return error(StatusCode::BAD_REQUEST, "type is script or debug");
            }
            let since = query_value(query, "since")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            if hub.control(&id).is_none() {
                return error(StatusCode::NOT_FOUND, "that bot isn't running");
            }
            log_stream(shared.clone(), id, kind, since)
        }
        (false, "/chat/stream") => {
            if hub.control(&id).is_none() {
                return error(StatusCode::NOT_FOUND, "that bot isn't running");
            }
            chat_stream(shared.clone(), id)
        }
        _ => {
            let route = if query.is_empty() {
                tail.to_owned()
            } else {
                format!("{tail}?{query}")
            };
            if !allowed_route(post, &route, &body) {
                return error(StatusCode::NOT_FOUND, "no such route");
            }
            if needs_control(post, &route) && !shared.allow_control.load(Ordering::Relaxed) {
                return error(
                    StatusCode::FORBIDDEN,
                    "Allow Control is off in Options > Application",
                );
            }
            if post && tail == "/packet/send" && !shared.allow_raw_packets.load(Ordering::Relaxed) {
                return error(
                    StatusCode::FORBIDDEN,
                    "Allow Raw Packets is off in Options > Application",
                );
            }
            forward(hub, &id, post, route, body).await
        }
    }
}

/// `GET /api/bots/<id>/log/stream`: its new log lines as they come, through [`Hub::run`] (so a
/// tab, an Army client and a remote one alike), until the bot or the browser goes.
fn log_stream(shared: Arc<Shared>, id: String, kind: String, mut since: u64) -> Response<Body> {
    let (mut tx, body) = Channel::<Bytes, Infallible>::new(4);
    tokio::spawn(async move {
        let mut sent = tokio::time::Instant::now();
        while !shared.stop.load(Ordering::Relaxed) {
            let Some(control) = shared.hub.control(&id) else {
                return;
            };
            let (hub, route) = (
                shared.hub.clone(),
                format!("/log?type={kind}&since={since}"),
            );
            let asked =
                tokio::task::spawn_blocking(move || hub.run(control, false, &route, b"")).await;
            let Ok((200, reply)) = asked else {
                return;
            };
            let frame = match reply["lines"].as_array() {
                Some(lines) if !lines.is_empty() => {
                    since = reply["next"].as_u64().unwrap_or(since);
                    Some(format!("event: lines\ndata: {reply}\n\n"))
                }
                _ if sent.elapsed() >= STREAM_PING => Some(": ping\n\n".to_owned()),
                _ => None,
            };
            if let Some(frame) = frame {
                sent = tokio::time::Instant::now();
                // Fails once the browser has gone.
                if tx.send_data(Bytes::from(frame)).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(LOG_EVERY).await;
        }
    });
    reply(StatusCode::OK, "text/event-stream", body.boxed())
}

/// `GET /api/bots/<id>/chat/stream`: what its chat says, through [`Hub::run`] as [`log_stream`].
/// The first event always comes, with every line kept, so a page knows whether its host reads chat.
fn chat_stream(shared: Arc<Shared>, id: String) -> Response<Body> {
    let (mut tx, body) = Channel::<Bytes, Infallible>::new(4);
    tokio::spawn(async move {
        let mut sent = tokio::time::Instant::now();
        let mut since: Option<u64> = None;
        while !shared.stop.load(Ordering::Relaxed) {
            let Some(control) = shared.hub.control(&id) else {
                return;
            };
            let route = format!(
                "/chat?since={}&limit={}",
                since.unwrap_or(0),
                crate::chat::KEPT
            );
            let hub = shared.hub.clone();
            let asked =
                tokio::task::spawn_blocking(move || hub.run(control, false, &route, b"")).await;
            let Ok((200, reply)) = asked else {
                return;
            };
            let Some(cursor) = chat_goes_on(since, &reply) else {
                return;
            };
            let quiet = reply["lines"].as_array().is_none_or(Vec::is_empty);
            let frame = if since.is_none() || !quiet {
                Some(format!("event: chat\ndata: {reply}\n\n"))
            } else if sent.elapsed() >= STREAM_PING {
                Some(": ping\n\n".to_owned())
            } else {
                None
            };
            since = Some(cursor);
            if let Some(frame) = frame {
                sent = tokio::time::Instant::now();
                // Fails once the browser has gone.
                if tx.send_data(Bytes::from(frame)).await.is_err() {
                    return;
                }
            }
            // A host that can't read chat won't learn to: this only notices that it's gone.
            let hears = reply["available"] != false;
            tokio::time::sleep(if hears { LOG_EVERY } else { STREAM_PING }).await;
        }
    });
    reply(StatusCode::OK, "text/event-stream", body.boxed())
}

/// Where to read on after `reply` to a read from `since`; `None` when the stream is over: the bot's
/// Turu started again and counts from 0 (what the page shows is over), or a machine answered
/// something that would bring the same lines again.
fn chat_goes_on(since: Option<u64>, reply: &serde_json::Value) -> Option<u64> {
    let cursor = reply["cursor"].as_u64()?;
    let resumes = reply["gap"]["resumeAt"].as_u64();
    match since {
        Some(since) if cursor < since || resumes.is_some_and(|at| at < since) => None,
        Some(since)
            if cursor == since && reply["lines"].as_array().is_some_and(|l| !l.is_empty()) =>
        {
            None
        }
        _ => Some(cursor),
    }
}

/// Runs a blocking hub/host action off the async runtime thread and returns its JSON reply.
async fn run_blocking_reply(
    hub: Arc<Hub>,
    f: impl FnOnce(Arc<Hub>) -> (u16, serde_json::Value) + Send + 'static,
) -> Response<Body> {
    match tokio::task::spawn_blocking(move || f(hub)).await {
        Ok((status, value)) => json_reply(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            &value,
        ),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `/api/host/...`: saved accounts launcher, Army Queue, and host-level Search Scripts.
async fn host_route(
    shared: &Arc<Shared>,
    post: bool,
    tail: &str,
    query: &str,
    body: Bytes,
) -> Response<Body> {
    let hub = &shared.hub;
    match (post, tail) {
        (true, "/update") => {
            let stop = query_value(query, "stop").is_some_and(|v| v == "1" || v == "true");
            run_blocking_reply(hub.clone(), move |hub| hub.install_update(stop)).await
        }
        (false, "/accounts") => {
            run_blocking_reply(hub.clone(), |hub| {
                let online = hub.local_online_names();
                match hub.host() {
                    Some(host) => (200, host.accounts(&online)),
                    None => (
                        200,
                        json!({ "available": false, "accounts": [], "groups": [] }),
                    ),
                }
            })
            .await
        }
        (true, "/accounts/launch") => {
            run_blocking_reply(hub.clone(), move |hub| {
                let Some(host) = hub.host() else {
                    return (
                        409,
                        json!({ "error": "This host can't launch saved accounts." }),
                    );
                };
                if !host.capabilities().can_launch_accounts {
                    return (
                        409,
                        json!({ "error": "This host can't launch saved accounts." }),
                    );
                }
                let online = hub.local_online_names();
                host.launch_accounts(&body, &online)
            })
            .await
        }
        (false, "/army-queue") => {
            run_blocking_reply(hub.clone(), |hub| match hub.host() {
                Some(host) => (200, host.army_queue()),
                None => (200, json!({ "available": false })),
            })
            .await
        }
        (true, path) if let Some(action) = path.strip_prefix("/army-queue/") => {
            let action = action.to_owned();
            run_blocking_reply(hub.clone(), move |hub| {
                let Some(host) = hub.host() else {
                    return (409, json!({ "error": "This host doesn't run Army Queue." }));
                };
                if !host.capabilities().has_army_queue {
                    return (409, json!({ "error": "This host doesn't run Army Queue." }));
                }
                host.army_queue_action(&action, &body)
            })
            .await
        }
        (false, "/scripts/search") => {
            let route = if query.is_empty() {
                "/scripts/search".to_owned()
            } else {
                format!("/scripts/search?{query}")
            };
            if !allowed_route(false, &route, b"") {
                return error(StatusCode::NOT_FOUND, "no such route");
            }
            let query = query.to_owned();
            run_blocking_reply(hub.clone(), move |hub| {
                hub.host()
                    .and_then(|host| host.scripts_search(&query))
                    .unwrap_or_else(|| {
                        (
                            404,
                            json!({ "error": "Host script search isn't available." }),
                        )
                    })
            })
            .await
        }
        (false, "/scripts/info") => {
            let route = if query.is_empty() {
                "/scripts/info".to_owned()
            } else {
                format!("/scripts/info?{query}")
            };
            if !allowed_route(false, &route, b"") {
                return error(StatusCode::NOT_FOUND, "no such route");
            }
            let query = query.to_owned();
            run_blocking_reply(hub.clone(), move |hub| {
                hub.host()
                    .and_then(|host| host.scripts_info(&query))
                    .unwrap_or_else(|| {
                        (404, json!({ "error": "Host script info isn't available." }))
                    })
            })
            .await
        }
        (true, "/scripts/refresh") => {
            if !query.is_empty() {
                return error(StatusCode::NOT_FOUND, "no such route");
            }
            run_blocking_reply(hub.clone(), |hub| {
                hub.host()
                    .and_then(|host| host.scripts_refresh())
                    .unwrap_or_else(|| {
                        (
                            404,
                            json!({ "error": "Host script refresh isn't available." }),
                        )
                    })
            })
            .await
        }
        _ => error(StatusCode::NOT_FOUND, "no such route"),
    }
}

/// Runs a control API route for the entry ([`Hub::run`]), off the runtime's thread: a login can
/// take a minute, and a remote machine answers at its next report.
async fn forward(
    hub: &Arc<Hub>,
    id: &str,
    post: bool,
    route: String,
    body: Bytes,
) -> Response<Body> {
    let Some(control) = hub.control(id) else {
        return error(StatusCode::NOT_FOUND, "that bot isn't running");
    };
    let hub = hub.clone();
    let result = tokio::task::spawn_blocking(move || hub.run(control, post, &route, &body)).await;
    match result {
        Ok((status, value)) => json_reply(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
            &value,
        ),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `POST /api/ingest`: a machine's report in, its waiting commands out.
async fn ingest(shared: Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    if !authorized(request.headers(), &shared.push_key.get()) {
        return error(StatusCode::UNAUTHORIZED, "missing or wrong push key");
    }
    let body = match Limited::new(request.into_body(), MAX_REPORT)
        .collect()
        .await
    {
        Ok(body) => body.to_bytes(),
        Err(_) => return error(StatusCode::PAYLOAD_TOO_LARGE, "the report is too large"),
    };
    let report: Report = match serde_json::from_slice(&body) {
        Ok(report) => report,
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("not a report: {e}")),
    };
    let (machine, instance) = (machine_name(&report.machine), report.instance.clone());
    shared.hub.record_report(report);
    let held = tokio::time::Instant::now();
    let commands = loop {
        let commands = shared.hub.take_commands(&machine, &instance);
        if !commands.is_empty()
            || held.elapsed() >= INGEST_HOLD
            || shared.stop.load(Ordering::Relaxed)
        {
            break commands;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    json_reply(
        StatusCode::OK,
        &ReportReply {
            commands,
            watched: super::watched(),
        },
    )
}

fn json_reply(status: StatusCode, value: &impl Serialize) -> Response<Body> {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    reply(status, "application/json", full(body))
}

fn query_value(query: &str, name: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| percent_decode(&v.replace('+', " ")))
        .filter(|v| !v.is_empty())
}

/// `<host>` in `/api/machines/<host>/history`, still encoded.
fn history_host(path: &str) -> Option<&str> {
    path.strip_prefix("/api/machines/")?
        .strip_suffix("/history")
}

/// `%xx` escapes, as the page's `encodeURIComponent` makes them.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex),
                bytes.get(i + 2).copied().and_then(hex),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `Origin` is this server as the browser reached it: `http(s)://` and the `Host`.
fn same_origin(origin: &HeaderValue, headers: &HeaderMap) -> bool {
    let (Ok(origin), Some(host)) = (
        origin.to_str(),
        headers.get(HOST).and_then(|h| h.to_str().ok()),
    ) else {
        return false;
    };
    let origin = origin.trim_end_matches('/');
    let host = host.to_ascii_lowercase();
    let origin = origin.to_ascii_lowercase();
    origin == format!("http://{host}")
        || origin == format!("https://{host}")
        // Tailscale Serve answers https on 443 and may pass the host with its port.
        || host.strip_suffix(":443").is_some_and(|h| origin == format!("https://{h}"))
}

/// The request names this computer (`127.0.0.1`, `localhost`, `[::1]`, with or without the
/// port).
fn loopback_host(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn a_chat_stream_ends_rather_than_repeat_lines() {
        let read = |lines: &[u64], cursor| json!({ "lines": lines, "cursor": cursor });
        assert_eq!(chat_goes_on(None, &read(&[1, 2], 2)), Some(2));
        assert_eq!(chat_goes_on(Some(2), &read(&[], 2)), Some(2));
        assert_eq!(chat_goes_on(Some(2), &read(&[3], 3)), Some(3));
        // Lines were dropped before they were read: it goes on after them.
        let gap = |at, cursor| json!({ "lines": [9], "cursor": cursor, "gap": { "resumeAt": at } });
        assert_eq!(chat_goes_on(Some(2), &gap(8, 9)), Some(9));
        // The bot's Turu started again.
        assert_eq!(chat_goes_on(Some(5), &gap(0, 1)), None);
        assert_eq!(chat_goes_on(Some(5), &gap(0, 9)), None);
        // What no Turu answers.
        assert_eq!(chat_goes_on(Some(2), &read(&[1, 2], 2)), None);
        assert_eq!(chat_goes_on(None, &json!({ "lines": [1] })), None);
        assert_eq!(chat_goes_on(None, &json!(null)), None);
    }

    #[test]
    fn checks_the_origin() {
        let origin = |o: &str| HeaderValue::from_str(o).unwrap();
        assert!(same_origin(
            &origin("http://127.0.0.1:9021"),
            &host("127.0.0.1:9021")
        ));
        assert!(same_origin(
            &origin("https://pc.tail1.ts.net"),
            &host("pc.tail1.ts.net")
        ));
        assert!(!same_origin(
            &origin("https://evil.example"),
            &host("127.0.0.1:9021")
        ));
        assert!(!same_origin(
            &origin("http://127.0.0.1:9091"),
            &host("127.0.0.1:9021")
        ));
        assert!(!same_origin(&origin("null"), &host("127.0.0.1:9021")));
    }

    #[test]
    fn decodes_ids_and_queries() {
        assert_eq!(percent_decode("army%3Amy%20alt"), "army:my alt");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(
            query_value("map=battleon-1&cell=Enter", "cell").as_deref(),
            Some("Enter")
        );
        assert_eq!(query_value("map=a+b", "map").as_deref(), Some("a b"));
        assert_eq!(query_value("map=", "map"), None);
    }

    #[test]
    fn knows_loopback_hosts() {
        assert!(loopback_host(&host("127.0.0.1:9021")));
        assert!(loopback_host(&host("localhost")));
        assert!(loopback_host(&host("LOCALHOST:9021")));
        assert!(loopback_host(&host("[::1]:9021")));
        assert!(!loopback_host(&host("my-pc.tail1234.ts.net")));
        assert!(!loopback_host(&host("127.0.0.1.evil.example:9021")));
        assert!(!loopback_host(&HeaderMap::new()));
    }
}
