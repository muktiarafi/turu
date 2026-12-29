//! Shorter answers. A bag, a bank or a shop is hundreds of rows, most of whose fields say
//! nothing (`"member":false`, `"enhancementLevel":0`), and the model pays for each one. The rows
//! of the lists named here go out without them; what an answer says otherwise keeps every field,
//! since there a `false` can be the news (`available`, `loaded`). Only the tools' answers are
//! trimmed: the control API's own replies stay whole.

use serde::Serialize;
use serde_json::Value;
use turu_api_types::{Container, Inventory};

/// Numbers whose 0 means "none". Any other 0 is kept: having 0 of something is an answer.
const NONE_WHEN_ZERO: [&str; 5] = [
    "enhancementLevel",
    "requiredClassId",
    "requiredClassPoints",
    "requiredFactionId",
    "requiredFactionRep",
];

/// How many items of each container `inventory` answers by default, and at most (what Turu
/// answers).
pub const ITEMS: usize = 100;
pub const ITEMS_MAX: usize = Container::MAX_ITEMS;

/// `body` as JSON, the objects in the lists at `lists` (JSON pointers) without the fields that
/// are `false`, `null`, empty, or 0 where that means none.
pub fn rows<T: Serialize>(body: &T, lists: &[&str]) -> serde_json::Result<Value> {
    let mut value = serde_json::to_value(body)?;
    for list in lists {
        if let Some(Value::Array(rows)) = value.pointer_mut(list) {
            rows.iter_mut().for_each(trim);
        }
    }
    Ok(value)
}

fn trim(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(trim),
        Value::Object(fields) => {
            fields.values_mut().for_each(trim);
            fields.retain(|name, value| match value {
                Value::Null | Value::Bool(false) => false,
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty(),
                Value::Number(n) => {
                    n.as_f64() != Some(0.0) || !NONE_WHEN_ZERO.contains(&name.as_str())
                }
                _ => true,
            });
        }
        _ => {}
    }
}

/// Where an [`Inventory`]'s items are.
pub const INVENTORY: [&str; 4] = [
    "/inventory/items",
    "/temp/items",
    "/house/items",
    "/bank/items",
];

/// Keeps the first `limit` items of each container (`matched` still counts them all).
pub fn cut(inventory: &mut Inventory, limit: Option<u32>) {
    let limit = limit.map_or(ITEMS, |l| l as usize).clamp(1, ITEMS_MAX);
    for container in [
        &mut inventory.inventory,
        &mut inventory.temp,
        &mut inventory.house,
        &mut inventory.bank,
    ]
    .into_iter()
    .flatten()
    {
        container.items.truncate(limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use turu_api_types::ItemRow;

    #[test]
    fn a_row_keeps_what_says_something() {
        let body = json!({
            "bank": { "loaded": false, "used": 0, "items": [
                { "id": 1, "name": "Old Note", "quantity": 0, "member": false, "ac": true,
                  "enhancementLevel": 0, "slot": "", "tags": [], "rate": null }
            ] },
            "quests": [{ "available": false }]
        });
        let trimmed = rows(&body, &["/bank/items", "/nowhere"]).unwrap();
        assert_eq!(
            trimmed,
            json!({
                "bank": { "loaded": false, "used": 0, "items": [
                    { "id": 1, "name": "Old Note", "quantity": 0, "ac": true }
                ] },
                "quests": [{ "available": false }]
            })
        );
    }

    /// Every field left out reads back as what it was.
    #[test]
    fn a_trimmed_item_reads_back_the_same() {
        let item = ItemRow {
            id: 7,
            name: "Dusk Blade".into(),
            quantity: 1,
            max_stack: 1,
            category: "Sword".into(),
            slot: "Weapon".into(),
            ..ItemRow::default()
        };
        let trimmed = rows(&json!({ "items": [&item] }), &["/items"]).unwrap();
        assert!(trimmed["items"][0].get("equipped").is_none());
        let back: ItemRow = serde_json::from_value(trimmed["items"][0].clone()).unwrap();
        assert_eq!(back, item);
    }

    #[test]
    fn containers_are_cut_but_still_counted() {
        let mut inventory = Inventory {
            bank: Some(Container {
                items: vec![ItemRow::default(); 250],
                matched: 250,
                ..Container::default()
            }),
            ..Inventory::default()
        };
        cut(&mut inventory, Some(0));
        assert_eq!(inventory.bank.as_ref().unwrap().items.len(), 1);
        assert_eq!(inventory.bank.as_ref().unwrap().matched, 250);
    }
}
