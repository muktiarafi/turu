//! `bot.send` (VibeSkua `IScriptSend`, `ScriptSend.cs`).

use super::{Args, ok};
use crate::Bot;
use crate::control::unbroken;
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

/// Says what a person wrote (`/chat/send`), one line at a time: refused while another is on its
/// way. Blocks until the server would take it, as [`chat`]; a paused or stopped script doesn't
/// hold it up. The game doesn't answer, so `Ok` means it took the packets.
pub fn by_hand(bot: &Bot, saying: &crate::chat::Saying) -> Result<(), Unsaid> {
    use crate::chat::Region;
    let Some(_saying) = bot.chat.by_hand.try_lock() else {
        return Err(Unsaid::Busy);
    };
    if !super::player::logged_in(bot)? {
        return Err(Unsaid::NotLoggedIn);
    }
    match (saying.region, &saying.to) {
        (Region::Zone, _) => chat(bot, Channel::Zone, &saying.text),
        (Region::Party, _) => chat(bot, Channel::Party, &saying.text),
        (Region::Guild, _) => chat(bot, Channel::Guild, &saying.text),
        (Region::Whisper, to) => whisper(bot, to.as_deref().unwrap_or_default(), &saying.text),
    }?;
    Ok(())
}

/// The packets of `text`, or why it can't be sent.
fn chunks(text: &str) -> BotResult<Vec<String>> {
    crate::chat::outgoing(text).map_err(BotError::InvalidArgument)
}

/// Sends the packet of each of `pieces` as soon as the server would take it ([`crate::chat_pace`]):
/// waits on the bot's clock, where Stop ends it. `packet_of` makes each packet as it goes out:
/// the map may change while it waits.
fn send_all(
    bot: &Bot,
    pieces: &[String],
    packet_of: impl Fn(&str) -> BotResult<String>,
) -> BotResult<()> {
    for piece in pieces {
        while let Err(left) = send_now(bot, || packet_of(piece))? {
            bot.control.sleep(left)?;
        }
    }
    Ok(())
}

/// Sends a chat packet if the server would take it now, or answers the least time until then.
/// A script paused or stopped meanwhile still sends it: nobody else's line can go until it's out.
fn send_now(
    bot: &Bot,
    line: impl FnOnce() -> BotResult<String>,
) -> BotResult<Result<(), Duration>> {
    bot.control.check()?;
    let slot = match bot.chat.pace.take(bot.control.now()) {
        Ok(slot) => slot,
        Err(left) => return Ok(Err(left)),
    };
    unbroken(|| {
        let line = line()?;
        let sent = packet(bot, &line, "String");
        // Also after a failure: it may be out.
        slot.sent(bot.control.now());
        sent
    })?;
    Ok(Ok(()))
}

/// The packet that says `piece` in `channel`. Needs a room (logged in).
fn chat_packet(bot: &Bot, channel: Channel, piece: &str) -> BotResult<String> {
    let room = super::map::room_id(bot)?;
    if room <= 0 {
        return Err(BotError::Other("not in a room: log in first".into()));
    }
    Ok(format!("%xt%zm%message%{room}%{piece}%{}%", channel.name()))
}

/// Says `text` in `channel`: `%xt%zm%message%{room}%{text}%{channel}%`, escaped and split as the
/// game client does ([`crate::chat::outgoing`]). Needs a room (logged in). Turu: waits until the
/// server would take it ([`crate::chat_pace`]), up to 10.5 s for a line when others went before.
pub fn chat(bot: &Bot, channel: Channel, text: &str) -> BotResult<()> {
    let pieces = chunks(text)?;
    // Refused now rather than after a wait.
    chat_packet(bot, channel, "")?;
    send_all(bot, &pieces, |piece| chat_packet(bot, channel, piece))
}

/// [`chat`] for a line that's no use late (a fight's call): said now, or not at all (`false`)
/// when the server would drop it. One packet's worth; longer text is an error.
pub fn try_chat(bot: &Bot, channel: Channel, text: &str) -> BotResult<bool> {
    let pieces = chunks(text)?;
    let [piece] = pieces.as_slice() else {
        return Err(BotError::InvalidArgument(format!(
            "the text is too long to say at once: at most {} characters",
            crate::chat::CHUNK
        )));
    };
    Ok(send_now(bot, || chat_packet(bot, channel, piece))?.is_ok())
}

/// `%xt%zm%whisper%1%{message}%{name}%`. Turu: VibeSkua puts the text in the packet as it is;
/// here it's escaped, split and paced as [`chat`]'s, and a name that can't be a player's is
/// refused.
pub fn whisper(bot: &Bot, name: &str, message: &str) -> BotResult<()> {
    let name = name.trim();
    super::packet_field("the name", name)?;
    if !crate::chat::is_name(name) {
        return Err(BotError::InvalidArgument(format!(
            "{name:?} can't be a player's name"
        )));
    }
    send_all(bot, &chunks(message)?, |piece| {
        Ok(format!("%xt%zm%whisper%1%{piece}%{name}%"))
    })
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
        "tryChat" => ok(try_chat(bot, Channel::parse(args.str(0)?)?, args.str(1)?)?),
        _ => Err(BotError::UnknownMethod(format!("send.{name}"))),
    }
}
