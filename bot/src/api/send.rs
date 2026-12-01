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
