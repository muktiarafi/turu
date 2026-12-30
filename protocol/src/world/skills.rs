//! Skills and potions: whether one is ready, casting it, and what the server's answer undoes.

use super::auras::is_aura_live;
use super::inv_cat::{val_i64, val_str};
use super::{WorldState, opt_i64, val_f64};
use crate::wire;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// How long an equipped potion waits for its `seia` (`World.testAction`).
const POTION_LOCK_MS: i64 = 5_000;

/// The last `actID` before they start again at 0 (`World.actionIDLimit`).
const ACTION_ID_LIMIT: i64 = 250;

/// Skill range applied by `infiniteRange` / `modEnable("InfiniteRange")` (matches `Combat.as`).
pub const INFINITE_RANGE: i64 = 20_000;

/// On a skill beside the game's `skillLock`: when it is over, should the server not say so.
const SKILL_LOCK_END: &str = "skillLockEnd";

/// Skills' own ranges by slot; `None`: the skill had none.
pub(super) type SavedRanges = BTreeMap<usize, Option<Value>>;

fn save_ranges(skills: &[Value], saved: &mut SavedRanges) {
    for (slot, skill) in skills.iter().enumerate() {
        if skill.is_object() && val_i64(skill.get("range")) != INFINITE_RANGE {
            saved.insert(slot, skill.get("range").cloned());
        }
    }
}

fn restore_ranges(skills: &mut [Value], saved: &mut SavedRanges) {
    for (slot, range) in std::mem::take(saved) {
        let Some(skill) = skills.get_mut(slot).and_then(Value::as_object_mut) else {
            continue;
        };
        // Another range: it was set since.
        if val_i64(skill.get("range")) != INFINITE_RANGE {
            continue;
        }
        match range {
            Some(range) => skill.insert("range".into(), range),
            None => skill.remove("range"),
        };
    }
}

impl WorldState {
    /// `stu`: your stats, among them haste and the mana cost multiplier.
    pub(super) fn on_stu(&mut self, data: &Value) {
        if let Some(sta) = data.get("sta").and_then(Value::as_object) {
            if let Some(haste) = sta.get("$tha").or_else(|| sta.get("$HASTE")) {
                self.base_haste = val_f64(Some(haste)).unwrap_or(0.0);
            }
            if let Some(cmc) = sta.get("$cmc")
                && let Some(val) = val_f64(Some(cmc))
            {
                self.mana_cost_multiplier = val.clamp(0.0, 2.0);
            }
            let key = self.me_key();
            if !key.is_empty() {
                let leaf = self.uo_tree.entry(key).or_insert_with(|| json!({}));
                if let Some(obj) = leaf.as_object_mut() {
                    // Most `stu`s carry only the stats that changed.
                    match obj.get_mut("sta").and_then(Value::as_object_mut) {
                        Some(kept) => {
                            kept.extend(sta.iter().map(|(k, v)| (k.clone(), v.clone())));
                        }
                        None => {
                            obj.insert("sta".into(), Value::Object(sta.clone()));
                        }
                    }
                }
            }
        }
    }

    /// `seia`: what the potion you equipped does.
    pub(super) fn on_seia(&mut self, data: &Value, now_ms: i64) {
        self.potion_locked_at = None;
        if val_i64(data.get("iRes")) == 1
            && let Some(patch) = data.get("o").and_then(Value::as_object)
        {
            if self.active_skills.len() < 6 {
                self.active_skills.resize(6, Value::Null);
            }
            if !self.active_skills[5].is_object() {
                self.active_skills[5] = json!({ "ref": "i1", "ts": 0, "isOK": true });
            }
            let cooling = self.potion_cooldown(now_ms);
            if let Some(obj) = self.active_skills[5].as_object_mut() {
                obj.remove("tgtMax");
                obj.remove("tgtMin");
                obj.remove("auras");
                if let Some((ts, cd)) = &cooling {
                    obj.insert("ts".into(), json!(ts));
                    obj.insert("OldCD".into(), json!(cd));
                } else {
                    obj.insert("ts".into(), json!(0));
                    obj.remove("OldCD");
                }
                obj.insert("isOK".into(), json!(true));
                if patch.contains_key("range") {
                    self.active_ranges.remove(&5);
                }
                for (k, v) in patch {
                    if !matches!(k.as_str(), "nam" | "ref" | "desc" | "typ") {
                        obj.insert(k.clone(), v.clone());
                    }
                }
            }
            if cooling.is_none() {
                self.clear_skill_tracking(5);
            }
            self.keep_infinite_range();
        }
    }

    pub(super) fn apply_sact(&mut self, acts: &Value) {
        let cur_class = val_str(self.my_obj_data.get("strClassName")).to_owned();
        if !cur_class.is_empty() {
            self.last_class_name = cur_class;
        }
        if let Some(incoming) = acts.get("active").and_then(Value::as_array) {
            if self.active_skills.len() < 6 {
                self.active_skills.resize(6, Value::Null);
            }
            // A new class keeps the potion you have equipped, off cooldown.
            let has_potion = if let Some(potion) = self.active_skills[5].as_object_mut() {
                potion.insert("ts".into(), json!(0));
                potion.remove("OldCD");
                self.potion_locked_at = None;
                self.clear_skill_tracking(5);
                true
            } else {
                false
            };
            for (i, skill) in incoming.iter().enumerate() {
                let slot = if val_str(skill.get("ref")) == "i1" {
                    5
                } else {
                    i
                };
                if slot >= self.active_skills.len() {
                    continue;
                }
                if slot == 5 && has_potion {
                    continue;
                }
                let prev = &self.active_skills[slot];
                let same_skill = !prev.is_null()
                    && val_str(prev.get("ref")) == val_str(skill.get("ref"))
                    && val_str(prev.get("nam")) == val_str(skill.get("nam"));
                let prev_ts = if same_skill {
                    val_i64(prev.get("ts"))
                } else {
                    0
                };
                let mut next = skill.clone();
                if let Some(obj) = next.as_object_mut() {
                    obj.insert("ts".into(), json!(prev_ts));
                    obj.entry("isOK".to_owned()).or_insert_with(|| json!(true));
                    // The game keeps its own skills, locks and all, unless the class changed.
                    if same_skill {
                        for key in ["skillLock", SKILL_LOCK_END] {
                            if let Some(lock) = prev.get(key) {
                                obj.insert(key.into(), lock.clone());
                            }
                        }
                    }
                }
                self.active_skills[slot] = next;
                self.active_ranges.remove(&slot);
                if !same_skill {
                    self.clear_skill_tracking(slot);
                }
            }
        }
        if let Some(passive) = acts.get("passive").and_then(Value::as_array) {
            self.passive_skills = passive.clone();
            self.passive_ranges.clear();
        }
        self.keep_infinite_range();
    }

    /// Sets `"range": 20000` on every active and passive skill object (matches `Combat.as::infiniteRange`).
    pub fn apply_infinite_range(&mut self) {
        for skill in self
            .active_skills
            .iter_mut()
            .chain(self.passive_skills.iter_mut())
        {
            if let Some(obj) = skill.as_object_mut() {
                obj.insert("range".into(), json!(INFINITE_RANGE));
            }
        }
    }

    /// While the Infinite Range module is on: applies it, remembering the ranges it takes the
    /// place of for [`Self::end_infinite_range`].
    pub fn keep_infinite_range(&mut self) {
        if !self.enabled_mods.contains("InfiniteRange") {
            return;
        }
        save_ranges(&self.active_skills, &mut self.active_ranges);
        save_ranges(&self.passive_skills, &mut self.passive_ranges);
        self.apply_infinite_range();
    }

    /// The Infinite Range module turned off: the skills get their own ranges back (matches
    /// `Options.as`).
    pub fn end_infinite_range(&mut self) {
        restore_ranges(&mut self.active_skills, &mut self.active_ranges);
        restore_ranges(&mut self.passive_skills, &mut self.passive_ranges);
    }

    /// Puts `skill` in the potion's slot.
    pub fn set_potion_skill(&mut self, skill: Value) {
        if self.active_skills.len() < 6 {
            self.active_skills.resize(6, Value::Null);
        }
        self.active_skills[5] = skill;
        self.active_ranges.remove(&5);
    }

    /// Locks your skill called `name` (`skillLock`) until `until` at the latest, or unlocks it with
    /// `None`. You may have none of that name: a weapon special can be the locked skill as well.
    pub(super) fn set_skill_lock(&mut self, name: &str, until: Option<i64>) {
        if name.is_empty() {
            return;
        }
        for skill in &mut self.active_skills {
            if val_str(skill.get("nam")) == name
                && let Some(obj) = skill.as_object_mut()
            {
                obj.insert("skillLock".into(), json!(until.is_some()));
                obj.insert(SKILL_LOCK_END.into(), json!(until));
            }
        }
    }

    /// Unlocks the skills whose lock is over.
    // Turu: the game waits for the server's `aura-`, but there `skillLock` only dims the icon. Here
    // rotations skip a locked skill, and one whose `aura-` never came was skipped for good.
    pub(super) fn expire_skill_locks(&mut self, now_ms: i64) {
        for skill in &mut self.active_skills {
            if has_skill_lock(skill) && !is_skill_locked(skill, now_ms) {
                unlock_skill(skill);
            }
        }
    }

    /// Unlocks every skill.
    pub(super) fn unlock_skills(&mut self) {
        self.active_skills.iter_mut().for_each(unlock_skill);
    }

    /// Unlocks every skill while you are dead: a death ends the lock.
    // Turu: the game leaves this to the server's `aura-` too, which the guild's bots missed after a
    // wipe. No lock on a recording landed on a dead player (581), so this ends none too early.
    pub(super) fn unlock_skills_if_dead(&mut self) {
        if !self.active_skills.iter().any(has_skill_lock) {
            return;
        }
        let me = self.uo_tree.get(&self.me_key());
        if me.is_some_and(|leaf| opt_i64(leaf.get("intState")) == Some(0)) {
            self.unlock_skills();
        }
    }

    pub(super) fn clear_skills(&mut self) {
        self.active_skills.clear();
        self.passive_skills.clear();
        self.active_ranges.clear();
        self.passive_ranges.clear();
    }

    /// Processes a standalone `cmd: "sars"` packet or an element of `ct.sarsa`.
    /// Applies any embedded aura events in `"a"` and, when a non-auto skill cast by this player
    /// is rejected (`iRes == 0`), restores that slot's previous `ts` so long cooldowns aren't
    /// stuck locked locally.
    pub(super) fn apply_sars_entry(&mut self, entry: &Value, now_ms: i64) {
        if let Some(a_list) = entry.get("a").and_then(Value::as_array) {
            for ev in a_list {
                if ev.get("cmd").is_some() {
                    self.apply_aura_event(ev, now_ms);
                }
            }
        }
        if self.uid <= 0 {
            return;
        }
        let caster_uid = val_str(entry.get("cInf"))
            .strip_prefix("p:")
            .and_then(|s| s.parse::<i64>().ok());
        if caster_uid != Some(self.uid) {
            return;
        }
        let Some(act_id) = opt_i64(entry.get("actID")) else {
            return;
        };
        let Some(i_res) = opt_i64(entry.get("iRes")) else {
            return;
        };
        let Some(slot) = self
            .skill_act_ids
            .iter()
            .take(self.active_skills.len())
            .position(|&id| id == Some(act_id))
        else {
            return;
        };
        self.skill_act_ids[slot] = None;
        if self.last_skill_slot == Some(slot) {
            self.last_skill_slot = None;
            self.last_skill_prev_ts = None;
        }
        if i_res == 0
            && !Self::is_auto_skill(&self.active_skills[slot])
            && let Some(obj) = self.active_skills[slot].as_object_mut()
        {
            Self::refund_cooldown(obj, self.skill_prev_ts[slot]);
        }
    }

    /// Effective haste cooldown multiplier (`1.0 - clamp($tha, -1.0, 0.5)`, matching `Combat.as`).
    /// `$tha` from `stu` already includes active haste auras.
    pub fn haste_multiplier(&self) -> f64 {
        1.0 - self.base_haste.clamp(-1.0, 0.5)
    }

    /// Whether skill `slot` (0..=5) can be used right now: requires a live target, not stunned,
    /// unlocked, enough mana, and off the haste-scaled GCD & per-skill cooldown (matching
    /// `Combat.as` `canUseSkill`, which doesn't look at a potion's lock).
    pub fn can_use_skill(&self, slot: usize, now_ms: i64) -> bool {
        self.has_live_target()
            && self
                .active_skills
                .get(slot)
                .is_some_and(|skill| !is_skill_locked(skill, now_ms))
            && self.skill_usable(slot, now_ms)
    }

    /// What [`Self::can_use_skill`] and [`Self::use_skill`] both ask for.
    pub(super) fn skill_usable(&self, slot: usize, now_ms: i64) -> bool {
        let Some(skill) = self.active_skills.get(slot).filter(|v| !v.is_null()) else {
            return false;
        };
        if self.is_player_stunned(now_ms) || (slot == 5 && self.is_potion_locked(now_ms)) {
            return false;
        }
        // Turu: the game keeps what a player casts while the connection is down and sends it all
        // with the resume. A script casts many times a second, for up to two minutes.
        if self.link.is_down() {
            return false;
        }
        if skill.get("isOK").and_then(Value::as_bool) == Some(false)
            || skill.get("lock").and_then(Value::as_bool) == Some(true)
        {
            return false;
        }
        if !self.has_mana_for(skill) {
            return false;
        }
        self.skill_time_ready(skill, now_ms)
    }

    fn has_mana_for(&self, skill: &Value) -> bool {
        let base_mp = val_i64(skill.get("mp"));
        if base_mp <= 0 {
            return true;
        }
        let Some(cur_mp) = self
            .uo_tree
            .get(&self.me_key())
            .and_then(|l| l.get("intMP"))
            .map(|v| val_i64(Some(v)))
        else {
            return true;
        };
        let eff_mp = ((base_mp as f64) * self.mana_cost_multiplier).round() as i64;
        cur_mp >= eff_mp
    }

    /// Whether an active stun/petrify/paralyze/disable aura (`cat`, as `World.auraCatOf` reads it) is currently locking the player's skills (e.g. Ultra Speaker's `Stasis`).
    pub(super) fn is_player_stunned(&self, now_ms: i64) -> bool {
        let Some(auras) = self.player_auras.get(&self.me_key()) else {
            return false;
        };
        auras.iter().any(|a| {
            let mut cat = val_str(a.get("cat")).to_lowercase();
            cat.retain(|c| !c.is_whitespace());
            if !matches!(
                cat.as_str(),
                "stun" | "stone" | "paralyze" | "disable" | "disabled" | "freeze"
            ) {
                return false;
            }
            let dur = a.get("dur").and_then(Value::as_f64).unwrap_or(0.0);
            let ts = val_i64(a.get("ts"));
            dur <= 0.0 || ts <= 0 || ts.saturating_add((dur * 1000.0) as i64) > now_ms
        })
    }

    fn is_auto_skill(skill: &Value) -> bool {
        val_str(skill.get("ref")) == "aa"
            || skill.get("auto").and_then(Value::as_bool) == Some(true)
    }

    /// The global cooldown between two non-auto skills, scaled by haste: 1500 ms at none, 750 ms at
    /// the 50% cap, 3000 ms at -100%. AQW's client sets `world.GCD = Math.round(haste multiplier * world.GCDO)` on
    /// every `stu`, so `Combat.as` compares against an already scaled `world.GCD`.
    #[must_use]
    pub fn effective_gcd_ms(&self) -> i64 {
        ((self.gcd_ms as f64) * self.haste_multiplier()).round() as i64
    }

    /// Whether `cd_ms` from `ts` is still running at `now_ms`. A `ts` of 0 (never stamped) or one
    /// in the future (the wall clock went back) doesn't count.
    fn is_cooling_down(ts: i64, cd_ms: i64, now_ms: i64) -> bool {
        ts > 0 && now_ms >= ts && now_ms - ts < cd_ms
    }

    fn skill_time_ready(&self, skill: &Value, now_ms: i64) -> bool {
        let is_auto = Self::is_auto_skill(skill);
        if !is_auto {
            let gcd = self.effective_gcd_ms();
            if Self::is_cooling_down(self.gcd_ts, gcd, now_ms)
                || Self::is_cooling_down(self.slow_down_ts, gcd.max(self.gcd_ms), now_ms)
            {
                return false;
            }
        }
        !self.skill_cooling_down(skill, now_ms)
    }

    /// The skill's own cooldown before haste: `OldCD` is that of the potion last used, while the
    /// slot already holds the next one.
    fn base_cooldown(skill: &Value) -> i64 {
        val_i64(skill.get("OldCD").or_else(|| skill.get("cd")))
    }

    fn skill_cooling_down(&self, skill: &Value, now_ms: i64) -> bool {
        let cd = ((Self::base_cooldown(skill) as f64) * self.haste_multiplier()).round() as i64;
        Self::is_cooling_down(val_i64(skill.get("ts")), cd, now_ms)
    }

    /// Undoes the last cast in `skill`, whose cast before it was at `prev_ts`. After another potion
    /// was equipped (`OldCD`) the slot is ready: neither cast was of this one.
    fn refund_cooldown(skill: &mut Map<String, Value>, prev_ts: i64) {
        let swapped = skill.remove("OldCD").is_some();
        skill.insert("ts".into(), json!(if swapped { 0 } else { prev_ts }));
    }

    /// Holds the potion slot back until the server says what the potion just equipped does, or for
    /// [`POTION_LOCK_MS`]: until then its target and cooldown are guesses.
    pub fn lock_potion(&mut self, now_ms: i64) {
        self.potion_locked_at = Some(now_ms);
    }

    /// `world.lockdownPots`: as in AQW, five seconds without an answer end it at the next cast.
    pub fn potion_locked(&self) -> bool {
        self.potion_locked_at.is_some()
    }

    pub(super) fn is_potion_locked(&self, now_ms: i64) -> bool {
        // An answer that a lost connection held up may still come.
        self.potion_locked_at.is_some_and(|at| {
            (0..=POTION_LOCK_MS).contains(&now_ms.saturating_sub(at))
                || self.link.is_unsettled(now_ms)
        })
    }

    /// When the potion slot was last used and that potion's cooldown, while it still runs:
    /// equipping a potion doesn't end it.
    pub fn potion_cooldown(&self, now_ms: i64) -> Option<(i64, i64)> {
        let potion = self.active_skills.get(5)?;
        self.skill_cooling_down(potion, now_ms)
            .then(|| (val_i64(potion.get("ts")), Self::base_cooldown(potion)))
    }

    /// How many targets `skill` hits (`World.getRealTgtMax`): `tgtMax`, 1 without one, or
    /// `toggleAoeLimit` while you have the `toggleAoe` aura.
    fn max_targets(&self, skill: &Value, now_ms: i64) -> usize {
        let toggle = val_str(skill.get("toggleAoe"));
        let toggled = !toggle.is_empty()
            && self.player_auras.get(&self.me_key()).is_some_and(|auras| {
                auras
                    .iter()
                    .any(|a| val_str(a.get("nam")) == toggle && is_aura_live(a, now_ms))
            });
        toggled
            .then(|| opt_i64(skill.get("toggleAoeLimit")))
            .flatten()
            .or_else(|| opt_i64(skill.get("tgtMax")))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0)
            .unwrap_or(1)
    }

    /// Attempts to cast skill `slot`, returning the `%xt%zm%gar%...%` packet if ready.
    ///
    /// Unlike [`Self::can_use_skill`], self (`tgt == "s"`) and friendly (`tgt == "f"`) skills may
    /// be cast directly without a live target (matching `Combat.as` `useSkill` / `attackWithoutTarget`).
    /// Nor does it look at `skillLock`: the game sends a locked skill too, and the server refuses it.
    pub fn use_skill(&mut self, slot: usize, now_ms: i64) -> Option<String> {
        if slot == 5 && !self.is_potion_locked(now_ms) {
            self.potion_locked_at = None;
        }
        if !self.skill_usable(slot, now_ms) {
            return None;
        }
        let tgt = val_str(self.active_skills[slot].get("tgt"));
        if !matches!(tgt, "s" | "f") && !self.has_live_target() {
            return None;
        }
        let skill_ref = val_str(self.active_skills[slot].get("ref")).to_owned();
        if skill_ref.is_empty() {
            return None;
        }
        // The one aimed at first, then the lowest HP (`World.testAction`).
        let max_targets = self.max_targets(&self.active_skills[slot], now_ms);
        let spec = match tgt {
            "s" => format!("{skill_ref}>p:{}", self.uid),
            "f" => {
                let me = self.me_key();
                let allies: Vec<(i64, i64)> = self
                    .uo_tree
                    .iter()
                    .filter_map(|(name, leaf)| {
                        let (uid, here) = if *name == me {
                            (self.uid, true)
                        } else {
                            let cell = val_str(leaf.get("strFrame"));
                            let here = cell.eq_ignore_ascii_case(&self.str_frame);
                            (val_i64(leaf.get("entID")), here)
                        };
                        let alive = opt_i64(leaf.get("intState")) != Some(0);
                        let hp = opt_i64(leaf.get("intHP")).unwrap_or(i64::MAX);
                        (uid > 0 && here && alive).then_some((hp, uid))
                    })
                    .collect();
                let aimed = self
                    .target_player_uid
                    .filter(|uid| allies.iter().any(|(_, ally)| ally == uid))
                    .or_else(|| (self.uid > 0).then_some(self.uid))?;
                aim_first(aimed, allies, max_targets)
                    .into_iter()
                    .map(|uid| format!("{skill_ref}>p:{uid}"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
            _ => {
                if let Some(aimed) = self.target_mon_map_id {
                    let mut others: Vec<(i64, i64)> = Vec::new();
                    if max_targets > 1 {
                        for m in &self.monsters {
                            let id = val_i64(m.get("MonMapID"));
                            if id <= 0
                                || id == aimed
                                || !val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame)
                            {
                                continue;
                            }
                            let leaf = self.mon_tree.get(&id);
                            let hp = leaf.map_or(i64::MAX, |leaf| val_i64(leaf.get("intHP")));
                            let state = leaf.and_then(|leaf| opt_i64(leaf.get("intState")));
                            if hp > 0 && state != Some(0) {
                                others.push((hp, id));
                            }
                        }
                    }
                    aim_first(aimed, others, max_targets)
                        .into_iter()
                        .map(|id| format!("{skill_ref}>m:{id}"))
                        .collect::<Vec<_>>()
                        .join(",")
                } else {
                    let uid = self.target_player_uid?;
                    format!("{skill_ref}>p:{uid}")
                }
            }
        };
        if slot <= 4 && !matches!(tgt, "s" | "f") {
            self.auto_attacking = true;
        }
        let act_id = self.action_id;
        self.action_id = if act_id >= ACTION_ID_LIMIT {
            0
        } else {
            act_id + 1
        };
        let is_auto = Self::is_auto_skill(&self.active_skills[slot]);
        // With an `OldCD`, `ts` is the last potion's: this one has no earlier cast.
        let prev_ts = if self.active_skills[slot].get("OldCD").is_some() {
            0
        } else {
            val_i64(self.active_skills[slot].get("ts"))
        };
        if let Some(obj) = self.active_skills[slot].as_object_mut() {
            obj.insert("ts".into(), json!(now_ms));
            obj.insert("actID".into(), json!(act_id));
            obj.remove("OldCD");
        }
        if slot < 6 {
            for tracked in &mut self.skill_act_ids {
                if *tracked == Some(act_id) {
                    *tracked = None;
                }
            }
            self.skill_act_ids[slot] = Some(act_id);
            self.skill_prev_ts[slot] = prev_ts;
        }
        if !is_auto {
            self.gcd_ts = now_ms;
            self.last_skill_slot = Some(slot);
            self.last_skill_prev_ts = Some(prev_ts);
        }
        let act_s = act_id.to_string();
        if skill_ref == "i1" {
            let s_arg1 = val_str(self.active_skills[slot].get("sArg1")).to_owned();
            if !s_arg1.is_empty() {
                return Some(wire::xt(
                    "gar",
                    &[act_s.as_str(), spec.as_str(), s_arg1.as_str(), "wvz"],
                    1,
                ));
            }
        }
        Some(wire::xt("gar", &[act_s.as_str(), spec.as_str(), "wvz"], 1))
    }

    /// Clears pending `actID` / previous-`ts` / `last_skill_slot` tracking for `slot` when
    /// that slot's skill object is replaced (`sAct`, `seia`, or `world.equipUseableItem`).
    pub fn clear_skill_tracking(&mut self, slot: usize) {
        if slot < 6 {
            self.skill_act_ids[slot] = None;
            self.skill_prev_ts[slot] = 0;
        }
        if self.last_skill_slot == Some(slot) {
            self.last_skill_slot = None;
            self.last_skill_prev_ts = None;
        }
    }

    /// Handles a server `"Please slow down"` rate-limit warning at `now_ms`.
    ///
    /// Refunds the most recent non-auto skill's per-skill cooldown so a rejected long-cooldown
    /// skill isn't locked out, while stamping `slow_down_ts` and any auto-attack's `ts` with
    /// `now_ms` so the client backs off for a full cooldown instead of immediately re-spamming
    /// the server and triggering a `logoutWarning` spam kick. Stamping `slow_down_ts` even when no
    /// recent skill was recorded is intentional: AQW's slow-down bucket is shared across actions,
    /// so casting into a fresh non-skill slow-down warning can still trigger a spam kick.
    // Turu: at least 1500 ms whatever the haste, so it also covers a haste aura that has just run out,
    // when the server already wants a longer gap than our last `stu` says.
    pub fn refund_last_skill(&mut self, now_ms: i64) {
        self.slow_down_ts = now_ms;
        if let (Some(slot), Some(prev_ts)) =
            (self.last_skill_slot.take(), self.last_skill_prev_ts.take())
            && let Some(skill) = self.active_skills.get_mut(slot)
            && !Self::is_auto_skill(skill)
            && let Some(obj) = skill.as_object_mut()
        {
            Self::refund_cooldown(obj, prev_ts);
            if slot < 6 {
                self.skill_act_ids[slot] = None;
            }
        }
        for skill in &mut self.active_skills {
            if Self::is_auto_skill(skill)
                && let Some(obj) = skill.as_object_mut()
            {
                obj.insert("ts".into(), json!(now_ms));
            }
        }
    }

    /// Periodic client auto-attack tick (`aa`, slot 0) while `auto_attacking` and targeting a
    /// live enemy, matching AQW's client-side auto-attack timer.
    pub fn tick_auto_attack(&mut self, now_ms: i64) -> Option<String> {
        self.expire_skill_locks(now_ms);
        if !self.connected || !self.auto_attacking {
            return None;
        }
        let alive = self
            .uo_tree
            .get(&self.me_key())
            .is_none_or(|l| val_i64(l.get("intHP")) > 0 && val_i64(l.get("intState")) != 0);
        if !alive || !self.has_live_target() {
            self.auto_attacking = false;
            return None;
        }
        self.use_skill(0, now_ms)
    }
}

fn has_skill_lock(skill: &Value) -> bool {
    skill.get("skillLock").and_then(Value::as_bool) == Some(true)
}

/// Whether a `Skill Locked` aura still bars the skill.
fn is_skill_locked(skill: &Value, now_ms: i64) -> bool {
    has_skill_lock(skill) && opt_i64(skill.get(SKILL_LOCK_END)).is_none_or(|end| end >= now_ms)
}

fn unlock_skill(skill: &mut Value) {
    if let Some(obj) = skill.as_object_mut() {
        obj.remove("skillLock");
        obj.remove(SKILL_LOCK_END);
    }
}

/// The IDs a skill hits: `aimed`, then `others` (`(HP, ID)`) from the lowest HP, up to `max`.
fn aim_first(aimed: i64, mut others: Vec<(i64, i64)>, max: usize) -> Vec<i64> {
    others.sort_unstable();
    let mut ids = vec![aimed];
    for (_, id) in others {
        if ids.len() >= max {
            break;
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}
