//! Quest status, turn-ins, quest progress strings and achievements.

use super::inv_cat::{is_truthy_flag, val_i64, val_str};
use super::{WorldState, inv_cat};
use serde_json::{Map, Value, json};

/// The most turn-ins `world.maximumQuestTurnIns` gives for one packet.
const MAX_QUEST_TURN_INS: i64 = 250;

impl WorldState {
    /// `getQuests` and `getQuests2`: the quests you asked for.
    pub(super) fn on_get_quests(&mut self, data: &Value) {
        if let Some(quests) = data.get("quests").and_then(Value::as_object) {
            for (id_s, q) in quests {
                let mut q_val = q.clone();
                if let Ok(id) = id_s.parse::<i64>()
                    && self.accepted_quests.contains(&id)
                    && let Some(obj) = q_val.as_object_mut()
                {
                    obj.insert("status".into(), Value::String("p".into()));
                }
                self.quest_tree.insert(id_s.clone(), q_val);
            }
            self.rev_quests += 1;
            self.refresh_quest_statuses();
        }
    }

    /// `acceptQuest`: whether a quest was accepted.
    pub(super) fn on_accept_quest(&mut self, data: &Value) {
        if let Some(id) = data.get("QuestID").map(|v| val_i64(Some(v))) {
            let ok = data.get("bSuccess").is_none_or(|v| val_i64(Some(v)) != 0);
            if ok {
                self.accepted_quests.insert(id);
                if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                    && let Some(obj) = q.as_object_mut()
                {
                    obj.insert("status".into(), Value::String("p".into()));
                }
                self.refresh_quest_statuses();
            } else {
                self.accepted_quests.remove(&id);
                if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                    && let Some(obj) = q.as_object_mut()
                {
                    obj.remove("status");
                }
            }
            self.rev_quests += 1;
        }
    }

    /// `ccqr`: whether a quest was completed.
    pub(super) fn on_ccqr(&mut self, data: &Value) {
        let ok = data.get("bSuccess").is_none_or(|v| val_i64(Some(v)) != 0);
        if ok && let Some(id) = data.get("QuestID").map(|v| val_i64(Some(v))) {
            self.accepted_quests.remove(&id);
            if let Some(q) = self.quest_tree.get_mut(&id.to_string())
                && let Some(obj) = q.as_object_mut()
            {
                obj.remove("status");
            }
            self.rev_quests += 1;
        }
    }

    /// `updateQuest`: one slot of your quest progress strings.
    pub(super) fn on_update_quest(&mut self, data: &Value) {
        let slot = val_i64(data.get("iIndex"));
        let value = val_i64(data.get("iValue"));
        if let Some((key, idx)) = quest_string_key_and_offset(slot)
            && (0..36).contains(&value)
        {
            let ch = if value < 10 {
                (b'0' + value as u8) as char
            } else {
                (b'a' + (value - 10) as u8) as char
            };
            let mut chars: Vec<char> = val_str(self.my_obj_data.get(&key)).chars().collect();
            if chars.len() <= idx {
                chars.resize(idx + 1, '0');
            }
            chars[idx] = ch;
            self.my_obj_data
                .insert(key, Value::String(chars.into_iter().collect()));
        }
    }

    /// `turnIn`: the items a quest or a merge took.
    pub(super) fn on_turn_in(&mut self, data: &Value) {
        if let Some(items) = data.get("sItems").and_then(Value::as_str) {
            self.apply_turnin_deductions(items);
        }
        self.refresh_quest_statuses();
    }

    /// `setAchievement`.
    pub(super) fn on_set_achievement(&mut self, data: &Value) {
        if let Some(field) = data.get("field").and_then(Value::as_str)
            && let Some(index) = data.get("index").and_then(|v| match v {
                Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
                Value::String(s) => s.trim().parse::<i64>().ok(),
                _ => None,
            })
        {
            let value = val_i64(data.get("value"));
            self.set_achievement(field, index, value);
        }
    }

    pub(super) fn apply_turnin_deductions(&mut self, csv: &str) {
        // Format: "ItemID:qty,ItemID:qty"
        let pairs: Vec<(i64, i64)> = csv
            .split(',')
            .filter_map(|pair| {
                let (id_s, qty_s) = pair.split_once(':')?;
                Some((
                    id_s.trim().parse::<i64>().ok()?,
                    qty_s.trim().parse::<i64>().ok()?,
                ))
            })
            .collect();
        self.apply_turnin_pairs(pairs);
    }

    fn apply_turnin_pairs(&mut self, pairs: impl IntoIterator<Item = (i64, i64)>) {
        let mut items_changed = false;
        let mut temp_changed = false;
        let mut house_changed = false;
        for (id, used) in pairs {
            if used <= 0 {
                continue;
            }
            // `Avatar.removeItemByID` looks in the house only for what your bags don't have.
            let in_bags = inv_cat::owned(&self.items, id).is_some()
                || inv_cat::owned(&self.temp_items, id).is_some();
            let house = (!in_bags).then_some((&mut self.house_items, &mut house_changed));
            for (bag, changed) in [
                (&mut self.items, &mut items_changed),
                (&mut self.temp_items, &mut temp_changed),
            ]
            .into_iter()
            .chain(house)
            {
                if let Some(pos) = bag.iter().position(|x| val_i64(x.get("ItemID")) == id) {
                    let left = val_i64(bag[pos].get("iQty")).saturating_sub(used);
                    if left <= 0 && id != inv_cat::KEPT_AT_ZERO {
                        bag.remove(pos);
                        *changed = true;
                    } else if let Some(obj) = bag[pos].as_object_mut() {
                        obj.insert("iQty".into(), json!(left.max(0)));
                        *changed = true;
                    }
                }
            }
        }
        if items_changed {
            self.rev_items += 1;
        }
        if temp_changed {
            self.rev_temp += 1;
        }
        if house_changed {
            self.rev_house += 1;
        }
    }

    /// `World.as` `questStates(ids)` (projects each loaded quest to its 5-field summary).
    pub fn quest_states(&self, ids: &[i64]) -> Value {
        let mut out = Map::new();
        for &id in ids {
            let key = id.to_string();
            let quest = self
                .quest_tree
                .get(&key)
                .map_or(Value::Null, |q| project_quest_summary(id, q));
            let in_progress = self.is_quest_in_progress(id);
            out.insert(
                key,
                json!({
                    "inProgress": in_progress,
                    "quest": quest,
                }),
            );
        }
        Value::Object(out)
    }

    pub fn is_quest_in_progress(&self, id: i64) -> bool {
        if self.accepted_quests.contains(&id) {
            return true;
        }
        matches!(
            self.quest_tree
                .get(&id.to_string())
                .and_then(|q| q.get("status"))
                .and_then(Value::as_str),
            Some("p" | "c")
        )
    }

    /// Whether the quest is loaded and accepted, and items it takes are missing.
    pub(crate) fn quest_lacks_items(&self, id: i64) -> bool {
        self.quest_tree
            .get(&id.to_string())
            .is_some_and(|q| val_str(q.get("status")) == "p")
    }

    /// Recomputes `questTree[id].status` (`"c"` when all turn-in requirements are met, else `"p"`)
    /// for every accepted/in-progress quest, matching AQW's `World.checkQuestComplete`.
    pub(super) fn refresh_quest_statuses(&mut self) {
        let mut changed = false;
        for (id_s, q) in &mut self.quest_tree {
            let id = id_s.parse::<i64>().unwrap_or(0);
            let cur_status = q.get("status").and_then(Value::as_str);
            let active = (id > 0 && self.accepted_quests.contains(&id))
                || matches!(cur_status, Some("p" | "c"));
            if !active {
                continue;
            }
            let met = match q.get("turnin").and_then(Value::as_array) {
                Some(turnins) if !turnins.is_empty() => turnins.iter().all(|req| {
                    let need = val_i64(req.get("iQty"));
                    if need <= 0 {
                        return true;
                    }
                    let item_id = val_i64(req.get("ItemID"));
                    let have = inv_cat::owned(&self.items, item_id)
                        .or_else(|| inv_cat::owned(&self.temp_items, item_id))
                        .or_else(|| inv_cat::owned(&self.house_items, item_id))
                        .map_or(0, |it| val_i64(it.get("iQty")));
                    have >= need
                }),
                _ => true,
            };
            let next_status = if met { "c" } else { "p" };
            if cur_status != Some(next_status)
                && let Some(obj) = q.as_object_mut()
            {
                obj.insert("status".into(), Value::String(next_status.into()));
                changed = true;
            }
        }
        if changed {
            self.rev_quests += 1;
        }
    }

    #[must_use]
    pub fn quest_value(&self, slot: i64) -> i64 {
        let Some((key, offset)) = quest_string_key_and_offset(slot) else {
            return 0;
        };
        let str_quests = val_str(self.my_obj_data.get(&key));
        inv_cat::quest_value(str_quests, offset as i64)
    }

    /// Reads bit `index` (`0..=31`) of achievement bitfield `field` on `myAvatar.objData`
    /// (`world.getAchievement(field, index)`).
    #[must_use]
    pub fn achievement(&self, field: &str, index: i64) -> i64 {
        if field.is_empty() || !(0..=31).contains(&index) {
            return 0;
        }
        let bits = val_i64(self.my_obj_data.get(field)) as u32;
        i64::from((bits >> (index as u32)) & 1)
    }

    /// Updates bit `index` (`0..=31`) of achievement bitfield `field` on `myAvatar.objData`
    /// from an inbound `setAchievement` packet.
    fn set_achievement(&mut self, field: &str, index: i64, value: i64) {
        if field.is_empty() || !(0..=31).contains(&index) {
            return;
        }
        let cur = val_i64(self.my_obj_data.get(field)) as u32;
        let mask = 1_u32 << (index as u32);
        let next = if value != 0 { cur | mask } else { cur & !mask };
        self.my_obj_data.insert(field.to_owned(), json!(next));
    }

    /// `world.maximumQuestTurnIns(questId)`: how often the bags cover `questTree[id].turnin`, up to
    /// 250; 0 when one of its items is equipped.
    // Turu: 1 for a quest that takes no items, where AQW's client answers -1.
    pub fn maximum_quest_turn_ins(&self, id: i64) -> i64 {
        let Some(turnins) = self
            .quest_tree
            .get(&id.to_string())
            .and_then(|q| q.get("turnin"))
            .and_then(Value::as_array)
        else {
            return 1;
        };
        if turnins.is_empty() {
            return 1;
        }
        let mut max_turns = i64::MAX;
        for req in turnins {
            let need = val_i64(req.get("iQty"));
            if need <= 0 {
                continue;
            }
            let item_id = val_i64(req.get("ItemID"));
            let item = inv_cat::owned(&self.items, item_id)
                .or_else(|| inv_cat::owned(&self.temp_items, item_id))
                .or_else(|| inv_cat::owned(&self.house_items, item_id));
            if item.is_some_and(|it| is_truthy_flag(it.get("bEquip"))) {
                return 0;
            }
            let have = item.map_or(0, |it| val_i64(it.get("iQty")).max(0));
            max_turns = max_turns.min(have / need);
        }
        if max_turns == i64::MAX {
            1
        } else {
            max_turns.min(MAX_QUEST_TURN_INS)
        }
    }
}

fn project_quest_summary(id: i64, value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return Value::Null;
    };
    let mut out = Map::new();
    let quest_id = obj
        .get("QuestID")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!(id));
    out.insert("QuestID".to_owned(), quest_id);
    for key in ["sName", "status", "bOnce", "sField"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

/// Maps a quest slot index to its `myAvatar.objData` string key (`strQuests`, `strQuests2`, ...)
/// and 0..100 character offset (100 slots per string, matching AQW `World.getQuestValue`).
fn quest_string_key_and_offset(slot: i64) -> Option<(String, usize)> {
    if slot < 0 {
        return None;
    }
    let chunk = slot / 100;
    let offset = (slot % 100) as usize;
    let key = if chunk == 0 {
        "strQuests".to_owned()
    } else {
        format!("strQuests{}", chunk + 1)
    };
    Some((key, offset))
}
