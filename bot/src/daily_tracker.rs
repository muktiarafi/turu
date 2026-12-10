//! Plugins > Daily Tracker: tracks daily, weekly, and ultra boss quests for the logged-in
//! character, persisting user customizations in `daily-tracker.json`.
//!
//! Unlike VibeSkua's `Skua.Plugin.DailyTracker` (a hardcoded 33-quest list that reports red
//! "Incomplete" while logged out or for non-members), Turu tracks explicit completion states
//! (`Checking`, `Incomplete`, `Completed`, `Unknown`), reads member status from the game,
//! collapses permanently completed one-time chains (Lord of Order), lets users pin, hide,
//! override scripts, and add custom quests, and integrates with `ScriptRepo` and `Scheduler`.

use crate::Bot;
use crate::api::quests;
use crate::error::BotResult;
use crate::paths::Paths;
use crate::quest_cache;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// File name under the Turu data directory (`daily-tracker.json`).
pub const FILE_NAME: &str = "daily-tracker.json";

/// Lord of Order chain quest IDs (`7156`..=`7165`) and their AQW quest-value slot (`327`).
pub const LOO_FIRST_ID: i64 = 7156;
pub const LOO_LAST_ID: i64 = 7165;
pub const LOO_QUEST_SLOT: i64 = 327;
pub const LOO_SCRIPT: &str = "dailies/LordOfOrder.ts";

/// How long to wait for `quests::load` to populate `quests::tree` (VibeSkua: 15 × 200 ms).
const LOAD_WAIT_TRIES: usize = 15;
const LOAD_WAIT_STEP: Duration = Duration::from_millis(200);

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// How often a quest resets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cadence {
    Daily,
    Weekly,
    /// One-time multi-day chain (e.g. Lord of Order) tracked by `world.getQuestValue`.
    OneTimeChain,
}

impl Cadence {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::OneTimeChain => "Chain",
        }
    }
}

/// Grouping shown in the tracker UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Resources,
    Classes,
    LordOfOrder,
    UltraDaily,
    UltraWeekly,
    Custom,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Resources,
        Category::Classes,
        Category::LordOfOrder,
        Category::UltraDaily,
        Category::UltraWeekly,
        Category::Custom,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Resources => "Resources & Misc",
            Self::Classes => "Classes & Factions",
            Self::LordOfOrder => "Lord of Order",
            Self::UltraDaily => "Ultra Bosses (Daily)",
            Self::UltraWeekly => "Ultra Bosses (Weekly)",
            Self::Custom => "Custom",
        }
    }

    #[must_use]
    pub fn is_ultra(self) -> bool {
        matches!(self, Self::UltraDaily | Self::UltraWeekly)
    }
}

/// Which Ultra Boss script family in `turu-scripts` is mapped by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UltraFamily {
    /// Solo / Lone Wolf scripts (`ultraslw/`).
    #[default]
    LoneWolf,
    /// Army / Ultras v3 individual scripts (`ultrasv3/individualultras/`).
    UltrasV3,
}

impl UltraFamily {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::LoneWolf => "Lone Wolf",
            Self::UltrasV3 => "Ultras v3",
        }
    }
}

/// Live completion state of one tracked quest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestStatus {
    /// Not yet checked for the current login session (or refresh in progress).
    #[default]
    Checking,
    /// Available / not completed for the current reset period.
    Incomplete,
    /// Completed for the current reset period (or permanently for a chain step).
    Completed,
    /// Future step in a one-time quest chain (e.g. Lord of Order) not yet unlocked.
    Locked,
    /// Could not be loaded or checked (never falsely reported as `Incomplete`).
    Unknown,
}

/// One entry in the built-in curated catalog.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinQuest {
    pub id: i64,
    pub name: &'static str,
    pub category: Category,
    pub cadence: Cadence,
    pub member_only: bool,
    /// Default script path relative to `scripts/` (used for non-ultras and Lone Wolf ultras).
    pub script: &'static str,
    /// Alternate Ultras v3 script path for ultra bosses.
    pub ultras_v3_script: Option<&'static str>,
}

impl BuiltinQuest {
    /// Resolved default script for the chosen Ultra family.
    #[must_use]
    pub fn default_script(&self, family: UltraFamily) -> &'static str {
        match family {
            UltraFamily::LoneWolf => self.script,
            UltraFamily::UltrasV3 => self.ultras_v3_script.unwrap_or(self.script),
        }
    }
}

const fn builtin(
    id: i64,
    name: &'static str,
    category: Category,
    cadence: Cadence,
    member_only: bool,
    script: &'static str,
) -> BuiltinQuest {
    BuiltinQuest {
        id,
        name,
        category,
        cadence,
        member_only,
        script,
        ultras_v3_script: None,
    }
}

const fn ultra(
    id: i64,
    name: &'static str,
    category: Category,
    cadence: Cadence,
    lone_wolf: &'static str,
    ultras_v3: &'static str,
) -> BuiltinQuest {
    BuiltinQuest {
        id,
        name,
        category,
        cadence,
        member_only: false,
        script: lone_wolf,
        ultras_v3_script: Some(ultras_v3),
    }
}

/// Built-in curated catalog: VibeSkua's 33 quests plus the two NSoD Void Aura dailies
/// (`8653` The Encroaching Shadows, `8652` Glimpse Into the Dark).
pub const BUILTIN_QUESTS: &[BuiltinQuest] = &[
    // Resources & Misc
    builtin(
        2091,
        "Mine Crafting",
        Category::Resources,
        Cadence::Daily,
        false,
        "dailies/MineCrafting.ts",
    ),
    builtin(
        2098,
        "Hard Core Metals",
        Category::Resources,
        Cadence::Daily,
        true,
        "dailies/HardCoreMetals[Mem].ts",
    ),
    builtin(
        802,
        "Elders' Blood",
        Category::Resources,
        Cadence::Daily,
        false,
        "dailies/EldersBlood.ts",
    ),
    builtin(
        803,
        "Sparrow's Blood",
        Category::Resources,
        Cadence::Daily,
        false,
        "dailies/SparrowsBlood.ts",
    ),
    builtin(
        3075,
        "Doom Member Free Spin",
        Category::Resources,
        Cadence::Daily,
        true,
        "dailies/WheelofDoom.ts",
    ),
    builtin(
        3076,
        "Doom Free Weekly Spin",
        Category::Resources,
        Cadence::Weekly,
        false,
        "dailies/WheelofDoom.ts",
    ),
    builtin(
        1239,
        "Free Member Magic Keys",
        Category::Resources,
        Cadence::Daily,
        true,
        "dailies/FreeDailyBoost[Mem].ts",
    ),
    builtin(
        10047,
        "A Grain of Dirt",
        Category::Resources,
        Cadence::Daily,
        false,
        "dailies/PearlOfNulgath.ts",
    ),
    builtin(
        8653,
        "The Encroaching Shadows",
        Category::Resources,
        Cadence::Daily,
        false,
        "dailies/NSoDDaily.ts",
    ),
    builtin(
        8652,
        "Glimpse Into the Dark",
        Category::Resources,
        Cadence::Daily,
        true,
        "dailies/NSoDDaily.ts",
    ),
    // Classes & Factions
    builtin(
        3759,
        "BeastMaster Challenge",
        Category::Classes,
        Cadence::Daily,
        true,
        "dailies/BeastMasterChallenge[Mem].ts",
    ),
    builtin(
        3827,
        "Shadow Shield (Daily)",
        Category::Classes,
        Cadence::Daily,
        false,
        "dailies/ShadowShroud.ts",
    ),
    builtin(
        3965,
        "Glacera Ice Token (Cryomancer)",
        Category::Classes,
        Cadence::Daily,
        false,
        "dailies/Cryomancer.ts",
    ),
    builtin(
        3596,
        "Embrace Your Chaos",
        Category::Classes,
        Cadence::Daily,
        false,
        "dailies/DagesScrollFragment.ts",
    ),
    // Lord of Order (10-day one-time chain, slot 327)
    builtin(
        7156,
        "Heart of Servitude",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7157,
        "Spirit of Justice",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7158,
        "Purification of Chaos",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7159,
        "Steadfast Will",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7160,
        "Strike of Order",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7161,
        "Harmony",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7162,
        "Ordinance",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7163,
        "Axiom",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7164,
        "Blessing of Order",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    builtin(
        7165,
        "The Final Challenge",
        Category::LordOfOrder,
        Cadence::OneTimeChain,
        false,
        LOO_SCRIPT,
    ),
    // Ultra Bosses (Daily)
    ultra(
        8152,
        "Ultra Ezrajal",
        Category::UltraDaily,
        Cadence::Daily,
        "ultraslw/dailies/UltraEzrajal_LW.ts",
        "ultrasv3/individualultras/1UltraEzrajalv3.ts",
    ),
    ultra(
        8153,
        "Ultra Warden",
        Category::UltraDaily,
        Cadence::Daily,
        "ultraslw/dailies/UltraWarden_LW.ts",
        "ultrasv3/individualultras/2UltraWardenv3.ts",
    ),
    ultra(
        8154,
        "Ultra Engineer",
        Category::UltraDaily,
        Cadence::Daily,
        "ultraslw/dailies/UltraEngineer_LW.ts",
        "ultrasv3/individualultras/3UltraEngineerv3.ts",
    ),
    ultra(
        8245,
        "Ultra Tyndarius",
        Category::UltraDaily,
        Cadence::Daily,
        "ultraslw/dailies/UltraTyndarius_LW.ts",
        "ultrasv3/individualultras/4UltraAvatarTyndariusv3.ts",
    ),
    // Ultra Bosses (Weekly)
    ultra(
        8300,
        "Champion Drakath",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraDrakath_LW.ts",
        "ultrasv3/individualultras/5ChampionDrakathv3.ts",
    ),
    ultra(
        8397,
        "Ultra Drago",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraDrago_LW.ts",
        "ultrasv3/individualultras/7UltraDragov3.ts",
    ),
    ultra(
        8547,
        "Ultra Dage",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraDage_LW.ts",
        "ultrasv3/individualultras/9UltraDagev3.ts",
    ),
    ultra(
        8692,
        "Ultra Nulgath",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraNulgath_LW.ts",
        "ultrasv3/individualultras/6UltraNulgathv3.ts",
    ),
    ultra(
        8746,
        "Ultra Darkon",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraDarkon_LW.ts",
        "ultrasv3/individualultras/8UltraDarkonv3.ts",
    ),
    ultra(
        9173,
        "Ultra Speaker",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraSpeaker_LW.ts",
        "ultrasv3/individualultras/10UltraSpeakerv3.ts",
    ),
    ultra(
        10301,
        "Ultra Gramiel",
        Category::UltraWeekly,
        Cadence::Weekly,
        "ultraslw/UltraGramiel_LW.ts",
        "ultrasv3/individualultras/11UltraGramielv3.ts",
    ),
];

/// A user-added custom quest entry persisted in [`Config`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomQuest {
    pub id: i64,
    pub name: String,
    pub cadence: Cadence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default)]
    pub member_only: bool,
}

/// User customizations persisted in `daily-tracker.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub ultra_family: UltraFamily,
    pub hidden: BTreeSet<i64>,
    pub pinned: BTreeSet<i64>,
    pub script_overrides: BTreeMap<i64, String>,
    pub custom: Vec<CustomQuest>,
}

impl Config {
    /// Reads `path`; returns `Ok(Config::default())` when the file does not exist yet.
    ///
    /// # Errors
    /// Returns an error if the file exists but cannot be read or parsed as JSON.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    /// Writes `self` atomically to `path` (temp file + rename, falling back to direct write).
    ///
    /// # Errors
    /// Returns an error if serializing or writing fails.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp, &bytes)?;
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
            fs::write(path, &bytes)?;
        }
        Ok(())
    }

    /// All tracked quest IDs (built-in + custom, excluding hidden ones unless `include_hidden`).
    #[must_use]
    pub fn tracked_ids(&self, include_hidden: bool) -> Vec<i64> {
        let mut ids = Vec::with_capacity(BUILTIN_QUESTS.len() + self.custom.len());
        for q in BUILTIN_QUESTS {
            if include_hidden || !self.hidden.contains(&q.id) {
                ids.push(q.id);
            }
        }
        for q in &self.custom {
            if (include_hidden || !self.hidden.contains(&q.id)) && !ids.contains(&q.id) {
                ids.push(q.id);
            }
        }
        ids
    }

    /// Resolved script path (relative to `scripts/`, or absolute if user picked outside) for `id`.
    #[must_use]
    pub fn script_for(&self, id: i64) -> Option<String> {
        if let Some(override_path) = self.script_overrides.get(&id)
            && !override_path.trim().is_empty()
        {
            return Some(override_path.clone());
        }
        if let Some(b) = builtin_by_id(id) {
            return Some(b.default_script(self.ultra_family).to_owned());
        }
        self.custom
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.script.clone())
            .filter(|s| !s.trim().is_empty())
    }

    /// Adds or updates a custom quest. Rejects non-positive IDs, empty names, and IDs already in
    /// the built-in catalog.
    ///
    /// # Errors
    /// Returns a human-readable validation message when the entry is invalid.
    pub fn add_custom(&mut self, mut quest: CustomQuest) -> Result<(), String> {
        if quest.id <= 0 {
            return Err("Enter a positive quest ID".into());
        }
        quest.name = quest.name.trim().to_owned();
        if quest.name.is_empty() {
            return Err("Enter a quest name".into());
        }
        if quest.cadence == Cadence::OneTimeChain {
            return Err("Custom quests must be Daily or Weekly".into());
        }
        if builtin_by_id(quest.id).is_some() {
            return Err(format!(
                "Quest #{} is already in the built-in list",
                quest.id
            ));
        }
        quest.script = quest
            .script
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(existing) = self.custom.iter_mut().find(|c| c.id == quest.id) {
            *existing = quest;
        } else {
            self.custom.push(quest);
        }
        Ok(())
    }

    /// Removes a custom quest by ID (and clears any pin/hide/script override for it).
    pub fn remove_custom(&mut self, id: i64) -> bool {
        let before = self.custom.len();
        self.custom.retain(|c| c.id != id);
        let removed = self.custom.len() != before;
        if removed {
            self.hidden.remove(&id);
            self.pinned.remove(&id);
            self.script_overrides.remove(&id);
        }
        removed
    }

    /// Toggles whether `id` is pinned.
    pub fn toggle_pin(&mut self, id: i64) -> bool {
        if self.pinned.remove(&id) {
            false
        } else {
            self.pinned.insert(id);
            true
        }
    }

    /// Hides or unhides `id`.
    pub fn set_hidden(&mut self, id: i64, hidden: bool) {
        if hidden {
            self.hidden.insert(id);
        } else {
            self.hidden.remove(&id);
        }
    }

    /// Sets or clears a per-quest script override.
    pub fn set_script_override(&mut self, id: i64, script: Option<String>) {
        match script
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            Some(s) => {
                self.script_overrides.insert(id, s);
            }
            None => {
                self.script_overrides.remove(&id);
            }
        }
    }
}

/// Finds a built-in quest definition by ID.
#[must_use]
pub fn builtin_by_id(id: i64) -> Option<&'static BuiltinQuest> {
    BUILTIN_QUESTS.iter().find(|q| q.id == id)
}

/// Looks up a quest's name from `QuestData.json` (if downloaded) for the Add Custom Quest form.
#[must_use]
pub fn lookup_cached_quest_name(paths: &Paths, id: i64) -> Option<String> {
    let summaries = quest_cache::read_summaries(&paths.quest_data_file()).ok()?;
    summaries.into_iter().find(|q| q.id == id).map(|q| q.name)
}

/// Result of one game-side refresh pass.
#[derive(Debug, Clone)]
pub struct RefreshOutcome {
    pub is_member: bool,
    pub statuses: HashMap<i64, QuestStatus>,
    /// Quest IDs that were still absent from `world.questTree` after `quests::load`.
    pub unloaded_ids: Vec<i64>,
    pub checked_at: Instant,
}

/// Evaluates a single quest's completion status given the loaded quest tree and Lord of Order
/// chain value (`world.getQuestValue(327)`).
fn evaluate_quest(
    bot: &Bot,
    id: i64,
    tree_map: &HashMap<i64, &crate::models::Quest>,
    loo_value: Option<i64>,
) -> QuestStatus {
    // Lord of Order chain steps (`7156`..=`7165`) are tracked by quest slot 327:
    // - `step <= val`: permanently completed.
    // - `step > val + 1`: future chain step not yet unlocked (`Locked`).
    // - `step == val + 1`: the active step for today (checked via `daily_complete`).
    if (LOO_FIRST_ID..=LOO_LAST_ID).contains(&id)
        && let Some(val) = loo_value
    {
        let step = id - LOO_FIRST_ID + 1;
        if val >= step {
            return QuestStatus::Completed;
        }
        if step > val + 1 {
            return QuestStatus::Locked;
        }
    }

    let Some(quest) = tree_map.get(&id) else {
        return QuestStatus::Unknown;
    };

    match quests::daily_complete(bot, quest) {
        Ok(true) => QuestStatus::Completed,
        Ok(false) => QuestStatus::Incomplete,
        Err(_) => QuestStatus::Unknown,
    }
}

/// Loads any missing tracked quests into `Quests.Tree` and queries completion + member status.
///
/// `skip_load_ids` lists IDs that already failed to load earlier in this session so periodic
/// refreshes do not stall waiting for an invalid custom quest ID. Pass an empty set on manual
/// refresh to retry everything.
///
/// Must be called from a worker thread (never the UI thread), because it calls into Flash.
///
/// # Errors
/// Returns `BotError` if the Flash host is unreachable.
pub fn refresh(
    bot: &Bot,
    ids: &[i64],
    skip_load_ids: &BTreeSet<i64>,
) -> BotResult<Option<RefreshOutcome>> {
    if !bot.state.lock().in_game {
        return Ok(None);
    }

    let is_member = bot
        .flash
        .get_or::<i64>("world.myAvatar.objData.iUpgDays", -1)?
        >= 0;

    let mut tree = quests::tree(bot)?;
    let to_load: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| !skip_load_ids.contains(id) && !tree.iter().any(|q| q.id == *id))
        .collect();

    if !to_load.is_empty() {
        if !bot.state.lock().in_game {
            return Ok(None);
        }
        // `quests::load` handles 30-ID chunking and `action_delay` pacing internally.
        quests::load(bot, &to_load)?;
        for _ in 0..LOAD_WAIT_TRIES {
            if !bot.state.lock().in_game {
                return Ok(None);
            }
            std::thread::sleep(LOAD_WAIT_STEP);
            tree = quests::tree(bot)?;
            if to_load.iter().all(|id| tree.iter().any(|q| q.id == *id)) {
                break;
            }
        }
    }

    let loo_value = quests::quest_value(bot, LOO_QUEST_SLOT).ok();

    let tree_map: HashMap<i64, &crate::models::Quest> = tree.iter().map(|q| (q.id, q)).collect();

    let unloaded_ids: Vec<i64> = to_load
        .into_iter()
        .filter(|id| !tree_map.contains_key(id))
        .collect();

    let mut statuses = HashMap::with_capacity(ids.len() + 10);
    for &id in ids {
        if !bot.state.lock().in_game {
            return Ok(None);
        }
        statuses.insert(id, evaluate_quest(bot, id, &tree_map, loo_value));
    }
    // Always evaluate all 10 Lord of Order steps from slot 327 even when some are hidden, so
    // `loo_completed` and `loo_done` stay accurate without loading hidden steps from the server.
    for loo_id in LOO_FIRST_ID..=LOO_LAST_ID {
        statuses
            .entry(loo_id)
            .or_insert_with(|| evaluate_quest(bot, loo_id, &tree_map, loo_value));
    }

    Ok(Some(RefreshOutcome {
        is_member,
        statuses,
        unloaded_ids,
        checked_at: Instant::now(),
    }))
}

/// Deduplicates a sequence of script paths (preserving first-seen order) so queueing multiple
/// quests that share a script (e.g. `WheelofDoom.ts`, `NSoDDaily.ts`, `LordOfOrder.ts`) only
/// enqueues each script once.
#[must_use]
pub fn deduplicate_scripts<I>(scripts: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for script in scripts {
        let key = script.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(script);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{FlashArg, FlashHost, HostError};
    use serde_json::json;
    use std::sync::Arc;

    struct MockHost {
        member_days: i64,
        loo_value: i64,
    }

    impl FlashHost for MockHost {
        fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
            match name {
                "getGameObject" => {
                    let path = match args.first() {
                        Some(FlashArg::String(s)) => s.as_str(),
                        _ => "",
                    };
                    match path {
                        "world.myAvatar.objData.iUpgDays" => Ok(self.member_days.to_string()),
                        "world.questTree" => Ok(json!({
                            "2091": { "QuestID": 2091, "sName": "Mine Crafting", "sField": "imr", "iIndex": 1 },
                            "802": { "QuestID": 802, "sName": "Elders' Blood", "sField": "imr", "iIndex": 2 },
                            "7156": { "QuestID": 7156, "sName": "Heart of Servitude", "sField": "imr", "iIndex": 3 },
                            "7158": { "QuestID": 7158, "sName": "Purification of Chaos", "sField": "imr", "iIndex": 4 },
                        })
                        .to_string()),
                        _ => Ok("null".into()),
                    }
                }
                "callGameFunction" => {
                    let fn_name = match args.first() {
                        Some(FlashArg::String(s)) => s.as_str(),
                        _ => "",
                    };
                    match fn_name {
                        "world.getAchievement" => {
                            let index = match args.get(2) {
                                Some(FlashArg::Number(n)) => *n as i64,
                                _ => 0,
                            };
                            Ok(if index == 1 { "1".into() } else { "0".into() })
                        }
                        "world.getQuestValue" => {
                            let slot = match args.get(1) {
                                Some(FlashArg::Number(n)) => *n as i64,
                                _ => 0,
                            };
                            Ok(if slot == LOO_QUEST_SLOT {
                                self.loo_value.to_string()
                            } else {
                                "0".into()
                            })
                        }
                        _ => Ok("null".into()),
                    }
                }
                _ => Ok("null".into()),
            }
        }
    }

    #[test]
    fn builtin_catalog_has_unique_ids_and_valid_scripts() {
        let mut seen = BTreeSet::new();
        for q in BUILTIN_QUESTS {
            assert!(seen.insert(q.id), "duplicate builtin quest ID {}", q.id);
            assert!(!q.name.is_empty(), "empty name for quest {}", q.id);
            assert!(
                q.script.ends_with(".ts"),
                "non-.ts script for quest {}",
                q.id
            );
            if q.category.is_ultra() {
                assert!(
                    q.ultras_v3_script.is_some_and(|s| s.ends_with(".ts")),
                    "ultra quest {} missing ultras_v3_script",
                    q.id
                );
            }
        }
        assert_eq!(BUILTIN_QUESTS.len(), 35);
    }

    #[test]
    fn config_round_trip_and_custom_validation() {
        let dir =
            std::env::temp_dir().join(format!("turu-daily-tracker-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join(FILE_NAME);

        let mut cfg = Config::default();
        assert_eq!(cfg.ultra_family, UltraFamily::LoneWolf);
        cfg.ultra_family = UltraFamily::UltrasV3;
        cfg.toggle_pin(2091);
        cfg.set_hidden(3075, true);
        cfg.set_script_override(8152, Some("custom/MyEzrajal.ts".into()));

        // Reject built-in duplicate and invalid inputs
        assert!(
            cfg.add_custom(CustomQuest {
                id: 2091,
                name: "Dup".into(),
                cadence: Cadence::Daily,
                script: None,
                member_only: false,
            })
            .is_err()
        );
        assert!(
            cfg.add_custom(CustomQuest {
                id: 0,
                name: "Zero".into(),
                cadence: Cadence::Daily,
                script: None,
                member_only: false,
            })
            .is_err()
        );
        assert!(
            cfg.add_custom(CustomQuest {
                id: 9999,
                name: "   ".into(),
                cadence: Cadence::Daily,
                script: None,
                member_only: false,
            })
            .is_err()
        );

        cfg.add_custom(CustomQuest {
            id: 9999,
            name: "  Custom Daily  ".into(),
            cadence: Cadence::Daily,
            script: Some("dailies/CryptoToken.ts".into()),
            member_only: false,
        })
        .unwrap();

        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(
            loaded.script_for(8152).as_deref(),
            Some("custom/MyEzrajal.ts")
        );
        assert_eq!(
            loaded.script_for(8153).as_deref(),
            Some("ultrasv3/individualultras/2UltraWardenv3.ts")
        );
        assert_eq!(
            loaded.script_for(9999).as_deref(),
            Some("dailies/CryptoToken.ts")
        );
        assert!(!loaded.tracked_ids(false).contains(&3075));
        assert!(loaded.tracked_ids(true).contains(&3075));

        // Reject OneTimeChain for custom quests.
        assert!(
            cfg.add_custom(CustomQuest {
                id: 9998,
                name: "Chain".into(),
                cadence: Cadence::OneTimeChain,
                script: None,
                member_only: false,
            })
            .is_err()
        );

        // remove_custom clears pin/hide/script override as well.
        cfg.toggle_pin(9999);
        cfg.set_hidden(9999, true);
        cfg.set_script_override(9999, Some("dailies/MineCrafting.ts".into()));
        assert!(cfg.remove_custom(9999));
        assert!(!cfg.pinned.contains(&9999));
        assert!(!cfg.hidden.contains(&9999));
        assert!(!cfg.script_overrides.contains_key(&9999));

        // Corrupt JSON returns InvalidData.
        fs::write(&path, "{ not valid json").unwrap();
        assert!(Config::load(&path).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deduplicate_scripts_preserves_order_case_insensitively() {
        let list = deduplicate_scripts([
            "dailies/WheelofDoom.ts".into(),
            "dailies/MineCrafting.ts".into(),
            "dailies/wheelofdoom.ts".into(),
            "dailies/NSoDDaily.ts".into(),
            "dailies/NSoDDaily.ts".into(),
        ]);
        assert_eq!(
            list,
            vec![
                "dailies/WheelofDoom.ts",
                "dailies/MineCrafting.ts",
                "dailies/NSoDDaily.ts",
            ]
        );
    }

    #[test]
    fn refresh_returns_none_when_logged_out() {
        let bot = Bot::new();
        bot.flash.set_host(Some(Arc::new(MockHost {
            member_days: 30,
            loo_value: 2,
        })));
        assert!(
            refresh(&bot, &[2091, 7156], &BTreeSet::new())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn refresh_checks_daily_complete_member_loo_chain_and_skip_load() {
        let bot = Bot::new();
        bot.flash.set_host(Some(Arc::new(MockHost {
            member_days: -1,
            loo_value: 2,
        })));
        bot.state.lock().in_game = true;

        // 99999 is missing from questTree; skipping its load avoids stalling and yields Unknown.
        let mut skip = BTreeSet::new();
        skip.insert(99999);
        let outcome = refresh(&bot, &[2091, 802, 7156, 7158, 7159, 99999], &skip)
            .unwrap()
            .unwrap();
        assert!(!outcome.is_member);
        assert_eq!(outcome.statuses[&2091], QuestStatus::Completed);
        assert_eq!(outcome.statuses[&802], QuestStatus::Incomplete);
        // Slot 327 == 2: step 1 (7156) Completed, step 2 (7157, omitted/hidden) Completed,
        // step 3 (7158) active Incomplete, step 4 (7159) Locked, step 10 (7165, omitted) Locked.
        assert_eq!(outcome.statuses[&7156], QuestStatus::Completed);
        assert_eq!(outcome.statuses[&7157], QuestStatus::Completed);
        assert_eq!(outcome.statuses[&7158], QuestStatus::Incomplete);
        assert_eq!(outcome.statuses[&7159], QuestStatus::Locked);
        assert_eq!(outcome.statuses[&7165], QuestStatus::Locked);
        assert_eq!(outcome.statuses[&99999], QuestStatus::Unknown);
    }
}
