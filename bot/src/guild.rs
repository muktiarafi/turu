//! The guild this character belongs to and its members, as the server's `updateGuild` packet
//! says (each member's name, rank and server, offline members included). Read from the server's
//! socket only ([`crate::Bot::on_socket`]), as chat is, never from the host SWF's `pext`, which a
//! script's client packet could fake. The control API serves it (`GET /guild`, a `guild` frame on
//! `/events`) and scripts read it (`bot.guild`), so a reader can tell guild members from strangers.
//!
//! The roster is per session, and a session is a socket: a successful `loginResponse` starts one
//! on the socket it came on, and only that socket's `updateGuild` is taken from then on (an old
//! socket's late packet never fills the new session's roster). A failed login, a logout, a lost
//! connection, the client going back to the login screen and the session's own socket closing end
//! it: the roster is cleared and no `updateGuild` is taken until the next login (another socket's
//! close doesn't end it). So a relogin on a character without a guild never keeps the last
//! session's roster. Before any login is seen (Turu attached to a game already logged in) any
//! socket's is taken. Each `updateGuild` replaces the roster whole. Until one arrives `received`
//! is false: a reader can tell "not received yet" from "in no guild" (`received` and no `guild`).
//!
//! The packet, as the server sends it (JSON, `b.o`): `{"cmd": "updateGuild", "guild": {"Name":
//! ..., "ul": [{"userName": ..., "Rank": 1, "Server": "Offline"}, ...]}}`. Ranks as the game
//! counts them: 3 leader, 2 officer, 1 member (others kept as sent). A `guild` that is missing,
//! `null` or has no name means no guild.

use parking_lot::Mutex;
use serde_json::Value;

/// The most members kept; a longer list is cut.
pub const MOST_MEMBERS: usize = 500;

/// One member, as `updateGuild` names them.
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
    /// An `updateGuild` came this session.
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

/// Which socket's `updateGuild` is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Session {
    /// No login seen yet: any socket's.
    #[default]
    Unknown,
    /// Logged in on this socket: only its.
    Live(u64),
    /// The session ended: none, until the next login.
    Ended,
}

#[derive(Default)]
struct State {
    roster: Roster,
    /// Counts the roster's changes, so `/events` sends one frame for each.
    revision: u64,
    session: Session,
}

impl State {
    fn replace(&mut self, roster: Roster) {
        if self.roster != roster {
            self.roster = roster;
            self.revision += 1;
        }
    }
}

/// The roster, behind a short lock: set on the player's thread while it's locked.
#[derive(Default)]
pub struct Guild {
    state: Mutex<State>,
}

impl Guild {
    /// An `updateGuild` arrived on `socket`: `info` (`None`: no guild) replaces the roster, if
    /// it's the session's socket (or no login was seen yet). Whether it was taken.
    pub fn set(&self, socket: u64, info: Option<Info>) -> bool {
        let mut state = self.state.lock();
        let taken = match state.session {
            Session::Unknown => true,
            Session::Live(live) => live == socket,
            Session::Ended => false,
        };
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
        state.session = Session::Ended;
        state.replace(Roster::default());
    }

    /// The client noticed it left the world (the background tick, which can notice late). With
    /// no login seen, that's all there is to go by: the roster is cleared. A live session is left
    /// to its own ends (its socket's close, the logout, the lost connection): the tick may come
    /// after the next login already started a new one, which this mustn't end.
    pub fn left_game(&self) {
        let mut state = self.state.lock();
        if state.session == Session::Unknown {
            state.replace(Roster::default());
        }
    }

    /// Another game (or none) is attached: nothing is known about its session.
    pub fn reset(&self) {
        let mut state = self.state.lock();
        state.session = Session::Unknown;
        state.replace(Roster::default());
    }

    /// A `loginResponse` came on `socket`: a new session there when it succeeded, else none.
    /// Either way the last one's roster is gone.
    pub fn login(&self, socket: u64, succeeded: bool) {
        let mut state = self.state.lock();
        state.session = if succeeded {
            Session::Live(socket)
        } else {
            Session::Ended
        };
        state.replace(Roster::default());
    }

    /// `socket` closed: the session's own socket ends the session; another's doesn't.
    pub fn socket_closed(&self, socket: u64) {
        let mut state = self.state.lock();
        if state.session == Session::Live(socket) {
            state.session = Session::Ended;
            state.replace(Roster::default());
        }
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
        guild.login(4, true);
        assert!(!guild.set(3, dawnwatch()), "an old socket's late packet");
        assert!(!guild.roster().received);
        assert!(guild.set(4, dawnwatch()));
        guild.socket_closed(3);
        assert!(guild.roster().received, "another socket's close");
        guild.socket_closed(4);
        assert!(!guild.roster().received);
        assert!(!guild.set(4, dawnwatch()), "after the session ended");
        // A failed login starts no session.
        guild.login(5, false);
        assert!(!guild.set(5, dawnwatch()));
        guild.login(5, true);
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
}
