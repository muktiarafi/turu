//! Tools & Helpers > Loadouts Manager (VibeSkua `LoadoutService`, `LoadoutProfile`): named gear
//! sets per account, saved in `loadouts/<username>.json` in VibeSkua's format (its
//! `Loadouts/<username>.json` copies in and out unchanged).
//!
//! Differences from VibeSkua, on purpose (docs/ARMY_EQUIPMENT_PROPOSAL.md, decision 1):
//!
//! * [`equip`] goes through [`gear::equip`], so it refuses while a script runs unless asked to
//!   stop it first (CoreBots puts its own gear back at its next `equipClass`), and a full bag
//!   fails the item rather than banking something else to make room.
//! * Equip never enhances. [`apply_enhancements`] is its own action: VibeSkua's
//!   `LoadoutEnhancerTemp` (CoreAdvanced's `enhanceItem` for each slot whose enhancement
//!   differs, then back to the map it started on), run as a TypeScript script.
//! * Beside the account's sets there are the army's, one file for every account, and CoreBots
//!   Options' gear for each role ([`sets`]). An account's set stands in for the army's of its name.

use crate::Bot;
use crate::api::{NameOrId, inventory, map};
use crate::gear::{self, EquipReport, GearError, GearFile, GearItem, Place, Slot};
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
pub use turu_api_types::ItemPlace;

/// VibeSkua's name for the live entry ("Show current gear"), which can't be saved under.
pub const CURRENT: &str = "Currently Equipped";

/// The slots a loadout holds, in VibeSkua's order (no ground item).
pub const SLOTS: [Slot; 7] = [
    Slot::Class,
    Slot::Armor,
    Slot::Weapon,
    Slot::Helm,
    Slot::Cape,
    Slot::Pet,
    Slot::Necklace,
];

/// A slot's name in the Loadouts Manager (VibeSkua's: "Amulet" for the necklace).
pub fn slot_label(slot: Slot) -> &'static str {
    match slot {
        Slot::Necklace => "Amulet",
        other => other.label(),
    }
}

/// Whether a slot's enhancement is saved (VibeSkua: class, weapon, helm and cape).
pub fn enhanced(slot: Slot) -> bool {
    matches!(slot, Slot::Class | Slot::Weapon | Slot::Helm | Slot::Cape)
}

/// VibeSkua `LoadoutProfile`, field for field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Loadout {
    pub name: String,

    pub class: String,
    pub class_enhancement: String,
    #[serde(rename = "ClassPatternID")]
    pub class_pattern_id: i64,
    #[serde(rename = "ClassProcID")]
    pub class_proc_id: i64,

    pub armor: String,

    pub weapon: String,
    pub weapon_enhancement: String,
    #[serde(rename = "WeaponPatternID")]
    pub weapon_pattern_id: i64,
    #[serde(rename = "WeaponProcID")]
    pub weapon_proc_id: i64,

    pub helm: String,
    pub helm_enhancement: String,
    #[serde(rename = "HelmPatternID")]
    pub helm_pattern_id: i64,
    #[serde(rename = "HelmProcID")]
    pub helm_proc_id: i64,

    pub cape: String,
    pub cape_enhancement: String,
    #[serde(rename = "CapePatternID")]
    pub cape_pattern_id: i64,
    #[serde(rename = "CapeProcID")]
    pub cape_proc_id: i64,

    pub pet: String,
    pub amulet: String,
}

/// An item's enhancement: its pattern (Lucky, Forge, ...) and weapon proc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enhancement {
    pub pattern_id: i64,
    pub proc_id: i64,
}

impl Enhancement {
    /// VibeSkua `GetEnhancementName`.
    pub fn name(self) -> &'static str {
        enhancement_name(self.pattern_id, self.proc_id)
    }
}

impl Loadout {
    /// The item saved for `slot` ("" when none).
    pub fn item(&self, slot: Slot) -> &str {
        match slot {
            Slot::Class => &self.class,
            Slot::Armor => &self.armor,
            Slot::Weapon => &self.weapon,
            Slot::Helm => &self.helm,
            Slot::Cape => &self.cape,
            Slot::Pet => &self.pet,
            Slot::Necklace => &self.amulet,
            Slot::Ground => "",
        }
    }

    /// The enhancement's saved name, e.g. "Lucky" or "Arcana's Concerto".
    pub fn enhancement_name(&self, slot: Slot) -> &str {
        match slot {
            Slot::Class => &self.class_enhancement,
            Slot::Weapon => &self.weapon_enhancement,
            Slot::Helm => &self.helm_enhancement,
            Slot::Cape => &self.cape_enhancement,
            _ => "",
        }
    }

    /// The enhancement to have, as VibeSkua's `EquipLoadoutAsync` reads it: the saved IDs, or
    /// when there are none, parsed from the name (Lucky for an unknown one). `None` for a slot
    /// that keeps no enhancement or has no item.
    pub fn enhancement(&self, slot: Slot) -> Option<Enhancement> {
        if !enhanced(slot) || self.item(slot).trim().is_empty() {
            return None;
        }
        let (pattern, proc) = match slot {
            Slot::Class => (self.class_pattern_id, self.class_proc_id),
            Slot::Weapon => (self.weapon_pattern_id, self.weapon_proc_id),
            Slot::Helm => (self.helm_pattern_id, self.helm_proc_id),
            _ => (self.cape_pattern_id, self.cape_proc_id),
        };
        let name = self.enhancement_name(slot);
        Some(if pattern > 0 {
            Enhancement {
                pattern_id: pattern,
                proc_id: proc,
            }
        } else {
            Enhancement {
                pattern_id: parse_pattern_id(name),
                proc_id: parse_proc_id(name),
            }
        })
    }

    /// The items to put on, in VibeSkua's order, blank slots left out.
    pub fn items(&self) -> Vec<&str> {
        SLOTS
            .iter()
            .map(|&s| self.item(s).trim())
            .filter(|i| !i.is_empty())
            .collect()
    }

    /// VibeSkua `CreateFromCurrentEquipped`: what `items` has worn (`&amp;` spelled `&`).
    pub fn from_worn(name: &str, items: &[GearItem]) -> Self {
        let mut loadout = Self {
            name: name.to_owned(),
            ..Default::default()
        };
        for item in items
            .iter()
            .filter(|i| i.equipped && i.place == Place::Inventory)
        {
            let clean = item.name.replace("&amp;", "&");
            let enh = Enhancement {
                pattern_id: item.enhancement_pattern_id,
                proc_id: item.proc_id,
            };
            let (slot_item, fields) = match item.slot {
                Slot::Class => (
                    &mut loadout.class,
                    Some((
                        &mut loadout.class_enhancement,
                        &mut loadout.class_pattern_id,
                        &mut loadout.class_proc_id,
                    )),
                ),
                Slot::Weapon => (
                    &mut loadout.weapon,
                    Some((
                        &mut loadout.weapon_enhancement,
                        &mut loadout.weapon_pattern_id,
                        &mut loadout.weapon_proc_id,
                    )),
                ),
                Slot::Helm => (
                    &mut loadout.helm,
                    Some((
                        &mut loadout.helm_enhancement,
                        &mut loadout.helm_pattern_id,
                        &mut loadout.helm_proc_id,
                    )),
                ),
                Slot::Cape => (
                    &mut loadout.cape,
                    Some((
                        &mut loadout.cape_enhancement,
                        &mut loadout.cape_pattern_id,
                        &mut loadout.cape_proc_id,
                    )),
                ),
                Slot::Armor => (&mut loadout.armor, None),
                Slot::Pet => (&mut loadout.pet, None),
                Slot::Necklace => (&mut loadout.amulet, None),
                Slot::Ground => continue,
            };
            *slot_item = clean;
            if let Some((name, pattern, proc)) = fields {
                *name = enh.name().to_owned();
                *pattern = enh.pattern_id;
                *proc = enh.proc_id;
            }
        }
        loadout
    }

    /// The same items and enhancements under another name.
    pub fn renamed(&self, name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..self.clone()
        }
    }
}

/// VibeSkua `GetEnhancementName`: the proc's name for a weapon special, else the pattern's.
pub fn enhancement_name(pattern_id: i64, proc_id: i64) -> &'static str {
    if proc_id > 0 {
        return match proc_id {
            2 => "Spiral Carve",
            3 => "Awe Blast",
            4 => "Health Vamp",
            5 => "Mana Vamp",
            6 => "Powerword DIE",
            7 => "Lacerate",
            8 => "Smite",
            9 => "Valiance",
            10 => "Arcana's Concerto",
            11 => "Acheron",
            12 => "Elysium",
            13 => "Praxis",
            14 => "Dauntless",
            15 => "Ravenous",
            _ => "Unknown",
        };
    }
    match pattern_id {
        1 => "Adventurer",
        2 => "Fighter",
        3 => "Thief",
        4 => "Armsman",
        5 => "Hybrid",
        6 => "Wizard",
        7 => "Healer",
        8 => "Spellbreaker",
        9 => "Lucky",
        10 => "Forge",
        11 => "Absolution",
        12 => "Avarice",
        23 => "Depths",
        24 => "Vainglory",
        25 => "Vim",
        26 => "Examen",
        27 => "Pneuma",
        28 => "Anima",
        29 => "Penitence",
        30 => "Lament",
        32 => "Hearty",
        _ => "Unknown",
    }
}

/// Enhancement or proc name when recognized (omitting `"Unknown"`).
pub fn known_enhancement_name(pattern_id: i64, proc_id: i64) -> Option<&'static str> {
    let name = enhancement_name(pattern_id, proc_id);
    (name != "Unknown").then_some(name)
}

/// Compact display label for an item's enhancement (e.g. `"Lv 100 Dauntless"`, `"Dauntless"`,
/// `"Lv 100"`, or `""` when unenhanced).
pub fn format_enhancement_label(level: i64, name: &str) -> String {
    let name = name.trim();
    match (level > 0, !name.is_empty()) {
        (true, true) => format!("Lv {level} {name}"),
        (false, true) => name.to_owned(),
        (true, false) => format!("Lv {level}"),
        (false, false) => String::new(),
    }
}

/// VibeSkua `ParsePatternID` (Lucky when it doesn't know the name).
fn parse_pattern_id(name: &str) -> i64 {
    match name.trim() {
        "Adventurer" => 1,
        "Fighter" => 2,
        "Thief" => 3,
        "Armsman" => 4,
        "Hybrid" => 5,
        "Wizard" => 6,
        "Healer" => 7,
        "Spellbreaker" => 8,
        "Forge" => 10,
        "Absolution" => 11,
        "Avarice" => 12,
        "Depths" => 23,
        "Vainglory" => 24,
        "Vim" => 25,
        "Examen" => 26,
        "Pneuma" => 27,
        "Anima" => 28,
        "Penitence" => 29,
        "Lament" => 30,
        "Hearty" => 32,
        _ => 9,
    }
}

/// VibeSkua `ParseProcID`.
fn parse_proc_id(name: &str) -> i64 {
    match name.trim() {
        "Spiral Carve" => 2,
        "Awe Blast" => 3,
        "Health Vamp" => 4,
        "Mana Vamp" => 5,
        "Powerword DIE" => 6,
        "Lacerate" => 7,
        "Smite" => 8,
        "Valiance" => 9,
        "Arcana's Concerto" => 10,
        "Acheron" => 11,
        "Elysium" => 12,
        "Praxis" => 13,
        "Dauntless" => 14,
        "Ravenous" => 15,
        _ => 0,
    }
}

/// The account's file: VibeSkua's `<username>.json`, with characters a file name can't hold
/// replaced.
pub fn path_for(dir: &Path, username: &str) -> PathBuf {
    let name: String = username
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    dir.join(format!("{name}.json"))
}

/// The account's loadouts; none when it has no file yet.
pub fn load(path: &Path) -> io::Result<Vec<Loadout>> {
    match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Vec::new()),
        Ok(text) => serde_json::from_str(&text).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Writes the list (indented, as VibeSkua does) through a temp file, so a reader never sees half.
pub fn save(path: &Path, loadouts: &[Loadout]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(loadouts).map_err(io::Error::other)?;
    let temp = path.with_extension(format!("tmp{}", std::process::id()));
    for _ in 0..3 {
        fs::write(&temp, &text)?;
        if fs::rename(&temp, path).is_ok() {
            return Ok(());
        }
        // Windows refuses the rename while a reader has the file open.
        std::thread::sleep(Duration::from_millis(30));
    }
    let _ = fs::remove_file(&temp);
    fs::write(path, text)
}

/// What to do about a file [`load`] couldn't read: it's read again with no [`edit`] going on, which
/// may have been what was in the way, and renamed to `bad` if it still can't be.
pub fn load_or_set_aside(paths: &Paths, path: &Path, bad: &Path) -> io::Result<Vec<Loadout>> {
    let dir = crate::shared_job::dir(&paths.root);
    let _held = crate::shared_job::hold_waiting(&dir, "loadouts", EDIT_WAIT)?
        .ok_or_else(|| io::Error::other("another Turu is saving loadouts"))?;
    load(path).inspect_err(|_| {
        let _ = fs::rename(path, bad);
    })
}

/// Changes the list at `path` and saves it, answering what `change` does: `None` saves nothing. The
/// file is read again first and no other [`edit`] of this data folder runs meanwhile, so clients
/// and the Loadouts Manager that save at once lose nothing of each other's. A file that can't be
/// read is left as it is.
pub fn edit<T>(
    paths: &Paths,
    path: &Path,
    change: impl FnOnce(&mut Vec<Loadout>) -> Option<T>,
) -> io::Result<Option<T>> {
    let dir = crate::shared_job::dir(&paths.root);
    let _held = crate::shared_job::hold_waiting(&dir, "loadouts", EDIT_WAIT)?
        .ok_or_else(|| io::Error::other("another Turu is saving loadouts"))?;
    let mut list = load(path)?;
    let Some(answer) = change(&mut list) else {
        return Ok(None);
    };
    save(path, &list)?;
    Ok(Some(answer))
}

/// How long [`edit`] waits for another client's, which takes a moment.
const EDIT_WAIT: Duration = Duration::from_secs(2);

/// Where a [`Set`] is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The account's own file.
    Account,
    /// The file every account shares.
    Army,
    /// CoreBots Options' class and gear for a role, changed there.
    Cbo,
}

impl Source {
    const ALL: [Self; 3] = [Self::Account, Self::Army, Self::Cbo];

    /// Its name, and before a `:` the prefix that asks for one of its sets.
    pub fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Army => "army",
            Self::Cbo => "cbo",
        }
    }

    /// `cbo:Solo` into its source and name; `None` without one.
    fn split(text: &str) -> Option<(Self, &str)> {
        let (prefix, name) = text.split_once(':')?;
        let source = Self::ALL
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(prefix.trim()))?;
        Some((source, name.trim()))
    }
}

/// A gear set to put on, wherever it's kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub name: String,
    pub source: Source,
    /// An account's set that hides the army's of its name.
    pub overrides_army: bool,
    /// What goes in each slot, the class first.
    pub items: Vec<(Slot, String)>,
}

impl Set {
    fn of(loadout: &Loadout, source: Source) -> Self {
        Self {
            name: loadout.name.clone(),
            source,
            overrides_army: false,
            items: SLOTS
                .iter()
                .map(|&slot| (slot, loadout.item(slot).trim().to_owned()))
                .filter(|(_, item)| !item.is_empty())
                .collect(),
        }
    }

    /// What [`find`] takes for just this one.
    pub fn id(&self) -> String {
        format!("{}:{}", self.source.name(), self.name)
    }
}

/// CoreBots Options' roles, in the order of the numbers its gear keys carry (`Helm1Select` is
/// Solo's).
const ROLES: [&str; 4] = ["Solo", "Farm", "Dodge", "Boss"];

/// The roles CoreBots Options has a class or gear for, as CoreBots reads them: the gear only where
/// the role's own gear is switched on.
fn cbo_sets(lines: &[String]) -> Vec<Set> {
    let entries = crate::cbo::parse(lines);
    let get = |key: String| {
        entries
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, value)| value.as_str())
    };
    let gear = [
        (Slot::Helm, "Helm"),
        (Slot::Armor, "Armor"),
        (Slot::Cape, "Cape"),
        (Slot::Weapon, "Weapon"),
        (Slot::Pet, "Pet"),
        (Slot::Ground, "GroundItem"),
    ];
    let role = |(i, name): (usize, &&str)| {
        // "[Current]" is whatever class is on.
        let class = get(format!("{name}ClassSelect")).filter(|class| *class != "[Current]");
        let mut items: Vec<(Slot, String)> = class
            .map(|class| (Slot::Class, class.to_owned()))
            .into_iter()
            .collect();
        if get(format!("{name}EquipCheck")).is_some_and(|on| on.eq_ignore_ascii_case("true")) {
            items.extend(gear.iter().filter_map(|(slot, key)| {
                Some((*slot, get(format!("{key}{}Select", i + 1))?.to_owned()))
            }));
        }
        (!items.is_empty()).then(|| Set {
            name: (*name).to_owned(),
            source: Source::Cbo,
            overrides_army: false,
            items,
        })
    };
    ROLES.iter().enumerate().filter_map(role).collect()
}

/// Every set `username` can put on: its own, the army's it has none of its own for, and its
/// CoreBots Options' roles. With them, the files that couldn't be read and why.
pub fn sets(paths: &Paths, username: &str) -> (Vec<Set>, Vec<String>) {
    let mut problems = Vec::new();
    let mut read = |path: &Path, source: Source| -> Vec<Set> {
        match load(path) {
            Ok(list) => list.iter().map(|l| Set::of(l, source)).collect(),
            Err(e) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                problems.push(format!("{name} can't be read: {e}"));
                Vec::new()
            }
        }
    };
    let mut sets = read(&path_for(&paths.loadouts_dir(), username), Source::Account);
    for army in read(&paths.army_loadouts_file(), Source::Army) {
        match sets
            .iter_mut()
            .find(|s| s.source == Source::Account && s.name.eq_ignore_ascii_case(&army.name))
        {
            Some(own) => own.overrides_army = true,
            None => sets.push(army),
        }
    }
    match crate::cbo::read_lines(&paths.cbo_file(username), |_, _| {}) {
        Ok(lines) => sets.extend(cbo_sets(&lines.unwrap_or_default())),
        Err(e) => problems.push(format!("CoreBots Options can't be read: {e}")),
    }
    (sets, problems)
}

/// The set `wanted` names: a plain name in the account's file, then the army's; `account:`,
/// `army:` and `cbo:` before a name look only there (so an army set is found under an account's of
/// its name).
pub fn find(paths: &Paths, username: &str, wanted: &str) -> io::Result<Option<Set>> {
    let in_file = |source: Source, name: &str| -> io::Result<Option<Set>> {
        let path = match source {
            Source::Army => paths.army_loadouts_file(),
            _ => path_for(&paths.loadouts_dir(), username),
        };
        let list = load(&path)?;
        Ok(list
            .iter()
            .find(|l| l.name.trim().eq_ignore_ascii_case(name))
            .map(|l| Set::of(l, source)))
    };
    match Source::split(wanted) {
        Some((Source::Cbo, name)) => {
            let lines = crate::cbo::read_lines(&paths.cbo_file(username), |_, _| {})?;
            Ok(cbo_sets(&lines.unwrap_or_default())
                .into_iter()
                .find(|s| s.name.eq_ignore_ascii_case(name)))
        }
        Some((source, name)) => in_file(source, name),
        None => match in_file(Source::Account, wanted.trim())? {
            Some(own) => Ok(Some(own)),
            None => in_file(Source::Army, wanted.trim()),
        },
    }
}

/// Why a loadout can't be saved under `name`.
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("a loadout needs a name")
    } else if name.trim().chars().count() > 64 || name.chars().any(char::is_control) {
        Some("a loadout's name is at most 64 characters, on one line")
    } else if name.trim().eq_ignore_ascii_case(CURRENT) {
        Some("\"Currently Equipped\" is the live entry's name")
    } else if Source::split(name).is_some() {
        Some("a loadout's name can't start with account:, army: or cbo:")
    } else {
        None
    }
}

/// Where `item` is in `gear`.
pub fn place_of(gear: &GearFile, item: &str) -> ItemPlace {
    let clean = |name: &str| name.replace("&amp;", "&").trim().to_lowercase();
    let name = clean(item);
    let mut found = gear
        .items
        .iter()
        .filter(|i| clean(&i.name) == name)
        .peekable();
    if found.peek().is_none() {
        return if gear.bank_as_of.is_some() {
            ItemPlace::Missing
        } else {
            ItemPlace::Unknown
        };
    }
    let mut best = ItemPlace::Bank;
    for item in found {
        if item.equipped {
            return ItemPlace::Worn;
        }
        if item.place == Place::Inventory {
            best = ItemPlace::Bag;
        }
    }
    best
}

/// [`equip`] for a set of any source.
pub fn equip_set(bot: &Bot, set: &Set, stop: bool) -> Result<EquipReport, GearError> {
    let items: Vec<&str> = set.items.iter().map(|(_, item)| item.as_str()).collect();
    equip_items(bot, &set.name, &items, stop)
}

/// VibeSkua `EquipLoadoutAsync`'s equipping, through [`gear::equip`] (bank fetch included):
/// refused while a script runs unless `stop`.
pub fn equip(bot: &Bot, loadout: &Loadout, stop: bool) -> Result<EquipReport, GearError> {
    equip_items(bot, &loadout.name, &loadout.items(), stop)
}

fn equip_items(
    bot: &Bot,
    name: &str,
    items: &[&str],
    stop: bool,
) -> Result<EquipReport, GearError> {
    bot.log(format!("[Loadouts] Equipping Loadout: {name}"));
    let items: Vec<NameOrId> = items.iter().copied().map(NameOrId::Name).collect();
    let report = gear::equip(bot, &items, stop)?;
    bot.log(format!("[Loadouts] {name}: {}", report.summary()));
    Ok(report)
}

/// A worn item of the loadout whose enhancement isn't the saved one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnhancementChange {
    pub slot: Slot,
    pub item: String,
    pub want: Enhancement,
    pub worn: Enhancement,
}

/// VibeSkua's check before `LoadoutEnhancerTemp`: the loadout's items that are worn, but with
/// another enhancement than saved. Items not worn aren't looked at (equip them first).
pub fn enhancement_changes(loadout: &Loadout, items: &[GearItem]) -> Vec<EnhancementChange> {
    SLOTS
        .iter()
        .filter_map(|&slot| {
            let want = loadout.enhancement(slot)?;
            let name = loadout.item(slot).replace("&amp;", "&");
            let worn = items.iter().find(|i| {
                i.equipped
                    && i.place == Place::Inventory
                    && i.name
                        .replace("&amp;", "&")
                        .trim()
                        .eq_ignore_ascii_case(name.trim())
            })?;
            let worn = Enhancement {
                pattern_id: worn.enhancement_pattern_id,
                proc_id: worn.proc_id,
            };
            (worn != want).then(|| EnhancementChange {
                slot,
                item: name.trim().to_owned(),
                want,
                worn,
            })
        })
        .collect()
}

/// Where the enhancer goes back to once done (VibeSkua's `returnJoin`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnTo {
    House,
    Home,
    /// The map's full name, room included.
    Map(String),
}

/// VibeSkua's `adv.EnhanceItem(...)` arguments for a change: the base type (at most Lucky), and
/// the cape, helm and weapon specials of CoreAdvanced's enums.
fn enhance_args(change: &EnhancementChange) -> (i64, i64, i64, i64) {
    let (pattern, proc) = (change.want.pattern_id, change.want.proc_id);
    let base = pattern.min(9);
    match change.slot {
        Slot::Class => (pattern, 0, 0, 0),
        Slot::Weapon => {
            // VibeSkua `MapWeaponSpecial`; CoreAdvanced's WeaponSpecial is numbered by proc.
            let special = if pattern == 10 && proc == 0 {
                1
            } else if (2..=15).contains(&proc) {
                proc
            } else {
                0
            };
            (base, 0, 0, special)
        }
        Slot::Helm => {
            let special = if matches!(pattern, 10 | 25 | 26 | 27 | 28 | 32) {
                pattern
            } else {
                0
            };
            (base, 0, special, 0)
        }
        _ => {
            let special = if matches!(pattern, 10 | 11 | 12 | 24 | 29 | 30) {
                pattern
            } else {
                0
            };
            (base, special, 0, 0)
        }
    }
}

/// A JS string literal.
fn js_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// VibeSkua's `LoadoutEnhancerTemp.cs`, in TypeScript: CoreAdvanced's `enhanceItem` for each
/// change, then back to where it started. `core` is the scripts folder's `core/`.
pub fn enhancer_script(changes: &[EnhancementChange], core: &Path, back: &ReturnTo) -> String {
    let import = |file: &str| js_string(&core.join(file).to_string_lossy().replace('\\', "/"));
    let mut body = String::new();
    for change in changes {
        let (base, cape, helm, weapon) = enhance_args(change);
        body.push_str(&format!(
            "    adv.enhanceItem({}, {base}, {{ cSpecial: {cape}, hSpecial: {helm}, wSpecial: {weapon} }});\n",
            js_string(&change.item)
        ));
    }
    let back = match back {
        ReturnTo::House => "    bot.send.packet(`%xt%zm%house%1%${bot.player.username}%`);\n    \
                            bot.wait.forMapLoad(\"house\");\n"
            .to_owned(),
        ReturnTo::Home => "    Core.join(\"home\");\n".to_owned(),
        ReturnTo::Map(map) => format!("    Core.join({});\n", js_string(map)),
    };
    format!(
        "// Written by the Loadouts Manager (VibeSkua's LoadoutEnhancerTemp); replaced each time.\n\
         import {{ bot }} from \"turu\";\n\
         import {{ CoreAdvanced }} from {};\n\
         import {{ Core }} from {};\n\
         \n\
         export default function main(): void {{\n\
         \x20   const adv = new CoreAdvanced();\n\
         {body}{back}}}\n",
        import("CoreAdvanced.ts"),
        import("CoreBots.ts"),
    )
}

/// What [`apply_enhancements`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Enhanced {
    /// Every worn item of the loadout already has its saved enhancement.
    AlreadyDone,
    /// The enhancer ran for this many items; it stopped on its own (`true`) or was stopped.
    Ran { items: usize, finished: bool },
}

/// VibeSkua's enhancement step of `EquipLoadoutAsync`, on its own: refused while a script runs.
/// Runs the enhancer as a script (the Script Loader shows it, Stop stops it) and waits for it,
/// then loads the script that was loaded before again. Call it from a bot thread.
pub fn apply_enhancements(bot: &Arc<Bot>, loadout: &Loadout) -> Result<Enhanced, String> {
    if bot.scripts.is_running() || bot.scripts.is_snippet_running() {
        return Err("Stop the script first".into());
    }
    gear::prepare(bot, false).map_err(|e| e.to_string())?;
    let items: Vec<GearItem> = inventory::inventory_items(bot)
        .map_err(|e| e.to_string())?
        .iter()
        .filter_map(|i| GearItem::from_item(i, Place::Inventory))
        .collect();
    let changes = enhancement_changes(loadout, &items);
    if changes.is_empty() {
        bot.log(format!(
            "[Loadouts] All items are already properly enhanced for {}.",
            loadout.name
        ));
        return Ok(Enhanced::AlreadyDone);
    }
    let core = bot.paths.scripts_dir().join("core");
    if !core.join("CoreAdvanced.ts").is_file() {
        return Err(format!(
            "CoreAdvanced isn't in {}: get the scripts first (Search Scripts)",
            core.display()
        ));
    }
    let name = map::name(bot).map_err(|e| e.to_string())?.to_lowercase();
    let back = match name.as_str() {
        "house" => ReturnTo::House,
        "" | "home" => ReturnTo::Home,
        _ => ReturnTo::Map(map::full_name(bot).map_err(|e| e.to_string())?),
    };
    let path = bot.paths.loadouts_dir().join("LoadoutEnhancerTemp.ts");
    fs::create_dir_all(bot.paths.loadouts_dir())
        .and_then(|()| fs::write(&path, enhancer_script(&changes, &core, &back)))
        .map_err(|e| format!("couldn't write {}: {e}", path.display()))?;

    let before = bot.scripts.loaded();
    bot.scripts.load(&path);
    if let Err(e) = crate::script::start_silent(bot) {
        restore(bot, before);
        return Err(e);
    }
    while bot.scripts.is_running() {
        std::thread::sleep(Duration::from_millis(500));
    }
    let finished = !bot.control.should_exit();
    restore(bot, before);
    bot.gear.mark_dirty();
    bot.log(format!(
        "[Loadouts] Enhancements {} for {}",
        if finished { "applied" } else { "stopped" },
        loadout.name
    ));
    Ok(Enhanced::Ran {
        items: changes.len(),
        finished,
    })
}

/// Loads the script that was loaded before the enhancer again.
fn restore(bot: &Bot, before: Option<PathBuf>) {
    if let Some(path) = before {
        bot.scripts.load(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worn(name: &str, slot: Slot, pattern: i64, proc: i64) -> GearItem {
        GearItem {
            id: 1,
            name: name.into(),
            category: String::new(),
            slot,
            equipped: true,
            place: Place::Inventory,
            enhancement_level: 100,
            enhancement_pattern_id: pattern,
            proc_id: proc,
            enhancement: known_enhancement_name(pattern, proc)
                .unwrap_or_default()
                .to_owned(),
        }
    }

    /// A file VibeSkua wrote reads unchanged, and writes back with its names.
    #[test]
    fn reads_and_writes_vibeskua_files() {
        let text = r#"[{"Name":"Farm","Class":"Legion Revenant","ClassEnhancement":"Wizard",
            "ClassPatternID":6,"ClassProcID":0,"Armor":"","Weapon":"Necrotic Sword of Doom",
            "WeaponEnhancement":"Valiance","WeaponPatternID":6,"WeaponProcID":9,"Helm":"",
            "HelmEnhancement":"Luck","HelmPatternID":0,"HelmProcID":0,"Cape":"","CapeEnhancement":"Luck",
            "CapePatternID":0,"CapeProcID":0,"Pet":"","Amulet":""}]"#;
        let list: Vec<Loadout> = serde_json::from_str(text).unwrap();
        assert_eq!(list[0].class, "Legion Revenant");
        assert_eq!(list[0].weapon_proc_id, 9);
        let json = serde_json::to_value(&list[0]).unwrap();
        assert_eq!(json["ClassPatternID"], 6);
        assert_eq!(json["WeaponEnhancement"], "Valiance");
        assert_eq!(
            list[0].items(),
            ["Legion Revenant", "Necrotic Sword of Doom"]
        );
        // No helm, so no enhancement to check there.
        assert_eq!(list[0].enhancement(Slot::Helm), None);

        let dir = std::env::temp_dir().join(format!("turu-loadouts-{}", std::process::id()));
        let path = path_for(&dir, "My Alt");
        assert_eq!(path.file_name().unwrap(), "My Alt.json");
        assert_eq!(load(&path).unwrap(), Vec::new());
        save(&path, &list).unwrap();
        assert_eq!(load(&path).unwrap(), list);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_what_is_worn() {
        let items = [
            worn("Legion Revenant", Slot::Class, 6, 0),
            worn("Blade &amp; Shield", Slot::Weapon, 6, 10),
            worn("Hood", Slot::Helm, 26, 0),
            worn("Bag", Slot::Pet, 0, 0),
            GearItem {
                equipped: false,
                ..worn("Unworn Cape", Slot::Cape, 9, 0)
            },
        ];
        let loadout = Loadout::from_worn("Boss", &items);
        assert_eq!(loadout.name, "Boss");
        assert_eq!(loadout.weapon, "Blade & Shield");
        assert_eq!(loadout.weapon_enhancement, "Arcana's Concerto");
        assert_eq!(loadout.helm_enhancement, "Examen");
        assert_eq!(loadout.class_enhancement, "Wizard");
        assert_eq!(loadout.pet, "Bag");
        assert_eq!(loadout.cape, "");
        assert!(enhancement_changes(&loadout, &items).is_empty());
    }

    #[test]
    fn finds_enhancements_that_differ() {
        let loadout = Loadout {
            name: "Farm".into(),
            class: "Legion Revenant".into(),
            class_enhancement: "Lucky".into(),
            weapon: "Sword".into(),
            // No IDs saved: read from the name, as VibeSkua does.
            weapon_enhancement: "Valiance".into(),
            ..Default::default()
        };
        let items = [
            worn("legion revenant", Slot::Class, 9, 0),
            worn("Sword", Slot::Weapon, 9, 0),
        ];
        let changes = enhancement_changes(&loadout, &items);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].slot, Slot::Weapon);
        assert_eq!(
            changes[0].want,
            Enhancement {
                pattern_id: 9,
                proc_id: 9
            }
        );
        assert_eq!(enhance_args(&changes[0]), (9, 0, 0, 9));
    }

    #[test]
    fn writes_the_enhancer() {
        let change = |slot, pattern, proc| EnhancementChange {
            slot,
            item: "It \"Quoted\"".into(),
            want: Enhancement {
                pattern_id: pattern,
                proc_id: proc,
            },
            worn: Enhancement {
                pattern_id: 9,
                proc_id: 0,
            },
        };
        assert_eq!(enhance_args(&change(Slot::Weapon, 10, 0)), (9, 0, 0, 1));
        assert_eq!(enhance_args(&change(Slot::Helm, 26, 0)), (9, 0, 26, 0));
        assert_eq!(enhance_args(&change(Slot::Cape, 2, 0)), (2, 0, 0, 0));
        let script = enhancer_script(
            &[change(Slot::Cape, 11, 0)],
            Path::new("/data/Scripts/core"),
            &ReturnTo::Map("battleon-1234".into()),
        );
        assert!(script.contains("from \"/data/Scripts/core/CoreAdvanced.ts\""));
        assert!(script.contains(
            "adv.enhanceItem(\"It \\\"Quoted\\\"\", 9, { cSpecial: 11, hSpecial: 0, wSpecial: 0 });"
        ));
        assert!(script.contains("Core.join(\"battleon-1234\");"));
        assert!(
            enhancer_script(&[], Path::new("c"), &ReturnTo::House)
                .contains("forMapLoad(\"house\")")
        );
    }
}
