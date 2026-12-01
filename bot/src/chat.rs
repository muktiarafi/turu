//! What the game's chat says to this client (docs/AQW_MCP_PROPOSAL.md, M8): zone, party and guild
//! lines and whispers, numbered so a reader can ask for everything after the last number it saw,
//! as the journal's entries are. The control API serves them (`/chat`, `/events?chat=1`), to the
//! agent only when `agent.json` turns `allowChat` on: chat is text anyone can write.
//!
//! Lines come from the server's socket only ([`crate::Bot::on_socket`]), never from the host
//! SWF's `pext`: `send.clientPacket` and `send.clientMessage` reach that too, and would make a
//! line with any sender. They're kept in memory and nowhere else: not in the logs, the journal,
//! the web monitor or tapes. Recording runs on the player's thread while it's locked, so it takes
//! a short lock of its own and never calls Flash.
//!
//! The packets, as the server sends them (fields after `%xt%`):
//!
//! * `chatm`, `<room>`, `<region>~<text>`, `<sender>`, ...: `zone`, `party` or `guild`. Other
//!   regions (a moderator's line, the server's own) are dropped, never taken as zone chat.
//! * `whisper`, `<room>`, `<text>`, `<sender>`, `<receiver>`: to you, or yours echoed back.
//!
//! Text comes escaped as the client sends it (`#037:` for `%`, `#060:` `<`, `#062:` `>`, `#038:`
//! `&`), decoded once the fields are split.

use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many lines are kept. A reader further behind gets a gap.
pub const KEPT: usize = 300;
/// The longest sender kept; a longer one isn't a player's name, and its line is dropped.
pub const LONGEST_SENDER: usize = 40;
/// Text past this many characters is cut.
pub const LONGEST_TEXT: usize = 500;

/// Where a line was said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Region {
    Zone,
    Party,
    Guild,
    Whisper,
}

impl Region {
    pub fn name(self) -> &'static str {
        match self {
            Self::Zone => "zone",
            Self::Party => "party",
            Self::Guild => "guild",
            Self::Whisper => "whisper",
        }
    }
}

/// One line, as `/chat` answers it and `/events` sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// Counts up from 0 in this bot.
    pub seq: u64,
    /// ms since 1970.
    pub at: u64,
    pub region: Region,
    /// The sender, as the server names them.
    pub sender: String,
    /// A whisper you sent: whom to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub text: String,
    /// You said it.
    pub mine: bool,
    /// Your map when it was said, without its room ("" before the first).
    pub map: String,
}

impl Line {
    /// As the control API answers it.
    pub fn into_api(self) -> turu_api_types::ChatLine {
        turu_api_types::ChatLine {
            seq: self.seq,
            at: self.at,
            region: self.region.name().to_owned(),
            sender: self.sender,
            to: self.to,
            text: self.text,
            mine: self.mine,
            map: self.map,
        }
    }
}

/// A line read from a packet, before it's numbered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub region: Region,
    pub sender: String,
    pub to: Option<String>,
    pub text: String,
}

/// A message from the server's socket as a chat line, if it's one (`%xt%chatm%...` or
/// `%xt%whisper%...`, ending in `%`).
pub fn from_message(message: &str) -> Option<Heard> {
    if !(message.starts_with("%xt%chatm%") || message.starts_with("%xt%whisper%")) {
        return None;
    }
    let inner = message.strip_prefix("%xt%")?;
    let inner = inner.strip_suffix('%').unwrap_or(inner);
    let fields: Vec<&str> = inner.split('%').collect();
    parse(&fields)
}

/// A chat packet's line, from its fields after `%xt%` (`None` when it isn't one, or is dropped).
pub fn parse(fields: &[&str]) -> Option<Heard> {
    let field = |i: usize| fields.get(i).copied().unwrap_or_default();
    let (region, text, to) = match field(0) {
        "chatm" => {
            let (region, text) = field(2).split_once('~')?;
            let region = match region {
                "zone" => Region::Zone,
                "party" => Region::Party,
                "guild" => Region::Guild,
                _ => return None,
            };
            (region, text, None)
        }
        "whisper" => (Region::Whisper, field(2), Some(field(4))),
        _ => return None,
    };
    let sender = decode(field(3));
    if !is_name(&sender) {
        return None;
    }
    let to = to.map(decode).filter(|to| is_name(to));
    Some(Heard {
        region,
        sender,
        to,
        text: clean(&decode(text)),
    })
}

/// A sender or receiver as the server sends a player's name: not blank, short, nothing hidden.
fn is_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= LONGEST_SENDER
        && !name.chars().any(is_hidden)
}

/// A character that makes text show other than it reads: a control character, a line or
/// paragraph separator, or a right-to-left or isolate override.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
        )
}

/// The client's escapes undone (`chat.as`'s: `#037:` is `%`).
fn decode(text: &str) -> String {
    text.replace("#060:", "<")
        .replace("#062:", ">")
        .replace("#037:", "%")
        .replace("#038:", "&")
}

/// Text without hidden characters ([`is_hidden`]), cut at [`LONGEST_TEXT`].
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !is_hidden(*c))
        .take(LONGEST_TEXT)
        .collect()
}

/// What [`Chat::since`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Since {
    pub lines: Vec<Line>,
    /// The number to ask from next time.
    pub next: u64,
    /// Where reading resumes when it can't resume where asked (as the journal's): lines asked
    /// for were dropped, or the number is past the end (from before a restart).
    pub gap_until: Option<u64>,
}

#[derive(Default)]
struct Lines {
    list: VecDeque<Line>,
    /// The next line's number.
    next: u64,
}

/// The lines kept.
#[derive(Default)]
pub struct Chat {
    lines: Mutex<Lines>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Chat {
    /// Keeps `heard`; `me` is your username, `map` your map. Its number.
    pub fn record(&self, heard: Heard, me: Option<&str>, map: &str) -> u64 {
        let mine = me.is_some_and(|me| me.trim().eq_ignore_ascii_case(heard.sender.trim()));
        let mut lines = self.lines.lock();
        let seq = lines.next;
        lines.next += 1;
        lines.list.push_back(Line {
            seq,
            at: now_ms(),
            region: heard.region,
            sender: heard.sender,
            // Only a whisper you sent says whom to: one to you is to you.
            to: heard.to.filter(|_| mine),
            text: heard.text,
            mine,
            map: map.to_owned(),
        });
        if lines.list.len() > KEPT {
            lines.list.pop_front();
        }
        seq
    }

    /// The lines from number `from` on, at most `limit`, and the number to ask from next.
    pub fn since(&self, from: u64, limit: usize) -> Since {
        let lines = self.lines.lock();
        let end = lines.next;
        let first = end - lines.list.len() as u64;
        let gap_until = if from > end {
            Some(end)
        } else {
            (from < first).then_some(first)
        };
        let from = from.clamp(first, end);
        let skip = usize::try_from(from - first).unwrap_or(usize::MAX);
        let lines: Vec<Line> = lines.list.iter().skip(skip).take(limit).cloned().collect();
        let next = lines.last().map_or(from, |l| l.seq + 1);
        Since {
            lines,
            next,
            gap_until,
        }
    }

    /// The next line's number: reading from it misses nothing said from now on.
    pub fn end(&self) -> u64 {
        self.lines.lock().next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(packet: &str) -> Option<Heard> {
        from_message(packet)
    }

    #[test]
    fn regions_come_from_the_command_and_the_prefix() {
        let zone = heard("%xt%chatm%-1%zone~hello there%Moonfarer%1234%-1%0%").unwrap();
        assert_eq!(
            (zone.region, zone.sender.as_str(), zone.text.as_str()),
            (Region::Zone, "Moonfarer", "hello there")
        );
        assert_eq!(
            heard("%xt%chatm%-1%party~ready%Lumenward%").unwrap().region,
            Region::Party
        );
        assert_eq!(
            heard("%xt%chatm%-1%guild~hi all%Astra%").unwrap().region,
            Region::Guild
        );
        // A whisper whose text looks like a region stays a whisper, its text whole.
        let whisper = heard("%xt%whisper%1%guild~follow me%Moonfarer%Questwalker%").unwrap();
        assert_eq!(whisper.region, Region::Whisper);
        assert_eq!(whisper.text, "guild~follow me");
        assert_eq!(whisper.to.as_deref(), Some("Questwalker"));
    }

    #[test]
    fn other_regions_and_packets_are_dropped() {
        assert_eq!(heard("%xt%chatm%-1%mod~listen up%Staffer%"), None);
        assert_eq!(heard("%xt%chatm%-1%server~restart soon%Server%"), None);
        assert_eq!(heard("%xt%chatm%-1%no region at all%Moonfarer%"), None);
        assert_eq!(heard("%xt%warning%-1%Room join failed%"), None);
        assert_eq!(heard("%xt%loginResponse%-1%true%1%Questwalker%"), None);
    }

    #[test]
    fn escapes_are_undone_after_the_split() {
        let line = heard("%xt%chatm%-1%zone~100#037: sure #060:3 #038: #062:%Moonfarer%").unwrap();
        assert_eq!(line.text, "100% sure <3 & >");
        // An escaped % in the text never splits a field: the sender stays the server's.
        let line = heard("%xt%whisper%1%a#037:b%Moonfarer%Questwalker%").unwrap();
        assert_eq!(
            (line.text.as_str(), line.sender.as_str()),
            ("a%b", "Moonfarer")
        );
    }

    #[test]
    fn senders_must_look_like_names_and_text_is_cleaned() {
        let long = "x".repeat(LONGEST_SENDER + 1);
        assert_eq!(heard(&format!("%xt%chatm%-1%zone~hi%{long}%")), None);
        assert_eq!(heard("%xt%chatm%-1%zone~hi%%"), None);
        assert_eq!(heard("%xt%chatm%-1%zone~hi%Moon\nfarer%"), None);
        assert_eq!(heard("%xt%chatm%-1%zone~hi%Moon\u{202E}farer%"), None);
        let line = heard("%xt%chatm%-1%zone~a\u{2028}b\u{2066}c%Moonfarer%").unwrap();
        assert_eq!(line.text, "abc");
        let text = format!("one\ntwo\u{7}{}", "y".repeat(LONGEST_TEXT));
        let line = heard(&format!("%xt%chatm%-1%zone~{text}%Moonfarer%")).unwrap();
        assert!(line.text.starts_with("onetwo"));
        assert_eq!(line.text.chars().count(), LONGEST_TEXT);
        // A receiver that isn't a name is left out, the line kept.
        let line = heard("%xt%whisper%1%hi%Moonfarer%%").unwrap();
        assert_eq!(line.to, None);
    }

    #[test]
    fn lines_are_numbered_mine_marked_and_whom_to_only_for_mine() {
        let chat = Chat::default();
        let to_me = heard("%xt%whisper%1%stop%Moonfarer%Questwalker%").unwrap();
        let mine = heard("%xt%whisper%1%ok%Questwalker%Moonfarer%").unwrap();
        assert_eq!(chat.record(to_me, Some("questwalker"), "yulgar"), 0);
        assert_eq!(chat.record(mine, Some("questwalker"), "yulgar"), 1);
        let read = chat.since(0, 50);
        assert_eq!(read.gap_until, None);
        assert_eq!(read.next, 2);
        assert!(!read.lines[0].mine);
        assert_eq!(read.lines[0].to, None);
        assert!(read.lines[1].mine);
        assert_eq!(read.lines[1].to.as_deref(), Some("Moonfarer"));
        assert_eq!(read.lines[1].map, "yulgar");
        assert!(chat.since(2, 50).lines.is_empty());
        assert_eq!(chat.since(2, 50).next, 2);
    }

    #[test]
    fn a_reader_too_far_behind_or_ahead_gets_a_gap_and_limit_pages() {
        let chat = Chat::default();
        for _ in 0..KEPT + 10 {
            let line = heard("%xt%chatm%-1%zone~spam%Moonfarer%").unwrap();
            chat.record(line, None, "");
        }
        let read = chat.since(3, 50);
        assert_eq!(read.gap_until, Some(10));
        assert_eq!(read.lines[0].seq, 10);
        assert_eq!(read.lines.len(), 50);
        assert_eq!(read.next, 60);
        let end = chat.end();
        let ahead = chat.since(end + 5, 50);
        assert_eq!(ahead.gap_until, Some(end));
        assert!(ahead.lines.is_empty());
        assert_eq!(ahead.next, end);
    }
}
