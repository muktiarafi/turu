//! The map's monsters, what you have targeted, and the aggro tick's targets.

use super::inv_cat::{val_i64, val_str};
use super::{WorldState, opt_i64, parse_scalar};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Maximum distinct `MonMapID`s included in a single `aggroMon` packet.
pub const MAX_AGGRO_TARGETS: usize = 30;

const TARGET_SUMMARY_KEYS: [&str; 9] = [
    "MonID",
    "MonMapID",
    "strMonName",
    "sRace",
    "strFrame",
    "intHP",
    "intHPMax",
    "intState",
    "iLvl",
];

impl WorldState {
    /// `mtls` as text: one monster's changed fields, `key:value,...`.
    pub(super) fn on_mtls_xt(&mut self, args: &[String]) {
        if let (Some(id_s), Some(csv)) = (args.first(), args.get(1))
            && let Ok(mon_map_id) = id_s.parse::<i64>()
        {
            let mut pairs = Map::new();
            for pair in csv.split(',') {
                if let Some((k, v)) = pair.split_once(':')
                    && !k.is_empty()
                {
                    pairs.insert(k.to_owned(), parse_scalar(v));
                }
            }
            self.apply_mon_leaf_update(mon_map_id, &pairs);
        }
    }

    /// `respawnMon`: a monster is back at full HP.
    pub(super) fn on_respawn_mon(&mut self, args: &[String]) {
        if let Some(id) = args.first().and_then(|s| s.parse::<i64>().ok()) {
            if let Some(leaf) = self.mon_tree.get_mut(&id).and_then(Value::as_object_mut) {
                let max_hp = val_i64(leaf.get("intHPMax"));
                leaf.insert("intHP".into(), json!(max_hp));
                leaf.insert("intState".into(), json!(1));
            }
            self.mon_auras.remove(&id);
            self.mon_hud_auras.remove(&id);
        }
    }

    /// `spcs`: a monster turns into another one.
    pub(super) fn on_spcs(&mut self, args: &[String]) {
        if let (Some(map_id), Some(new_mon_id)) = (
            args.first().and_then(|s| s.parse::<i64>().ok()),
            args.get(1).and_then(|s| s.parse::<i64>().ok()),
        ) {
            let def = self.mon_def.get(&new_mon_id).cloned();
            if let Some(mon) = self
                .monsters
                .iter_mut()
                .find(|m| val_i64(m.get("MonMapID")) == map_id)
                && let Some(obj) = mon.as_object_mut()
            {
                obj.insert("MonID".into(), json!(new_mon_id));
                if let Some(ref d) = def {
                    for field in ["strMonName", "intLevel", "sRace", "intHPMax"] {
                        if let Some(v) = d.get(field) {
                            obj.insert(field.into(), v.clone());
                        }
                    }
                }
            }
            if let Some(leaf) = self
                .mon_tree
                .get_mut(&map_id)
                .and_then(Value::as_object_mut)
            {
                if let Some(ref d) = def
                    && let Some(max_hp) = d.get("intHPMax")
                {
                    leaf.insert("intHPMax".into(), max_hp.clone());
                }
                leaf.insert("intHP".into(), json!(0));
                leaf.insert("intState".into(), json!(0));
            }
            self.mon_auras.remove(&map_id);
            self.mon_hud_auras.remove(&map_id);
            if self.target_mon_map_id == Some(map_id) {
                self.target_mon_map_id = None;
            }
        }
    }

    /// `mtls` as JSON: one monster's changed fields.
    pub(super) fn on_mtls_json(&mut self, data: &Value) {
        let mon_map_id = val_i64(data.get("id"));
        if mon_map_id > 0
            && let Some(patch) = data.get("o").and_then(Value::as_object)
        {
            self.apply_mon_leaf_update(mon_map_id, patch);
        }
    }

    /// The monsters of the map you joined: `mondef`, `monBranch` and `monmap`.
    pub(super) fn load_map_monsters(&mut self, data: &Value, now_ms: i64) {
        if let Some(defs) = data.get("mondef").and_then(Value::as_array) {
            for d in defs {
                let id = val_i64(d.get("MonID"));
                if id > 0 {
                    self.mon_def.insert(id, d.clone());
                }
            }
        }
        let mut branch_by_map_id: BTreeMap<i64, Value> = BTreeMap::new();
        if let Some(branches) = data.get("monBranch").and_then(Value::as_array) {
            for b in branches {
                let mid = val_i64(b.get("MonMapID"));
                if mid > 0 {
                    branch_by_map_id.insert(mid, b.clone());
                }
            }
        }
        if let Some(monmap) = data.get("monmap").and_then(Value::as_array) {
            for m in monmap {
                let map_id = val_i64(m.get("MonMapID"));
                let mon_id = val_i64(m.get("MonID"));
                let mut merged = Map::new();
                if let Some(def) = self.mon_def.get(&mon_id).and_then(Value::as_object) {
                    for (k, v) in def {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                if let Some(obj) = m.as_object() {
                    for (k, v) in obj {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                let mut leaf = Map::new();
                leaf.insert("MonMapID".into(), json!(map_id));
                let max_hp = val_i64(merged.get("intHPMax"));
                let hp = merged
                    .get("intHP")
                    .map(|v| val_i64(Some(v)))
                    .unwrap_or(max_hp);
                leaf.insert("intHP".into(), json!(hp));
                leaf.insert("intHPMax".into(), json!(max_hp));
                leaf.insert(
                    "intState".into(),
                    json!(
                        merged
                            .get("intState")
                            .map(|v| val_i64(Some(v)))
                            .unwrap_or(1)
                    ),
                );
                if let Some(br) = branch_by_map_id.get(&map_id).and_then(Value::as_object) {
                    for (k, v) in br {
                        leaf.insert(k.clone(), v.clone());
                    }
                }
                if let Some(au) = leaf.remove("au") {
                    let hud = self.seed_hud_auras(&au, now_ms);
                    self.mon_hud_auras.insert(map_id, hud);
                }
                self.mon_tree.insert(map_id, Value::Object(leaf));
                self.monsters.push(Value::Object(merged));
            }
        }
    }

    pub(super) fn apply_mon_leaf_update(&mut self, mon_map_id: i64, patch: &Map<String, Value>) {
        let entry = self
            .mon_tree
            .entry(mon_map_id)
            .or_insert_with(|| json!({ "MonMapID": mon_map_id }));
        let mut dead = false;
        if let Some(obj) = entry.as_object_mut() {
            for (k, v) in patch {
                if v.is_null() {
                    continue;
                }
                if matches!(k.as_str(), "intHP" | "intState") {
                    if let Some(n) = opt_i64(Some(v)) {
                        obj.insert(k.clone(), json!(n));
                    }
                    continue;
                }
                obj.insert(k.clone(), v.clone());
            }
            if opt_i64(obj.get("intHP")).is_some_and(|hp| hp <= 0)
                || opt_i64(obj.get("intState")) == Some(0)
            {
                dead = true;
            }
        }
        if dead && self.target_mon_map_id == Some(mon_map_id) {
            self.target_mon_map_id = None;
            self.auto_attacking = false;
        }
        if dead || opt_i64(patch.get("intState")).is_some_and(|s| s != 2) {
            self.mon_auras.remove(&mon_map_id);
            self.mon_hud_auras.remove(&mon_map_id);
        }
    }

    /// `World.setTarget(null)`.
    pub fn clear_target(&mut self) {
        self.target_mon_map_id = None;
        self.target_player_uid = None;
        self.auto_attacking = false;
    }

    pub fn has_live_target(&self) -> bool {
        if let Some(mid) = self.target_mon_map_id {
            return self
                .mon_tree
                .get(&mid)
                .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        }
        if let Some(uid) = self.target_player_uid {
            return self
                .username_for_uid(uid)
                .and_then(|k| self.uo_tree.get(&k))
                .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        }
        false
    }

    pub fn monster_json(&self, mon: &Value) -> Value {
        let mut out = mon.as_object().cloned().unwrap_or_default();
        let mid = val_i64(out.get("MonMapID"));
        if let Some(leaf) = self.mon_tree.get(&mid).and_then(Value::as_object) {
            for field in ["intHP", "intHPMax", "intState"] {
                if let Some(v) = leaf.get(field) {
                    out.insert(field.into(), v.clone());
                }
            }
        }
        Value::Object(out)
    }

    /// Returns whether either `AggroMonsters` or `AggroAllMonsters` is currently enabled.
    #[must_use]
    pub fn is_aggro_enabled(&self) -> bool {
        self.enabled_mods.contains("AggroAllMonsters")
            || self.enabled_mods.contains("AggroMonsters")
    }

    /// Dynamically evaluates live `aggroMon` targets `(cur_room, mon_map_ids)` for the 250 ms
    /// aggro tick (matching `Options.as::onAggro` / `aggroAll` / `playing`).
    ///
    /// Returns `None` when aggro is disabled, disconnected, loading a map, dead (`intState <= 0`),
    /// or no matching monsters exist.
    #[must_use]
    pub fn live_aggro_targets(&self) -> Option<(i64, Vec<i64>)> {
        match self.poll_aggro() {
            crate::socket::AggroPoll::Targets { room, mon_map_ids } => Some((room, mon_map_ids)),
            crate::socket::AggroPoll::Disabled | crate::socket::AggroPoll::Idle => None,
        }
    }

    /// Evaluates the 250 ms aggro tick state, distinguishing `Disabled` (mods off, stop polling)
    /// from `Idle` (mods on, temporarily suppressed by death/map load/empty cell) and `Targets`.
    #[must_use]
    pub fn poll_aggro(&self) -> crate::socket::AggroPoll {
        let aggro_all = self.enabled_mods.contains("AggroAllMonsters");
        let aggro_cell = self.enabled_mods.contains("AggroMonsters");
        if !aggro_all && !aggro_cell {
            return crate::socket::AggroPoll::Disabled;
        }
        if !self.connected || self.map_load_in_progress || self.cur_room <= 0 {
            return crate::socket::AggroPoll::Idle;
        }
        let alive = self
            .uo_tree
            .get(&self.me_key())
            .is_some_and(|leaf| val_i64(leaf.get("intState")) > 0);
        if !alive {
            return crate::socket::AggroPoll::Idle;
        }

        let mut ids = Vec::new();
        for mon in &self.monsters {
            if ids.len() >= MAX_AGGRO_TARGETS {
                break;
            }
            if !aggro_all && !val_str(mon.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) {
                continue;
            }
            let id = val_i64(mon.get("MonMapID"));
            if id > 0 && !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            crate::socket::AggroPoll::Idle
        } else {
            crate::socket::AggroPoll::Targets {
                room: self.cur_room,
                mon_map_ids: ids,
            }
        }
    }

    pub fn available_monsters(&self) -> Vec<Value> {
        self.monsters
            .iter()
            .filter(|m| val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame))
            .map(|m| self.monster_json(m))
            .collect()
    }

    pub fn all_monsters(&self) -> Vec<Value> {
        self.monsters.iter().map(|m| self.monster_json(m)).collect()
    }

    pub fn target_monster(&mut self) -> Value {
        let Some(mid) = self.target_mon_map_id else {
            return json!({});
        };
        let alive = self
            .mon_tree
            .get(&mid)
            .is_some_and(|leaf| val_i64(leaf.get("intHP")) > 0);
        if !alive {
            self.target_mon_map_id = None;
            return json!({});
        }
        self.monsters
            .iter()
            .find(|m| val_i64(m.get("MonMapID")) == mid)
            .map(|m| self.monster_json(m))
            .unwrap_or_else(|| json!({}))
    }

    /// Selects best matching monster in current cell: alive first, lowest HP, lowest `MonMapID`.
    pub fn attack_monster<F: Fn(&Value) -> bool>(&mut self, matcher: F) -> bool {
        let best = self
            .monsters
            .iter()
            .filter(|m| {
                val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) && matcher(m)
            })
            .map(|m| {
                let mid = val_i64(m.get("MonMapID"));
                let hp = self
                    .mon_tree
                    .get(&mid)
                    .map_or(0, |l| val_i64(l.get("intHP")));
                (hp > 0, hp, mid)
            })
            .min_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let Some((alive, _hp, mid)) = best else {
            return false;
        };
        self.target_mon_map_id = Some(mid);
        self.target_player_uid = None;
        self.auto_attacking = alive;
        true
    }

    pub fn attack_player(&mut self, name: &str) -> bool {
        let key = name.to_lowercase();
        let Some(leaf) = self.uo_tree.get(&key) else {
            return false;
        };
        if !val_str(leaf.get("strFrame")).eq_ignore_ascii_case(&self.str_frame) {
            return false;
        }
        let uid = val_i64(leaf.get("entID"));
        if uid <= 0 {
            return false;
        }
        self.target_player_uid = Some(uid);
        self.target_mon_map_id = None;
        self.auto_attacking = true;
        true
    }
}

pub(super) fn project_target_summary(value: &Value) -> Value {
    let Some(obj) = value.as_object().filter(|o| !o.is_empty()) else {
        return Value::Null;
    };
    let mut out = Map::new();
    for key in TARGET_SUMMARY_KEYS {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if out.is_empty() {
        Value::Null
    } else {
        Value::Object(out)
    }
}
