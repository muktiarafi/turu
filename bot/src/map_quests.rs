//! Quests discovered from the current map's SWF and the equipped pet's SWF for Grabber > Quests
//! and `/map?quests=1`.
//!
//! Uses the same SWF fetch (`FlashHost::loaded_swf`, falling back to CDN download) and per-file
//! JSON caching as [`crate::map_shops`] and [`crate::map_items`]. The bytecode reader lives in
//! the frontend (`frontend/src/map_quests.rs`).

use crate::Bot;
use crate::api::inventory;
use crate::error::{BotError, BotResult};
use crate::map_items::{self, MAPS_URL};
use crate::models::{ItemBase, MapQuest, MapQuestSource};
use crate::quest_cache::{self, QuestSource};
use crate::reads;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

/// Base URL for non-map game files (such as `items/pets/<name>.swf`).
pub const GAMEFILES_URL: &str = "https://game.aq.com/game/gamefiles/";

/// Finds the quests a map or pet SWF opens: their IDs, sorted and unique.
pub type Scanner = dyn Fn(&[u8]) -> Result<Vec<i64>, String> + Send + Sync;

/// The current map's quests, by ID: the saved result for its file, else its SWF scanned.
/// Non-empty results persist in `map-quests.json`; empty results are cached for this session.
pub fn find_map(bot: &Bot, scan: &Scanner) -> BotResult<Vec<MapQuest>> {
    find_map_at(bot, MAPS_URL, scan)
}

/// [`find_map`] with map files served from `base_url` (tests use a local HTTP server).
pub fn find_map_at(bot: &Bot, base_url: &str, scan: &Scanner) -> BotResult<Vec<MapQuest>> {
    let file = map_items::current_file(bot)?;
    let map_name = map_items::current_name(bot);
    let saved_path = bot.paths.map_quests_file();
    let ids = match map_items::read_saved::<i64>(&saved_path).remove(&file) {
        Some(ids) => ids,
        None if bot.read_hooks.maps_without_quests.lock().contains(&file) => Vec::new(),
        None => {
            let swf = map_items::map_swf_at(bot, base_url, &file)?;
            let ids =
                scan(&swf).map_err(|e| BotError::Other(format!("Couldn't read {file}: {e}")))?;
            if !ids.is_empty() {
                map_items::save_entry(&saved_path, file.clone(), ids.clone());
            } else if map_items::current_file(bot).ok().as_deref() == Some(file.as_str()) {
                bot.read_hooks
                    .maps_without_quests
                    .lock()
                    .insert(file.clone());
            }
            ids
        }
    };
    Ok(ids
        .into_iter()
        .map(|id| MapQuest {
            id,
            name: String::new(),
            source: MapQuestSource::Map,
            file_path: file.clone(),
            source_name: map_name.clone(),
        })
        .collect())
}

/// The real equipped pet from inventory (`bEquip` true, `sES == "pe"` or `sType == "Pet"`).
/// Reads inventory rather than `objData.eqp.pe` so client-side Cosmetics overrides don't replace it.
pub fn equipped_pet(bot: &Bot) -> BotResult<Option<ItemBase>> {
    Ok(inventory::equipped_items(bot)?.into_iter().find(|item| {
        (item.equip_slot.eq_ignore_ascii_case("pe") || item.category.eq_ignore_ascii_case("Pet"))
            && normalize_pet_file(&item.file_link).is_some()
    }))
}

/// Normalizes a pet's `sFile` relative to `gamefiles/` (e.g. `items/pets/Foo.swf`).
/// Returns `None` for empty strings, `"none"`, slash-only inputs, or paths containing `.` / `..`.
pub fn normalize_pet_file(file: &str) -> Option<String> {
    let normalized = file.trim().replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("items/") {
        Some(trimmed.to_owned())
    } else if lower.starts_with("pets/") {
        Some(format!("items/{trimmed}"))
    } else {
        Some(format!("items/pets/{trimmed}"))
    }
}

/// The equipped pet's quests, if a pet is equipped: `Ok(None)` when no pet is equipped, or
/// `Ok(Some((pet_name, quests)))` when one is. Non-empty results persist in `pet-quests.json`;
/// empty results (cosmetic pets) are cached for this session.
pub fn find_equipped_pet(bot: &Bot, scan: &Scanner) -> BotResult<Option<(String, Vec<MapQuest>)>> {
    find_equipped_pet_at(bot, GAMEFILES_URL, scan)
}

/// [`find_equipped_pet`] with gamefiles served from `base_url` (tests use a local HTTP server).
pub fn find_equipped_pet_at(
    bot: &Bot,
    base_url: &str,
    scan: &Scanner,
) -> BotResult<Option<(String, Vec<MapQuest>)>> {
    let Some(pet) = equipped_pet(bot)? else {
        return Ok(None);
    };
    let Some(file) = normalize_pet_file(&pet.file_link) else {
        return Ok(None);
    };
    let pet_name = pet.name.trim().to_owned();
    let saved_path = bot.paths.pet_quests_file();
    let ids = match map_items::read_saved::<i64>(&saved_path).remove(&file) {
        Some(ids) => ids,
        None if bot.read_hooks.pets_without_quests.lock().contains(&file) => Vec::new(),
        None => {
            let swf = map_items::map_swf_at(bot, base_url, &file)?;
            let ids =
                scan(&swf).map_err(|e| BotError::Other(format!("Couldn't read {file}: {e}")))?;
            if !ids.is_empty() {
                map_items::save_entry(&saved_path, file.clone(), ids.clone());
            } else {
                bot.read_hooks
                    .pets_without_quests
                    .lock()
                    .insert(file.clone());
            }
            ids
        }
    };
    let quests = ids
        .into_iter()
        .map(|id| MapQuest {
            id,
            name: String::new(),
            source: MapQuestSource::Pet,
            file_path: file.clone(),
            source_name: pet_name.clone(),
        })
        .collect();
    Ok(Some((pet_name, quests)))
}

struct CachedQuestNames {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    names: Arc<HashMap<i64, String>>,
}

/// Process-wide cache of `QuestData.json` quest ID -> name, keyed by `(path, modified, len)`
/// so repeated Grabber or `/map?quests=1` calls avoid re-parsing the ~20 MB JSON file.
static QUEST_NAMES_CACHE: Mutex<Option<CachedQuestNames>> = Mutex::new(None);

fn cached_quest_names(path: &PathBuf) -> Option<Arc<HashMap<i64, String>>> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            let mut guard = QUEST_NAMES_CACHE.lock();
            if guard.as_ref().is_some_and(|c| c.path == *path) {
                *guard = None;
            }
            return None;
        }
    };
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let len = meta.len();
    {
        let guard = QUEST_NAMES_CACHE.lock();
        if let Some(cached) = guard.as_ref()
            && cached.path == *path
            && cached.modified == modified
            && cached.len == len
        {
            return Some(cached.names.clone());
        }
    }
    let summaries = quest_cache::read_summaries(path)
        .inspect_err(|e| tracing::warn!("Couldn't read {}: {e}", path.display()))
        .ok()?;
    let mut names = HashMap::with_capacity(summaries.len());
    for summary in summaries {
        let name = summary.name.trim();
        if !name.is_empty() {
            names.entry(summary.id).or_insert_with(|| name.to_owned());
        }
    }
    let names = Arc::new(names);
    *QUEST_NAMES_CACHE.lock() = Some(CachedQuestNames {
        path: path.clone(),
        modified,
        len,
        names: names.clone(),
    });
    Some(names)
}

/// Fills missing quest names on `quests` from local `QuestData.json` when present.
pub fn fill_names_from_cache(bot: &Bot, quests: &mut [MapQuest]) {
    if quests.iter().all(|q| !q.name.is_empty()) {
        return;
    }
    let path = bot.paths.quest_data_file();
    let Some(names) = cached_quest_names(&path) else {
        return;
    };
    for quest in quests {
        if quest.name.is_empty()
            && let Some(name) = names.get(&quest.id)
        {
            quest.name = name.clone();
        }
    }
}

/// [`fill_names_from_cache`], downloading `QuestData.json` from `source` first when there is none:
/// until then every quest the client hasn't loaded is nameless.
pub fn download_names(
    bot: &Bot,
    quests: &mut [MapQuest],
    source: &dyn QuestSource,
) -> Result<(), String> {
    reads::ensure_quest_data(&bot.paths, source).map_err(|e| e.to_string())?;
    fill_names_from_cache(bot, quests);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_pet_file_paths_and_rejects_invalid_ones() {
        assert_eq!(
            normalize_pet_file("items/pets/CragBamboozle.swf").as_deref(),
            Some("items/pets/CragBamboozle.swf")
        );
        assert_eq!(
            normalize_pet_file("/items\\pets\\Larvae.swf").as_deref(),
            Some("items/pets/Larvae.swf")
        );
        assert_eq!(
            normalize_pet_file("pets/Drudgen.swf").as_deref(),
            Some("items/pets/Drudgen.swf")
        );
        assert_eq!(
            normalize_pet_file("Nulgath/Drudgen.swf").as_deref(),
            Some("items/pets/Nulgath/Drudgen.swf")
        );
        assert_eq!(
            normalize_pet_file("Larvae.swf").as_deref(),
            Some("items/pets/Larvae.swf")
        );
        for bad in [
            "",
            "   ",
            "none",
            "NONE",
            "/",
            "\\",
            "///",
            ".",
            "items/./x.swf",
            "../secret.swf",
            "items/../x.swf",
            "items//x.swf",
        ] {
            assert_eq!(normalize_pet_file(bad), None, "expected None for {bad:?}");
        }
    }
}
