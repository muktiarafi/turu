//! The control API's aggregated reads (docs/AQW_MCP_PROPOSAL.md, M2): `/character`,
//! `/inventory`, `/map`, `/quests`, `/quests/data`, `/scripts/search`, `/scripts/info`,
//! `/cbo`, and M3a's `/shop` and `/skills`. Each answers a `turu_api_types` reply, read in as few game calls as it can (a
//! `getMany` where the values are plain paths), so a client over a tunnel needn't fan out ten
//! calls and a script in combat keeps the Flash thread.
//!
//! They run on the control API's threads, which aren't script-marked, so a paused script can't
//! hold them, and only `POST /cbo` and `/scripts/info?download=1` take the agent's lease (they
//! write). A few reach past the game, each throttled where it is:
//!
//! * `/quests` loads the quests asked for into the client (`world.showQuests`, under
//!   `quests::load`'s own spacing) when nothing runs, as a script's `ensureLoad` does.
//! * `/quests/data` downloads `QuestData.json` once when it's missing, one bot at a time
//!   (`shared_job`); afterwards it reads the file, kept as a compact index until the file changes.
//! * `/scripts/search` fetches the repository's index when it's over a day old (an ETag request,
//!   tried at most every 10 minutes, never alongside Search Scripts' tasks or another tab's
//!   update), `/scripts/refresh` fetches it now, and `/scripts/info?download=1` downloads a script
//!   with what it imports; those two wait their turn.
//! * `/map?items=1`, `/map?shops=1` and `/map?quests=1` may download the map's SWF to read its
//!   items, shops or quests (kept per map file afterwards; a map without any, for the session).

use crate::api::inventory::{self, Container as Bag};
use crate::api::{monsters, player, quests};
use crate::error::{BotError, BotResult};
use crate::map_items::{self, Scanner};
use crate::map_quests;
use crate::map_shops;
use crate::models::{Faction, ItemBase, MapItem, MapQuest, MapShop, Monster, Quest, QuestItem};
use crate::paths::Paths;
use crate::quest_cache::{self, QuestData, QuestDataItem, QuestSource};
use crate::repo::{self, ScriptRepo, Status as RepoStatus};
use crate::{Bot, shared_job};
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
pub use turu_api_types::ItemRow;
use turu_api_types::{
    CellMonsters, ClassRank, Container, FactionRank, IndexItem, IndexedQuest, Inventory, MapInfo,
    MapItemRow, MapQuestRow, MapShopRow, MonsterRow, QuestIndex, QuestState, Quests, Requirement,
    Reward, RunInfo, ScriptDetails, ScriptRow, ScriptSearch, Shop, ShopRow, SkillSet, Skills,
};

/// What the reads need from the app: the Search Scripts repository and the map SWF readers, which
/// live in the frontend. A bot's own (set in tests) win over the process's ([`set_script_repo`],
/// [`set_map_item_scanner`], [`set_map_shop_scanner`], [`set_map_quest_scanner`]).
#[derive(Default)]
pub struct Hooks {
    pub script_repo: RwLock<Option<Arc<ScriptRepo>>>,
    pub map_item_scanner: RwLock<Option<&'static Scanner>>,
    pub map_shop_scanner: RwLock<Option<&'static map_shops::Scanner>>,
    pub map_quest_scanner: RwLock<Option<&'static map_quests::Scanner>>,
    /// Map files found to have no items in this bot's session.
    maps_without_items: Mutex<BTreeSet<String>>,
    /// Map files found to open no shops in this bot's session.
    maps_without_shops: Mutex<BTreeSet<String>>,
    /// Map files found to open no quests in this bot's session.
    pub(crate) maps_without_quests: Mutex<BTreeSet<String>>,
    /// Pet files found to open no quests in this bot's session.
    pub(crate) pets_without_quests: Mutex<BTreeSet<String>>,
}

/// Gives the process's repository, making it the first time.
pub type RepoSource = fn() -> Arc<ScriptRepo>;

static SCRIPT_REPO: RwLock<Option<RepoSource>> = RwLock::new(None);
static MAP_ITEM_SCANNER: RwLock<Option<&'static Scanner>> = RwLock::new(None);
static MAP_SHOP_SCANNER: RwLock<Option<&'static map_shops::Scanner>> = RwLock::new(None);
static MAP_QUEST_SCANNER: RwLock<Option<&'static map_quests::Scanner>> = RwLock::new(None);

/// Where the repository `/scripts/search` and `/scripts/info` read comes from: the process's,
/// shared by its tabs, asked for at the first read (making it reads the whole scripts folder).
pub fn set_script_repo(repo: RepoSource) {
    *SCRIPT_REPO.write() = Some(repo);
}

/// The map SWF reader `/map?items=1` uses (the frontend's, over Ruffle's SWF crate).
pub fn set_map_item_scanner(scan: &'static Scanner) {
    *MAP_ITEM_SCANNER.write() = Some(scan);
}

/// The one `/map?shops=1` uses.
pub fn set_map_shop_scanner(scan: &'static map_shops::Scanner) {
    *MAP_SHOP_SCANNER.write() = Some(scan);
}

/// The one `/map?quests=1` uses.
pub fn set_map_quest_scanner(scan: &'static map_quests::Scanner) {
    *MAP_QUEST_SCANNER.write() = Some(scan);
}

/// Whether [`set_script_repo`] was called: without it every `/scripts/*` read answers 501.
pub fn has_script_repo() -> bool {
    SCRIPT_REPO.read().is_some()
}

fn script_repo(bot: &Bot) -> Option<Arc<ScriptRepo>> {
    let own = bot.read_hooks.script_repo.read().clone();
    own.or_else(|| {
        let process = *SCRIPT_REPO.read();
        process.map(|repo| repo())
    })
}

fn map_item_scanner(bot: &Bot) -> Option<&'static Scanner> {
    let own = *bot.read_hooks.map_item_scanner.read();
    own.or_else(|| *MAP_ITEM_SCANNER.read())
}

fn map_shop_scanner(bot: &Bot) -> Option<&'static map_shops::Scanner> {
    let own = *bot.read_hooks.map_shop_scanner.read();
    own.or_else(|| *MAP_SHOP_SCANNER.read())
}

fn map_quest_scanner(bot: &Bot) -> Option<&'static map_quests::Scanner> {
    let own = *bot.read_hooks.map_quest_scanner.read();
    own.or_else(|| *MAP_QUEST_SCANNER.read())
}

/// Why a read failed, for the control API to answer.
#[derive(Debug)]
pub enum ReadError {
    NotLoggedIn,
    /// A parameter is wrong (400).
    Invalid(String),
    /// No such script (404).
    NoScript(String),
    /// The body isn't what the route takes (400).
    InvalidBody(String),
    /// A download the read needed failed (502).
    Failed(String),
    /// A file of Turu's couldn't be read or written (500).
    Io(String),
    /// The game call failed.
    Game(BotError),
    /// This client can't do it (no repository registered, ...).
    NotSupported(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLoggedIn => f.write_str("not logged in"),
            Self::Invalid(s)
            | Self::NoScript(s)
            | Self::InvalidBody(s)
            | Self::Failed(s)
            | Self::Io(s)
            | Self::NotSupported(s) => f.write_str(s),
            Self::Game(e) => write!(f, "{e}"),
        }
    }
}

impl From<BotError> for ReadError {
    fn from(e: BotError) -> Self {
        Self::Game(e)
    }
}

/// Refuses before the world has loaded.
fn in_world(bot: &Bot) -> Result<(), ReadError> {
    if player::logged_in(bot)? && player::world_loaded(bot)? {
        Ok(())
    } else {
        Err(ReadError::NotLoggedIn)
    }
}

/// An integer of a `getMany` answer (numbers, numeric strings); `None` when missing or null.
fn int_of(values: &serde_json::Map<String, Value>, key: &str) -> Option<i64> {
    crate::api::packets::num(values.get(key))
}

fn text_of(values: &serde_json::Map<String, Value>, key: &str) -> String {
    match values.get(key) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// An item as the reads show it.
pub fn item_row(item: &ItemBase) -> ItemRow {
    let slot = crate::gear::Slot::of(&item.equip_slot);
    ItemRow {
        id: item.id,
        name: item.name.trim().to_owned(),
        quantity: item.quantity,
        max_stack: item.max_stack,
        category: item.category.clone(),
        equipped: item.equipped,
        member: item.upgrade,
        ac: item.coins,
        temp: item.temp,
        enhancement_level: item.enhancement_level,
        enhancement: if slot.is_some()
            && (item.enhancement_level > 0 || item.proc_id > 0 || item.enhancement_pattern_id > 0)
        {
            crate::loadouts::known_enhancement_name(item.enhancement_pattern_id, item.proc_id)
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        },
        slot: slot.map(|s| s.label().to_owned()).unwrap_or_default(),
    }
}

/// What runs now, as the API shows it.
pub fn run_infos(bot: &Bot) -> Vec<RunInfo> {
    bot.runs
        .all()
        .into_iter()
        .map(|run| RunInfo {
            id: run.id,
            kind: run.kind.name().to_owned(),
            holder: match run.holder {
                crate::runs::Holder::User => "user",
                crate::runs::Holder::Agent => "agent",
            }
            .to_owned(),
            what: run.what,
            resumed: run.resumed,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// /character
// ---------------------------------------------------------------------------------------

const CHARACTER: [(&str, &str); 20] = [
    ("username", "world.myAvatar.objData.strUsername"),
    ("level", "world.myAvatar.dataLeaf.intLevel"),
    ("xp", "world.myAvatar.objData.intExp"),
    ("xpToLevel", "world.myAvatar.objData.intExpToLevel"),
    ("gold", "world.myAvatar.objData.intGold"),
    ("hp", "world.myAvatar.dataLeaf.intHP"),
    ("hpMax", "world.myAvatar.dataLeaf.intHPMax"),
    ("mp", "world.myAvatar.dataLeaf.intMP"),
    ("mpMax", "world.myAvatar.dataLeaf.intMPMax"),
    ("upgDays", "world.myAvatar.objData.iUpgDays"),
    ("rank", "world.myAvatar.objData.iRank"),
    ("cp", "world.myAvatar.objData.iCurCP"),
    ("cpToRank", "world.myAvatar.objData.iCPToRank"),
    ("boostGold", "world.myAvatar.objData.iBoostG"),
    ("boostXp", "world.myAvatar.objData.iBoostXP"),
    ("boostRep", "world.myAvatar.objData.iBoostRep"),
    ("boostClass", "world.myAvatar.objData.iBoostCP"),
    ("map", "world.strMapName"),
    ("cell", "world.strFrame"),
    ("factions", "world.myAvatar.factions"),
];

/// `GET /character`: the character, in two game calls: one for the values, one for the equipped
/// items (filtered in the game, not the whole inventory: a member's is large).
pub fn character(bot: &Bot) -> Result<turu_api_types::Character, ReadError> {
    in_world(bot)?;
    let values = bot.flash.get_many(&CHARACTER)?;
    let int = |key: &str| int_of(&values, key).unwrap_or(0);
    let equipped = inventory::equipped_items(bot)?;
    let class = equipped
        .iter()
        .find(|i| i.is_class())
        .map(|class| ClassRank {
            name: class.name.trim().to_owned(),
            rank: int("rank"),
            points: int("cp"),
            points_to_rank: int("cpToRank"),
        });
    let factions = match values.get("factions") {
        Some(Value::Array(factions)) => factions
            .iter()
            .filter_map(|f| serde_json::from_value::<Faction>(f.clone()).ok())
            .map(|f| FactionRank {
                id: f.id,
                name: f.name.trim().to_owned(),
                rank: f.rank,
                rep: f.total_rep,
                remaining_rep: (f.required_rep - f.rep).max(0),
            })
            .collect(),
        _ => Vec::new(),
    };
    let boosts = [
        ("gold", "boostGold"),
        ("xp", "boostXp"),
        ("rep", "boostRep"),
        ("class", "boostClass"),
    ]
    .into_iter()
    .filter(|(_, key)| int(key) > 0)
    .map(|(kind, _)| kind.to_owned())
    .collect();
    Ok(turu_api_types::Character {
        username: text_of(&values, "username"),
        level: int("level"),
        xp: int("xp"),
        xp_to_level: int("xpToLevel"),
        gold: int("gold"),
        health: int("hp"),
        max_health: int("hpMax"),
        mana: int("mp"),
        max_mana: int("mpMax"),
        // `iUpgDays` is -1 for a free player.
        member: int_of(&values, "upgDays").is_some_and(|d| d >= 0),
        map: text_of(&values, "map"),
        cell: text_of(&values, "cell"),
        class,
        equipped: equipped.iter().map(item_row).collect(),
        factions,
        boosts,
        runs: run_infos(bot),
    })
}

// ---------------------------------------------------------------------------------------
// /inventory
// ---------------------------------------------------------------------------------------

/// Maximum items returned per container by [`inventory`] unless `full` is `true`.
pub const MAX_INVENTORY_ITEMS: usize = Container::MAX_ITEMS;

/// The containers `/inventory` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Inventory,
    Temp,
    House,
    Bank,
}

impl Which {
    pub const ALL: [Self; 4] = [Self::Inventory, Self::Temp, Self::House, Self::Bank];

    /// `container=`'s names: `inventory`, `temp`, `house`, `bank`, `all`.
    pub fn parse(text: &str) -> Option<Vec<Self>> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "" | "all" => Self::ALL.to_vec(),
            "inventory" | "inv" | "bag" => vec![Self::Inventory],
            "temp" | "tempinv" => vec![Self::Temp],
            "house" => vec![Self::House],
            "bank" => vec![Self::Bank],
            _ => return None,
        })
    }

    fn bag(self) -> Bag {
        match self {
            Self::Inventory => Bag::Inventory,
            Self::Temp => Bag::TempInv,
            Self::House => Bag::House,
            Self::Bank => Bag::Bank,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Temp => "temp",
            Self::House => "house",
            Self::Bank => "bank",
        }
    }
}

/// `q` matches an item: its name, category, enhancement name, or formatted enhancement label
/// contains it (ignoring case), or it's the item's ID.
fn item_matches(item: &ItemBase, q: &str) -> bool {
    let q = q.trim();
    if q.is_empty() {
        return true;
    }
    let q_lower = q.to_lowercase();
    if item.name.to_lowercase().contains(&q_lower)
        || item.category.to_lowercase().contains(&q_lower)
    {
        return true;
    }
    if q.parse::<i64>().is_ok_and(|id| id == item.id) {
        return true;
    }
    if crate::gear::Slot::of(&item.equip_slot).is_some()
        && (item.enhancement_level > 0 || item.proc_id > 0 || item.enhancement_pattern_id > 0)
    {
        let enh =
            crate::loadouts::known_enhancement_name(item.enhancement_pattern_id, item.proc_id)
                .unwrap_or("");
        if !enh.is_empty() && enh.to_lowercase().contains(&q_lower) {
            return true;
        }
        let label = crate::loadouts::format_enhancement_label(item.enhancement_level, enh);
        if !label.is_empty() && label.to_lowercase().contains(&q_lower) {
            return true;
        }
    }
    false
}

/// `GET /inventory`: the containers asked for, their slots and their items (`q` filters them).
/// The bank is read only when it was loaded this session; this never loads it. At most
/// [`Container::MAX_ITEMS`] of each container, or every one with `full`.
pub fn inventory(
    bot: &Bot,
    which: &[Which],
    q: Option<&str>,
    full: bool,
) -> Result<Inventory, ReadError> {
    in_world(bot)?;
    let (bank_loaded, bank_loaded_at) = {
        let state = bot.state.lock();
        (state.bank_loaded, state.bank_loaded_at)
    };
    let mut paths = vec![
        ("bagSlots", "world.myAvatar.objData.iBagSlots"),
        ("bankSlots", "world.myAvatar.objData.iBankSlots"),
        ("houseSlots", "world.myAvatar.objData.iHouseSlots"),
        ("bankCount", "world.myAvatar.iBankCount"),
    ];
    for w in which {
        if *w != Which::Bank || bank_loaded {
            paths.push((w.key(), w.bag().items_path()));
        }
    }
    let values = bot.flash.get_many(&paths)?;
    let int = |key: &str| int_of(&values, key).unwrap_or(0);
    let mut out = Inventory::default();
    for &w in which {
        let items = match values.get(w.key()) {
            Some(Value::Array(items)) => inventory::parse_items(items.clone()),
            _ => Vec::new(),
        };
        let used = match w {
            // The bag pool only, as the game counts it (house items and the like aren't in it).
            Which::Inventory => inventory::used_slots(bot, Bag::Inventory)?,
            Which::Bank => int("bankCount"),
            Which::Temp | Which::House => items.len() as i64,
        };
        let matching: Vec<ItemRow> = items
            .iter()
            .filter(|i| q.is_none_or(|q| item_matches(i, q)))
            .map(item_row)
            .collect();
        let container = Container {
            slots: match w {
                Which::Inventory => Some(int("bagSlots")),
                Which::Bank => Some(int("bankSlots")),
                Which::House => Some(int("houseSlots")),
                Which::Temp => None,
            },
            used,
            loaded: (w == Which::Bank).then_some(bank_loaded),
            as_of: (w == Which::Bank && bank_loaded)
                .then_some(bank_loaded_at)
                .flatten(),
            matched: matching.len(),
            items: {
                let most = if full {
                    usize::MAX
                } else {
                    Container::MAX_ITEMS
                };
                matching.into_iter().take(most).collect()
            },
        };
        match w {
            Which::Inventory => out.inventory = Some(container),
            Which::Temp => out.temp = Some(container),
            Which::House => out.house = Some(container),
            Which::Bank => out.bank = Some(container),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// /map
// ---------------------------------------------------------------------------------------

const MAP: [(&str, &str); 5] = [
    ("map", "world.strMapName"),
    ("room", "world.strAreaName"),
    ("cell", "world.strFrame"),
    ("pad", "world.strPad"),
    ("users", "world.areaUsers"),
];

/// What `find` reads from the current map's SWF. It keeps only results that found something, so a
/// map without any is remembered in `empty`: it isn't downloaded and read again each time.
fn from_map_file<T>(
    bot: &Bot,
    empty: &Mutex<BTreeSet<String>>,
    find: impl FnOnce() -> BotResult<Vec<T>>,
) -> BotResult<Vec<T>> {
    let current = || bot.state.lock().map_file_path.clone().unwrap_or_default();
    let file = current();
    if !file.is_empty() && empty.lock().contains(&file) {
        return Ok(Vec::new());
    }
    let found = find()?;
    // Only when the map didn't change meanwhile: `find` read the current one.
    if found.is_empty() && !file.is_empty() && current() == file {
        empty.lock().insert(file);
    }
    Ok(found)
}

pub(crate) fn monster_row(m: &Monster) -> MonsterRow {
    MonsterRow {
        id: m.id,
        map_id: m.map_id,
        name: m.name.trim().to_owned(),
        level: m.level,
        hp: m.hp,
        max_hp: m.max_hp,
        alive: m.alive(),
    }
}

/// `GET /map`: the map, its cells and monsters, how many players are in it (their names with
/// `players`), its items with `items`, the shops it opens with `shops`, and the quests it opens
/// with `quests` (read from its SWF).
pub fn map(
    bot: &Bot,
    players: bool,
    items: bool,
    shops: bool,
    quests: bool,
) -> Result<MapInfo, ReadError> {
    in_world(bot)?;
    let values = bot.flash.get_many(&MAP)?;
    let users: Vec<String> = match values.get("users") {
        Some(Value::Array(users)) => users
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    // As the engine reads them (the frame labels' names), not their objects through `getMany`.
    let cells = crate::api::map::cells(bot)?;
    let mut by_cell: Vec<CellMonsters> = Vec::new();
    for m in monsters::map_monsters(bot)? {
        let row = monster_row(&m);
        match by_cell.iter_mut().find(|c| c.cell == m.cell) {
            Some(cell) => cell.monsters.push(row),
            None => by_cell.push(CellMonsters {
                cell: m.cell.clone(),
                monsters: vec![row],
            }),
        }
    }
    let mut info = MapInfo {
        map: text_of(&values, "map"),
        room: text_of(&values, "room"),
        cell: text_of(&values, "cell"),
        pad: text_of(&values, "pad"),
        cells,
        monsters: by_cell,
        player_count: users.len(),
        players: players.then_some(users),
        map_items: None,
        map_items_error: None,
        map_shops: None,
        map_shops_error: None,
        map_quests: None,
        map_quests_error: None,
    };
    if items {
        let found = map_item_scanner(bot)
            .ok_or_else(|| "this client can't read map items".to_owned())
            .and_then(|scan| {
                from_map_file(bot, &bot.read_hooks.maps_without_items, || {
                    map_items::find(bot, scan, false)
                })
                .map_err(|e| e.to_string())
            });
        match found {
            Ok(found) => {
                let row = |i: MapItem| MapItemRow {
                    id: i.id,
                    quest_id: i.quest_id,
                };
                info.map_items = Some(found.into_iter().map(row).collect());
            }
            Err(e) => info.map_items_error = Some(e),
        }
    }
    if shops {
        let found = map_shop_scanner(bot)
            .ok_or_else(|| "this client can't read map shops".to_owned())
            .and_then(|scan| {
                from_map_file(bot, &bot.read_hooks.maps_without_shops, || {
                    map_shops::find(bot, scan)
                })
                .map_err(|e| e.to_string())
            });
        match found {
            Ok(found) => {
                let row = |s: MapShop| MapShopRow {
                    id: s.id,
                    name: s.name,
                };
                info.map_shops = Some(found.into_iter().map(row).collect());
            }
            Err(e) => info.map_shops_error = Some(e),
        }
    }
    if quests {
        let found = map_quest_scanner(bot)
            .ok_or_else(|| "this client can't read map quests".to_owned())
            .and_then(|scan| map_quests::find_map(bot, scan).map_err(|e| e.to_string()));
        match found {
            Ok(mut found) => {
                if !found.is_empty() {
                    if let Ok(loaded) = crate::api::quests::tree(bot) {
                        for mq in &mut found {
                            if let Some(q) = loaded.iter().find(|q| q.id == mq.id) {
                                mq.name = q.name.trim().to_owned();
                            }
                        }
                    }
                    map_quests::fill_names_from_cache(bot, &mut found);
                }
                let row = |q: MapQuest| MapQuestRow {
                    id: q.id,
                    name: q.name,
                };
                info.map_quests = Some(found.into_iter().map(row).collect());
            }
            Err(e) => info.map_quests_error = Some(e),
        }
    }
    Ok(info)
}

// ---------------------------------------------------------------------------------------
// /quests
// ---------------------------------------------------------------------------------------

/// The most quests `/quests?id=` takes at once.
pub const MAX_QUEST_IDS: usize = 10;

/// How long `/quests` waits for the game to load the quests asked for.
const QUEST_LOAD_WAIT: Duration = Duration::from_secs(10);

fn requirement(item: &QuestItem, have: &[ItemBase]) -> Requirement {
    Requirement {
        id: item.id,
        name: item.name.clone(),
        quantity: item.quantity,
        have: inventory::quantity_in(have, crate::api::NameOrId::Id(item.id)),
        temp: item.temp,
    }
}

/// A quest's rewards: `oRewards` (which has the names), each with its drop rate from `reward`
/// (which has only IDs, quantities and rates) when it has one; a `reward` entry `oRewards` lacks
/// comes last, by ID.
fn rewards<'a>(
    named: impl IntoIterator<Item = (i64, String, i64)>,
    rated: impl IntoIterator<Item = (i64, i64, Option<f64>)> + 'a,
) -> Vec<Reward> {
    let mut out: Vec<Reward> = named
        .into_iter()
        .map(|(id, name, quantity)| Reward {
            id,
            name,
            quantity,
            rate: None,
        })
        .collect();
    for (id, quantity, rate) in rated {
        match out.iter_mut().find(|r| r.id == id) {
            Some(reward) => reward.rate = rate.or(reward.rate),
            None => out.push(Reward {
                id,
                name: String::new(),
                quantity,
                rate,
            }),
        }
    }
    out
}

/// `world.questTree.<id>.reward`'s drop rates (`iRate`), by item ID.
fn reward_rates(raw: Option<&Value>) -> Vec<(i64, i64, Option<f64>)> {
    let entries: Vec<&Value> = match raw {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Object(items)) => items.values().collect(),
        _ => Vec::new(),
    };
    entries
        .into_iter()
        .filter_map(|r| {
            let id = crate::api::packets::num(r.get("ItemID"))?;
            let quantity = crate::api::packets::num(r.get("iQty")).unwrap_or(1);
            let rate = r.get("iRate").and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            });
            Some((id, quantity, rate))
        })
        .collect()
}

/// `GET /quests[?id=]`: the quests asked for, with what this character has of each requirement;
/// without IDs, the quests in progress. Quests the client hasn't loaded are loaded first (all in
/// one request, waiting up to 10 s), unless something runs: a script's quest packets come first,
/// so they're answered as `missing` with a `note`.
pub fn quests(bot: &Bot, ids: &[i64]) -> Result<Quests, ReadError> {
    in_world(bot)?;
    let mut unique: Vec<i64> = Vec::with_capacity(ids.len());
    for &id in ids {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    let mut found: Vec<Quest> = Vec::new();
    let mut missing: Vec<i64> = Vec::new();
    let mut note = None;
    if unique.is_empty() {
        let tree = quests::tree(bot)?;
        let hidden = quests::unacknowledged_quest_ids(bot);
        found = tree
            .into_iter()
            .filter(|q| q.active() && !hidden.contains(&q.id))
            .collect();
    } else {
        for &id in &unique {
            match quests::get(bot, id)? {
                Some(quest) => found.push(quest),
                None => missing.push(id),
            }
        }
        let busy = !bot.runs.all().is_empty() || bot.scheduler.is_running();
        if !missing.is_empty() && busy {
            note = Some(
                "not loaded: something runs, and its quest packets come first; ask again when \
                 it has stopped"
                    .to_owned(),
            );
        } else if !missing.is_empty() {
            quests::load(bot, &missing)?;
            let start = std::time::Instant::now();
            while !missing.is_empty() && start.elapsed() < QUEST_LOAD_WAIT {
                std::thread::sleep(Duration::from_millis(250));
                let mut still = Vec::new();
                for &id in &missing {
                    match quests::get(bot, id)? {
                        Some(quest) => found.push(quest),
                        None => still.push(id),
                    }
                }
                missing = still;
            }
            // In the order asked for.
            found.sort_by_key(|q| unique.iter().position(|id| *id == q.id));
        }
    }
    if found.is_empty() {
        return Ok(Quests {
            quests: Vec::new(),
            missing,
            note,
            registered: bot.quests.registered(),
        });
    }
    // One read for everything the answers need besides the chain values: both bags (the bank
    // isn't counted, as turn-ins don't), membership, level, and each quest's drop rates.
    let reward_paths: Vec<(String, String)> = found
        .iter()
        .map(|q| {
            (
                format!("reward{}", q.id),
                format!("world.questTree.{}.reward", q.id),
            )
        })
        .collect();
    let mut paths: Vec<(&str, &str)> = vec![
        ("inventory", Bag::Inventory.items_path()),
        ("temp", Bag::TempInv.items_path()),
        ("upgDays", "world.myAvatar.objData.iUpgDays"),
        ("level", "world.myAvatar.dataLeaf.intLevel"),
    ];
    paths.extend(reward_paths.iter().map(|(k, p)| (k.as_str(), p.as_str())));
    let values = bot.flash.get_many(&paths)?;
    let bag = |key: &str| match values.get(key) {
        Some(Value::Array(items)) => inventory::parse_items(items.clone()),
        _ => Vec::new(),
    };
    let inventory_items = bag("inventory");
    let mut have = inventory_items.clone();
    have.extend(bag("temp"));
    let member = int_of(&values, "upgDays").is_some_and(|d| d >= 0);
    let level = int_of(&values, "level").unwrap_or(0);
    let mut states = Vec::with_capacity(found.len());
    for quest in found {
        let chain = quests::chain_value(bot, &quest)?;
        let unlocked = chain.is_none_or(|v| v >= quest.value - 1);
        let completed_before = chain.is_none_or(|v| v >= quest.value);
        let daily_done = !quest.field.is_empty() && quests::daily_complete(bot, &quest)?;
        let available = !daily_done
            && unlocked
            && quests::may_accept(bot, &quest, member, level, Some(&inventory_items))?;
        let rewards = rewards(
            quest
                .rewards
                .iter()
                .map(|r| (r.id, r.name.clone(), r.quantity)),
            reward_rates(values.get(&format!("reward{}", quest.id))),
        );
        let in_progress = quests::is_in_progress(bot, quest.id)?;
        states.push(QuestState {
            id: quest.id,
            name: quest.name.trim().to_owned(),
            level: quest.level,
            member: quest.upgrade,
            once: quest.once,
            in_progress,
            completable: in_progress && quest.completable(),
            unlocked,
            completed_before,
            daily_done,
            available,
            requirements: quest
                .requirements
                .iter()
                .map(|r| requirement(r, &have))
                .collect(),
            accept_requirements: quest
                .accept_requirements
                .iter()
                .map(|r| requirement(r, &have))
                .collect(),
            rewards,
        });
    }
    Ok(Quests {
        quests: states,
        missing,
        note,
        registered: bot.quests.registered(),
    })
}

// ---------------------------------------------------------------------------------------
// /quests/data
// ---------------------------------------------------------------------------------------

/// The quest data as a compact index, and the file's state it was read from.
struct Cached {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    quests: Arc<Vec<IndexedQuest>>,
}

/// One per process: the file is the data folder's, shared by the tabs.
static QUEST_INDEX: Mutex<Option<Cached>> = Mutex::new(None);

/// How long a bot waits while another downloads the quest data: with the download's own 120 s,
/// the request stays under the MCP server's 150 s.
const QUEST_DATA_WAIT: Duration = Duration::from_secs(25);

fn index_item(item: &QuestDataItem) -> IndexItem {
    IndexItem {
        id: item.id,
        name: item.name.clone().unwrap_or_default(),
        quantity: item.quantity,
        temp: item.temp,
        member: item.upgrade,
        rate: item.rate,
    }
}

fn indexed(quest: &QuestData) -> IndexedQuest {
    // `Rewards` has the names and flags, `SimpleRewards` (the game's `reward`) the drop rates.
    let mut rewards: Vec<IndexItem> = quest.rewards.iter().map(index_item).collect();
    for rated in &quest.simple_rewards {
        match rewards.iter_mut().find(|r| r.id == rated.id) {
            Some(reward) => reward.rate = rated.rate.or(reward.rate),
            None => rewards.push(index_item(rated)),
        }
    }
    for reward in &mut rewards {
        reward.name = reward.name.trim().to_owned();
    }
    IndexedQuest {
        id: quest.id,
        name: quest.name.trim().to_owned(),
        level: quest.level,
        member: quest.upgrade,
        once: quest.once,
        gold: quest.gold,
        xp: quest.xp,
        required_class_id: quest.required_class_id,
        required_class_points: quest.required_class_points,
        required_faction_id: quest.required_faction_id,
        required_faction_rep: quest.required_faction_rep,
        requirements: quest.requirements.iter().map(index_item).collect(),
        accept_requirements: quest.accept_requirements.iter().map(index_item).collect(),
        rewards,
    }
}

/// The index of the file at `path`, read again when its size or time changed. The file's stamp
/// and its text come from one open file; the cache's lock is held only to look and to store, not
/// while 20 MB are read and parsed.
fn index_of(path: &Path) -> Result<Arc<Vec<IndexedQuest>>, String> {
    use std::io::Read as _;
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = std::fs::File::open(path).map_err(failed)?;
    let meta = file.metadata().map_err(failed)?;
    let stamp = (
        meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        meta.len(),
    );
    if let Some(cached) = QUEST_INDEX.lock().as_ref()
        && cached.path == path
        && (cached.modified, cached.len) == stamp
    {
        return Ok(cached.quests.clone());
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(failed)?;
    let quests = quest_cache::parse(&text).map_err(failed)?;
    let quests: Arc<Vec<IndexedQuest>> = Arc::new(quests.iter().map(indexed).collect());
    *QUEST_INDEX.lock() = Some(Cached {
        path: path.to_owned(),
        modified: stamp.0,
        len: stamp.1,
        quests: quests.clone(),
    });
    Ok(quests)
}

/// Downloads the game's quest data from `source` when there is none yet, one bot at a time (a bot
/// that finds another downloading waits for it a while). Whether this call downloaded it.
pub(crate) fn ensure_quest_data(
    paths: &Paths,
    source: &dyn QuestSource,
) -> Result<bool, ReadError> {
    let path = paths.quest_data_file();
    if path.is_file() {
        return Ok(false);
    }
    let dir = shared_job::dir(&paths.root);
    let held = shared_job::hold_waiting(&dir, "quest-data", QUEST_DATA_WAIT)
        .map_err(|e| ReadError::Io(format!("{}: {e}", dir.display())))?;
    if held.is_none() {
        return Err(ReadError::Failed(
            "another bot is still downloading the quest data: ask again shortly".into(),
        ));
    }
    // Another bot may have downloaded it while this one waited.
    if path.is_file() {
        return Ok(false);
    }
    quest_cache::download(&path, source).map_err(ReadError::Failed)?;
    Ok(true)
}

/// `GET /quests/data`: quests of the game's quest data by ID or by name (or ID digits), at most
/// [`QuestIndex::MAX_QUESTS`]. Downloads the data from `source` the first time
/// ([`ensure_quest_data`]).
pub fn quest_index(
    paths: &Paths,
    source: &dyn QuestSource,
    ids: &[i64],
    q: Option<&str>,
) -> Result<QuestIndex, ReadError> {
    if ids.is_empty() && q.is_none_or(|q| q.trim().is_empty()) {
        return Err(ReadError::Invalid("give id or q".into()));
    }
    let path = paths.quest_data_file();
    let downloaded = ensure_quest_data(paths, source)?;
    let all = index_of(&path).map_err(ReadError::Io)?;
    let matching: Vec<&IndexedQuest> = if ids.is_empty() {
        let q = q.unwrap_or_default().trim().to_lowercase();
        all.iter()
            .filter(|quest| {
                quest.name.to_lowercase().contains(&q) || quest.id.to_string().contains(&q)
            })
            .collect()
    } else {
        let mut unique: Vec<i64> = Vec::new();
        for id in ids {
            if !unique.contains(id) {
                unique.push(*id);
            }
        }
        unique
            .iter()
            .filter_map(|id| all.iter().find(|quest| quest.id == *id))
            .collect()
    };
    Ok(QuestIndex {
        matched: matching.len(),
        quests: matching
            .into_iter()
            .take(QuestIndex::MAX_QUESTS)
            .cloned()
            .collect(),
        total: all.len(),
        downloaded,
    })
}

// ---------------------------------------------------------------------------------------
// /scripts/search, /scripts/info
// ---------------------------------------------------------------------------------------

/// How old the repository's index may be before a search fetches it again.
const INDEX_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

fn status_name(status: RepoStatus) -> &'static str {
    match status {
        RepoStatus::NotDownloaded => "not_downloaded",
        RepoStatus::UpToDate => "up_to_date",
        RepoStatus::Outdated => "outdated",
        RepoStatus::Modified => "modified",
        RepoStatus::Local => "local",
        RepoStatus::Removed => "removed",
    }
}

/// A description cut to a few lines: the rows are for choosing, `/scripts/info` has the rest.
fn short(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", text[..i].trim_end()),
        None => text.to_owned(),
    }
}

fn script_row(entry: &repo::Entry, description: usize) -> ScriptRow {
    ScriptRow {
        path: entry.info.path.clone(),
        name: entry.info.name.clone(),
        description: short(&entry.info.description, description),
        tags: entry.info.tags.clone(),
        status: status_name(entry.status).to_owned(),
        ..ScriptRow::default()
    }
}

fn repo_of(bot: &Bot) -> Result<Arc<ScriptRepo>, ReadError> {
    script_repo(bot).ok_or_else(|| {
        ReadError::NotSupported("this client has no script repository to search".into())
    })
}

/// How long after a fetch of the index (one that failed included) the next may be tried.
const INDEX_RETRY: Duration = Duration::from_secs(10 * 60);

/// How long a download waits for another tab updating the scripts.
const SCRIPTS_WAIT: Duration = Duration::from_secs(25);

/// Whether the index was fetched less than `max_age` ago.
fn is_fresh(repo: &ScriptRepo, max_age: Duration) -> bool {
    repo.snapshot()
        .fetched_ago()
        .is_some_and(|age| age < max_age)
}

/// Fetches the index when it was never fetched or is over a day old (headless skips the
/// launch update), at most every 10 minutes, never alongside Search Scripts' own tasks or another
/// tab updating the scripts (`script-update`, the launch update's lock). A failure is logged: the
/// old index answers.
fn refresh_index(repo: &ScriptRepo, root: &Path) {
    if repo.is_behind() {
        repo.run_here("Script list", ScriptRepo::catch_up);
    }
    if is_fresh(repo, INDEX_MAX_AGE) {
        return;
    }
    // Search Scripts' slot first, then the lock other processes share: the order its own tasks
    // take them in. A try counts only once both are held.
    let fetched = repo.run_here("Script list", |repo| {
        let held = match shared_job::try_hold(&shared_job::dir(root), "script-update") {
            Ok(Some(held)) => held,
            Ok(None) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        if !repo.may_try(INDEX_RETRY) {
            return Ok(());
        }
        let fetched = repo.refresh().map(drop);
        drop(held);
        fetched
    });
    if let Some(Err(e)) = fetched {
        tracing::warn!("Scripts: couldn't fetch the index: {e}");
    }
}

/// Runs `work` with Search Scripts' slot and then the lock other processes share, waiting up to
/// [`SCRIPTS_WAIT`] for each.
fn change_scripts<T>(
    bot: &Bot,
    repo: &ScriptRepo,
    task: &str,
    work: impl FnOnce(&ScriptRepo) -> Result<T, ReadError>,
) -> Result<T, ReadError> {
    let dir = shared_job::dir(&bot.paths.root);
    repo.run_waiting(task, SCRIPTS_WAIT, |repo| {
        let held = shared_job::hold_waiting(&dir, "script-update", SCRIPTS_WAIT)
            .map_err(|e| ReadError::Io(format!("{}: {e}", dir.display())))?;
        if held.is_none() {
            return Err(ReadError::Failed(
                "another tab is updating the scripts: ask again shortly".into(),
            ));
        }
        work(repo)
    })
    .unwrap_or_else(|| {
        Err(ReadError::Failed(
            "Search Scripts is busy with another task: ask again shortly".into(),
        ))
    })
}

/// `POST /scripts/refresh`: fetches the index now (an ETag request, so nothing new costs little).
pub fn refresh_scripts(bot: &Bot) -> Result<turu_api_types::ScriptsRefreshed, ReadError> {
    let repo = repo_of(bot)?;
    let message = change_scripts(bot, &repo, "Script list", |repo| {
        repo.refresh().map_err(ReadError::Failed)
    })?;
    let snapshot = repo.snapshot();
    Ok(turu_api_types::ScriptsRefreshed {
        message,
        commit: snapshot.commit,
        fetched: snapshot.fetched,
    })
}

/// `/scripts/search`'s `status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptStatusFilter {
    /// In the scripts folder, whatever its version.
    Downloaded,
    /// The repository has a newer one.
    Outdated,
    /// The user's own, not in the repository.
    Local,
}

impl ScriptStatusFilter {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "downloaded" => Self::Downloaded,
            "outdated" => Self::Outdated,
            "local" => Self::Local,
            _ => return None,
        })
    }

    fn takes(self, status: RepoStatus) -> bool {
        match self {
            Self::Downloaded => status.is_downloaded(),
            Self::Outdated => status == RepoStatus::Outdated,
            Self::Local => status == RepoStatus::Local,
        }
    }
}

/// `/scripts/search`'s `sort`. With `q`, how well a script matches comes first, as in Search
/// Scripts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScriptSort {
    #[default]
    Name,
    /// Last changed first; scripts without a date last.
    Updated,
    /// Largest first.
    Size,
}

impl ScriptSort {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "name" => Self::Name,
            "updated" => Self::Updated,
            "size" => Self::Size,
            _ => return None,
        })
    }
}

/// `/scripts/search`'s filters, all of which a script must pass.
#[derive(Debug, Clone, Default)]
pub struct ScriptFilter {
    /// In the name, description, path or tags (VibeSkua's All scope).
    pub q: Option<String>,
    /// One of its tags, ignoring case.
    pub tag: Option<String>,
    /// A map its source names, ignoring case.
    pub map: Option<String>,
    /// A folder of its path starts with it (`farm`, `nation`, ...).
    pub category: Option<String>,
    pub status: Option<ScriptStatusFilter>,
    pub sort: ScriptSort,
    /// How many matches to skip: the next page's start.
    pub offset: usize,
    pub limit: usize,
    /// Each row's size and date, and the categories (a picker's, not an agent's).
    pub details: bool,
    /// Leaves out the scripts a link leads to outside the scripts folder: the monitor and the
    /// agent can't load them, nor see what's in them.
    pub confined: bool,
}

/// `GET /scripts/search`: the scripts (not the libraries) that pass every filter, best match
/// first.
pub fn script_search(bot: &Bot, filter: &ScriptFilter) -> Result<ScriptSearch, ReadError> {
    let repo = repo_of(bot)?;
    refresh_index(&repo, &bot.paths.root);
    let snapshot = repo.snapshot();
    let q = filter.q.as_deref().unwrap_or_default();
    let mut found: Vec<(u8, &repo::Entry)> = snapshot
        .entries
        .iter()
        .filter(|e| !e.info.library)
        .filter(|e| filter.status.is_none_or(|s| s.takes(e.status)))
        // What's told of the others comes from the repository's list.
        .filter(|e| {
            !filter.confined
                || !matches!(e.status, RepoStatus::Local | RepoStatus::Removed)
                || repo
                    .local_path(&e.info.path)
                    .is_some_and(|file| stays_inside(bot, &file))
        })
        .filter(|e| {
            filter.tag.as_deref().is_none_or(|t| {
                e.info
                    .tags
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case(t.trim()))
            })
        })
        .filter(|e| {
            filter.map.as_deref().is_none_or(|m| {
                e.info
                    .maps
                    .iter()
                    .any(|map| map.eq_ignore_ascii_case(m.trim()))
            })
        })
        .filter(|e| {
            filter
                .category
                .as_deref()
                .is_none_or(|c| repo::in_category(&e.info, c.trim()))
        })
        .filter_map(|e| repo::search_rank(&e.info, q, repo::Scope::All).map(|rank| (rank, e)))
        .collect();
    found.sort_by_cached_key(|(rank, e)| {
        let (updated, size) = match filter.sort {
            ScriptSort::Name => ("", 0),
            ScriptSort::Updated => (e.info.updated.as_str(), 0),
            ScriptSort::Size => ("", e.info.size),
        };
        (
            *rank,
            Reverse((updated, size)),
            e.info.name.to_lowercase(),
            e.info.path.as_str(),
        )
    });
    let limit = filter.limit.clamp(1, ScriptSearch::MAX_LIMIT);
    let categories = filter.details.then(|| {
        let folders: BTreeSet<&str> = snapshot
            .entries
            .iter()
            .filter(|e| !e.info.library)
            .filter_map(|e| e.info.category())
            .collect();
        folders.into_iter().map(str::to_owned).collect()
    });
    Ok(ScriptSearch {
        matched: found.len(),
        scripts: found
            .into_iter()
            .skip(filter.offset)
            .take(limit)
            .map(|(_, e)| {
                let mut row = script_row(e, 200);
                if filter.details {
                    row.size = Some(e.info.size);
                    row.updated = Some(e.info.updated.clone()).filter(|at| !at.is_empty());
                }
                row
            })
            .collect(),
        commit: snapshot.commit.clone(),
        fetched: snapshot.fetched.clone(),
        categories,
    })
}

/// `GET /scripts/core-docs`: the repository's reference of the Core libraries, fetched at the
/// index's commit the first time it's asked for (the index too, when never fetched).
pub fn core_docs(bot: &Bot) -> Result<turu_api_types::CoreDocs, ReadError> {
    let repo = repo_of(bot)?;
    if repo.snapshot().commit.is_empty() {
        refresh_index(&repo, &bot.paths.root);
    }
    let docs = repo.core_docs().map_err(ReadError::Failed)?;
    Ok(turu_api_types::CoreDocs {
        commit: docs.commit,
        text: docs.text,
    })
}

/// `GET /scripts/info?path=[&download=1]`: a script's header, maps, imports and Script Options
/// (read by running its top level in a runtime of its own, where bot calls fail). `path` is
/// relative to the scripts folder and stays in it. With `download`, a script of the repository
/// is downloaded first with what it imports, one bot at a time.
pub fn script_info(bot: &Bot, path: &str, download: bool) -> Result<ScriptDetails, ReadError> {
    let repo = repo_of(bot)?;
    let path = path.trim().trim_start_matches('/').replace('\\', "/");
    let path = if Path::new(&path).extension().is_none() {
        format!("{path}.ts")
    } else {
        path
    };
    let Some(local) = repo.local_path(&path) else {
        return Err(ReadError::Invalid(format!(
            "{path} isn't a path in the scripts folder"
        )));
    };
    let find = |repo: &ScriptRepo| {
        repo.snapshot()
            .entries
            .iter()
            .find(|e| e.info.path == path)
            .cloned()
    };
    if repo.is_behind() {
        // Another process may have found it, or a newer version of it, since.
        if download {
            repo.run_waiting("Script list", SCRIPTS_WAIT, ScriptRepo::catch_up);
        } else {
            repo.run_here("Script list", ScriptRepo::catch_up);
        }
    }
    let mut entry = find(&repo);
    if entry.is_none() && !local.is_file() {
        if download {
            // Picked from another machine's newer list, or sent to several bots before this
            // folder has one: their turn at fetching it, then what it found.
            change_scripts(bot, &repo, "Script list", |repo| {
                repo.catch_up();
                if find(repo).is_none()
                    && !is_fresh(repo, INDEX_RETRY)
                    && repo.may_try(INDEX_RETRY)
                    && let Err(e) = repo.refresh()
                {
                    return Err(ReadError::Failed(e));
                }
                Ok(())
            })?;
        } else {
            // A fresh install hasn't fetched the index yet.
            refresh_index(&repo, &bot.paths.root);
        }
        entry = find(&repo);
    }
    if entry.is_none() && !local.is_file() {
        return Err(ReadError::NoScript(format!("no script at {path}")));
    }
    let mut note = None;
    if download && let Some(found) = entry.as_ref().filter(|e| e.status != RepoStatus::Local) {
        // Every file the download would write stays in the scripts folder, links followed.
        let check = |found: &repo::Entry| {
            let deps = found.info.deps.iter().filter_map(|d| repo.local_path(d));
            let outside = std::iter::once(local.clone())
                .chain(deps)
                .find(|file| !stays_inside(bot, file));
            outside.map_or(Ok(()), |outside| {
                Err(ReadError::Invalid(format!(
                    "{} leads outside the scripts folder",
                    outside.display()
                )))
            })
        };
        check(found)?;
        if repo.is_behind() || repo.ready(&path).is_none() {
            change_scripts(bot, &repo, "Script download", |repo| {
                // The list may have changed while this waited, and what the script imports.
                repo.catch_up();
                find(repo).as_ref().map_or(Ok(()), check)?;
                repo.ensure(&path).map_err(ReadError::Failed)
            })?;
        }
        entry = find(&repo);
    }
    let options = if !local.is_file() {
        note = Some("not downloaded: ask with download=1 to read its options".to_owned());
        None
    } else if !stays_inside(bot, &local) {
        return Err(ReadError::Invalid(format!(
            "{path} leads outside the scripts folder"
        )));
    } else {
        match bot.scripts.read_options(&local, None) {
            crate::script::ScriptOptionsState::NoOptions => {
                Some(serde_json::json!({ "categories": [] }))
            }
            crate::script::ScriptOptionsState::Loaded(options) => Some(options.to_json()),
            crate::script::ScriptOptionsState::Failed(e) => {
                note = Some(format!("its options couldn't be read: {e}"));
                None
            }
        }
    };
    let (row, maps, deps) = match &entry {
        Some(entry) => (
            script_row(entry, 2000),
            entry.info.maps.clone(),
            entry.info.deps.clone(),
        ),
        None => {
            let header = std::fs::read_to_string(&local)
                .map(|source| repo::parse_header(&source))
                .unwrap_or_default();
            (
                ScriptRow {
                    path: path.clone(),
                    name: header.name,
                    description: short(&header.description, 2000),
                    tags: header.tags,
                    status: status_name(RepoStatus::Local).to_owned(),
                    ..ScriptRow::default()
                },
                Vec::new(),
                Vec::new(),
            )
        }
    };
    Ok(ScriptDetails {
        script: row,
        maps,
        deps,
        options,
        options_note: note,
    })
}

/// `file` (which may not exist yet) is in the scripts folder once links are followed: its
/// nearest existing ancestor, itself included, is.
fn stays_inside(bot: &Bot, file: &Path) -> bool {
    let Ok(scripts) = bot.paths.scripts_dir().canonicalize() else {
        return false;
    };
    let agent = scripts.join(crate::script::AGENT_GOALS);
    let Some(existing) = file
        .ancestors()
        .find(|p| std::fs::symlink_metadata(p).is_ok())
    else {
        return false;
    };
    existing
        .canonicalize()
        .is_ok_and(|found| found.starts_with(&scripts) && !found.starts_with(&agent))
}

// ---------------------------------------------------------------------------------------
// /cbo
// ---------------------------------------------------------------------------------------

/// The character's CoreBots Options file, relative to the data folder too.
fn cbo_file(bot: &Bot) -> Result<(String, PathBuf), ReadError> {
    if !player::logged_in(bot)? {
        return Err(ReadError::NotLoggedIn);
    }
    let username = player::username(bot)?;
    if username.trim().is_empty() {
        return Err(ReadError::NotLoggedIn);
    }
    Ok((username.clone(), bot.paths.cbo_file(&username)))
}

fn cbo_reply(bot: &Bot, username: String, path: &Path) -> Result<turu_api_types::Cbo, ReadError> {
    let lines = crate::cbo::read_lines(path, |_, _| {})
        .map_err(|e| ReadError::Io(format!("{}: {e}", path.display())))?;
    let exists = lines.is_some();
    let entries = crate::cbo::parse(&lines.unwrap_or_default())
        .into_iter()
        .collect();
    let file = path
        .strip_prefix(&bot.paths.root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(turu_api_types::Cbo {
        username,
        file,
        exists,
        entries,
    })
}

/// `GET /cbo`: the CoreBots Options of the character logged in.
pub fn cbo(bot: &Bot) -> Result<turu_api_types::Cbo, ReadError> {
    let (username, path) = cbo_file(bot)?;
    cbo_reply(bot, username, &path)
}

/// A CoreBots Options key: letters, digits and `_` (the file is `Key: Value` lines).
fn plain_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A value as the file keeps it: one line without `:` (CoreBots splits each line on it), at most
/// 200 characters. Booleans are `True`/`False`, as CoreBots writes them.
fn cbo_value(key: &str, value: &Value) -> Result<Option<String>, String> {
    let text = match value {
        Value::Null => return Ok(None),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_owned(),
        _ => return Err(format!("{key}: a value is a string, a number or a boolean")),
    };
    if text.is_empty() {
        return Ok(None);
    }
    if text.contains([':', '\n', '\r']) || text.chars().count() > 200 {
        return Err(format!(
            "{key}: a value is one line of at most 200 characters, without ':'"
        ));
    }
    Ok(Some(text))
}

/// `POST /cbo`: body `{"Key": value}` sets those keys in the character's CoreBots Options
/// (`null` or `""` removes one), keeping the others and their order; all or none. CoreBots reads
/// the file when a script starts.
pub fn set_cbo(bot: &Bot, body: &[u8]) -> Result<turu_api_types::Cbo, ReadError> {
    let Ok(Value::Object(values)) = serde_json::from_slice::<Value>(body) else {
        return Err(ReadError::InvalidBody(
            "the body must be a JSON object of CoreBots Options keys and values".into(),
        ));
    };
    let mut changes = Vec::with_capacity(values.len());
    for (key, value) in &values {
        if !plain_key(key) {
            return Err(ReadError::InvalidBody(format!(
                "{key:?} isn't a CoreBots Options key (letters, digits and _)"
            )));
        }
        // An old key's name is its current one: reading the file renames it anyway.
        let key = crate::cbo::MIGRATIONS
            .iter()
            .find(|(old, _)| old == key)
            .map_or(key.as_str(), |(_, new)| new);
        changes.push((
            key.to_owned(),
            cbo_value(key, value).map_err(ReadError::InvalidBody)?,
        ));
    }
    let (username, path) = cbo_file(bot)?;
    let lines = crate::cbo::read_lines(&path, |_, _| {})
        .map_err(|e| ReadError::Io(format!("{}: {e}", path.display())))?;
    let mut entries = crate::cbo::parse(&lines.unwrap_or_default());
    for (key, value) in changes {
        // Once, where it first was (a file with the key twice keeps one).
        let at = entries.iter().position(|(k, _)| *k == key);
        entries.retain(|(k, _)| *k != key);
        if let Some(value) = value {
            let at = at.unwrap_or(entries.len()).min(entries.len());
            entries.insert(at, (key, value));
        }
    }
    crate::cbo::write(&path, &entries)
        .map_err(|e| ReadError::Io(format!("{}: {e}", path.display())))?;
    cbo_reply(bot, username, &path)
}

/// `GET /shop`: the shop the client has loaded, its items with whether you have each (the
/// inventory, the bank as loaded this session, the house). Item descriptions are left out.
pub fn shop(bot: &Bot) -> Result<Shop, ReadError> {
    in_world(bot)?;
    if !crate::api::shops::is_loaded(bot)? {
        return Ok(Shop::default());
    }
    let mut owned = Vec::new();
    for bag in [Bag::Inventory, Bag::Bank, Bag::House] {
        owned.extend(inventory::items(bot, bag)?.into_iter().map(|i| i.id));
    }
    let items = crate::api::shops::items(bot)?
        .into_iter()
        .map(|i| ShopRow {
            id: i.item.id,
            shop_item_id: i.shop_item_id,
            name: i.item.name.trim().to_owned(),
            quantity: i.item.quantity,
            max_stack: i.item.max_stack,
            category: i.item.category.clone(),
            cost: i.cost,
            ac: i.item.coins,
            member: i.item.upgrade,
            requirements: i.requirements.clone(),
            owned: owned.contains(&i.item.id),
        })
        .collect();
    Ok(Shop {
        loaded: true,
        id: crate::api::shops::id(bot)?,
        name: crate::api::shops::name(bot)?.trim().to_owned(),
        items,
    })
}

/// The most skill sets `/skills` lists.
pub const MAX_SKILL_SETS: usize = 100;

/// `GET /skills[?class=]`: the classes of the skill sets file (`UserAdvancedSkills.json`) with
/// their modes, those whose name contains `class` (ignoring case), at most [`MAX_SKILL_SETS`];
/// and whether the skill timer runs. It reads the file, never the game.
pub fn skills(bot: &Bot, class: Option<&str>) -> Skills {
    let wanted = class.map(|c| c.trim().to_lowercase());
    let mut sets: Vec<SkillSet> = Vec::new();
    for set in crate::skills::load_advanced_skills(&bot.paths) {
        if wanted
            .as_deref()
            .is_some_and(|w| !set.class_name.to_lowercase().contains(w))
        {
            continue;
        }
        match sets.iter_mut().find(|s| s.class == set.class_name) {
            Some(known) => known.modes.push(set.mode),
            None => sets.push(SkillSet {
                class: set.class_name,
                modes: vec![set.mode],
            }),
        }
    }
    let matched = sets.len();
    sets.truncate(MAX_SKILL_SETS);
    Skills {
        running: bot.skills.timer_running(),
        sets,
        matched,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_container_names() {
        assert_eq!(Which::parse("").unwrap().len(), 4);
        assert_eq!(Which::parse("Bank"), Some(vec![Which::Bank]));
        assert_eq!(Which::parse("pockets"), None);
    }

    #[test]
    fn cbo_values_stay_one_line() {
        assert_eq!(cbo_value("K", &Value::Bool(true)), Ok(Some("True".into())));
        assert_eq!(cbo_value("K", &Value::Null), Ok(None));
        assert!(cbo_value("K", &Value::String("a\nEvil: x".into())).is_err());
        assert!(cbo_value("K", &Value::String("a: b".into())).is_err());
        assert!(plain_key("SoloClassSelect") && !plain_key("Bad: key") && !plain_key(""));
    }

    #[test]
    fn cuts_long_descriptions() {
        assert_eq!(short("abcdef", 3), "abc…");
        assert_eq!(short(" abc ", 3), "abc");
    }
}
