//! `bot.guild`: this character's guild and its members (`crate::guild`), from the server's
//! `updateGuild` packet (or its login's own `initUserData`), so a script can tell a guild member
//! from a stranger.

use super::{Args, ok};
use crate::Bot;
use crate::error::{BotError, BotResult};
use serde_json::Value;
use std::sync::Arc;

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "roster" => ok(bot.guild.roster().into_api(bot.flash.player_packets())),
        // `rankOf(name)`: the member's rank, or null when they aren't one.
        "rankOf" => {
            let roster = bot.guild.roster();
            ok(roster.member(args.str(0)?).map(|m| m.rank))
        }
        _ => Err(BotError::UnknownMethod(format!("guild.{name}"))),
    }
}
