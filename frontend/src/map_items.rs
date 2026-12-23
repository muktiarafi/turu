//! Turu: finds a map's items in its SWF for Grabber > GetMap Item IDs (`turu_bot::map_items`).
//!
//! VibeSkua decompiles the map with FFDec and looks through the ActionScript text for
//! `getMapItem(id)` near `isQuestInProgress(quest)`, and for `mapItem = id` near
//! `questnum` / `intQuest = quest` (the timeline setting a map item button's properties).
//! This reads the same out of the AS3 bytecode, function by function:
//!
//! * a constant pushed right before `setproperty mapItem` (or `itemdrop`) is an item; its quest
//!   is the constant set as `intQuest` (or `questnum`) on the same object in that function;
//! * a constant pushed right before a one-argument `getMapItem` call is an item; its quest is
//!   the constant passed to the nearest `isQuestInProgress` call before it in that function (the
//!   check that guards it), else the nearest after it.
//!
//! Turu: an item with no quest gets 0 (VibeSkua leaves those out, or fails on them). An item found
//! twice keeps the first quest found for it.

use std::collections::{BTreeMap, HashMap};
use swf::avm2::read::Reader;
use swf::avm2::types::{AbcFile, ConstantPool, Multiname, Op};
use swf::extensions::ReadSwfExt;

/// The `turu_bot::map_items::Scanner`: each map item's ID and quest (0 when none), by ID.
pub fn scan(swf_data: &[u8]) -> Result<Vec<(i64, i64)>, String> {
    let mut found = BTreeMap::new();
    crate::map_swf::visit_abcs(swf_data, |file| scan_abc(&file, &mut found))?;
    Ok(found.into_iter().collect())
}

/// Adds an item, keeping the first quest found for it (a later sighting can fill a missing one).
fn add(found: &mut BTreeMap<i64, i64>, id: i64, quest: i64) {
    if id <= 0 {
        return;
    }
    found
        .entry(id)
        .and_modify(|existing| {
            if *existing == 0 {
                *existing = quest;
            }
        })
        .or_insert(quest);
}

fn scan_abc(file: &AbcFile, found: &mut BTreeMap<i64, i64>) {
    let pool = &file.constant_pool;
    for body in &file.method_bodies {
        let ops = decode(&body.code);
        scan_ops(pool, &ops, found);
    }
}

/// The function's instructions, up to the first one that doesn't decode.
pub(crate) fn decode(code: &[u8]) -> Vec<Op> {
    let mut reader = Reader::new(code);
    let mut ops = Vec::new();
    while !reader.as_slice().is_empty() {
        match reader.read_op() {
            Ok(op) => ops.push(op),
            Err(_) => break,
        }
    }
    ops
}

/// A multiname's local name, in lower case ("" for runtime names).
pub(crate) fn name(pool: &ConstantPool, index: u32) -> String {
    let name = match pool.multinames.get((index as usize).wrapping_sub(1)) {
        Some(
            Multiname::QName { name, .. }
            | Multiname::QNameA { name, .. }
            | Multiname::RTQName { name }
            | Multiname::RTQNameA { name }
            | Multiname::Multiname { name, .. }
            | Multiname::MultinameA { name, .. },
        ) => name.0,
        _ => return String::new(),
    };
    string(pool, name)
}

/// A string of the pool, in lower case ("" when there is none).
pub(crate) fn string(pool: &ConstantPool, index: u32) -> String {
    pool.strings
        .get((index as usize).wrapping_sub(1))
        .map(|s| String::from_utf8_lossy(s).to_lowercase())
        .unwrap_or_default()
}

/// The integer an instruction pushes, when it pushes a constant one.
pub(crate) fn constant(pool: &ConstantPool, op: &Op) -> Option<i64> {
    let value = match op {
        Op::PushByte { value } => *value as i8 as i64,
        Op::PushShort { value } => *value as i64,
        Op::PushInt { value } => *pool.ints.get((value.0 as usize).wrapping_sub(1))? as i64,
        Op::PushUint { value } => *pool.uints.get((value.0 as usize).wrapping_sub(1))? as i64,
        Op::PushDouble { value } => {
            let v = *pool.doubles.get((value.0 as usize).wrapping_sub(1))?;
            if !v.is_finite() || v.fract() != 0.0 || !(i32::MIN as f64..=i32::MAX as f64).contains(&v) {
                return None;
            }
            v as i64
        }
        _ => return None,
    };
    Some(value)
}

/// Identifies the object a property is set on, without aliasing distinct property chains,
/// array elements, or call results.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Receiver {
    /// Bare assignment in a button/frame script (`findproperty` / `findpropstrict`).
    Scope,
    /// Unambiguous base object plus zero or more static `getproperty` hops.
    Path(Vec<ReceiverStep>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ReceiverStep {
    Local(u32),
    Lex(u32),
    GlobalSlot(u32),
    ScopeObject(u8),
    OuterScope(u32),
    GlobalScope,
    Prop(u32),
}

fn is_static_multiname(pool: &ConstantPool, index: u32) -> bool {
    matches!(
        pool.multinames.get((index as usize).wrapping_sub(1)),
        Some(
            Multiname::QName { .. }
                | Multiname::QNameA { .. }
                | Multiname::Multiname { .. }
                | Multiname::MultinameA { .. }
        )
    )
}

/// What a property is set on: walks back from the instruction before `value_at` through any
/// static `GetProperty` chain to an unambiguous base receiver, or returns `Receiver::Scope` for
/// bare `FindProperty` / `FindPropStrict` writes.
pub(crate) fn receiver(pool: &ConstantPool, ops: &[Op], value_at: usize) -> Option<Receiver> {
    let mut i = value_at.checked_sub(1)?;
    if matches!(ops[i], Op::FindProperty { .. } | Op::FindPropStrict { .. }) {
        return Some(Receiver::Scope);
    }
    let mut steps = Vec::new();
    const MAX_CHAIN: usize = 8;
    for _ in 0..=MAX_CHAIN {
        match ops[i] {
            Op::GetLocal { index } => {
                steps.push(ReceiverStep::Local(index));
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetLex { index } => {
                steps.push(ReceiverStep::Lex(index.0));
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetGlobalSlot { index } => {
                steps.push(ReceiverStep::GlobalSlot(index));
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetScopeObject { index } => {
                steps.push(ReceiverStep::ScopeObject(index));
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetOuterScope { index } => {
                steps.push(ReceiverStep::OuterScope(index));
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetGlobalScope => {
                steps.push(ReceiverStep::GlobalScope);
                steps.reverse();
                return Some(Receiver::Path(steps));
            }
            Op::GetProperty { index } if is_static_multiname(pool, index.0) => {
                steps.push(ReceiverStep::Prop(index.0));
                i = i.checked_sub(1)?;
            }
            _ => return None,
        }
    }
    None
}

fn scan_ops(pool: &ConstantPool, ops: &[Op], found: &mut BTreeMap<i64, i64>) {
    let mut item_sets: Vec<(usize, i64, Option<Receiver>)> = Vec::new();
    let mut quest_sets: HashMap<Receiver, Vec<(usize, i64)>> = HashMap::new();
    let mut item_calls: Vec<(usize, i64)> = Vec::new();
    let mut quest_checks: Vec<(usize, i64)> = Vec::new();

    for (at, op) in ops.iter().enumerate() {
        let Some(previous) = at.checked_sub(1) else {
            continue;
        };
        match op {
            Op::SetProperty { index } | Op::InitProperty { index } => {
                if let Some(value) = constant(pool, &ops[previous]) {
                    let prop = name(pool, index.0);
                    match prop.as_str() {
                        "mapitem" | "itemdrop" => {
                            let object = receiver(pool, ops, previous);
                            item_sets.push((at, value, object));
                        }
                        "intquest" | "questnum" => {
                            if let Some(object) = receiver(pool, ops, previous) {
                                quest_sets.entry(object).or_default().push((at, value));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Op::CallProperty { index, num_args: 1 }
            | Op::CallPropVoid { index, num_args: 1 }
            | Op::CallPropLex { index, num_args: 1 } => {
                if let Some(arg) = constant(pool, &ops[previous]) {
                    let func = name(pool, index.0);
                    match func.as_str() {
                        "getmapitem" => item_calls.push((at, arg)),
                        "isquestinprogress" => quest_checks.push((at, arg)),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    for (at, value, object) in item_sets {
        let quest = object.and_then(|obj| quest_sets.get(&obj)).and_then(|candidates| {
            let idx = candidates.partition_point(|&(q_at, _)| q_at < at);
            let before = idx.checked_sub(1).map(|i| candidates[i]);
            let after = candidates.get(idx).copied();
            [before, after]
                .into_iter()
                .flatten()
                .min_by_key(|&(other, _)| (other.abs_diff(at), other > at))
                .map(|(_, q)| q)
        });
        add(found, value, quest.unwrap_or(0));
    }

    for (at, arg) in item_calls {
        // The check guards the call (`if (isQuestInProgress(q)) getMapItem(i)`): the nearest one
        // before it, else the nearest after it.
        let idx = quest_checks.partition_point(|&(q_at, _)| q_at < at);
        let quest = idx
            .checked_sub(1)
            .map(|i| quest_checks[i].1)
            .or_else(|| quest_checks.get(idx).map(|&(_, q)| q));
        add(found, arg, quest.unwrap_or(0));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use swf::avm2::types::{
        AbcFile, ConstantPool, Index, Method, MethodBody, MethodFlags, Multiname, Namespace, Script,
    };
    use swf::avm2::write::Writer;

    /// Builds a SWF whose ABC has one function per `bodies` entry, written with `names` as its
    /// multinames (index 1 = `names[0]`).
    pub(crate) fn swf_with(names: &[&str], bodies: Vec<Vec<Op>>) -> Vec<u8> {
        let mut strings: Vec<Vec<u8>> = vec![b"".to_vec()];
        strings.extend(names.iter().map(|n| n.as_bytes().to_vec()));
        let pool = ConstantPool {
            ints: vec![70000],
            uints: vec![],
            doubles: vec![123.0],
            strings,
            namespaces: vec![Namespace::Package(Index::new(1))],
            namespace_sets: vec![],
            multinames: (0..names.len())
                .map(|i| Multiname::QName {
                    namespace: Index::new(1),
                    name: Index::new(i as u32 + 2),
                })
                .collect(),
        };
        let methods = (0..bodies.len())
            .map(|_| Method {
                name: Index::new(0),
                params: vec![],
                return_type: Index::new(0),
                flags: MethodFlags::empty(),
                body: None,
            })
            .collect();
        let method_bodies = bodies
            .into_iter()
            .enumerate()
            .map(|(i, ops)| {
                let mut code = Vec::new();
                let mut writer = Writer::new(&mut code);
                for op in &ops {
                    writer.write_op(op).unwrap();
                }
                MethodBody {
                    method: Index::new(i as u32),
                    max_stack: 4,
                    num_locals: 1,
                    init_scope_depth: 0,
                    max_scope_depth: 1,
                    code,
                    exceptions: vec![],
                    traits: vec![],
                }
            })
            .collect();
        let abc = AbcFile {
            major_version: 46,
            minor_version: 16,
            constant_pool: pool,
            methods,
            metadata: vec![],
            instances: vec![],
            classes: vec![],
            scripts: vec![Script {
                init_method: Index::new(0),
                traits: vec![],
            }],
            method_bodies,
        };
        let mut abc_bytes = Vec::new();
        Writer::new(&mut abc_bytes).write(abc).unwrap();
        let header = swf::Header::default_with_swf_version(10);
        let mut out = Vec::new();
        swf::write_swf(&header, &[swf::Tag::DoAbc(&abc_bytes)], &mut out).unwrap();
        out
    }

    pub(crate) fn lex(i: u32) -> Op {
        Op::GetLex { index: Index::new(i) }
    }
    pub(crate) fn set(i: u32) -> Op {
        Op::SetProperty { index: Index::new(i) }
    }
    pub(crate) fn short(v: i16) -> Op {
        Op::PushShort { value: v }
    }

    // Multinames: 1 mapItem, 2 intQuest, 3 btnA, 4 btnB, 5 getMapItem, 6 isQuestInProgress,
    // 7 world, 8 itemdrop, 9 questnum, 10 intQuestVal.
    const NAMES: [&str; 10] = [
        "mapItem",
        "intQuest",
        "btnA",
        "btnB",
        "getMapItem",
        "isQuestInProgress",
        "world",
        "itemdrop",
        "questnum",
        "intQuestVal",
    ];

    #[test]
    fn finds_items_set_on_buttons_with_their_quests() {
        // btnA.mapItem = 2209; btnB.mapItem = 2504; btnB.intQuest = 3370; btnA.intQuest = 3190;
        // btnA.intQuestVal = 5 (not a quest); then a button with no quest: btnB.itemdrop = 42.
        let swf = swf_with(
            &NAMES,
            vec![
                vec![
                    lex(3),
                    short(2209),
                    set(1),
                    lex(4),
                    short(2504),
                    set(1),
                    lex(4),
                    short(3370),
                    set(2),
                    lex(3),
                    short(3190),
                    set(2),
                    lex(3),
                    Op::PushByte { value: 5 },
                    set(10),
                    Op::ReturnVoid,
                ],
                vec![lex(4), Op::PushByte { value: 42 }, set(8), Op::ReturnVoid],
            ],
        );
        assert_eq!(scan(&swf).unwrap(), [(42, 0), (2209, 3190), (2504, 3370)]);
    }

    #[test]
    fn finds_get_map_item_calls_and_the_nearest_quest_check() {
        // if (world.isQuestInProgress(70000)) world.getMapItem(48);
        // world.getMapItem(123.0) with world.questnum unrelated; a getMapItem of a variable.
        let get_world = || lex(7);
        let check = || Op::CallProperty {
            index: Index::new(6),
            num_args: 1,
        };
        let get_item = || Op::CallPropVoid {
            index: Index::new(5),
            num_args: 1,
        };
        let swf = swf_with(
            &NAMES,
            vec![
                vec![
                    get_world(),
                    Op::PushInt { value: Index::new(1) },
                    Op::CallProperty {
                        index: Index::new(6),
                        num_args: 1,
                    },
                    Op::IfFalse { offset: 0 },
                    get_world(),
                    Op::PushByte { value: 48 },
                    Op::CallPropVoid {
                        index: Index::new(5),
                        num_args: 1,
                    },
                    Op::ReturnVoid,
                ],
                // if (isQuestInProgress(260)) getMapItem(44); if (isQuestInProgress(267))
                // getMapItem(49): each call takes the check before it, not the nearer one after.
                vec![
                    get_world(),
                    short(260),
                    check(),
                    Op::IfFalse { offset: 0 },
                    get_world(),
                    Op::PushByte { value: 44 },
                    get_item(),
                    get_world(),
                    short(267),
                    check(),
                    Op::IfFalse { offset: 0 },
                    get_world(),
                    Op::PushByte { value: 49 },
                    get_item(),
                    Op::ReturnVoid,
                ],
                vec![
                    get_world(),
                    Op::PushDouble { value: Index::new(1) },
                    Op::CallPropVoid {
                        index: Index::new(5),
                        num_args: 1,
                    },
                    get_world(),
                    Op::GetLocal { index: 1 },
                    Op::CallPropVoid {
                        index: Index::new(5),
                        num_args: 1,
                    },
                    Op::ReturnVoid,
                ],
            ],
        );
        assert_eq!(scan(&swf).unwrap(), [(44, 260), (48, 70000), (49, 267), (123, 0)]);
    }

    #[test]
    fn keeps_the_first_quest_and_fills_a_missing_one() {
        let mut found = BTreeMap::new();
        add(&mut found, 7, 0);
        add(&mut found, 7, 11);
        add(&mut found, 7, 12);
        add(&mut found, 0, 5);
        assert_eq!(found.into_iter().collect::<Vec<_>>(), [(7, 11)]);
    }

    #[test]
    fn rejects_what_isnt_a_swf() {
        assert!(scan(b"<html>404</html>").unwrap_err().starts_with("not a SWF"));
    }

    /// A real map, when one is given: `TURU_MAP_SWF=path cargo test ... real_map -- --nocapture`.
    #[test]
    fn real_map() {
        let Some(path) = std::env::var_os("TURU_MAP_SWF") else {
            return;
        };
        let data = std::fs::read(path).unwrap();
        let items = scan(&data).unwrap();
        println!("{items:?}");
        assert!(!items.is_empty());
    }
}
