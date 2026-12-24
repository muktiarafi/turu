//! The map's shops in Grabber > Shops (VibeSkua's Omniscope, "Scan Current Map Shops"): the shops
//! the current map opens, read from its SWF by a [`Scanner`] and kept per map file, as
//! [`map_items`] does with its items. The reader is the frontend's (`frontend/src/map_shops.rs`).
//!
//! The IDs are what the map's file says: a shop may be closed since, or not open to the character.
//! So nothing loads them by itself; the user picks one. The file doesn't name its shops either, and
//! no public list does: a shop's name is known once the game has loaded it, and kept from then on
//! ([`remember_name`]).

use crate::Bot;
use crate::error::{BotError, BotResult};
use crate::map_items::{self, MAPS_URL};
use crate::models::MapShop;

/// Finds the shops a map SWF opens: their IDs.
pub type Scanner = dyn Fn(&[u8]) -> Result<Vec<i64>, String> + Send + Sync;

/// The current map's shops, by ID: the saved result for its file, else its SWF scanned. A result
/// with shops is saved. A shop some client has loaded before has its name.
pub fn find(bot: &Bot, scan: &Scanner) -> BotResult<Vec<MapShop>> {
    find_at(bot, MAPS_URL, scan)
}

/// [`find`] with the map files at `base_url` (tests use a local server).
pub fn find_at(bot: &Bot, base_url: &str, scan: &Scanner) -> BotResult<Vec<MapShop>> {
    let file = map_items::current_file(bot)?;
    let map_name = map_items::current_name(bot);
    let saved_path = bot.paths.map_shops_file();
    let ids = match map_items::read_saved::<i64>(&saved_path).remove(&file) {
        Some(ids) => ids,
        None => {
            let swf = map_items::map_swf_at(bot, base_url, &file)?;
            let ids =
                scan(&swf).map_err(|e| BotError::Other(format!("Couldn't read {file}: {e}")))?;
            if !ids.is_empty() {
                map_items::save_entry(&saved_path, file.clone(), ids.clone());
            }
            ids
        }
    };
    let mut names = map_items::read_map::<String>(&bot.paths.shop_names_file());
    for shop in &bot.state.lock().loaded_shops {
        if !shop.name.is_empty() {
            names.insert(shop.id.to_string(), shop.name.clone());
        }
    }
    Ok(ids
        .into_iter()
        .map(|id| MapShop {
            id,
            name: names.remove(&id.to_string()).unwrap_or_default(),
            map_file_path: file.clone(),
            map_name: map_name.clone(),
        })
        .collect())
}

/// Keeps the name of a shop the game loaded in `shop-names.json`, for every client from now on.
/// Returns at once: a thread of its own writes the file, as this is called from the packet handler,
/// and the bot's work thread has counter attacks to answer, which mustn't wait for a file.
///
/// Turu: VibeSkua lists only the shops this client loaded; Turu lists the map's too, and nothing
/// else names those.
pub(crate) fn remember_name(bot: &Bot, id: i64, name: String) {
    let path = bot.paths.shop_names_file();
    let spawned = std::thread::Builder::new()
        .name("Turu Shop Name".into())
        .spawn(move || {
            let key = id.to_string();
            if map_items::read_map::<String>(&path).get(&key) != Some(&name) {
                map_items::save_entry(&path, key, name);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("Couldn't save the name of shop {id}: {e}");
    }
}
