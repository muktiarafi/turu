//! `bot.boosts` (VibeSkua `ScriptBoost`): finds boost items and uses them on a 30 s timer while
//! their boost isn't active.

use super::inventory::{self, Container};
use super::{Args, NameOrId, map, ok, player};
use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::skills::{Worker, nap};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// VibeSkua `BoostType`, in the order the timer uses them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoostType {
    Gold,
    Class,
    Experience,
    Reputation,
}

impl BoostType {
    pub const ALL: [BoostType; 4] = [Self::Gold, Self::Class, Self::Experience, Self::Reputation];

    pub fn parse(name: &str) -> BotResult<Self> {
        Ok(match name {
            "Gold" => Self::Gold,
            "Class" => Self::Class,
            "Experience" => Self::Experience,
            "Reputation" => Self::Reputation,
            other => {
                return Err(BotError::InvalidArgument(format!(
                    "unknown boost type `{other}`"
                )));
            }
        })
    }

    /// The `objData` counter that is above 0 while the boost is active.
    fn counter(self) -> &'static str {
        match self {
            Self::Gold => "iBoostG",
            Self::Class => "iBoostCP",
            Self::Reputation => "iBoostRep",
            Self::Experience => "iBoostXP",
        }
    }

    /// What the boost item's name contains besides "boost", any one of them (VibeSkua
    /// `BoostSearchTerms`).
    fn search(self) -> &'static [&'static str] {
        match self {
            Self::Gold => &["gold"],
            Self::Class => &["class"],
            Self::Reputation => &["rep", "reputation"],
            Self::Experience => &["xp", "exp", "experience"],
        }
    }

    /// VibeSkua `IsMatchingBoost`: the name has "boost" and one of [`Self::search`]'s terms,
    /// ignoring case. Boosts are misc items too, not only ServerUse ones, so the category isn't
    /// checked.
    pub fn matches(self, name: &str) -> bool {
        let name = name.to_lowercase();
        name.contains("boost") && self.search().iter().any(|term| name.contains(term))
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Which boosts to use, their item IDs and the timer.
#[derive(Default)]
pub struct BoostRunner {
    use_boost: [AtomicBool; 4],
    ids: [AtomicI64; 4],
    worker: Worker,
}

impl BoostRunner {
    /// VibeSkua `Boosts.Enabled`: the timer runs.
    pub fn enabled(&self) -> bool {
        self.worker.running()
    }

    /// `UseGoldBoost`, `UseClassBoost`, ...
    pub fn uses(&self, boost: BoostType) -> bool {
        self.use_boost[boost.index()].load(Ordering::Relaxed)
    }

    pub fn set_uses(&self, boost: BoostType, value: bool) {
        self.use_boost[boost.index()].store(value, Ordering::Relaxed);
    }

    /// `GoldBoostID`, `ClassBoostID`, ...
    pub fn id(&self, boost: BoostType) -> i64 {
        self.ids[boost.index()].load(Ordering::Relaxed)
    }

    pub fn set_id(&self, boost: BoostType, id: i64) {
        self.ids[boost.index()].store(id, Ordering::Relaxed);
    }

    /// Starts the timer: uses the boosts at once, then every 30 s.
    pub fn start(&self, bot: &Arc<Bot>) {
        let weak = Arc::downgrade(bot);
        self.worker.start(&bot.control, "Boosts", move |cancel| {
            boost_loop(&weak, cancel)
        });
    }

    /// Stops the timer (waits up to 200 ms for it).
    pub fn stop(&self) {
        self.worker.stop(Duration::from_millis(200));
    }

    /// When a script ends: stops the timer and turns every boost off. (VibeSkua keeps both
    /// until a script turns them off, so a stopped script would leave the timer using boosts.)
    pub fn reset(&self) {
        self.stop();
        for boost in BoostType::ALL {
            self.set_uses(boost, false);
        }
    }
}

fn boost_loop(weak: &Weak<Bot>, cancel: &AtomicBool) {
    loop {
        let Some(bot) = weak.upgrade() else { return };
        match poll(&bot, cancel) {
            Ok(true) => {}
            Ok(false) | Err(BotError::Stopped) => return,
            Err(e) => tracing::debug!("Error in boost handler: {e}"),
        }
        match nap(&bot, 30_000, cancel) {
            Ok(true) => {}
            _ => return,
        }
    }
}

/// One pass of VibeSkua `PollBoosts`: uses each wanted boost that isn't active, 1 s apart.
/// `Ok(false)` when cancelled.
fn poll(bot: &Bot, cancel: &AtomicBool) -> BotResult<bool> {
    for boost in BoostType::ALL {
        let id = bot.boosts.id(boost);
        if !bot.boosts.uses(boost) || id == 0 || is_active(bot, boost)? {
            continue;
        }
        use_boost(bot, id)?;
        if !nap(bot, 1000, cancel)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// VibeSkua `IsBoostActive`.
pub fn is_active(bot: &Bot, boost: BoostType) -> BotResult<bool> {
    let path = format!("world.myAvatar.objData.{}", boost.counter());
    Ok(bot.flash.get_or::<f64>(&path, 0.0)? > 0.0)
}

/// VibeSkua `UseBoost`: uses the boost item `id`.
pub fn use_boost(bot: &Bot, id: i64) -> BotResult<()> {
    let room = map::room_id(bot)?;
    bot.flash
        .send_packet(&format!("%xt%zm%serverUseItem%{room}%+%{id}%"))
}

/// VibeSkua `GetBoostID`: the ID of the first boost item of `boost` in the inventory (its name
/// has "boost" and one of the boost's terms, any category), else, with `search_bank`, in the
/// bank, moved to the inventory. 0 when there is none, or when the bank item couldn't be moved
/// (a boost that can't be used from the inventory is never set).
pub fn get_boost_id(bot: &Bot, boost: BoostType, search_bank: bool) -> BotResult<i64> {
    if !player::logged_in(bot)? {
        return Ok(0);
    }
    let find = |container| -> BotResult<i64> {
        Ok(inventory::items(bot, container)?
            .iter()
            .find(|i| boost.matches(&i.name))
            .map_or(0, |i| i.id))
    };
    let id = find(Container::Inventory)?;
    if id != 0 || !search_bank {
        return Ok(id);
    }
    if !bot.state.lock().bank_loaded {
        inventory::bank_load(bot, true)?;
    }
    let id = find(Container::Bank)?;
    if id == 0 {
        return Ok(0);
    }
    Ok(
        if inventory::bank_ensure_to_inventory(bot, NameOrId::Id(id), false)? {
            id
        } else {
            0
        },
    )
}

/// VibeSkua `SetAllBoostsIDs(searchBank)`: sets each boost's ID to the item
/// [`get_boost_id`] finds (0 when there is none), in C#'s order.
pub fn set_all_ids(bot: &Bot, search_bank: bool) -> BotResult<()> {
    for boost in [
        BoostType::Class,
        BoostType::Gold,
        BoostType::Experience,
        BoostType::Reputation,
    ] {
        let id = get_boost_id(bot, boost, search_bank)?;
        bot.boosts.set_id(boost, id);
    }
    Ok(())
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    let boosts = &bot.boosts;
    match name {
        "enabled" => ok(boosts.enabled()),
        "start" => {
            boosts.start(bot);
            ok(())
        }
        "stop" => {
            boosts.stop();
            ok(())
        }
        "uses" => ok(boosts.uses(BoostType::parse(args.str(0)?)?)),
        "setUses" => {
            boosts.set_uses(BoostType::parse(args.str(0)?)?, args.bool_or(1, false));
            ok(())
        }
        "id" => ok(boosts.id(BoostType::parse(args.str(0)?)?)),
        "setId" => {
            boosts.set_id(BoostType::parse(args.str(0)?)?, args.i64(1)?);
            ok(())
        }
        "isActive" => ok(is_active(bot, BoostType::parse(args.str(0)?)?)?),
        "useBoost" => {
            use_boost(bot, args.i64(0)?)?;
            ok(())
        }
        "getBoostId" => ok(get_boost_id(
            bot,
            BoostType::parse(args.str(0)?)?,
            args.bool_or(1, true),
        )?),
        "setAllIds" => {
            set_all_ids(bot, args.bool_or(0, true))?;
            ok(())
        }
        _ => Err(BotError::UnknownMethod(format!("boosts.{name}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::BoostType;

    #[test]
    fn boost_names_match_any_term() {
        assert!(BoostType::Experience.matches("Experience Boost! (1 hr)"));
        assert!(BoostType::Experience.matches("Daily EXP Boost"));
        assert!(BoostType::Reputation.matches("REPUTATION Boost! (20 min)"));
        assert!(BoostType::Gold.matches("Gold Boost! (1 hr)"));
        assert!(!BoostType::Gold.matches("Gold Voucher 100k"));
        assert!(!BoostType::Class.matches("Experience Boost! (1 hr)"));
    }
}
