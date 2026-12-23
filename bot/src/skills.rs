//! The skill timer and skill providers (VibeSkua `ScriptSkill`, `AdvancedSkillProvider`,
//! `AdvancedSkillCommand`, `AdvancedSkillContainer`), plus the background-thread helper the
//! drop, quest and skill loops share.
//!
//! Skill strings use the Advanced Skills syntax: `"1 | 2 | 3 | 4 H<50"`. Each entry is a
//! slot digit (0 auto attack .. 5 potion) followed by rules, case-insensitive:
//! `H<50` / `H>50#` health (% unless `#`), `M<..` mana, `PH<..` a party member's health,
//! `A>"Aura" 3 TARGET` an aura's stacks (self unless the word contains "target"),
//! `MA<"A" 1 & MA>"B" 2` several auras (`&` and, `:` or), `WW500` wait 500 ms, and a
//! trailing `S` skips the skill (takes the next one) when a rule fails.

use crate::Bot;
use crate::api::auras::{self, Subject};
use crate::api::{combat, inventory, map, monsters, player};
use crate::control::{ClockTime, ScriptControl, mark_script_thread};
use crate::error::{BotError, BotResult};
use crate::models::{Monster, Skill};
use parking_lot::Mutex;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------------
// Background threads
// ---------------------------------------------------------------------------------------

struct WorkerHandle {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    /// The bot's control: a cancel wakes the loop's wait on the clock.
    control: Arc<ScriptControl>,
}

/// One background loop owned by the running script (VibeSkua's "Drops" timer, "Quest
/// Thread" and "Skill Timer"). The thread is marked as a script thread, so it honours
/// Stop and Pause; [`Worker::stop`] ends it between Flash calls.
#[derive(Default)]
pub(crate) struct Worker {
    slot: Mutex<Option<WorkerHandle>>,
}

impl Worker {
    /// The loop runs and wasn't asked to stop.
    pub(crate) fn running(&self) -> bool {
        self.slot
            .lock()
            .as_ref()
            .is_some_and(|h| !h.cancel.load(Ordering::Acquire) && !h.thread.is_finished())
    }

    /// Starts `body` on a new thread unless the loop already runs. `body` must return soon
    /// after its cancel flag is set (sleep with [`nap`]). The thread takes part in `control`'s
    /// clock when it is virtual.
    pub(crate) fn start(
        &self,
        control: &Arc<ScriptControl>,
        name: &str,
        body: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> bool {
        let mut slot = self.slot.lock();
        if slot
            .as_ref()
            .is_some_and(|h| !h.cancel.load(Ordering::Acquire) && !h.thread.is_finished())
        {
            return false;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        // Counted from the spawn, before the thread runs: time can't jump past its start.
        let participant = control.participate_for_new_thread();
        let spawned = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _participant = participant.enter();
                mark_script_thread(true);
                body(&flag);
                mark_script_thread(false);
            });
        match spawned {
            Ok(thread) => {
                *slot = Some(WorkerHandle {
                    cancel,
                    thread,
                    control: control.clone(),
                });
                true
            }
            Err(e) => {
                tracing::warn!("Couldn't start the {name} thread: {e}");
                false
            }
        }
    }

    /// Asks the loop to end without waiting (safe from event handlers).
    pub(crate) fn cancel(&self) {
        let control = self.slot.lock().as_ref().map(|h| {
            h.cancel.store(true, Ordering::Release);
            h.control.clone()
        });
        // The loop may wait on the clock: it looks at its flag again.
        if let Some(control) = control {
            control.notify();
        }
    }

    /// Asks the loop to end and waits up to `wait` for it.
    pub(crate) fn stop(&self, wait: Duration) {
        self.cancel();
        let deadline = Instant::now() + wait;
        loop {
            let done = self
                .slot
                .lock()
                .as_ref()
                .is_none_or(|h| h.thread.is_finished());
            if done || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Sleeps `ms` on the bot's clock. `Ok(false)` when `cancel` was set ([`Worker::cancel`] wakes
/// it); on a script thread, fails with [`BotError::Stopped`] when the script stops and blocks
/// while it's paused.
pub(crate) fn nap(bot: &Bot, ms: u64, cancel: &AtomicBool) -> BotResult<bool> {
    let deadline: ClockTime = bot.control.now() + Duration::from_millis(ms);
    let cancelled = bot
        .control
        .wait_until(Some(deadline), || cancel.load(Ordering::Acquire))?;
    Ok(!cancelled && !cancel.load(Ordering::Acquire))
}

// ---------------------------------------------------------------------------------------
// Modes
// ---------------------------------------------------------------------------------------

/// VibeSkua `SkillUseMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkillUseMode {
    /// Use a skill only when it's off cooldown; otherwise move on.
    #[default]
    UseIfAvailable,
    /// Wait (up to the skill timeout) for the skill's cooldown, then use it.
    WaitForCooldown,
}

impl SkillUseMode {
    /// Case-insensitive; anything else is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("UseIfAvailable") {
            Some(Self::UseIfAvailable)
        } else if text.eq_ignore_ascii_case("WaitForCooldown") {
            Some(Self::WaitForCooldown)
        } else {
            None
        }
    }
}

/// VibeSkua `ClassUseMode` names: the modes a class can have saved skill sets for.
pub const CLASS_USE_MODES: [&str; 8] = [
    "Base", "Atk", "Def", "Farm", "Solo", "Supp", "Dodge", "Ultra",
];

/// VibeSkua `genericSkills`: used when a class has no saved set.
pub const GENERIC_SKILLS: &str = "0 | 1 | 2 | 3 | 4";

// ---------------------------------------------------------------------------------------
// Skill string parsing (AdvancedSkillProvider.Load / ParseUseRule)
// ---------------------------------------------------------------------------------------

/// One aura condition: `stacks >= value` (`greater`) or `stacks <= value`.
#[derive(Debug, Clone, PartialEq)]
pub struct AuraCheck {
    /// Lowercase (skill strings are lowercased before parsing); compared case-insensitively.
    pub name: String,
    pub stacks: f32,
    pub greater: bool,
    /// On the target instead of yourself.
    pub target: bool,
}

/// VibeSkua `SkillRule` with its values.
#[derive(Debug, Clone, PartialEq)]
pub enum SkillRule {
    None,
    Health {
        greater: bool,
        value: i64,
        percent: bool,
    },
    Mana {
        greater: bool,
        value: i64,
        percent: bool,
    },
    /// Any player in your cell (`world.players`) matches.
    PartyHealth {
        greater: bool,
        value: i64,
        percent: bool,
    },
    Aura(AuraCheck),
    /// All (`or == false`) or any of the checks.
    MultiAura {
        checks: Vec<AuraCheck>,
        or: bool,
    },
    /// Sleeps `ms` before using the skill.
    Wait {
        ms: i64,
    },
}

/// VibeSkua `UseRule`: a rule and whether a failure skips to the next skill.
#[derive(Debug, Clone, PartialEq)]
pub struct UseRule {
    pub rule: SkillRule,
    pub skip: bool,
}

impl UseRule {
    fn none() -> Self {
        Self {
            rule: SkillRule::None,
            skip: false,
        }
    }
}

/// One entry of a skill sequence: the slot and its rules.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillCommand {
    pub skill: i64,
    pub rules: Vec<UseRule>,
}

/// VibeSkua `AdvancedSkillProvider.Load`: lowercases, splits on `|` and parses each entry
/// that starts with a digit.
pub fn parse_skills(text: &str) -> Vec<SkillCommand> {
    let lower = text.to_lowercase();
    lower
        .split('|')
        .filter_map(|command| {
            let trimmed = command.trim();
            let first = trimmed.chars().next()?;
            let skill = first.to_digit(10)? as i64;
            let rest = &trimmed[first.len_utf8()..];
            let rules = if rest.is_empty() {
                vec![UseRule::none()]
            } else {
                parse_use_rule(rest)
            };
            Some(SkillCommand { skill, rules })
        })
        .collect()
}

pub(crate) struct Cursor {
    pub(crate) c: Vec<char>,
    pub(crate) pos: usize,
}

impl Cursor {
    pub(crate) fn new(text: &str) -> Self {
        Self {
            c: text.chars().collect(),
            pos: 0,
        }
    }

    pub(crate) fn peek(&self) -> Option<char> {
        self.c.get(self.pos).copied()
    }

    pub(crate) fn at(&self, offset: usize) -> Option<char> {
        self.c.get(self.pos + offset).copied()
    }

    pub(crate) fn skip_spaces(&mut self) {
        while self.peek() == Some(' ') {
            self.pos += 1;
        }
    }

    /// `>` is greater (consumed), `<` is consumed, anything else is "less".
    pub(crate) fn comparison(&mut self) -> bool {
        match self.peek() {
            Some('>') => {
                self.pos += 1;
                true
            }
            Some('<') => {
                self.pos += 1;
                false
            }
            _ => false,
        }
    }

    pub(crate) fn take_while(&mut self, f: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(&f) {
            self.pos += 1;
        }
        self.c[start..self.pos].iter().collect()
    }

    /// `"name"` with `\"` escapes, trimmed.
    pub(crate) fn quoted(&mut self) -> String {
        self.pos += 1;
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == '"' {
                break;
            }
            if ch == '\\' && self.at(1) == Some('"') {
                self.pos += 2;
            } else {
                self.pos += 1;
            }
        }
        let raw: String = self.c[start..self.pos.min(self.c.len())].iter().collect();
        if self.peek() == Some('"') {
            self.pos += 1;
        }
        raw.replace("\\\"", "\"").trim().to_owned()
    }

    /// Digits and dots as a float (0 when missing or malformed).
    pub(crate) fn float(&mut self) -> f32 {
        let text = self.take_while(|ch| ch.is_ascii_digit() || ch == '.');
        text.parse().unwrap_or(0.0)
    }

    /// The aura target word: "target" if it contains it, else self.
    pub(crate) fn target(&mut self) -> bool {
        if self.peek().is_some_and(char::is_alphabetic) {
            let word = self.take_while(char::is_alphabetic);
            word.to_uppercase().contains("TARGET")
        } else {
            false
        }
    }

    /// `<n>` then an optional `#` (flat) or `%`; `None` without digits.
    pub(crate) fn amount(&mut self) -> Option<(i64, bool)> {
        let digits = self.take_while(|ch| ch.is_ascii_digit());
        if digits.is_empty() {
            return None;
        }
        let value = digits.parse().unwrap_or(i64::MAX);
        let mut percent = true;
        match self.peek() {
            Some('#') => {
                percent = false;
                self.pos += 1;
            }
            Some('%') => self.pos += 1,
            _ => {}
        }
        Some((value, percent))
    }

    /// VibeSkua's unquoted aura (`A>Focus3`, `A>Focus 3`): the name up to the last run of
    /// digits in the word, which is the stacks; else the name is the word and the stacks
    /// follow it. `("", 0)` when neither has digits.
    pub(crate) fn unquoted_aura(&mut self) -> (String, f32) {
        let start = self.pos;
        let (mut run_start, mut run_end) = (None, None);
        while let Some(ch) = self.peek().filter(|&ch| ch != ' ') {
            if ch.is_ascii_digit() {
                run_start.get_or_insert(self.pos);
                run_end = Some(self.pos + 1);
            } else if run_start.is_some() && run_end == Some(self.pos) {
                run_start = None;
            }
            self.pos += 1;
        }
        self.skip_spaces();
        let value_start = self.pos;
        let value = self.take_while(|ch| ch.is_ascii_digit() || ch == '.');
        let text = |from: usize, to: usize| self.c[from..to].iter().collect::<String>();
        if let (Some(from), Some(to)) = (run_start, run_end)
            && to > from
        {
            (
                text(start, from).trim().to_owned(),
                text(from, to).parse().unwrap_or(0.0),
            )
        } else if let Ok(stacks) = value.parse() {
            (text(start, value_start).trim().to_owned(), stacks)
        } else {
            (String::new(), 0.0)
        }
    }
}

/// VibeSkua `AdvancedSkillProvider.ParseUseRule`: the rules after the slot digit.
pub fn parse_use_rule(text: &str) -> Vec<UseRule> {
    if text.trim().is_empty() {
        return vec![UseRule::none()];
    }
    let mut cur = Cursor::new(text);
    let skip = cur.c.last() == Some(&'s');
    let mut rules = Vec::new();
    let mut multi = Vec::new();
    let mut multi_or = false;
    let push = |rules: &mut Vec<UseRule>, rule| rules.push(UseRule { rule, skip });

    while let Some(ch) = cur.peek() {
        if ch.is_whitespace() {
            cur.pos += 1;
            continue;
        }
        if ch == 'm' && cur.at(1) == Some('a') {
            cur.pos += 2;
            let greater = cur.comparison();
            let name = if cur.peek() == Some('"') {
                cur.quoted()
            } else {
                String::new()
            };
            cur.skip_spaces();
            let stacks = cur.float();
            cur.skip_spaces();
            let target = cur.target();
            cur.skip_spaces();
            if let Some(op @ ('&' | ':')) = cur.peek() {
                multi_or = op == ':';
                cur.pos += 1;
            }
            if !name.is_empty() {
                multi.push(AuraCheck {
                    name,
                    stacks,
                    greater,
                    target,
                });
            }
            continue;
        }
        if matches!(ch, 'p' | 'P') && matches!(cur.at(1), Some('h' | 'H')) {
            cur.pos += 2;
            let greater = cur.comparison();
            if let Some((value, percent)) = cur.amount() {
                push(
                    &mut rules,
                    SkillRule::PartyHealth {
                        greater,
                        value,
                        percent,
                    },
                );
            }
            continue;
        }
        match ch {
            'h' | 'H' | 'm' | 'M' => {
                cur.pos += 1;
                let greater = cur.comparison();
                if let Some((value, percent)) = cur.amount() {
                    let rule = if matches!(ch, 'h' | 'H') {
                        SkillRule::Health {
                            greater,
                            value,
                            percent,
                        }
                    } else {
                        SkillRule::Mana {
                            greater,
                            value,
                            percent,
                        }
                    };
                    push(&mut rules, rule);
                }
            }
            'a' | 'A' => {
                cur.pos += 1;
                let greater = cur.comparison();
                let name = if cur.peek() == Some('"') {
                    cur.quoted()
                } else {
                    cur.take_while(|c| c != ' ' && !c.is_ascii_digit() && c != '.')
                };
                cur.skip_spaces();
                let stacks = cur.float();
                cur.skip_spaces();
                let target = cur.target();
                if !name.is_empty() {
                    push(
                        &mut rules,
                        SkillRule::Aura(AuraCheck {
                            name,
                            stacks,
                            greater,
                            target,
                        }),
                    );
                }
            }
            'w' | 'W' => {
                cur.pos += 1;
                if cur.peek() == Some('w') {
                    cur.pos += 1;
                }
                let digits = cur.take_while(|c| c.is_ascii_digit());
                if !digits.is_empty() {
                    push(
                        &mut rules,
                        SkillRule::Wait {
                            ms: digits.parse().unwrap_or(i64::MAX),
                        },
                    );
                }
            }
            _ => cur.pos += 1,
        }
    }
    if !multi.is_empty() {
        push(
            &mut rules,
            SkillRule::MultiAura {
                checks: multi,
                or: multi_or,
            },
        );
    }
    if rules.is_empty() {
        rules.push(UseRule::none());
    }
    rules
}

// ---------------------------------------------------------------------------------------
// AdvancedSkills.json (AdvancedSkillContainer.LoadFromJson / ConvertSkillsToString)
// ---------------------------------------------------------------------------------------

/// A saved skill set (VibeSkua `AdvancedSkill`): one class in one mode.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvancedSkill {
    pub class_name: String,
    /// "Base", "Atk", ... (see [`CLASS_USE_MODES`]); kept as written in the file.
    pub mode: String,
    /// The sequence in skill-string syntax.
    pub skills: String,
    pub skill_timeout: i64,
    pub skill_use_mode: SkillUseMode,
    pub reset_on_target: bool,
}

/// A JSON object read in file order.
struct Ordered<T>(Vec<(String, T)>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = Ordered<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Ordered(entries))
            }
        }
        d.deserialize_map(V(PhantomData))
    }
}

// Written back as VibeSkua's `SaveToJson` does: nulls and false flags left out.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillModeJson {
    #[serde(default = "default_use_mode")]
    skill_use_mode: String,
    #[serde(default = "default_timeout")]
    skill_timeout: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    reset_combo_on_target_change: bool,
    #[serde(default)]
    skills: Vec<SkillJson>,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_false(value: &bool) -> bool {
    !value
}

fn default_use_mode() -> String {
    "UseIfAvailable".into()
}

fn default_timeout() -> i64 {
    100
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct SkillJson {
    #[serde(default)]
    skill_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<Vec<RuleJson>>,
    #[serde(default, skip_serializing_if = "is_false")]
    skip_on_match: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    is_multi_aura: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    multi_aura_operator: Option<String>,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct RuleJson {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "whole_or_float"
    )]
    value: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comparison: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aura_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aura_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    is_percentage: Option<bool>,
}

/// `50` rather than `50.0`, as System.Text.Json writes a whole float.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn whole_or_float<S: Serializer>(value: &Option<f32>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(v) if v.fract() == 0.0 && v.abs() < 1e15 => s.serialize_i64(*v as i64),
        Some(v) => s.serialize_f32(*v),
        None => s.serialize_none(),
    }
}

/// `{value}` as C# prints a nullable float (nothing for null).
fn number(value: Option<f32>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn aura_text(prefix: &str, rule: &RuleJson, suffix: &str) -> String {
    format!(
        "{prefix}{}\"{}\" {}{}{suffix}",
        if rule.comparison.as_deref() == Some("greater") {
            ">"
        } else {
            "<"
        },
        rule.aura_name.as_deref().unwrap_or_default(),
        number(rule.value),
        if rule.aura_target.as_deref() == Some("target") {
            " TARGET"
        } else {
            ""
        },
    )
}

/// VibeSkua `ConvertRulesToString`.
fn rules_to_string(rules: &[RuleJson], is_multi_aura: bool, operator: Option<&str>) -> String {
    let mut parts = Vec::new();
    let multi: Vec<&RuleJson> = rules
        .iter()
        .filter(|r| is_multi_aura && r.kind == "MultiAura")
        .collect();
    let single: Vec<&RuleJson> = rules
        .iter()
        .filter(|r| !is_multi_aura && r.kind == "Aura")
        .collect();
    for rule in rules
        .iter()
        .filter(|r| !matches!(r.kind.as_str(), "MultiAura" | "Aura" | "Skip"))
    {
        let percent = if rule.is_percentage.unwrap_or(true) {
            "%"
        } else {
            "#"
        };
        let cmp = if rule.comparison.as_deref() == Some("greater") {
            ">"
        } else {
            "<"
        };
        match rule.kind.as_str() {
            "Health" => parts.push(format!("H{cmp}{}{percent}", number(rule.value))),
            "Mana" => parts.push(format!("M{cmp}{}{percent}", number(rule.value))),
            "PartyHealth" => parts.push(format!("PH{cmp}{}{percent}", number(rule.value))),
            "Wait" => parts.push(format!(
                "WW{}",
                rule.timeout.map(|t| t.to_string()).unwrap_or_default()
            )),
            _ => {}
        }
    }
    if is_multi_aura && !multi.is_empty() {
        let op = if operator == Some("OR") { ":" } else { "&" };
        for (i, rule) in multi.iter().enumerate() {
            parts.push(aura_text(
                "MA",
                rule,
                if i + 1 < multi.len() { op } else { "" },
            ));
        }
    } else if single.len() > 1 {
        for (i, rule) in single.iter().enumerate() {
            parts.push(aura_text(
                "MA",
                rule,
                if i + 1 < single.len() { "&" } else { "" },
            ));
        }
    } else if let [rule] = single.as_slice() {
        parts.push(aura_text("A", rule, ""));
    }
    parts.join(" ")
}

/// VibeSkua `ConvertSkillsToString`.
fn skills_to_string(skills: &[SkillJson]) -> String {
    skills
        .iter()
        .map(|skill| {
            let mut text = skill.skill_id.to_string();
            if let Some(rules) = skill.rules.as_ref().filter(|r| !r.is_empty()) {
                text.push(' ');
                text.push_str(&rules_to_string(
                    rules,
                    skill.is_multi_aura,
                    skill.multi_aura_operator.as_deref(),
                ));
            }
            if skill.skip_on_match {
                text.push('S');
            }
            text
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Parses `AdvancedSkills.json` (`{ "<Class>": { "<Mode>": { skillUseMode, skillTimeout,
/// resetComboOnTargetChange, skills: [{ skillId, rules: [...] }] } } }`) into skill sets in
/// file order. A malformed file gives no sets (VibeSkua never publishes a partial set).
pub fn parse_advanced_skills(json: &str) -> Vec<AdvancedSkill> {
    let Ok(Ordered(classes)) = serde_json::from_str::<Ordered<Ordered<SkillModeJson>>>(json) else {
        return Vec::new();
    };
    classes
        .into_iter()
        .flat_map(|(class_name, Ordered(modes))| {
            modes.into_iter().map(move |(mode, set)| AdvancedSkill {
                class_name: class_name.clone(),
                mode,
                skills: skills_to_string(&set.skills),
                skill_timeout: set.skill_timeout,
                skill_use_mode: if set.skill_use_mode == "UseIfAvailable" {
                    SkillUseMode::UseIfAvailable
                } else {
                    SkillUseMode::WaitForCooldown
                },
                reset_on_target: set.reset_combo_on_target_change,
            })
        })
        .collect()
}

/// The user's skill sets (`UserAdvancedSkills.json`, seeded from the shipped ones).
pub fn load_advanced_skills(paths: &crate::paths::Paths) -> Vec<AdvancedSkill> {
    parse_advanced_skills(&paths.load_advanced_skills())
}

/// The community skill sets VibeSkua downloads (`auqw/Scripts`, Skua branch).
pub const SKILL_SETS_URL: &str =
    "https://raw.githubusercontent.com/auqw/Scripts/refs/heads/Skua/Skills/AdvancedSkills.json";

static SKILL_SETS_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the launch update adds sets to the user's file, so an open Skills window
/// reads them again (VibeSkua's container reloads itself).
pub fn skill_sets_generation() -> u64 {
    SKILL_SETS_GENERATION.load(Ordering::Relaxed)
}

/// VibeSkua `UpdateSkillSetsFile`'s download: [`SKILL_SETS_URL`], or the URL in
/// `TURU_SKILL_SETS_URL`.
pub fn download_skill_sets() -> Result<String, String> {
    let url = std::env::var("TURU_SKILL_SETS_URL")
        .ok()
        .filter(|u| u.trim().starts_with("http"))
        .unwrap_or_else(|| SKILL_SETS_URL.to_owned());
    let url = url.trim();
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("Turu/", env!("CARGO_PKG_VERSION")))
        .build()
        .and_then(|client| client.get(url).send())
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("{url}: {e}"))
}

/// VibeSkua `AdvancedSkillContainer.RefreshDefaultSkillsAsync`, at launch: with Options >
/// Application's Check for AdvanceSkill Sets Updates and Auto Update AdvanceSkill Sets both on,
/// downloads the community sets (`download`) and adds their new classes and modes to the
/// user's, keeping the user's own. Returns how many sets were added, `None` with a switch off.
/// On failure the local sets stay as they were.
pub fn startup_skill_sets(
    paths: &crate::paths::Paths,
    settings: &crate::settings::AppSettings,
    download: impl FnOnce() -> Result<String, String>,
) -> Result<Option<usize>, String> {
    if !settings.check_advance_skill_sets_updates
        || !settings.auto_update_advance_skill_sets_updates
    {
        return Ok(None);
    }
    let published = download()?;
    let added = paths
        .update_advanced_skills(&published)
        .map_err(|e| format!("Couldn't update the skill sets: {e}"))?;
    if added > 0 {
        SKILL_SETS_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    Ok(Some(added))
}

/// VibeSkua `LoadAdvanced(className, autoEquip, mode)`'s choice: the class's set in `mode`,
/// else its first set; `None` when the class has none.
pub fn find_skill_set<'a>(
    sets: &'a [AdvancedSkill],
    class_name: &str,
    mode: &str,
) -> Option<&'a AdvancedSkill> {
    let class_name = class_name.trim();
    let mut of_class = sets
        .iter()
        .filter(|s| s.class_name.trim().eq_ignore_ascii_case(class_name));
    let first = of_class.clone().next()?;
    Some(
        of_class
            .find(|s| s.mode.eq_ignore_ascii_case(mode.trim()))
            .unwrap_or(first),
    )
}

impl AdvancedSkill {
    /// VibeSkua `AdvancedSkill.SaveString`, the Saved Skills list's line:
    /// `Base = ArchMage = 1 | 2 | 3 | 4 = Use if Available` (the timeout when waiting).
    pub fn save_string(&self) -> String {
        let use_mode = match self.skill_use_mode {
            SkillUseMode::UseIfAvailable => "Use if Available".to_owned(),
            SkillUseMode::WaitForCooldown => self.skill_timeout.to_string(),
        };
        format!(
            "{} = {} = {} = {use_mode}",
            self.mode, self.class_name, self.skills
        )
    }

    /// VibeSkua `AdvancedSkill.Equals`: the same class (exact name) in the same mode.
    pub fn same_set(&self, other: &AdvancedSkill) -> bool {
        self.class_name == other.class_name && self.mode.eq_ignore_ascii_case(&other.mode)
    }
}

// ---------------------------------------------------------------------------------------
// Saving (AdvancedSkillContainer.TryOverride / Remove / SaveToJson, AdvancedSkillsParser)
// ---------------------------------------------------------------------------------------

/// VibeSkua `AdvancedSkillContainer.TryOverride`: replaces the set of the same class and
/// mode, or adds it at the end.
pub fn override_skill_set(sets: &mut Vec<AdvancedSkill>, set: AdvancedSkill) {
    match sets.iter_mut().find(|s| s.same_set(&set)) {
        Some(old) => *old = set,
        None => sets.push(set),
    }
}

/// VibeSkua `CBOClassSelectViewModel.EnsureSkillEntryExists`'s set: `1 | 2 | 3 | 4` in
/// `Base`, used if available, 100 ms timeout.
pub fn default_skill_set(class_name: &str) -> AdvancedSkill {
    AdvancedSkill {
        class_name: class_name.to_owned(),
        mode: "Base".into(),
        skills: "1 | 2 | 3 | 4".into(),
        skill_timeout: 100,
        skill_use_mode: SkillUseMode::UseIfAvailable,
        reset_on_target: false,
    }
}

/// VibeSkua `EnsureSkillEntryExists`: when no set has `class_name` (exact name), adds
/// [`default_skill_set`] and saves the user's file at once (`AdvancedSkillContainer.Add`).
/// Returns whether it added one. An unreadable or non-object user file is left alone.
pub fn ensure_skill_set(paths: &crate::paths::Paths, class_name: &str) -> std::io::Result<bool> {
    if class_name.is_empty() {
        return Ok(false);
    }
    let text = paths.load_advanced_skills();
    if !matches!(
        serde_json::from_str::<serde_json::Value>(&text),
        Ok(serde_json::Value::Object(_))
    ) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "UserAdvancedSkills.json is not a JSON object",
        ));
    }
    let mut sets = parse_advanced_skills(&text);
    if sets.iter().any(|s| s.class_name == class_name) {
        return Ok(false);
    }
    sets.push(default_skill_set(class_name));
    save_advanced_skills(paths, &sets)?;
    SKILL_SETS_GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(true)
}

/// A JSON object written in the order given.
struct OrderedOut<'a, T>(&'a [(String, T)]);

impl<T: Serialize> Serialize for OrderedOut<'_, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

/// VibeSkua `SaveToJson`: the sets as `UserAdvancedSkills.json`, classes and modes in the
/// order they come (a later set of the same class and mode wins).
pub fn advanced_skills_json(sets: &[AdvancedSkill]) -> String {
    let mut classes: Vec<(String, Vec<(String, SkillModeJson)>)> = Vec::new();
    for set in sets {
        let mode = SkillModeJson {
            skill_use_mode: match set.skill_use_mode {
                SkillUseMode::UseIfAvailable => "UseIfAvailable".into(),
                SkillUseMode::WaitForCooldown => "WaitForCooldown".into(),
            },
            skill_timeout: set.skill_timeout,
            reset_combo_on_target_change: set.reset_on_target,
            skills: skill_string_to_json(&set.skills),
        };
        let index = match classes.iter().position(|(name, _)| *name == set.class_name) {
            Some(i) => i,
            None => {
                classes.push((set.class_name.clone(), Vec::new()));
                classes.len() - 1
            }
        };
        let modes = &mut classes[index].1;
        match modes.iter_mut().find(|(name, _)| *name == set.mode) {
            Some((_, old)) => *old = mode,
            None => modes.push((set.mode.clone(), mode)),
        }
    }
    let classes: Vec<(String, OrderedOut<SkillModeJson>)> = classes
        .iter()
        .map(|(name, modes)| (name.clone(), OrderedOut(modes)))
        .collect();
    serde_json::to_string_pretty(&OrderedOut(&classes)).unwrap_or_default()
}

/// Writes the sets to the user's `UserAdvancedSkills.json` (what the bot and the Skills
/// window read).
pub fn save_advanced_skills(
    paths: &crate::paths::Paths,
    sets: &[AdvancedSkill],
) -> std::io::Result<()> {
    paths.ensure()?;
    let file = paths.user_advanced_skills_file();
    let temp = file.with_extension("json.tmp");
    std::fs::write(&temp, advanced_skills_json(sets))?;
    std::fs::rename(&temp, &file)
}

/// VibeSkua `AdvancedSkillsParser.ParseSkillString`: a skill string as the file's entries.
fn skill_string_to_json(text: &str) -> Vec<SkillJson> {
    text.split('|')
        .filter_map(|entry| {
            let trimmed = entry.trim();
            let first = trimmed.chars().next()?;
            let mut skill = SkillJson {
                skill_id: first.to_digit(10)? as i64,
                ..SkillJson::default()
            };
            let rest = trimmed[first.len_utf8()..].trim();
            if trimmed.len() > first.len_utf8() {
                let (rules, operator) = rules_to_json(rest);
                skill.skip_on_match = rest.ends_with(['S', 's']);
                skill.is_multi_aura = rules.iter().any(|r| r.kind == "MultiAura");
                if skill.is_multi_aura {
                    skill.multi_aura_operator = Some(operator.into());
                }
                skill.rules = Some(rules);
            }
            Some(skill)
        })
        .collect()
}

/// VibeSkua `AdvancedSkillsParser.ParseRules`: the rules (health, mana, party health and
/// wait in their order, then the auras), `[None]` when there are none, and the multi-aura
/// operator ("AND" or "OR").
fn rules_to_json(text: &str) -> (Vec<RuleJson>, &'static str) {
    let mut cur = Cursor::new(text);
    let mut rules = Vec::new();
    let mut single = Vec::new();
    let mut multi = Vec::new();
    let mut operator = "AND";
    let upper = |ch: Option<char>| ch.map(|c| c.to_ascii_uppercase());
    let comparison = |greater: bool| Some(if greater { "greater" } else { "less" }.to_owned());
    let target = |target: bool| Some(if target { "target" } else { "self" }.to_owned());
    while let Some(ch) = upper(cur.peek()) {
        let next = upper(cur.at(1));
        if ch == 'W' && next == Some('W') {
            cur.pos += 2;
            let digits = cur.take_while(|c| c.is_ascii_digit());
            if !digits.is_empty() {
                let timeout = digits.parse().unwrap_or(i64::MAX);
                rules.push(RuleJson {
                    kind: "Wait".into(),
                    timeout: (timeout > 0).then_some(timeout),
                    ..RuleJson::default()
                });
            }
            cur.skip_spaces();
        } else if (ch == 'P' && next == Some('H')) || ch == 'H' || (ch == 'M' && next != Some('A'))
        {
            let kind = match ch {
                'P' => "PartyHealth",
                'H' => "Health",
                _ => "Mana",
            };
            cur.pos += if ch == 'P' { 2 } else { 1 };
            let greater = cur.comparison();
            if let Some((value, percent)) = cur.amount() {
                rules.push(RuleJson {
                    kind: kind.into(),
                    value: Some(value as f32),
                    comparison: comparison(greater),
                    is_percentage: Some(percent),
                    ..RuleJson::default()
                });
            }
            cur.skip_spaces();
        } else if ch == 'M' {
            cur.pos += 2;
            let greater = cur.comparison();
            let name = if cur.peek() == Some('"') {
                cur.quoted()
            } else {
                String::new()
            };
            cur.skip_spaces();
            let stacks = cur.float();
            cur.skip_spaces();
            let on_target = cur.target();
            if let Some(op @ ('&' | ':')) = cur.peek() {
                operator = if op == ':' { "OR" } else { "AND" };
                cur.pos += 1;
            }
            if !name.is_empty() {
                multi.push(RuleJson {
                    kind: "MultiAura".into(),
                    aura_name: Some(name),
                    aura_target: target(on_target),
                    value: Some(stacks),
                    comparison: comparison(greater),
                    ..RuleJson::default()
                });
            }
            cur.skip_spaces();
        } else if ch == 'A' {
            cur.pos += 1;
            let greater = cur.comparison();
            let (name, stacks) = if cur.peek() == Some('"') {
                let name = cur.quoted();
                cur.skip_spaces();
                (name, cur.float())
            } else {
                cur.unquoted_aura()
            };
            cur.skip_spaces();
            let on_target = cur.target();
            if !name.is_empty() {
                single.push(RuleJson {
                    kind: "Aura".into(),
                    value: Some(stacks),
                    comparison: comparison(greater),
                    aura_name: Some(name),
                    aura_target: target(on_target),
                    ..RuleJson::default()
                });
            }
            cur.skip_spaces();
        } else {
            cur.pos += 1;
            if ch == 'S' {
                cur.skip_spaces();
            }
        }
    }
    rules.append(&mut single);
    rules.append(&mut multi);
    if rules.is_empty() {
        rules.push(RuleJson {
            kind: "None".into(),
            ..RuleJson::default()
        });
    }
    (rules, operator)
}

// ---------------------------------------------------------------------------------------
// The provider (AdvancedSkillProvider + AdvancedSkillCommand)
// ---------------------------------------------------------------------------------------

/// The skill sequence being played and where it is.
#[derive(Debug, Clone)]
pub struct SkillProvider {
    commands: Vec<SkillCommand>,
    index: usize,
    /// Restart the sequence when the target changes (VibeSkua `ResetOnTarget`).
    pub reset_on_target: bool,
    last_target_key: Option<String>,
}

impl SkillProvider {
    pub fn new(skills: &str) -> Self {
        Self {
            commands: parse_skills(skills),
            index: 0,
            reset_on_target: false,
            last_target_key: None,
        }
    }

    pub fn commands(&self) -> &[SkillCommand] {
        &self.commands
    }

    /// VibeSkua `GetNextSkill`: `(sequence index, slot)` and advances; `None` when empty.
    ///
    /// (VibeSkua also reads `world.actions.active[i].isOK` here to hold the sequence during
    /// the global cooldown, but that path never resolved through skua.swf, so VibeSkua always
    /// advances; Turu does the same.)
    pub fn next_skill(&mut self) -> Option<(usize, i64)> {
        let command = self.commands.get(self.index)?;
        let result = (self.index, command.skill);
        self.index += 1;
        if self.index >= self.commands.len() {
            self.index = 0;
        }
        Some(result)
    }

    /// Back to the first skill.
    pub fn reset(&mut self) {
        self.index = 0;
    }

    fn on_player_death(&mut self) {
        self.last_target_key = None;
        self.reset();
    }

    /// VibeSkua `OnTargetReset`: with `reset_on_target`, restarts the sequence when the
    /// target changes or is lost. Pure (no Flash calls): callers pass the target already read.
    fn on_target_reset(&mut self, target: Option<&Monster>) -> bool {
        if !self.reset_on_target {
            return false;
        }
        let key = target
            .filter(|t| t.alive())
            .map(|t| format!("{}:{}:{}:{}", t.map_id, t.id, t.cell, t.name));
        let changed = match (&self.last_target_key, &key) {
            (Some(_), None) => true,
            (Some(last), Some(now)) => last != now,
            (None, _) => false,
        };
        self.last_target_key = key;
        if changed {
            self.reset();
        }
        changed
    }

    /// VibeSkua `ShouldUse`: `Some(true)` use it, `Some(false)` don't, `None` skip to the
    /// next skill.
    fn should_use(&self, bot: &Bot, index: usize, can_use: bool) -> BotResult<Option<bool>> {
        let Some(command) = self.commands.get(index) else {
            return Ok(Some(true));
        };
        if command
            .rules
            .first()
            .is_none_or(|r| r.rule == SkillRule::None)
        {
            return Ok(Some(true));
        }
        let leaf = if command
            .rules
            .iter()
            .any(|r| matches!(r.rule, SkillRule::Health { .. } | SkillRule::Mana { .. }))
        {
            // Turu: only the four figures the rules compare, in one `getMany`. VibeSkua reads the
            // whole `dataLeaf` (stats, auras, ...: about 1 KB written as JSON on every check).
            match bot.flash.get_many(&VITALS) {
                // No avatar: every path is null, as `dataLeaf` was.
                Ok(v) if v.values().all(Value::is_null) => None,
                Ok(v) => Some(Value::Object(v)),
                Err(BotError::Stopped) => return Err(BotError::Stopped),
                Err(_) => None,
            }
        } else {
            None
        };
        let mut should = true;
        for rule in &command.rules {
            if !player::alive(bot)? {
                return Ok(Some(false));
            }
            match &rule.rule {
                SkillRule::Health {
                    greater,
                    value,
                    percent,
                } => {
                    let (now, max) = match &leaf {
                        Some(l) => (field(l, "intHP"), field(l, "intHPMax")),
                        None => (player::health(bot)?, player::max_health(bot)?),
                    };
                    should = now != 0 && compare(now, max, *greater, *value, *percent);
                }
                SkillRule::Mana {
                    greater,
                    value,
                    percent,
                } => {
                    let (now, max) = match &leaf {
                        Some(l) => (field(l, "intMP"), field(l, "intMPMax")),
                        None => (player::mana(bot)?, player::max_mana(bot)?),
                    };
                    should = compare(now, max, *greater, *value, *percent);
                }
                SkillRule::Aura(check) => {
                    should = auras_match(bot, std::slice::from_ref(check), false)?
                }
                SkillRule::MultiAura { checks, or } => should = auras_match(bot, checks, *or)?,
                SkillRule::PartyHealth {
                    greater,
                    value,
                    percent,
                } => {
                    should = party_health(bot, *greater, *value, *percent)?;
                }
                SkillRule::Wait { ms } => {
                    if rule.skip && !can_use {
                        return Ok(None);
                    }
                    bot.sleep((*ms).max(0) as u64)?;
                }
                SkillRule::None => {}
            }
            if rule.skip && !should {
                return Ok(None);
            }
            if !should {
                break;
            }
        }
        Ok(Some(should))
    }
}

/// What a Health or Mana rule reads: your HP and MP and their max, keyed as in `dataLeaf`.
const VITALS: [(&str, &str); 4] = [
    ("intHP", "world.myAvatar.dataLeaf.intHP"),
    ("intHPMax", "world.myAvatar.dataLeaf.intHPMax"),
    ("intMP", "world.myAvatar.dataLeaf.intMP"),
    ("intMPMax", "world.myAvatar.dataLeaf.intMPMax"),
];

fn field(value: &Value, key: &str) -> i64 {
    crate::api::packets::num(value.get(key)).unwrap_or_default()
}

/// Health/mana comparison: percent of max (truncated) or the flat value.
fn compare(now: i64, max: i64, greater: bool, value: i64, percent: bool) -> bool {
    let amount = if percent {
        if max == 0 {
            return false;
        }
        (now as f64 / max as f64 * 100.0) as i64
    } else {
        now
    };
    if greater {
        amount >= value
    } else {
        amount <= value
    }
}

/// `GetAuraSnapshots(subject)`: the stacks of an aura (0 when missing).
fn aura_stacks(bot: &Bot, target: bool, name: &str) -> BotResult<f32> {
    if target && !player::has_target(bot)? {
        return Ok(0.0);
    }
    let subject = if target {
        Subject::Target
    } else {
        Subject::Self_
    };
    Ok(auras::snapshots(bot, subject)?
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .map_or(0.0, |s| s.stacks as f32))
}

/// VibeSkua `AuraUseRule` / `MultiAuraUseRule`.
fn auras_match(bot: &Bot, checks: &[AuraCheck], or: bool) -> BotResult<bool> {
    if checks.is_empty() {
        return Ok(true);
    }
    for check in checks {
        let stacks = aura_stacks(bot, check.target, &check.name)?;
        let ok = if check.greater {
            stacks >= check.stacks
        } else {
            stacks <= check.stacks
        };
        if or && ok {
            return Ok(true);
        }
        if !or && !ok {
            return Ok(false);
        }
    }
    Ok(!or)
}

/// VibeSkua `PartyHealthUseRule`: any living player in your cell matches.
fn party_health(bot: &Bot, greater: bool, value: i64, percent: bool) -> BotResult<bool> {
    let players: Vec<Value> = match bot.flash.get_opt("world.players") {
        Ok(p) => p.unwrap_or_default(),
        Err(BotError::Stopped) => return Err(BotError::Stopped),
        Err(_) => return Ok(false),
    };
    if players.is_empty() {
        return Ok(false);
    }
    let cell = player::cell(bot)?;
    Ok(players.iter().any(|p| {
        let in_cell = p
            .get("strFrame")
            .and_then(Value::as_str)
            .is_some_and(|f| !f.is_empty() && f == cell);
        let leaf = p.get("dataLeaf").cloned().unwrap_or(Value::Null);
        let (hp, max) = (field(&leaf, "intHP"), field(&leaf, "intHPMax"));
        in_cell && hp != 0 && (!percent || max != 0) && compare(hp, max, greater, value, percent)
    }))
}

// ---------------------------------------------------------------------------------------
// The skill timer (ScriptSkill)
// ---------------------------------------------------------------------------------------

/// `canUseSkill(index)`: a living target, off global and skill cooldown, usable.
pub fn can_use_skill(bot: &Bot, index: i64) -> BotResult<bool> {
    bot.flash.call_bool("canUseSkill", vec![index.into()])
}

/// Whether the game refuses the skill for longer than a cooldown: a monster's "Skill Locked" aura
/// names it (`skillLock`; Binky's lasts 45 s), or the class rank doesn't enable it (`isOK`). Not
/// the skill's `lock`, which only lasts from a cast until the server answers it.
fn skill_locked(bot: &Bot, index: i64) -> BotResult<bool> {
    let skill = format!("world.actions.active.{index}");
    let flags = bot.flash.get_many(&[
        ("skillLock", &format!("{skill}.skillLock")),
        ("isOK", &format!("{skill}.isOK")),
    ])?;
    Ok(flags.get("skillLock") == Some(&Value::Bool(true))
        || flags.get("isOK") == Some(&Value::Bool(false)))
}

/// `useSkill(index)`: uses it if it's off cooldown; true when it was used (VibeSkua `UseSkill`).
pub fn use_skill(bot: &Bot, index: i64) -> BotResult<bool> {
    bot.flash.call_bool("useSkill", vec![index.into()])
}

/// `world.actions.active`.
pub fn skills(bot: &Bot) -> BotResult<Vec<Skill>> {
    Ok(Skill::list_from(
        bot.flash
            .get_opt("world.actions.active")?
            .unwrap_or(Value::Null),
    ))
}

struct Settings {
    provider: Option<Arc<Mutex<SkillProvider>>>,
    use_mode: SkillUseMode,
}

#[derive(Default)]
struct SkillShared {
    settings: Mutex<Option<Settings>>,
    /// VibeSkua `SkillTimeout` (-1 waits forever).
    timeout: AtomicI64,
    paused: AtomicBool,
}

/// Runs the skill rotation on its own thread while a script fights (VibeSkua
/// `ScriptSkill`'s "Skill Timer": every 100 ms, while you have a target, picks the next
/// skill of the sequence and uses it if its rules allow).
pub struct SkillRunner {
    shared: Arc<SkillShared>,
    worker: Worker,
}

impl Default for SkillRunner {
    fn default() -> Self {
        let shared = SkillShared::default();
        shared.timeout.store(-1, Ordering::Relaxed);
        Self {
            shared: Arc::new(shared),
            worker: Worker::default(),
        }
    }
}

/// VibeSkua `SkillInterval`.
const SKILL_INTERVAL: u64 = 100;
/// How long the skill timer waits for a counter attack to fade (VibeSkua: 10 s).
const COUNTER_ATTACK_WAIT: u64 = 10_000;
/// How long the timer goes without attacking before it says so in the log (Turu: VibeSkua logs nothing).
const IDLE_NOTE_AFTER: Duration = Duration::from_secs(120);
/// How often it says so again while that lasts.
const IDLE_NOTE_EVERY: Duration = Duration::from_secs(600);

impl SkillRunner {
    /// VibeSkua `TimerRunning`.
    pub fn timer_running(&self) -> bool {
        self.worker.running()
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    /// Stops the timer (waits up to 200 ms). The thread cancels the auto attack and the
    /// target on its way out. Called when a script ends; never calls Flash itself.
    pub fn stop(&self) {
        self.worker.stop(Duration::from_millis(200));
        self.shared.paused.store(false, Ordering::Relaxed);
    }

    /// VibeSkua `Pause`: the timer idles until [`SkillRunner::resume`].
    pub fn pause(&self) {
        if self.timer_running() {
            self.shared.paused.store(true, Ordering::Relaxed);
        }
    }

    pub fn resume(&self) {
        self.shared.paused.store(false, Ordering::Relaxed);
    }

    /// The loaded sequence (`None` before anything was loaded).
    pub fn provider(&self) -> Option<SkillProvider> {
        let settings = self.shared.settings.lock();
        settings
            .as_ref()
            .and_then(|s| s.provider.as_ref())
            .map(|p| p.lock().clone())
    }

    fn load(&self, provider: SkillProvider, timeout: Option<i64>, use_mode: SkillUseMode) {
        if let Some(timeout) = timeout {
            self.shared.timeout.store(timeout, Ordering::Relaxed);
        }
        *self.shared.settings.lock() = Some(Settings {
            provider: Some(Arc::new(Mutex::new(provider))),
            use_mode,
        });
    }

    /// VibeSkua `LoadAdvanced(skills, timeout, mode)`: a sequence given as text.
    pub fn load_skills(&self, skills: &str, timeout: i64, use_mode: SkillUseMode) {
        self.load(SkillProvider::new(skills), Some(timeout), use_mode);
    }

    /// VibeSkua `LoadAdvanced(className, autoEquip, mode)`: the class's saved set for `mode`
    /// (else its first set, else the generic `0 | 1 | 2 | 3 | 4`). With `auto_equip`, equips
    /// the class first. Calls Flash: not for the UI thread.
    pub fn load_advanced(
        &self,
        bot: &Bot,
        class_name: &str,
        auto_equip: bool,
        mode: &str,
    ) -> BotResult<()> {
        if class_name.eq_ignore_ascii_case("generic") {
            self.load(
                SkillProvider::new(GENERIC_SKILLS),
                None,
                SkillUseMode::UseIfAvailable,
            );
            return Ok(());
        }
        if auto_equip {
            inventory::equip_item(bot, crate::api::NameOrId::Name(class_name))?;
        }
        let sets = load_advanced_skills(&bot.paths);
        match find_skill_set(&sets, class_name, mode) {
            Some(set) => {
                let mut provider = SkillProvider::new(&set.skills);
                provider.reset_on_target = set.reset_on_target;
                self.load(provider, Some(set.skill_timeout), set.skill_use_mode);
            }
            None => self.load(
                SkillProvider::new(GENERIC_SKILLS),
                None,
                SkillUseMode::UseIfAvailable,
            ),
        }
        Ok(())
    }

    /// VibeSkua `Start`: starts the timer with the loaded sequence (the generic one if none).
    pub fn start(&self, bot: &Arc<Bot>) {
        {
            let mut settings = self.shared.settings.lock();
            if settings.is_none() {
                *settings = Some(Settings {
                    provider: Some(Arc::new(Mutex::new(SkillProvider::new(GENERIC_SKILLS)))),
                    use_mode: SkillUseMode::UseIfAvailable,
                });
            }
        }
        let weak = Arc::downgrade(bot);
        let shared = self.shared.clone();
        self.worker
            .start(&bot.control, "Skill Timer", move |cancel| {
                skill_timer(&weak, &shared, cancel)
            });
    }

    /// `skills.startSkills(text, timeout, mode)`.
    pub fn start_skills(&self, bot: &Arc<Bot>, skills: &str, timeout: i64, use_mode: SkillUseMode) {
        self.load_skills(skills, timeout, use_mode);
        self.start(bot);
    }

    /// `skills.startAdvanced(className?, autoEquip, mode)`: without a class, the equipped
    /// class's set (no re-equip), or the generic set when no class is equipped.
    pub fn start_advanced(
        &self,
        bot: &Arc<Bot>,
        class_name: Option<&str>,
        auto_equip: bool,
        mode: &str,
    ) -> BotResult<()> {
        match class_name.map(str::trim).filter(|c| !c.is_empty()) {
            Some(class) => self.load_advanced(bot, class, auto_equip, mode)?,
            None => {
                let class = inventory::current_class(bot)?.unwrap_or_else(|| "generic".into());
                self.load_advanced(bot, &class, false, mode)?;
            }
        }
        self.start(bot);
        Ok(())
    }
}

/// The current provider and mode (the script may load a new sequence while the timer runs).
fn current(shared: &SkillShared) -> Option<(Arc<Mutex<SkillProvider>>, SkillUseMode)> {
    let settings = shared.settings.lock();
    let s = settings.as_ref()?;
    Some((s.provider.clone()?, s.use_mode))
}

/// A stretch of the skill timer without attacking (Turu: a script stuck dead, or attacking
/// nothing, left no trace in the log for hours).
#[derive(Default)]
struct IdleWatch {
    since: Option<Instant>,
    /// When this stretch was last logged.
    noted: Option<Instant>,
}

#[derive(Debug, PartialEq)]
enum IdleNote {
    /// Not attacking for this long.
    Idle(Duration),
    /// Attacking again after a stretch that was logged, this long.
    Resumed(Duration),
}

impl IdleWatch {
    fn update(&mut self, now: Instant, attacking: bool) -> Option<IdleNote> {
        if attacking {
            let since = self.since.take();
            return self
                .noted
                .take()
                .and(since)
                .map(|s| IdleNote::Resumed(now - s));
        }
        let since = *self.since.get_or_insert(now);
        let due = match self.noted {
            None => now - since >= IDLE_NOTE_AFTER,
            Some(at) => now - at >= IDLE_NOTE_EVERY,
        };
        if !due {
            return None;
        }
        self.noted = Some(now);
        Some(IdleNote::Idle(now - since))
    }
}

/// Logs an [`IdleNote`] with what the game shows (reads that fail are left out).
fn note_idle(bot: &Bot, note: IdleNote) {
    let idle = match note {
        IdleNote::Resumed(d) => {
            bot.note(format!(
                "Skill timer: attacking again after {} s without a target.",
                d.as_secs()
            ));
            return;
        }
        IdleNote::Idle(d) => d,
    };
    let state = match player::state(bot) {
        Ok(0) => "dead",
        Ok(1) => "alive, idle",
        Ok(2) => "alive, in combat",
        _ => "state unknown",
    };
    let hp = player::health(bot).unwrap_or_default();
    let max_hp = player::max_health(bot).unwrap_or_default();
    let map = map::full_name(bot).unwrap_or_default();
    let cell = player::cell(bot).unwrap_or_default();
    let pad = player::pad(bot).unwrap_or_default();
    let monsters = monsters::current_monsters(bot).unwrap_or_default();
    let living = monsters.iter().filter(|m| m.alive()).count();
    bot.note(format!(
        "Skill timer: no target for {} s ({state}, HP {hp}/{max_hp}, /{map} {cell} {pad}, \
         {living} of {} monsters in the cell alive, attacks stopped: {}).",
        idle.as_secs(),
        monsters.len(),
        combat::stop_attacking(bot),
    ));
}

fn skill_timer(weak: &Weak<Bot>, shared: &SkillShared, cancel: &AtomicBool) {
    let mut cache: Option<Vec<Skill>> = None;
    let mut last_rank = -1;
    let mut idle = IdleWatch::default();
    if let Some(bot) = weak.upgrade()
        && let Ok(list) = skills(&bot)
        && !list.is_empty()
    {
        cache = Some(list);
    }
    loop {
        let Some(bot) = weak.upgrade() else { return };
        let result = (|| -> BotResult<bool> {
            while shared.paused.load(Ordering::Relaxed) {
                if !nap(&bot, SKILL_INTERVAL, cancel)? {
                    return Ok(false);
                }
            }
            if cancel.load(Ordering::Acquire) {
                return Ok(false);
            }
            if combat::stop_attacking(&bot) {
                // VibeSkua `_counterAttack.WaitOne(10000)`: wait for the counter attack to fade.
                // Turu: the 10 s are for a stop set by hand; a counter attack the bot follows
                // itself has its own deadline (`crate::counter_attack`), as one can take 9.7 s.
                let mut tries = COUNTER_ATTACK_WAIT / SKILL_INTERVAL;
                while combat::stop_attacking(&bot) {
                    if bot.combat.stopped_by_hand() && !combat::counter_holds(&bot) {
                        if tries == 0 || bot.combat.take_faded() {
                            bot.combat.end_stop_by_hand();
                            break;
                        }
                        tries -= 1;
                    }
                    if !nap(&bot, SKILL_INTERVAL, cancel)? {
                        return Ok(false);
                    }
                }
            }
            let Some((provider, use_mode)) = current(shared) else {
                return nap(&bot, SKILL_INTERVAL, cancel);
            };
            // One read for the tick (docs/HOST_SWF_PROPOSAL.md M4): alive, logged in, loaded,
            // the class rank and, unless attacking without one, the target.
            let without_target = bot.opts().attack_without_target;
            let snap = player::snapshot(&bot, !without_target)?;
            if !snap.alive() {
                provider.lock().on_player_death();
            }
            if provider.lock().reset_on_target {
                let target = if without_target {
                    player::target(&bot)?
                } else {
                    snap.target()
                };
                provider.lock().on_target_reset(target.as_ref());
            }
            let attack = (without_target || snap.has_target()) && snap.loaded && snap.playing();
            if let Some(note) = idle.update(Instant::now(), attack) {
                note_idle(&bot, note);
            }
            if attack {
                // A class rank-up enables skills: refresh the cached action bar.
                if snap.rank > last_rank || cache.is_none() {
                    let list = skills(&bot)?;
                    if !list.is_empty() {
                        cache = Some(list);
                    }
                }
                last_rank = snap.rank;
                poll(&bot, shared, &provider, use_mode, &cache, cancel)?;
            }
            nap(&bot, SKILL_INTERVAL, cancel)
        })();
        match result {
            Ok(true) => {}
            Ok(false) | Err(BotError::Stopped) => break,
            Err(e) => {
                tracing::debug!("Skill timer: {e}");
                if !matches!(nap(&bot, SKILL_INTERVAL, cancel), Ok(true)) {
                    break;
                }
            }
        }
    }
    // VibeSkua `AdvancedSkillProvider.Stop`: cancel the auto attack and the target. Done
    // here (not in `SkillRunner::stop`, which may run on the UI thread), off the script.
    mark_script_thread(false);
    if let Some(bot) = weak.upgrade() {
        let _ = bot
            .flash
            .call_game_function("world.cancelAutoAttack", vec![]);
        let _ = bot.flash.call_game_function("world.cancelTarget", vec![]);
    }
    if let Some((provider, _)) = current(shared) {
        let mut p = provider.lock();
        p.last_target_key = None;
        p.reset();
    }
}

/// VibeSkua `ScriptSkill._Poll`.
fn poll(
    bot: &Bot,
    shared: &SkillShared,
    provider: &Mutex<SkillProvider>,
    use_mode: SkillUseMode,
    cache: &Option<Vec<Skill>>,
    cancel: &AtomicBool,
) -> BotResult<()> {
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }

    let Some((index, slot)) = provider.lock().next_skill() else {
        return Ok(());
    };
    let can_use = can_use_skill(bot, slot)?;
    let decision = provider.lock().should_use(bot, index, can_use)?;
    let slot = match decision {
        Some(true) => slot,
        None => match provider.lock().next_skill() {
            Some((_, slot)) => slot,
            None => return Ok(()),
        },
        Some(false) => return Ok(()),
    };
    let usable = cache
        .as_ref()
        .and_then(|c| c.get(slot as usize))
        .is_none_or(|s| s.is_ok);
    if !usable {
        return Ok(());
    }
    let without_target = bot.opts().attack_without_target;
    match use_mode {
        SkillUseMode::UseIfAvailable => {
            if (without_target || can_use_skill(bot, slot)?) && !combat::stop_attacking(bot) {
                use_skill(bot, slot)?;
            }
        }
        SkillUseMode::WaitForCooldown => {
            if (without_target || wait_for_cooldown(bot, shared, slot, cancel)?)
                && !combat::stop_attacking(bot)
            {
                use_skill(bot, slot)?;
            }
        }
    }
    Ok(())
}

/// VibeSkua `Wait.ForTrue(() => CanUseSkill(skill), SkillTimeout, SkillInterval)`; also ends
/// when the timer is stopped, or the skill turns out to be locked ([`skill_locked`]).
fn wait_for_cooldown(
    bot: &Bot,
    shared: &SkillShared,
    slot: i64,
    cancel: &AtomicBool,
) -> BotResult<bool> {
    let timeout = shared.timeout.load(Ordering::Relaxed);
    let mut tries = 0;
    loop {
        if crate::api::wait::safe(can_use_skill(bot, slot))? {
            return Ok(true);
        }
        // Turu: VibeSkua waits its whole timeout for a skill a monster locked, so a locked skill
        // held the rotation up for its 45 s. Looked at on every try: the lock lands after the wait
        // for the cooldown has begun.
        if crate::api::wait::safe(skill_locked(bot, slot))? {
            return Ok(false);
        }
        if timeout > 0 && tries >= timeout {
            return Ok(false);
        }
        if !nap(bot, SKILL_INTERVAL, cancel)? {
            return Ok(false);
        }
        tries += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_update_adds_published_sets_and_keeps_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::Paths {
            root: dir.path().to_owned(),
        };
        paths.sync_advanced_skills().unwrap();
        let user_file = paths.user_advanced_skills_file();
        let mut user: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&user_file).unwrap()).unwrap();
        user["ArchMage"]["Base"]["skillTimeout"] = 777.into();
        std::fs::write(&user_file, user.to_string()).unwrap();
        let set = r#"{ "skillUseMode": "UseIfAvailable", "skillTimeout": 250, "skills": [] }"#;
        let published = format!(
            r#"{{ "ArchMage": {{ "Base": {set}, "TuruTest": {set} }}, "TuruTestClass": {{ "Base": {set} }} }}"#
        );
        let mut settings = crate::settings::AppSettings {
            auto_update_advance_skill_sets_updates: false,
            ..Default::default()
        };
        let added = startup_skill_sets(&paths, &settings, || panic!("not downloaded")).unwrap();
        assert_eq!(added, None, "needs both switches");

        settings.auto_update_advance_skill_sets_updates = true;
        let before = skill_sets_generation();
        let added = startup_skill_sets(&paths, &settings, || Ok(published.clone())).unwrap();
        assert_eq!(added, Some(2));
        assert!(skill_sets_generation() > before);
        let sets = load_advanced_skills(&paths);
        let base = find_skill_set(&sets, "ArchMage", "Base").unwrap();
        assert_eq!(base.skill_timeout, 777, "the user's set is kept");
        assert!(
            find_skill_set(&sets, "ArchMage", "TuruTest").is_some_and(|s| s.mode == "TuruTest")
        );
        assert!(find_skill_set(&sets, "TuruTestClass", "Base").is_some());
        assert_eq!(
            std::fs::read_to_string(paths.default_advanced_skills_file()).unwrap(),
            published
        );

        let again = startup_skill_sets(&paths, &settings, || Ok(published.clone())).unwrap();
        assert_eq!(again, Some(0));
        let bad = startup_skill_sets(&paths, &settings, || Ok("<html>".into()));
        assert!(bad.is_err());
        let failed = startup_skill_sets(&paths, &settings, || Err("offline".into()));
        assert_eq!(failed, Err("offline".into()));
        assert_eq!(
            load_advanced_skills(&paths).len(),
            sets.len(),
            "failures change nothing"
        );
    }

    #[test]
    fn ensure_skill_set_adds_a_base_set_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::Paths {
            root: dir.path().to_owned(),
        };
        paths.sync_advanced_skills().unwrap();
        let before = load_advanced_skills(&paths);
        let generation = skill_sets_generation();

        assert!(!ensure_skill_set(&paths, "").unwrap());
        assert!(!ensure_skill_set(&paths, &before[0].class_name.clone()).unwrap());
        assert_eq!(
            load_advanced_skills(&paths),
            before,
            "existing classes are left alone"
        );

        assert!(ensure_skill_set(&paths, "Turu Test Class").unwrap());
        assert!(skill_sets_generation() > generation);
        let after = load_advanced_skills(&paths);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after[..before.len()], before[..], "the other sets are kept");
        assert_eq!(after.last(), Some(&default_skill_set("Turu Test Class")));
        assert!(!ensure_skill_set(&paths, "Turu Test Class").unwrap());
        assert_eq!(load_advanced_skills(&paths).len(), after.len());

        std::fs::write(paths.user_advanced_skills_file(), "not json").unwrap();
        assert!(ensure_skill_set(&paths, "Other").is_err());
        assert_eq!(
            std::fs::read_to_string(paths.user_advanced_skills_file()).unwrap(),
            "not json"
        );
    }

    #[test]
    fn idle_stretches_are_logged_once_then_every_interval_and_when_they_end() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut watch = IdleWatch::default();

        assert_eq!(watch.update(at(0), true), None);
        assert_eq!(watch.update(at(1), false), None);
        assert_eq!(watch.update(at(120), false), None);
        assert_eq!(
            watch.update(at(121), false),
            Some(IdleNote::Idle(Duration::from_secs(120)))
        );
        assert_eq!(watch.update(at(200), false), None);
        assert_eq!(
            watch.update(at(721), false),
            Some(IdleNote::Idle(Duration::from_secs(720)))
        );
        assert_eq!(
            watch.update(at(730), true),
            Some(IdleNote::Resumed(Duration::from_secs(729)))
        );

        // A short stretch that was never logged ends quietly.
        assert_eq!(watch.update(at(740), false), None);
        assert_eq!(watch.update(at(800), true), None);
    }
}
