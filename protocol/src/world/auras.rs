//! Auras on players and monsters, raw (`leaf.auras`) and as the HUD shows them (`leaf.hudAuras`).

use super::inv_cat::{is_truthy_flag, val_i64, val_str};
use super::{WorldState, opt_i64, val_f64};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Bars one of a player's skills, the one its `val` names, for 45 s (Binky, Mechabinky & Raxborg
/// 2.0). Its message names the skill just cast instead.
const SKILL_LOCKED: &str = "Skill Locked";
/// How long it lasts, should the aura not say.
const SKILL_LOCK_SECS: f64 = 45.0;

/// An AQW 5.0 HUD aura entry (`leaf.hudAuras[name]`), used by `GetAuraSnapshots` / `getAuraStacks`.
#[derive(Debug, Clone, PartialEq)]
pub struct HudAura {
    pub name: String,
    pub stacks: i64,
    pub dur: f64,
    pub end_ms: i64,
    pub persist: bool,
    pub icon: String,
    pub desc: String,
    pub seq: u64,
}

enum AuraTarget {
    Player(String),
    Monster(i64),
}

impl WorldState {
    /// `auSnap`: the auras of a player who came into view.
    pub(super) fn on_au_snap(&mut self, data: &Value, now_ms: i64) {
        // The auras a player already had when they came into view.
        let key = val_str(data.get("unm")).to_lowercase();
        if let Some(au) = data.get("au").filter(|au| au.is_array())
            && self.uo_tree.contains_key(&key)
        {
            let hud = self.seed_hud_auras(au, now_ms);
            self.player_hud_auras.insert(key, hud);
        }
    }

    pub(super) fn apply_aura_event(&mut self, ev: &Value, now_ms: i64) {
        let cmd = val_str(ev.get("cmd"));
        if cmd == "clearAuras" {
            self.clear_self_non_persistent_auras();
            return;
        }
        // `aura*` is only AQW's `"* IMMUNE *"` floating combat text (`World/showAuraChange`);
        // it never adds, stacks, or removes any aura.
        if cmd == "aura*" {
            return;
        }
        let target_spec = val_str(ev.get("tInf"));
        // `tInf` can be comma-separated for AoE auras: `"p:42,p:43"` or `"m:1,m:2"`.
        let mut targets = Vec::new();
        for part in target_spec.split(',') {
            let part = part.trim();
            if let Some(rest) = part.strip_prefix("p:")
                && let Ok(uid) = rest.parse::<i64>()
                && uid > 0
                && let Some(name) = self.username_for_uid(uid)
            {
                targets.push(AuraTarget::Player(name));
            } else if let Some(rest) = part.strip_prefix("m:")
                && let Ok(mid) = rest.parse::<i64>()
            {
                targets.push(AuraTarget::Monster(mid));
            }
        }
        if targets.is_empty() {
            return;
        }

        for target in &targets {
            let aura_list: Vec<&Value> =
                if let Some(arr) = ev.get("auras").and_then(Value::as_array) {
                    arr.iter().collect()
                } else if let Some(single) = ev.get("aura") {
                    vec![single]
                } else {
                    continue;
                };

            for aura in aura_list {
                let name = val_str(aura.get("nam")).to_owned();
                if name.is_empty() {
                    continue;
                }
                match cmd {
                    "aura-" | "aura--" => {
                        if let Some(stk) = opt_i64(aura.get("stk")).filter(|&s| s > 0) {
                            self.update_aura_stacks(target, &name, stk, aura.get("dur"), now_ms);
                        } else {
                            self.remove_aura(target, &name);
                            self.sync_skill_lock(target, aura, None);
                        }
                    }
                    "aura=" => {
                        if let Some(stk) = opt_i64(aura.get("stk")) {
                            self.update_aura_stacks(target, &name, stk.max(1), None, now_ms);
                        }
                    }
                    // `aura+p` (class passives) goes to `leaf.passives` in `Game4000r10.swf`,
                    // never `leaf.auras` or `leaf.hudAuras`, and `Auras.as` ignores `passives`.
                    "aura+" | "aura++" => {
                        // Mirror AQW's `World/hudAuraSync`: ignore auras landing on a dead
                        // monster (`intState == 0` or `intHP <= 0`, e.g. on a killing blow in
                        // the same `ct`).
                        if let AuraTarget::Monster(mid) = target
                            && self.mon_tree.get(mid).is_some_and(|m| {
                                opt_i64(m.get("intState")) == Some(0)
                                    || opt_i64(m.get("intHP")).is_some_and(|hp| hp <= 0)
                            })
                        {
                            continue;
                        }
                        self.upsert_aura(target, aura, now_ms);
                        let dur = val_f64(aura.get("dur"))
                            .filter(|&dur| dur > 0.0)
                            .unwrap_or(SKILL_LOCK_SECS);
                        self.sync_skill_lock(target, aura, Some(aura_end_ms(now_ms, dur)));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Mirrors AQW's `clearAuras` handler: drops non-persistent auras on `myAvatar`.
    pub(super) fn clear_self_non_persistent_auras(&mut self) {
        let me = self.username.to_lowercase();
        if me.is_empty() {
            return;
        }
        if let Some(list) = self.player_auras.get_mut(&me) {
            list.retain(|a| is_truthy_flag(a.get("persist")));
        }
        if let Some(hud) = self.player_hud_auras.get_mut(&me) {
            hud.retain(|_, a| a.persist);
        }
        self.unlock_skills();
    }

    /// A `Skill Locked` aura locks a skill of yours until the server takes it off: 45 s after the
    /// last hit that renewed it, or when you die. It lasts across maps. Should the server's `aura-`
    /// not come, it ends with the aura ([`Self::expire_skill_locks`]).
    // Turu: the game (`World/showAuraChange`) doesn't look whose aura it is, so another player's
    // locks your skill of the same name too.
    fn sync_skill_lock(&mut self, target: &AuraTarget, aura: &Value, until: Option<i64>) {
        if val_str(aura.get("nam")) == SKILL_LOCKED
            && matches!(target, AuraTarget::Player(name) if *name == self.me_key())
        {
            self.set_skill_lock(val_str(aura.get("val")), until);
        }
    }

    /// Updates an existing aura's stack count (and optional remaining duration) in both
    /// `hudAuras` and raw `leaf.auras` for `aura=` and partial-stack `aura-`/`aura--`, matching
    /// AQW's `World/hudAuraSync` while keeping raw `is_aura_live` in sync.
    fn update_aura_stacks(
        &mut self,
        target: &AuraTarget,
        name: &str,
        stacks: i64,
        dur: Option<&Value>,
        now_ms: i64,
    ) {
        let stacks = stacks.max(1);
        let dur_sec = dur
            .and_then(|v| val_f64(Some(v)))
            .filter(|&d| d.is_finite() && d > 0.0);
        let name_key = name.to_lowercase();
        let hud_map = match target {
            AuraTarget::Player(k) => self.player_hud_auras.get_mut(k),
            AuraTarget::Monster(id) => self.mon_hud_auras.get_mut(id),
        };
        let mut refreshed_timed = false;
        if let Some(existing) = hud_map.and_then(|m| m.get_mut(&name_key)) {
            existing.stacks = stacks;
            if let Some(dur_sec) = dur_sec
                && existing.end_ms > 0
            {
                existing.end_ms = now_ms.saturating_add((dur_sec * 1000.0) as i64);
                if existing.dur < dur_sec {
                    existing.dur = dur_sec;
                }
                refreshed_timed = true;
            }
        }
        let raw_list = match target {
            AuraTarget::Player(k) => self.player_auras.get_mut(k),
            AuraTarget::Monster(id) => self.mon_auras.get_mut(id),
        };
        if let Some(raw) = raw_list.and_then(|list| {
            list.iter_mut()
                .find(|a| val_str(a.get("nam")).eq_ignore_ascii_case(name))
        }) && let Some(obj) = raw.as_object_mut()
        {
            obj.insert("stk".into(), json!(stacks));
            if refreshed_timed && let Some(dur_sec) = dur_sec {
                obj.insert("ts".into(), json!(now_ms));
                obj.insert("dur".into(), json!(dur_sec));
            }
        }
    }

    /// `World.hudAuraSeed`: the auras that were already on a player or monster you come to see
    /// (`au`: `[name, icon, seconds left, stacks, persist, duration]`). AQW puts them only in the
    /// HUD's (`GetAuraSnapshots`), never in `leaf.auras`.
    pub(super) fn seed_hud_auras(&mut self, au: &Value, now_ms: i64) -> BTreeMap<String, HudAura> {
        let mut hud = BTreeMap::new();
        for aura in au.as_array().into_iter().flatten() {
            let Some(aura) = aura.as_array().filter(|a| a.len() >= 5) else {
                continue;
            };
            let name = val_str(aura.first()).to_owned();
            if name.is_empty() {
                continue;
            }
            let left = val_f64(aura.get(2)).filter(|&s| s > 0.0).unwrap_or(0.0);
            let total = val_f64(aura.get(5)).unwrap_or(0.0);
            hud.insert(
                name.to_lowercase(),
                HudAura {
                    name,
                    stacks: val_i64(aura.get(3)).max(1),
                    dur: if left > 0.0 { left.max(total) } else { 0.0 },
                    end_ms: if left > 0.0 {
                        now_ms.saturating_add((left * 1000.0) as i64)
                    } else {
                        0
                    },
                    persist: is_truthy_flag(aura.get(4)),
                    icon: val_str(aura.get(1)).to_owned(),
                    desc: String::new(),
                    seq: self.next_aura_seq,
                },
            );
            self.next_aura_seq += 1;
        }
        hud
    }

    fn upsert_aura(&mut self, target: &AuraTarget, aura: &Value, now_ms: i64) {
        let name = val_str(aura.get("nam")).to_owned();
        let name_key = name.to_lowercase();
        let dur_sec = val_f64(aura.get("dur")).filter(|d| *d > 0.0).unwrap_or(0.0);
        let add_val = val_f64(aura.get("val")).unwrap_or(1.0);
        let mut stored = aura.clone();
        if let Some(obj) = stored.as_object_mut() {
            obj.insert("ts".into(), json!(now_ms));
            obj.insert("dur".into(), json!(dur_sec));
            obj.insert("val".into(), json!(add_val));
        }

        let raw_list = match target {
            AuraTarget::Player(k) => self.player_auras.entry(k.clone()).or_default(),
            AuraTarget::Monster(id) => self.mon_auras.entry(*id).or_default(),
        };
        if let Some(existing) = raw_list
            .iter_mut()
            .find(|a| val_str(a.get("nam")).eq_ignore_ascii_case(&name))
        {
            *existing = stored;
        } else {
            raw_list.push(stored);
        }

        // Update AQW 5.0 `hudAuras` stack model (keyed by lowercase name). In
        // `Game4000r10.swf` (`World/hudAuraSync`), `++` is only the `forceShow` flag and both
        // `aura+` and `aura++` set `entry.n = (aura.stk != null) ? int(aura.stk) : 1`.
        let seq = self.next_aura_seq;
        self.next_aura_seq += 1;
        let end_ms = if dur_sec > 0.0 {
            now_ms.saturating_add((dur_sec * 1000.0) as i64)
        } else {
            0
        };
        let stacks = opt_i64(aura.get("stk")).filter(|&s| s > 0).unwrap_or(1);
        let persist = is_truthy_flag(aura.get("persist"));
        let icon = val_str(aura.get("icon")).to_owned();
        let desc = val_str(aura.get("desc")).to_owned();
        let hud_map = match target {
            AuraTarget::Player(k) => self.player_hud_auras.entry(k.clone()).or_default(),
            AuraTarget::Monster(id) => self.mon_hud_auras.entry(*id).or_default(),
        };
        if let Some(existing) = hud_map.get_mut(&name_key) {
            existing.dur = dur_sec;
            existing.end_ms = end_ms;
            existing.persist = persist;
            existing.stacks = stacks;
        } else {
            hud_map.insert(
                name_key,
                HudAura {
                    name,
                    stacks,
                    dur: dur_sec,
                    end_ms,
                    persist,
                    icon,
                    desc,
                    seq,
                },
            );
        }
    }

    fn remove_aura(&mut self, target: &AuraTarget, name: &str) {
        match target {
            AuraTarget::Player(k) => {
                if let Some(list) = self.player_auras.get_mut(k) {
                    list.retain(|a| !val_str(a.get("nam")).eq_ignore_ascii_case(name));
                }
                if let Some(hud) = self.player_hud_auras.get_mut(k) {
                    hud.retain(|k, _| !k.eq_ignore_ascii_case(name));
                }
            }
            AuraTarget::Monster(id) => {
                if let Some(list) = self.mon_auras.get_mut(id) {
                    list.retain(|a| !val_str(a.get("nam")).eq_ignore_ascii_case(name));
                }
                if let Some(hud) = self.mon_hud_auras.get_mut(id) {
                    hud.retain(|k, _| !k.eq_ignore_ascii_case(name));
                }
            }
        }
    }

    /// Live (non-expired) raw auras for a player.
    pub fn player_auras_live(&self, username: &str, now_ms: i64) -> Vec<Value> {
        let key = username.to_lowercase();
        let Some(list) = self.player_auras.get(&key) else {
            return Vec::new();
        };
        filter_live_auras(list, now_ms)
    }

    /// Live (non-expired) raw auras for a monster by `MonMapID`.
    pub fn monster_auras_by_id(&self, map_id: i64, now_ms: i64) -> Vec<Value> {
        let Some(list) = self.mon_auras.get(&map_id) else {
            return Vec::new();
        };
        filter_live_auras(list, now_ms)
    }

    /// Live raw auras for the first monster in the current cell matching `name`.
    pub fn monster_auras_by_name(&self, name: &str, now_ms: i64) -> Vec<Value> {
        let Some(mon) = self.monsters.iter().find(|m| {
            val_str(m.get("strFrame")).eq_ignore_ascii_case(&self.str_frame)
                && val_str(m.get("strMonName")).eq_ignore_ascii_case(name)
        }) else {
            return Vec::new();
        };
        self.monster_auras_by_id(val_i64(mon.get("MonMapID")), now_ms)
    }

    /// `Auras.as` `GetAuraSnapshots(subject)`.
    pub fn aura_snapshots(&self, subject: &str, now_ms: i64) -> Vec<Value> {
        let map = if subject.eq_ignore_ascii_case("Self") {
            self.player_hud_auras.get(&self.me_key())
        } else if let Some(mid) = self.target_mon_map_id {
            self.mon_hud_auras.get(&mid)
        } else if let Some(uid) = self.target_player_uid {
            self.username_for_uid(uid)
                .and_then(|k| self.player_hud_auras.get(&k))
        } else {
            None
        };
        let Some(hud) = map else {
            return Vec::new();
        };
        let mut entries: Vec<&HudAura> = hud.values().collect();
        entries.sort_by_key(|a| a.seq);
        entries
            .into_iter()
            .map(|a| {
                let remaining = if a.end_ms > 0 {
                    (a.end_ms.saturating_sub(now_ms).max(0) as f64) / 1000.0
                } else {
                    0.0
                };
                json!({
                    "dur": a.dur,
                    "nam": a.name,
                    "remaining": remaining,
                    "persist": a.persist,
                    "desc": a.desc,
                    "seq": a.seq,
                    "icon": a.icon,
                    "n": a.stacks,
                })
            })
            .collect()
    }

    /// `Auras.as` `GetAurasValue(subject, name)`.
    #[must_use]
    pub fn aura_value(&self, subject: &str, name: &str, now_ms: i64) -> f64 {
        for aura in self.subject_auras_slice(subject) {
            if is_aura_live(aura, now_ms) && val_str(aura.get("nam")).eq_ignore_ascii_case(name) {
                return val_f64(aura.get("val")).unwrap_or(1.0);
            }
        }
        0.0
    }

    /// `Auras.as` `HasAnyActiveAura(subject, names_csv)`.
    #[must_use]
    pub fn has_any_active_aura(&self, subject: &str, names_csv: &str, now_ms: i64) -> bool {
        let wanted: Vec<&str> = names_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if wanted.is_empty() {
            return false;
        }
        self.subject_auras_slice(subject).iter().any(|a| {
            is_aura_live(a, now_ms) && {
                let nam = val_str(a.get("nam"));
                wanted.iter().any(|w| nam.eq_ignore_ascii_case(w))
            }
        })
    }

    fn subject_auras_slice(&self, subject: &str) -> &[Value] {
        if subject.eq_ignore_ascii_case("Self") {
            self.player_auras
                .get(&self.me_key())
                .map_or(&[], Vec::as_slice)
        } else if let Some(mid) = self.target_mon_map_id {
            self.mon_auras.get(&mid).map_or(&[], Vec::as_slice)
        } else if let Some(uid) = self.target_player_uid {
            self.username_for_uid(uid)
                .and_then(|k| self.player_auras.get(&k))
                .map_or(&[], Vec::as_slice)
        } else {
            &[]
        }
    }
}

pub(super) fn is_aura_live(aura: &Value, now_ms: i64) -> bool {
    let dur = aura.get("dur").and_then(Value::as_f64).unwrap_or(0.0);
    let ts = val_i64(aura.get("ts"));
    if dur <= 0.0 || ts <= 0 {
        return true;
    }
    aura_end_ms(ts, dur) >= now_ms
}

/// When an aura put on at `ts` for `dur` seconds is over at the latest: the server's `aura-` has
/// 2 s to come first.
fn aura_end_ms(ts: i64, dur: f64) -> i64 {
    ts.saturating_add((dur * 1000.0) as i64)
        .saturating_add(2000)
}

fn filter_live_auras(list: &[Value], now_ms: i64) -> Vec<Value> {
    list.iter()
        .filter(|a| is_aura_live(a, now_ms))
        .cloned()
        .collect()
}
