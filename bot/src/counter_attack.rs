//! Which monsters counter attacks now, and so whether to hold attacks (VibeSkua
//! `EnableCounterHandler`; the pause itself is `api::combat`'s).
//!
//! Turu: VibeSkua only looks at two messages, whoever they're about: "prepares a counter attack!"
//! stops attacks, the "Counter Attack" aura's end starts them again, and 10 s end the wait. As
//! recorded on Undead Raxgore (`/doomvaultb`):
//!
//! * the warning comes 1.9 to 3.1 s before the aura, which lasts 6 s, so up to 9.7 s in all;
//! * a boss killed after its warning never counters, and no end is ever sent;
//! * joining a room in the middle of one tells it only in the `moveToArea`'s `monBranch`;
//! * the room's other cells send theirs too.
//!
//! So a counter is kept per monster, wherever it is, with its own deadline, and holds your
//! attacks while you're in that monster's cell.
//!
//! Fed on the player's thread while it is locked: nothing here calls Flash or blocks.

use crate::control::ClockTime;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

const AURA: &str = "Counter Attack";
const WARNING: &str = "prepares a counter attack";

/// How long after its warning a counter has to start (1.9 to 3.1 s as recorded).
const WARNING_TIME: Duration = Duration::from_secs(5);
/// How long past the aura's length its end may come (6.3 to 6.5 s for the 6 s one).
const LATE_END: Duration = Duration::from_millis(1500);
/// The aura's length when the packet doesn't tell it.
const USUAL_LENGTH: f64 = 6.0;
/// The longest one waited for: an aura of that name that never ends mustn't end the fight.
const LONGEST: f64 = 15.0;

/// A counter attack's change, as a packet tells it. The monster is its map ID, `None` when the
/// packet doesn't say.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Change {
    /// The monster "prepares a counter attack"; with its cell, when told.
    Warned(Option<i64>, Option<String>),
    /// The aura is up, for this many seconds.
    Started(Option<i64>, f64),
    /// The aura is gone.
    Faded(Option<i64>),
    /// The monster died: no end follows.
    Died(i64),
}

#[derive(Debug, Clone)]
struct Counter {
    /// The monster's cell; `None` when unknown, which counts as yours.
    cell: Option<String>,
    until: ClockTime,
    /// The script said to attack again (`stopAttacking = false`), or you died: this counter
    /// holds nothing any more.
    dismissed: bool,
}

/// The room's counter attacks.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    /// Your cell, when known.
    cell: Option<String>,
    /// Each monster's cell, by map ID.
    cells: HashMap<i64, String>,
    active: HashMap<Option<i64>, Counter>,
}

impl Counters {
    /// A `moveToArea` packet: the room's monsters, those countering already, and your cell
    /// (`me`, your username).
    pub(crate) fn on_room(&mut self, data: &Value, me: Option<&str>, now: ClockTime) {
        *self = Self::default();
        self.cell = me.and_then(|me| {
            items(data.get("uoBranch"))
                .find(|p| {
                    ["uoName", "strUsername"].iter().any(|key| {
                        p.get(key)
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case(me))
                    })
                })
                .and_then(|p| cell_of(p.get("strFrame")))
        });
        for monster in items(data.get("monmap")) {
            if let (Some(id), Some(cell)) = (
                number(monster.get("MonMapID")),
                cell_of(monster.get("strFrame")),
            ) {
                self.cells.insert(id as i64, cell);
            }
        }
        for monster in items(data.get("monBranch")) {
            // `"au": [["Counter Attack", icon, seconds left, stacks, ?, its length], ...]`.
            let left = items(monster.get("au"))
                .find(|aura| aura.get(0).and_then(Value::as_str) == Some(AURA))
                .map(|aura| number(aura.get(2)));
            if let (Some(id), Some(left)) = (number(monster.get("MonMapID")), left) {
                let left = left.unwrap_or(USUAL_LENGTH);
                self.apply(&Change::Started(Some(id as i64), left), now);
            }
        }
    }

    /// The cell you're in, told more than once; whether you left another.
    pub(crate) fn on_cell(&mut self, cell: &str) -> bool {
        // Between two maps there's none to tell.
        if cell.is_empty() {
            return false;
        }
        let cell = Some(cell.to_owned());
        let left = !same_cell(&self.cell, &cell);
        self.cell = cell;
        left
    }

    /// Takes `change` in; whether it's about a monster in your cell.
    pub(crate) fn apply(&mut self, change: &Change, now: ClockTime) -> bool {
        match change {
            Change::Warned(id, cell) => {
                let counter = Counter {
                    cell: cell.clone().or_else(|| self.cell_of_monster(*id)),
                    until: now + WARNING_TIME,
                    dismissed: false,
                };
                let here = self.here(&counter);
                self.active.insert(*id, counter);
                here
            }
            Change::Started(id, length) => {
                // The one it was warned of, by a packet that may not have named the monster.
                let warned = self.take(*id);
                let length = if *length > 0.0 { *length } else { USUAL_LENGTH };
                let counter = Counter {
                    cell: self
                        .cell_of_monster(*id)
                        .or_else(|| warned.as_ref().and_then(|w| w.cell.clone())),
                    until: now + Duration::from_secs_f64(length.min(LONGEST)) + LATE_END,
                    dismissed: warned.is_some_and(|w| w.dismissed),
                };
                let here = self.here(&counter);
                self.active.insert(*id, counter);
                here
            }
            Change::Faded(id) => {
                let warned = self.take(*id);
                let cell = self
                    .cell_of_monster(*id)
                    .or_else(|| warned.and_then(|w| w.cell));
                if id.is_none() {
                    // Which one ended isn't told: any of your cell's.
                    let mine = self.cell.clone();
                    self.active.retain(|_, c| !same_cell(&mine, &c.cell));
                }
                same_cell(&self.cell, &cell)
            }
            Change::Died(id) => {
                self.active.remove(&Some(*id));
                same_cell(&self.cell, &self.cell_of_monster(Some(*id)))
            }
        }
    }

    /// Takes out the monster's counter, else the one of its cell whose monster wasn't named.
    fn take(&mut self, id: Option<i64>) -> Option<Counter> {
        self.active.remove(&id).or_else(|| {
            let unnamed = self.active.get(&None)?;
            same_cell(&self.cell_of_monster(id), &unnamed.cell)
                .then(|| self.active.remove(&None))
                .flatten()
        })
    }

    /// Drops the counters past their deadline; whether one of them held your attacks.
    pub(crate) fn expire(&mut self, now: ClockTime) -> bool {
        let mine = self.cell.clone();
        let mut held = false;
        self.active.retain(|_, c| {
            let over = c.until <= now;
            held |= over && !c.dismissed && same_cell(&mine, &c.cell);
            !over
        });
        held
    }

    /// The counters of your cell hold nothing from here on.
    pub(crate) fn dismiss(&mut self) {
        let mine = self.cell.clone();
        for counter in self.active.values_mut() {
            counter.dismissed |= same_cell(&mine, &counter.cell);
        }
    }

    /// Whether a monster in your cell counters (or is about to).
    pub(crate) fn any_here(&self) -> bool {
        self.active.values().any(|c| !c.dismissed && self.here(c))
    }

    fn here(&self, counter: &Counter) -> bool {
        same_cell(&self.cell, &counter.cell)
    }

    fn cell_of_monster(&self, id: Option<i64>) -> Option<String> {
        self.cells.get(&id?).cloned()
    }
}

/// The counter attacks' changes in a `ct` packet.
pub(crate) fn changes(data: &Value) -> Vec<Change> {
    let mut out = Vec::new();
    for anim in items(data.get("anims")) {
        let warns = anim
            .get("msg")
            .and_then(Value::as_str)
            .is_some_and(|m| m.contains(WARNING));
        if warns && let Some(id) = monster(anim.get("cInf")) {
            out.push(Change::Warned(id, cell_of(anim.get("strFrame"))));
        }
    }
    for entry in items(data.get("a")) {
        out.extend(aura_change(entry));
    }
    for (id, fields) in data
        .get("m")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if let Ok(id) = id.trim().parse()
            && dead(fields)
        {
            out.push(Change::Died(id));
        }
    }
    out
}

/// An aura packet's entry (`{"cmd": "aura++", "tInf": "m:48", "auras": [...]}`) about a
/// monster's counter attack.
pub(crate) fn aura_change(entry: &Value) -> Option<Change> {
    let aura = items(entry.get("auras"))
        .chain(entry.get("aura"))
        .find(|a| a.get("nam").and_then(Value::as_str) == Some(AURA))?;
    let id = monster(entry.get("tInf"))?;
    match entry.get("cmd").and_then(Value::as_str).unwrap_or_default() {
        "aura+" | "aura++" => Some(Change::Started(
            id,
            number(aura.get("dur")).unwrap_or(USUAL_LENGTH),
        )),
        // Its stacks changed, or only `* IMMUNE *` floating text.
        "aura=" | "aura*" => None,
        // VibeSkua takes a single `aura` for the end, whatever its command.
        _ => entry.get("aura").map(|_| Change::Faded(id)),
    }
}

/// A monster's fields (`ct`'s `m`) say it's dead.
fn dead(fields: &Value) -> bool {
    number(fields.get("intHP")).is_some_and(|hp| hp <= 0.0)
        || number(fields.get("intState")) == Some(0.0)
}

/// `m:48` is monster 48, nothing is a monster that isn't named; `None` for a player (`p:7`).
fn monster(reference: Option<&Value>) -> Option<Option<i64>> {
    match reference.and_then(Value::as_str) {
        None | Some("") => Some(None),
        Some(text) => text
            .strip_prefix("m:")
            .map(|id| id.trim().parse::<i64>().ok()),
    }
}

/// An unknown cell counts as the same: better a needless wait than a reflected hit.
fn same_cell(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    }
}

fn cell_of(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
}

/// The values of a list, which the server may send as an object.
fn items(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    let list = value.and_then(Value::as_array).into_iter().flatten();
    let object = value.and_then(Value::as_object).into_iter().flatten();
    list.chain(object.map(|(_, v)| v))
}

fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(secs: f64) -> ClockTime {
        ClockTime::default() + Duration::from_secs_f64(100.0 + secs)
    }

    /// `/doomvaultb` as joined: you're in Enter, Undead Raxgore in r26.
    fn room(auras: Value) -> Value {
        json!({
            "cmd": "moveToArea",
            "uoBranch": [{ "uoName": "questwalker", "strFrame": "Enter" }],
            "monmap": [
                { "MonMapID": 1, "MonID": 1218, "strFrame": "Enter" },
                { "MonMapID": 48, "MonID": 1226, "strFrame": "r26" }
            ],
            "monBranch": [{ "MonMapID": 48, "intHP": 710684, "au": auras }]
        })
    }

    /// In r26 with Raxgore.
    fn beside_it() -> Counters {
        let mut c = Counters::default();
        c.on_room(&room(json!([])), Some("Questwalker"), at(0.0));
        c.on_cell("r26");
        c
    }

    fn feed(c: &mut Counters, packet: &Value, now: f64) {
        c.expire(at(now));
        for change in changes(packet) {
            c.apply(&change, at(now));
        }
    }

    fn warning() -> Value {
        json!({ "cmd": "ct", "anims": [{
            "cInf": "m:48", "tInf": "p:7", "animStr": "Charge", "strFrame": "r26", "fx": "",
            "msg": "<mon> prepares a counter attack!!"
        }] })
    }

    fn start() -> Value {
        json!({ "cmd": "ct",
            "anims": [{ "cInf": "m:48", "tInf": "m:48", "strFrame": "r26", "animStr": "Reflect",
                "msg": "<mon> is countering all attacks!" }],
            "a": [{ "cmd": "aura++", "tInf": "m:48", "cInf": "m:48",
                "auras": [{ "nam": "Counter Attack", "dur": 6, "t": "s", "isNew": true }] }]
        })
    }

    fn end() -> Value {
        json!({ "cmd": "ct", "a": [
            { "cmd": "aura--", "tInf": "m:48", "aura": { "nam": "Counter Attack" } }
        ] })
    }

    #[test]
    fn the_longest_recorded_counter_holds_from_its_warning_to_its_end() {
        let mut c = beside_it();
        feed(&mut c, &warning(), 0.0);
        assert!(c.any_here());
        feed(&mut c, &start(), 3.1);
        assert!(!c.expire(at(9.5)) && c.any_here());
        feed(&mut c, &end(), 9.6);
        assert!(!c.any_here());
    }

    #[test]
    fn a_counter_whose_start_or_end_never_comes_runs_out() {
        let mut c = beside_it();
        feed(&mut c, &warning(), 0.0);
        assert!(!c.expire(at(4.9)));
        assert!(c.expire(at(5.0)));
        assert!(!c.any_here());

        feed(&mut c, &start(), 10.0);
        assert!(!c.expire(at(17.4)));
        assert!(c.expire(at(17.5)));

        // An aura of that name that stays on doesn't end the fight.
        c.apply(&Change::Started(Some(48), 9999.0), at(20.0));
        assert!(c.expire(at(20.0 + LONGEST + 1.5)));
    }

    #[test]
    fn a_monster_killed_after_its_warning_counters_no_more() {
        let mut c = beside_it();
        feed(&mut c, &warning(), 0.0);
        let hit = json!({ "cmd": "ct", "m": { "48": { "intHP": 5120 } } });
        feed(&mut c, &hit, 0.4);
        assert!(c.any_here());
        let killed = json!({ "cmd": "ct", "m": { "48": { "intState": 0, "intHP": 0 } } });
        feed(&mut c, &killed, 0.8);
        assert!(!c.any_here());
    }

    #[test]
    fn a_counter_going_on_when_you_join_holds_once_you_are_in_its_cell() {
        let mut c = Counters::default();
        let going_on = json!([
            ["Decay", "i", 1.9, 1, 0, 3],
            ["Counter Attack", "", 3.8, 1, 0, 6]
        ]);
        c.on_room(&room(going_on), Some("Questwalker"), at(0.0));
        assert!(!c.any_here(), "it's in r26, you're in Enter");
        c.on_cell("r26");
        assert!(c.any_here());
        assert!(c.on_cell("Enter"));
        assert!(!c.on_cell(""));
        assert!(!c.any_here());
        c.on_cell("r26");
        assert!(c.expire(at(5.3)), "3.8 s left, and 1.5");
    }

    #[test]
    fn other_cells_monsters_and_players_auras_hold_nothing() {
        let mut c = beside_it();
        c.on_cell("Enter");
        feed(&mut c, &warning(), 0.0);
        feed(&mut c, &start(), 2.0);
        assert!(!c.any_here());
        c.on_cell("r26");
        let mine = json!({ "a": [
            { "cmd": "aura--", "tInf": "p:7", "aura": { "nam": "Counter Attack" } }
        ] });
        assert_eq!(changes(&mine), []);
        let stacks = json!({ "a": [
            { "cmd": "aura=", "tInf": "m:48", "aura": { "nam": "Counter Attack", "stk": 2 } }
        ] });
        assert_eq!(changes(&stacks), []);
        let other = json!({ "a": [
            { "cmd": "aura--", "tInf": "m:1", "aura": { "nam": "Counter Attack" } }
        ] });
        feed(&mut c, &other, 3.0);
        assert!(c.any_here(), "another monster's ended");
    }

    #[test]
    fn a_dismissed_counter_stays_dismissed_until_the_next_warning() {
        let mut c = beside_it();
        feed(&mut c, &warning(), 0.0);
        c.dismiss();
        assert!(!c.any_here());
        feed(&mut c, &start(), 2.0);
        assert!(!c.any_here());
        feed(&mut c, &end(), 8.0);
        feed(&mut c, &warning(), 20.0);
        assert!(c.any_here());
    }

    /// A warning that didn't name its monster is one of its own cell's.
    #[test]
    fn another_cells_monster_doesnt_end_an_unnamed_counter() {
        for change in [Change::Started(Some(1), 6.0), Change::Faded(Some(1))] {
            let mut c = beside_it();
            c.apply(&Change::Warned(None, Some("r26".into())), at(0.0));
            c.apply(&change, at(1.0));
            assert!(c.any_here(), "{change:?} is Enter's");
            c.apply(&Change::Faded(Some(48)), at(2.0));
            assert!(!c.any_here());
        }
    }
}
