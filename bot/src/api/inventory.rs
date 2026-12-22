//! `bot.inventory`, `bot.bank`, `bot.tempInv`, `bot.house`, `bot.invHelper` (VibeSkua
//! `ScriptInventory`, `ScriptBank`, `ScriptTempInv`, `ScriptHouseInv`, `ScriptInventoryHelper`
//! and the default members of `ICheckInventory`, `ICanBank`, `ICanEquip`, `ILimitedInventory`).
//!
//! Items are matched by ID, or by name trimmed and case-insensitively.

use super::{Args, NameOrId, map, ok, player, wait};
use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::host::FlashArg;
use crate::models::{ItemBase, ShopItem, game_name};
use serde_json::Value;
use std::sync::Arc;
use turu_api_types as api_types;

/// `world.myAvatar.items`.
pub fn inventory_items(bot: &Bot) -> BotResult<Vec<ItemBase>> {
    items(bot, Container::Inventory)
}

/// The inventory items you wear: `bEquip` true, read without copying the whole inventory.
pub fn equipped_items(bot: &Bot) -> BotResult<Vec<ItemBase>> {
    matching_where(
        bot,
        Container::Inventory,
        &[("bEquip", FlashArg::Bool(true))],
        |i| i.equipped,
    )
}

/// The equipped class's name.
pub fn current_class(bot: &Bot) -> BotResult<Option<String>> {
    Ok(current_class_item(bot)?.map(|i| i.name))
}

/// The equipped class.
pub fn current_class_item(bot: &Bot) -> BotResult<Option<ItemBase>> {
    let is_worn_class = |i: &ItemBase| i.equipped && i.is_class();
    let filter = [("bEquip", FlashArg::Bool(true)), ("sType", "Class".into())];
    Ok(
        matching_where(bot, Container::Inventory, &filter, is_worn_class)?
            .into_iter()
            .next(),
    )
}

/// Which item list an operation reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Inventory,
    Bank,
    TempInv,
    House,
}

impl Container {
    /// The container behind a script module name (`"bank"` -> `Bank`).
    pub fn from_module(module: &str) -> Option<Self> {
        Some(match module {
            "inventory" => Self::Inventory,
            "bank" => Self::Bank,
            "tempInv" => Self::TempInv,
            "house" => Self::House,
            _ => return None,
        })
    }

    /// The game path of the container's item array.
    pub fn items_path(self) -> &'static str {
        match self {
            Self::Inventory => "world.myAvatar.items",
            Self::Bank => "world.bankinfo.items",
            Self::TempInv => "world.myAvatar.tempitems",
            Self::House => "world.myAvatar.houseitems",
        }
    }
}

// ---------------------------------------------------------------------------------------
// Matching (VibeSkua `ICheckInventory` default members), usable without the game
// ---------------------------------------------------------------------------------------

/// The item has this ID, or this name (trimmed, case-insensitive).
pub fn item_matches(item: &ItemBase, which: NameOrId) -> bool {
    match which {
        NameOrId::Name(name) => item.name_is(name),
        NameOrId::Id(id) => item.id == id,
    }
}

/// VibeSkua `GetItem`: the first matching item.
pub fn find_item<'a>(items: &'a [ItemBase], which: NameOrId) -> Option<&'a ItemBase> {
    items.iter().find(|i| item_matches(i, which))
}

/// VibeSkua `Contains(name|id, quantity)`: `quantity == 0` is always true; a class counts
/// at any quantity.
pub fn contains_in(items: &[ItemBase], which: NameOrId, quantity: i64) -> bool {
    quantity == 0
        || items
            .iter()
            .any(|i| item_matches(i, which) && (i.quantity >= quantity || i.is_class()))
}

/// VibeSkua `Contains(needAll, quantity, items...)`: all (`need_all`) or any of the items.
/// An empty list is `need_all`.
pub fn contains_many_in(
    items: &[ItemBase],
    which: &[NameOrId],
    quantity: i64,
    need_all: bool,
) -> bool {
    for &w in which {
        let has = contains_in(items, w, quantity);
        if has && !need_all {
            return true;
        }
        if !has && need_all {
            return false;
        }
    }
    need_all
}

/// VibeSkua `GetQuantity`: 0 when missing.
pub fn quantity_in(items: &[ItemBase], which: NameOrId) -> i64 {
    find_item(items, which).map_or(0, |i| i.quantity)
}

/// VibeSkua `IsMaxStack`: `quantity >= maxStack`.
pub fn is_max_stack_in(items: &[ItemBase], which: NameOrId) -> bool {
    find_item(items, which).is_some_and(|i| i.quantity >= i.max_stack)
}

/// Parses an item array leniently: entries that aren't items are skipped.
pub fn parse_items(values: Vec<Value>) -> Vec<ItemBase> {
    values
        .into_iter()
        .filter(Value::is_object)
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

/// A script argument holding one name/ID or an array of them.
pub(crate) fn name_or_ids(value: &Value) -> Vec<NameOrId<'_>> {
    fn one(v: &Value) -> Option<NameOrId<'_>> {
        match v {
            Value::String(s) => Some(NameOrId::Name(s.as_str())),
            Value::Number(n) => Some(NameOrId::Id(
                n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
            )),
            _ => None,
        }
    }
    match value {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

// ---------------------------------------------------------------------------------------
// Shared with other modules (kill, hunt, drops, quests). Signatures are fixed.
// ---------------------------------------------------------------------------------------

/// The container's items.
pub fn items(bot: &Bot, container: Container) -> BotResult<Vec<ItemBase>> {
    let raw: Option<Vec<Value>> = bot.flash.get_opt(container.items_path())?;
    Ok(parse_items(raw.unwrap_or_default()))
}

/// The container's items whose fields match `filter`, then `wanted`, in the list's order, read
/// without copying the whole list: a member's inventory is 0.4 MB as JSON and a bank 0.9 MB, 4
/// to 10 ms of the game's thread per read, and scripts ask "do I have this item" several times
/// a second. turu.swf's `selectArrayObjectsWhere` sends only the items that match, loosely;
/// `wanted` decides.
fn matching_where(
    bot: &Bot,
    container: Container,
    filter: &[(&str, FlashArg)],
    wanted: impl Fn(&ItemBase) -> bool,
) -> BotResult<Vec<ItemBase>> {
    let filter = filter
        .iter()
        .map(|(field, value)| ((*field).to_owned(), value.clone()))
        .collect();
    let mut found = parse_items(bot.flash.select_where(container.items_path(), filter)?);
    found.retain(|i| wanted(i));
    Ok(found)
}

/// The container's items with this name or ID, in the list's order.
fn matching(bot: &Bot, container: Container, which: NameOrId) -> BotResult<Vec<ItemBase>> {
    let filter = match which {
        NameOrId::Name(name) => ("sName", FlashArg::from(game_name(name.trim()).as_ref())),
        NameOrId::Id(id) => ("ItemID", FlashArg::from(id)),
    };
    matching_where(bot, container, &[filter], |i| item_matches(i, which))
}

/// At least `quantity` of the item (VibeSkua `ICheckInventory.Contains`).
pub fn contains(bot: &Bot, container: Container, item: NameOrId, quantity: i64) -> BotResult<bool> {
    if quantity == 0 {
        return Ok(true);
    }
    Ok(contains_in(
        &matching(bot, container, item)?,
        item,
        quantity,
    ))
}

/// 0 when missing.
pub fn quantity(bot: &Bot, container: Container, item: NameOrId) -> BotResult<i64> {
    Ok(quantity_in(&matching(bot, container, item)?, item))
}

/// VibeSkua `GetItem` / `TryGetItem`.
pub fn get_item(bot: &Bot, container: Container, item: NameOrId) -> BotResult<Option<ItemBase>> {
    Ok(matching(bot, container, item)?.into_iter().next())
}

// ---------------------------------------------------------------------------------------
// Slots (VibeSkua `ILimitedInventory`)
// ---------------------------------------------------------------------------------------

fn get_i64(bot: &Bot, path: &str) -> BotResult<i64> {
    let value: Option<Value> = bot.flash.get_opt(path)?;
    Ok(crate::api::packets::num(value.as_ref()).unwrap_or_default())
}

/// `iBagSlots`, `iBankSlots`, `iHouseSlots`; the temp inventory has no limit (0).
pub fn slots(bot: &Bot, container: Container) -> BotResult<i64> {
    match container {
        Container::Inventory => get_i64(bot, "world.myAvatar.objData.iBagSlots"),
        Container::Bank => get_i64(bot, "world.myAvatar.objData.iBankSlots"),
        Container::House => get_i64(bot, "world.myAvatar.objData.iHouseSlots"),
        Container::TempInv => Ok(0),
    }
}

/// Inventory: `inventoryBagUsedSlots` (bag pool only); bank: `iBankCount`; house and temp
/// inventory: the item count.
pub fn used_slots(bot: &Bot, container: Container) -> BotResult<i64> {
    match container {
        Container::Inventory => {
            let raw = bot.flash.call("inventoryBagUsedSlots", vec![])?;
            Ok(raw
                .trim()
                .trim_matches('"')
                .parse::<f64>()
                .map_or(0, |f| f as i64))
        }
        Container::Bank => get_i64(bot, "world.myAvatar.iBankCount"),
        Container::House => get_i64(bot, "world.myAvatar.houseitems.length"),
        Container::TempInv => Ok(items(bot, container)?.len() as i64),
    }
}

/// `Slots - UsedSlots` (never negative).
pub fn free_slots(bot: &Bot, container: Container) -> BotResult<i64> {
    Ok((slots(bot, container)? - used_slots(bot, container)?).max(0))
}

// ---------------------------------------------------------------------------------------
// Inventory (VibeSkua `ScriptInventory`)
// ---------------------------------------------------------------------------------------

/// `inventoryHasSpaceFor(itemJson, quantity, purchase, outgoingJson)`.
fn has_space_for_json(
    bot: &Bot,
    item: &Value,
    quantity: i64,
    purchase: bool,
    outgoing: Option<&Value>,
) -> BotResult<bool> {
    let mut args = vec![item.to_string().into(), quantity.into(), purchase.into()];
    if let Some(outgoing) = outgoing {
        args.push(outgoing.to_string().into());
    }
    bot.flash.call_bool("inventoryHasSpaceFor", args)
}

/// VibeSkua `Inventory.HasSpaceFor(item, quantity)`: the bag (or house) has room for it.
pub fn has_space_for(bot: &Bot, item: &ItemBase, quantity: i64) -> BotResult<bool> {
    has_space_for_json(bot, &item.game_json(), quantity, false, None)
}

/// [`has_space_for`] for a shop item (a purchase: the items it consumes free space).
pub fn has_space_for_purchase(bot: &Bot, item: &ShopItem, quantity: i64) -> BotResult<bool> {
    has_space_for_json(bot, &item.game_json(), quantity, true, None)
}

/// `inventory.hasSpaceFor(name|id)`: looks the item up in the inventory, bank, drops and
/// loaded shop (in that order); an unknown item is checked by its name/ID alone.
fn has_space_for_any(bot: &Bot, which: NameOrId, quantity: i64) -> BotResult<bool> {
    for container in [Container::Inventory, Container::Bank] {
        if let Some(item) = get_item(bot, container, which)? {
            return has_space_for(bot, &item, quantity);
        }
    }
    let drop = bot.state.lock().find_drop(which).cloned();
    if let Some(item) = drop {
        return has_space_for(bot, &item, quantity);
    }
    if let Some(item) = super::shops::items(bot)?
        .into_iter()
        .find(|s| item_matches(&s.item, which))
    {
        return has_space_for_purchase(bot, &item, quantity);
    }
    let json = match which {
        NameOrId::Name(name) => serde_json::json!({ "sName": name }),
        NameOrId::Id(id) => serde_json::json!({ "ItemID": id }),
    };
    has_space_for_json(bot, &json, quantity, false, None)
}

/// `hasInventoryCategories`: the client sorts the inventory into pools (`InvCat`).
pub fn has_categories(bot: &Bot) -> BotResult<bool> {
    bot.flash.call_bool("hasInventoryCategories", vec![])
}

/// VibeSkua `CanBank`: classes can't be banked when the client has inventory pools.
pub fn can_bank(bot: &Bot, item: &ItemBase) -> BotResult<bool> {
    Ok(!item.is_class() || !has_categories(bot)?)
}

/// Why [`discard`] throws nothing away.
#[derive(Debug)]
pub enum DiscardRefused {
    /// Not in the inventory, equipped, an AC item, a favourite, or a quantity it hasn't.
    Refused(String),
    Game(BotError),
}

impl From<BotError> for DiscardRefused {
    fn from(e: BotError) -> Self {
        Self::Game(e)
    }
}

/// Throws `quantity` (all when `None`) of an inventory item away, as CoreBots' `TrashCan`: out
/// of combat first, then the game's `removeItem` packet. Not an item that costs AC (CoreBots
/// banks those instead), a temp item (they aren't in the inventory), a favourite, or one that's
/// equipped. Not a script API method: the control API's `POST /inventory/discard` only.
pub fn discard(
    bot: &Bot,
    which: NameOrId,
    quantity: Option<i64>,
) -> Result<api_types::DiscardReport, DiscardRefused> {
    let refused = |why: String| Err(DiscardRefused::Refused(why));
    let Some(item) = get_item(bot, Container::Inventory, which)? else {
        return refused("no such item in the inventory".into());
    };
    let name = item.name.trim().to_owned();
    if item.coins {
        return refused(format!(
            "{name} is an AC item: bank it instead (CoreBots banks AC items rather than discard them)"
        ));
    }
    if item.equipped {
        return refused(format!("{name} is equipped: put something else on first"));
    }
    if is_favorited(bot, item.id)? {
        return refused(format!("{name} is a favourite"));
    }
    let count = quantity.unwrap_or(item.quantity);
    if count < 1 || count > item.quantity {
        return refused(format!(
            "quantity is from 1 to {} (what you have of {name})",
            item.quantity
        ));
    }
    // CoreBots' `TrashCan` leaves combat first.
    super::combat::exit(bot)?;
    let room = map::room_id(bot)?;
    let player: i64 = bot.flash.get_or("world.myAvatar.uid", 0)?;
    if player <= 0 {
        return refused("the player's ID couldn't be read".into());
    }
    // Turu: CoreBots' packet (`TrashCan`); VibeSkua has no discard of its own.
    bot.flash.send_packet(&format!(
        "%xt%zm%removeItem%{room}%{}%{player}%{count}%",
        item.id
    ))?;
    // The item found, by its ID: a read that fails is an error, not "none left".
    let this = NameOrId::Id(item.id);
    let left = || -> BotResult<i64> {
        Ok(quantity_in(
            &matching(bot, Container::Inventory, this)?,
            this,
        ))
    };
    let target = item.quantity - count;
    // Up to 2 s for the inventory to show it; what it shows then is the answer (a Stop ends the
    // wait early).
    wait::for_true(bot, || Ok(left()? <= target), None, 20, 100)?;
    let quantity_now = left()?;
    Ok(api_types::DiscardReport {
        id: item.id,
        name,
        discarded: count,
        quantity_now,
        done: quantity_now <= target,
    })
}

/// `isFavoriteItem(id)` (AQW Lite favourites).
pub fn is_favorited(bot: &Bot, item_id: i64) -> BotResult<bool> {
    bot.flash.call_bool("isFavoriteItem", vec![item_id.into()])
}

/// The `equipItem` packet. VibeSkua calls `world.sendEquipItemRequest({ItemID})`, but Flash
/// arguments can't be objects here; the packet is what that function sends.
fn send_equip(bot: &Bot, item_id: i64) -> BotResult<()> {
    wait::for_action_cooldown(bot, "equipItem", 40)?;
    let room = map::room_id(bot)?;
    bot.flash
        .send_packet(&format!("%xt%zm%equipItem%{room}%{item_id}%"))
}

/// VibeSkua `EquipItem(name|id)`: equips it and waits (10 tries) until it's equipped.
/// By name, an item that isn't in the inventory is skipped. True when it's equipped.
pub fn equip_item(bot: &Bot, which: NameOrId) -> BotResult<bool> {
    let id = match which {
        NameOrId::Id(id) => id,
        NameOrId::Name(_) => match get_item(bot, Container::Inventory, which)? {
            Some(item) => item.id,
            None => return Ok(false),
        },
    };
    send_equip(bot, id)?;
    wait::for_item_equip(bot, NameOrId::Id(id), 10)?;
    Ok(get_item(bot, Container::Inventory, NameOrId::Id(id))?.is_some_and(|i| i.equipped))
}

/// VibeSkua `EquipUsableItem`: puts a consumable in the potion slot.
///
/// `world.equipUseableItem({ItemID, sDesc, sFile, sName})` sends the `equipItem` packet and also
/// fills the client's potion action (`world.actions.active[5]`), which using the potion fires;
/// the bare packet only equips it on the server.
///
/// Turu: then it waits for the server's answer (`seia`: the potion's target and cooldown), at most
/// the 5 s the game does. VibeSkua returns at once, and the game drops a potion used before it.
pub fn equip_usable_item(bot: &Bot, which: NameOrId) -> BotResult<()> {
    let Some(item) = get_item(bot, Container::Inventory, which)? else {
        return Ok(());
    };
    wait::for_action_cooldown(bot, "equipItem", 40)?;
    let arg = serde_json::json!({
        "ItemID": item.id,
        "sDesc": item.description,
        "sFile": item.file_link,
        "sName": item.name,
    });
    bot.flash
        .call_game_function("world.equipUseableItem", vec![arg.into()])?;
    wait::for_item_equip(bot, NameOrId::Id(item.id), 10)?;
    wait::until(
        bot,
        || Ok(!bot.flash.get_or("world.lockdownPots", false)?),
        50,
    )?;
    Ok(())
}

/// Polls (`tries` x `sleep_ms`) until the item is or isn't in a container.
fn wait_contains(
    bot: &Bot,
    container: Container,
    which: NameOrId,
    present: bool,
    tries: i64,
    sleep_ms: u64,
) -> BotResult<bool> {
    wait::for_true(
        bot,
        || Ok(!player::playing(bot)? || contains(bot, container, which, 1)? == present),
        None,
        tries,
        sleep_ms,
    )
}

/// VibeSkua `ToBank(item)` of the inventory or the house: `bankFromInv`, then waits
/// (14 tries) until the item left. True when it's gone.
fn to_bank_item(bot: &Bot, from: Container, item: &ItemBase) -> BotResult<bool> {
    if !can_bank(bot, item)? {
        return Ok(false);
    }
    let room = map::room_id(bot)?;
    bot.flash.send_packet(&format!(
        "%xt%zm%bankFromInv%{room}%{}%{}%",
        item.id, item.char_item_id
    ))?;
    let name = NameOrId::Name(&item.name);
    // VibeSkua: ForInventoryToBank sleeps 50 ms per try, ForHouseInventoryToBank 100 ms.
    let sleep = if from == Container::House { 100 } else { 50 };
    wait_contains(bot, from, name, false, 14, sleep)?;
    Ok(!contains(bot, from, name, 1)?)
}

/// `inventory.toBank` / `house.toBank` (VibeSkua `ICanBank.ToBank(name|id)`).
pub fn to_bank(bot: &Bot, from: Container, which: NameOrId) -> BotResult<bool> {
    match get_item(bot, from, which)? {
        Some(item) => to_bank_item(bot, from, &item),
        None => Ok(false),
    }
}

/// Items CoreBots' `bankACMisc` never banks: Treasure Potion and Dark Potion.
const AC_MISC_EXEMPT: [i64; 2] = [18927, 38575];

/// The categories CoreBots' `bankACMisc` banks (compared without spaces or case).
const AC_MISC_CATEGORIES: [&str; 4] = ["note", "item", "resource", "questitem"];

/// The item names the logged-in character's CoreBots Options keep in the inventory: the classes
/// and the gear picked for solo, farm, dodge and boss (whether or not their gear is switched on).
fn cbo_kept_names(bot: &Bot) -> BotResult<Vec<String>> {
    let username = super::player::username(bot)?;
    if username.is_empty() {
        return Ok(Vec::new());
    }
    let lines = crate::cbo::read_lines(&bot.paths.cbo_file(&username), |_, _| {})
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut keys: Vec<String> = ["Solo", "Farm", "Dodge", "Boss"]
        .iter()
        .map(|role| format!("{role}ClassSelect"))
        .collect();
    for slot in ["Helm", "Armor", "Cape", "Weapon", "Pet", "GroundItem"] {
        keys.extend((1..=4).map(|n| format!("{slot}{n}Select")));
    }
    Ok(crate::cbo::parse(&lines)
        .into_iter()
        .filter(|(key, value)| keys.contains(key) && !value.is_empty())
        .map(|(_, value)| value)
        .collect())
}

/// `bank.depositACMisc(limit)`: CoreBots' `bankACMisc` (without its options' blacklist): banks
/// the AC-tagged notes, items, resources and quest items that aren't equipped, enhanced, a
/// potion it keeps, carrying a meta value, or a class or gear CoreBots Options picked. At most
/// `limit` of them (0: all), stopping after three refused in a row. Classes are never among them,
/// so it banks nothing Game4000 can't. The names of the items banked.
pub fn deposit_ac_misc(bot: &Bot, limit: usize) -> BotResult<Vec<String>> {
    let mut chosen = ac_misc(bot)?;
    if limit > 0 {
        chosen.truncate(limit);
    }
    let mut banked = Vec::new();
    let mut failed_in_a_row = 0;
    for item in &chosen {
        if to_bank_item(bot, Container::Inventory, item)? {
            banked.push(item.name.clone());
            failed_in_a_row = 0;
        } else {
            // Turu: three in a row refused (the bank full, the server slowing us down): the rest
            // would wait their 700 ms each for nothing.
            failed_in_a_row += 1;
            if failed_in_a_row == 3 {
                break;
            }
        }
    }
    if !banked.is_empty() {
        bot.log(format!(
            "Banked misc AC items [{} items]: {}",
            banked.len(),
            banked
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(banked)
}

/// The inventory items [`deposit_ac_misc`] banks.
pub(crate) fn ac_misc(bot: &Bot) -> BotResult<Vec<ItemBase>> {
    let kept = cbo_kept_names(bot)?;
    let category = |item: &ItemBase| {
        item.category
            .replace(char::is_whitespace, "")
            .to_lowercase()
    };
    Ok(items(bot, Container::Inventory)?
        .into_iter()
        .filter(|item| {
            item.coins
                && !item.equipped
                && item.meta.trim().is_empty()
                && (item.enhancement_pattern_id == 1 || item.enhancement_level == 0)
                && AC_MISC_CATEGORIES.contains(&category(item).as_str())
                && !AC_MISC_EXEMPT.contains(&item.id)
                && !kept.iter().any(|name| item.name_is(name))
        })
        .collect())
}

/// VibeSkua `FavoritedItems` / `UnfavoritedItems`: the inventory items that are (or aren't)
/// favourites.
pub fn favorited_items(bot: &Bot, favorited: bool) -> BotResult<Vec<ItemBase>> {
    let mut found = Vec::new();
    for item in items(bot, Container::Inventory)? {
        if is_favorited(bot, item.id)? == favorited {
            found.push(item);
        }
    }
    Ok(found)
}

/// VibeSkua `BankAllItems(skipFavorited, skipEquipped)`: moves every inventory item that can be
/// banked to the bank, leaving favourites and equipped items alone unless told otherwise. The
/// number moved.
pub fn bank_all_items(bot: &Bot, skip_favorited: bool, skip_equipped: bool) -> BotResult<i64> {
    let mut banked = 0;
    for item in items(bot, Container::Inventory)? {
        if !can_bank(bot, &item)?
            || (skip_equipped && item.equipped)
            || (skip_favorited && is_favorited(bot, item.id)?)
        {
            continue;
        }
        if to_bank_item(bot, Container::Inventory, &item)? {
            banked += 1;
        }
    }
    Ok(banked)
}

/// VibeSkua `EnsureToBank`: retries up to `maximumTries`, sleeping `actionDelay`.
pub fn ensure_to_bank(bot: &Bot, from: Container, which: NameOrId) -> BotResult<bool> {
    let Some(item) = get_item(bot, from, which)? else {
        return Ok(false);
    };
    if !can_bank(bot, &item)? {
        return Ok(false);
    }
    let (tries, delay) = {
        let o = bot.opts();
        (o.maximum_tries.max(1) as i64, o.action_delay.max(0) as u64)
    };
    let mut i = 0;
    while !to_bank_item(bot, from, &item)? && !bot.should_exit() && player::playing(bot)? {
        i += 1;
        if i >= tries {
            break;
        }
        bot.sleep(delay)?;
    }
    Ok(!contains(bot, from, which, 1)?)
}

// ---------------------------------------------------------------------------------------
// Bank (VibeSkua `ScriptBank`)
// ---------------------------------------------------------------------------------------

fn bank_popup_open(bot: &Bot) -> BotResult<bool> {
    let label: Option<String> = bot.flash.get_opt("ui.mcPopup.currentLabel")?;
    Ok(label.is_some_and(|l| l.eq_ignore_ascii_case("Bank")))
}

/// VibeSkua `Bank.Open`: `world.toggleBank`, unless the bank window is open.
pub fn bank_open(bot: &Bot) -> BotResult<()> {
    if !player::world_loaded(bot)? || !player::logged_in(bot)? || bank_popup_open(bot)? {
        return Ok(());
    }
    bot.flash.call_game_function("world.toggleBank", vec![])
}

/// VibeSkua `Bank.Load(waitForLoad)`: sends `loadBank` (unless the bank window is open) and
/// waits (20 tries) for the `loadBank` answer.
pub fn bank_load(bot: &Bot, wait_for_load: bool) -> BotResult<()> {
    if bank_popup_open(bot)? {
        return Ok(());
    }
    // Forget an answer nobody waited for, so the wait below sees this one.
    bot.state.lock().signals.bank_loaded = false;
    let room = map::room_id(bot)?;
    bot.flash
        .send_packet(&format!("%xt%zm%loadBank%{room}%All%"))?;
    if wait_for_load {
        wait::for_bank_load(bot, 20)?;
    }
    Ok(())
}

/// VibeSkua `Bank.ToInventory(item)`: `bankToInv` if the inventory has space, then waits
/// (14 tries of 50 ms) until it arrived. True when it's in the inventory.
fn bank_to_inventory_item(bot: &Bot, item: &ItemBase) -> BotResult<bool> {
    if !has_space_for(bot, item, 1)? {
        return Ok(false);
    }
    let room = map::room_id(bot)?;
    bot.flash.send_packet(&format!(
        "%xt%zm%bankToInv%{room}%{}%{}%",
        item.id, item.char_item_id
    ))?;
    wait_contains(
        bot,
        Container::Inventory,
        NameOrId::Name(&item.name),
        true,
        14,
        50,
    )?;
    contains(bot, Container::Inventory, NameOrId::Id(item.id), 1)
}

/// `bank.toInventory(name|id)`. (VibeSkua's by-name/ID overloads always return false; this
/// returns whether the item arrived.)
pub fn bank_to_inventory(bot: &Bot, which: NameOrId) -> BotResult<bool> {
    match get_item(bot, Container::Bank, which)? {
        Some(item) => bank_to_inventory_item(bot, &item),
        None => Ok(false),
    }
}

/// VibeSkua `EnsureToInventory(item, loadBank)`: loads the bank first, then retries up to
/// `maximumTries`.
pub fn bank_ensure_to_inventory(bot: &Bot, which: NameOrId, load_bank: bool) -> BotResult<bool> {
    if load_bank {
        bank_load(bot, true)?;
    }
    let Some(item) = get_item(bot, Container::Bank, which)? else {
        return Ok(false);
    };
    if !has_space_for(bot, &item, 1)? {
        return Ok(false);
    }
    let (tries, delay) = {
        let o = bot.opts();
        (o.maximum_tries.max(1) as i64, o.action_delay.max(0) as u64)
    };
    let mut i = 0;
    while !bank_to_inventory_item(bot, &item)? && !bot.should_exit() && player::playing(bot)? {
        i += 1;
        if i >= tries {
            break;
        }
        bot.sleep(delay)?;
    }
    contains(bot, Container::Inventory, which, 1)
}

/// VibeSkua `Bank.Swap(invItem, bankItem)`: `bankSwapInv` when the inventory item can be
/// banked and the bank item fits in its place. True when the bank item is in the inventory.
pub fn bank_swap(bot: &Bot, inventory_item: NameOrId, bank_item: NameOrId) -> BotResult<bool> {
    let Some(bank) = get_item(bot, Container::Bank, bank_item)? else {
        return Ok(false);
    };
    let Some(inv) = get_item(bot, Container::Inventory, inventory_item)? else {
        return Ok(false);
    };
    if !can_bank(bot, &inv)?
        || !has_space_for_json(bot, &bank.game_json(), 1, false, Some(&inv.game_json()))?
    {
        return Ok(false);
    }
    let room = map::room_id(bot)?;
    bot.flash.send_packet(&format!(
        "%xt%zm%bankSwapInv%{room}%{}%{}%{}%{}%",
        inv.id, inv.char_item_id, bank.id, bank.char_item_id
    ))?;
    wait_contains(
        bot,
        Container::Inventory,
        NameOrId::Id(inv.id),
        false,
        14,
        50,
    )?;
    contains(bot, Container::Inventory, NameOrId::Id(bank.id), 1)
}

// ---------------------------------------------------------------------------------------
// InvHelper (VibeSkua `ScriptInventoryHelper`)
// ---------------------------------------------------------------------------------------

/// VibeSkua `InvHelper.Check(item, quantity, moveToInventory)`: temp inventory, inventory,
/// bank (moved to the inventory if asked), then house.
pub fn check(
    bot: &Bot,
    which: NameOrId,
    quantity: i64,
    move_to_inventory: bool,
) -> BotResult<bool> {
    if contains(bot, Container::TempInv, which, quantity)?
        || contains(bot, Container::Inventory, which, quantity)?
    {
        return Ok(true);
    }
    if contains(bot, Container::Bank, which, 1)? {
        if move_to_inventory {
            bank_to_inventory(bot, which)?;
        }
        let from = if move_to_inventory {
            Container::Inventory
        } else {
            Container::Bank
        };
        let have = self::quantity(bot, from, which)?;
        if have >= quantity {
            return Ok(true);
        }
    }
    contains(bot, Container::House, which, 1)
}

// ---------------------------------------------------------------------------------------
// Script API
// ---------------------------------------------------------------------------------------

pub fn dispatch(bot: &Arc<Bot>, module: &str, name: &str, args: Args) -> BotResult<Value> {
    if module == "invHelper" {
        return match name {
            "check" => ok(check(
                bot,
                args.name_or_id(0)?,
                args.i64_or(1, 1),
                args.bool_or(2, true),
            )?),
            _ => Err(BotError::UnknownMethod(format!("{module}.{name}"))),
        };
    }
    let Some(container) = Container::from_module(module) else {
        return Err(BotError::UnknownMethod(format!("{module}.{name}")));
    };
    // Members of every container (VibeSkua `ICheckInventory`, `ILimitedInventory`).
    match name {
        "items" => return ok(items(bot, container)?),
        "slots" => return ok(slots(bot, container)?),
        "usedSlots" => return ok(used_slots(bot, container)?),
        "freeSlots" => return ok(free_slots(bot, container)?),
        "contains" => {
            return ok(contains(
                bot,
                container,
                args.name_or_id(0)?,
                args.i64_or(1, 1),
            )?);
        }
        "containsMany" => {
            let which = name_or_ids(args.value(0));
            let quantity = args.i64_or(1, 1);
            let need_all = args.bool_or(2, true);
            let list = if quantity == 0 {
                Vec::new()
            } else {
                items(bot, container)?
            };
            return ok(contains_many_in(&list, &which, quantity, need_all));
        }
        "getItem" => return ok(get_item(bot, container, args.name_or_id(0)?)?),
        "getQuantity" => return ok(quantity(bot, container, args.name_or_id(0)?)?),
        "isMaxStack" => {
            let which = args.name_or_id(0)?;
            return ok(is_max_stack_in(&matching(bot, container, which)?, which));
        }
        "isEquipped" => {
            return ok(get_item(bot, container, args.name_or_id(0)?)?.is_some_and(|i| i.equipped));
        }
        _ => {}
    }
    match (container, name) {
        (Container::Inventory, "hasSpaceFor") => ok(has_space_for_any(
            bot,
            args.name_or_id(0)?,
            args.i64_or(1, 1),
        )?),
        (Container::Inventory, "equipItem") => ok(equip_item(bot, args.name_or_id(0)?)?),
        (Container::Inventory, "isFavorited") => {
            let id = match args.name_or_id(0)? {
                NameOrId::Id(id) => Some(id),
                which => get_item(bot, container, which)?.map(|i| i.id),
            };
            ok(match id {
                Some(id) => is_favorited(bot, id)?,
                None => false,
            })
        }
        (Container::Inventory, "equippedItems") => ok(equipped_items(bot)?),
        (Container::Inventory, "favoritedItems") => ok(favorited_items(bot, true)?),
        (Container::Inventory, "unfavoritedItems") => ok(favorited_items(bot, false)?),
        (Container::Inventory, "bankAllItems") => ok(bank_all_items(
            bot,
            args.bool_or(0, true),
            args.bool_or(1, true),
        )?),
        (Container::Inventory, "equipUsableItem") => {
            ok(equip_usable_item(bot, args.name_or_id(0)?)?)
        }
        (Container::Inventory | Container::House, "toBank") => {
            ok(to_bank(bot, container, args.name_or_id(0)?)?)
        }
        (Container::Inventory | Container::House, "ensureToBank") => {
            ok(ensure_to_bank(bot, container, args.name_or_id(0)?)?)
        }
        (Container::Bank, "loaded") => ok(bot.state.lock().bank_loaded),
        (Container::Bank, "setLoaded") => {
            bot.state.lock().bank_loaded = args.bool_or(0, false);
            ok(())
        }
        (Container::Bank, "open") => ok(bank_open(bot)?),
        (Container::Bank, "load") => ok(bank_load(bot, args.bool_or(0, true))?),
        (Container::Bank, "toInventory") => ok(bank_to_inventory(bot, args.name_or_id(0)?)?),
        (Container::Bank, "ensureToInventory") => ok(bank_ensure_to_inventory(
            bot,
            args.name_or_id(0)?,
            args.bool_or(1, true),
        )?),
        (Container::Bank, "depositACMisc") => {
            ok(deposit_ac_misc(bot, args.i64_or(0, 0).max(0) as usize)?)
        }
        (Container::Bank, "swap") => ok(bank_swap(bot, args.name_or_id(0)?, args.name_or_id(1)?)?),
        _ => Err(BotError::UnknownMethod(format!("{module}.{name}"))),
    }
}
