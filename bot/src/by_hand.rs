//! One attack and one skill at a time, for the person at the web monitor's Control section
//! (docs/MONITOR_CONTROL_PROPOSAL.md, M2; `/combat/*` and `/skills/*` of the control API). Scripts
//! repeat what didn't work; a person wants to know why, so these look first and say so.
//!
//! They run on the caller's thread and take a few Flash calls: never from the UI thread or inside
//! `Bot::on_flash_call`.

use crate::Bot;
use crate::api::player::SkillInfo;
use crate::api::{NameOrId, combat, monsters, packets, player};
use crate::reads::{ReadError, monster_row};
use serde_json::Value;
use turu_api_types::{Attack, MonsterRow, SkillBar, SkillSlot, SkillUse};

/// The slots of the action bar a person uses: the class's skills and the potion.
pub const SLOTS: std::ops::RangeInclusive<i64> = 1..=5;

const ACTION_BAR: &str = "world.actions.active";

/// A skill in a slot of `world.actions.active`.
struct Slotted {
    info: SkillInfo,
    /// The game says it can't be used: `isOK` is false (one without it can), or a lock is on it, as
    /// a monster may put there.
    refused: bool,
}

/// The skill in `slot`, or `None` when it's empty.
fn slotted(active: &Value, slot: i64) -> Option<Slotted> {
    let raw = active.get(usize::try_from(slot).ok()?)?.as_object()?;
    let text = |key: &str| raw.get(key).and_then(Value::as_str).unwrap_or_default();
    let on = |key: &str| raw.get(key) == Some(&Value::Bool(true));
    let set = |key: &str| {
        raw.get(key)
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
    };
    // With no potion equipped the game keeps a stand-in there, "Potions", that does nothing:
    // equipping one gives it the item (`sArg1`) and its skill (`id`), and may leave the name.
    if text("ref") == "i1" && text("nam") == "Potions" && !set("sArg1") && !set("id") {
        return None;
    }
    let mut info: SkillInfo = serde_json::from_value(Value::Object(raw.clone())).ok()?;
    if info.name.trim().is_empty() {
        // The Flashless host puts the potion's item there as it is.
        info.name = text("sName").to_owned();
    }
    info.name = info.name.trim().to_owned();
    (!info.name.is_empty()).then(|| Slotted {
        info,
        refused: raw.get("isOK") == Some(&Value::Bool(false)) || on("lock") || on("skillLock"),
    })
}

/// `GET /skills/bar`: slots 1 to 5, in one game call beside the login check.
pub fn skill_bar(bot: &Bot) -> Result<SkillBar, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let active: Value = bot.flash.get_opt(ACTION_BAR)?.unwrap_or_default();
    let slots = SLOTS
        .map(|slot| match slotted(&active, slot) {
            Some(Slotted { info, refused }) => SkillSlot {
                slot,
                empty: false,
                name: info.name,
                mana: info.mana_cost.max(0),
                cooldown: info.cooldown,
                usable: !refused,
                target: info.target,
            },
            None => SkillSlot {
                slot,
                empty: true,
                ..SkillSlot::default()
            },
        })
        .collect();
    Ok(SkillBar { slots })
}

/// `POST /skills/use?index=`: uses the skill in `slot` once, or says why not.
///
/// The host's `useSkill` answers true for any skill off its cooldown and leaves the rest to the
/// game, which refuses without a word back. So the rest is looked at here first, in one read; on
/// the Flashless host `useSkill` checks it again, but for `skillLock`.
pub fn use_skill(bot: &Bot, slot: i64) -> Result<SkillUse, ReadError> {
    let now = player::snapshot(bot, false)?;
    if !now.logged_in {
        return Err(ReadError::NotLoggedIn);
    }
    let read = bot.flash.get_many(&[
        ("active", ACTION_BAR),
        ("mana", "world.myAvatar.dataLeaf.intMP"),
        // What the class's auras make of mana costs (1 is as they are).
        ("costs", "world.myAvatar.dataLeaf.sta.$cmc"),
        ("targetHp", "world.myAvatar.target.dataLeaf.intHP"),
    ])?;
    let skill = read.get("active").and_then(|active| slotted(active, slot));
    let name = skill
        .as_ref()
        .map(|s| s.info.name.clone())
        .unwrap_or_default();
    let refuse = |reason: &str, message: String| {
        Ok(SkillUse {
            slot,
            name: name.clone(),
            used: false,
            reason: Some(reason.into()),
            message: Some(message),
        })
    };
    if !now.avatar {
        return refuse("loading", LOADING.into());
    }
    let Some(Slotted { info, refused }) = skill else {
        return refuse("empty_slot", format!("There's no skill in slot {slot}"));
    };
    if !now.alive() {
        return refuse("dead", DEAD.into());
    }
    if refused {
        return refuse("unavailable", format!("{name} can't be used right now"));
    }
    let no_target = || refuse("no_target", "No target".into());
    let has_target = packets::num(read.get("targetHp")).is_some_and(|hp| hp > 0);
    // A skill that doesn't say whom it's for needs one too.
    let lacks_target = !has_target && !matches!(info.target.as_deref(), Some("self" | "friendly"));
    if lacks_target && !bot.opts().attack_without_target {
        return no_target();
    }
    let costs = read.get("costs").and_then(Value::as_f64).unwrap_or(1.0);
    let cost = (info.mana_cost as f64 * costs.clamp(0.0, 2.0)).floor() as i64;
    if cost > 0 && packets::num(read.get("mana")).is_some_and(|mana| mana < cost) {
        return refuse("no_mana", "Not enough mana".into());
    }
    if !crate::skills::use_skill(bot, slot)? {
        // The Flashless host needs a target also with Attack Without Target on.
        if lacks_target {
            return no_target();
        }
        return refuse("not_ready", format!("{name} isn't ready yet"));
    }
    Ok(SkillUse {
        slot,
        name,
        used: true,
        ..SkillUse::default()
    })
}

const LOADING: &str = "The game is still loading";
const DEAD: &str = "The character is dead";

/// Whom [`attack`] goes for.
#[derive(Debug, Clone, Copy)]
pub enum Wanted<'a> {
    /// A name, a part of one, a map ID, or `*` for any.
    Monster(&'a str),
    /// One of these map IDs: the first that's in the cell and alive.
    MapIds(&'a [i64]),
}

/// `POST /combat/attack`: attacks one monster of the cell, or says why not. `combat::attack` alone answers true for a dead one too, and the same
/// false for everything else.
///
/// The host takes a number for a monster ID too. With the wanted monster alive and another in the
/// cell that has that number as its monster ID, the game may pick the other: `target` is the one
/// it did pick.
pub fn attack(bot: &Bot, wanted: Wanted) -> Result<Attack, ReadError> {
    let now = player::snapshot(bot, false)?;
    if !now.logged_in {
        return Err(ReadError::NotLoggedIn);
    }
    let refuse = |reason: &str, message: String| {
        Ok(Attack {
            attacked: false,
            target: None,
            reason: Some(reason.into()),
            message: Some(message),
        })
    };
    if !now.avatar {
        return refuse("loading", LOADING.into());
    }
    if !now.alive() {
        return refuse("dead", DEAD.into());
    }
    let held = || {
        refuse(
            "held",
            "Attacks are on hold: the monster is countering, or the script stopped them".into(),
        )
    };
    if combat::stop_attacking(bot) {
        return held();
    }
    let one;
    let (name, ids) = match wanted {
        Wanted::MapIds(ids) => ("", ids),
        Wanted::Monster(monster) => match monster.parse() {
            Ok(id) => {
                one = [id];
                ("", &one[..])
            }
            Err(_) => (monster, &[][..]),
        },
    };
    let lower = name.to_lowercase();
    // As the host matches them, but for a number: it would take a monster ID as well, so another
    // monster than the one with this map ID.
    let mut matching = monsters::current_available(bot)?;
    matching.retain(|m| match name {
        "" => ids.contains(&m.map_id),
        "*" => true,
        _ => m.name.to_lowercase().contains(&lower),
    });
    // The order asked for.
    matching.sort_by_key(|m| ids.iter().position(|id| *id == m.map_id));
    let Some(first) = matching.first() else {
        return refuse(
            "no_monster",
            match (name, ids) {
                ("*", _) => "There's no monster in this cell".into(),
                ("", [id]) => format!("Monster {id} isn't in this cell"),
                ("", _) => "None of those monsters is in this cell".into(),
                _ => format!("There's no {name} in this cell"),
            },
        );
    };
    let Some(living) = matching.iter().find(|m| m.hp > 0) else {
        return match name {
            "*" => refuse(
                "monster_dead",
                "Every monster in this cell is dead right now".into(),
            ),
            _ => refuse("monster_dead", format!("{} is dead right now", first.name)),
        };
    };
    let wanted = match name {
        "" => NameOrId::Id(living.map_id),
        _ => NameOrId::Name(name),
    };
    if combat::attack(bot, wanted)?
        && let Some(target) = player::target(bot)?
    {
        return Ok(Attack {
            attacked: true,
            target: Some(monster_row(&target)),
            ..Attack::default()
        });
    }
    // It died, or attacks were stopped, since the look above.
    if combat::stop_attacking(bot) {
        return held();
    }
    // Which one it went for isn't known here: the game picks among those that match.
    refuse(
        "monster_dead",
        "The monster was gone before the attack reached it".into(),
    )
}

/// `POST /combat/cancel-target`: stops the auto attack and drops the target. Answers the target
/// there is now: a script or Auto may have taken one again.
pub fn cancel_target(bot: &Bot) -> Result<Option<MonsterRow>, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    combat::cancel_auto_attack(bot)?;
    combat::cancel_target(bot)?;
    Ok(player::target(bot)?.as_ref().map(monster_row))
}
