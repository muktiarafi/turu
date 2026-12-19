//! AQW 5.0 4-pool inventory accounting (`InvCat`), rank math, stack-grant lag handling,
//! base-36 quest progress decoding, and shop purchase requirement checks.

use serde_json::Value;
use std::collections::BTreeMap;

/// Item ID whose stack is kept at 0 instead of freeing a slot (AQW 5.0 `InvCat.KEPT_AT_ZERO`).
pub const KEPT_AT_ZERO: i64 = 45739;

pub const MISC_TYPES: &[&str] = &["Item", "Note", "Quest Item", "Resource"];
const HOUSE_TYPES: &[&str] = &["House", "Wall Item", "Floor Item", "Guild"];

/// The four AQW 5.0 inventory pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pool {
    Class,
    Misc,
    House,
    Bag,
}

impl Pool {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Misc => "misc",
            Self::House => "house",
            Self::Bag => "bag",
        }
    }
}

pub fn val_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

pub fn val_str(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

pub fn is_class(item: &Value) -> bool {
    val_str(item.get("sType")) == "Class"
}

pub fn is_misc(item: &Value) -> bool {
    let s_type = val_str(item.get("sType"));
    if !MISC_TYPES.contains(&s_type) {
        return false;
    }
    if s_type == "Item"
        && let Some(meta) = item.get("sMeta").and_then(Value::as_str)
    {
        let trimmed = meta.trim();
        if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

pub fn is_house(item: &Value) -> bool {
    val_i64(item.get("bHouse")) == 1 || HOUSE_TYPES.contains(&val_str(item.get("sType")))
}

/// Evaluates an AQW boolean flag (`true`, non-zero finite number, `"1"`, or `"true"`).
pub(crate) fn is_truthy_flag(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => {
            n.as_i64().is_some_and(|i| i != 0)
                || n.as_f64().is_some_and(|f| f.is_finite() && f != 0.0)
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

/// Returns whether an item is AC-tagged (`bCoins` is truthy: `1`, `true`, `"1"`, or `"true"`).
/// AC items take 0 bank slots in AQW.
pub fn is_ac(item: &Value) -> bool {
    is_truthy_flag(item.get("bCoins"))
}

pub fn is_bag(item: &Value) -> bool {
    !is_class(item) && !is_misc(item) && !is_house(item)
}

pub fn pool_of(item: &Value) -> Pool {
    if is_class(item) {
        Pool::Class
    } else if is_house(item) {
        Pool::House
    } else if is_misc(item) {
        Pool::Misc
    } else {
        Pool::Bag
    }
}

pub fn count_bag(items: &[Value]) -> usize {
    items.iter().filter(|it| is_bag(it)).count()
}

pub fn count_misc(items: &[Value]) -> usize {
    items.iter().filter(|it| is_misc(it)).count()
}

pub fn owned(items: &[Value], item_id: i64) -> Option<&Value> {
    items.iter().find(|it| val_i64(it.get("ItemID")) == item_id)
}

/// Slots a purchase empties in `item`'s pool when its materials/token stacks are fully consumed.
pub fn freed_by(items: &[Value], item: &Value, qty: i64) -> usize {
    let item_id = val_i64(item.get("ItemID"));
    if owned(items, item_id).is_some() {
        return 0;
    }
    let pool = pool_of(item);
    if !matches!(pool, Pool::Bag | Pool::Misc) {
        return 0;
    }
    let bundle = val_i64(item.get("iQty")).max(1);
    let bundles = (qty / bundle).max(1);
    let tok_id = val_i64(item.get("TokID"));
    let tok_qty = val_i64(item.get("TokQty"));
    let is_token = tok_id > 0 && tok_qty > 0;

    let mut freed = 0usize;
    let mut token_seen = false;
    if let Some(turnins) = item.get("turnin").and_then(Value::as_array) {
        for mat in turnins {
            let mat_id = val_i64(mat.get("ItemID"));
            let mut need = val_i64(mat.get("iQty")).saturating_mul(bundles);
            if is_token && mat_id == tok_id {
                token_seen = true;
                need = need.saturating_add(tok_qty.saturating_mul(bundles));
            }
            if let Some(have) = owned(items, mat_id)
                && mat_id != KEPT_AT_ZERO
                && pool_of(have) == pool
                && (val_str(have.get("sES")) == "ar" || val_i64(have.get("iQty")) <= need)
            {
                freed += 1;
            }
        }
    }
    if is_token
        && !token_seen
        && tok_id != KEPT_AT_ZERO
        && let Some(have) = owned(items, tok_id)
        && pool_of(have) == pool
        && val_i64(have.get("iQty")) <= tok_qty.saturating_mul(bundles)
    {
        freed += 1;
    }
    freed
}

/// Bag, misc, and house slot capacities for [`has_space_for`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlotCaps {
    pub bag: i64,
    pub misc: i64,
    pub house: i64,
}

/// Whether a space check accounts for turn-in/token slots freed by a shop purchase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceMode {
    /// Adding an item directly (drop, quest reward, bank transfer).
    Direct,
    /// Buying from a shop (materials/tokens fully consumed free slots in the same pool).
    Purchase,
}

/// Inputs to [`has_space_for`].
#[derive(Debug, Clone, Copy)]
pub struct SpaceCheck<'a> {
    pub item: &'a Value,
    pub qty: i64,
    pub mode: SpaceMode,
    pub outgoing: Option<&'a Value>,
    pub caps: SlotCaps,
}

/// Whether the character has room for `check.qty` of `check.item` (with optional `outgoing`
/// bank-swap item).
#[must_use]
pub fn has_space_for(bag_items: &[Value], house_items: &[Value], check: SpaceCheck<'_>) -> bool {
    let SpaceCheck {
        item,
        qty,
        mode,
        outgoing,
        caps,
    } = check;
    if is_class(item) {
        return true;
    }
    let item_id = val_i64(item.get("ItemID"));
    if is_house(item) {
        if let Some(have) = owned(house_items, item_id)
            && val_i64(have.get("iQty")) < val_i64(have.get("iStk"))
        {
            return true;
        }
        let freed = usize::from(outgoing.is_some_and(is_house));
        return (house_items.len().saturating_sub(freed) as i64) < caps.house;
    }
    if let Some(have) = owned(bag_items, item_id)
        && val_i64(have.get("iQty")) < val_i64(have.get("iStk"))
    {
        return true;
    }
    let mut freed = match mode {
        SpaceMode::Purchase => freed_by(bag_items, item, qty),
        SpaceMode::Direct => 0,
    };
    if let Some(out) = outgoing
        && pool_of(out) == pool_of(item)
    {
        freed += 1;
    }
    let used = if is_misc(item) {
        count_misc(bag_items)
    } else {
        count_bag(bag_items)
    };
    let cap = if is_misc(item) { caps.misc } else { caps.bag };
    (used.saturating_sub(freed) as i64) < cap
}

/// Returns unmet purchase requirements for a shop item (matching `turu.swf` `Items.as`).
#[must_use]
pub fn unmet_purchase_requirements(
    shop_items: &[Value],
    bag_items: &[Value],
    str_quests: &str,
    item_id: i64,
    shop_item_id: Option<i64>,
    quantity: i64,
) -> Vec<String> {
    let Some(item) = shop_items.iter().find(|it| {
        val_i64(it.get("ItemID")) == item_id
            && shop_item_id.is_none_or(|sid| val_i64(it.get("ShopItemID")) == sid)
    }) else {
        return vec!["The shop doesn't sell this item.".into()];
    };
    let mut unmet = Vec::new();
    let qty = quantity.max(1);
    let qs_index = item.get("iQSindex").map(|v| val_i64(Some(v))).unwrap_or(-1);
    if qs_index >= 0
        && let Some(qs_val) = item.get("iQSvalue")
        && quest_value(str_quests, qs_index) < val_i64(Some(qs_val))
    {
        unmet.push("Quest requirement not met.".into());
    }
    let mut need: BTreeMap<i64, (i64, String)> = BTreeMap::new();
    if let Some(turnins) = item.get("turnin").and_then(Value::as_array) {
        for mat in turnins {
            let id = val_i64(mat.get("ItemID"));
            let req = val_i64(mat.get("iQty")).saturating_mul(qty);
            let name = val_str(mat.get("sName")).to_owned();
            let entry = need.entry(id).or_insert((0, name));
            entry.0 = entry.0.saturating_add(req);
        }
    }
    for (id, (required, mat_name)) in need {
        let owned_item = owned(bag_items, id);
        let have = owned_item.map_or(0, |o| val_i64(o.get("iQty")));
        if have < required {
            let label = if !mat_name.is_empty() {
                mat_name
            } else if let Some(o) = owned_item {
                val_str(o.get("sName")).to_owned()
            } else {
                format!("Item #{id}")
            };
            unmet.push(format!(
                "Missing {label} x{}.",
                required.saturating_sub(have)
            ));
        }
    }
    let tok_id = val_i64(item.get("TokID"));
    let tok_qty = val_i64(item.get("TokQty"));
    if tok_id > 0 && tok_qty > 0 {
        let cost = tok_qty.saturating_mul(qty);
        let tokens = owned(bag_items, tok_id).map_or(0, |o| val_i64(o.get("iQty")));
        if tokens < cost {
            let tok_name = item
                .get("TokName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("tokens");
            unmet.push(format!("Not enough {tok_name}: {tokens}/{cost}."));
        }
    }
    unmet
}

/// Computes new stack quantity after an item grant, compensating for AQW's lagging `iQtyNow`
/// when multiple grants of the same item land together.
pub fn stack_after_grant(held: i64, grant: i64, now: Option<i64>, cap: i64) -> i64 {
    let Some(mut q) = now else {
        return held.saturating_add(grant);
    };
    if grant > 0 && q <= held && held.saturating_sub(q) < grant {
        q = held.saturating_add(grant);
        if cap > 0 {
            q = q.min(cap);
        }
    }
    q
}

/// Base-36 quest progress slot value from `myAvatar.objData.strQuests` (`World.getQuestValue`).
pub fn quest_value(str_quests: &str, slot: i64) -> i64 {
    let Ok(idx) = usize::try_from(slot) else {
        return 0;
    };
    let Some(ch) = str_quests.as_bytes().get(idx) else {
        return 0;
    };
    match ch {
        b'0'..=b'9' => i64::from(ch - b'0'),
        b'a'..=b'z' => i64::from(ch - b'a' + 10),
        b'A'..=b'Z' => i64::from(ch - b'A' + 10),
        _ => 0,
    }
}

/// AQW `Game.initArrRep`: cumulative points needed for ranks 1..=10.
pub fn rank_thresholds() -> [i64; 10] {
    let mut thresholds = [0i64; 10];
    for i in 1..10 {
        let step = ((i as i64) + 1).pow(3) * 100;
        thresholds[i] = if i > 1 {
            step + thresholds[i - 1]
        } else {
            step + 100
        };
    }
    thresholds
}

/// AQW `Game.initArrRep`: rank (1..=10) for cumulative reputation/class points.
pub fn rank_from_points(points: i64) -> i64 {
    let p = points.max(0);
    let thresholds = rank_thresholds();
    let mut rank = 1i64;
    for &t in &thresholds[1..] {
        if p < t {
            return rank;
        }
        rank += 1;
    }
    rank
}

/// Computes `iRank`, `iRepToRank`, and `iSpillRep` from `iRep` (AQW `Avatar.initFaction`).
pub fn init_faction(f: &mut Value) {
    if let Some(obj) = f.as_object_mut() {
        let rep = val_i64(obj.get("iRep")).max(0);
        let thresholds = rank_thresholds();
        let rank = rank_from_points(rep);
        let idx = (rank.clamp(1, 10) - 1) as usize;
        let rep_to_rank = if rank < 10 {
            thresholds[idx + 1] - thresholds[idx]
        } else {
            0
        };
        let spill_rep = rep - thresholds[idx];
        obj.insert("iRep".into(), serde_json::json!(rep));
        obj.insert("iRank".into(), serde_json::json!(rank));
        obj.insert("iRepToRank".into(), serde_json::json!(rep_to_rank));
        obj.insert("iSpillRep".into(), serde_json::json!(spill_rep));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_aqw5_inventory_pools() {
        assert_eq!(pool_of(&json!({"sType": "Class"})), Pool::Class);
        assert_eq!(pool_of(&json!({"sType": "Item"})), Pool::Misc);
        assert_eq!(pool_of(&json!({"sType": "Quest Item"})), Pool::Misc);
        assert_eq!(
            pool_of(&json!({"sType": "Item", "sMeta": "123"})),
            Pool::Bag
        );
        assert_eq!(pool_of(&json!({"sType": "Sword"})), Pool::Bag);
        assert_eq!(pool_of(&json!({"sType": "House"})), Pool::House);
        assert_eq!(pool_of(&json!({"sType": "Item", "bHouse": 1})), Pool::House);
    }

    #[test]
    fn stack_after_grant_handles_lagging_iqty_now() {
        assert_eq!(stack_after_grant(49, 3, Some(49), 50), 50);
        assert_eq!(stack_after_grant(10, 1, Some(11), 50), 11);
        assert_eq!(stack_after_grant(10, 1, None, 50), 11);
    }

    #[test]
    fn decodes_base36_quest_values_and_ranks() {
        assert_eq!(quest_value("09azZ", 0), 0);
        assert_eq!(quest_value("09azZ", 1), 9);
        assert_eq!(quest_value("09azZ", 2), 10);
        assert_eq!(quest_value("09azZ", 3), 35);
        assert_eq!(quest_value("09azZ", 4), 35);
        assert_eq!(quest_value("09azZ", 99), 0);
        assert_eq!(rank_from_points(0), 1);
        assert_eq!(rank_from_points(900), 2);
        assert_eq!(rank_from_points(302_500), 10);
    }

    #[test]
    fn saturating_quantities_and_space_checks_handle_extremes() {
        assert_eq!(stack_after_grant(i64::MAX, 5, None, 0), i64::MAX);
        assert_eq!(quest_value("90azZ", -1), 0);
        assert_eq!(quest_value("90azZ", 1i64 << 32), 0);
        assert_eq!(quest_value("90azZ", i64::MAX), 0);

        let bag = vec![json!({"ItemID": 1, "sType": "Sword", "iQty": 1, "iStk": 1})];
        let new_sword = json!({"ItemID": 2, "sType": "Sword", "iQty": 1, "iStk": 1});
        let caps = SlotCaps {
            bag: 1,
            misc: 10,
            house: 10,
        };
        assert!(!has_space_for(
            &bag,
            &[],
            SpaceCheck {
                item: &new_sword,
                qty: 1,
                mode: SpaceMode::Direct,
                outgoing: None,
                caps,
            }
        ));
        assert!(has_space_for(
            &bag,
            &[],
            SpaceCheck {
                item: &new_sword,
                qty: 1,
                mode: SpaceMode::Direct,
                outgoing: Some(&bag[0]),
                caps,
            }
        ));
    }
}
