//! Flashless AQW wire-protocol client and headless host (`docs/PROTOCOL_HOST_PROPOSAL.md`).
//!
//! - [`wire`]: SmartFoxServer XML / `%xt%` / JSON framing and packet classification.
//! - [`auth`]: HTTPS login (`api/login/now`), server list (`api/data/servers`), and `vParam`
//!   extraction from `Game*.swf` via `swf` without executing Flash.
//! - [`socket`]: dedicated Tokio session actor managing the TCP SmartFoxServer connection,
//!   `CaptureProxy` + `Bot::on_socket` / `Bot::on_socket_closed`, adaptive outbound pacing,
//!   priority queue, AFK postpone, aggro timers, and liveness probing.
//! - [`resume`]: AQW's connection resume (message counts, what to send again, when to give up).
//! - [`world`]: in-memory AQW client state model (`WorldState`), AQW 5.0 `InvCat` pools, and typed path router.
//! - [`bridge`]: [`bridge::ProtocolHost`] implementing [`turu_bot::host::FlashHost`] (all 68 callbacks).
//! - [`swf_meta`]: async cached map SWF metadata loader (`map_pads`, `map_items`, `mtcid`, `map-hooks.json`).
//! - [`driver`]: live runtime driver connecting [`bridge::ProtocolHost`] to [`auth`], [`socket`], and [`swf_meta`].

pub mod auth;
pub mod bridge;
pub mod driver;
pub mod proxy;
pub mod resume;
pub mod socket;
pub mod swf_meta;
pub mod wire;
pub mod world;

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Errors produced by the protocol transport and authentication layers.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("invalid JSON response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("login rejected: {0}")]
    LoginFailed(String),
    #[error("server is full: {0}")]
    ServerFull(String),
    #[error("server rejected client version (apiKO)")]
    VersionRejected,
    #[error("connection closed: {0}")]
    Disconnected(String),
    #[error("timed out: {0}")]
    Timeout(&'static str),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("session command queue is full")]
    QueueFull,
}

/// Injectable Unix-epoch millisecond clock so cooldowns, backoff, and liveness are deterministic
/// in tests and tape replays.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// Production wall-clock time in Unix epoch milliseconds.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    }
}

/// Deterministic clock for tests.
#[derive(Debug)]
pub struct ManualClock {
    now_ms: AtomicI64,
}

impl ManualClock {
    #[must_use]
    pub fn new(start_ms: i64) -> Self {
        Self {
            now_ms: AtomicI64::new(start_ms),
        }
    }

    pub fn advance(&self, delta_ms: i64) -> i64 {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }

    pub fn set(&self, ms: i64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}
