//! `bot.wait` (VibeSkua `IScriptWait`, `ScriptWait.cs`).
//!
//! A `timeout` counts tries: each try sleeps [`WAIT_SLEEP`] ms (or the given override), so
//! `10` is about a second. `timeout <= 0` waits forever (until Stop).

use super::{Args, NameOrId, ok};
use crate::Bot;
use crate::api::inventory::{self, Container};
use crate::api::{monsters, player, quests};
use crate::control::Topics;
use crate::error::{BotError, BotResult};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// VibeSkua `WAIT_SLEEP`.
pub const WAIT_SLEEP: u64 = 100;

/// VibeSkua `ForTrue(predicate, loopFunction, timeout, sleepOverride)`.
///
/// Errors of `predicate` other than Stop count as false (VibeSkua `SafeEvaluate`). Returns
/// false after `timeout` tries; true when the predicate holds or the script is stopping
/// off the script thread (on it, Stop fails with [`BotError::Stopped`]).
pub fn for_true(
    bot: &Bot,
    predicate: impl FnMut() -> BotResult<bool>,
    loop_fn: Option<&mut dyn FnMut() -> BotResult<()>>,
    timeout: i64,
    sleep_ms: u64,
) -> BotResult<bool> {
    for_true_on(bot, Topics::NONE, predicate, loop_fn, timeout, sleep_ms)
}

/// [`for_true`] that also looks again as soon as one of `wake` fires (docs/HOST_SWF_PROPOSAL.md
/// M5): the answer is still the predicate's, read from the game, and a try still ends every
/// `sleep_ms`, so a wait that times out lasts as long as [`for_true`]'s.
pub fn for_true_on(
    bot: &Bot,
    wake: Topics,
    mut predicate: impl FnMut() -> BotResult<bool>,
    mut loop_fn: Option<&mut dyn FnMut() -> BotResult<()>>,
    timeout: i64,
    sleep_ms: u64,
) -> BotResult<bool> {
    let mut counter = 0;
    // When the current try ends: a wake looks early, but tries keep their pace, so events
    // however frequent can't hold off the timeout.
    let mut try_ends = bot.control.now() + Duration::from_millis(sleep_ms);
    loop {
        bot.control.check()?;
        // Before looking: what fires from here on wakes the sleep below.
        let mark = bot.control.mark();
        if safe(predicate())? || bot.should_exit() {
            return Ok(true);
        }
        if timeout > 0 && counter >= timeout {
            return Ok(false);
        }
        if let Some(f) = loop_fn.as_mut() {
            swallow(f())?;
        }
        if wake == Topics::NONE {
            bot.sleep(sleep_ms)?;
            counter += 1;
        } else {
            bot.sleep_until(try_ends, wake, &mark)?;
            let now = bot.control.now();
            if now >= try_ends {
                counter += 1;
                try_ends = now + Duration::from_millis(sleep_ms);
            }
        }
    }
}

/// [`for_true`] without a loop function, sleeping [`WAIT_SLEEP`].
pub fn until(
    bot: &Bot,
    predicate: impl FnMut() -> BotResult<bool>,
    timeout: i64,
) -> BotResult<bool> {
    for_true(bot, predicate, None, timeout, WAIT_SLEEP)
}

/// [`until`] that also looks again when one of `wake` fires.
pub fn until_on(
    bot: &Bot,
    wake: Topics,
    predicate: impl FnMut() -> BotResult<bool>,
    timeout: i64,
) -> BotResult<bool> {
    for_true_on(bot, wake, predicate, None, timeout, WAIT_SLEEP)
}

/// Runs a named wait and records how it went in the perf log (`waits:`).
fn timed(bot: &Bot, name: &'static str, wait: impl FnOnce() -> BotResult<bool>) -> BotResult<bool> {
    let started = bot.control.now();
    let result = wait();
    if let Ok(done) = result {
        bot.flash
            .perf()
            .record_wait(name, bot.control.now().since(started), done);
    }
    result
}

/// A predicate's error is false, except Stop.
pub(crate) fn safe(result: BotResult<bool>) -> BotResult<bool> {
    match result {
        Ok(v) => Ok(v),
        Err(BotError::Stopped) => Err(BotError::Stopped),
        Err(e) => {
            tracing::trace!("wait predicate failed: {e}");
            Ok(false)
        }
    }
}

/// Ignores an error, except Stop (VibeSkua swallows exceptions of handlers and loops).
pub(crate) fn swallow<T>(result: BotResult<T>) -> BotResult<()> {
    match result {
        Ok(_) => Ok(()),
        Err(BotError::Stopped) => Err(BotError::Stopped),
        Err(e) => {
            tracing::debug!("ignored error: {e}");
            Ok(())
        }
    }
}

/// `world.lock.<action>` entry (VibeSkua `IsActionAvailable` / `ForActionCooldown`).
#[derive(serde::Deserialize)]
struct ActionLock {
    #[serde(default, deserialize_with = "crate::models::lenient_i64")]
    ts: i64,
    #[serde(default, deserialize_with = "crate::models::lenient_i64")]
    cd: i64,
}

/// Current Unix epoch time in milliseconds, honouring the bot's virtual clock in tests.
fn now_unix_ms(bot: &Bot) -> i64 {
    if bot.control.is_virtual() {
        bot.control.unix_ms() as i64
    } else {
        chrono::Utc::now().timestamp_millis()
    }
}

/// Reads `world.lock.<action>` when the player is playing; `None` when not playing or absent.
fn read_action_lock(bot: &Bot, action: &str) -> BotResult<Option<ActionLock>> {
    if !player::playing(bot)? {
        return Ok(None);
    }
    bot.flash
        .get_opt::<ActionLock>(&format!("world.lock.{action}"))
}

/// `world.lock.<action>` allows the action now: `now - ts >= cd` (VibeSkua `IsActionAvailable`).
pub fn is_action_available(bot: &Bot, action: &str) -> BotResult<bool> {
    let Some(lock) = read_action_lock(bot, action)? else {
        return Ok(false);
    };
    let now = now_unix_ms(bot);
    Ok(lock.cd <= 0 || now.saturating_sub(lock.ts) >= lock.cd)
}

/// VibeSkua `ForActionCooldown(action, 40)`. Lock names: `loadShop`, `equipItem`, `buyItem`,
/// `sellItem`, `getMapItem`, `tryQuestComplete`, `acceptQuest`, `rest`, `tfer`, ...
///
/// Sleeps for the remaining cooldown (`ts + cd - now`) instead of polling every 100 ms, then
/// re-reads `world.lock.<action>` at wake to confirm (e.g. if the game reset `ts`).
pub fn for_action_cooldown(bot: &Bot, action: &str, timeout: i64) -> BotResult<bool> {
    timed(bot, "forActionCooldown", || {
        let budget_ms = (timeout > 0).then(|| (timeout as u64).saturating_mul(WAIT_SLEEP));
        let mut slept_ms: u64 = 0;
        loop {
            bot.control.check()?;
            let lock = match read_action_lock(bot, action) {
                Ok(lock) => lock,
                Err(BotError::Stopped) => return Err(BotError::Stopped),
                Err(e) => {
                    tracing::trace!("wait forActionCooldown read failed: {e}");
                    None
                }
            };
            if bot.should_exit() {
                return Ok(true);
            }
            let remaining_ms = if let Some(lock) = lock {
                let now_ms = now_unix_ms(bot);
                if lock.cd <= 0 || now_ms.saturating_sub(lock.ts) >= lock.cd {
                    return Ok(true);
                }
                let rem = lock.ts.saturating_add(lock.cd).saturating_sub(now_ms);
                if rem <= 0 {
                    return Ok(true);
                }
                Some(rem as u64)
            } else {
                None
            };
            let sleep_ms = match budget_ms {
                Some(budget) => {
                    if slept_ms >= budget {
                        return Ok(false);
                    }
                    let budget_left = budget - slept_ms;
                    remaining_ms.unwrap_or(WAIT_SLEEP).min(budget_left).max(1)
                }
                None => remaining_ms.unwrap_or(WAIT_SLEEP).max(1),
            };
            bot.sleep(sleep_ms)?;
            slept_ms = slept_ms.saturating_add(sleep_ms);
        }
    })
}

/// VibeSkua `ForMapLoad(name, 20)`: the map name matches, then the map finished loading.
pub fn for_map_load(bot: &Bot, name: &str, timeout: i64) -> BotResult<bool> {
    timed(bot, "forMapLoad", || {
        let clean = name.split('-').next().unwrap_or_default().to_lowercase();
        // turu.swf's `mapLoaded` (and a login or logout) wakes both halves at once.
        let wake = Topics::MAP | Topics::SESSION;
        let named = until_on(
            bot,
            wake,
            || Ok(super::map::name(bot)?.eq_ignore_ascii_case(&clean)),
            timeout,
        )?;
        Ok(named
            && until_on(
                bot,
                wake,
                || Ok(!player::playing(bot)? || super::map::loaded(bot)?),
                timeout,
            )?)
    })
}

/// VibeSkua `ForCellChange(name)`: 25 tries.
pub fn for_cell_change(bot: &Bot, cell: &str) -> BotResult<bool> {
    timed(bot, "forCellChange", || {
        until_on(
            bot,
            Topics::CELL | Topics::SESSION,
            || Ok(!player::playing(bot)? || player::cell(bot)?.eq_ignore_ascii_case(cell)),
            (WAIT_SLEEP / 4) as i64,
        )
    })
}

pub fn for_combat_exit(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forCombatExit", || {
        until_on(
            bot,
            Topics::SELF | Topics::SESSION,
            || Ok(!player::playing(bot)? || !player::in_combat(bot)?),
            timeout,
        )
    })
}

/// VibeSkua `ForMonsterDeath(-1)`: until there's no target, untargeting yourself every 20 ms.
pub fn for_monster_death(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forMonsterDeath", || {
        let mut untarget = || super::combat::untarget_self(bot);
        for_true_on(
            bot,
            Topics::COMBAT | Topics::MONSTERS | Topics::SELF | Topics::SESSION,
            || Ok(!player::playing(bot)? || !player::has_target(bot)?),
            Some(&mut untarget),
            timeout,
            WAIT_SLEEP / 5,
        )
    })
}

pub fn for_monster_spawn(bot: &Bot, monster: NameOrId, timeout: i64) -> BotResult<bool> {
    timed(bot, "forMonsterSpawn", || {
        until_on(
            bot,
            Topics::MONSTERS | Topics::MAP | Topics::SESSION,
            || Ok(!player::playing(bot)? || monsters::exists(bot, monster)?),
            timeout,
        )
    })
}

pub fn for_fully_rested(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forFullyRested", || {
        until_on(
            bot,
            Topics::SELF | Topics::SESSION,
            || {
                Ok(!player::playing(bot)?
                    || (player::health(bot)? >= player::max_health(bot)?
                        && player::mana(bot)? >= player::max_mana(bot)?))
            },
            timeout,
        )
    })
}

/// Until the item is in the drop stack.
///
/// The drop stack is checked before `Playing` (VibeSkua checks `Playing` first): it's ours, so
/// a drop that's there costs no call to the game.
pub fn for_drop(bot: &Bot, item: NameOrId, timeout: i64) -> BotResult<bool> {
    timed(bot, "forDrop", || {
        until_on(
            bot,
            Topics::DROPS | Topics::SESSION,
            || Ok(bot.state.lock().drop_exists(item) || !player::playing(bot)?),
            timeout,
        )
    })
}

/// Until the item left the drop stack.
///
/// The drop stack is checked before `Playing`, as in [`for_drop`]: the pickup loop waits on
/// every listed item, dropped or not, which read `Playing` (three calls to the game) for each.
pub fn for_pickup(bot: &Bot, item: NameOrId, timeout: i64) -> BotResult<bool> {
    timed(bot, "forPickup", || {
        until_on(
            bot,
            Topics::DROPS | Topics::SESSION,
            || Ok(!bot.state.lock().drop_exists(item) || !player::playing(bot)?),
            timeout,
        )
    })
}

/// VibeSkua `ForItemEquip`: by ID, until it's equipped; by name, until it's equipped or gone.
pub fn for_item_equip(bot: &Bot, item: NameOrId, timeout: i64) -> BotResult<bool> {
    timed(bot, "forItemEquip", || {
        until_on(
            bot,
            Topics::ITEMS | Topics::SESSION,
            || {
                if !player::playing(bot)? {
                    return Ok(true);
                }
                let items = inventory::items(bot, Container::Inventory)?;
                Ok(match item {
                    NameOrId::Id(id) => items.iter().any(|i| i.id == id && i.equipped),
                    NameOrId::Name(name) => items
                        .iter()
                        .find(|i| i.name_is(name))
                        .is_none_or(|i| i.equipped),
                })
            },
            timeout,
        )
    })
}

/// Waits for a one-shot signal set by a packet (VibeSkua `AutoResetEvent.WaitOne`), polling
/// every 20 ms so Stop works.
fn for_signal(
    bot: &Bot,
    timeout: i64,
    take: impl Fn(&mut crate::state::Signals) -> &mut bool,
) -> BotResult<bool> {
    // The timeout is the script's: a huge one waits "forever" rather than overflowing.
    let ms = (timeout.max(0) as u64).saturating_mul(WAIT_SLEEP);
    let deadline = bot.control.now() + Duration::from_millis(ms);
    loop {
        // Before the flag: a packet between the look and the sleep still wakes it.
        let mark = bot.control.mark();
        {
            let mut state = bot.state.lock();
            let flag = take(&mut state.signals);
            if *flag {
                *flag = false;
                return Ok(true);
            }
        }
        if bot.control.now() >= deadline {
            return Ok(false);
        }
        // As VibeSkua's `AutoResetEvent.WaitOne`: asleep until the packet's signal.
        bot.sleep_until(deadline, Topics::SIGNALS, &mark)?;
    }
}

/// Until a `buyItem` packet with `bitSuccess` arrives.
pub fn for_item_buy(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forItemBuy", || {
        for_signal(bot, timeout, |s| &mut s.item_bought)
    })
}

/// Until a `sellItem` packet arrives.
pub fn for_item_sell(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forItemSell", || {
        for_signal(bot, timeout, |s| &mut s.item_sold)
    })
}

/// Until a `loadBank` packet arrives.
pub fn for_bank_load(bot: &Bot, timeout: i64) -> BotResult<bool> {
    timed(bot, "forBankLoad", || {
        for_signal(bot, timeout, |s| &mut s.bank_loaded)
    })
}

pub fn for_quest_accept(bot: &Bot, id: i64, timeout: i64) -> BotResult<bool> {
    timed(bot, "forQuestAccept", || {
        for_true_on(
            bot,
            Topics::QUESTS | Topics::SESSION,
            || Ok(!player::playing(bot)? || quests::is_in_progress(bot, id)?),
            None,
            timeout,
            WAIT_SLEEP / 2,
        )
    })
}

pub fn for_quest_complete(bot: &Bot, id: i64, timeout: i64) -> BotResult<bool> {
    timed(bot, "forQuestComplete", || {
        for_true_on(
            bot,
            Topics::QUESTS | Topics::SESSION,
            || Ok(!player::playing(bot)? || !quests::client_in_progress(bot, id)?),
            None,
            timeout,
            WAIT_SLEEP / 2,
        )
    })
}

/// VibeSkua `ForPlayerPosition(x, y, 10)`.
pub fn for_player_position(bot: &Bot, x: i64, y: i64, timeout: i64) -> BotResult<bool> {
    timed(bot, "forPlayerPosition", || {
        until_on(
            bot,
            Topics::ARRIVED | Topics::SESSION,
            || {
                Ok(!player::playing(bot)?
                    || (player::x(bot)?.round() as i64 == x && player::y(bot)?.round() as i64 == y))
            },
            timeout,
        )
    })
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "forActionCooldown" => ok(for_action_cooldown(bot, args.str(0)?, args.i64_or(1, 40))?),
        "forMapLoad" => ok(for_map_load(bot, args.str(0)?, args.i64_or(1, 20))?),
        "forCellChange" => ok(for_cell_change(bot, args.str(0)?)?),
        "forCombatExit" => ok(for_combat_exit(bot, args.i64_or(0, 10))?),
        "forMonsterSpawn" => ok(for_monster_spawn(
            bot,
            args.name_or_id(0)?,
            args.i64_or(1, 10),
        )?),
        "forMonsterDeath" => ok(for_monster_death(bot, args.i64_or(0, -1))?),
        "forDrop" => ok(for_drop(bot, args.name_or_id(0)?, args.i64_or(1, 10))?),
        "forPickup" => ok(for_pickup(bot, args.name_or_id(0)?, args.i64_or(1, 10))?),
        "forItemEquip" => ok(for_item_equip(
            bot,
            args.name_or_id(0)?,
            args.i64_or(1, 10),
        )?),
        "forItemBuy" => ok(for_item_buy(bot, args.i64_or(0, 10))?),
        "forItemSell" => ok(for_item_sell(bot, args.i64_or(0, 10))?),
        "forQuestAccept" => ok(for_quest_accept(bot, args.i64(0)?, args.i64_or(1, 14))?),
        "forQuestComplete" => ok(for_quest_complete(bot, args.i64(0)?, args.i64_or(1, 10))?),
        "forBankLoad" => ok(for_bank_load(bot, args.i64_or(0, 20))?),
        "forFullyRested" => ok(for_fully_rested(bot, args.i64_or(0, -1))?),
        _ => Err(BotError::UnknownMethod(format!("wait.{name}"))),
    }
}
