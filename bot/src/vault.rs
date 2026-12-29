//! The bag, the bank, loadouts, drops and quests, for the person at the web monitor's Vault
//! (docs/MONITOR_CONTROL_PROPOSAL.md, M3; the control API's `/drops`, `/loadouts`, `/bank/*` and
//! `/quests/*`). As in [`crate::by_hand`], what didn't happen is answered with why.
//!
//! What moves items between the bag and the bank, or changes what's worn, refuses while a script
//! runs unless asked to stop it ([`gear::prepare`]): the script counts on finding them where it
//! left them. Drops and quests go ahead beside one.
//!
//! They run on the caller's thread and wait for the game's answers: never from the UI thread or
//! inside `Bot::on_flash_call`.

use crate::Bot;
use crate::api::inventory::{self, Container};
use crate::api::{NameOrId, drops, player, quests};
use crate::error::BotResult;
use crate::gear::{self, GearError};
use crate::loadouts::{self, Loadout, Source};
use crate::models::ItemBase;
use crate::quest_cache::HttpSource;
use crate::reads::{self, ReadError};
use std::time::{Duration, Instant};
use turu_api_types::{
    AcMisc, DropReport, Drops, EquipFailure, IndexedQuest, ItemMove, ItemPlace, LoadoutItem,
    LoadoutRow, LoadoutSave, Loadouts, QuestAct, QuestState,
};

// ---------------------------------------------------------------------------------------
// Drops
// ---------------------------------------------------------------------------------------

/// How long a pickup waits for the server's answers past what `bot.drops` waits.
const DROP_ANSWERS: Duration = Duration::from_secs(4);

/// `GET /drops`: the stack and what picks it up, in no game call beside the login check.
pub fn drops(bot: &Bot) -> Result<Drops, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let items = drops::current(bot);
    let refused = {
        let state = bot.state.lock();
        items
            .iter()
            .map(|d| d.id)
            .filter(|id| state.refused_drops.contains_key(id))
            .collect()
    };
    let options = bot.opts();
    Ok(Drops {
        items: items.iter().map(reads::item_row).collect(),
        refused,
        running: bot.drops.running(),
        names: bot.drops.to_pickup(),
        ids: bot.drops.to_pickup_ids(),
        reject_else: bot.drops.reject_else(),
        accept_all: options.accept_all_drops,
        accept_ac: options.accept_ac_drops,
        reject_all: options.reject_all_drops,
    })
}

fn failure(item: &str, reason: impl Into<String>) -> EquipFailure {
    EquipFailure {
        item: item.trim().to_owned(),
        reason: reason.into(),
    }
}

fn on_the_ground(bot: &Bot, id: i64) -> bool {
    bot.state.lock().drops.contains_key(&id)
}

/// `POST /drops/pickup?id=`: picks up one drop of the stack.
pub fn pickup(bot: &Bot, id: i64) -> Result<DropReport, ReadError> {
    pickup_ids(bot, &[id])
}

/// `POST /drops/pickup?ids=`: picks up those drops of the stack.
pub fn pickup_ids(bot: &Bot, ids: &[i64]) -> Result<DropReport, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let (mut asked, mut gone) = (Vec::new(), Vec::new());
    {
        let state = bot.state.lock();
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                continue;
            }
            match state.drops.get(id) {
                Some(drop) => asked.push(drop.clone()),
                None => gone.push(failure(&id.to_string(), "isn't on the ground any more")),
            }
        }
    }
    let mut report = DropReport::default();
    if !asked.is_empty() {
        let which: Vec<NameOrId> = asked.iter().map(|d| NameOrId::Id(d.id)).collect();
        drops::pickup(bot, &which)?;
        report = picked(bot, asked)?;
    }
    report.left.extend(gone);
    Ok(report)
}

/// `POST /drops/pickup-all`: picks up every drop of the stack that fits.
pub fn pickup_all(bot: &Bot) -> Result<DropReport, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let asked = drops::current(bot);
    drops::pickup_all(bot, false)?;
    Ok(picked(bot, asked)?)
}

/// What became of the drops `asked` for, once the server answered or had its time.
fn picked(bot: &Bot, asked: Vec<ItemBase>) -> BotResult<DropReport> {
    let deadline = Instant::now() + DROP_ANSWERS;
    let waiting = || {
        let state = bot.state.lock();
        asked
            .iter()
            .any(|d| state.drops.contains_key(&d.id) && state.pickups_sent.contains_key(&d.id))
    };
    while waiting() && Instant::now() < deadline {
        bot.sleep(100)?;
    }
    let mut report = DropReport::default();
    for drop in asked {
        if !on_the_ground(bot, drop.id) {
            report.picked.push(drop.name.trim().to_owned());
            continue;
        }
        let refused = bot.state.lock().refused_drops.contains_key(&drop.id);
        let reason = if refused {
            "the server refused it"
        } else if !drop.temp && !inventory::has_space_for(bot, &drop, 1)? {
            "the bag has no room for it"
        } else {
            "the server didn't answer"
        };
        report.left.push(failure(&drop.name, reason));
    }
    Ok(report)
}

/// `POST /drops/reject-all[?ids=]`: rejects the drops `ids` names (all of them without), leaving
/// what fell since they were looked at: the game forgets a rejected drop for good. Accept AC Drops
/// picks the AC ones up instead, as a script's `rejectAll` does. The game rejects by name, so a
/// drop stays when another that's kept has its name.
pub fn reject_all(bot: &Bot, ids: Option<&[i64]>) -> Result<DropReport, ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let wanted = |d: &ItemBase| ids.is_none_or(|ids| ids.contains(&d.id));
    let asked: Vec<_> = drops::current(bot).into_iter().filter(wanted).collect();
    let mut report = DropReport::default();
    if asked.is_empty() {
        return Ok(report);
    }
    let accept_ac = bot.opts().accept_ac_drops;
    // First, since it waits for the server: what falls meanwhile is kept too.
    if accept_ac {
        drops::pickup_ac_items(bot)?;
    }
    let kept = drops::current(bot)
        .into_iter()
        .filter(|d| !wanted(d))
        .map(|d| d.name)
        .collect();
    drops::reject_except_names(bot, kept)?;
    for drop in asked {
        let name = drop.name.trim().to_owned();
        match (on_the_ground(bot, drop.id), accept_ac && drop.coins) {
            (false, true) => report.picked.push(name),
            (false, false) => report.rejected.push(name),
            (true, true) => report.left.push(failure(
                &name,
                "Accept AC Drops keeps it, and it wasn't picked up",
            )),
            (true, false) => report.left.push(failure(&name, "the game kept it")),
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------------------
// The bag and the bank
// ---------------------------------------------------------------------------------------

/// Where [`move_item`] takes an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveTo {
    Bank,
    Bag,
}

/// The bank is there to move items in or out of: the game's own window needs it loaded, and so
/// does looking an item up in it.
fn with_bank(bot: &Bot) -> Result<(), GearError> {
    if bot.state.lock().bank_loaded || gear::open_and_load_bank(bot)? {
        Ok(())
    } else {
        Err(GearError::Game("the bank didn't load".into()))
    }
}

/// `POST /inventory/to-bank` and `/bank/to-inventory`: moves one item, loading the bank first when
/// it isn't there yet. Refused while a script runs unless `stop`.
pub fn move_item(
    bot: &Bot,
    which: NameOrId,
    to: MoveTo,
    stop: bool,
) -> Result<ItemMove, GearError> {
    let stopped_script = gear::prepare(bot, stop)?;
    let refuse = |item: &str, reason: &str, message: String| {
        Ok(ItemMove {
            moved: false,
            item: item.to_owned(),
            reason: Some(reason.into()),
            message: Some(message),
            stopped_script: stopped_script.clone(),
        })
    };
    with_bank(bot)?;
    let (from, place) = match to {
        MoveTo::Bank => (Container::Inventory, "bag"),
        MoveTo::Bag => (Container::Bank, "bank"),
    };
    let Some(item) = inventory::get_item(bot, from, which)? else {
        let asked = match which {
            NameOrId::Name(name) => name.trim().to_owned(),
            NameOrId::Id(id) => format!("Item {id}"),
        };
        return refuse(&asked, "no_item", format!("{asked} isn't in the {place}"));
    };
    let name = item.name.trim();
    let id = NameOrId::Id(item.id);
    match to {
        MoveTo::Bank if item.equipped => {
            return refuse(
                name,
                "equipped",
                format!("{name} is equipped: put something else on first"),
            );
        }
        MoveTo::Bank if !inventory::can_bank(bot, &item)? => {
            return refuse(
                name,
                "not_bankable",
                format!("{name} can't be banked: the game keeps classes apart"),
            );
        }
        MoveTo::Bag if !inventory::has_space_for(bot, &item, 1)? => {
            return refuse(name, "bag_full", format!("The bag has no room for {name}"));
        }
        _ => {}
    }
    let moved = match to {
        MoveTo::Bank => {
            // By ID: `to_bank` looks for the name, which another item of the bag may share.
            inventory::to_bank(bot, from, id)? || inventory::get_item(bot, from, id)?.is_none()
        }
        MoveTo::Bag => inventory::bank_to_inventory(bot, id)?,
    };
    bot.gear.mark_dirty();
    if moved {
        return Ok(ItemMove {
            moved: true,
            item: name.to_owned(),
            stopped_script,
            ..ItemMove::default()
        });
    }
    // An AC item takes no slot of the bank.
    if to == MoveTo::Bank && !item.coins && inventory::free_slots(bot, Container::Bank)? <= 0 {
        return refuse(
            name,
            "bank_full",
            format!("The bank has no room for {name}"),
        );
    }
    refuse(name, "refused", format!("The game didn't move {name}"))
}

/// `POST /bank/deposit-ac-misc`: CoreBots' `bankACMisc`, at most [`crate::agent::MAX_AC_MISC`]
/// items at once (each takes up to 0.7 s). Refused while a script runs unless `stop`.
pub fn deposit_ac_misc(bot: &Bot, stop: bool) -> Result<AcMisc, GearError> {
    let stopped_script = gear::prepare(bot, stop)?;
    with_bank(bot)?;
    let most = usize::try_from(crate::agent::MAX_AC_MISC).unwrap_or_default();
    let banked = inventory::deposit_ac_misc(bot, most)?;
    bot.gear.mark_dirty();
    Ok(AcMisc {
        banked,
        left: inventory::ac_misc(bot)?.len(),
        stopped_script,
    })
}

// ---------------------------------------------------------------------------------------
// Loadouts
// ---------------------------------------------------------------------------------------

/// `GET /loadouts`: every set this character can put on ([`loadouts::sets`]), and where its items
/// are.
pub fn loadouts(bot: &Bot) -> Result<Loadouts, ReadError> {
    let Some(gear) = gear::refresh(bot)? else {
        return Err(ReadError::NotLoggedIn);
    };
    let (sets, problems) = loadouts::sets(&bot.paths, &gear.username);
    let rows = sets
        .into_iter()
        .map(|set| {
            let items: Vec<LoadoutItem> = set
                .items
                .iter()
                .map(|(slot, name)| LoadoutItem {
                    slot: loadouts::slot_label(*slot).to_owned(),
                    name: name.clone(),
                    place: loadouts::place_of(&gear, name),
                })
                .collect();
            LoadoutRow {
                id: set.id(),
                worn: !items.is_empty() && items.iter().all(|i| i.place == ItemPlace::Worn),
                items,
                source: set.source.name().to_owned(),
                overrides_army: set.overrides_army,
                name: set.name,
            }
        })
        .collect();
    Ok(Loadouts {
        loadouts: rows,
        problems,
    })
}

/// `POST /loadout/save`: saves what's worn as `name`, for this account or the army. One already
/// there is replaced only with `replace`.
pub fn save_loadout(
    bot: &Bot,
    name: &str,
    to: Source,
    replace: bool,
) -> Result<LoadoutSave, ReadError> {
    let name = name.trim();
    if let Some(problem) = loadouts::name_problem(name) {
        return Err(ReadError::Invalid(problem.into()));
    }
    let Some(gear) = gear::refresh(bot)? else {
        return Err(ReadError::NotLoggedIn);
    };
    let refuse = |reason: &str, message: String| LoadoutSave {
        saved: false,
        name: name.to_owned(),
        source: to.name().to_owned(),
        reason: Some(reason.into()),
        message: Some(message),
    };
    let worn = Loadout::from_worn(name, &gear.items);
    if worn.items().is_empty() {
        return Ok(refuse("nothing_worn", "Nothing is worn to save".into()));
    }
    let path = match to {
        Source::Army => bot.paths.army_loadouts_file(),
        _ => loadouts::path_for(&bot.paths.loadouts_dir(), &gear.username),
    };
    let saved = loadouts::edit(&bot.paths, &path, |list| {
        match list
            .iter_mut()
            .find(|l| l.name.trim().eq_ignore_ascii_case(name))
        {
            Some(_) if !replace => return None,
            // Its name stays as it was spelled.
            Some(old) => *old = worn.renamed(&old.name),
            None => list.push(worn),
        }
        Some(())
    })
    .map_err(|e| ReadError::Io(format!("{}: {e}", path.display())))?;
    Ok(match saved {
        Some(()) => LoadoutSave {
            saved: true,
            name: name.to_owned(),
            source: to.name().to_owned(),
            ..LoadoutSave::default()
        },
        None => refuse("exists", format!("There's a loadout called {name} already")),
    })
}

// ---------------------------------------------------------------------------------------
// Quests
// ---------------------------------------------------------------------------------------

/// The quest of the game's quest data with this ID. The server disconnects a client that asks for
/// one that doesn't exist, so a person's number is looked up here before anything is sent.
pub fn known_quest(bot: &Bot, id: i64) -> Result<Option<IndexedQuest>, ReadError> {
    let found = reads::quest_index(&bot.paths, &HttpSource::from_env(), &[id], None)?;
    Ok(found.quests.into_iter().next())
}

fn quest_refused(id: i64, name: &str, reason: &str, message: String) -> QuestAct {
    QuestAct {
        id,
        name: name.to_owned(),
        done: false,
        reason: Some(reason.into()),
        message: Some(message),
    }
}

fn quest_done(id: i64, name: &str) -> QuestAct {
    QuestAct {
        id,
        name: name.to_owned(),
        done: true,
        ..QuestAct::default()
    }
}

/// [`known_quest`]'s refusal.
pub fn no_such_quest(id: i64) -> QuestAct {
    quest_refused(
        id,
        "",
        "no_quest",
        format!("There's no quest {id} in the game's quest data"),
    )
}

/// The quest as it stands when it's in progress; its refusal when it isn't. Nothing is asked of
/// the server: a quest in progress is in the client.
fn in_progress(bot: &Bot, id: i64) -> Result<Result<QuestState, QuestAct>, ReadError> {
    let running = reads::quests(bot, &[])?.quests;
    Ok(running.into_iter().find(|q| q.id == id).ok_or_else(|| {
        quest_refused(
            id,
            "",
            "not_in_progress",
            format!("Quest {id} isn't in progress"),
        )
    }))
}

/// `POST /quests/accept?id=`: accepts a quest the quest data has.
pub fn accept_quest(bot: &Bot, id: i64) -> Result<QuestAct, ReadError> {
    if let Ok(quest) = in_progress(bot, id)? {
        return Ok(quest_refused(
            id,
            &quest.name,
            "in_progress",
            format!("{} is already in progress", quest.name),
        ));
    }
    let Some(known) = known_quest(bot, id)? else {
        return Ok(no_such_quest(id));
    };
    let name = known.name;
    let refuse = |reason: &str, message: String| Ok(quest_refused(id, &name, reason, message));
    if quests::ensure_load(bot, id)?.is_none() {
        return refuse("not_loaded", format!("The game didn't load {name}"));
    }
    let state = reads::quests(bot, &[id])?.quests.into_iter().next();
    if let Some(state) = state {
        if state.daily_done {
            return refuse("done_today", format!("{name} is done for today"));
        }
        if !state.unlocked {
            return refuse(
                "locked",
                format!("{name} isn't unlocked: a quest before it is still to do"),
            );
        }
        if !state.available {
            return refuse(
                "not_allowed",
                format!("This character doesn't have what {name} asks for yet"),
            );
        }
    }
    if quests::accept(bot, id)? {
        Ok(quest_done(id, &name))
    } else {
        refuse("refused", format!("The game didn't accept {name}"))
    }
}

/// `POST /quests/complete?id=[&reward=]`: turns in a quest in progress. `reward` is the item picked
/// of a quest that gives one of several.
pub fn complete_quest(bot: &Bot, id: i64, reward: Option<i64>) -> Result<QuestAct, ReadError> {
    let quest = match in_progress(bot, id)? {
        Ok(quest) => quest,
        Err(refused) => return Ok(refused),
    };
    if let Some(reward) = reward
        && !quest.rewards.iter().any(|r| r.id == reward)
    {
        return Err(ReadError::Invalid(format!(
            "{} doesn't give item {reward}",
            quest.name
        )));
    }
    if !quest.completable {
        let lacks = quest
            .requirements
            .iter()
            .find(|r| r.have < r.quantity)
            .map(|r| format!(": {} of {} {}", r.have, r.quantity, r.name))
            .unwrap_or_default();
        return Ok(quest_refused(
            id,
            &quest.name,
            "not_ready",
            format!("{} isn't ready to turn in{lacks}", quest.name),
        ));
    }
    if quests::complete(bot, id, reward.unwrap_or(-1), false)? {
        Ok(quest_done(id, &quest.name))
    } else {
        Ok(quest_refused(
            id,
            &quest.name,
            "refused",
            format!(
                "The game didn't take {}: it may ask which reward you want",
                quest.name
            ),
        ))
    }
}

/// `POST /quests/abandon?id=`: gives up a quest in progress, and stops turning it in by itself.
pub fn abandon_quest(bot: &Bot, id: i64) -> Result<QuestAct, ReadError> {
    let quest = match in_progress(bot, id)? {
        Ok(quest) => quest,
        Err(refused) => return Ok(refused),
    };
    if quests::abandon(bot, id)? {
        Ok(quest_done(id, &quest.name))
    } else {
        Ok(quest_refused(
            id,
            &quest.name,
            "refused",
            format!("The game didn't give up {}", quest.name),
        ))
    }
}
