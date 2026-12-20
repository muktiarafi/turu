//! `bot.send` (VibeSkua `IScriptSend`, `ScriptSend.cs`).

use super::{Args, ok};
use crate::Bot;
use crate::error::{BotError, BotResult};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Sends a packet to the server: `sfc.send<type>(packet)`, type `String` (for
/// `%xt%zm%...%`) or `Xt`.
pub fn packet(bot: &Bot, packet: &str, kind: &str) -> BotResult<()> {
    bot.flash
        .call_game_function(&format!("sfc.send{kind}"), vec![packet.into()])
}

/// Makes the client handle `packet` as if the server sent it (`sendClientPacket`); type
/// `str`, `json` or `xml`.
pub fn client_packet(bot: &Bot, packet: &str, kind: &str) -> BotResult<()> {
    bot.flash
        .call("sendClientPacket", vec![packet.into(), kind.into()])?;
    Ok(())
}

/// A chat line shown only to you: `%xt%chatm%0%{kind}~{message}%{sentBy}%` (kind `server`,
/// `moderator`, `warning`, `event`, `guild`, `whisper`, `zone`).
pub fn client_message(bot: &Bot, kind: &str, message: &str, sent_by: &str) -> BotResult<()> {
    client_packet(
        bot,
        &format!("%xt%chatm%0%{kind}~{message}%{sent_by}%"),
        "str",
    )
}

/// How long between the packets of a line split in several ([`crate::chat::outgoing`]), on the
/// bot's clock: Stop ends the wait.
pub const CHUNK_GAP: Duration = Duration::from_millis(1000);

/// Where [`chat`] says a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Zone,
    Party,
    Guild,
}

impl Channel {
    pub fn parse(name: &str) -> BotResult<Self> {
        match name {
            "zone" => Ok(Self::Zone),
            "party" => Ok(Self::Party),
            "guild" => Ok(Self::Guild),
            _ => Err(BotError::InvalidArgument(format!(
                "no chat channel named {name:?}: zone, party or guild"
            ))),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Zone => "zone",
            Self::Party => "party",
            Self::Guild => "guild",
        }
    }
}

/// Why [`by_hand`] said nothing.
#[derive(Debug)]
pub enum Unsaid {
    NotLoggedIn,
    /// Another line is still on its way out.
    Busy,
    Failed(BotError),
}

impl From<BotError> for Unsaid {
    fn from(e: BotError) -> Self {
        Self::Failed(e)
    }
}

/// Says what a person wrote (`/chat/send`), one line at a time: a line waits until [`CHUNK_GAP`]
/// after the last one, and is refused while another is on its way. Blocks for that and for the
/// pieces of a long line, at most [`crate::chat::MOST_CHUNKS`] gaps; a paused or stopped script
/// doesn't hold it up. The game doesn't answer, so `Ok` means it took the packets.
pub fn by_hand(bot: &Bot, saying: &crate::chat::Saying) -> Result<(), Unsaid> {
    use crate::chat::Region;
    let Some(mut last) = bot.chat.by_hand.try_lock() else {
        return Err(Unsaid::Busy);
    };
    if !super::player::logged_in(bot)? {
        return Err(Unsaid::NotLoggedIn);
    }
    if let Some(last) = *last {
        let left = CHUNK_GAP.saturating_sub(bot.control.now().since(last));
        if !left.is_zero() {
            bot.control.sleep(left)?;
        }
    }
    let said = match (saying.region, &saying.to) {
        (Region::Zone, _) => chat(bot, Channel::Zone, &saying.text),
        (Region::Party, _) => chat(bot, Channel::Party, &saying.text),
        (Region::Guild, _) => chat(bot, Channel::Guild, &saying.text),
        (Region::Whisper, to) => whisper(bot, to.as_deref().unwrap_or_default(), &saying.text),
    };
    // Also after a failure: a part of it may be out.
    *last = Some(bot.control.now());
    Ok(said?)
}

/// The packets of `text`, or why it can't be sent.
fn chunks(text: &str) -> BotResult<Vec<String>> {
    crate::chat::outgoing(text).map_err(BotError::InvalidArgument)
}

/// Sends `packets` one after another, [`CHUNK_GAP`] apart.
fn send_all(bot: &Bot, packets: &[String]) -> BotResult<()> {
    for (i, sent) in packets.iter().enumerate() {
        if i > 0 {
            bot.control.sleep(CHUNK_GAP)?;
        }
        packet(bot, sent, "String")?;
    }
    Ok(())
}

/// Says `text` in `channel`: `%xt%zm%message%{room}%{text}%{channel}%`, escaped and split as the
/// game client does ([`crate::chat::outgoing`]). Needs a room (logged in).
pub fn chat(bot: &Bot, channel: Channel, text: &str) -> BotResult<()> {
    let pieces = chunks(text)?;
    let room = super::map::room_id(bot)?;
    if room <= 0 {
        return Err(BotError::Other("not in a room: log in first".into()));
    }
    let packets: Vec<String> = pieces
        .iter()
        .map(|piece| format!("%xt%zm%message%{room}%{piece}%{}%", channel.name()))
        .collect();
    send_all(bot, &packets)
}

/// `%xt%zm%whisper%1%{message}%{name}%`. Turu: VibeSkua puts the text in the packet as it is;
/// here it's escaped and split as [`chat`]'s, and a name that can't be a player's is refused.
pub fn whisper(bot: &Bot, name: &str, message: &str) -> BotResult<()> {
    let name = name.trim();
    super::packet_field("the name", name)?;
    if !crate::chat::is_name(name) {
        return Err(BotError::InvalidArgument(format!(
            "{name:?} can't be a player's name"
        )));
    }
    let packets: Vec<String> = chunks(message)?
        .iter()
        .map(|piece| format!("%xt%zm%whisper%1%{piece}%{name}%"))
        .collect();
    send_all(bot, &packets)
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "packet" => ok(packet(bot, args.str(0)?, args.str_or(1, "String"))?),
        "clientPacket" => ok(client_packet(bot, args.str(0)?, args.str_or(1, "str"))?),
        "clientMessage" => ok(client_message(
            bot,
            args.str(0)?,
            args.str(1)?,
            args.str_or(2, "Turu"),
        )?),
        "whisper" => ok(whisper(bot, args.str(0)?, args.str(1)?)?),
        "chat" => ok(chat(bot, Channel::parse(args.str(0)?)?, args.str(1)?)?),
        _ => Err(BotError::UnknownMethod(format!("send.{name}"))),
    }
}
