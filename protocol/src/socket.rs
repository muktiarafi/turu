//! Dedicated Tokio SmartFoxServer session actor for AQW.
//!
//! Owns the TCP stream, `\0`-delimited framing, `CaptureProxy` + `Bot::on_socket` /
//! `Bot::on_socket_closed` dispatch, adaptive outbound pacing, priority lanes, AFK postpone,
//! active `AggroMonsters` timers, liveness probing, and reconnecting a dropped connection
//! ([`crate::resume`]).

use crate::resume::{self, Control, Due, End, LinkState, Outgoing, Phase, Resume};
use crate::wire::{self, Packet};
use crate::{Clock, ProtocolError, SystemClock};
use socket2::{SockRef, TcpKeepalive};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use turu_bot::Bot;
use turu_bot::player_packets::Direction;

/// Hard cap on a single `\0`-delimited SmartFoxServer frame (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const READ_BUF_INIT_CAP: usize = 8 * 1024;
const READ_BUF_SHRINK_THRESHOLD: usize = 64 * 1024;
const CMD_CHANNEL_CAP: usize = 512;
const MAX_OUTBOX_LEN: usize = 60;
const AGGRO_REPEAT_MS: i64 = 2_000;
const AFK_THROTTLE_MS: i64 = 500;
const DROP_LOG_INTERVAL_MS: i64 = 60_000;
const DEFAULT_SLOW_GAP_MS: i64 = 350;
const DEFAULT_SLOW_HOLD_MS: i64 = 30_000;
const DEFAULT_LIVENESS_AWAIT_MS: i64 = 25_000;
const DEFAULT_LIVENESS_PROBE_MS: i64 = 10_000;
const DEFAULT_FIRST_JOIN_DELAY_MS: u64 = 700;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 30_000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Idle time before the kernel sends the first TCP keepalive probe.
/// Well below 5-15 min mobile carrier/router NAT idle timeouts while halving idle radio wakeups
/// compared to 30 s.
const TCP_KEEPALIVE_TIME: Duration = Duration::from_secs(60);
/// Interval between unanswered TCP keepalive probes.
const TCP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Unanswered keepalive probes before the kernel aborts the socket with `ETIMEDOUT`.
/// Combined with `TCP_KEEPALIVE_TIME` and `TCP_KEEPALIVE_INTERVAL`, gives a 180 s (3 min)
/// failure window so brief OEM background cgroup-freeze/firewall periods don't kill live sockets.
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
const TCP_KEEPALIVE_RETRIES: u32 = 8;
const AGGRO_TICK_MS: u64 = 250;
const LIVENESS_TICK_MS: u64 = 1_000;
const RESUME_TICK_MS: u64 = 1_000;

static NEXT_SOCKET_ID: AtomicU64 = AtomicU64::new(1);

/// Configuration for a [`Session`] connection.
#[derive(Clone)]
pub struct SessionConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub token: String,
    pub client_version: String,
    /// Delay between `loginResponse` and `%xt%zm%firstJoin%1%` (default 700 ms).
    pub first_join_delay: Duration,
    /// Total timeout for TCP connect + `verChk` + SmartFox handshake up to `loginResponse`.
    pub connect_timeout: Duration,
    /// Normal minimum gap between outbound `%xt%` packets (default 0 ms: adaptive only).
    pub normal_send_gap_ms: i64,
    /// Widened gap after a `"Please slow down"` warning (default 350 ms).
    pub slow_send_gap_ms: i64,
    /// How long the widened gap holds after a slow-down warning (default 30 s).
    pub slow_hold_ms: i64,
    /// Silence after a reply-expecting request before sending a liveness probe (default 25 s).
    pub liveness_await_ms: i64,
    /// How long to wait for any inbound packet after a liveness probe (default 10 s).
    pub liveness_probe_ms: i64,
    /// How often a session that can be resumed checks its connection (the game's second).
    pub resume_tick: Duration,
    /// Where the session says how its connection is.
    pub link: Arc<LinkState>,
    /// Optional fail-closed outbound proxy for SmartFoxServer TCP connections.
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

impl std::fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("token", &"<redacted>")
            .field("client_version", &self.client_version)
            .field("first_join_delay", &self.first_join_delay)
            .field("connect_timeout", &self.connect_timeout)
            .field("normal_send_gap_ms", &self.normal_send_gap_ms)
            .field("slow_send_gap_ms", &self.slow_send_gap_ms)
            .field("slow_hold_ms", &self.slow_hold_ms)
            .field("liveness_await_ms", &self.liveness_await_ms)
            .field("liveness_probe_ms", &self.liveness_probe_ms)
            .field("resume_tick", &self.resume_tick)
            .field("proxy", &self.proxy)
            .finish_non_exhaustive()
    }
}

impl SessionConfig {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        token: impl Into<String>,
        client_version: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            username: username.into(),
            token: token.into(),
            client_version: client_version.into(),
            first_join_delay: Duration::from_millis(DEFAULT_FIRST_JOIN_DELAY_MS),
            connect_timeout: Duration::from_millis(DEFAULT_CONNECT_TIMEOUT_MS),
            normal_send_gap_ms: 0,
            slow_send_gap_ms: DEFAULT_SLOW_GAP_MS,
            slow_hold_ms: DEFAULT_SLOW_HOLD_MS,
            liveness_await_ms: DEFAULT_LIVENESS_AWAIT_MS,
            liveness_probe_ms: DEFAULT_LIVENESS_PROBE_MS,
            resume_tick: Duration::from_millis(RESUME_TICK_MS),
            link: Arc::default(),
            proxy: None,
        }
    }
}

/// Origin of a packet delivered to [`PacketHook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketSource {
    /// Received over the live SmartFoxServer TCP stream.
    Network,
    /// Injected locally via [`Session::inject_client_packet`].
    Injected,
}

/// Synchronous hook invoked for each inbound (or client-injected) packet **before**
/// `Bot::on_socket` fires, so `WorldState` is always up to date when `turu_bot` wakes scripts.
pub type PacketHook = Arc<dyn Fn(&Packet, PacketSource) + Send + Sync>;

/// Result of polling an [`AggroProvider`] on the 250 ms aggro tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AggroPoll {
    /// Aggro mods are disabled; the actor clears pending aggro and stops the 250 ms timer.
    Disabled,
    /// Aggro is enabled, but suppressed right now (dead, loading map, disconnected, or empty cell).
    Idle,
    /// Enqueue `%xt%zm%aggroMon%<room>%<mon_map_ids...>%`.
    Targets { room: i64, mon_map_ids: Vec<i64> },
}

/// Dynamic target provider polled on the 250 ms aggro tick when aggro is enabled.
pub type AggroProvider = Arc<dyn Fn() -> AggroPoll + Send + Sync>;

/// Lifecycle and packet events emitted by the session actor (for M2's `WorldState` and tests).
#[derive(Debug, Clone)]
pub enum SessionEvent {
    LoggedIn {
        uid: i64,
    },
    Packet(Packet),
    SlowedDown(String),
    /// The connection dropped (why), and the session is being resumed. Nothing else changes.
    LinkDown(String),
    /// The session goes on, with this many messages sent again.
    LinkUp {
        resent: usize,
    },
    /// The session is over.
    Disconnected(String),
}

/// Priority-laned, adaptive outbound `%xt%` queue.
///
/// Dequeue order: `afk` -> `scrolls` (FIFO) -> `walk` (latest) -> `normal` (FIFO) -> `aggro`
/// (latest). Overflow eviction drops in reverse importance: `aggro` -> `walk` -> oldest `normal`
/// -> oldest `scrolls`.
#[derive(Debug)]
pub struct Outbox {
    afk: Option<String>,
    scrolls: VecDeque<String>,
    walk: Option<String>,
    normal: VecDeque<String>,
    aggro: Option<String>,
    normal_gap_ms: i64,
    slow_gap_ms: i64,
    slow_hold_ms: i64,
    max_len: usize,
    last_write_ms: Option<i64>,
    slow_until_ms: i64,
    last_aggro: Option<(String, i64)>,
    dropped: u64,
    last_drop_log_ms: i64,
}

impl Outbox {
    pub fn new(normal_gap_ms: i64, slow_gap_ms: i64, slow_hold_ms: i64) -> Self {
        Self {
            afk: None,
            scrolls: VecDeque::new(),
            walk: None,
            normal: VecDeque::new(),
            aggro: None,
            normal_gap_ms: normal_gap_ms.max(0),
            slow_gap_ms: slow_gap_ms.max(0),
            slow_hold_ms: slow_hold_ms.max(0),
            max_len: MAX_OUTBOX_LEN,
            last_write_ms: None,
            slow_until_ms: 0,
            last_aggro: None,
            dropped: 0,
            last_drop_log_ms: 0,
        }
    }

    /// Current minimum gap between outbound `%xt%` packets at `now_ms`.
    pub fn send_gap_ms(&self, now_ms: i64) -> i64 {
        if now_ms < self.slow_until_ms {
            self.slow_gap_ms
        } else {
            self.normal_gap_ms
        }
    }

    /// Widens the send gap after a `"Please slow down"` warning.
    pub fn note_slow_down(&mut self, now_ms: i64) {
        self.slow_until_ms = now_ms.saturating_add(self.slow_hold_ms);
    }

    /// Enqueues an AFK-clear packet in the highest-priority lane so it leaves ahead of actions.
    pub fn enqueue_afk_clear(&mut self, msg: String, now_ms: i64) {
        self.afk = Some(msg);
        self.enforce_cap(now_ms);
    }

    /// Enqueues an outbound `%xt%` packet into its priority lane.
    pub fn enqueue(&mut self, msg: String, now_ms: i64) {
        if wire::is_aggro(&msg) {
            if let Some((ref prev, at)) = self.last_aggro
                && prev == &msg
                && now_ms.saturating_sub(at) < AGGRO_REPEAT_MS
            {
                return;
            }
            self.last_aggro = Some((msg.clone(), now_ms));
            self.aggro = Some(msg);
        } else if wire::is_priority_scroll(&msg) {
            self.scrolls.push_back(msg);
        } else if wire::is_walk(&msg) {
            self.walk = Some(msg);
        } else {
            self.normal.push_back(msg);
        }
        self.enforce_cap(now_ms);
    }

    fn enforce_cap(&mut self, now_ms: i64) {
        let mut dropped_now = 0u64;
        while self.len() > self.max_len {
            if self.aggro.take().is_some()
                || self.walk.take().is_some()
                || self.normal.pop_front().is_some()
                || self.scrolls.pop_front().is_some()
            {
                dropped_now += 1;
            } else {
                break;
            }
        }
        if dropped_now > 0 {
            self.dropped += dropped_now;
            if now_ms.saturating_sub(self.last_drop_log_ms) >= DROP_LOG_INTERVAL_MS {
                self.last_drop_log_ms = now_ms;
                tracing::warn!(
                    "protocol: outbound queue over {}: dropped {} packet(s) ({} total)",
                    self.max_len,
                    dropped_now,
                    self.dropped
                );
            }
        }
    }

    /// Returns how many milliseconds to wait before the next packet may be sent (`None` if empty).
    pub fn wait_ms(&self, now_ms: i64) -> Option<u64> {
        if self.is_empty() {
            return None;
        }
        let gap = self.send_gap_ms(now_ms);
        let wait = match self.last_write_ms {
            Some(last) => last.saturating_add(gap).saturating_sub(now_ms).max(0),
            None => 0,
        };
        Some(u64::try_from(wait).unwrap_or(0))
    }

    /// Pops the highest-priority packet if its send gap has elapsed.
    pub fn pop_ready(&mut self, now_ms: i64) -> Option<String> {
        if self.wait_ms(now_ms) != Some(0) {
            return None;
        }
        let msg = self
            .afk
            .take()
            .or_else(|| self.scrolls.pop_front())
            .or_else(|| self.walk.take())
            .or_else(|| self.normal.pop_front())
            .or_else(|| self.aggro.take())?;
        self.last_write_ms = Some(now_ms);
        Some(msg)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn len(&self) -> usize {
        usize::from(self.afk.is_some())
            + self.scrolls.len()
            + usize::from(self.walk.is_some())
            + self.normal.len()
            + usize::from(self.aggro.is_some())
    }

    /// Clears any queued `aggroMon` packet and its repeat-suppression window so re-enabling
    /// aggro or re-entering a cell can send immediately without waiting `AGGRO_REPEAT_MS`.
    pub fn clear_aggro(&mut self) {
        self.aggro = None;
        self.last_aggro = None;
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

enum Command {
    Send(String),
    InjectClient(String),
    SetAggroTargets(Vec<i64>),
    SetAggroEnabled(bool),
}

/// Handle to a running SmartFoxServer session actor on its own dedicated Tokio thread.
pub struct Session {
    socket_id: u64,
    tx: Option<mpsc::Sender<Command>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("socket_id", &self.socket_id)
            .field("connected", &self.tx.is_some())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Connects to the SmartFoxServer, completes the handshake through `loginResponse`, and
    /// returns a live [`Session`] handle.
    pub fn connect(
        bot: Arc<Bot>,
        config: SessionConfig,
        events: Option<mpsc::UnboundedSender<SessionEvent>>,
    ) -> Result<Self, ProtocolError> {
        Self::connect_with_clock(bot, config, Arc::new(SystemClock), events)
    }

    /// Connects with an injectable [`Clock`] (used by deterministic tests).
    pub fn connect_with_clock(
        bot: Arc<Bot>,
        config: SessionConfig,
        clock: Arc<dyn Clock>,
        events: Option<mpsc::UnboundedSender<SessionEvent>>,
    ) -> Result<Self, ProtocolError> {
        Self::connect_with_hook(bot, config, clock, events, None)
    }

    /// Connects with an injectable [`Clock`] and an optional synchronous [`PacketHook`] that runs
    /// before `Bot::on_socket` for every inbound or injected packet.
    pub fn connect_with_hook(
        bot: Arc<Bot>,
        config: SessionConfig,
        clock: Arc<dyn Clock>,
        events: Option<mpsc::UnboundedSender<SessionEvent>>,
        on_packet: Option<PacketHook>,
    ) -> Result<Self, ProtocolError> {
        Self::connect_with_hooks(bot, config, clock, events, on_packet, None)
    }

    /// Connects with an injectable [`Clock`], optional synchronous [`PacketHook`], and optional
    /// dynamic [`AggroProvider`] evaluated on every 250 ms aggro tick when enabled.
    pub fn connect_with_hooks(
        bot: Arc<Bot>,
        config: SessionConfig,
        clock: Arc<dyn Clock>,
        events: Option<mpsc::UnboundedSender<SessionEvent>>,
        on_packet: Option<PacketHook>,
        aggro_provider: Option<AggroProvider>,
    ) -> Result<Self, ProtocolError> {
        let login_xml = wire::login_msg(&config.username, &config.token, &config.client_version)?;
        let socket_id = NEXT_SOCKET_ID.fetch_add(1, Ordering::Relaxed);
        let (cmd_tx, cmd_rx) = mpsc::channel(CMD_CHANNEL_CAP);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), ProtocolError>>();

        let thread = std::thread::Builder::new()
            .name(format!("Turu Protocol #{socket_id}"))
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(ProtocolError::Io(e)));
                        return;
                    }
                };
                rt.block_on(run_actor(
                    socket_id,
                    bot,
                    config,
                    login_xml,
                    clock,
                    cmd_rx,
                    shutdown_rx,
                    ready_tx,
                    events,
                    on_packet,
                    aggro_provider,
                ));
                // A host name still being looked up can't be cancelled: don't wait for it.
                rt.shutdown_background();
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                socket_id,
                tx: Some(cmd_tx),
                shutdown_tx: Some(shutdown_tx),
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(ProtocolError::Disconnected(
                    "protocol thread exited before handshake completed".into(),
                ))
            }
        }
    }

    pub fn socket_id(&self) -> u64 {
        self.socket_id
    }

    fn send_cmd(&self, cmd: Command) -> Result<(), ProtocolError> {
        let Some(tx) = &self.tx else {
            return Err(ProtocolError::Disconnected("session closed".into()));
        };
        tx.try_send(cmd).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => ProtocolError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => {
                ProtocolError::Disconnected("session actor closed".into())
            }
        })
    }

    /// Enqueues a raw packet (without trailing `\0`) to send to the server. Safe to call from
    /// both synchronous threads and inside a Tokio runtime.
    pub fn send(&self, packet: impl Into<String>) -> Result<(), ProtocolError> {
        let packet = packet.into();
        if packet.as_bytes().contains(&0) {
            return Err(ProtocolError::Invalid(
                "outbound packet must not contain NUL bytes".into(),
            ));
        }
        if packet.as_bytes().first() == Some(&resume::CONTROL) {
            // The server would take it for the connection's own (`~b` ends the session).
            return Err(ProtocolError::Invalid(
                "outbound packet must not be a connection control message".into(),
            ));
        }
        self.send_cmd(Command::Send(packet))
    }

    /// Injects a packet locally into the inbound pipeline (without touching TCP).
    pub fn inject_client_packet(&self, packet: impl Into<String>) -> Result<(), ProtocolError> {
        let packet = packet.into();
        if packet.as_bytes().contains(&0) {
            return Err(ProtocolError::Invalid(
                "injected packet must not contain NUL bytes".into(),
            ));
        }
        self.send_cmd(Command::InjectClient(packet))
    }

    /// Enables or disables the 250 ms `aggroMon` timer with a static target list. Pass an empty
    /// `Vec` to stop aggroing.
    pub fn set_aggro_targets(&self, mon_map_ids: Vec<i64>) -> Result<(), ProtocolError> {
        self.send_cmd(Command::SetAggroTargets(mon_map_ids))
    }

    /// Enables or disables dynamic `aggroMon` polling via the session's [`AggroProvider`].
    pub fn set_aggro_enabled(&self, enabled: bool) -> Result<(), ProtocolError> {
        self.send_cmd(Command::SetAggroEnabled(enabled))
    }

    fn signal_shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.tx.take();
    }

    /// Cleanly sends logout, closes the TCP stream, and waits for the actor thread to exit.
    pub fn disconnect(mut self) {
        self.signal_shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Signal the actor to shut down without blocking the dropping thread on `JoinHandle::join`;
        // callers that want synchronous logout flush call `Session::disconnect`.
        self.signal_shutdown();
    }
}

/// Why the actor stops: the reason the session reports, and the error a caller still waiting for
/// the login gets.
struct Closed {
    reason: String,
    error: ProtocolError,
}

impl Closed {
    fn new(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            error: ProtocolError::Disconnected(reason.clone()),
            reason,
        }
    }

    fn failed(what: &str, error: ProtocolError) -> Self {
        Self {
            reason: format!("{what}: {error}"),
            error,
        }
    }
}

impl From<ProtocolError> for Closed {
    fn from(error: ProtocolError) -> Self {
        Self {
            reason: error.to_string(),
            error,
        }
    }
}

impl From<End> for Closed {
    fn from(End(reason): End) -> Self {
        Self::new(reason)
    }
}

type Dial = Pin<Box<dyn Future<Output = std::io::Result<TcpStream>>>>;
type Timer = Pin<Box<tokio::time::Sleep>>;

struct ActorState {
    socket_id: u64,
    bot: Arc<Bot>,
    config: SessionConfig,
    login_xml: String,
    clock: Arc<dyn Clock>,
    events: Option<mpsc::UnboundedSender<SessionEvent>>,
    on_packet: Option<PacketHook>,
    ready_tx: Option<std::sync::mpsc::Sender<Result<(), ProtocolError>>>,
    /// The connection; `None` while it's down.
    stream: Option<TcpStream>,
    read_buf: Vec<u8>,
    /// How much of `read_buf` is known to hold no NUL.
    scan_offset: usize,
    resume: Resume,
    /// The attempt to connect again, or the wait before it.
    dial: Option<Dial>,
    redial: Option<Timer>,
    first_join: Option<Timer>,
    outbox: Outbox,
    cur_room: i64,
    uid: i64,
    logged_in: bool,
    is_afk: bool,
    last_afk_clear_ms: i64,
    last_inbound_ms: i64,
    await_since_ms: Option<i64>,
    probe_at_ms: Option<i64>,
    aggro_targets: Vec<i64>,
    aggro_enabled: bool,
    aggro_provider: Option<AggroProvider>,
}

impl ActorState {
    fn emit(&self, ev: SessionEvent) {
        if let Some(tx) = &self.events {
            let _ = tx.send(ev);
        }
    }

    /// Answers whoever waits for the login, once.
    fn finish_ready(&mut self, res: Result<(), ProtocolError>) {
        if let Some(tx) = self.ready_tx.take() {
            let _ = tx.send(res);
        }
    }

    fn sync_link(&self) {
        self.config.link.sync(&self.resume, self.clock.now_ms());
    }

    async fn write_bytes(&mut self, bytes: &[u8], timeout: Duration) -> Result<(), ProtocolError> {
        let Some(stream) = &mut self.stream else {
            return Err(ProtocolError::Disconnected("not connected".into()));
        };
        tokio::time::timeout(timeout, async {
            stream.write_all(bytes).await?;
            stream.flush().await
        })
        .await
        .map_err(|_| ProtocolError::Timeout("TCP write"))??;
        Ok(())
    }

    /// Sends a control message. `Bot` never sees these: one of them carries the session's token.
    async fn write_control(&mut self, message: &str) -> Result<(), ProtocolError> {
        self.write_bytes(format!("{message}\0").as_bytes(), WRITE_TIMEOUT)
            .await
    }

    /// Sends a message, or keeps it for the resume while the connection is down. A connection
    /// that fails here is resumed when it can be.
    async fn write_wire(&mut self, what: &str, raw: &str, timeout: Duration) -> Result<(), Closed> {
        let Some(kept) = self.bot.capture.process(raw.as_bytes(), true) else {
            return Ok(());
        };
        if kept.contains(&0) {
            return Err(Closed::failed(
                what,
                ProtocolError::Invalid(
                    "outbound packet contains embedded NUL after capture".into(),
                ),
            ));
        }
        if kept.first().is_none_or(|&b| b == resume::CONTROL) {
            // The two sides wouldn't count it alike.
            tracing::warn!("protocol: an empty or control message isn't sent");
            return Ok(());
        }
        let mut framed = Vec::with_capacity(kept.len() + 1);
        framed.extend_from_slice(&kept);
        framed.push(0);

        // Counted before it's written: a write that fails halfway is sent again.
        let outgoing = match self.resume.count_sent(&framed) {
            Ok(outgoing) => outgoing,
            Err(end) => return Err(end.into()),
        };
        if self.resume.is_active() {
            self.config.link.sent(raw, self.resume.sent());
        }
        let written = match outgoing {
            Outgoing::Hold => Ok(()),
            Outgoing::Write => self.write_bytes(&framed, timeout).await,
            Outgoing::GiveUpResume => {
                tracing::warn!("protocol: too much unconfirmed: this session can't be resumed now");
                self.sync_link();
                let mut bytes = b"~o\0".to_vec();
                bytes.extend_from_slice(&framed);
                self.write_bytes(&bytes, timeout).await
            }
        };
        if let Err(error) = written {
            self.lost(Closed::failed(what, error))?;
        }
        self.bot.on_socket(self.socket_id, Direction::Sent, &framed);
        Ok(())
    }

    /// The connection failed: starts resuming the session, or ends it with `closed` when it
    /// can't be.
    fn lost(&mut self, closed: Closed) -> Result<(), Closed> {
        // Turu: the game would resume a login too. There's nothing to keep yet, and whoever
        // connects waits for the answer and tries again.
        if !self.resume.is_active() || !self.logged_in {
            return Err(closed);
        }
        self.kill();
        let now = self.clock.now_ms();
        if self.resume.phase() != Phase::Live {
            return self.try_failed();
        }
        self.resume.dropped(now)?;
        tracing::warn!("protocol: connection lost ({}), resuming", closed.reason);
        self.outbox.clear_aggro();
        self.start_dial()?;
        self.sync_link();
        self.emit(SessionEvent::LinkDown(closed.reason));
        Ok(())
    }

    /// Drops the connection and whatever half message came on it.
    fn kill(&mut self) {
        self.stream = None;
        self.dial = None;
        self.redial = None;
        self.read_buf.clear();
        self.scan_offset = 0;
    }

    fn start_dial(&mut self) -> Result<(), Closed> {
        self.redial = None;
        let timeout = self.resume.dial(self.clock.now_ms())?;
        let host = self.config.host.clone();
        let port = self.config.port;
        let proxy = self.config.proxy.clone();
        self.dial = Some(Box::pin(async move {
            tokio::time::timeout(
                Duration::from_millis(timeout),
                crate::proxy::connect_tcp(&host, port, proxy.as_ref()),
            )
            .await?
        }));
        Ok(())
    }

    /// This attempt failed: waits for the next one, or gives up.
    fn try_failed(&mut self) -> Result<(), Closed> {
        let wait = self.resume.try_failed(self.clock.now_ms())?;
        self.kill();
        self.redial = Some(Box::pin(tokio::time::sleep(Duration::from_millis(wait))));
        Ok(())
    }

    async fn say_bye(&mut self) {
        let bye = format!("{}\0", resume::BYE);
        let _ = self.write_bytes(bye.as_bytes(), SHUTDOWN_TIMEOUT).await;
    }

    /// Connected again: asks for the session back.
    async fn dialed(&mut self, res: std::io::Result<TcpStream>) -> Result<(), Closed> {
        self.dial = None;
        match res {
            Ok(stream) => {
                configure_socket(&stream);
                self.stream = Some(stream);
                let ask = self.resume.connected();
                match self.write_control(&ask).await {
                    Ok(()) => Ok(()),
                    Err(e) => self.lost(Closed::failed("resume", e)),
                }
            }
            Err(e) => {
                tracing::debug!("protocol: connecting again failed: {e}");
                self.try_failed()
            }
        }
    }

    /// Whether something came that isn't read yet. Asks the system, not tokio, whose own idea of
    /// it can be behind after a stall.
    fn has_unread(&self) -> bool {
        self.stream.as_ref().is_some_and(|stream| {
            let mut byte = [std::mem::MaybeUninit::uninit()];
            matches!(SockRef::from(stream).peek(&mut byte), Ok(1..))
        })
    }

    async fn resume_tick(&mut self) -> Result<(), Closed> {
        if self.has_unread() {
            self.resume.heard(self.clock.now_ms());
        }
        match self.resume.tick(self.clock.now_ms()) {
            Due::Send(messages) => {
                for message in messages {
                    if let Err(e) = self.write_control(&message).await {
                        return self.lost(Closed::failed("write failed", e));
                    }
                }
                Ok(())
            }
            Due::Drop => self.lost(Closed::new("server went silent")),
            Due::TryFailed => self.try_failed(),
            Due::End(end) => Err(end.into()),
        }
    }

    /// `n` bytes came, now in `chunk`.
    async fn on_bytes(&mut self, chunk: &[u8]) -> Result<(), Closed> {
        self.resume.heard(self.clock.now_ms());
        self.read_buf.extend_from_slice(chunk);
        while let Some(rel_nul) = self.read_buf[self.scan_offset..]
            .iter()
            .position(|&b| b == 0)
        {
            let nul = self.scan_offset + rel_nul;
            if nul > MAX_FRAME_BYTES {
                return Err(
                    ProtocolError::Disconnected("frame exceeded 16 MiB limit".into()).into(),
                );
            }
            let frame: Vec<u8> = self.read_buf.drain(..=nul).collect();
            self.scan_offset = 0;
            self.on_frame(&frame[..nul]).await?;
            if self.stream.is_none() {
                // Writing an answer failed: what else came with it, the server sends again.
                return Ok(());
            }
        }
        if self.read_buf.len() > MAX_FRAME_BYTES {
            return Err(ProtocolError::Disconnected("frame exceeded 16 MiB limit".into()).into());
        }
        self.scan_offset = self.read_buf.len();
        if self.read_buf.is_empty() && self.read_buf.capacity() > READ_BUF_SHRINK_THRESHOLD {
            self.read_buf.shrink_to(READ_BUF_INIT_CAP);
        }
        Ok(())
    }

    async fn on_frame(&mut self, raw: &[u8]) -> Result<(), Closed> {
        if raw.first() == Some(&resume::CONTROL) {
            return self.on_control(&String::from_utf8_lossy(raw)).await;
        }
        // Before anything can drop or fail on it: the server counted it too, empty or not.
        self.resume.count_received()?;
        if raw.is_empty() {
            return Ok(());
        }
        match handle_inbound_frame(self, raw, PacketSource::Network) {
            FrameAction::Continue => Ok(()),
            FrameAction::SendXml(xml) => self.write_wire("write failed", &xml, WRITE_TIMEOUT).await,
            FrameAction::ScheduleFirstJoin => {
                self.finish_ready(Ok(()));
                let delay = self.config.first_join_delay;
                self.first_join = Some(Box::pin(tokio::time::sleep(delay)));
                Ok(())
            }
            FrameAction::Fail(err) => Err(err.into()),
        }
    }

    async fn on_control(&mut self, message: &str) -> Result<(), Closed> {
        let now = self.clock.now_ms();
        match self.resume.control(message, now) {
            Control::Nothing => self.sync_link(),
            Control::Started => {
                self.bot
                    .logs
                    .debug
                    .push("The server can resume this session if the connection drops.".to_owned());
                self.sync_link();
            }
            Control::Resumed { bytes, resent } => {
                tracing::info!("protocol: session resumed, {resent} message(s) sent again");
                self.sync_link();
                self.last_inbound_ms = now;
                self.await_since_ms = None;
                self.probe_at_ms = None;
                self.emit(SessionEvent::LinkUp { resent });
                if let Err(e) = self.write_bytes(&bytes, WRITE_TIMEOUT).await {
                    return self.lost(Closed::failed("write failed", e));
                }
            }
            Control::End(end) => return Err(end.into()),
        }
        Ok(())
    }

    /// The client's own disconnect: logs out where it can.
    async fn log_out(&mut self) -> Closed {
        if self.logged_in && self.stream.is_some() && !self.resume.is_down() {
            let logout = wire::xt("cmd", &["logout"], 1);
            // Turu: not counted for a resume when it fails, as nothing resumes from here.
            let _ = self.write_last(&logout).await;
        }
        Closed::new("disconnected by client")
    }

    async fn write_last(&mut self, raw: &str) -> Result<(), ProtocolError> {
        let Some(kept) = self.bot.capture.process(raw.as_bytes(), true) else {
            return Ok(());
        };
        let mut framed = kept.into_owned();
        framed.push(0);
        self.write_bytes(&framed, SHUTDOWN_TIMEOUT).await?;
        self.bot.on_socket(self.socket_id, Direction::Sent, &framed);
        Ok(())
    }

    fn maybe_postpone_afk(&mut self, now_ms: i64) {
        if !self.is_afk || now_ms.saturating_sub(self.last_afk_clear_ms) < AFK_THROTTLE_MS {
            return;
        }
        self.last_afk_clear_ms = now_ms;
        self.is_afk = false;
        self.outbox
            .enqueue_afk_clear(wire::xt("afk", &["false"], 1), now_ms);
    }

    fn enqueue_outbound(&mut self, msg: String, now_ms: i64) {
        if wire::is_afk_action(&msg) {
            self.maybe_postpone_afk(now_ms);
        }
        if self.await_since_ms.is_none() && wire::expects_reply(&msg) {
            self.await_since_ms = Some(now_ms);
        }
        self.outbox.enqueue(msg, now_ms);
    }
}

enum FrameAction {
    Continue,
    SendXml(String),
    ScheduleFirstJoin,
    Fail(ProtocolError),
}

#[expect(
    clippy::too_many_arguments,
    reason = "actor entry point receives its owned channels and state"
)]
async fn run_actor(
    socket_id: u64,
    bot: Arc<Bot>,
    config: SessionConfig,
    login_xml: String,
    clock: Arc<dyn Clock>,
    mut cmd_rx: mpsc::Receiver<Command>,
    mut shutdown_rx: oneshot::Receiver<()>,
    ready_tx: std::sync::mpsc::Sender<Result<(), ProtocolError>>,
    events: Option<mpsc::UnboundedSender<SessionEvent>>,
    on_packet: Option<PacketHook>,
    aggro_provider: Option<AggroProvider>,
) {
    let connect_deadline = tokio::time::Instant::now() + config.connect_timeout;
    let stream = match tokio::time::timeout_at(
        connect_deadline,
        crate::proxy::connect_tcp(&config.host, config.port, config.proxy.as_ref()),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) => {
            let _ = ready_tx.send(Err(ProtocolError::Io(e)));
            return;
        }
        Err(_) => {
            let _ = ready_tx.send(Err(ProtocolError::Timeout("TCP connect")));
            return;
        }
    };
    configure_socket(&stream);

    let now = clock.now_ms();
    let outbox = Outbox::new(
        config.normal_send_gap_ms,
        config.slow_send_gap_ms,
        config.slow_hold_ms,
    );
    let mut state = ActorState {
        socket_id,
        bot,
        config,
        login_xml,
        clock,
        events,
        on_packet,
        ready_tx: Some(ready_tx),
        stream: Some(stream),
        read_buf: Vec::with_capacity(READ_BUF_INIT_CAP),
        scan_offset: 0,
        resume: Resume::default(),
        dial: None,
        redial: None,
        first_join: None,
        outbox,
        cur_room: 1,
        uid: 0,
        logged_in: false,
        is_afk: false,
        last_afk_clear_ms: 0,
        last_inbound_ms: now,
        await_since_ms: None,
        probe_at_ms: None,
        aggro_targets: Vec::new(),
        aggro_enabled: false,
        aggro_provider,
    };

    let remaining = connect_deadline.saturating_duration_since(tokio::time::Instant::now());
    if let Err(closed) = state
        .write_wire(
            "write failed",
            &wire::ver_chk(),
            remaining.min(WRITE_TIMEOUT),
        )
        .await
    {
        state.bot.on_socket_closed(socket_id);
        state.finish_ready(Err(closed.error));
        return;
    }

    let Err(closed) =
        run_session(&mut state, &mut cmd_rx, &mut shutdown_rx, connect_deadline).await;

    if state.resume.wants_bye() {
        state.say_bye().await;
    }
    state.resume = Resume::default();
    state.sync_link();
    state.finish_ready(Err(closed.error));
    if let Some(stream) = &mut state.stream {
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, stream.shutdown()).await;
    }
    state.bot.on_socket_closed(socket_id);
    state.emit(SessionEvent::Disconnected(closed.reason));
}

/// Waits for `timer`, or forever without one.
async fn elapsed(timer: &mut Option<Timer>) {
    match timer {
        Some(timer) => timer.await,
        None => std::future::pending().await,
    }
}

async fn read_some(stream: &mut Option<TcpStream>, chunk: &mut [u8]) -> std::io::Result<usize> {
    match stream {
        Some(stream) => stream.read(chunk).await,
        None => std::future::pending().await,
    }
}

async fn dial_done(dial: &mut Option<Dial>) -> std::io::Result<TcpStream> {
    match dial {
        Some(dial) => dial.await,
        None => std::future::pending().await,
    }
}

/// Runs the session, over as many connections as it takes, until it returns why it ended.
async fn run_session(
    state: &mut ActorState,
    cmd_rx: &mut mpsc::Receiver<Command>,
    shutdown_rx: &mut oneshot::Receiver<()>,
    connect_deadline: tokio::time::Instant,
) -> Result<std::convert::Infallible, Closed> {
    let mut chunk = [0u8; 8192];
    let handshake_deadline = tokio::time::sleep_until(connect_deadline);
    tokio::pin!(handshake_deadline);

    let ticker = |period: Duration| {
        let mut tick = tokio::time::interval(period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick
    };
    let mut liveness_tick = ticker(Duration::from_millis(LIVENESS_TICK_MS));
    let mut resume_tick = ticker(state.config.resume_tick);
    let mut aggro_tick = ticker(Duration::from_millis(AGGRO_TICK_MS));

    loop {
        // While the connection is down these are kept for the resume, as the game does.
        while let Some(msg) = state.outbox.pop_ready(state.clock.now_ms()) {
            state
                .write_wire("write failed", &msg, WRITE_TIMEOUT)
                .await?;
        }

        let flush_wait = state.outbox.wait_ms(state.clock.now_ms());
        let flush_sleep = async {
            match flush_wait {
                Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            _ = &mut *shutdown_rx => return Err(state.log_out().await),
            () = &mut handshake_deadline, if !state.logged_in => {
                return Err(Closed {
                    reason: "handshake timed out".into(),
                    error: ProtocolError::Timeout("SmartFox handshake"),
                });
            }
            res = read_some(&mut state.stream, &mut chunk) => match res {
                Ok(0) => state.lost(Closed::new("server closed connection"))?,
                Ok(n) => state.on_bytes(&chunk[..n]).await?,
                Err(e) => state.lost(Closed {
                    reason: format!("read error: {e}"),
                    error: ProtocolError::Io(e),
                })?,
            },
            res = dial_done(&mut state.dial) => state.dialed(res).await?,
            () = elapsed(&mut state.redial) => state.start_dial()?,
            _ = resume_tick.tick(), if state.resume.is_active() => state.resume_tick().await?,
            () = elapsed(&mut state.first_join) => {
                state.first_join = None;
                let now = state.clock.now_ms();
                state.enqueue_outbound(wire::xt("firstJoin", &[], 1), now);
                // The game sends its ignore list next, and this when nobody is on it.
                state.enqueue_outbound(wire::xt("cmd", &["ignoreList", "$clearAll"], 1), now);
            }
            () = flush_sleep => {}
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(Command::Send(msg)) => {
                        if msg.starts_with("%xt%") {
                            let now = state.clock.now_ms();
                            state.enqueue_outbound(msg, now);
                        } else {
                            state.write_wire("write failed", &msg, WRITE_TIMEOUT).await?;
                        }
                    }
                    Some(Command::InjectClient(pkt)) => {
                        let _ = handle_inbound_frame(
                            state,
                            pkt.as_bytes(),
                            PacketSource::Injected,
                        );
                    }
                    Some(Command::SetAggroTargets(ids)) => {
                        if ids.is_empty() {
                            state.outbox.clear_aggro();
                        }
                        state.aggro_targets = ids;
                    }
                    Some(Command::SetAggroEnabled(enabled)) => {
                        state.aggro_enabled = enabled;
                        if !enabled {
                            state.outbox.clear_aggro();
                        }
                    }
                    None => return Err(state.log_out().await),
                }
            }
            // Turu: no pulls while the connection is down. The game's player wouldn't make them,
            // and the server would get them all at once.
            _ = aggro_tick.tick(), if state.logged_in && !state.resume.is_down() && ((state.aggro_enabled && state.aggro_provider.is_some()) || !state.aggro_targets.is_empty()) => {
                let poll = if state.aggro_enabled
                    && let Some(provider) = &state.aggro_provider
                {
                    provider()
                } else if !state.aggro_targets.is_empty() {
                    AggroPoll::Targets {
                        room: state.cur_room,
                        mon_map_ids: state.aggro_targets.clone(),
                    }
                } else {
                    AggroPoll::Disabled
                };
                match poll {
                    AggroPoll::Targets { room, mon_map_ids }
                        if room > 0 && !mon_map_ids.is_empty() =>
                    {
                        let ids: Vec<String> = mon_map_ids.iter().map(i64::to_string).collect();
                        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
                        let pkt = wire::xt("aggroMon", &refs, room);
                        let now = state.clock.now_ms();
                        state.enqueue_outbound(pkt, now);
                    }
                    AggroPoll::Disabled => {
                        state.aggro_enabled = false;
                        state.outbox.clear_aggro();
                    }
                    AggroPoll::Idle | AggroPoll::Targets { .. } => {
                        state.outbox.clear_aggro();
                    }
                }
            }
            // A session that can be resumed pings instead (`resume_tick`), and sooner.
            _ = liveness_tick.tick(), if state.logged_in && !state.resume.is_active() => {
                let now = state.clock.now_ms();
                if let Some(probe_at) = state.probe_at_ms {
                    if now.saturating_sub(probe_at) >= state.config.liveness_probe_ms {
                        return Err(Closed::new("liveness probe timed out"));
                    }
                } else if let Some(await_since) = state.await_since_ms
                    && now.saturating_sub(await_since) >= state.config.liveness_await_ms
                    && now.saturating_sub(state.last_inbound_ms) >= state.config.liveness_await_ms
                {
                    state.probe_at_ms = Some(now);
                    let uid = state.uid.to_string();
                    let probe = wire::xt("retrieveUserData", &[uid.as_str()], state.cur_room);
                    state
                        .write_wire("liveness probe write failed", &probe, WRITE_TIMEOUT)
                        .await?;
                }
            }
        }
    }
}

fn handle_inbound_frame(state: &mut ActorState, raw: &[u8], source: PacketSource) -> FrameAction {
    let from_network = source == PacketSource::Network;
    let now = state.clock.now_ms();
    if from_network {
        state.last_inbound_ms = now;
        state.await_since_ms = None;
        state.probe_at_ms = None;
    }

    let kept = if from_network {
        match state.bot.capture.process(raw, false) {
            Some(kept) => kept,
            None => return FrameAction::Continue,
        }
    } else {
        std::borrow::Cow::Borrowed(raw)
    };

    let wire_text = String::from_utf8_lossy(&kept);
    let packet = wire::parse(&wire_text);

    let action = match &packet {
        Packet::Sys {
            action: Some(act),
            room,
            ..
        } => match act.as_str() {
            "apiOK" if from_network && !state.logged_in => {
                FrameAction::SendXml(state.login_xml.clone())
            }
            "apiKO" if from_network && !state.logged_in => {
                FrameAction::Fail(ProtocolError::VersionRejected)
            }
            "logKO" if from_network && !state.logged_in => {
                FrameAction::Fail(ProtocolError::LoginFailed("logKO".into()))
            }
            "joinOK" => {
                if let Some(r) = room {
                    state.cur_room = *r;
                }
                FrameAction::Continue
            }
            _ => FrameAction::Continue,
        },
        Packet::Xt { cmd, args, .. } => match cmd.as_str() {
            "loginResponse" if from_network && !state.logged_in => {
                if args.first().map(String::as_str) == Some("true") {
                    state.uid = args.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                    state.logged_in = true;
                    state.emit(SessionEvent::LoggedIn { uid: state.uid });
                    FrameAction::ScheduleFirstJoin
                } else {
                    let reason = args.get(3..).map(|s| s.join(" ")).unwrap_or_default();
                    if reason.to_ascii_lowercase().contains("full") {
                        FrameAction::Fail(ProtocolError::ServerFull(reason))
                    } else {
                        FrameAction::Fail(ProtocolError::LoginFailed(if reason.is_empty() {
                            args.join("%")
                        } else {
                            reason
                        }))
                    }
                }
            }
            "server" | "warning" if from_network => {
                let text = args.join(" ");
                if wire::is_slow_down(&text) {
                    state.outbox.note_slow_down(now);
                    state.emit(SessionEvent::SlowedDown(text));
                }
                FrameAction::Continue
            }
            "uotls" => {
                if let (Some(user), Some(csv)) = (args.first(), args.get(1))
                    && user.eq_ignore_ascii_case(&state.config.username)
                    && let Some(afk) = wire::parse_uotls_afk(csv)
                {
                    state.is_afk = afk;
                    if from_network && afk {
                        state.maybe_postpone_afk(now);
                    }
                }
                FrameAction::Continue
            }
            _ => FrameAction::Continue,
        },
        Packet::Json {
            cmd: Some(cmd),
            room,
            data,
            ..
        } => {
            if cmd == "moveToArea" {
                let area_id = data
                    .get("areaId")
                    .and_then(|v| {
                        v.as_i64()
                            .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
                    })
                    .filter(|&id| id > 0)
                    .or_else(|| (*room).filter(|&id| id > 0));
                if let Some(r) = area_id {
                    state.cur_room = r;
                }
            } else if cmd == "uotls"
                && data
                    .get("unm")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|u| u.eq_ignore_ascii_case(&state.config.username))
                && let Some(afk) = data
                    .get("o")
                    .and_then(|o| o.get("afk"))
                    .and_then(serde_json::Value::as_bool)
            {
                state.is_afk = afk;
                if from_network && afk {
                    state.maybe_postpone_afk(now);
                }
            }
            FrameAction::Continue
        }
        _ => FrameAction::Continue,
    };

    // Update WorldState synchronously BEFORE forwarding to `Bot::on_socket` so wakes never see
    // stale state (Section 5 ordering contract).
    if let Some(ref hook) = state.on_packet {
        hook(&packet, source);
    }

    // Forward raw bytes with trailing `\0` restored to `Bot::on_socket` synchronously in order.
    let mut framed = Vec::with_capacity(kept.len() + 1);
    framed.extend_from_slice(&kept);
    framed.push(0);
    state
        .bot
        .on_socket(state.socket_id, Direction::Received, &framed);
    state.emit(SessionEvent::Packet(packet));

    action
}

fn configure_socket(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = configure_tcp_keepalive(SockRef::from(stream));
}

fn configure_tcp_keepalive(sock: SockRef<'_>) -> std::io::Result<()> {
    let keepalive = TcpKeepalive::new()
        .with_time(TCP_KEEPALIVE_TIME)
        .with_interval(TCP_KEEPALIVE_INTERVAL);
    #[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
    let keepalive = keepalive.with_retries(TCP_KEEPALIVE_RETRIES);
    sock.set_tcp_keepalive(&keepalive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbox_prioritizes_afk_scrolls_walks_normal_aggro() {
        let mut outbox = Outbox::new(0, 350, 30_000);
        outbox.enqueue("%xt%zm%gar%1%1%a1>m:1%wvz%".into(), 1000);
        outbox.enqueue("%xt%zm%aggroMon%1%3%".into(), 1000);
        // Same aggro within 2 s is ignored.
        outbox.enqueue("%xt%zm%aggroMon%1%3%".into(), 1500);
        // Different aggro replaces queued aggro.
        outbox.enqueue("%xt%zm%aggroMon%1%3%4%".into(), 1600);
        // Scroll queued before walk must STILL precede walk.
        outbox.enqueue("%xt%zm%gar%1%2%i1>m:1%wvz%".into(), 1700);
        outbox.enqueue("%xt%zm%mv%1%10%20%8%".into(), 1750);
        outbox.enqueue("%xt%zm%mv%1%30%40%8%".into(), 1800);
        // AFK clear goes ahead of everything.
        outbox.enqueue_afk_clear("%xt%zm%afk%1%false%".into(), 1850);

        assert_eq!(
            outbox.pop_ready(1900).as_deref(),
            Some("%xt%zm%afk%1%false%")
        );
        assert_eq!(
            outbox.pop_ready(1900).as_deref(),
            Some("%xt%zm%gar%1%2%i1>m:1%wvz%")
        );
        assert_eq!(
            outbox.pop_ready(1900).as_deref(),
            Some("%xt%zm%mv%1%30%40%8%")
        );
        assert_eq!(
            outbox.pop_ready(1900).as_deref(),
            Some("%xt%zm%gar%1%1%a1>m:1%wvz%")
        );
        assert_eq!(
            outbox.pop_ready(1900).as_deref(),
            Some("%xt%zm%aggroMon%1%3%4%")
        );
        assert!(outbox.is_empty());
    }

    #[test]
    fn outbox_widens_gap_on_slow_down_and_evicts_filler_before_normal_and_scrolls() {
        let mut outbox = Outbox::new(0, 350, 30_000);
        outbox.note_slow_down(1000);
        outbox.enqueue("%xt%zm%gar%1%1%a1>m:1%wvz%".into(), 1000);
        outbox.enqueue("%xt%zm%gar%1%2%a2>m:1%wvz%".into(), 1000);
        assert!(outbox.pop_ready(1000).is_some());
        assert_eq!(outbox.wait_ms(1100), Some(250));
        assert!(outbox.pop_ready(1100).is_none());
        assert!(outbox.pop_ready(1350).is_some());

        // Past the 30 s hold window, normal gap (0 ms) resumes.
        assert_eq!(outbox.send_gap_ms(31_000), 0);

        // Fill with 1 scroll, 1 walk, 1 aggro, and 60 normal packets -> overflow drops aggro,
        // walk, and oldest normal, preserving the scroll.
        outbox.enqueue("%xt%zm%gar%1%0%i1>m:1%wvz%".into(), 31_000);
        outbox.enqueue("%xt%zm%mv%1%10%20%8%".into(), 31_000);
        outbox.enqueue("%xt%zm%aggroMon%1%3%".into(), 31_000);
        for i in 0..60 {
            outbox.enqueue(format!("%xt%zm%gar%1%{i}%a1>m:1%wvz%"), 31_000);
        }
        assert_eq!(outbox.len(), MAX_OUTBOX_LEN);
        assert_eq!(outbox.dropped(), 3);
        // Priority scroll survived intact at the front.
        assert_eq!(
            outbox.pop_ready(31_000).as_deref(),
            Some("%xt%zm%gar%1%0%i1>m:1%wvz%")
        );
        // Oldest normal packet (0) was evicted after aggro & walk; next is packet 1.
        assert_eq!(
            outbox.pop_ready(31_000).as_deref(),
            Some("%xt%zm%gar%1%1%a1>m:1%wvz%")
        );
    }

    #[test]
    fn session_config_debug_redacts_token() {
        let cfg = SessionConfig::new("127.0.0.1", 5588, "Questwalker", "secret-tok", "5.01");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("secret-tok"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn configure_tcp_keepalive_enables_relaxed_keepalive_window() {
        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .expect("create TCP socket");

        configure_tcp_keepalive(SockRef::from(&socket)).expect("configure TCP keepalive");

        assert!(
            socket.keepalive().expect("read SO_KEEPALIVE"),
            "SO_KEEPALIVE must be enabled"
        );
        #[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(
                socket
                    .tcp_keepalive_time()
                    .expect("read TCP keepalive idle time"),
                TCP_KEEPALIVE_TIME
            );
            assert_eq!(
                socket
                    .tcp_keepalive_interval()
                    .expect("read TCP keepalive interval"),
                TCP_KEEPALIVE_INTERVAL
            );
            assert_eq!(
                socket
                    .tcp_keepalive_retries()
                    .expect("read TCP keepalive retries"),
                TCP_KEEPALIVE_RETRIES
            );
        }
    }
}
