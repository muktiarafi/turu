//! `bot.combat` (VibeSkua `IScriptCombat`, `ScriptCombat.cs`) and its counter-attack pause
//! (`EnableCounterHandler`, `StopAttacking`).

use super::{Args, NameOrId, map, ok, player, wait};
use crate::Bot;
use crate::counter_attack::{Change, Counters};
use crate::error::{BotError, BotResult};
use crate::events::Work;
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// VibeSkua's counter-attack flags (`ScriptCombat`, `ScriptSkill._counterAttack`,
/// `UltraBossHelper`). Packet handlers change them, so they're atomics, never a Flash call.
#[derive(Default)]
pub struct CombatState {
    /// VibeSkua `Combat.EnableCounterHandler`: on a counter attack, stop attacking and
    /// attack the same target again once it faded.
    pub(crate) counter_handler: AtomicBool,
    /// VibeSkua `Combat.StopAttacking` as a script sets it: `attack` cancels the target instead,
    /// and the skill timer waits (up to 10 s) for a counter attack to fade.
    by_hand: AtomicBool,
    /// Auto Attack or Auto Hunt runs, Butler follows: their own settings say whether counter
    /// attacks stop them ([`handles_counters`]).
    auto_fights: AtomicBool,
    butler_fights: AtomicBool,
    /// The room's counter attacks, and whether one holds the attacks now.
    counters: Mutex<Pause>,
    /// VibeSkua `UltraBossHelper.IsCounterAttackEnabled`.
    pub(crate) helper_enabled: AtomicBool,
    /// VibeSkua `UltraBossHelper.IsCounterAttackActive` (C# never sets it to true).
    pub(crate) helper_active: AtomicBool,
    /// VibeSkua `ScriptSkill._counterAttack` (an `AutoResetEvent`): set when one faded,
    /// consumed by the skill timer's wait.
    faded: AtomicBool,
}

#[derive(Default)]
struct Pause {
    room: Counters,
    /// A counter attack holds the attacks: the target was dropped, to be attacked again.
    on: bool,
    /// The target's map ID saved when the pause began (VibeSkua `ScriptCombat._target`).
    target: Option<i64>,
    /// Which pause this is: the work thread does nothing for an earlier one.
    number: u64,
}

impl Pause {
    /// Whoever fought stopped: nothing is attacked again when this pause ends, nor by work
    /// already posted.
    fn forget_target(&mut self) {
        self.number += 1;
        self.target = None;
    }

    /// You're somewhere else, or someone else fights: a counter attack is a new pause.
    fn moved(&mut self) {
        self.on = false;
        self.forget_target();
    }
}

/// Who fights without a script, each with an anti-counter setting of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fighter {
    Auto,
    Butler,
}

impl CombatState {
    /// Takes the "counter attack faded" signal (true once per fade).
    pub(crate) fn take_faded(&self) -> bool {
        self.faded.swap(false, Ordering::AcqRel)
    }

    /// Whether a script stopped the attacks itself (`stopAttacking = true`).
    pub(crate) fn stopped_by_hand(&self) -> bool {
        self.by_hand.load(Ordering::Relaxed)
    }

    /// Ends a stop set by hand.
    pub(crate) fn end_stop_by_hand(&self) {
        self.by_hand.store(false, Ordering::Relaxed);
    }
}

/// Whether counter attacks stop the attacks: Auto's or Butler's setting while they fight, else
/// what the scripts set (`EnableCounterHandler`, which stays on after a script, as in VibeSkua).
fn handles_counters(bot: &Bot) -> bool {
    let state = &bot.combat;
    let auto = state
        .auto_fights
        .load(Ordering::Relaxed)
        .then(|| bot.settings.read().auto_anti_counter);
    // A script in this client suspends Butler.
    let butler = (state.butler_fights.load(Ordering::Relaxed) && !bot.scripts.is_running())
        .then(|| bot.butler.anti_counter());
    match (auto, butler) {
        (None, None) => state.counter_handler.load(Ordering::Relaxed),
        (auto, butler) => auto == Some(true) || butler == Some(true),
    }
}

/// Takes a change of the room's counter attacks in, then stops or resumes the attacks if that
/// changed whether one holds them. `change` is told whether a counter that held them just ran out,
/// and answers whether the attacks may resume on the target they dropped: only a counter that
/// ended or ran out does that, not one you left, nor a monster that died. Answers `change`'s
/// answer and whether a counter holds the attacks now.
fn update<R>(bot: &Bot, change: impl FnOnce(&mut Pause, bool) -> (R, bool)) -> (R, bool) {
    let handled = handles_counters(bot);
    let now = bot.control.now();
    let mut pause = bot.combat.counters.lock();
    let ran_out = pause.room.expire(now);
    let (answer, resume) = change(&mut pause, ran_out);
    let on = handled && pause.room.any_here();
    if on != pause.on {
        pause.on = on;
        if on {
            // A target still saved is the last pause's, about to be attacked again: kept for
            // this one's end.
            pause.number += 1;
        } else if !(handled && resume) {
            pause.forget_target();
            return (answer, on);
        }
        bot.events.post(Work::CounterAttack {
            faded: !on,
            pause: pause.number,
        });
    }
    (answer, on)
}

/// VibeSkua `Combat.StopAttacking`: a script stopped the attacks, or a counter attack holds them.
pub fn stop_attacking(bot: &Bot) -> bool {
    counter_holds(bot) || bot.combat.stopped_by_hand()
}

/// Whether a counter attack holds the attacks now (its deadline is looked at here).
pub(crate) fn counter_holds(bot: &Bot) -> bool {
    update(bot, |_, ran_out| ((), ran_out)).1
}

/// Whoever fought stopped fighting: a counter attack's end mustn't attack its target again.
pub(crate) fn forget_target(bot: &Bot) {
    bot.combat.counters.lock().forget_target();
}

/// A script ended (VibeSkua `ScriptCombat.ScriptStopped`; the counter handler stays on). Turu: a
/// counter attack still going on holds whoever fights next.
pub(crate) fn script_ended(bot: &Bot) {
    bot.combat.end_stop_by_hand();
    forget_target(bot);
}

/// You left the game: its room's counter attacks are gone.
pub(crate) fn left_game(bot: &Bot) {
    update(bot, |pause, _| {
        pause.moved();
        pause.room = Counters::default();
        ((), false)
    });
}

/// `StopAttacking = stop`. Clearing it ends the wait for the counters going on too.
pub fn set_stop_attacking(bot: &Bot, stop: bool) {
    if stop {
        // Turu: an older counter attack's end mustn't end this stop at once.
        if !bot.combat.by_hand.swap(true, Ordering::Relaxed) {
            bot.combat.take_faded();
        }
    } else {
        bot.combat.end_stop_by_hand();
        update(bot, |pause, _| (pause.room.dismiss(), false));
    }
}

/// You died (VibeSkua `ScriptCombat.PlayerDead`): nothing holds you, nor is attacked again.
pub(crate) fn player_died(bot: &Bot) {
    bot.combat.end_stop_by_hand();
    update(bot, |pause, _| {
        pause.forget_target();
        (pause.room.dismiss(), false)
    });
}

/// `fighter` starts or stops fighting: its anti-counter setting applies meanwhile.
pub(crate) fn set_fighting(bot: &Bot, fighter: Fighter, fights: bool) {
    let flag = match fighter {
        Fighter::Auto => &bot.combat.auto_fights,
        Fighter::Butler => &bot.combat.butler_fights,
    };
    if flag.swap(fights, Ordering::Relaxed) == fights {
        return;
    }
    // A running script suspended Butler: the target saved is the script's.
    let mine = fighter == Fighter::Auto || !bot.scripts.is_running();
    update(bot, |pause, _| {
        if fights {
            // A pause a script left on begins again, to drop the target of now, not its own.
            pause.moved();
        } else if mine {
            pause.forget_target();
        }
        ((), false)
    });
}

/// A `moveToArea` packet: another room, which may have a counter attack going on.
pub(crate) fn on_room(bot: &Bot, data: &Value, me: Option<&str>) {
    let now = bot.control.now();
    update(bot, |pause, _| {
        pause.moved();
        (pause.room.on_room(data, me, now), false)
    });
}

/// Your cell changed.
pub(crate) fn on_cell(bot: &Bot, cell: &str) {
    update(bot, |pause, _| {
        if pause.room.on_cell(cell) {
            pause.moved();
        }
        ((), false)
    });
}

/// VibeSkua `ScriptCombat.CounterAttack` and `ScriptSkill.CounterAttack`, from a packet.
/// Runs on the player's thread: the Flash part (saving the target, cancelling it, attacking
/// it again) is posted to the bot's work thread.
pub(crate) fn on_counter_attack(bot: &Bot, change: &Change) {
    let now = bot.control.now();
    let ends = matches!(change, Change::Faded(_));
    let died = matches!(change, Change::Died(_));
    let (here, _) = update(bot, |pause, ran_out| {
        if let Change::Died(id) = change
            && pause.target == Some(*id)
        {
            pause.forget_target();
        }
        let here = pause.room.apply(change, now);
        (here, (here && ends) || (ran_out && !died))
    });
    if !here {
        return;
    }
    match change {
        // Turu: VibeSkua keeps the last end's signal, which cut the next counter's wait short.
        Change::Warned(..) | Change::Started(..) => {
            bot.combat.take_faded();
        }
        Change::Faded(_) => {
            bot.combat.faded.store(true, Ordering::Release);
            if handles_counters(bot) {
                bot.combat.end_stop_by_hand();
            }
        }
        Change::Died(_) => {}
    }
}

/// The work thread's half of [`update`], for the pause of that `number`.
pub(crate) fn counter_attack_work(bot: &Bot, faded: bool, number: u64) -> BotResult<()> {
    let counters = &bot.combat.counters;
    if faded {
        let target = {
            let mut pause = counters.lock();
            if pause.number == number {
                pause.target.take()
            } else {
                None
            }
        };
        if let Some(id) = target {
            attack(bot, NameOrId::Id(id))?;
        }
        return Ok(());
    }
    let holds = |pause: &Pause| pause.on && pause.number == number;
    if !holds(&counters.lock()) {
        return Ok(());
    }
    let target = player::target(bot)?.map(|m| m.map_id);
    {
        // It may have ended during the call: then the target of now isn't this pause's to drop.
        let mut pause = counters.lock();
        if !holds(&pause) {
            return Ok(());
        }
        pause.target = target.or(pause.target);
    }
    cancel_auto_attack(bot)?;
    cancel_target(bot)
}

/// VibeSkua `UltraBossHelper.EnableCounterAttack` / `DisableCounterAttack`.
pub fn set_counter_attack(bot: &Bot, enabled: bool) {
    let state = &bot.combat;
    if state.helper_enabled.swap(enabled, Ordering::Relaxed) == enabled {
        return;
    }
    if !enabled {
        state.helper_active.store(false, Ordering::Relaxed);
    }
    state.counter_handler.store(enabled, Ordering::Relaxed);
}

/// VibeSkua `UltraBossHelper.SetAttacksStopped`.
pub fn set_attacks_stopped(bot: &Bot, stop: bool) {
    set_stop_attacking(bot, stop);
    if !stop {
        bot.combat.helper_active.store(false, Ordering::Relaxed);
    }
}

/// Targets and approaches a monster in your cell: `attackMonsterName` (case-insensitive
/// substring, `*` for any; alive and lowest HP first) or `attackMonsterID` (map or
/// monster ID). False when there's no such monster, or while attacks are stopped (then it
/// cancels the target, as VibeSkua does).
pub fn attack(bot: &Bot, monster: NameOrId) -> BotResult<bool> {
    if stop_attacking(bot) {
        cancel_target(bot)?;
        return Ok(false);
    }
    match monster {
        NameOrId::Name(name) => bot.flash.call_bool("attackMonsterName", vec![name.into()]),
        NameOrId::Id(id) => bot.flash.call_bool("attackMonsterID", vec![id.into()]),
    }
}

/// `attackPlayer(name)`: targets and approaches a player in your cell.
pub fn attack_player(bot: &Bot, name: &str) -> BotResult<bool> {
    bot.flash.call_bool("attackPlayer", vec![name.into()])
}

pub fn approach_target(bot: &Bot) -> BotResult<()> {
    bot.flash.call_game_function("world.approachTarget", vec![])
}

pub fn cancel_target(bot: &Bot) -> BotResult<()> {
    bot.flash.call_game_function("world.cancelTarget", vec![])
}

pub fn cancel_auto_attack(bot: &Bot) -> BotResult<()> {
    bot.flash
        .call_game_function("world.cancelAutoAttack", vec![])
}

/// `untargetSelf`: drops the target if it's yourself.
pub fn untarget_self(bot: &Bot) -> BotResult<()> {
    bot.flash.call("untargetSelf", vec![])?;
    Ok(())
}

/// VibeSkua `Exit`: unless idle, cancels the attack and target, jumps in place twice and
/// waits for the combat to end.
pub fn exit(bot: &Bot) -> BotResult<()> {
    if player::state(bot)? == 1 {
        return Ok(());
    }
    cancel_auto_attack(bot)?;
    cancel_target(bot)?;
    let (cell, pad) = (player::cell(bot)?, player::pad(bot)?);
    map::jump(bot, &cell, &pad, true, false)?;
    bot.sleep(300)?;
    map::jump(bot, &cell, &pad, true, false)?;
    wait::for_combat_exit(bot, 10)?;
    Ok(())
}

pub fn dispatch(bot: &Arc<Bot>, name: &str, args: Args) -> BotResult<Value> {
    match name {
        "attack" => ok(attack(bot, args.name_or_id(0)?)?),
        "attackPlayer" => ok(attack_player(bot, args.str(0)?)?),
        "approachTarget" => ok(approach_target(bot)?),
        "cancelTarget" => ok(cancel_target(bot)?),
        "cancelAutoAttack" => ok(cancel_auto_attack(bot)?),
        "untargetSelf" => ok(untarget_self(bot)?),
        "exit" => ok(exit(bot)?),
        "stopAttacking" => ok(stop_attacking(bot)),
        "setStopAttacking" => {
            set_stop_attacking(bot, args.bool_or(0, false));
            ok(())
        }
        "enableCounterHandler" => ok(bot.combat.counter_handler.load(Ordering::Relaxed)),
        "setEnableCounterHandler" => {
            bot.combat
                .counter_handler
                .store(args.bool_or(0, false), Ordering::Relaxed);
            ok(())
        }
        "enableCounterAttack" => {
            set_counter_attack(bot, true);
            ok(())
        }
        "disableCounterAttack" => {
            set_counter_attack(bot, false);
            ok(())
        }
        "isCounterAttackEnabled" => ok(bot.combat.helper_enabled.load(Ordering::Relaxed)),
        "isCounterAttackActive" => ok(bot.combat.helper_active.load(Ordering::Relaxed)),
        "setAttacksStopped" => {
            set_attacks_stopped(bot, args.bool_or(0, false));
            ok(())
        }
        _ => Err(BotError::UnknownMethod(format!("combat.{name}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WARNED: Change = Change::Warned(Some(48), None);
    const FADED: Change = Change::Faded(Some(48));

    /// A bot whose script turned the counter handler on, and paused on monster 48.
    fn paused() -> Arc<Bot> {
        let bot = Bot::new();
        bot.combat.counter_handler.store(true, Ordering::Relaxed);
        on_counter_attack(&bot, &WARNED);
        assert!(counter_holds(&bot));
        bot.combat.counters.lock().target = Some(48);
        bot
    }

    fn target(bot: &Bot) -> Option<i64> {
        bot.combat.counters.lock().target
    }

    #[test]
    fn a_script_that_ends_leaves_the_counter_but_not_its_target() {
        let bot = paused();
        set_stop_attacking(&bot, true);
        script_ended(&bot);
        assert!(!bot.combat.stopped_by_hand());
        assert!(counter_holds(&bot), "it still reflects");
        assert_eq!(target(&bot), None);
    }

    #[test]
    fn auto_and_butler_forget_the_target_even_with_the_handler_left_on() {
        for fighter in [Fighter::Auto, Fighter::Butler] {
            let bot = Bot::new();
            bot.combat.counter_handler.store(true, Ordering::Relaxed);
            set_fighting(&bot, fighter, true);
            on_counter_attack(&bot, &WARNED);
            bot.combat.counters.lock().target = Some(48);
            set_fighting(&bot, fighter, false);
            on_counter_attack(&bot, &FADED);
            assert_eq!(target(&bot), None, "{fighter:?}");
        }
    }

    /// A pause a script left on drops the target Auto starts with.
    #[test]
    fn a_fighter_that_starts_in_a_pause_begins_it_again() {
        let bot = paused();
        let before = bot.combat.counters.lock().number;
        set_fighting(&bot, Fighter::Auto, true);
        let pause = bot.combat.counters.lock();
        assert!(pause.on && pause.number > before);
        assert_eq!(pause.target, None, "the one of before");
    }

    #[test]
    fn work_for_an_earlier_pause_does_nothing() {
        let bot = paused();
        let first = bot.combat.counters.lock().number;
        on_counter_attack(&bot, &FADED);
        assert_eq!(target(&bot), Some(48), "to be attacked again");
        // The next one begins before the work thread got to it.
        on_counter_attack(&bot, &WARNED);
        // No game here: a call into it would fail.
        counter_attack_work(&bot, true, first).unwrap();
        counter_attack_work(&bot, false, first).unwrap();
        assert_eq!(target(&bot), Some(48), "kept for this one's end");
    }

    /// The end and what follows it come before the work thread attacks again.
    #[test]
    fn a_death_or_a_move_right_after_the_end_attacks_nothing() {
        let after: [fn(&Bot); 4] = [
            |bot| on_counter_attack(bot, &Change::Died(48)),
            player_died,
            |bot| on_cell(bot, "Enter"),
            |bot| on_room(bot, &serde_json::json!({}), None),
        ];
        for (i, follows) in after.into_iter().enumerate() {
            let bot = paused();
            on_cell(&bot, "r26");
            assert_eq!(target(&bot), Some(48), "the cell learnt, not left");
            on_counter_attack(&bot, &FADED);
            follows(&bot);
            assert_eq!(target(&bot), None, "{i}");
        }
    }

    /// Straight from one countering monster's cell into another's.
    #[test]
    fn a_pause_in_the_next_cell_is_another_one() {
        let bot = paused();
        on_cell(&bot, "r26");
        let first = bot.combat.counters.lock().number;
        on_cell(&bot, "R26");
        assert_eq!(bot.combat.counters.lock().number, first, "the same cell");
        let other = Change::Warned(Some(9), Some("r27".into()));
        on_counter_attack(&bot, &other);
        on_cell(&bot, "r27");
        assert!(counter_holds(&bot));
        assert_eq!(target(&bot), None);
        assert!(bot.combat.counters.lock().number > first);
    }

    #[test]
    fn leaving_the_game_forgets_its_counters() {
        let bot = paused();
        left_game(&bot);
        assert!(!counter_holds(&bot));
        assert_eq!(target(&bot), None);
    }
}
