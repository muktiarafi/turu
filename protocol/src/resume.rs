//! AQW's connection resume: a session that outlives its TCP connection.
//!
//! A server that offers it answers `verChk` (`rs='1'`) with a token (`~h`). From then on both
//! sides count the messages they get and keep those they sent until the other side has them; when
//! the connection drops, the client connects again, shows its token and its counts (`~r`), and
//! each side sends again only what the other never got.
//!
//! [`Resume`] is that bookkeeping, as `SmartFoxClient.as` does it: no sockets and no timers, only
//! what to do next, which [`crate::socket`] does. [`LinkState`] is what the rest of the client
//! sees of it: whether the connection is down, and which purchases may still be on their way.

use crate::wire;
use parking_lot::{Mutex, MutexGuard};
use std::collections::{HashMap, VecDeque};

/// What starts every control message. They aren't counted, and only the transport reads them.
pub const CONTROL: u8 = b'~';
/// `~b`: this client is done with the session, so the server needn't keep it.
pub const BYE: &str = "~b";

/// The game's words for a session the server wouldn't give back.
pub const REFUSED: &str = "Connection to the server was lost and your session could not be restored. Please log in again.";
/// The game's words for a session that couldn't be resumed in time.
pub const NOT_RESTORED: &str = "Connection to the server was lost and could not be restored. Please check your internet connection and log in again.";
/// A connection that closed after the server had ended the session (`~e`): a plain disconnect.
pub const ENDED: &str = "server ended the session";

const MIN_TOKEN_LEN: usize = 16;
const MAX_GRACE_MS: i64 = 120_000;
/// Unacknowledged bytes kept to send again.
const MAX_HELD_BYTES: usize = 262_144;
const PING_AFTER_MS: i64 = 4_000;
const SILENT_AFTER_MS: i64 = 8_000;
/// A tick this late means the process slept, not that the server was silent.
const LATE_TICK_MS: i64 = 3_000;
const TRY_MAX_MS: i64 = 5_000;
const TRY_MIN_MS: i64 = 250;
const TRY_DELAYS_MS: [i64; 5] = [250, 500, 1_000, 2_000, 4_000];
const GAP_SLACK_MS: i64 = 1_000;
/// How long after a resume an answer to an earlier request may still come.
const SETTLE_MS: i64 = 3_000;
/// A request without an answer blocks its repeat no longer than this.
const PEND_MAX_MS: i64 = 15_000;

/// Where the connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Connected.
    Live,
    /// Down, waiting to try again.
    Gap,
    /// Connecting.
    Dialing,
    /// Connected and asked (`~r`), waiting for the server to accept (`~R`).
    Waiting,
}

/// The session is over, and why ([`REFUSED`], [`NOT_RESTORED`] or [`ENDED`]). The caller sends
/// [`BYE`] first when [`Resume::wants_bye`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End(pub &'static str);

/// What to do with a message that was just counted as sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outgoing {
    Write,
    /// The connection is down: it goes out with the resume.
    Hold,
    /// Too much is unacknowledged to keep: send `~o`, then the message. There's no resume from here.
    GiveUpResume,
}

/// What a control message asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    Nothing,
    /// A token came: the session can be resumed from now on.
    Started,
    /// The server took the session back: write this (`~s` and every message it never got).
    Resumed {
        bytes: Vec<u8>,
        resent: usize,
    },
    End(End),
}

/// What is due, once a second.
#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    /// Control messages to send (often none).
    Send(Vec<String>),
    /// The server is silent: drop the connection and resume.
    Drop,
    /// This attempt took too long.
    TryFailed,
    End(End),
}

/// A session's token, counts and unacknowledged messages. Without a token (`is_active`) nothing is
/// counted and a dropped connection is a lost session.
pub struct Resume {
    token: Option<String>,
    grace_ms: i64,
    phase: Phase,
    /// Messages received, sent, and sent that the server has confirmed.
    rx: u64,
    tx: u64,
    acked: u64,
    /// The `rx` last confirmed to the server.
    told: Option<u64>,
    /// Which attempt this is, over the whole session.
    generation: u32,
    /// The messages `acked + 1 ..= tx`, each with its NUL.
    held: VecDeque<Vec<u8>>,
    held_bytes: usize,
    /// The server ended the session (`~e`): it closes the connection next.
    ended: bool,
    /// It has no such session (`~x`).
    refused: bool,
    pinged: bool,
    last_recv_ms: i64,
    last_tick_ms: i64,
    deadline_ms: i64,
    tries: usize,
    try_start_ms: i64,
}

impl Default for Resume {
    fn default() -> Self {
        Self {
            token: None,
            grace_ms: 0,
            phase: Phase::Live,
            rx: 0,
            tx: 0,
            acked: 0,
            told: Some(0),
            generation: 0,
            held: VecDeque::new(),
            held_bytes: 0,
            ended: false,
            refused: false,
            pinged: false,
            last_recv_ms: 0,
            last_tick_ms: 0,
            deadline_ms: 0,
            tries: 0,
            try_start_ms: 0,
        }
    }
}

/// The number a control message carries, or `None` for anything else.
fn number(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

impl Resume {
    /// Whether the server gave this session a token.
    pub fn is_active(&self) -> bool {
        self.token.is_some()
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Whether the connection is down and being resumed.
    pub fn is_down(&self) -> bool {
        self.is_active() && self.phase != Phase::Live
    }

    /// How many messages were sent since the token came.
    pub fn sent(&self) -> u64 {
        self.tx
    }

    /// How many of them the server has.
    pub fn acked(&self) -> u64 {
        self.acked
    }

    /// Whether the server still holds the session and can be told it's over.
    pub fn wants_bye(&self) -> bool {
        self.is_active()
            && !self.ended
            && !self.refused
            && matches!(self.phase, Phase::Live | Phase::Waiting)
    }

    /// Any bytes came.
    pub fn heard(&mut self, now_ms: i64) {
        self.last_recv_ms = now_ms;
        self.pinged = false;
    }

    /// Counts a message from the server, before anything reads it.
    pub fn count_received(&mut self) -> Result<(), End> {
        if !self.is_active() {
            return Ok(());
        }
        if self.phase != Phase::Live {
            // The server started a new session instead of resuming this one.
            return Err(End(REFUSED));
        }
        self.rx += 1;
        Ok(())
    }

    /// Counts and keeps a message (with its NUL) that is about to be sent.
    pub fn count_sent(&mut self, framed: &[u8]) -> Result<Outgoing, End> {
        if !self.is_active() {
            return Ok(Outgoing::Write);
        }
        let down = self.is_down();
        if self.held_bytes + framed.len() > MAX_HELD_BYTES {
            if down {
                return Err(End(NOT_RESTORED));
            }
            *self = Self::default();
            return Ok(Outgoing::GiveUpResume);
        }
        self.tx += 1;
        self.held_bytes += framed.len();
        self.held.push_back(framed.to_vec());
        Ok(if down {
            Outgoing::Hold
        } else {
            Outgoing::Write
        })
    }

    /// A control message (`~...`, without its NUL).
    pub fn control(&mut self, message: &str, now_ms: i64) -> Control {
        let mut chars = message.chars();
        chars.next();
        let kind = chars.next();
        let rest = chars.as_str();
        if kind == Some('h') {
            return self.hello(rest, now_ms);
        }
        if !self.is_active() {
            return Control::Nothing;
        }
        match kind {
            Some('a') => {
                if let Some(n) = number(rest).filter(|n| (self.acked..=self.tx).contains(n)) {
                    self.trim(n);
                }
                Control::Nothing
            }
            Some('R') if self.phase == Phase::Waiting => {
                match number(rest).filter(|n| (self.acked..=self.tx).contains(n)) {
                    Some(n) => self.resumed(n, now_ms),
                    // It's missing messages this client no longer has.
                    None => Control::End(End(REFUSED)),
                }
            }
            Some('e') => {
                self.ended = true;
                Control::Nothing
            }
            Some('x') => {
                self.refused = true;
                Control::End(End(REFUSED))
            }
            // `~q` answers a ping: that it came is all it says.
            _ => Control::Nothing,
        }
    }

    fn hello(&mut self, rest: &str, now_ms: i64) -> Control {
        let mut fields = rest.split(',');
        let token = fields.next().unwrap_or_default();
        let grace_ms = fields
            .next()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if self.is_active() || token.len() < MIN_TOKEN_LEN || grace_ms <= 0 {
            return Control::Nothing;
        }
        *self = Self {
            token: Some(token.to_owned()),
            grace_ms: grace_ms.min(MAX_GRACE_MS),
            last_recv_ms: now_ms,
            last_tick_ms: now_ms,
            ..Self::default()
        };
        Control::Started
    }

    /// The server has every message up to `n`.
    fn trim(&mut self, n: u64) {
        while self.acked < n {
            if let Some(message) = self.held.pop_front() {
                self.held_bytes -= message.len();
            }
            self.acked += 1;
        }
    }

    fn resumed(&mut self, n: u64, now_ms: i64) -> Control {
        self.trim(n);
        self.phase = Phase::Live;
        self.pinged = false;
        self.told = None;
        self.last_recv_ms = now_ms;
        let mut bytes = format!("~s{n}\0").into_bytes();
        for message in &self.held {
            bytes.extend_from_slice(message);
        }
        Control::Resumed {
            bytes,
            resent: self.held.len(),
        }
    }

    /// What is due at `now_ms`; called once a second while there's a token.
    pub fn tick(&mut self, now_ms: i64) -> Due {
        if !self.is_active() {
            return Due::Send(Vec::new());
        }
        let since_tick = now_ms - self.last_tick_ms;
        if since_tick < 0 {
            // Turu: the game counts from its start; this clock can be set back. What was noted
            // since then is right already, so nothing is moved, only kept from the future.
            self.last_recv_ms = self.last_recv_ms.min(now_ms);
            self.try_start_ms = self.try_start_ms.min(now_ms);
            self.deadline_ms = self.deadline_ms.min(now_ms + self.grace_ms);
        } else if since_tick > LATE_TICK_MS && now_ms - self.last_recv_ms > PING_AFTER_MS {
            self.last_recv_ms = now_ms - PING_AFTER_MS;
            self.pinged = false;
        }
        self.last_tick_ms = now_ms;
        match self.phase {
            Phase::Live => {
                let silent = now_ms - self.last_recv_ms;
                if silent >= SILENT_AFTER_MS {
                    return Due::Drop;
                }
                let mut send = Vec::new();
                if self.told != Some(self.rx) || !self.held.is_empty() {
                    self.told = Some(self.rx);
                    send.push(format!("~a{}", self.rx));
                }
                if silent >= PING_AFTER_MS && !self.pinged {
                    self.pinged = true;
                    send.push("~p".to_owned());
                }
                Due::Send(send)
            }
            Phase::Gap if now_ms >= self.deadline_ms + GAP_SLACK_MS => Due::End(End(NOT_RESTORED)),
            Phase::Gap => Due::Send(Vec::new()),
            Phase::Dialing | Phase::Waiting
                if now_ms - self.try_start_ms >= TRY_MAX_MS || now_ms >= self.deadline_ms =>
            {
                Due::TryFailed
            }
            Phase::Dialing | Phase::Waiting => Due::Send(Vec::new()),
        }
    }

    /// The live connection closed or went silent. On `Ok`, [`Self::dial`] is next.
    pub fn dropped(&mut self, now_ms: i64) -> Result<(), End> {
        if self.ended {
            return Err(End(ENDED));
        }
        self.phase = Phase::Gap;
        self.deadline_ms = now_ms + self.grace_ms;
        self.tries = 0;
        Ok(())
    }

    /// Starts an attempt: how long connecting may take, in milliseconds.
    pub fn dial(&mut self, now_ms: i64) -> Result<u64, End> {
        let left = self.deadline_ms - now_ms;
        if left <= 0 {
            return Err(End(NOT_RESTORED));
        }
        self.generation += 1;
        self.try_start_ms = now_ms;
        self.phase = Phase::Dialing;
        Ok(left.clamp(TRY_MIN_MS, TRY_MAX_MS).unsigned_abs())
    }

    /// Connected again: the message that asks for the session back.
    pub fn connected(&mut self) -> String {
        self.phase = Phase::Waiting;
        format!(
            "~r{},{},{},{}",
            self.token.as_deref().unwrap_or_default(),
            self.rx,
            self.tx,
            self.generation
        )
    }

    /// The attempt failed: how long to wait before the next one, in milliseconds.
    pub fn try_failed(&mut self, now_ms: i64) -> Result<u64, End> {
        let delay = TRY_DELAYS_MS[self.tries.min(TRY_DELAYS_MS.len() - 1)];
        self.tries += 1;
        let wait = (self.try_start_ms + delay - now_ms).clamp(0, delay);
        if now_ms + wait >= self.deadline_ms {
            return Err(End(NOT_RESTORED));
        }
        self.phase = Phase::Gap;
        Ok(wait.unsigned_abs())
    }
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    at_ms: i64,
    /// Which message it was; `None` until it's written.
    number: Option<u64>,
    /// A script's own packet, which the game wouldn't know of.
    raw: bool,
}

#[derive(Debug, Default)]
struct Link {
    /// The server gave a token.
    active: bool,
    down: bool,
    resumed_at_ms: Option<i64>,
    acked: u64,
    pending: HashMap<String, Pending>,
}

impl Link {
    /// Whether the server has the request (always, on a session that can't be resumed).
    fn taken(&self, pending: &Pending) -> bool {
        !self.active || pending.number.is_some_and(|n| n <= self.acked)
    }

    fn settling(&self, now_ms: i64) -> bool {
        self.resumed_at_ms
            .is_some_and(|at| now_ms.saturating_sub(at) <= SETTLE_MS)
    }

    /// `World.pendKeep`: an answer that comes now may be to an earlier request.
    fn keeps(&self, pending: &Pending, now_ms: i64) -> bool {
        (self.down || self.settling(now_ms)) && !self.taken(pending)
    }

    /// `World.pendBusy`, without its message.
    fn is_busy(&self, pending: &Pending, now_ms: i64) -> bool {
        let asked_since = self.resumed_at_ms.is_none_or(|at| pending.at_ms > at);
        let settled = asked_since || !self.settling(now_ms);
        let over = self.taken(pending) || now_ms.saturating_sub(pending.at_ms) > PEND_MAX_MS;
        self.down || !settled || !over
    }
}

/// The request an outgoing packet makes that mustn't be made twice (`World.pend`'s keys).
fn pending_key(packet: &str) -> Option<String> {
    match wire::outbound_cmd(packet)? {
        "buyItem" => Some("buyItem".to_owned()),
        // `%xt%zm%getMapItem%<room>%<id>%`
        "getMapItem" => Some(format!("getMapItem:{}", packet.split('%').nth(5)?)),
        // `%xt%zm%sellItem%<room>%<item>%<quantity>%<char item>%`
        "sellItem" => Some(format!("sellItem:{}", packet.split('%').nth(7)?)),
        _ => None,
    }
}

/// What the client's model knows of a session's connection: whether it's down, and the requests
/// that would be made twice if a script repeated them because their answer is late (`World.pend`).
#[derive(Debug, Default)]
pub struct LinkState(Mutex<Link>);

impl LinkState {
    /// The link as of `now_ms`. When the clock was set back, what was noted before starts again
    /// from here: a wait neither lasts until the clock catches up nor ends early, which could
    /// make a purchase twice.
    fn at(&self, now_ms: i64) -> MutexGuard<'_, Link> {
        let mut link = self.0.lock();
        link.resumed_at_ms = link.resumed_at_ms.map(|at| at.min(now_ms));
        for pending in link.pending.values_mut() {
            pending.at_ms = pending.at_ms.min(now_ms);
        }
        link
    }

    /// Whether the connection is down and being resumed.
    pub fn is_down(&self) -> bool {
        self.0.lock().down
    }

    /// Whether the connection is down, or was until moments ago.
    pub fn is_unsettled(&self, now_ms: i64) -> bool {
        let link = self.at(now_ms);
        link.down || link.settling(now_ms)
    }

    /// Notes a request the game's own function makes. False when the last one like it may still be
    /// on its way, so this one must not be sent (`World.pendBusy`).
    pub fn request(&self, packet: &str, now_ms: i64) -> bool {
        self.note(packet, false, now_ms)
    }

    /// The same for a packet a script sends itself. In the game nothing holds those back.
    ///
    /// Turu: scripts sell this way, and try again when no answer comes, so one that a lost
    /// connection holds up isn't sent a second time.
    pub fn request_raw(&self, packet: &str, now_ms: i64) -> bool {
        self.note(packet, true, now_ms)
    }

    fn note(&self, packet: &str, raw: bool, now_ms: i64) -> bool {
        let Some(key) = pending_key(packet) else {
            return true;
        };
        let mut link = self.at(now_ms);
        if let Some(pending) = link.pending.get(&key)
            && link.is_busy(pending, now_ms)
        {
            let held_up = link.down || link.resumed_at_ms.is_some_and(|at| pending.at_ms <= at);
            if held_up || !(raw || pending.raw) {
                tracing::debug!("protocol: {key} not repeated: the last one is still being sent");
                return false;
            }
            if !pending.raw {
                // The game still waits for its own request.
                return true;
            }
        }
        link.pending.insert(
            key,
            Pending {
                at_ms: now_ms,
                number: None,
                raw,
            },
        );
        true
    }

    /// `World.pendDone`: the server answered a `name` request.
    pub fn answered(&self, name: &str, now_ms: i64) {
        self.forget(now_ms, |key| {
            key.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
        });
    }

    /// `World.pendClearAll`: a warning answers whatever was asked.
    pub fn answered_all(&self, now_ms: i64) {
        self.forget(now_ms, |_| true);
    }

    fn forget(&self, now_ms: i64, matches: impl Fn(&str) -> bool) {
        let mut link = self.at(now_ms);
        let mut pending = std::mem::take(&mut link.pending);
        pending.retain(|key, p| !matches(key) || link.keeps(p, now_ms));
        link.pending = pending;
    }

    /// `packet` was written, or kept to be: message `number`.
    pub(crate) fn sent(&self, packet: &str, number: u64) {
        if let Some(key) = pending_key(packet)
            && let Some(pending) = self.0.lock().pending.get_mut(&key)
        {
            // The last of them, when a script sent it more than once.
            pending.number = Some(number);
        }
    }

    /// Follows the transport after each step.
    pub(crate) fn sync(&self, resume: &Resume, now_ms: i64) {
        let mut link = self.at(now_ms);
        link.active = resume.is_active();
        link.acked = resume.acked();
        let down = resume.is_down();
        if link.down && !down && link.active {
            link.resumed_at_ms = Some(now_ms);
        }
        link.down = down;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = "~h0123456789abcdef,60000";

    fn live() -> Resume {
        let mut resume = Resume::default();
        assert_eq!(resume.control(HELLO, 1_000), Control::Started);
        resume
    }

    fn sends(resume: &mut Resume, now_ms: i64) -> Vec<String> {
        match resume.tick(now_ms) {
            Due::Send(messages) => messages,
            other => panic!("expected messages at {now_ms}, got {other:?}"),
        }
    }

    #[test]
    fn nothing_is_counted_without_a_good_token() {
        let mut resume = Resume::default();
        for bad in [
            "~h",
            "~hshort,60000",
            "~h0123456789abcdef",
            "~h0123456789abcdef,0",
        ] {
            assert_eq!(resume.control(bad, 0), Control::Nothing, "{bad}");
        }
        assert!(!resume.is_active());
        assert_eq!(resume.count_sent(b"x\0"), Ok(Outgoing::Write));
        assert_eq!(resume.count_received(), Ok(()));
        assert_eq!((resume.sent(), resume.rx), (0, 0));
        assert_eq!(resume.control("~x", 0), Control::Nothing);
        assert!(!resume.wants_bye());
    }

    #[test]
    fn a_second_hello_changes_nothing() {
        let mut resume = live();
        resume.count_received().unwrap();
        assert_eq!(
            resume.control("~hfedcba9876543210,5000", 2_000),
            Control::Nothing
        );
        assert_eq!((resume.rx, resume.grace_ms), (1, 60_000));
    }

    #[test]
    fn acknowledged_messages_are_forgotten_and_wrong_counts_ignored() {
        let mut resume = live();
        for m in [b"a\0", b"b\0", b"c\0"] {
            assert_eq!(resume.count_sent(m), Ok(Outgoing::Write));
        }
        resume.control("~a4", 0);
        resume.control("~a-1", 0);
        resume.control("~afoo", 0);
        assert_eq!((resume.acked(), resume.held.len()), (0, 3));
        resume.control("~a2", 0);
        assert_eq!((resume.acked(), resume.held.len()), (2, 1));
        resume.control("~a1", 0);
        assert_eq!((resume.acked(), resume.held_bytes), (2, 2));
    }

    #[test]
    fn it_acknowledges_pings_and_drops_a_silent_connection() {
        let mut resume = live();
        assert!(sends(&mut resume, 2_000).is_empty());
        resume.count_received().unwrap();
        resume.heard(2_000);
        assert_eq!(sends(&mut resume, 3_000), ["~a1"]);
        assert!(sends(&mut resume, 4_000).is_empty());
        resume.count_sent(b"a\0").unwrap();
        // Until the server has it, the count goes with every tick.
        assert_eq!(sends(&mut resume, 5_000), ["~a1"]);
        assert_eq!(sends(&mut resume, 6_000), ["~a1", "~p"]);
        assert_eq!(sends(&mut resume, 7_000), ["~a1"]);
        resume.heard(7_500);
        assert_eq!(sends(&mut resume, 9_000), ["~a1"]);
        assert_eq!(sends(&mut resume, 11_500), ["~a1", "~p"]);
        assert_eq!(sends(&mut resume, 13_500), ["~a1"]);
        assert_eq!(resume.tick(15_500), Due::Drop);
    }

    #[test]
    fn a_process_that_slept_pings_before_it_gives_the_connection_up() {
        let mut resume = live();
        assert_eq!(sends(&mut resume, 600_000), ["~p"]);
        assert!(sends(&mut resume, 602_000).is_empty());
        assert_eq!(resume.tick(604_000), Due::Drop);
    }

    #[test]
    fn a_clock_set_back_doesnt_stop_the_checks() {
        let mut resume = live();
        resume.heard(100_000);
        resume.last_tick_ms = 100_000;
        assert!(sends(&mut resume, 40_000).is_empty());
        assert!(sends(&mut resume, 42_000).is_empty());
        assert_eq!(sends(&mut resume, 44_000), ["~p"]);
    }

    #[test]
    fn what_came_after_the_clock_was_set_back_still_counts() {
        let mut resume = live();
        assert!(sends(&mut resume, 100_000).contains(&"~p".to_owned()));
        // The clock goes back a minute, then a message comes, then the tick.
        resume.heard(40_500);
        assert!(sends(&mut resume, 41_000).is_empty());

        let mut resume = live();
        sends(&mut resume, 100_000);
        resume.dropped(40_100).unwrap();
        resume.dial(40_100).unwrap();
        assert!(sends(&mut resume, 41_000).is_empty());
        assert_eq!(resume.deadline_ms, 100_100);

        // Between a step and the tick, a wait is no longer than its delay.
        let mut resume = live();
        resume.dropped(3_600_000).unwrap();
        resume.dial(3_600_000).unwrap();
        assert_eq!(resume.try_failed(1_000), Ok(250));
    }

    #[test]
    fn a_resume_sends_again_only_what_the_server_lacks() {
        let mut resume = live();
        resume.count_received().unwrap();
        for m in [b"a\0", b"b\0", b"c\0"] {
            resume.count_sent(m).unwrap();
        }
        resume.control("~a1", 0);
        resume.dropped(5_000).unwrap();
        assert!(resume.is_down());
        assert_eq!(resume.dial(5_000), Ok(5_000));
        assert_eq!(resume.count_sent(b"d\0"), Ok(Outgoing::Hold));
        // Not asked yet: an acceptance now means nothing.
        assert_eq!(resume.control("~R1", 5_050), Control::Nothing);
        assert_eq!(resume.connected(), "~r0123456789abcdef,1,4,1");
        assert_eq!(
            resume.control("~R2", 5_100),
            Control::Resumed {
                bytes: b"~s2\0c\0d\0".to_vec(),
                resent: 2
            }
        );
        assert!(!resume.is_down());
        assert_eq!(sends(&mut resume, 6_000), ["~a1"]);
    }

    #[test]
    fn a_count_that_cant_be_right_refuses_the_session() {
        for count in ["~R0", "~R4", "~R", "~Rx"] {
            let mut resume = live();
            for m in [b"a\0", b"b\0", b"c\0"] {
                resume.count_sent(m).unwrap();
            }
            resume.control("~a1", 0);
            resume.dropped(5_000).unwrap();
            resume.dial(5_000).unwrap();
            resume.connected();
            assert_eq!(
                resume.control(count, 5_100),
                Control::End(End(REFUSED)),
                "{count}"
            );
            assert!(resume.wants_bye(), "{count}");
        }
    }

    #[test]
    fn attempts_wait_longer_each_time_and_stop_at_the_deadline() {
        let mut resume = Resume::default();
        resume.control("~h0123456789abcdef,11000", 0);
        resume.dropped(0).unwrap();
        let mut now = 0;
        let mut waits = Vec::new();
        let end = loop {
            match resume.dial(now) {
                Ok(timeout) => assert!((250..=5_000).contains(&timeout)),
                Err(end) => break end,
            }
            now += 100;
            match resume.try_failed(now) {
                Ok(wait) => {
                    waits.push(wait);
                    now += wait.cast_signed();
                }
                Err(end) => break end,
            }
        };
        assert_eq!(waits, [150, 400, 900, 1_900, 3_900]);
        assert_eq!((end, resume.generation), (End(NOT_RESTORED), 6));
        assert!(!resume.wants_bye());
    }

    #[test]
    fn an_attempt_that_hangs_is_dropped() {
        let mut resume = live();
        resume.dropped(1_000).unwrap();
        resume.dial(1_000).unwrap();
        resume.connected();
        assert!(sends(&mut resume, 5_000).is_empty());
        assert_eq!(resume.tick(6_000), Due::TryFailed);
        assert_eq!(resume.try_failed(6_000), Ok(0));
        assert_eq!(resume.tick(61_900), Due::Send(Vec::new()));
        assert_eq!(resume.tick(62_000), Due::End(End(NOT_RESTORED)));
    }

    #[test]
    fn a_session_the_server_ended_isnt_resumed() {
        let mut resume = live();
        resume.control("~e", 0);
        assert!(!resume.wants_bye());
        assert_eq!(resume.dropped(1_000), Err(End(ENDED)));
    }

    #[test]
    fn a_message_while_down_or_a_refusal_ends_it() {
        let mut resume = live();
        resume.dropped(1_000).unwrap();
        resume.dial(1_000).unwrap();
        resume.connected();
        assert_eq!(resume.count_received(), Err(End(REFUSED)));
        assert!(resume.wants_bye());
        assert_eq!(resume.control("~x", 1_000), Control::End(End(REFUSED)));
        assert!(!resume.wants_bye());
    }

    #[test]
    fn too_much_unconfirmed_gives_the_resume_up() {
        let big = vec![b'x'; MAX_HELD_BYTES];
        let mut resume = live();
        assert_eq!(resume.count_sent(&big), Ok(Outgoing::Write));
        assert_eq!(resume.count_sent(b"a\0"), Ok(Outgoing::GiveUpResume));
        assert!(!resume.is_active());

        let mut resume = live();
        resume.dropped(1_000).unwrap();
        assert_eq!(resume.count_sent(&big), Ok(Outgoing::Hold));
        assert_eq!(resume.count_sent(b"a\0"), Err(End(NOT_RESTORED)));
    }

    const BUY: &str = "%xt%zm%buyItem%1%300%12%900%";
    const SELL: &str = "%xt%zm%sellItem%1%300%5%9001%";

    /// A link with a token that confirmed `acked` of its messages.
    fn link_at(resume: &Resume, now_ms: i64) -> LinkState {
        let link = LinkState::default();
        link.sync(resume, now_ms);
        link
    }

    #[test]
    fn a_purchase_waits_until_the_server_has_the_last() {
        let mut resume = live();
        let link = link_at(&resume, 1_000);
        assert!(link.request(BUY, 1_000));
        assert!(!link.request(BUY, 1_100), "not written yet");
        resume.count_sent(BUY.as_bytes()).unwrap();
        link.sent(BUY, resume.sent());
        assert!(!link.request(BUY, 1_200), "not confirmed yet");
        resume.control("~a1", 1_300);
        link.sync(&resume, 1_300);
        assert!(link.request(BUY, 1_300));
        // Answered before its confirmation came: over too.
        link.answered("buyItem", 1_400);
        assert!(link.request(BUY, 1_400));
        // Lost for good: not blocked for ever.
        assert!(!link.request(BUY, 16_400));
        assert!(link.request(BUY, 16_401));
    }

    /// Resumes a dropped session that sent a purchase the server doesn't confirm.
    fn resumed_with_a_purchase(dropped_ms: i64, resumed_ms: i64) -> (Resume, LinkState) {
        let mut resume = live();
        let link = link_at(&resume, dropped_ms);
        resume.dropped(dropped_ms).unwrap();
        link.sync(&resume, dropped_ms);
        assert!(link.request(BUY, dropped_ms));
        resume.count_sent(BUY.as_bytes()).unwrap();
        link.sent(BUY, resume.sent());
        resume.dial(resumed_ms).unwrap();
        resume.connected();
        resume.control("~R0", resumed_ms);
        link.sync(&resume, resumed_ms);
        assert!(!link.is_down());
        (resume, link)
    }

    #[test]
    fn a_clock_set_back_doesnt_make_a_purchase_twice_or_hold_it_up() {
        let hour = 3_600_000;
        // Set back while the connection was down, then only after it came back.
        for resumed_ms in [hour - 30_000, hour + 500] {
            let (mut resume, link) = resumed_with_a_purchase(hour, resumed_ms);
            let now = hour - 30_000 + 100;
            assert!(!link.request(BUY, now), "{resumed_ms}");
            assert!(!link.request_raw(BUY, now), "{resumed_ms}");
            // Confirmed: over once an answer can't be late any more, not an hour later.
            resume.control("~a1", now);
            link.sync(&resume, now);
            assert!(!link.request(BUY, now + 2_900), "{resumed_ms}");
            assert!(link.request(BUY, now + 3_001), "{resumed_ms}");
            assert!(!link.is_unsettled(now + 3_001), "{resumed_ms}");
        }
        // Never confirmed or answered: over in 15 s.
        let (_, link) = resumed_with_a_purchase(hour, hour + 500);
        assert!(!link.request(BUY, 1_000));
        assert!(!link.request(BUY, 16_000));
        assert!(link.request(BUY, 16_001));
    }

    #[test]
    fn a_scripts_own_packet_doesnt_hold_the_games_back() {
        let resume = live();
        let link = link_at(&resume, 1_000);
        assert!(link.request_raw(BUY, 1_000));
        assert!(link.request(BUY, 1_100));
        // Nor does it end the wait of the game's own.
        assert!(link.request_raw(BUY, 1_200));
        assert!(!link.request(BUY, 1_300));
    }

    #[test]
    fn nothing_waits_on_a_session_without_a_token() {
        let link = LinkState::default();
        for _ in 0..3 {
            assert!(link.request(BUY, 1_000));
            assert!(link.request_raw(SELL, 1_000));
            assert!(link.request("%xt%zm%getMapItem%1%77%", 1_000));
        }
    }

    #[test]
    fn a_sale_held_up_by_a_lost_connection_isnt_repeated() {
        let mut resume = live();
        let link = link_at(&resume, 1_000);
        // Connected, a script's own packets go out as they come.
        assert!(link.request_raw(SELL, 1_000));
        assert!(link.request_raw(SELL, 1_100));
        resume.count_sent(SELL.as_bytes()).unwrap();
        link.sent(SELL, resume.sent());

        resume.dropped(2_000).unwrap();
        link.sync(&resume, 2_000);
        assert!(link.is_down());
        assert!(!link.request_raw(SELL, 3_000));
        assert!(!link.request_raw(SELL, 60_000), "however long it takes");
        // Another item is another sale.
        assert!(link.request_raw("%xt%zm%sellItem%1%300%5%9002%", 3_000));

        resume.dial(3_000).unwrap();
        resume.connected();
        resume.control("~R1", 61_000);
        link.sync(&resume, 61_000);
        assert!(!link.is_down() && link.is_unsettled(61_000));
        assert!(!link.request_raw(SELL, 62_000), "its answer may still come");
        link.answered("sellItem", 62_500);
        assert!(link.request_raw(SELL, 62_600));
        assert!(!link.is_unsettled(65_000));
    }
}
