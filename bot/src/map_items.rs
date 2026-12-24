//! Grabber > GetMap Item IDs (VibeSkua `Map.FindMapItems`): the current map's SWF, as the game
//! loaded it or downloaded, scanned for map items by a [`Scanner`], with the results kept per map file.
//!
//! VibeSkua decompiles the SWF with FFDec and searches the ActionScript text. Turu reads the
//! AS3 bytecode instead; that reader is in the app (`app/src/map_items.rs`), because this crate
//! doesn't depend on Ruffle's crates, and is passed in as the [`Scanner`].

use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::models::MapItem;
use parking_lot::Mutex;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// Where the game's map files are (VibeSkua `DownloadMapSWF`).
pub const MAPS_URL: &str = "https://game.aq.com/game/gamefiles/maps/";

/// Maximum map SWF download size we accept (64 MiB).
const MAX_SWF_BYTES: u64 = 64 * 1024 * 1024;

/// Serializes read-modify-write updates to map cache files within this process.
static SAVE_LOCK: Mutex<()> = Mutex::new(());

/// Finds the map items in a map SWF: each item's ID and its quest (0 when none).
pub type Scanner = dyn Fn(&[u8]) -> Result<Vec<(i64, i64)>, String> + Send + Sync;

/// What was found in each map (its items, or its shops' IDs), by map file path.
pub(crate) type Saved<T> = HashMap<String, Vec<T>>;

pub(crate) fn read_saved<T: DeserializeOwned>(path: &Path) -> Saved<T> {
    read_map(path)
}

/// The JSON object at `path`; empty when there is none or it can't be read.
pub(crate) fn read_map<V: DeserializeOwned>(path: &Path) -> HashMap<String, V> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Re-reads `path` under an in-process and cross-process lock, merges `(key, value)`, and
/// atomically replaces `path` so concurrent tabs/requests don't drop each other's cached maps.
pub(crate) fn save_entry<V: Serialize + DeserializeOwned>(path: &Path, key: String, value: V) {
    let _in_proc = SAVE_LOCK.lock();
    let _file_lock = path.parent().and_then(|dir| {
        fs::create_dir_all(dir).ok()?;
        let lock_path = path.with_extension("lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .ok()?;
        file.lock().ok()?;
        Some(file)
    });
    let mut saved = read_map::<V>(path);
    saved.insert(key, value);
    save(path, &saved);
}

fn save<V: Serialize>(path: &Path, saved: &HashMap<String, V>) {
    let written = serde_json::to_string_pretty(saved)
        .map_err(std::io::Error::other)
        .and_then(|text| {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            // Through a file of this process's own: two tabs saving at once mustn't leave half a
            // file.
            static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let temp = path.with_extension(format!(
                "{}-{}.tmp",
                std::process::id(),
                WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::write(&temp, text)?;
            fs::rename(&temp, path).inspect_err(|_| {
                let _ = fs::remove_file(&temp);
            })
        });
    if let Err(e) = written {
        tracing::warn!("Couldn't save {}: {e}", path.display());
    }
}

/// Downloads `url` (the game's map files need no login).
fn download(url: &str) -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(crate::GAME_USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{url}: {e}"))?;
    if response.content_length().is_some_and(|n| n > MAX_SWF_BYTES) {
        return Err(format!("{url}: SWF too large (> 64 MiB)"));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_SWF_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{url}: {e}"))?;
    if bytes.len() as u64 > MAX_SWF_BYTES {
        return Err(format!("{url}: SWF too large (> 64 MiB)"));
    }
    Ok(bytes)
}

/// The current map's items (VibeSkua `FindMapItems`): the saved result for its file, unless
/// `refresh`; otherwise its SWF ([`map_swf`]) scanned. A result with items is
/// saved (map files are versioned by name, so it stays right).
pub fn find(bot: &Bot, scan: &Scanner, refresh: bool) -> BotResult<Vec<MapItem>> {
    find_at(bot, MAPS_URL, scan, refresh)
}

/// The current map's file path (`moveToArea`'s `strMapFileName`).
pub fn current_file(bot: &Bot) -> BotResult<String> {
    bot.state
        .lock()
        .map_file_path
        .clone()
        .filter(|f| !f.trim().is_empty())
        .ok_or_else(|| BotError::Other("Join a map first: its file isn't known yet.".into()))
}

/// The current map's name ("" when none is known).
pub(crate) fn current_name(bot: &Bot) -> String {
    let state = bot.state.lock();
    let name = state.map_name.clone().or_else(|| state.last_map.clone());
    name.unwrap_or_default()
}

/// A map file's SWF (a [`current_file`] path): the copy the game loaded when it's still
/// loaded ([`FlashHost::loaded_swf`](crate::FlashHost::loaded_swf)), else downloaded from
/// [`MAPS_URL`].
pub fn map_swf(bot: &Bot, file: &str) -> BotResult<Vec<u8>> {
    map_swf_at(bot, MAPS_URL, file)
}

pub(crate) fn map_swf_at(bot: &Bot, base_url: &str, file: &str) -> BotResult<Vec<u8>> {
    match bot.flash.loaded_swf(file) {
        Some(swf) => Ok(swf),
        None => download_at(base_url, file),
    }
}

fn download_at(base_url: &str, file: &str) -> BotResult<Vec<u8>> {
    let url = format!("{}{}", base_url, file.trim_start_matches('/'));
    download(&url).map_err(BotError::Other)
}

/// [`find`] with the map files at `base_url` (tests use a local server).
pub fn find_at(
    bot: &Bot,
    base_url: &str,
    scan: &Scanner,
    refresh: bool,
) -> BotResult<Vec<MapItem>> {
    let file = current_file(bot)?;
    let name = current_name(bot);
    let saved_path = bot.paths.map_items_file();
    if !refresh && let Some(items) = read_saved::<MapItem>(&saved_path).remove(&file) {
        return Ok(items);
    }
    let swf = map_swf_at(bot, base_url, &file)?;
    let found = scan(&swf).map_err(|e| BotError::Other(format!("Couldn't read {file}: {e}")))?;
    let mut items: Vec<MapItem> = found
        .into_iter()
        .map(|(id, quest_id)| MapItem {
            id,
            quest_id,
            map_file_path: file.clone(),
            map_name: name.clone(),
        })
        .collect();
    items.sort_by_key(|i| i.id);
    if !items.is_empty() {
        save_entry(&saved_path, file, items.clone());
    }
    Ok(items)
}
