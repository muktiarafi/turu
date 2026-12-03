//! The guild this character belongs to and its members, as the server says them (each member's
//! name, rank and server, offline members included). Read from the server's socket only
//! ([`crate::Bot::on_socket`]), as chat is, never from the host SWF's `pext`, which a script's
//! client packet could fake. The control API serves it (`GET /guild`, a `guild` frame on
//! `/events`) and scripts read it (`bot.guild`), so a reader can tell guild members from strangers.
//!
//! Two packets bring it. At login the server sends this character's own `initUserData` (the
//! client's `world.myAvatar.objData`), whose `guild` holds the whole roster; after that it sends
//! an `updateGuild` only when the roster changes (a member logging in or out, a join, a kick).
//! So the login's own record is what fills the roster first: without it a quiet guild leaves it
//! empty for as long as nobody logs in or out. The server sends an `initUserData` for every
//! player in the room too, with only their guild's name: the character's own is told apart by its
//! `uid`, the user id its `loginResponse` gave, and only on that login's socket. Before any login
//! is seen (Turu attached to a game already logged in) the own record isn't known: only an
//! `updateGuild` fills the roster then. The own record only seeds the roster: once one came (or an
//! `updateGuild`), a later own record never replaces it, so it can't undo a newer change. A
//! `guild` in the own record without members (no `ul`, or none that can be players) is left for
//! an `updateGuild`, never read as an empty guild.
//!
//! The roster is per session, and a session is a socket: a successful `loginResponse` starts one
//! on the socket it came on, and only that socket's packets are taken from then on (an old
//! socket's late packet never fills the new session's roster). A failed login, a logout, a lost
//! connection, an in-game exit (Logout, Change Server: `eLO`, `eSL`) and the client going back to
//! the login screen end it: the roster is cleared and nothing is taken until the next login. So a
//! relogin on a character without a guild never keeps the last session's roster. Another socket's
//! close doesn't end the session.
//!
//! The session's own socket closing with no such word clears the roster too, but the game's
//! client may carry the session on over a new socket of its own, with no new `loginResponse`
//! (seen live: the old socket closed, and the next one went on with the same session's packets,
//! no login nor map join between). So then the first `updateGuild` on a new socket resumes the
//! session there; neither the closed socket nor one an earlier session still holds open ever
//! does. Meanwhile the first packets on each new socket are named in the log (never their text;
//! the first 24 on up to 4 sockets, for a minute), to tell how the client carries the session on.
//!
//! Before any login is seen any socket's `updateGuild` is taken. Each packet taken replaces the
//! roster whole. Until one arrives `received` is false: a reader can tell "not received yet" from
//! "in no guild" (`received` and no `guild`).
//!
//! The packets, as the server sends them (JSON, `b.o`): `{"cmd": "updateGuild", "guild": {"Name":
//! ..., "ul": [{"userName": ..., "Rank": 1, "Server": "Offline"}, ...]}}`, and `{"cmd":
//! "initUserData", "uid": ..., "data": {"guild": {...}, ...}}` (or `initUserDatas`, `a` a list of
//! `{uid, data}`), its `guild` shaped as `updateGuild`'s. Ranks as the game counts them: 3
//! leader, 2 officer, 1 member (others kept as sent). A `guild` that is missing, `null` or has no
//! name means no guild.

use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The most members kept; a longer list is cut.
pub const MOST_MEMBERS: usize = 500;

/// One member, as the server's roster names them (`updateGuild`, or the login's own record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub rank: i64,
    /// The server they're on, `Offline` when logged out, as the server says it.
    pub server: Option<String>,
}

/// A guild and its members.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Info {
    pub name: String,
    pub members: Vec<Member>,
}

/// The roster as it stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Roster {
    /// The roster came this session (the login's own `initUserData`, or an `updateGuild`).
    pub received: bool,
    /// The guild, `None` when there's none (or nothing was received).
    pub guild: Option<Info>,
}

impl Roster {
    /// As the control API answers it; `available` says whether the host reports the game's
    /// packets at all.
    pub fn into_api(self, available: bool) -> turu_api_types::GuildRoster {
        let (guild, members) = match self.guild {
            Some(info) => (Some(info.name), info.members),
            None => (None, Vec::new()),
        };
        turu_api_types::GuildRoster {
            available,
            received: self.received,
            guild,
            members: members
                .into_iter()
                .map(|m| turu_api_types::GuildMember {
                    name: m.name,
                    rank: m.rank,
                    server: m.server,
                })
                .collect(),
        }
    }

    /// The member named `name` (trimmed, case ignored).
    pub fn member(&self, name: &str) -> Option<&Member> {
        let name = name.trim();
        self.guild
            .as_ref()?
            .members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }
}

/// Which socket's packets are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Session {
    /// No login seen yet: any socket's `updateGuild` (no own record: whose is unknown).
    #[default]
    Unknown,
    /// Logged in on this socket: only its.
    Live(u64),
    /// The session ended: none, until the next login.
    Ended,
    /// The session's socket (this) closed with no word of the session's end: the first
    /// `updateGuild` on a new socket (never one an earlier session had) resumes it there (the
    /// client reconnected on its own).
    Dropped(u64),
}

#[derive(Default)]
struct State {
    roster: Roster,
    /// Counts the roster's changes, so `/events` sends one frame for each.
    revision: u64,
    session: Session,
    /// Packets named in the log per socket since the session's socket closed (`resuming`): how
    /// the client carries it on is told by the first 24 on up to 4 new sockets, for a minute.
    named: HashMap<u64, u8>,
    /// When the session's socket closed: packets are named for [`NAMED_FOR`] after it only.
    dropped_at: Option<Instant>,
    /// Sockets still open that an earlier session had (a login moved to another): never resumed.
    earlier: HashSet<u64>,
    /// The live session's user id (its `loginResponse`'s): whose `initUserData` is this
    /// character's own. `None` with no live session.
    me: Option<i64>,
}

impl State {
    fn replace(&mut self, roster: Roster) {
        if self.roster != roster {
            self.roster = roster;
            self.revision += 1;
        }
    }
}

/// After the session's socket closed, the packets named on each new socket, and on how many.
const NAMED_PER_SOCKET: u8 = 24;
const NAMED_SOCKETS: usize = 4;
const NAMED_FOR: Duration = Duration::from_secs(60);

/// The roster, behind a short lock: set on the player's thread while it's locked.
#[derive(Default)]
pub struct Guild {
    state: Mutex<State>,
    /// The session is `Dropped` and packets are still to be named: read without the lock on
    /// every message.
    dropped: AtomicBool,
}

impl Guild {
    /// An `updateGuild` arrived on `socket`: `info` (`None`: no guild) replaces the roster, if
    /// it's the session's socket (or no login was seen yet), or, after the session's socket
    /// closed, a new socket's: the session resumes there. Whether it was taken.
    pub fn set(&self, socket: u64, info: Option<Info>) -> bool {
        let mut state = self.state.lock();
        let taken = match state.session {
            Session::Unknown => true,
            Session::Live(live) => live == socket,
            Session::Ended => false,
            Session::Dropped(closed) => closed != socket && !state.earlier.contains(&socket),
        };
        tracing::info!(target: "turu_guild", "updateGuild on socket {socket}: {} ({:?})",
            if taken { "taken" } else { "dropped" }, state.session);
        if taken && matches!(state.session, Session::Dropped(_)) {
            // The client carried the session on over this socket: its user id isn't told again,
            // but the roster needs no seed now.
            state.session = Session::Live(socket);
            self.dropped.store(false, Ordering::Relaxed);
        }
        if taken {
            state.replace(Roster {
                received: true,
                guild: info,
            });
        }
        taken
    }

    /// The user id whose `initUserData` on `socket` would seed the roster: the live session's,
    /// while nothing filled it yet. `None` otherwise, so a message needn't be parsed at all.
    pub fn awaiting_own(&self, socket: u64) -> Option<i64> {
        let state = self.state.lock();
        (state.session == Session::Live(socket) && !state.roster.received)
            .then_some(state.me)
            .flatten()
    }

    /// An `initUserData` for user `uid` arrived on `socket`, its `guild` read as `info` (`None`:
    /// no guild). Taken only when it's this character's own (the live session's socket and its
    /// user id) and nothing filled the roster yet this session. Whether it was taken.
    pub fn set_own(&self, socket: u64, uid: i64, info: Option<Info>) -> bool {
        let mut state = self.state.lock();
        let taken = state.session == Session::Live(socket)
            && state.me == Some(uid)
            && !state.roster.received;
        if taken || state.me == Some(uid) {
            tracing::info!(target: "turu_guild", "own initUserData {uid} on socket {socket}: {} ({:?})",
                if taken { "taken" } else { "dropped" }, state.session);
        }
        if taken {
            state.replace(Roster {
                received: true,
                guild: info,
            });
        }
        taken
    }

    /// The session ended: nothing is known, and nothing is taken, until the next login.
    pub fn end_session(&self) {
        let mut state = self.state.lock();
        tracing::info!(target: "turu_guild", "session ended ({:?})", state.session);
        if let Session::Live(open) = state.session {
            // Its socket may stay open past the next login: never resumed by it.
            state.earlier.insert(open);
        }
        state.session = Session::Ended;
        self.dropped.store(false, Ordering::Relaxed);
        state.me = None;
        state.replace(Roster::default());
    }

    /// The client noticed it left the world (the background tick, which can notice late). With
    /// no login seen, that's all there is to go by: the roster is cleared. A live session is left
    /// to its own ends (the logout, the lost connection, an in-game exit, the next login; its
    /// socket's close only drops it): the tick may come after the next login already started a
    /// new one, which this mustn't end.
    pub fn left_game(&self) {
        let mut state = self.state.lock();
        if state.session == Session::Unknown {
            state.replace(Roster::default());
        }
    }

    /// Another game (or none) is attached: nothing is known about its session.
    pub fn reset(&self) {
        let mut state = self.state.lock();
        tracing::info!(target: "turu_guild", "session reset ({:?})", state.session);
        state.session = Session::Unknown;
        state.earlier.clear();
        self.dropped.store(false, Ordering::Relaxed);
        state.me = None;
        state.replace(Roster::default());
    }

    /// A `loginResponse` came on `socket`: a new session there when it succeeded, else none,
    /// with the user id it gave (`me`: whose `initUserData` is the character's own). Either way
    /// the last one's roster is gone.
    pub fn login(&self, socket: u64, succeeded: bool, me: Option<i64>) {
        let mut state = self.state.lock();
        tracing::info!(target: "turu_guild", "login on socket {socket} (succeeded: {succeeded}, user id: {me:?}; was {:?})", state.session);
        if let Session::Live(old) = state.session
            && old != socket
        {
            // Still open (its close would have dropped the session): an earlier session's.
            state.earlier.insert(old);
        }
        state.earlier.remove(&socket);
        self.dropped.store(false, Ordering::Relaxed);
        (state.session, state.me) = if succeeded {
            (Session::Live(socket), me)
        } else {
            (Session::Ended, None)
        };
        state.replace(Roster::default());
    }

    /// `socket` closed: the session's own socket clears the roster, and the next `updateGuild` on
    /// another socket resumes the session (the client may reconnect with no new login); another
    /// socket's close changes nothing.
    pub fn socket_closed(&self, socket: u64) {
        let mut state = self.state.lock();
        tracing::info!(target: "turu_guild", "socket {socket} closed ({:?})", state.session);
        // A closed socket sends nothing more: no earlier session's left to guard against.
        state.earlier.remove(&socket);
        if state.session == Session::Live(socket) {
            state.session = Session::Dropped(socket);
            state.named.clear();
            state.dropped_at = Some(Instant::now());
            state.me = None;
            state.replace(Roster::default());
            self.dropped.store(true, Ordering::Relaxed);
        }
    }

    /// Whether a packet on `socket` is to be named in the log: one of the first 24 on each new
    /// socket (up to 4, for a minute) after the session's closed, to tell how the client carries
    /// the session on. No lock unless the session's `Dropped`.
    pub fn resuming(&self, socket: u64) -> bool {
        if !self.dropped.load(Ordering::Relaxed) {
            return false;
        }
        let mut state = self.state.lock();
        let Session::Dropped(closed) = state.session else {
            return false;
        };
        if state.dropped_at.is_none_or(|at| at.elapsed() > NAMED_FOR) {
            // Long enough: no lock per message any more (a resume reads the session, not this).
            self.dropped.store(false, Ordering::Relaxed);
            return false;
        }
        if closed == socket || state.earlier.contains(&socket) {
            return false;
        }
        if !state.named.contains_key(&socket) && state.named.len() >= NAMED_SOCKETS {
            return false;
        }
        let count = state.named.entry(socket).or_default();
        let name = *count < NAMED_PER_SOCKET;
        if name {
            *count += 1;
        }
        if state.named.len() >= NAMED_SOCKETS
            && state.named.values().all(|&n| n >= NAMED_PER_SOCKET)
        {
            // All named: no lock per message any more (a resume reads the session, not this).
            self.dropped.store(false, Ordering::Relaxed);
        }
        name
    }

    /// How many sockets an earlier session still holds open (tests).
    #[cfg(test)]
    fn earlier_open(&self) -> usize {
        self.state.lock().earlier.len()
    }

    pub fn roster(&self) -> Roster {
        self.state.lock().roster.clone()
    }

    /// The roster and its revision, read together.
    pub fn read(&self) -> (u64, Roster) {
        let state = self.state.lock();
        (state.revision, state.roster.clone())
    }
}

/// A message from the server's socket as the guild it describes, if it's an `updateGuild`:
/// `Some(None)` when it says there's no guild.
pub fn from_message(message: &str) -> Option<Option<Info>> {
    // Called for every message on the locked player thread: parse only what can be one.
    if !message.starts_with('{') || !message.contains("\"updateGuild\"") {
        return None;
    }
    let value: Value = serde_json::from_str(message).ok()?;
    if value.get("t").and_then(Value::as_str) != Some("xt") {
        return None;
    }
    let o = value.get("b")?.get("o")?;
    if o.get("cmd").and_then(Value::as_str) != Some("updateGuild") {
        return None;
    }
    Some(guild(o.get("guild")))
}

/// A message from the server's socket as the users' records it carries, if it's an
/// `initUserData` (one) or `initUserDatas` (each of `a`): the record of user `me`, with its guild
/// (`None` when the record says no guild). A record whose `guild` has a name but no members (no
/// `ul`, as another player's, or none that can be players) isn't a roster: `None` for the whole.
pub fn own_user_data(message: &str, me: i64) -> Option<Option<Info>> {
    // Called on the locked player thread, only while the own record is awaited: parse only what
    // can be one.
    if !may_be_user_data(message) {
        return None;
    }
    let value = serde_json::from_str::<Value>(message).ok()?;
    if value.get("t").and_then(Value::as_str) != Some("xt") {
        return None;
    }
    let o = value.get("b")?.get("o")?;
    let mut records: Box<dyn Iterator<Item = &Value>> =
        match o.get("cmd").and_then(Value::as_str)? {
            "initUserData" => Box::new(std::iter::once(o)),
            "initUserDatas" => Box::new(o.get("a")?.as_array()?.iter()),
            _ => return None,
        };
    let record = records.find(|record| {
        let uid = match record.get("uid") {
            Some(Value::Number(n)) => n.as_i64(),
            Some(Value::String(s)) => s.trim().parse().ok(),
            _ => None,
        };
        uid == Some(me)
    })?;
    let data = record.get("data")?.as_object()?;
    let info = guild(data.get("guild"));
    if info.as_ref().is_some_and(|i| i.members.is_empty()) {
        return None;
    }
    Some(info)
}

/// Whether `message` can be an `initUserData` or `initUserDatas` (a text check, no parse).
pub fn may_be_user_data(message: &str) -> bool {
    message.starts_with('{') && message.contains("\"initUserData")
}

/// A message's name for the log, never its text (a sent login carries the password): a string
/// message's first two fields after `xt` (`zm moveToCell`, `loginResponse -1`), a JSON one's `cmd`
/// (or its `t`), an XML one's `action` (from its `<body>` tag only).
pub fn packet_name(message: &str) -> String {
    let short = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect::<String>()
    };
    if let Some(rest) = message.strip_prefix("%xt%") {
        return rest
            .split('%')
            .take(2)
            .map(short)
            .collect::<Vec<_>>()
            .join(" ");
    }
    if message.starts_with('{') {
        return match serde_json::from_str::<Value>(message) {
            Ok(v) => {
                let cmd = v.pointer("/b/o/cmd").or_else(|| v.get("t"));
                format!(
                    "json {}",
                    cmd.and_then(Value::as_str).map(short).unwrap_or_default()
                )
            }
            Err(_) => "json (unreadable)".into(),
        };
    }
    if message.starts_with('<') {
        // Only the `<body ...>` tag: what follows it (a login's name and password) never.
        let body = message
            .find("<body ")
            .map(|at| &message[at..])
            .and_then(|tag| tag.split_once('>').map(|(tag, _)| tag))
            .unwrap_or_default();
        let action = ["action='", "action=\""].iter().find_map(|open| {
            let at = body.find(open)?;
            let rest = &body[at + open.len()..];
            let quote = open.chars().last()?;
            rest.split_once(quote).map(|(action, _)| action)
        });
        return format!("xml {}", action.map(short).unwrap_or_default());
    }
    format!("other ({} bytes)", message.len())
}

/// The user id a successful `loginResponse` gives (`%xt%loginResponse%-1%true%<id>%<name>%...`,
/// `rest` what follows `loginResponse%`).
pub fn login_user_id(rest: &str) -> Option<i64> {
    rest.split('%').nth(2)?.trim().parse().ok()
}

fn guild(value: Option<&Value>) -> Option<Info> {
    let value = value?;
    let name = value.get("Name").and_then(Value::as_str)?.trim();
    if name.is_empty() || name.chars().any(crate::chat::is_hidden) {
        return None;
    }
    let members = value
        .get("ul")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(member).take(MOST_MEMBERS).collect())
        .unwrap_or_default();
    Some(Info {
        name: name.to_owned(),
        members,
    })
}

fn member(value: &Value) -> Option<Member> {
    let name = value.get("userName").and_then(Value::as_str)?.trim();
    if !crate::chat::is_name(name) || !crate::api::is_packet_safe(name) {
        return None;
    }
    let rank = match value.get("Rank")? {
        Value::Number(n) => n.as_i64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    let server = value
        .get("Server")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(crate::chat::is_hidden))
        .map(str::to_owned);
    Some(Member {
        name: name.to_owned(),
        rank,
        server,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn packet(guild: Value) -> String {
        json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "updateGuild", "guild": guild}}}).to_string()
    }

    #[test]
    fn the_roster_comes_from_update_guild() {
        let message = packet(json!({
            "Name": "Dawnwatch",
            "ul": [
                {"userName": "Moonfarer", "Rank": 3, "Server": "Yorumi"},
                {"userName": " Lumenward ", "Rank": "2", "Server": "Offline"},
                {"userName": "Astra", "Rank": 1},
            ]
        }));
        let info = from_message(&message).unwrap().unwrap();
        assert_eq!(info.name, "Dawnwatch");
        assert_eq!(
            info.members,
            [
                Member {
                    name: "Moonfarer".into(),
                    rank: 3,
                    server: Some("Yorumi".into())
                },
                Member {
                    name: "Lumenward".into(),
                    rank: 2,
                    server: Some("Offline".into())
                },
                Member {
                    name: "Astra".into(),
                    rank: 1,
                    server: None
                },
            ]
        );
    }

    #[test]
    fn no_guild_is_said_and_other_messages_are_not_rosters() {
        assert_eq!(from_message(&packet(Value::Null)), Some(None));
        assert_eq!(
            from_message(&packet(json!({"Name": " ", "ul": []}))),
            Some(None)
        );
        let other = json!({"t": "xt", "b": {"o": {"cmd": "moveToArea", "note": "updateGuild"}}});
        let not_xt = json!({"t": "sys", "b": {"o": {"cmd": "updateGuild", "guild": null}}});
        assert_eq!(from_message(&not_xt.to_string()), None);
        assert_eq!(from_message(&other.to_string()), None);
        assert_eq!(
            from_message("%xt%chatm%-1%zone~updateGuild%Moonfarer%"),
            None
        );
        assert_eq!(from_message("{not json \"updateGuild\""), None);
        // The bare shapes another client takes are not the server's packet.
        assert_eq!(
            from_message(&json!({"cmd": "updateGuild", "guild": {"Name": "X"}}).to_string()),
            None
        );
    }

    #[test]
    fn members_that_cant_be_players_are_dropped() {
        let message = packet(json!({
            "Name": "Dawnwatch",
            "ul": [
                {"userName": "Moon%farer", "Rank": 1},
                {"userName": "Moon\nfarer", "Rank": 1},
                {"userName": "", "Rank": 1},
                {"userName": "Astra", "Rank": "high"},
                {"userName": "Astra", "Rank": 1, "Server": "Yor\u{202E}umi"},
            ]
        }));
        let info = from_message(&message).unwrap().unwrap();
        assert_eq!(
            info.members,
            [Member {
                name: "Astra".into(),
                rank: 1,
                server: None
            }]
        );
    }

    fn dawnwatch() -> Option<Info> {
        Some(Info {
            name: "Dawnwatch".into(),
            members: vec![Member {
                name: "Moonfarer".into(),
                rank: 2,
                server: None,
            }],
        })
    }

    #[test]
    fn a_dropped_session_resumes_only_on_a_new_socket() {
        let guild = Guild::default();
        guild.login(3, true, Some(30));
        // A relogin moved to socket 4 while 3 stayed open.
        guild.login(4, true, Some(40));
        guild.socket_closed(4);
        assert!(
            !guild.set(3, dawnwatch()),
            "an earlier session's open socket"
        );
        assert!(!guild.resuming(3), "nor named");
        assert!(guild.set(5, dawnwatch()), "a new socket");
        assert!(!guild.resuming(5), "a live session names nothing");
        assert_eq!(guild.earlier_open(), 1);
        // Its close is told: 3 can't send again, so nothing guards it any more.
        guild.socket_closed(3);
        assert_eq!(guild.earlier_open(), 0);
        guild.socket_closed(5);
        assert!(guild.set(6, dawnwatch()));
        // A logout while its socket stays open past the next login: never resumed by it.
        guild.end_session();
        guild.login(7, true, Some(70));
        guild.socket_closed(7);
        assert!(
            !guild.set(6, dawnwatch()),
            "the ended session's open socket"
        );
        assert!(guild.set(8, dawnwatch()));
        // A login on a socket an earlier session had makes it the live one; a reset forgets all.
        guild.login(6, true, Some(60));
        assert_eq!(guild.earlier_open(), 1, "8 is earlier now, 6 isn't");
        guild.reset();
        assert_eq!(guild.earlier_open(), 0);
    }

    #[test]
    fn each_new_socket_after_the_close_is_named_from_its_first_packet() {
        let guild = Guild::default();
        assert!(!guild.resuming(1), "nothing dropped");
        guild.login(1, true, Some(10));
        guild.socket_closed(1);
        assert!(!guild.resuming(1), "the closed socket");
        // Two new sockets at once, their packets interleaved: each has its own count.
        let named = (0..30)
            .flat_map(|_| [guild.resuming(2), guild.resuming(3)])
            .filter(|&n| n)
            .count();
        assert_eq!(named, 48);
        assert!(guild.resuming(4));
        assert_eq!((0..30).filter(|_| guild.resuming(5)).count(), 24);
        assert!(!guild.resuming(6), "only four sockets are named");
        assert_eq!((0..30).filter(|_| guild.resuming(4)).count(), 23);
        assert!(
            !guild.dropped.load(Ordering::Relaxed),
            "all named: no lock per message"
        );
        assert!(guild.set(6, dawnwatch()), "the session still resumes");
        guild.socket_closed(6);
        assert!(guild.resuming(7), "a new close names again");
        guild.end_session();
        assert!(!guild.resuming(7));
        // A minute after the close, nothing more is named, and the lock is left alone.
        guild.login(8, true, Some(80));
        guild.socket_closed(8);
        assert!(guild.resuming(9));
        let Some(long_ago) = Instant::now().checked_sub(NAMED_FOR + Duration::from_secs(1)) else {
            return; // The clock started less than a minute ago.
        };
        guild.state.lock().dropped_at = Some(long_ago);
        assert!(!guild.resuming(9));
        assert!(!guild.dropped.load(Ordering::Relaxed));
        assert!(guild.set(9, dawnwatch()), "the session still resumes");
    }

    #[test]
    fn packets_are_named_without_their_text() {
        assert_eq!(
            packet_name("%xt%zm%moveToCell%1%Enter%Spawn%"),
            "zm moveToCell"
        );
        assert_eq!(
            packet_name("%xt%loginResponse%-1%true%30%Moonfarer%"),
            "loginResponse -1"
        );
        assert_eq!(
            packet_name(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateGuild","guild":{}}}}"#),
            "json updateGuild"
        );
        assert_eq!(
            packet_name(
                "<msg t='sys'><body action='login' r='0'><login z='zone'><nick><![CDATA[a]]></nick><pword><![CDATA[secret]]></pword></login></body></msg>"
            ),
            "xml login"
        );
        assert_eq!(
            packet_name(
                r#"<msg t="sys"><body action="login" r="0"><pword><![CDATA[action='x']]></pword></body></msg>"#
            ),
            "xml login"
        );
        assert_eq!(
            packet_name("<msg t='sys'><body r='0'><pword>action='secret'</pword></body></msg>"),
            "xml ",
            "an action past the body tag is never read"
        );
        assert_eq!(packet_name("%xt%zm%a\nb%1%"), "zm ab");
        assert_eq!(packet_name("hello"), "other (5 bytes)");
    }

    #[test]
    fn changes_are_counted_and_names_match_ignoring_case() {
        let guild = Guild::default();
        assert_eq!(guild.read(), (0, Roster::default()));
        assert!(guild.set(3, dawnwatch()), "before any login, any socket's");
        assert!(guild.set(3, dawnwatch()));
        let (revision, roster) = guild.read();
        assert_eq!(revision, 1, "the same roster again isn't a change");
        assert!(roster.received);
        assert_eq!(roster.member(" moonFARER ").map(|m| m.rank), Some(2));
        assert_eq!(roster.member("Astra"), None);
        guild.set(3, None);
        let (revision, roster) = guild.read();
        assert_eq!((revision, roster.received, roster.guild), (2, true, None));
        guild.reset();
        assert_eq!(guild.read(), (3, Roster::default()));
    }

    #[test]
    fn only_the_live_sessions_socket_fills_the_roster() {
        let guild = Guild::default();
        guild.login(4, true, Some(40));
        assert!(!guild.set(3, dawnwatch()), "an old socket's late packet");
        assert!(!guild.roster().received);
        assert!(guild.set(4, dawnwatch()));
        guild.socket_closed(3);
        assert!(guild.roster().received, "another socket's close");
        guild.socket_closed(4);
        assert!(!guild.roster().received);
        assert!(!guild.set(4, dawnwatch()), "the closed socket's");
        // The client carries the session on over a new socket, with no new login.
        assert!(guild.set(6, dawnwatch()), "the next socket resumes it");
        assert!(!guild.set(7, dawnwatch()), "and only that one");
        guild.socket_closed(7);
        assert!(guild.roster().received, "another socket's close");
        assert_eq!(
            guild.awaiting_own(6),
            None,
            "a resumed session's id isn't known"
        );
        guild.socket_closed(6);
        guild.end_session();
        assert!(
            !guild.set(8, dawnwatch()),
            "a logout after the close ends it"
        );
        // A failed login starts no session.
        guild.login(5, false, None);
        assert!(!guild.set(5, dawnwatch()));
        guild.login(5, true, Some(50));
        assert!(guild.set(5, dawnwatch()));
        guild.left_game();
        assert!(
            guild.roster().received,
            "a late tick never ends a live session"
        );
        guild.end_session();
        assert!(!guild.set(5, dawnwatch()), "a packet after the logout");
        assert!(!guild.roster().received);
        guild.reset();
        assert!(guild.set(9, dawnwatch()));
        guild.left_game();
        assert!(
            !guild.roster().received,
            "with no login seen, leaving the world clears it"
        );
    }

    fn user_data(cmd: &str, records: &[(Value, Value)]) -> String {
        let o = if cmd == "initUserData" {
            let (uid, data) = &records[0];
            json!({"cmd": cmd, "uid": uid, "strFrame": "Enter", "data": data})
        } else {
            let a: Vec<Value> = records
                .iter()
                .map(|(uid, data)| json!({"uid": uid, "data": data}))
                .collect();
            json!({"cmd": cmd, "a": a})
        };
        json!({"t": "xt", "b": {"r": -1, "o": o}}).to_string()
    }

    #[test]
    fn the_own_record_brings_its_guild_and_only_a_whole_one_is_a_roster() {
        let whole = json!({"strUsername": "Questwalker", "guild": {"Name": "Dawnwatch",
            "MOTD": "hi", "ul": [{"userName": "Moonfarer", "Rank": 2}]}});
        let one = |uid: Value, data: Value| user_data("initUserData", &[(uid, data)]);
        assert_eq!(
            own_user_data(&one(json!(18290), whole.clone()), 18290),
            Some(dawnwatch())
        );
        assert_eq!(
            own_user_data(&one(json!("18290"), whole.clone()), 18290),
            Some(dawnwatch())
        );
        assert_eq!(
            own_user_data(&one(json!(18291), whole.clone()), 18290),
            None,
            "another's"
        );
        // No guild, a null one, or a nameless one: no guild.
        for data in [
            json!({}),
            json!({"guild": null}),
            json!({"guild": {"Name": " "}}),
        ] {
            assert_eq!(
                own_user_data(&one(json!(7), data.clone()), 7),
                Some(None),
                "{data}"
            );
        }
        // A named guild without members isn't a roster: no `ul`, a non-list, an empty list, or
        // none that can be players.
        for guild in [
            json!({"Name": "Dawnwatch"}),
            json!({"Name": "Dawnwatch", "ul": "none"}),
            json!({"Name": "Dawnwatch", "ul": []}),
            json!({"Name": "Dawnwatch", "ul": [{"userName": "", "Rank": 1}]}),
        ] {
            assert_eq!(
                own_user_data(&one(json!(7), json!({"guild": guild})), 7),
                None,
                "{guild}"
            );
        }
        assert_eq!(
            own_user_data(&one(json!(7), Value::Null), 7),
            None,
            "no data"
        );
        // In `initUserDatas`, the own one among the room's.
        let many = user_data(
            "initUserDatas",
            &[
                (json!(1), json!({"guild": {"Name": "Lord Of Order"}})),
                (json!("six"), json!({})),
                (json!(7), whole),
            ],
        );
        assert_eq!(own_user_data(&many, 7), Some(dawnwatch()));
        assert_eq!(own_user_data(&many, 1), None, "another's short guild");
        assert_eq!(own_user_data(&many, 8), None);
        assert_eq!(
            own_user_data(&packet(json!({"Name": "Dawnwatch", "ul": []})), 7),
            None
        );
        assert_eq!(own_user_data("%xt%initUserData%-1%", 7), None);
        assert_eq!(own_user_data("{\"initUserData\": 1", 7), None);
    }

    #[test]
    fn the_login_says_whose_record_is_the_characters_own() {
        assert_eq!(
            login_user_id("-1%true%18290%questwalker%Welcome!%"),
            Some(18290)
        );
        assert_eq!(login_user_id("-1%false%-1%%Invalid login%"), Some(-1));
        assert_eq!(login_user_id("-1%true%"), None);
        assert_eq!(login_user_id("-1%true%x%questwalker%"), None);
    }

    #[test]
    fn only_the_live_sessions_own_record_seeds_the_roster() {
        let guild = Guild::default();
        assert_eq!(
            guild.awaiting_own(3),
            None,
            "no login seen: whose is unknown"
        );
        assert!(!guild.set_own(3, 30, dawnwatch()));
        guild.login(3, true, Some(30));
        assert_eq!(guild.awaiting_own(3), Some(30));
        assert_eq!(guild.awaiting_own(4), None, "another socket");
        assert!(!guild.set_own(3, 31, dawnwatch()), "another player's");
        assert!(!guild.set_own(4, 30, dawnwatch()), "another socket's");
        assert!(!guild.roster().received);
        assert!(guild.set_own(3, 30, dawnwatch()));
        assert_eq!(guild.roster().member("moonfarer").map(|m| m.rank), Some(2));
        assert_eq!(guild.awaiting_own(3), None, "seeded: nothing awaited");
        // It only seeds: neither a second own record nor one after an `updateGuild` replaces it.
        assert!(!guild.set_own(3, 30, None));
        assert!(guild.set(3, None));
        assert!(!guild.set_own(3, 30, dawnwatch()), "after an updateGuild");
        let none = Roster {
            received: true,
            guild: None,
        };
        assert_eq!(guild.roster(), none);
        // The own record of a character in no guild says so.
        guild.login(3, true, Some(30));
        assert!(guild.set_own(3, 30, None));
        assert_eq!(guild.roster(), none);
        // A relogin: the last session's user id is gone with it.
        guild.login(4, true, Some(40));
        assert!(!guild.set_own(4, 30, dawnwatch()), "the last session's id");
        assert!(guild.set_own(4, 40, dawnwatch()));
        // Each end clears a filled roster and takes no own record after it.
        for end in [
            Guild::end_session as fn(&Guild),
            Guild::reset,
            |g: &Guild| g.socket_closed(4),
            |g: &Guild| g.login(4, false, Some(40)),
            |g: &Guild| g.login(4, true, None),
        ] {
            guild.login(4, true, Some(40));
            assert!(guild.set_own(4, 40, dawnwatch()));
            end(&guild);
            assert!(!guild.roster().received);
            assert!(!guild.set_own(4, 40, dawnwatch()));
            assert!(!guild.roster().received);
        }
    }
}
