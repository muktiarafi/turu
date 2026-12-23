//! Turu: finds the shops a map opens in its SWF for Grabber > Shops (`turu_bot::map_shops`).
//!
//! VibeSkua's Omniscope decompiles the map with FFDec and looks through the ActionScript text for
//! `sendLoadShopRequest(id)` and its like, and for buttons with `strAction = "Item Shop"` and an
//! `intID`. This reads the same out of the AS3 bytecode, function by function:
//!
//! * a constant passed to `sendLoadShopRequest` (or `loadShop`, `showShop`, `openShop`,
//!   `loadMergeShop`) is a shop, and so is one set as `intShop` or `shopID`;
//! * a constant set as a button's `intID` is a shop when that button's `strAction` is "Item Shop"
//!   (or "Merge Shop"): what the game's own button hands to `sendLoadShopRequest`. Hair and
//!   enhancement shops have IDs and requests of their own, so they are left out.
//!
//! Turu: the `strAction` is the one set on the same object nearest before the `intID`, in the same
//! function. Omniscope takes any in the file, but a timeline names its buttons again in each frame
//! (`__id36_` opens a shop in one and turns a page in another), so it lists quest and page buttons'
//! numbers as shops, and the server disconnects a client that asks for a shop there isn't.

use crate::map_items::{constant, decode, name, receiver, string};
use std::collections::BTreeSet;
use swf::avm2::types::{ConstantPool, Op};

/// The functions that ask for a shop by its ID.
const LOADS: [&str; 5] = [
    "sendloadshoprequest",
    "loadshop",
    "showshop",
    "openshop",
    "loadmergeshop",
];

/// The `turu_bot::map_shops::Scanner`: the IDs of the shops the map opens, in order.
pub fn scan(swf_data: &[u8]) -> Result<Vec<i64>, String> {
    let mut found = BTreeSet::new();
    for file in crate::map_swf::read_abcs(swf_data)? {
        for body in &file.method_bodies {
            scan_ops(&file.constant_pool, &decode(&body.code), &mut found);
        }
    }
    // 0 is a button without a shop, 1 the button that opens an NPC's shops page (Omniscope skips
    // them too).
    Ok(found.into_iter().filter(|&id| id > 1).collect())
}

fn scan_ops(pool: &ConstantPool, ops: &[Op], found: &mut BTreeSet<i64>) {
    // Each button's `strAction` as last set: the object, and whether it opens a shop.
    let mut actions: Vec<(String, bool)> = Vec::new();
    for (value_at, pair) in ops.windows(2).enumerate() {
        let (value, op) = (&pair[0], &pair[1]);
        match op {
            Op::SetProperty { index } | Op::InitProperty { index } => {
                let property = name(pool, index.0);
                match property.as_str() {
                    "straction" => {
                        let Some(object) = receiver(ops, value_at) else {
                            continue;
                        };
                        let action = match value {
                            Op::PushString { value } => string(pool, value.0),
                            _ => String::new(),
                        };
                        actions.retain(|(other, _)| *other != object);
                        actions.push((object, action == "item shop" || action == "merge shop"));
                    }
                    "intid" => {
                        let object = receiver(ops, value_at);
                        let opens_shop = actions
                            .iter()
                            .any(|(other, shop)| *shop && Some(other) == object.as_ref());
                        if opens_shop {
                            found.extend(constant(pool, value));
                        }
                    }
                    "intshop" | "shopid" => found.extend(constant(pool, value)),
                    _ => {}
                }
            }
            Op::CallProperty { index, num_args: 1 }
            | Op::CallPropVoid { index, num_args: 1 }
            | Op::CallPropLex { index, num_args: 1 }
                if LOADS.contains(&name(pool, index.0).as_str()) =>
            {
                found.extend(constant(pool, value));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_items::tests::{lex, set, short, swf_with};
    use swf::avm2::types::Index;

    // Strings, as multinames too: 1 strAction, 2 intID, 3 btnA, 4 btnB, 5 sendLoadShopRequest,
    // 6 world, 7 shopID, 8 sendLoadHairShopRequest, then the actions' texts.
    const NAMES: [&str; 12] = [
        "strAction",
        "intID",
        "btnA",
        "btnB",
        "sendLoadShopRequest",
        "world",
        "shopID",
        "sendLoadHairShopRequest",
        "Item Shop",
        "Merge Shop",
        "Hair Shop",
        "Show Quests",
    ];
    const ITEM_SHOP: u32 = 9;
    const MERGE_SHOP: u32 = 10;
    const HAIR_SHOP: u32 = 11;
    const SHOW_QUESTS: u32 = 12;

    /// `button.strAction = action; button.intID = id;` (`swf_with`'s string 1 is empty, so a
    /// name's string comes one after its multiname).
    fn button(button: u32, action: u32, id: i16) -> Vec<Op> {
        let action = Op::PushString {
            value: Index::new(action + 1),
        };
        vec![lex(button), action, set(1), lex(button), short(id), set(2)]
    }

    fn call(function: u32, argument: Op) -> Vec<Op> {
        let load = Op::CallPropVoid {
            index: Index::new(function),
            num_args: 1,
        };
        vec![lex(6), argument, load]
    }

    fn found(bodies: Vec<Vec<Vec<Op>>>) -> Vec<i64> {
        let bodies = bodies.into_iter().map(|parts| {
            let mut ops = parts.concat();
            ops.push(Op::ReturnVoid);
            ops
        });
        scan(&swf_with(&NAMES, bodies.collect())).unwrap()
    }

    #[test]
    fn finds_shop_buttons_and_leaves_other_buttons_out() {
        assert_eq!(
            found(vec![vec![
                button(3, MERGE_SHOP, 2455),
                button(4, SHOW_QUESTS, 131),
                button(3, ITEM_SHOP, 299),
                button(4, HAIR_SHOP, 18),
                // The button that opens an NPC's shops page, and one without a shop.
                button(4, ITEM_SHOP, 1),
                button(4, ITEM_SHOP, 0),
            ]]),
            [299, 2455]
        );
    }

    /// A timeline's buttons keep their names from frame to frame, each a function of its own or
    /// one after the other in the same: only what the button does there counts.
    #[test]
    fn a_button_reused_in_another_frame_isnt_a_shop_there() {
        let shop = || button(3, ITEM_SHOP, 47);
        let page = || button(3, SHOW_QUESTS, 86);
        assert_eq!(found(vec![vec![shop()], vec![page()]]), [47]);
        assert_eq!(found(vec![vec![shop(), page()]]), [47]);
        assert_eq!(found(vec![vec![page(), shop()]]), [47]);
    }

    #[test]
    fn finds_shops_the_map_asks_for_itself() {
        let shop_id = vec![lex(3), short(561), set(7)];
        assert_eq!(
            found(vec![vec![
                call(5, short(1653)),
                call(8, short(44)),
                // The game's own button: `sendLoadShopRequest(this.intID)`.
                call(5, lex(2)),
                shop_id,
                call(5, short(1653)),
            ]]),
            [561, 1653]
        );
    }

    #[test]
    fn rejects_what_isnt_a_swf() {
        assert!(scan(b"<html>404</html>").unwrap_err().starts_with("not a SWF"));
    }

    /// A real map, when one is given: `TURU_MAP_SWF=path cargo test ... real_map -- --nocapture`.
    #[test]
    fn real_map_shops() {
        let Some(path) = std::env::var_os("TURU_MAP_SWF") else {
            return;
        };
        println!("{:?}", scan(&std::fs::read(path).unwrap()).unwrap());
    }
}
