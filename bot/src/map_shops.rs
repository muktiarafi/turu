//! The map's shops in Grabber > Shops (VibeSkua's Omniscope, "Scan Current Map Shops"): the shops
//! the current map opens, read from its SWF by a [`Scanner`] and kept per map file, as
//! [`map_items`] does with its items. The reader is the frontend's (`frontend/src/map_shops.rs`).
//!
//! The IDs are what the map's file says: a shop may be closed since, or not open to the character.
//! So nothing loads them by itself; the user picks one.

use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::map_items::{self, MAPS_URL};
use crate::models::MapShop;

/// Finds the shops a map SWF opens: their IDs.
pub type Scanner = dyn Fn(&[u8]) -> Result<Vec<i64>, String> + Send + Sync;

/// The current map's shops, by ID: the saved result for its file, else its SWF scanned. A result
/// with shops is saved. A shop loaded in this client has its name.
pub fn find(bot: &Bot, scan: &Scanner) -> BotResult<Vec<MapShop>> {
    find_at(bot, MAPS_URL, scan)
}

/// [`find`] with the map files at `base_url` (tests use a local server).
pub fn find_at(bot: &Bot, base_url: &str, scan: &Scanner) -> BotResult<Vec<MapShop>> {
    let file = map_items::current_file(bot)?;
    let map_name = map_items::current_name(bot);
    let saved_path = bot.paths.map_shops_file();
    let mut saved = map_items::read_saved::<i64>(&saved_path);
    let ids = match saved.get(&file) {
        Some(ids) => ids.clone(),
        None => {
            let swf = map_items::map_swf_at(bot, base_url, &file)?;
            let ids =
                scan(&swf).map_err(|e| BotError::Other(format!("Couldn't read {file}: {e}")))?;
            if !ids.is_empty() {
                saved.insert(file.clone(), ids.clone());
                map_items::save(&saved_path, &saved);
            }
            ids
        }
    };
    let state = bot.state.lock();
    let name = |id| state.loaded_shops.iter().find(|shop| shop.id == id);
    Ok(ids
        .into_iter()
        .map(|id| MapShop {
            id,
            name: name(id).map(|shop| shop.name.clone()).unwrap_or_default(),
            map_file_path: file.clone(),
            map_name: map_name.clone(),
        })
        .collect())
}
