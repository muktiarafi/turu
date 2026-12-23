//! What you own: item grants, equipment, enhancements, class points and faction reputation.

use super::inv_cat::{is_truthy_flag, val_i64, val_str};
use super::{WorldState, inv_cat};
use serde_json::{Map, Value, json};

impl WorldState {
    pub(super) fn apply_item_grants(&mut self, data: &Value) {
        let Some(items) = data.get("items").and_then(Value::as_object) else {
            return;
        };
        for (key, item) in items {
            if val_i64(item.get("ItemID")) > 0 {
                self.apply_single_item_grant(item);
            } else if let Ok(key_id) = key.parse::<i64>()
                && key_id > 0
                && let Some(obj) = item.as_object()
            {
                let mut patched = obj.clone();
                patched.insert("ItemID".into(), json!(key_id));
                self.apply_single_item_grant(&Value::Object(patched));
            }
        }
    }

    /// Applies a client-side item grant (used by `world.myAvatar.addItem`).
    pub fn add_item(&mut self, item: &Value) {
        if item.is_object() {
            self.apply_single_item_grant(item);
        }
    }

    pub(super) fn apply_single_item_grant(&mut self, item: &Value) {
        let item_id = val_i64(item.get("ItemID"));
        if item_id <= 0 {
            return;
        }
        let is_temp = val_i64(item.get("bTemp")) == 1
            || self
                .temp_items
                .iter()
                .any(|x| val_i64(x.get("ItemID")) == item_id);
        let is_bank = !is_temp && val_i64(item.get("bBank")) == 1;
        let is_house = !is_temp && !is_bank && inv_cat::is_house(item);
        let target_vec = if is_temp {
            self.rev_temp += 1;
            &mut self.temp_items
        } else if is_bank {
            self.rev_bank += 1;
            &mut self.bank_items
        } else if is_house {
            self.rev_house += 1;
            &mut self.house_items
        } else {
            self.rev_items += 1;
            &mut self.items
        };
        let grant = val_i64(item.get("iQty"));
        let now_qty = item.get("iQtyNow").map(|v| val_i64(Some(v)));
        let cap = val_i64(item.get("iStk"));
        if let Some(existing) = target_vec
            .iter_mut()
            .find(|x| val_i64(x.get("ItemID")) == item_id)
            && let Some(obj) = existing.as_object_mut()
        {
            let held = val_i64(obj.get("iQty"));
            // Non-temp `addItems` carries the server's authoritative `iQtyNow`; two drops in
            // the same server tick can both report the same `iQtyNow` (e.g. 9) when only one
            // persisted, so overriding it with `held + grant` desyncs inventory and triggers
            // `Missing Turn In Item` loops. Keep the lagging-`iQtyNow` heuristic for temp items.
            let next = if is_temp {
                inv_cat::stack_after_grant(held, grant, now_qty, cap)
            } else {
                now_qty.unwrap_or_else(|| held.saturating_add(grant))
            };
            obj.insert("iQty".into(), json!(next));
        } else {
            let mut inserted = item.clone();
            if let Some(obj) = inserted.as_object_mut()
                && let Some(q) = now_qty
            {
                obj.insert("iQty".into(), json!(q));
            }
            sync_item_ienh(&mut inserted);
            let new_bank_non_ac = is_bank && !inv_cat::is_ac(&inserted);
            target_vec.push(inserted);
            if new_bank_non_ac {
                self.bank_count = self.bank_count.saturating_add(1);
            }
        }
        self.refresh_quest_statuses();
    }

    /// Seeds `iCP` / `iRank` / `iCurCP` / `iCPToRank` (and `strClassName` if empty) from the
    /// equipped Class item when `iCP == 0` on `loadInventoryBig` / `initInventory`, matching
    /// `Game*.swf` before `updateClass` arrives.
    pub(super) fn seed_initial_class_points(&mut self) {
        if val_i64(self.my_obj_data.get("iCP")) != 0 {
            return;
        }
        let Some((class_name, cp)) = self.items.iter().find_map(|it| {
            (inv_cat::is_class(it) && is_truthy_flag(it.get("bEquip")))
                .then(|| (val_str(it.get("sName")).to_owned(), val_i64(it.get("iQty"))))
        }) else {
            return;
        };
        if val_str(self.my_obj_data.get("strClassName")).is_empty() && !class_name.is_empty() {
            self.my_obj_data
                .insert("strClassName".into(), Value::String(class_name));
        }
        if cp > 0 || !self.my_obj_data.contains_key("iRank") {
            self.set_class_points(cp.max(0));
        }
    }

    pub(super) fn set_class_points(&mut self, cp: i64) {
        let thresholds = inv_cat::rank_thresholds();
        let max_cp = thresholds[thresholds.len() - 1];
        let clamped = cp.clamp(0, max_cp);
        let rank = inv_cat::rank_from_points(clamped);
        let idx = (rank.clamp(1, 10) - 1) as usize;
        let cur_cp = clamped - thresholds[idx];
        let cp_to_rank = if rank < 10 {
            thresholds[idx + 1] - thresholds[idx]
        } else {
            0
        };
        self.my_obj_data.insert("iCP".into(), json!(clamped));
        self.my_obj_data.insert("iRank".into(), json!(rank));
        self.my_obj_data.insert("iCurCP".into(), json!(cur_cp));
        self.my_obj_data
            .insert("iCPToRank".into(), json!(cp_to_rank));

        // Keep the active Class inventory item's `iQty` synchronized with cumulative CP so
        // scripts checking non-equipped class ranks via inventory items see earned rank-ups.
        // Match `strClassName` first because AQW sends `updateClass` ~180 ms BEFORE `equipItem`,
        // while `bEquip == 1` still points at the previously equipped class.
        let class_name = val_str(self.my_obj_data.get("strClassName"));
        let by_name = (!class_name.is_empty()).then(|| {
            self.items.iter_mut().find(|it| {
                inv_cat::is_class(it) && val_str(it.get("sName")).eq_ignore_ascii_case(class_name)
            })
        });
        let target = match by_name.flatten() {
            Some(item) => Some(item),
            None => self
                .items
                .iter_mut()
                .find(|it| inv_cat::is_class(it) && val_i64(it.get("bEquip")) == 1),
        };
        if let Some(obj) = target.and_then(Value::as_object_mut) {
            obj.insert("iQty".into(), json!(clamped));
        }
    }

    /// The loaded shop's entry for `item_id`; with several, the one with `shop_item_id`.
    pub(super) fn shop_entry(&self, item_id: i64, shop_item_id: Option<i64>) -> Option<&Value> {
        self.shop_info
            .as_ref()?
            .get("items")?
            .as_array()?
            .iter()
            .find(|it| {
                item_id > 0
                    && val_i64(it.get("ItemID")) == item_id
                    && shop_item_id.is_none_or(|id| val_i64(it.get("ShopItemID")) == id)
            })
    }

    /// Returns cumulative class points (`iQty`) for inventory item `item_id`, or `0` if absent
    /// (`world.myAvatar.getCPByID(itemId)`).
    #[must_use]
    pub fn cp_by_id(&self, item_id: i64) -> i64 {
        if item_id <= 0 {
            return 0;
        }
        self.items
            .iter()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
            .map_or(0, |it| val_i64(it.get("iQty")))
    }

    /// Returns reputation points (`iRep`) for `faction_id`, or `0` if unknown
    /// (`world.myAvatar.getRep(factionId)`).
    #[must_use]
    pub fn faction_rep(&self, faction_id: i64) -> i64 {
        if faction_id <= 0 {
            return 0;
        }
        self.factions
            .iter()
            .find(|f| val_i64(f.get("FactionID")) == faction_id)
            .map_or(0, |f| val_i64(f.get("iRep")))
    }
}

pub(super) fn ensure_eqp_map(obj: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let needs_init = !obj.get("eqp").is_some_and(Value::is_object);
    if needs_init {
        obj.insert("eqp".into(), Value::Object(Map::new()));
    }
    obj.get_mut("eqp")
        .and_then(Value::as_object_mut)
        .expect("eqp initialized as object above")
}

pub(super) fn build_eqp_entry(data: &Value, item: Option<&Value>) -> Value {
    let mut entry = Map::new();
    for field in ["ItemID", "sFile", "sLink", "sType", "sMeta"] {
        if let Some(v) = data
            .get(field)
            .filter(|v| !v.is_null())
            .or_else(|| item.and_then(|it| it.get(field)).filter(|v| !v.is_null()))
        {
            entry.insert(field.into(), v.clone());
        }
    }
    Value::Object(entry)
}

/// Mirrors `EnhID` to `iEnh` on non-Class items when `EnhID > 0` and `iEnh` is absent.
/// Class items deliberately keep `iEnh` unset until explicitly enhanced via `enhanceItemShop` /
/// `enhanceItemLocal` (matching `enhance_equipped.tape.jsonl.gz`).
pub(super) fn sync_item_ienh(item: &mut Value) {
    if inv_cat::is_class(item) {
        return;
    }
    if let Some(obj) = item.as_object_mut()
        && !obj.contains_key("iEnh")
    {
        let enh_id = val_i64(obj.get("EnhID"));
        if enh_id > 0 {
            obj.insert("iEnh".into(), json!(enh_id));
        }
    }
}

/// Appends `item` to `bag`, or merges `iQty` into an existing stack with the same positive
/// `ItemID`. Returns `true` if a new entry was pushed, `false` if merged into an existing stack.
pub(super) fn push_or_merge_item(bag: &mut Vec<Value>, item: Value) -> bool {
    let item_id = val_i64(item.get("ItemID"));
    if item_id > 0
        && let Some(existing) = bag
            .iter_mut()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
        && let Some(obj) = existing.as_object_mut()
    {
        let held = val_i64(obj.get("iQty"));
        let moved = val_i64(item.get("iQty")).max(0);
        obj.insert("iQty".into(), json!(held.saturating_add(moved)));
        return false;
    }
    bag.push(item);
    true
}
