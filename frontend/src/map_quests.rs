//! Turu: finds the quests a map or pet SWF opens for Grabber > Quests (`turu_bot::map_quests`).
//!
//! Reads a SWF's AS3 bytecode (`DoAbc`/`DoAbc2`) for the quest IDs it opens:
//!
//! * constant CSV strings or quest IDs passed to `showQuests` (arg 0), `showQuestList` (args 1-2),
//!   `loadQuests`, or `getQuests` (e.g. `world.showQuests("6183,6184", "q")` in pets, or
//!   `world.showQuestList("q", "2862", "2861")` in maps and pets);
//! * constant CSV strings or positive integer IDs set as `strQuests`, `strTurnins`, `strQuestIDs`,
//!   or `strTurninIDs` on NPC dialog buttons;
//! * constant CSV strings set as a button's `strString` when that same button's `strAction` is
//!   `"Show Quests"` in the same function (ignoring the Flash component's default `"6,7,13"` left
//!   on `"Play"` / `"Close Apop"` / `"Nothing"` buttons).
//!
//! Turu: AQW map templates compile unused `*_apop` library classes (such as `frameadvance_apop`
//! and `maya_apop`, or retired seasonal NPCs) into the SWF alongside the map's real NPCs. We run
//! coupled reachability across placed sprites and `*_apop` classes from root scripts, non-apop
//! classes/sprites, the root document class (`SymbolClass` ID 0), and root-timeline `PlaceObject`
//! tags (traversing `DefineSprite` children only for reachable sprites), propagating across
//! `super_name`, `PushString`, and class references, and tagging `Op::NewFunction` closures with
//! their enclosing `*_apop` class so dead template quests don't leak into unrelated maps.

use crate::map_items::{Receiver, constant, decode, name, receiver, string};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use swf::Tag;
use swf::avm2::types::{AbcFile, ConstantPool, Multiname, Op, TraitKind};

/// Functions that open a quest list from CSV strings or quest IDs.
const LOADS: [&str; 4] = ["showquests", "showquestlist", "loadquests", "getquests"];

/// Button properties whose value is a quest ID or comma-separated list of quest IDs.
const QUEST_PROPS: [&str; 4] = ["strquests", "strturnins", "strquestids", "strturninids"];

/// Upper bound on quest IDs accepted from SWF constants (guards against colors/timestamps).
const MAX_QUEST_ID: i64 = 1_000_000;

/// Maximum variadic arguments scanned on `loadQuests` / `getQuests` (AQW caps packets at 30).
const MAX_VARIADIC_ARGS: u32 = 30;

/// The `turu_bot::map_quests::Scanner`: the IDs of the quests the SWF opens, sorted and unique.
pub fn scan(swf_data: &[u8]) -> Result<Vec<i64>, String> {
    crate::map_swf::check_swf_size(swf_data)?;
    let buf = swf::decompress_swf(swf_data).map_err(|e| format!("not a SWF: {e}"))?;
    let tags = crate::map_swf::read_tags(&buf)?;

    let mut symbol_classes: HashMap<u16, String> = HashMap::new();
    let mut apop_symbol_ids: HashMap<String, Vec<u16>> = HashMap::new();
    let mut root_placed_ids: HashSet<u16> = HashSet::new();
    let mut sprite_children: HashMap<u16, Vec<u16>> = HashMap::new();
    let mut abcs: Vec<AbcFile> = Vec::new();

    for tag in tags {
        match tag {
            Tag::SymbolClass(links) => {
                for link in links {
                    let full = link.class_name.to_string_lossy(swf::UTF_8).to_ascii_lowercase();
                    let local = local_class_name(&full).to_owned();
                    // ID 0 is the SWF's root document class; non-apop exported sprites may be
                    // instantiated dynamically from live AS3, so both seed reachable sprites.
                    if link.id == 0 || !is_apop_class(&local) {
                        root_placed_ids.insert(link.id);
                    }
                    if is_apop_class(&local) {
                        apop_symbol_ids.entry(local.clone()).or_default().push(link.id);
                    }
                    symbol_classes.insert(link.id, local);
                }
            }
            Tag::PlaceObject(place) => {
                if let swf::PlaceObjectAction::Place(id) | swf::PlaceObjectAction::Replace(id) = place.action {
                    root_placed_ids.insert(id);
                }
            }
            Tag::DefineSprite(sprite) => {
                for inner in sprite.tags {
                    if let Tag::PlaceObject(place) = inner
                        && let swf::PlaceObjectAction::Place(id) | swf::PlaceObjectAction::Replace(id) = place.action
                    {
                        sprite_children.entry(sprite.id).or_default().push(id);
                    }
                }
            }
            Tag::DoAbc(data) => {
                if let Ok(abc) = swf::avm2::read::Reader::new(data).read() {
                    abcs.push(abc);
                }
            }
            Tag::DoAbc2(do_abc) => {
                if let Ok(abc) = swf::avm2::read::Reader::new(do_abc.data).read() {
                    abcs.push(abc);
                }
            }
            _ => {}
        }
    }

    // Roots from non-apop AS3 references and non-apop subclasses (sprite roots are propagated
    // together with `apop_edges` in the coupled BFS below).
    let mut root_apops: HashSet<String> = HashSet::new();
    // Outgoing edges between `*_apop` classes (only followed from reachable apops).
    let mut apop_edges: HashMap<String, HashSet<String>> = HashMap::new();

    struct DecodedAbc {
        abc: AbcFile,
        method_owner: HashMap<u32, String>,
        bodies: Vec<(u32, Vec<Op>)>,
    }

    let mut decoded = Vec::with_capacity(abcs.len());
    for abc in abcs {
        let mut method_owner: HashMap<u32, String> = HashMap::new();
        let mut class_to_apop: HashMap<u32, String> = HashMap::new();

        for (idx, inst) in abc.instances.iter().enumerate() {
            let cls = name(&abc.constant_pool, inst.name.0);
            let super_cls = name(&abc.constant_pool, inst.super_name.0);
            if !is_apop_class(&cls) {
                // A live non-apop subclass extending an `*_apop` base keeps that base alive.
                if is_apop_class(&super_cls) {
                    root_apops.insert(super_cls);
                }
                continue;
            }
            if is_apop_class(&super_cls) && super_cls != cls {
                apop_edges.entry(cls.clone()).or_default().insert(super_cls);
            }
            class_to_apop.insert(idx as u32, cls.clone());
            method_owner.insert(inst.init_method.0, cls.clone());
            for tr in &inst.traits {
                record_trait_methods(&tr.kind, &cls, &mut method_owner);
            }
            if let Some(class) = abc.classes.get(idx) {
                method_owner.insert(class.init_method.0, cls.clone());
                for tr in &class.traits {
                    record_trait_methods(&tr.kind, &cls, &mut method_owner);
                }
            }
        }

        // Standard ASC/Flash compiles one Script per class whose init executes `GetLex(super)`
        // and `NewClass`. Tag scripts that only define `*_apop` classes with that class so a dead
        // subclass's script init does not act as a root keeping a dead base class alive.
        for script in &abc.scripts {
            let mut only_apop: Option<&str> = None;
            let mut non_apop = false;
            for tr in &script.traits {
                if let TraitKind::Class { class, .. } = tr.kind
                    && let Some(cls) = class_to_apop.get(&class.0)
                {
                    match only_apop {
                        None => only_apop = Some(cls.as_str()),
                        Some(prev) if prev == cls.as_str() => {}
                        Some(_) => non_apop = true,
                    }
                } else {
                    non_apop = true;
                }
            }
            if !non_apop && let Some(cls) = only_apop {
                method_owner.insert(script.init_method.0, cls.to_owned());
            }
        }

        // Pre-decode all method bodies so we can propagate `*_apop` ownership to nested closures
        // (`Op::NewFunction`) and build the apop reachability graph.
        let mut bodies = Vec::with_capacity(abc.method_bodies.len());
        let mut child_closures: HashMap<u32, Vec<u32>> = HashMap::new();
        for body in &abc.method_bodies {
            let ops = decode(&body.code);
            for op in &ops {
                if let Op::NewFunction { index } = op {
                    child_closures.entry(body.method.0).or_default().push(index.0);
                }
            }
            bodies.push((body.method.0, ops));
        }

        // Propagate `*_apop` ownership transitively to `Op::NewFunction` closures.
        let mut owner_queue: VecDeque<(u32, String)> = method_owner.iter().map(|(&m, c)| (m, c.clone())).collect();
        while let Some((method, cls)) = owner_queue.pop_front() {
            if let Some(children) = child_closures.get(&method) {
                for &child in children {
                    if let std::collections::hash_map::Entry::Vacant(slot) = method_owner.entry(child) {
                        slot.insert(cls.clone());
                        owner_queue.push_back((child, cls.clone()));
                    }
                }
            }
        }

        for (method, ops) in &bodies {
            let owner = method_owner.get(method).map(String::as_str);
            collect_apop_refs(&abc.constant_pool, ops, owner, &mut root_apops, &mut apop_edges);
        }

        decoded.push(DecodedAbc {
            abc,
            method_owner,
            bodies,
        });
    }

    // Coupled BFS reachability across placed sprites and `*_apop` classes: unplaced library
    // `DefineSprite` tags (or dead `*_apop` sprites) cannot promote their nested children to roots.
    let mut reachable_sprites: HashSet<u16> = HashSet::new();
    let mut sprite_queue: VecDeque<u16> = VecDeque::new();
    let mut reachable_apops: HashSet<String> = HashSet::new();
    let mut apop_queue: VecDeque<String> = VecDeque::new();
    for id in root_placed_ids {
        if reachable_sprites.insert(id) {
            sprite_queue.push_back(id);
        }
    }
    for root in root_apops {
        if reachable_apops.insert(root.clone()) {
            apop_queue.push_back(root);
        }
    }
    while !sprite_queue.is_empty() || !apop_queue.is_empty() {
        while let Some(sprite_id) = sprite_queue.pop_front() {
            if let Some(cls) = symbol_classes.get(&sprite_id)
                && is_apop_class(cls)
                && reachable_apops.insert(cls.clone())
            {
                apop_queue.push_back(cls.clone());
            }
            if let Some(children) = sprite_children.get(&sprite_id) {
                for &child in children {
                    if reachable_sprites.insert(child) {
                        sprite_queue.push_back(child);
                    }
                }
            }
        }
        while let Some(cls) = apop_queue.pop_front() {
            if let Some(neighbors) = apop_edges.get(&cls) {
                for next in neighbors {
                    if reachable_apops.insert(next.clone()) {
                        apop_queue.push_back(next.clone());
                    }
                }
            }
            if let Some(ids) = apop_symbol_ids.get(&cls) {
                for &id in ids {
                    if reachable_sprites.insert(id) {
                        sprite_queue.push_back(id);
                    }
                }
            }
        }
    }

    let mut found = BTreeSet::new();
    for file in &decoded {
        let pool = &file.abc.constant_pool;
        for (method, ops) in &file.bodies {
            if let Some(owner) = file.method_owner.get(method)
                && !reachable_apops.contains(owner)
            {
                continue;
            }
            scan_ops(pool, ops, &mut found);
        }
    }

    Ok(found.into_iter().collect())
}

/// Extracts the unqualified class name from a possibly package-qualified name
/// (`"town_fla.boss_apop"` or `"town_fla::boss_apop"` -> `"boss_apop"`).
fn local_class_name(name: &str) -> &str {
    name.rsplit(['.', ':']).next().unwrap_or(name)
}

fn is_apop_class(class_name: &str) -> bool {
    class_name.ends_with("_apop")
}

fn record_trait_methods(kind: &TraitKind, cls: &str, method_owner: &mut HashMap<u32, String>) {
    match kind {
        TraitKind::Method { method, .. }
        | TraitKind::Getter { method, .. }
        | TraitKind::Setter { method, .. }
        | TraitKind::Function { function: method, .. } => {
            method_owner.insert(method.0, cls.to_owned());
        }
        _ => {}
    }
}

fn collect_apop_refs(
    pool: &ConstantPool,
    ops: &[Op],
    owner: Option<&str>,
    roots: &mut HashSet<String>,
    edges: &mut HashMap<String, HashSet<String>>,
) {
    let mut record = |target: &str| {
        let local = local_class_name(target);
        if !is_apop_class(local) {
            return;
        }
        match owner {
            None => {
                roots.insert(local.to_owned());
            }
            Some(from) if from != local => {
                edges.entry(from.to_owned()).or_default().insert(local.to_owned());
            }
            Some(_) => {}
        }
    };
    for op in ops {
        match op {
            Op::PushString { value } => {
                let s = string(pool, value.0);
                record(&s);
            }
            Op::GetLex { index }
            | Op::FindPropStrict { index }
            | Op::FindProperty { index }
            | Op::ConstructProp { index, .. }
            | Op::GetProperty { index } => {
                let referenced = name(pool, index.0);
                record(&referenced);
            }
            _ => {}
        }
    }
}

/// Parses a comma-separated list of positive quest IDs (`"6183,6184"` -> `[6183, 6184]`).
/// Returns empty when any non-empty token is not pure ASCII digits without leading zeros
/// (rejecting `"q"`, `"custom code"`, `"+005"`, or base-36 quest progress strings like `"005"`).
fn parse_quest_csv(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for part in text.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('0') || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return Vec::new();
        }
        match trimmed.parse::<i64>() {
            Ok(id) if (1..=MAX_QUEST_ID).contains(&id) => out.push(id),
            _ => return Vec::new(),
        }
    }
    out
}

fn extract_quest_value(pool: &ConstantPool, op: &Op) -> Vec<i64> {
    match op {
        Op::PushString { value } => parse_quest_csv(&string(pool, value.0)),
        other => match constant(pool, other) {
            Some(id) if (1..=MAX_QUEST_ID).contains(&id) => vec![id],
            _ => Vec::new(),
        },
    }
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

fn is_noop(op: &Op) -> bool {
    matches!(
        op,
        Op::Debug { .. }
            | Op::DebugFile { .. }
            | Op::DebugLine { .. }
            | Op::Nop
            | Op::Label
            | Op::Bkpt
            | Op::BkptLine { .. }
            | Op::Timestamp
    )
}

fn is_zero_in_one_out(op: &Op) -> bool {
    matches!(
        op,
        Op::PushString { .. }
            | Op::PushByte { .. }
            | Op::PushShort { .. }
            | Op::PushInt { .. }
            | Op::PushUint { .. }
            | Op::PushDouble { .. }
            | Op::PushTrue
            | Op::PushFalse
            | Op::PushNull
            | Op::PushUndefined
            | Op::PushNaN
            | Op::GetLocal { .. }
            | Op::GetLex { .. }
            | Op::GetGlobalSlot { .. }
            | Op::GetScopeObject { .. }
            | Op::GetOuterScope { .. }
            | Op::GetGlobalScope
    )
}

fn is_unary_coercion(op: &Op) -> bool {
    matches!(
        op,
        Op::Coerce { .. }
            | Op::CoerceA
            | Op::CoerceB
            | Op::CoerceD
            | Op::CoerceI
            | Op::CoerceO
            | Op::CoerceS
            | Op::CoerceU
            | Op::ConvertB
            | Op::ConvertD
            | Op::ConvertI
            | Op::ConvertO
            | Op::ConvertS
            | Op::ConvertU
    )
}

fn is_one_in_one_out(pool: &ConstantPool, op: &Op) -> bool {
    is_unary_coercion(op)
        || matches!(op, Op::GetSlot { .. })
        || matches!(op, Op::GetProperty { index } if is_static_multiname(pool, index.0))
}

/// Walks backwards from the instruction before a call to recover each argument slot `0..num_args`
/// in positional order (`args[0]` is the first argument, `args[num_args - 1]` the last). Skips
/// debug/no-op instructions and unwraps unary coercions (`CoerceS`, `ConvertS`, `CoerceA`, ...),
/// stopping on instructions with unknown stack effect and leaving earlier unrecovered slots `None`.
fn call_arg_ops<'a>(pool: &ConstantPool, ops: &'a [Op], call_at: usize, num_args: u32) -> Vec<Option<&'a Op>> {
    let total = num_args as usize;
    let mut args = vec![None; total];
    let mut pos = call_at;
    for slot in (0..total).rev() {
        // Step past debug/no-op instructions and unwrap any outer unary coercions so
        // `String("6183,6184")` or `CoerceS("2862")` resolves to the inner constant.
        let top = loop {
            if pos == 0 {
                return args;
            }
            pos -= 1;
            let op = &ops[pos];
            if is_noop(op) || is_unary_coercion(op) {
                continue;
            }
            break op;
        };
        // If we stopped on a simple value-producing op, record it for this argument slot.
        if is_zero_in_one_out(top) {
            args[slot] = Some(top);
            continue;
        }
        // Otherwise consume its 1-in/1-out chain (e.g. `GetLocal(0) | GetProperty(strTurnins)`)
        // so the previous argument slot can still be recovered accurately while leaving this
        // non-constant slot `None`.
        let mut need: usize = if is_one_in_one_out(pool, top) { 1 } else { return args };
        while need > 0 {
            if pos == 0 {
                return args;
            }
            pos -= 1;
            let op = &ops[pos];
            if is_noop(op) {
                continue;
            }
            need -= 1;
            if is_zero_in_one_out(op) {
                // Operand consumed.
            } else if is_one_in_one_out(pool, op) {
                need += 1;
            } else {
                return args;
            }
        }
    }
    args
}

enum ButtonWrite {
    Action { at: usize, opens_quests: bool },
    Quests { at: usize, ids: Vec<i64> },
}

/// Pairs `strAction` writes with `strString` writes on the same button receiver within one
/// function (mirroring `map_shops::resolve_button`, while handling non-quest `strString` labels
/// like `"Next"` or `""` symmetrically).
fn resolve_button(writes: &[ButtonWrite], found: &mut BTreeSet<i64>) {
    let mut actions: Vec<(usize, bool)> = Vec::new();
    let mut segments: Vec<Vec<(usize, &[i64])>> = vec![Vec::new()];
    for write in writes {
        match write {
            ButtonWrite::Action { at, opens_quests } => {
                actions.push((*at, *opens_quests));
                segments.push(Vec::new());
            }
            ButtonWrite::Quests { at, ids } => {
                segments
                    .last_mut()
                    .expect("segments is non-empty")
                    .push((*at, ids.as_slice()));
            }
        }
    }
    let k = actions.len();
    if k == 0 {
        return;
    }
    let has_quests = |seg: &[(usize, &[i64])]| seg.iter().any(|(_, ids)| !ids.is_empty());
    let trailing_has_quests = has_quests(&segments[k]);
    let leading_has_quests = has_quests(&segments[0]);
    let trailing_any = !segments[k].is_empty();
    let leading_any = !segments[0].is_empty();

    if trailing_has_quests || (trailing_any && !leading_has_quests && !leading_any) {
        // Action-before-String: each action owns the strings that follow it.
        for (i, &(_, opens_quests)) in actions.iter().enumerate() {
            if opens_quests {
                for &(_, ids) in &segments[i + 1] {
                    found.extend(ids.iter().copied());
                }
            }
        }
    } else if leading_has_quests {
        // String-before-Action: each action owns the strings that precede it (even when a
        // trailing non-quest reset like `btn.strString = ""` follows).
        for (i, &(_, opens_quests)) in actions.iter().enumerate() {
            if opens_quests {
                for &(_, ids) in &segments[i] {
                    found.extend(ids.iter().copied());
                }
            }
        }
    } else if leading_any && !trailing_any {
        // Leading non-quest `strString` with no trailing `strString`: could be clean
        // String-before-Action (`"Next", Play, "798,799", Show Quests`) or a leading reset
        // before Action-before-String (`"", Show Quests, "798,799", Play`). Pick whichever
        // layout matches more `Show Quests` actions, preferring Action-before-String on ties
        // (Flash's alphabetical component property order).
        let after_matched = actions
            .iter()
            .enumerate()
            .filter(|&(i, &(_, q))| q && has_quests(&segments[i + 1]))
            .count();
        let before_matched = actions
            .iter()
            .enumerate()
            .filter(|&(i, &(_, q))| q && has_quests(&segments[i]))
            .count();
        let use_after = after_matched >= before_matched;
        for (i, &(_, opens_quests)) in actions.iter().enumerate() {
            if opens_quests {
                let seg = if use_after { &segments[i + 1] } else { &segments[i] };
                for &(_, ids) in seg {
                    found.extend(ids.iter().copied());
                }
            }
        }
    } else {
        // Mixed / ambiguous boundaries: pair each inner quest string with the nearer
        // surrounding action, breaking exact ties toward the preceding action (Action-before-
        // String, Flash's default property order).
        for i in 0..k - 1 {
            let (prev_at, prev_quests) = actions[i];
            let (next_at, next_quests) = actions[i + 1];
            for &(val_at, ids) in &segments[i + 1] {
                if ids.is_empty() {
                    continue;
                }
                let prev_dist = val_at.saturating_sub(prev_at);
                let next_dist = next_at.saturating_sub(val_at);
                let opens_quests = match prev_dist.cmp(&next_dist) {
                    std::cmp::Ordering::Less | std::cmp::Ordering::Equal => prev_quests,
                    std::cmp::Ordering::Greater => next_quests,
                };
                if opens_quests {
                    found.extend(ids.iter().copied());
                }
            }
        }
    }
}

fn scan_ops(pool: &ConstantPool, ops: &[Op], found: &mut BTreeSet<i64>) {
    let mut buttons: HashMap<Receiver, Vec<ButtonWrite>> = HashMap::new();
    for (op_at, op) in ops.iter().enumerate() {
        match op {
            Op::SetProperty { index } | Op::InitProperty { index } => {
                let Some(value_at) = op_at.checked_sub(1) else {
                    continue;
                };
                let value = &ops[value_at];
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
                        let opens_quests = action == "show quests";
                        buttons.entry(object).or_default().push(ButtonWrite::Action {
                            at: op_at,
                            opens_quests,
                        });
                    }
                    "strstring" => {
                        let Some(object) = receiver(pool, ops, value_at) else {
                            continue;
                        };
                        let ids = match value {
                            Op::PushString { value } => parse_quest_csv(&string(pool, value.0)),
                            _ => Vec::new(),
                        };
                        buttons
                            .entry(object)
                            .or_default()
                            .push(ButtonWrite::Quests { at: op_at, ids });
                    }
                    prop if QUEST_PROPS.contains(&prop) => {
                        found.extend(extract_quest_value(pool, value));
                    }
                    _ => {}
                }
            }
            Op::CallProperty { index, num_args }
            | Op::CallPropVoid { index, num_args }
            | Op::CallPropLex { index, num_args }
                if *num_args >= 1 =>
            {
                let func = name(pool, index.0);
                if !LOADS.contains(&func.as_str()) {
                    continue;
                }
                match func.as_str() {
                    // `showQuests(qIDs, mode)`: only arg 0 carries quest IDs.
                    "showquests" if *num_args <= 2 => {
                        let args = call_arg_ops(pool, ops, op_at, *num_args);
                        if let Some(arg0) = args.first().copied().flatten() {
                            found.extend(extract_quest_value(pool, arg0));
                        }
                    }
                    // `showQuestList(mode, questsCsv, turninsCsv)`: skip arg 0 (mode).
                    "showquestlist" if (2..=3).contains(num_args) => {
                        let args = call_arg_ops(pool, ops, op_at, *num_args);
                        for arg in args.iter().skip(1).copied().flatten() {
                            found.extend(extract_quest_value(pool, arg));
                        }
                    }
                    // `loadQuests(...)` / `getQuests(...)`: variadic quest IDs or CSVs.
                    "loadquests" | "getquests" if *num_args <= MAX_VARIADIC_ARGS => {
                        let args = call_arg_ops(pool, ops, op_at, *num_args);
                        for arg in args.into_iter().flatten() {
                            found.extend(extract_quest_value(pool, arg));
                        }
                    }
                    _ => {}
                }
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
    use swf::avm2::types::{
        AbcFile, Class, ConstantPool, Index, Instance, Method, MethodBody, MethodFlags, Multiname, Namespace, Script,
        Trait, TraitKind,
    };
    use swf::avm2::write::Writer;

    // Multinames (1-based; string index is multiname + 1 because string 1 is ""):
    // 1 strAction, 2 strString, 3 strQuests, 4 strTurnins, 5 strQuestIDs, 6 strTurninIDs,
    // 7 btnA, 8 btnB, 9 world, 10 showQuests, 11 showQuestList, 12 "Show Quests", 13 "Play",
    // 14 "q", 15 "798,799", 16 "6,7,13", 17 "6183,6184", 18 "2862", 19 "2861", 20 "005",
    // 21 "+005", 22 "Next", 23 "Close Apop", 24 loadQuests, 25 getQuests.
    const NAMES: [&str; 25] = [
        "strAction",
        "strString",
        "strQuests",
        "strTurnins",
        "strQuestIDs",
        "strTurninIDs",
        "btnA",
        "btnB",
        "world",
        "showQuests",
        "showQuestList",
        "Show Quests",
        "Play",
        "q",
        "798,799",
        "6,7,13",
        "6183,6184",
        "2862",
        "2861",
        "005",
        "+005",
        "Next",
        "Close Apop",
        "loadQuests",
        "getQuests",
    ];

    fn push_str(multiname_idx: u32) -> Op {
        Op::PushString {
            value: Index::new(multiname_idx + 1),
        }
    }

    fn found(bodies: Vec<Vec<Op>>) -> Vec<i64> {
        let bodies = bodies
            .into_iter()
            .map(|mut ops| {
                ops.push(Op::ReturnVoid);
                ops
            })
            .collect();
        scan(&swf_with(&NAMES, bodies)).unwrap()
    }

    #[test]
    fn finds_show_quests_show_quest_list_and_variadic_load_calls() {
        // showQuests with a numeric second arg (flag `1`) must NOT emit quest 1.
        let show_quests_2 = vec![
            lex(9),
            push_str(17),
            Op::PushByte { value: 1 },
            Op::CallPropVoid {
                index: Index::new(10),
                num_args: 2,
            },
        ];
        // showQuestList with DebugLine & CoerceS between arguments and numeric mode arg 0 (`1`).
        let show_quest_list_debug = vec![
            lex(9),
            Op::PushByte { value: 1 },
            Op::DebugLine { line_num: 10 },
            push_str(18),
            Op::CoerceS,
            Op::DebugLine { line_num: 11 },
            push_str(19),
            Op::ConvertS,
            Op::CallPropVoid {
                index: Index::new(11),
                num_args: 3,
            },
        ];
        // Mixed constant + property read arg: world.showQuestList("q", "2862", btnA.strTurnins)
        let mixed_call = vec![
            lex(9),
            push_str(14),
            push_str(18),
            lex(7),
            Op::GetProperty { index: Index::new(4) },
            Op::CallPropVoid {
                index: Index::new(11),
                num_args: 3,
            },
        ];
        // 4-argument variadic loadQuests(101, 102, 103, 104) and 1-arg getQuests("798,799").
        let variadic = vec![
            lex(9),
            short(101),
            short(102),
            short(103),
            short(104),
            Op::CallPropVoid {
                index: Index::new(24),
                num_args: 4,
            },
            lex(9),
            push_str(15),
            Op::CallPropVoid {
                index: Index::new(25),
                num_args: 1,
            },
        ];
        assert_eq!(
            found(vec![show_quests_2, show_quest_list_debug, mixed_call, variadic]),
            [101, 102, 103, 104, 798, 799, 2861, 2862, 6183, 6184]
        );
    }

    #[test]
    fn finds_quest_properties_and_ignores_zero_leading_zero_or_plus() {
        let ops = vec![
            lex(7),
            push_str(15),
            set(3), // btnA.strQuests = "798,799"
            lex(7),
            push_str(19),
            set(4), // btnA.strTurnins = "2861"
            lex(7),
            short(2739),
            set(3), // btnA.strQuests = 2739
            lex(7),
            short(0),
            set(3), // btnA.strQuests = 0 (ignored)
            lex(7),
            push_str(20),
            set(3), // btnA.strQuests = "005" (leading-zero progress string, ignored)
            lex(7),
            push_str(21),
            set(3), // btnA.strQuests = "+005" (leading '+' rejected)
            lex(8),
            push_str(17),
            set(5), // btnB.strQuestIDs = "6183,6184"
            lex(8),
            push_str(18),
            set(6), // btnB.strTurninIDs = "2862"
        ];
        assert_eq!(found(vec![ops]), [798, 799, 2739, 2861, 2862, 6183, 6184]);
    }

    #[test]
    fn pairs_show_quests_button_in_both_orders_and_avoids_leaks() {
        // 1. Action-before-String + non-quest button with Flash default template "6,7,13".
        let action_first = vec![
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
            lex(7),
            push_str(15), // "798,799"
            set(2),
            lex(8),
            push_str(13), // "Play"
            set(1),
            lex(8),
            push_str(16), // "6,7,13"
            set(2),
        ];
        assert_eq!(found(vec![action_first]), [798, 799]);

        // 2. Single String-before-Action button.
        let string_first = vec![lex(7), push_str(17), set(2), lex(7), push_str(12), set(1)];
        assert_eq!(found(vec![string_first]), [6183, 6184]);

        // 3. Clean String-before-Action with a leading non-quest button ("Next" -> "Play").
        let clean_string_first = vec![
            lex(7),
            push_str(22), // "Next"
            set(2),
            lex(7),
            push_str(13), // "Play"
            set(1),
            lex(7),
            push_str(15), // "798,799"
            set(2),
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
        ];
        assert_eq!(found(vec![clean_string_first]), [798, 799]);

        // 4. String-before-Action followed by a trailing non-quest reset keeps its quests.
        let trailing_non_quest_reset = vec![
            lex(7),
            push_str(17), // "6183,6184"
            set(2),
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
            lex(7),
            push_str(22), // "Next" (non-quest string reset)
            set(2),
        ];
        assert_eq!(found(vec![trailing_non_quest_reset]), [6183, 6184]);

        // 5. Leading non-quest reset before Action-before-String keeps Show Quests's IDs.
        let leading_empty_reset = vec![
            lex(7),
            push_str(22), // non-quest reset
            set(2),
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
            lex(7),
            push_str(15), // "798,799"
            set(2),
            lex(7),
            push_str(13), // "Play"
            set(1),
        ];
        assert_eq!(found(vec![leading_empty_reset]), [798, 799]);

        // 6. Leading non-quest string before reused Action-before-String avoids leaking "6,7,13"
        // and still recovers "2862" on the Show Quests button.
        let leading_non_quest = vec![
            lex(7),
            push_str(22), // "Next"
            set(2),
            lex(7),
            push_str(13), // "Play"
            set(1),
            lex(7),
            push_str(16), // "6,7,13"
            set(2),
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
            lex(7),
            push_str(18), // "2862"
            set(2),
            lex(7),
            push_str(23), // "Close Apop"
            set(1),
        ];
        assert_eq!(found(vec![leading_non_quest]), [2862]);

        // 7. Action-before-String where Show Quests uses a non-constant strString must not steal
        // the preceding Play button's "6,7,13".
        let dynamic_trailing = vec![
            lex(7),
            push_str(13), // "Play"
            set(1),
            lex(7),
            push_str(16), // "6,7,13"
            set(2),
            lex(7),
            push_str(12), // "Show Quests"
            set(1),
            lex(7),
            lex(8), // dynamic non-constant strString
            set(2),
        ];
        assert_eq!(found(vec![dynamic_trailing]), Vec::<i64>::new());
    }

    fn make_body(method_idx: u32, ops: Vec<Op>) -> MethodBody {
        let mut code = Vec::new();
        let mut w = Writer::new(&mut code);
        for op in &ops {
            w.write_op(op).unwrap();
        }
        MethodBody {
            method: Index::new(method_idx),
            max_stack: 4,
            num_locals: 1,
            init_scope_depth: 0,
            max_scope_depth: 1,
            code,
            exceptions: vec![],
            traits: vec![],
        }
    }

    #[test]
    fn apop_reachability_handles_packages_sprites_root_closures_and_dead_refs() {
        // Classes in this ABC (multinames 1..=9, strings 2..=10):
        // 1: active_apop (reached via packaged PushString "town_fla.active_apop", quest 8154)
        // 2: placed_sprite_apop (reached via SymbolClass id=10 placed in placed DefineSprite 20, quest 8155)
        // 3: root_doc_apop (reached via SymbolClass id=0 root document class, quest 8156)
        // 4: live_base_apop (reached via active_apop's super_name, quest 8157)
        // 5: dead_maya_apop (unreferenced; self-pushes "dead_maya_apop", refs dead_other_apop,
        //    and spawns an Op::NewFunction closure setting quest 4580 — all must be skipped)
        // 6: dead_other_apop (only referenced by dead_maya_apop & its own script init, quest 4581)
        // 7: dead_nested_apop (placed only inside an unplaced DefineSprite 30, quest 4582 — must be skipped)
        // 8: strQuests
        // 9: initBtn
        // 11..18: strings "town_fla.active_apop", "8154", "8155", "8156", "8157", "4580", "4581", "4582"
        let strs = [
            "",
            "active_apop",
            "placed_sprite_apop",
            "root_doc_apop",
            "live_base_apop",
            "dead_maya_apop",
            "dead_other_apop",
            "dead_nested_apop",
            "strQuests",
            "initBtn",
            "town_fla.active_apop",
            "8154",
            "8155",
            "8156",
            "8157",
            "4580",
            "4581",
            "4582",
        ];
        let strings: Vec<Vec<u8>> = strs.iter().map(|s| s.as_bytes().to_vec()).collect();
        let multinames = (1..=9)
            .map(|i| Multiname::QName {
                namespace: Index::new(1),
                name: Index::new(i + 1),
            })
            .collect();
        let pool = ConstantPool {
            ints: vec![],
            uints: vec![],
            doubles: vec![],
            strings,
            namespaces: vec![Namespace::Package(Index::new(1))],
            namespace_sets: vec![],
            multinames,
        };
        let set_quest = |str_idx: u32| {
            vec![
                Op::GetLocal { index: 0 },
                Op::PushString {
                    value: Index::new(str_idx),
                },
                Op::SetProperty { index: Index::new(8) },
                Op::ReturnVoid,
            ]
        };

        // Methods:
        // 0: root script init -> pushes "town_fla.active_apop" (string 11)
        // 1: empty ctor / cinit
        // 2: active_apop.initBtn -> 8154 (str 12)
        // 3: placed_sprite_apop.initBtn -> 8155 (str 13)
        // 4: root_doc_apop.initBtn -> 8156 (str 14)
        // 5: live_base_apop.initBtn -> 8157 (str 15)
        // 6: dead_maya_apop.initBtn -> pushes "dead_maya_apop" (str 6), GetLex(dead_other_apop=6),
        //    NewFunction(7)
        // 7: closure inside dead_maya_apop -> 4580 (str 16)
        // 8: dead_other_apop.initBtn -> 4581 (str 17)
        // 9: dead_maya_apop script init -> GetLex(dead_other_apop=6)
        // 10: dead_nested_apop.initBtn -> 4582 (str 18)
        let methods = (0..11)
            .map(|_| Method {
                name: Index::new(0),
                params: vec![],
                return_type: Index::new(0),
                flags: MethodFlags::empty(),
                body: None,
            })
            .collect();
        let method_bodies = vec![
            make_body(
                0,
                vec![Op::PushString { value: Index::new(11) }, Op::Pop, Op::ReturnVoid],
            ),
            make_body(1, vec![Op::ReturnVoid]),
            make_body(2, set_quest(12)),
            make_body(3, set_quest(13)),
            make_body(4, set_quest(14)),
            make_body(5, set_quest(15)),
            make_body(
                6,
                vec![
                    Op::PushString { value: Index::new(6) },
                    Op::Pop,
                    Op::GetLex { index: Index::new(6) },
                    Op::Pop,
                    Op::NewFunction { index: Index::new(7) },
                    Op::Pop,
                    Op::ReturnVoid,
                ],
            ),
            make_body(7, set_quest(16)),
            make_body(8, set_quest(17)),
            make_body(9, vec![Op::GetLex { index: Index::new(6) }, Op::Pop, Op::ReturnVoid]),
            make_body(10, set_quest(18)),
        ];

        let make_inst = |name_idx: u32, super_idx: u32, btn: u32| Instance {
            name: Index::new(name_idx),
            super_name: Index::new(super_idx),
            protected_namespace: None,
            interfaces: vec![],
            traits: vec![Trait {
                name: Index::new(9),
                kind: TraitKind::Method {
                    disp_id: 0,
                    method: Index::new(btn),
                },
                metadata: vec![],
                is_final: false,
                is_override: false,
            }],
            init_method: Index::new(1),
            is_sealed: false,
            is_final: false,
            is_interface: false,
        };
        let instances = vec![
            make_inst(1, 4, 2),  // active_apop extends live_base_apop
            make_inst(2, 0, 3),  // placed_sprite_apop
            make_inst(3, 0, 4),  // root_doc_apop
            make_inst(4, 0, 5),  // live_base_apop
            make_inst(5, 6, 6),  // dead_maya_apop extends dead_other_apop
            make_inst(6, 0, 8),  // dead_other_apop
            make_inst(7, 0, 10), // dead_nested_apop
        ];
        let classes = (0..instances.len())
            .map(|_| Class {
                init_method: Index::new(1),
                traits: vec![],
            })
            .collect();
        let scripts = vec![
            Script {
                init_method: Index::new(0),
                traits: vec![],
            },
            Script {
                init_method: Index::new(9),
                traits: vec![Trait {
                    name: Index::new(5),
                    kind: TraitKind::Class {
                        slot_id: 0,
                        class: Index::new(4), // dead_maya_apop (instance index 4)
                    },
                    metadata: vec![],
                    is_final: false,
                    is_override: false,
                }],
            },
        ];
        let abc = AbcFile {
            major_version: 46,
            minor_version: 16,
            constant_pool: pool,
            methods,
            metadata: vec![],
            instances,
            classes,
            scripts,
            method_bodies,
        };
        let mut abc_bytes = Vec::new();
        Writer::new(&mut abc_bytes).write(abc).unwrap();
        let place_obj = |id: u16| {
            Tag::PlaceObject(Box::new(swf::PlaceObject {
                version: 2,
                action: swf::PlaceObjectAction::Place(id),
                depth: 1,
                matrix: None,
                color_transform: None,
                ratio: None,
                name: None,
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                blend_mode: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
            }))
        };
        let header = swf::Header::default_with_swf_version(10);
        let tags = vec![
            Tag::DoAbc(&abc_bytes),
            Tag::SymbolClass(vec![
                swf::SymbolClassLink {
                    id: 0,
                    class_name: swf::SwfStr::from_utf8_str("town_fla.root_doc_apop"),
                },
                swf::SymbolClassLink {
                    id: 10,
                    class_name: swf::SwfStr::from_utf8_str("town_fla.placed_sprite_apop"),
                },
                swf::SymbolClassLink {
                    id: 31,
                    class_name: swf::SwfStr::from_utf8_str("town_fla.dead_nested_apop"),
                },
            ]),
            // Sprite 20 is placed on the root timeline -> child 10 (`placed_sprite_apop`) is live.
            Tag::DefineSprite(swf::Sprite {
                id: 20,
                num_frames: 1,
                tags: vec![place_obj(10)],
            }),
            place_obj(20),
            // Sprite 30 is an unplaced library clip -> child 31 (`dead_nested_apop`) must NOT leak.
            Tag::DefineSprite(swf::Sprite {
                id: 30,
                num_frames: 1,
                tags: vec![place_obj(31)],
            }),
        ];
        let mut swf_bytes = Vec::new();
        swf::write_swf(&header, &tags, &mut swf_bytes).unwrap();

        assert_eq!(scan(&swf_bytes).unwrap(), [8154, 8155, 8156, 8157]);
    }

    #[test]
    fn rejects_what_isnt_a_swf() {
        assert!(scan(b"<html>404</html>").unwrap_err().starts_with("not a SWF"));
    }

    /// A real map or pet SWF, when one is given: `TURU_MAP_SWF=path cargo test ... real_swf_quests -- --nocapture`.
    #[test]
    fn real_swf_quests() {
        let Some(path) = std::env::var_os("TURU_MAP_SWF") else {
            return;
        };
        println!("{:?}", scan(&std::fs::read(path).unwrap()).unwrap());
    }
}
