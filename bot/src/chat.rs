//! What the game's chat says to this client (docs/AQW_MCP_PROPOSAL.md, M8): zone, party and guild
//! lines and whispers, numbered so a reader can ask for everything after the last number it saw,
//! as the journal's entries are. The control API serves them (`/chat`, `/events?chat=1`), to the
//! agent only when `agent.json` turns `allowChat` on: chat is text anyone can write.
//!
//! Lines come from the server's socket only ([`crate::Bot::on_socket`]), never from the host
//! SWF's `pext`: `send.clientPacket` and `send.clientMessage` reach that too, and would make a
//! line with any sender. They're kept in memory and nowhere else: not in the logs, the journal,
//! `monitor.json` or tapes. The web monitor passes them on while a bot's Chat is open and keeps
//! none. Recording runs on the player's thread while it's locked, so it takes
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
//!
//! Sending ([`outgoing`]) is the other way: hidden characters dropped, the same four escaped, and
//! the text split as the game client splits it, at most [`CHUNK`] characters a packet after
//! escaping (never inside an escape), each piece of a split line ending in `-`. [`saying`] reads
//! what a person wrote: a channel and text, or the shorthand `/p`, `/g` and `/w <name>`.

use crate::control::ClockTime;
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
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Zone, Self::Party, Self::Guild, Self::Whisper]
            .into_iter()
            .find(|region| region.name() == name)
    }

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
pub fn is_name(name: &str) -> bool {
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

/// The most characters one chat packet's text holds, escapes counted as sent: the game drops a
/// longer one.
pub const CHUNK: usize = 150;
/// The most packets one line is split into: longer text is refused rather than flood the chat.
pub const MOST_CHUNKS: usize = 4;

/// The client's escape for `c`, if it has one (`chat.as`'s, undone by [`decode`]).
fn escape(c: char) -> Option<&'static str> {
    match c {
        '%' => Some("#037:"),
        '<' => Some("#060:"),
        '>' => Some("#062:"),
        '&' => Some("#038:"),
        _ => None,
    }
}

/// `text` as the chat packets that say it: hidden characters ([`is_hidden`]) dropped, `%`, `<`,
/// `>` and `&` escaped, trimmed, and split into pieces of at most [`CHUNK`] characters, each
/// ending in `-` when there are several (the game client's way). A split falls after a space
/// when one is in the second half of the piece, and never inside an escape. `Err` says why
/// nothing can be sent: no text left, or more than [`MOST_CHUNKS`] pieces.
pub fn outgoing(text: &str) -> Result<Vec<String>, String> {
    let cleaned: String = text.chars().filter(|c| !is_hidden(*c)).collect();
    let tokens: Vec<String> = cleaned
        .trim()
        .chars()
        .map(|c| escape(c).map_or_else(|| c.to_string(), str::to_owned))
        .collect();
    if tokens.is_empty() {
        return Err("there is no text to send".into());
    }
    let length = |tokens: &[String]| tokens.iter().map(|t| t.chars().count()).sum::<usize>();
    if length(&tokens) <= CHUNK {
        return Ok(vec![tokens.concat()]);
    }
    // Room for the `-` each piece of a split line ends in.
    let room = CHUNK - 1;
    let mut chunks = Vec::new();
    let mut rest = &tokens[..];
    while !rest.is_empty() {
        let mut fits = 0;
        let mut used = 0;
        for token in rest {
            let len = token.chars().count();
            if used + len > room {
                break;
            }
            used += len;
            fits += 1;
        }
        if fits < rest.len()
            && let Some(space) = rest[..fits].iter().rposition(|t| t == " ")
            && space >= fits / 2
        {
            fits = space + 1;
        }
        let piece = rest[..fits].concat();
        rest = &rest[fits..];
        let piece = piece.trim();
        if !piece.is_empty() {
            chunks.push(format!("{piece}-"));
        }
        if chunks.len() > MOST_CHUNKS {
            break;
        }
    }
    if chunks.len() > MOST_CHUNKS {
        return Err(format!(
            "the text is too long: at most {MOST_CHUNKS} chat lines of {CHUNK} characters"
        ));
    }
    Ok(chunks)
}

/// What a person says, where, and to whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saying {
    pub region: Region,
    /// Whom a whisper is to; set for a whisper only.
    pub to: Option<String>,
    pub text: String,
}

/// What `/chat/send` is asked to say, or why it can't. With a `channel` the text is said as it is.
/// Without one the text's own shorthand picks it: `/p`, `/g`, `/w <name>` (one word: a name with a
/// space needs `to`) and `/z`, or the long forms; text without a `/` is said in the zone. Any other
/// `/word` is refused: a mistyped `/w` would tell the whole room.
pub fn saying(channel: Option<&str>, to: Option<&str>, text: &str) -> Result<Saying, String> {
    // Before the shorthand is read: a character nobody sees in front of `/w` would tell the zone.
    let shown: String = text.chars().filter(|c| !is_hidden(*c)).collect();
    let text = shown.trim();
    let (region, to, text) = match channel {
        Some(name) => {
            let region = Region::parse(name).ok_or_else(|| {
                format!("no chat channel named {name:?}: zone, party, guild or whisper")
            })?;
            (region, to.map(str::trim), text)
        }
        None if to.is_some() => return Err("to goes with the channel whisper".into()),
        None => match text.strip_prefix('/') {
            None => (Region::Zone, None, text),
            Some(rest) => {
                let (word, said) = split_word(rest);
                match word.to_ascii_lowercase().as_str() {
                    "z" | "zone" => (Region::Zone, None, said),
                    "p" | "party" => (Region::Party, None, said),
                    "g" | "guild" => (Region::Guild, None, said),
                    "w" | "whisper" => {
                        let (name, said) = split_word(said);
                        (Region::Whisper, Some(name), said)
                    }
                    _ => {
                        return Err(format!(
                            "/{word} isn't /p, /g, /w <name> or /z, and the game's own commands don't work here"
                        ));
                    }
                }
            }
        },
    };
    match (region, to) {
        (Region::Whisper, None | Some("")) => return Err("a whisper needs a name".into()),
        (Region::Whisper, Some(name)) if !is_name(name) || name.contains('%') => {
            return Err(format!("{name:?} can't be a player's name"));
        }
        (Region::Zone | Region::Party | Region::Guild, Some(_)) => {
            return Err("only a whisper takes a name".into());
        }
        _ => {}
    }
    // Refused here as it would be on its way out, before anything is asked of the game.
    outgoing(text)?;
    Ok(Saying {
        region,
        to: to.map(str::to_owned),
        text: text.to_owned(),
    })
}

/// The first word of `text`, and what follows it.
fn split_word(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (word, rest.trim())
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
    /// Held while `/chat/send` says something: when its last packet went out, so the next line
    /// keeps the same distance as the pieces of one. Scripts' `bot.send` doesn't take it.
    pub(crate) by_hand: Mutex<Option<ClockTime>>,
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

    /// [`Chat::since`] as `/chat` and `bot.chat.since` answer it; `available` says whether this
    /// bot's host reports the game's packets at all.
    pub fn read(&self, from: u64, limit: usize, available: bool) -> turu_api_types::ChatRead {
        let read = self.since(from, limit);
        turu_api_types::ChatRead {
            lines: read.lines.into_iter().map(Line::into_api).collect(),
            cursor: read.next,
            available,
            gap: read
                .gap_until
                .map(|resume_at| turu_api_types::ChatGap { from, resume_at }),
        }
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

    /// What the server would send back for a chunk: the zone packet `from_message` reads.
    fn echoed(chunk: &str) -> String {
        heard(&format!("%xt%chatm%-1%zone~{chunk}%Questwalker%"))
            .unwrap()
            .text
    }

    #[test]
    fn outgoing_text_is_escaped_cleaned_and_reads_back_the_same() {
        let chunks = outgoing("  100% <3 & > fine\n\u{202E}  ").unwrap();
        assert_eq!(chunks, ["100#037: #060:3 #038: #062: fine"]);
        assert_eq!(echoed(&chunks[0]), "100% <3 & > fine");
        // No field separator or control character survives.
        assert!(chunks.iter().all(|c| crate::api::is_packet_safe(c)));
        assert!(outgoing(" \n\u{7} ").is_err());
    }

    #[test]
    fn a_long_line_splits_at_spaces_and_never_inside_an_escape() {
        let words = "word ".repeat(70);
        let chunks = outgoing(&words).unwrap();
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(chunk.chars().count() <= CHUNK, "{chunk}");
            assert!(chunk.ends_with("word-"), "split inside a word: {chunk}");
        }
        // 149 characters of room: 30 escapes don't fit, and none is cut.
        let percents = "%".repeat(40);
        let chunks = outgoing(&percents).unwrap();
        assert_eq!(chunks.len(), 2);
        for chunk in &chunks {
            assert!(chunk.chars().count() <= CHUNK);
            let body = chunk.strip_suffix('-').unwrap();
            assert_eq!(body.len() % 5, 0, "an escape was cut: {chunk}");
            assert!(echoed(body).chars().all(|c| c == '%'));
        }
        let back: String = chunks
            .iter()
            .map(|c| echoed(c.strip_suffix('-').unwrap()))
            .collect();
        assert_eq!(back, percents);
        // Exactly CHUNK fits in one packet with no `-`.
        assert_eq!(outgoing(&"a".repeat(CHUNK)).unwrap(), ["a".repeat(CHUNK)]);
    }

    #[test]
    fn a_channel_or_the_shorthand_says_where() {
        let said = |channel, to, text| {
            saying(channel, to, text).map(|s| (s.region, s.to.unwrap_or_default(), s.text))
        };
        let is = |region, to: &str, text: &str| Ok((region, to.to_owned(), text.to_owned()));
        use Region::{Guild, Party, Whisper, Zone};
        assert_eq!(said(None, None, " hi all "), is(Zone, "", "hi all"));
        assert_eq!(said(None, None, "/p ready?"), is(Party, "", "ready?"));
        assert_eq!(said(None, None, "/GUILD hi"), is(Guild, "", "hi"));
        assert_eq!(said(None, None, "/z hi"), is(Zone, "", "hi"));
        let whisper = is(Whisper, "Moonfarer", "over here");
        assert_eq!(said(None, None, "/w Moonfarer  over here"), whisper);
        assert_eq!(said(None, None, "/whisper Moonfarer over here"), whisper);
        // A hidden character in front would otherwise tell the whole zone.
        assert_eq!(said(None, None, "\u{200E}/w Moonfarer over here"), whisper);
        assert_eq!(
            said(Some("whisper"), Some(" Moon Farer "), "hi"),
            is(Whisper, "Moon Farer", "hi")
        );
        // With a channel the text is only text.
        assert_eq!(
            said(Some("party"), None, "/w Moonfarer hi"),
            is(Party, "", "/w Moonfarer hi")
        );
        let long = "x".repeat(LONGEST_SENDER + 1);
        let hidden = "Moon\u{202E}farer";
        for (channel, to, text) in [
            (None, None, ""),
            (None, None, "/p"),
            (None, None, "/w"),
            (None, None, "/w Moonfarer"),
            (None, None, "/ww Moonfarer hi"),
            (None, None, "/dance"),
            (None, None, "/w Moon%farer hi"),
            (None, Some("Moonfarer"), "hi"),
            (Some("zone"), Some("Moonfarer"), "hi"),
            (Some("zone"), None, " \n"),
            (Some("Zone"), None, "hi"),
            (Some("moderator"), None, "hi"),
            (Some("whisper"), None, "hi"),
            (Some("whisper"), Some(" "), "hi"),
            (Some("whisper"), Some("Moon%zone"), "hi"),
            (Some("whisper"), Some(long.as_str()), "hi"),
            (Some("whisper"), Some(hidden), "hi"),
        ] {
            assert!(
                saying(channel, to, text).is_err(),
                "{channel:?} {to:?} {text:?}"
            );
        }
    }

    #[test]
    fn text_past_the_most_chunks_is_refused() {
        assert_eq!(
            outgoing(&"a".repeat(149 * MOST_CHUNKS)).unwrap().len(),
            MOST_CHUNKS
        );
        assert!(outgoing(&"a".repeat(149 * MOST_CHUNKS + 1)).is_err());
    }
}
