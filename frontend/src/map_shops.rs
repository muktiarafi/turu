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
//! Turu: `strAction` and `intID` are paired per object within the same function (in either order).
//! Omniscope takes any in the file, but a timeline names its buttons again in each frame
//! (`__id36_` opens a shop in one and turns a page in another), so it lists quest and page buttons'
//! numbers as shops, and the server disconnects a client that asks for a shop there isn't.

use crate::map_items::{Receiver, constant, decode, name, receiver, string};
use std::collections::{BTreeSet, HashMap};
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
    crate::map_swf::visit_abcs(swf_data, |file| {
        for body in &file.method_bodies {
            scan_ops(&file.constant_pool, &decode(&body.code), &mut found);
        }
    })?;
    // 0 is a button without a shop, 1 the button that opens an NPC's shops page (Omniscope skips
    // them too).
    Ok(found.into_iter().filter(|&id| id > 1).collect())
}

enum ButtonWrite {
    Action { at: usize, opens_shop: bool },
    Id { at: usize, id: Option<i64> },
}

fn resolve_button(writes: &[ButtonWrite], found: &mut BTreeSet<i64>) {
    let mut actions: Vec<(usize, bool)> = Vec::new();
    let mut segments: Vec<Vec<(usize, Option<i64>)>> = vec![Vec::new()];
    for write in writes {
        match *write {
            ButtonWrite::Action { at, opens_shop } => {
                actions.push((at, opens_shop));
                segments.push(Vec::new());
            }
            ButtonWrite::Id { at, id } => {
                segments.last_mut().expect("non-empty").push((at, id));
            }
        }
    }
    let k = actions.len();
    if k == 0 {
        return;
    }
    if !segments[k].is_empty() {
        // Action-before-Id layout: each action owns the IDs that follow it; stray leading IDs are
        // left unpaired.
        for (i, &(_, opens_shop)) in actions.iter().enumerate() {
            if opens_shop {
                found.extend(segments[i + 1].iter().filter_map(|&(_, id)| id));
            }
        }
    } else if !segments[0].is_empty() {
        // Id-before-Action layout: each action owns the IDs that precede it.
        for (i, &(_, opens_shop)) in actions.iter().enumerate() {
            if opens_shop {
                found.extend(segments[i].iter().filter_map(|&(_, id)| id));
            }
        }
    } else {
        // Mixed-order reuse (`Action`, `Id`..., `Action`): pair each ID with the nearer surrounding
        // action, breaking exact ties toward non-shop to avoid false-positive disconnects.
        for i in 0..k - 1 {
            let (prev_at, prev_shop) = actions[i];
            let (next_at, next_shop) = actions[i + 1];
            for &(id_at, id) in &segments[i + 1] {
                let Some(id) = id else {
                    continue;
                };
                let prev_dist = id_at.saturating_sub(prev_at);
                let next_dist = next_at.saturating_sub(id_at);
                let opens_shop = match prev_dist.cmp(&next_dist) {
                    std::cmp::Ordering::Less => prev_shop,
                    std::cmp::Ordering::Greater => next_shop,
                    std::cmp::Ordering::Equal => prev_shop && next_shop,
                };
                if opens_shop {
                    found.insert(id);
                }
            }
        }
    }
}

fn scan_ops(pool: &ConstantPool, ops: &[Op], found: &mut BTreeSet<i64>) {
    let mut buttons: HashMap<Receiver, Vec<ButtonWrite>> = HashMap::new();
    for (value_at, pair) in ops.windows(2).enumerate() {
        let (value, op) = (&pair[0], &pair[1]);
        let op_at = value_at + 1;
        match op {
            Op::SetProperty { index } | Op::InitProperty { index } => {
                let property = name(pool, index.0);
                match property.as_str() {
                    "straction" => {
                        let Some(object) = receiver(pool, ops, value_at) else {
                            continue;
                        };
                        let action = match value {
                            Op::PushString { value } => string(pool, value.0),
                            _ => String::new(),
                        };
                        let opens_shop = action == "item shop" || action == "merge shop";
                        buttons
                            .entry(object)
                            .or_default()
                            .push(ButtonWrite::Action { at: op_at, opens_shop });
                    }
                    "intid" => {
                        let Some(object) = receiver(pool, ops, value_at) else {
                            continue;
                        };
                        let id = constant(pool, value);
                        buttons
                            .entry(object)
                            .or_default()
                            .push(ButtonWrite::Id { at: op_at, id });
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
    for writes in buttons.values() {
        resolve_button(writes, found);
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
    fn pairs_int_id_before_str_action_and_reused_buttons() {
        let rev_button = |button: u32, id: i16, action: u32| {
            let action = Op::PushString {
                value: Index::new(action + 1),
            };
            vec![lex(button), short(id), set(2), lex(button), action, set(1)]
        };
        // Single button with intID before strAction.
        assert_eq!(found(vec![vec![rev_button(3, 2455, ITEM_SHOP)]]), [2455]);
        // Reused button: first opens a shop, second opens quests — 86 must not leak as a shop.
        assert_eq!(
            found(vec![
                vec![rev_button(3, 47, ITEM_SHOP), rev_button(3, 86, SHOW_QUESTS),]
            ]),
            [47]
        );
        // strAction once, then branching intIDs.
        let item_shop = || Op::PushString {
            value: Index::new(ITEM_SHOP + 1),
        };
        let show_quests = || Op::PushString {
            value: Index::new(SHOW_QUESTS + 1),
        };
        assert_eq!(
            found(vec![vec![vec![
                lex(3),
                item_shop(),
                set(1),
                lex(3),
                short(101),
                set(2),
                lex(3),
                short(102),
                set(2),
            ]]]),
            [101, 102]
        );
        // Scenario 1: stray/reset intID before a shop button must not leak or drop the real shop.
        assert_eq!(
            found(vec![vec![vec![
                lex(3),
                short(86),
                set(2),
                lex(3),
                item_shop(),
                set(1),
                lex(3),
                short(47),
                set(2),
            ]]]),
            [47]
        );
        // Scenario 2: reversed non-shop with a second intID branch before a shop button.
        assert_eq!(
            found(vec![vec![vec![
                lex(3),
                short(86),
                set(2),
                lex(3),
                show_quests(),
                set(1),
                lex(3),
                short(87),
                set(2),
                lex(3),
                item_shop(),
                set(1),
                lex(3),
                short(47),
                set(2),
            ]]]),
            [47]
        );
        // Scenario 3: mixed-order reuse (`strAction=Shop; intID=47; intID=86; strAction=Quests`).
        assert_eq!(
            found(vec![vec![vec![
                lex(3),
                item_shop(),
                set(1),
                lex(3),
                short(47),
                set(2),
                lex(3),
                short(86),
                set(2),
                lex(3),
                show_quests(),
                set(1),
            ]]]),
            [47]
        );
        // Scenario 4: branching intIDs before strAction.
        assert_eq!(
            found(vec![vec![vec![
                lex(3),
                short(101),
                set(2),
                lex(3),
                short(102),
                set(2),
                lex(3),
                item_shop(),
                set(1),
            ]]]),
            [101, 102]
        );
    }

    #[test]
    fn distinguishes_nested_and_dynamic_receivers_and_matches_bare_frame_writes() {
        let get_prop = |i: u32| Op::GetProperty { index: Index::new(i) };
        let item_shop = || Op::PushString {
            value: Index::new(ITEM_SHOP + 1),
        };
        // npc1.btn.strAction = "Item Shop"; npc2.btn.intID = 86; (distinct base objects).
        let nested_distinct = vec![
            lex(3),
            get_prop(6),
            item_shop(),
            set(1),
            lex(4),
            get_prop(6),
            short(86),
            set(2),
        ];
        // npc1.btn.strAction = "Item Shop"; npc1.btn.intID = 299; (same chain).
        let nested_same = vec![
            lex(3),
            get_prop(6),
            item_shop(),
            set(1),
            lex(3),
            get_prop(6),
            short(299),
            set(2),
        ];
        // getChildAt(0).strAction = "Item Shop"; getChildAt(1).intID = 86; (call results must not alias).
        let call_distinct = vec![
            lex(3),
            Op::PushByte { value: 0 },
            Op::CallProperty {
                index: Index::new(6),
                num_args: 1,
            },
            item_shop(),
            set(1),
            lex(3),
            Op::PushByte { value: 1 },
            Op::CallProperty {
                index: Index::new(6),
                num_args: 1,
            },
            short(86),
            set(2),
        ];
        // Bare frame script: strAction = "Item Shop"; intID = 250;
        let bare_frame = vec![
            Op::FindProperty { index: Index::new(1) },
            item_shop(),
            set(1),
            Op::FindProperty { index: Index::new(2) },
            short(250),
            set(2),
        ];
        assert_eq!(
            found(vec![
                vec![nested_distinct],
                vec![nested_same],
                vec![call_distinct],
                vec![bare_frame],
            ]),
            [250, 299]
        );
    }

    #[test]
    fn covers_init_property_call_variants_int_shop_and_double_bounds() {
        let names = [
            "strAction",
            "intID",
            "btnA",
            "world",
            "intShop",
            "loadShop",
            "showShop",
            "openShop",
            "loadMergeShop",
            "Item Shop",
        ];
        let ops = vec![
            // InitProperty on strAction / intID
            lex(3),
            Op::PushString { value: Index::new(11) },
            Op::InitProperty { index: Index::new(1) },
            lex(3),
            short(111),
            Op::InitProperty { index: Index::new(2) },
            // intShop
            lex(3),
            short(222),
            set(5),
            // CallProperty / CallPropLex / CallPropVoid across the other LOADS names
            lex(4),
            short(333),
            Op::CallProperty {
                index: Index::new(6),
                num_args: 1,
            },
            lex(4),
            short(444),
            Op::CallPropLex {
                index: Index::new(7),
                num_args: 1,
            },
            lex(4),
            short(555),
            Op::CallPropVoid {
                index: Index::new(8),
                num_args: 1,
            },
            lex(4),
            short(666),
            Op::CallPropVoid {
                index: Index::new(9),
                num_args: 1,
            },
            Op::ReturnVoid,
        ];
        assert_eq!(
            scan(&swf_with(&names, vec![ops])).unwrap(),
            [111, 222, 333, 444, 555, 666]
        );

        // Out-of-range PushDouble (1e30) must not saturate to i64::MAX.
        let pool = ConstantPool {
            ints: vec![],
            uints: vec![],
            doubles: vec![1e30, 777.0],
            strings: vec![],
            namespaces: vec![],
            namespace_sets: vec![],
            multinames: vec![],
        };
        assert_eq!(constant(&pool, &Op::PushDouble { value: Index::new(1) }), None);
        assert_eq!(constant(&pool, &Op::PushDouble { value: Index::new(2) }), Some(777));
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
