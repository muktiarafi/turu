//! The order Flash Player lists an AS3 object's keys in, for the quest lists VibeSkua reads by
//! position.
//!
//! Turu: VibeSkua reads a quest's `oItems` and `oReqd` (`{ "<ItemID>": item }`) as lists
//! (`DictionaryListConverter`), in the order Flash Player enumerates the object, and the C#
//! scripts pair those lists with monster lists by position (CoreStory's `KillQuest(id, map,
//! string[])`). Ruffle enumerates an object in the order of its own hash table (FNV over
//! hashbrown), so Turu read the items in another order and hunted items on the wrong monster
//! (Heart of Ice, 2527: Frozen Snowball on Polar Elemental). This puts the keys back in Flash
//! Player's order, worked out from avmplus (`InlineHashtable`, `ScriptObject::setAtomProperty`):
//!
//! - A key that is an integer (`"15213"`) is stored as an int atom, `(n << 3) | 6`, and the table
//!   hashes the atom's bits: its home slot is `((0x7FFFFFF8 & atom) >> 2) & bitmask`, probed
//!   quadratically over the even (key) slots on a collision.
//! - A new object's table holds 2 pairs (4 atoms); after each new key it grows to the next power
//!   of two when `5 * (size + 1) >= 2 * atoms` and re-inserts its keys in slot order.
//! - Enumeration lists the integer keys first, in slot order, then the other keys.
//!
//! What Turu can't know is the order the game inserted the keys in, which only decides
//! collisions: Ruffle's order has lost it. Ascending ID is assumed. Checked against Skua's
//! `QuestData.json` (written on Flash Player): of its 3586 requirement lists of two or more
//! items, 3538 come out in its order, and of the 1378 not in ascending order, 1337; each list
//! that differs has two keys on one home slot that the game inserted in another order.

use serde_json::{Map, Value};

/// The order to list a JSON object's entries in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOrder {
    /// As the JSON was read.
    AsRead,
    /// As Flash Player enumerates the AS3 object (see the module's notes).
    Flash,
}

/// The largest integer avmplus keeps in an int atom on 32-bit builds (`atomMaxIntValue`); a key
/// above it is stored as a string. Item IDs are far below it.
const MAX_INT_ATOM: u32 = (1 << 28) - 1;

/// The entries of `map` in `order`.
pub fn entries(map: &Map<String, Value>, order: KeyOrder) -> Vec<(&String, &Value)> {
    match order {
        KeyOrder::AsRead => map.iter().collect(),
        KeyOrder::Flash => flash_entries(map),
    }
}

fn flash_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut ints: Vec<(u32, &String, &Value)> = Vec::new();
    let mut others = Vec::new();
    for (key, value) in map {
        match int_key(key) {
            Some(n) => ints.push((n, key, value)),
            None => others.push((key, value)),
        }
    }
    // The game's insertion order is unknown (see the module's notes): ascending ID.
    ints.sort_unstable_by_key(|(n, _, _)| *n);
    let keys: Vec<u32> = ints.iter().map(|(n, _, _)| *n).collect();
    let mut out: Vec<(&String, &Value)> = Vec::with_capacity(map.len());
    for n in flash_int_order(&keys) {
        if let Some((_, key, value)) = ints.iter().find(|(m, _, _)| *m == n) {
            out.push((key, value));
        }
    }
    out.extend(others);
    out
}

/// `key` as avmplus stores it: an int atom when it is a canonical non-negative integer
/// (`"15213"`, not `"015"` or `"+1"`) that fits one.
fn int_key(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n <= MAX_INT_ATOM && n.to_string() == key).then_some(n)
}

/// Integer keys inserted in this order into a new AS3 object, in the order it enumerates them.
fn flash_int_order(keys: &[u32]) -> Vec<u32> {
    // Atom slots: key at an even index, its value at the next one (not kept here).
    let mut atoms = 4usize;
    let mut table: Vec<Option<u32>> = vec![None; atoms];
    let mut size = 0usize;
    for &key in keys {
        let i = find(&table, key);
        if table[i] == Some(key) {
            continue;
        }
        table[i] = Some(key);
        size += 1;
        // `InlineHashtable::isFull`, then `grow`: the next power of two, re-inserted in slot order.
        if 5 * (size + 1) >= 2 * atoms {
            atoms = (atoms + 1).next_power_of_two();
            let mut grown = vec![None; atoms];
            for old in table.iter().step_by(2).flatten() {
                let j = find(&grown, *old);
                grown[j] = Some(*old);
            }
            table = grown;
        }
    }
    table.into_iter().step_by(2).flatten().collect()
}

/// `InlineHashtable::find`: the even slot that holds `key`, or the empty one it would go in.
fn find(table: &[Option<u32>], key: u32) -> usize {
    let atom = (u64::from(key) << 3) | 6;
    let bitmask = (table.len() - 1) & !1;
    let mut i = (((0x7FFF_FFF8 & atom) >> 2) as usize) & bitmask;
    let mut n = 7 << 1;
    while let Some(k) = table[i] {
        if k == key {
            break;
        }
        n += 2;
        i = (i + n) & bitmask;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn order(value: Value) -> Vec<String> {
        let Value::Object(map) = value else {
            unreachable!()
        };
        entries(&map, KeyOrder::Flash)
            .into_iter()
            .map(|(k, _)| k.clone())
            .collect()
    }

    // The quests' expected orders are the ones in Skua's QuestData.json (written on Flash Player).

    #[test]
    fn heart_of_ice_lists_glacier_core_first() {
        // 2527: Glacier Core, then Frozen Snowball.
        assert_eq!(
            order(json!({ "15213": {}, "15212": {} })),
            ["15212", "15213"]
        );
    }

    #[test]
    fn keys_out_of_ascending_order_follow_the_table() {
        // 61, Hair, Tooth and Bone: Finger Bone (384) wraps to the first slot of an 8-pair table.
        assert_eq!(
            order(json!({ "382": {}, "383": {}, "384": {} })),
            ["384", "382", "383"]
        );
        // 2528 (Frostvale): Diamond Snowflake, IceHeart Amulet, Frozen Heart.
        assert_eq!(
            order(json!({ "15214": {}, "15215": {}, "15216": {} })),
            ["15216", "15214", "15215"]
        );
    }

    #[test]
    fn a_collision_goes_to_the_first_inserted_key() {
        // 135 lists [669, 661]: both hash to one slot of a 4-pair table and the game inserted
        // 669 first. Turu assumes ascending order, so it lists 661 first.
        assert_eq!(order(json!({ "669": {}, "661": {} })), ["661", "669"]);
        assert_eq!(flash_int_order(&[669, 661]), [669, 661]);
    }

    #[test]
    fn integer_keys_come_before_the_others() {
        assert_eq!(order(json!({ "015": {}, "4": {} })), ["4", "015"]);
    }

    /// 2528 as `world.questTree` holds it: three requirements and an accept requirement, keyed
    /// out of Flash's order.
    fn absolute_zero_success() -> Value {
        let item =
            |id: i64, name: &str| json!({ "ItemID": id, "sName": name, "iQty": 1, "bTemp": 1 });
        json!({
            "QuestID": 2528,
            "sName": "Absolute Zero Success",
            "oItems": {
                "15214": item(15214, "IceHeart Amulet"),
                "15215": item(15215, "Frozen Heart"),
                "15216": item(15216, "Diamond Snowflake"),
            },
            "turnin": [
                { "ItemID": 15214, "iQty": 2 },
                { "ItemID": 15215, "iQty": 3 },
                { "ItemID": 15216, "iQty": 4 },
            ],
            "oReqd": {
                "382": item(382, "Witch Hair"),
                "383": item(383, "Berserker tooth"),
                "384": item(384, "Finger Bone"),
            },
        })
    }

    #[test]
    fn loaded_quests_list_their_items_in_flash_order() {
        let quest = crate::models::Quest::tree_from(json!({ "2528": absolute_zero_success() }))
            .pop()
            .unwrap();
        let ids =
            |items: &[crate::models::QuestItem]| items.iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&quest.requirements), [15216, 15214, 15215]);
        // The quantities still come from `turnin`, by ID.
        assert_eq!(
            quest
                .requirements
                .iter()
                .map(|i| i.quantity)
                .collect::<Vec<_>>(),
            [4, 2, 3]
        );
        assert_eq!(ids(&quest.accept_requirements), [384, 382, 383]);
    }

    #[test]
    fn cached_quests_list_their_items_in_flash_order() {
        let quest = crate::quest_cache::QuestData::from_raw(&absolute_zero_success()).unwrap();
        let ids = |items: &[crate::quest_cache::QuestDataItem]| {
            items.iter().map(|i| i.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&quest.requirements), [15216, 15214, 15215]);
        assert_eq!(ids(&quest.accept_requirements), [384, 382, 383]);
    }
}
