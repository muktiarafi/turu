//! `bot.chat`: what the game's chat says to this client (`crate::chat`), for a script that waits
//! for a word from a player. The same lines and cursor as `GET /chat`, from the server's socket
//! only: a script's own `send.clientPacket` never makes one.

use super::{Args, ok};
use crate::Bot;
use crate::error::{BotError, BotResult};
use serde_json::Value;
use std::sync::Arc;

/// How many lines `since` answers when `limit` isn't given.
const LIMIT: usize = 50;

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "end" => ok(bot.chat.end()),
        "since" => {
            let from = u64::try_from(args.i64(0)?).map_err(|_| {
                BotError::InvalidArgument("the line number can't be negative".into())
            })?;
            let limit = if args.is_missing(1) {
                LIMIT
            } else {
                usize::try_from(args.i64(1)?)
                    .ok()
                    .filter(|l| (1..=crate::chat::KEPT).contains(l))
                    .ok_or_else(|| {
                        BotError::InvalidArgument(format!(
                            "limit is from 1 to {}",
                            crate::chat::KEPT
                        ))
                    })?
            };
            ok(bot.chat.read(from, limit, bot.flash.player_packets()))
        }
        _ => Err(BotError::UnknownMethod(format!("chat.{name}"))),
    }
}
