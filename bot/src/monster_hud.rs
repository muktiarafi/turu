//! The Monster HUD's table (Turu: VibeSkua has none): the HP of every monster in your cell, kept
//! from the packets without polling the game, so a fight like Ultra Gramiel's two Grace Crystals
//! (400 HP each, which have to go down together) can be read at a glance:
//!
//! * `moveToArea`: a new room, its monsters (`monBranch`: HP, max, state; `monmap`: their cells;
//!   `mondef`: their names) and your cell (your `uoBranch` entry);
//! * `ct`'s `m`: a monster's HP, its death (`intHP` 0 or `intState` 0);
//! * `mtls` (JSON and string): a monster's HP and max, its respawn;
//! * the `moveToCell` you send, and your own `uotls` with a `strFrame`: your cell;
//! * the `gar` you send: the monster you attack.
//!
//! Monsters of one name in your cell are a group (the two Grace Crystals): [`MonsterHud::snapshot`]
//! gives their HP gap while all live, and how long since the first one died while another still
//! lives (Gramiel's crystals explode five seconds after one breaks). The game is read
//! ([`MonsterHud::refresh`], by the bot's timer, at most once a second) only for what the packets
//! can't say: the room when the HUD is switched on in it, a monster or your cell they didn't give,
//! and once per cell where the group's monsters stand, to call them Left and Right.

use crate::Bot;
use crate::error::BotResult;
use parking_lot::Mutex;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Reads of a cell's places before the HUD settles for map IDs.
const PLACE_TRIES: u8 = 5;

/// A group's gap is wide (worth balancing) above this share of its max HP: 20 of a Grace
/// Crystal's 400, where Turu's Lone Wolf script starts balancing them.
pub const WIDE_GAP: f64 = 0.05;

/// Shows or hides the Monster HUD (Application options' `showMonsterHud`, saved at once).
pub fn set_shown(bot: &Bot, on: bool) {
    bot.settings.write().show_monster_hud = on;
    bot.save_settings();
    if on {
        bot.monster_hud.start();
    } else {
        bot.monster_hud.clear();
    }
}

#[derive(Debug, Clone, Default)]
struct Entry {
    /// `MonMapID`.
    map_id: i64,
    /// `strMonName`; empty until known.
    name: String,
    cell: String,
    hp: Option<i64>,
    /// 0 when not known.
    max_hp: i64,
    /// `intState`: 0 dead.
    state: Option<i64>,
    /// When the HUD saw it die; `None` alive, or dead since before the HUD saw it.
    died: Option<Instant>,
    /// Where it stands across the screen (`pMC.x`), read once per cell.
    x: Option<f64>,
}

impl Entry {
    fn dead(&self) -> bool {
        self.hp == Some(0) || self.state == Some(0)
    }

    /// `intHP`, `intHPMax`, `intState` from a packet or a read. Dying keeps when; coming back
    /// (a respawn after a wipe) forgets it. A monster comes back whole: a state alone brings
    /// its HP back to its max.
    fn apply(&mut self, fields: &Map<String, Value>, now: Instant) {
        let was_dead = self.dead();
        let hp = num(fields.get("intHP"));
        if let Some(hp) = hp {
            self.hp = Some(hp.max(0));
        }
        if let Some(max) = num(fields.get("intHPMax")) {
            self.max_hp = max.max(0);
        }
        match num(fields.get("intState")) {
            Some(state) => {
                self.state = Some(state);
                if state != 0 && hp.is_none() && self.hp == Some(0) && self.max_hp > 0 {
                    self.hp = Some(self.max_hp);
                }
            }
            // HP back without a state: it lives (a respawn that sent only its HP).
            None if hp.is_some_and(|hp| hp > 0) && self.state == Some(0) => self.state = Some(1),
            None => {}
        }
        match (was_dead, self.dead()) {
            (false, true) => self.died = Some(now),
            (true, false) => self.died = None,
            _ => {}
        }
    }
}

#[derive(Debug, Default)]
struct Table {
    /// In the map's order (`MonMapID`).
    monsters: Vec<Entry>,
    /// Your cell; `None` until known.
    cell: Option<String>,
    /// The monster you last attacked.
    target: Option<i64>,
    /// The packets left something unknown: the timer reads the room.
    stale: bool,
    /// Counts [`Table::mark_stale`], so a read doesn't clear a mark that came while it ran.
    stale_marks: u64,
    /// The cell whose monsters' places were read (or given up on).
    placed: Option<String>,
    /// Reads of this cell's places that missed one (a monster not drawn yet).
    place_tries: u8,
    /// You died (your `intState` 0): coming back reads the room.
    me_dead: bool,
    /// Counts the tables a room change or a clear started, so a read begun in one room isn't
    /// written into the next.
    generation: u64,
}

impl Table {
    fn get_mut(&mut self, map_id: i64) -> Option<&mut Entry> {
        self.monsters.iter_mut().find(|m| m.map_id == map_id)
    }

    fn mark_stale(&mut self) {
        self.stale = true;
        self.stale_marks += 1;
    }

    /// You are in `cell`: another cell's places are read anew, and the game drops your target.
    fn set_cell(&mut self, cell: &str) {
        if self.cell.as_deref() != Some(cell) {
            self.place_tries = 0;
            self.target = None;
            self.cell = Some(cell.to_owned());
        }
    }
}

/// The monsters in your cell, for the HUD.
#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    pub cell: String,
    pub alive: usize,
    /// Groups' members next to each other, otherwise in the map's order.
    pub rows: Vec<MonsterView>,
    pub groups: Vec<GroupView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonsterView {
    pub map_id: i64,
    pub name: String,
    /// In a group: `Left`, `Middle`, `Right` by where it stands, else `#<map id>`.
    pub tag: Option<String>,
    /// `None` when not known.
    pub hp: Option<i64>,
    /// 0 when not known.
    pub max_hp: i64,
    pub dead: bool,
    /// The monster you attack.
    pub target: bool,
}

/// Monsters of one name in your cell: `rows[first..first + len]`.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupView {
    pub first: usize,
    pub len: usize,
    pub state: GroupState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GroupState {
    /// All alive: the most HP less the least, and the one with the most (`None` when even).
    Gap {
        gap: i64,
        /// Over [`WIDE_GAP`] of the max.
        wide: bool,
        higher: Option<i64>,
    },
    /// Some died, some live: how long since the first died (`None` when it died before the HUD
    /// saw it).
    Broke { ago: Option<Duration> },
    /// All dead.
    Down,
}

#[derive(Debug, Default)]
pub struct MonsterHud {
    table: Mutex<Table>,
    /// Following the packets (the HUD shown). Off, the handlers return at this check.
    active: AtomicBool,
}

impl MonsterHud {
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Starts following the packets (the HUD shown); the room is read once.
    pub fn start(&self) {
        if !self.active.swap(true, Ordering::Relaxed) {
            self.table.lock().mark_stale();
        }
    }

    /// Forgets everything and stops following the packets (the HUD hidden, a logout).
    pub fn clear(&self) {
        self.active.store(false, Ordering::Relaxed);
        let mut table = self.table.lock();
        *table = Table {
            generation: table.generation + 1,
            ..Table::default()
        };
    }

    /// A `moveToArea` packet: the room's monsters and your cell (`me`, your username).
    pub fn on_room(&self, data: &Value, me: Option<&str>) {
        if !self.is_active() {
            return;
        }
        let list = |key: &str| -> Vec<Map<String, Value>> {
            match data.get(key) {
                Some(Value::Array(items)) => {
                    items.iter().filter_map(Value::as_object).cloned().collect()
                }
                Some(Value::Object(items)) => items
                    .values()
                    .filter_map(Value::as_object)
                    .cloned()
                    .collect(),
                _ => Vec::new(),
            }
        };
        let names: HashMap<i64, String> = list("mondef")
            .iter()
            .filter_map(|d| {
                Some((
                    num(d.get("MonID"))?,
                    d.get("strMonName")?.as_str()?.to_owned(),
                ))
            })
            .collect();
        let now = Instant::now();
        let mut monsters: Vec<Entry> = list("monmap")
            .iter()
            .filter_map(|m| {
                Some(Entry {
                    map_id: num(m.get("MonMapID"))?,
                    name: num(m.get("MonID"))
                        .and_then(|id| names.get(&id).cloned())
                        .unwrap_or_default(),
                    cell: text(m.get("strFrame")),
                    ..Entry::default()
                })
            })
            .collect();
        for leaf in list("monBranch") {
            if let Some(entry) = num(leaf.get("MonMapID"))
                .and_then(|id| monsters.iter_mut().find(|m| m.map_id == id))
            {
                entry.apply(&leaf, now);
                entry.died = None;
            }
        }
        monsters.sort_by_key(|m| m.map_id);
        let cell = me.and_then(|me| {
            list("uoBranch")
                .into_iter()
                .find(|p| name_of(p).is_some_and(|n| n.eq_ignore_ascii_case(me)))
                .map(|p| text(p.get("strFrame")))
                .filter(|c| !c.is_empty())
        });
        let gaps = cell.is_none() || monsters.iter().any(|m| m.name.is_empty() || m.hp.is_none());
        let mut table = self.table.lock();
        *table = Table {
            monsters,
            cell,
            stale: gaps,
            generation: table.generation + 1,
            ..Table::default()
        };
    }

    /// `ct`'s `m` object: each monster's changed `intHP`, `intState`.
    pub fn on_monsters(&self, monsters: &Map<String, Value>) {
        if !self.is_active() {
            return;
        }
        let now = Instant::now();
        let mut table = self.table.lock();
        for (id, fields) in monsters {
            if let (Ok(id), Some(fields)) = (id.trim().parse::<i64>(), fields.as_object()) {
                update(&mut table, id, fields, now);
            }
        }
    }

    /// An `mtls` packet: monster `id`'s fields (`intHP`, `intHPMax`, `intState`).
    pub fn on_monster(&self, id: i64, fields: &Map<String, Value>) {
        if !self.is_active() {
            return;
        }
        update(&mut self.table.lock(), id, fields, Instant::now());
    }

    /// A string `mtls` (`mtls`, -1, the map ID, `intHP:400,intState:1,...`).
    pub fn on_monster_text(&self, id: &str, update_text: &str) {
        if !self.is_active() {
            return;
        }
        let fields: Map<String, Value> = update_text
            .split(',')
            .filter_map(|pair| pair.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), Value::String(v.trim().to_owned())))
            .collect();
        let known = ["intHP", "intHPMax", "intState"]
            .iter()
            .any(|k| fields.contains_key(*k));
        let mut table = self.table.lock();
        match id.trim().parse::<i64>() {
            // A shape not seen in a capture yet: the game says what it meant.
            Ok(id) if known => update(&mut table, id, &fields, Instant::now()),
            _ => table.mark_stale(),
        }
    }

    /// Your cell: the `moveToCell` you sent, or your own `uotls`' `strFrame`.
    pub fn on_my_cell(&self, cell: &str) {
        if !self.is_active() || cell.is_empty() {
            return;
        }
        self.table.lock().set_cell(cell);
    }

    /// Monsters came back another way than `mtls` (`respawnMon`): the room is read again.
    pub fn on_respawn(&self) {
        if self.is_active() {
            self.table.lock().mark_stale();
        }
    }

    /// Your own `intState`: coming back to life puts you in the spawn cell, which no packet
    /// tells you, so the room is read again.
    pub fn on_my_state(&self, state: i64) {
        if !self.is_active() {
            return;
        }
        let mut table = self.table.lock();
        if state == 0 {
            table.me_dead = true;
        } else if table.me_dead {
            table.me_dead = false;
            table.mark_stale();
        }
    }

    /// A `gar` you sent (`a1>m:1,a1>m:2`): the first monster it hits is the one you attack.
    pub fn on_attack(&self, targets: &str) {
        if !self.is_active() {
            return;
        }
        let first = targets
            .split(',')
            .filter_map(|t| t.split_once('>').map(|(_, at)| at))
            .find_map(|at| {
                at.strip_prefix("m:")
                    .and_then(|id| id.trim().parse::<i64>().ok())
            });
        if let Some(id) = first {
            self.set_target(id);
        }
    }

    /// The monster you attack (also when the HUD's own row was clicked).
    pub fn set_target(&self, map_id: i64) {
        if self.is_active() {
            self.table.lock().target = Some(map_id);
        }
    }

    /// Whether the timer should read the game: the room or your cell unknown, or the places of
    /// your cell's groups not read yet.
    pub fn refresh_due(&self) -> bool {
        if !self.is_active() {
            return false;
        }
        let table = self.table.lock();
        table.stale || (table.cell.is_some() && table.placed != table.cell && has_group(&table))
    }

    /// Reads what the packets left unknown (Flash calls: never from the UI thread or a packet
    /// handler): the map's monsters and your cell, then where your cell's groups stand.
    pub fn refresh(&self, bot: &Bot) -> BotResult<()> {
        let (stale, marks, generation) = {
            let table = self.table.lock();
            (table.stale, table.stale_marks, table.generation)
        };
        if stale {
            let monsters = crate::api::monsters::map_monsters(bot)?;
            let cell = crate::api::player::cell(bot)?;
            let mut table = self.table.lock();
            if table.generation != generation {
                return Ok(());
            }
            let now = Instant::now();
            let old = std::mem::take(&mut table.monsters);
            table.monsters = monsters
                .iter()
                .map(|m| {
                    let kept = old.iter().find(|o| o.map_id == m.map_id);
                    let mut entry = Entry {
                        map_id: m.map_id,
                        name: m.name.clone(),
                        cell: m.cell.clone(),
                        hp: kept.and_then(|k| k.hp),
                        max_hp: kept.map_or(0, |k| k.max_hp),
                        state: kept.and_then(|k| k.state),
                        died: kept.and_then(|k| k.died),
                        x: kept.and_then(|k| k.x),
                    };
                    let mut fields = Map::new();
                    fields.insert("intHP".into(), m.hp.into());
                    fields.insert("intHPMax".into(), m.max_hp.into());
                    fields.insert("intState".into(), m.state.into());
                    entry.apply(&fields, now);
                    if kept.is_none() {
                        // Dead before the HUD saw it: when isn't known.
                        entry.died = None;
                    }
                    entry
                })
                .collect();
            table.monsters.sort_by_key(|m| m.map_id);
            // No cell yet (a map still loading): read again. A mark that came during the read
            // stays, for the next one.
            if !cell.is_empty() {
                table.set_cell(&cell);
                if table.stale_marks == marks {
                    table.stale = false;
                }
            }
        }
        self.place(bot, generation)
    }

    /// Reads where the monsters of your cell's groups stand (`world.monsters[i].pMC.x`), once a
    /// cell. One without a picture (not drawn yet) is read again a few times, then keeps its map
    /// ID for a name.
    fn place(&self, bot: &Bot, generation: u64) -> BotResult<()> {
        let (cell, wanted) = {
            let table = self.table.lock();
            let Some(cell) = table.cell.clone() else {
                return Ok(());
            };
            let wanted = grouped_here(&table);
            if table.placed.as_ref() == Some(&cell) || wanted.is_empty() {
                return Ok(());
            }
            (cell, wanted)
        };
        // A failed read counts as a try too, so a game that can't answer isn't asked forever.
        // The game writes IDs as numbers or strings: each is read on its own.
        let order: Vec<Value> = match bot.flash.select("world.monsters", "objData.MonMapID") {
            Ok(order) => order,
            Err(e) => {
                self.missed_places(&cell, generation);
                return Err(e);
            }
        };
        let mut places = Vec::new();
        for (index, id) in order.iter().enumerate() {
            let Some(id) = num(Some(id)).filter(|id| wanted.contains(id)) else {
                continue;
            };
            let x = bot
                .flash
                .call(
                    "getGameObject",
                    vec![format!("world.monsters.{index}.pMC.x").into()],
                )
                .ok()
                .and_then(|raw| raw.trim().trim_matches('"').parse::<f64>().ok())
                .filter(|x| x.is_finite());
            places.push((id, x));
        }
        let mut table = self.table.lock();
        if table.generation != generation {
            return Ok(());
        }
        if table.cell.as_deref() != Some(cell.as_str()) {
            return Ok(());
        }
        let whole = places.len() == wanted.len() && places.iter().all(|(_, x)| x.is_some());
        for (id, x) in places {
            if let Some(entry) = table.get_mut(id) {
                entry.x = x;
            }
        }
        if whole {
            table.placed = Some(cell);
        } else {
            missed(&mut table, &cell);
        }
        Ok(())
    }

    /// A read of `cell`'s places failed.
    fn missed_places(&self, cell: &str, generation: u64) {
        let mut table = self.table.lock();
        if table.generation == generation && table.cell.as_deref() == Some(cell) {
            missed(&mut table, cell);
        }
    }

    /// The monsters in your cell; `None` while the HUD is off, your cell isn't known or has
    /// no monster.
    pub fn snapshot(&self, now: Instant) -> Option<CellView> {
        if !self.is_active() {
            return None;
        }
        let table = self.table.lock();
        let cell = table.cell.clone()?;
        let here: Vec<&Entry> = table
            .monsters
            .iter()
            .filter(|m| m.cell.eq_ignore_ascii_case(&cell))
            .collect();
        if here.is_empty() {
            return None;
        }
        // Each name's monsters together, where the first of them is.
        let mut names: Vec<String> = Vec::new();
        for m in &here {
            let key = m.name.to_lowercase();
            if !names.contains(&key) {
                names.push(key);
            }
        }
        let mut rows = Vec::with_capacity(here.len());
        let mut groups = Vec::new();
        for key in names {
            let members: Vec<&Entry> = here
                .iter()
                .copied()
                .filter(|m| m.name.to_lowercase() == key)
                .collect();
            let grouped = members.len() > 1 && !key.is_empty();
            let tags = if grouped {
                tags(&members)
            } else {
                vec![None; members.len()]
            };
            if grouped {
                groups.push(GroupView {
                    first: rows.len(),
                    len: members.len(),
                    state: group_state(&members, now),
                });
            }
            for (m, tag) in members.iter().zip(tags) {
                rows.push(MonsterView {
                    map_id: m.map_id,
                    name: if m.name.is_empty() {
                        format!("Monster {}", m.map_id)
                    } else {
                        m.name.clone()
                    },
                    tag,
                    hp: m.hp,
                    max_hp: m.max_hp,
                    dead: m.dead(),
                    target: table.target == Some(m.map_id),
                });
            }
        }
        Some(CellView {
            cell,
            alive: rows.iter().filter(|r| !r.dead).count(),
            rows,
            groups,
        })
    }
}

/// A read of `cell`'s places missed one (its monster not drawn yet): tried again by the timer, up
/// to [`PLACE_TRIES`] times, then the group keeps its map IDs.
fn missed(table: &mut Table, cell: &str) {
    table.place_tries += 1;
    if table.place_tries >= PLACE_TRIES {
        table.placed = Some(cell.to_owned());
    }
}

/// Monster `id`'s changed fields; one the table doesn't know asks for a read.
fn update(table: &mut Table, id: i64, fields: &Map<String, Value>, now: Instant) {
    match table.get_mut(id) {
        Some(entry) => {
            entry.apply(fields, now);
            let (dead, over) = (
                entry.dead(),
                entry.max_hp > 0 && entry.hp.is_some_and(|hp| hp > entry.max_hp),
            );
            if over {
                table.mark_stale();
            }
            // Your target died: the game drops it too.
            if dead && table.target == Some(id) {
                table.target = None;
            }
        }
        None => table.mark_stale(),
    }
}

/// The map IDs of the monsters in your cell that share their name with another there.
fn grouped_here(table: &Table) -> Vec<i64> {
    let Some(cell) = &table.cell else {
        return Vec::new();
    };
    let here: Vec<&Entry> = table
        .monsters
        .iter()
        .filter(|m| m.cell.eq_ignore_ascii_case(cell) && !m.name.is_empty())
        .collect();
    here.iter()
        .filter(|m| {
            here.iter()
                .filter(|o| o.name.eq_ignore_ascii_case(&m.name))
                .count()
                > 1
        })
        .map(|m| m.map_id)
        .collect()
}

fn has_group(table: &Table) -> bool {
    !grouped_here(table).is_empty()
}

/// A group's members called by where they stand, left to right (`Left`, `Right`; `Left`,
/// `Middle`, `Right`), or by their map IDs when a place isn't known, two share one, or there are
/// more than three.
fn tags(members: &[&Entry]) -> Vec<Option<String>> {
    let by_id = || {
        members
            .iter()
            .map(|m| Some(format!("#{}", m.map_id)))
            .collect()
    };
    let xs: Option<Vec<f64>> = members.iter().map(|m| m.x).collect();
    let Some(xs) = xs else {
        return by_id();
    };
    let words: &[&str] = match xs.len() {
        2 => &["Left", "Right"],
        3 => &["Left", "Middle", "Right"],
        _ => return by_id(),
    };
    let mut order: Vec<usize> = (0..xs.len()).collect();
    order.sort_by(|&a, &b| xs[a].total_cmp(&xs[b]));
    if order.windows(2).any(|w| (xs[w[0]] - xs[w[1]]).abs() < 1.0) {
        return by_id();
    }
    let mut out = vec![None; xs.len()];
    for (rank, &i) in order.iter().enumerate() {
        out[i] = Some(words[rank].to_owned());
    }
    out
}

fn group_state(members: &[&Entry], now: Instant) -> GroupState {
    let alive: Vec<&&Entry> = members.iter().filter(|m| !m.dead()).collect();
    if alive.is_empty() {
        return GroupState::Down;
    }
    if alive.len() < members.len() {
        let first_death = members.iter().filter_map(|m| m.died).min();
        return GroupState::Broke {
            ago: first_death.map(|at| now.saturating_duration_since(at)),
        };
    }
    let hps: Vec<(i64, i64)> = alive
        .iter()
        .map(|m| (m.map_id, m.hp.unwrap_or(0)))
        .collect();
    let most = hps
        .iter()
        .max_by_key(|(_, hp)| *hp)
        .copied()
        .unwrap_or_default();
    let least = hps.iter().map(|(_, hp)| *hp).min().unwrap_or_default();
    let gap = most.1 - least;
    let max_hp = members.iter().map(|m| m.max_hp).max().unwrap_or(0);
    GroupState::Gap {
        gap,
        wide: max_hp > 0 && gap as f64 > max_hp as f64 * WIDE_GAP,
        higher: (gap > 0).then_some(most.0),
    }
}

/// A `uoBranch` entry's name as the game shows it: `strUsername`, else `uoName`.
fn name_of(info: &Map<String, Value>) -> Option<&str> {
    ["strUsername", "uoName"]
        .iter()
        .filter_map(|k| info.get(*k).and_then(Value::as_str))
        .find(|n| !n.is_empty())
}

fn num(value: Option<&Value>) -> Option<i64> {
    crate::api::packets::num(value)
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Ultra Gramiel's room as the packet brings it (players made up): the boss and its two
    /// crystals in one cell, you in it.
    fn gramiel() -> MonsterHud {
        let hud = MonsterHud::default();
        hud.start();
        hud.on_room(
            &json!({
                "cmd": "moveToArea",
                "monmap": [
                    {"MonMapID": 1, "MonID": 9001, "strFrame": "Boss"},
                    {"MonMapID": 2, "MonID": 9002, "strFrame": "Boss"},
                    {"MonMapID": 3, "MonID": 9002, "strFrame": "Boss"},
                    {"MonMapID": 4, "MonID": 9003, "strFrame": "Enter"}
                ],
                "mondef": [
                    {"MonID": 9001, "strMonName": "Gramiel the Graceful"},
                    {"MonID": 9002, "strMonName": "Grace Crystal"},
                    {"MonID": 9003, "strMonName": "Training Dummy"}
                ],
                "monBranch": [
                    {"MonMapID": 1, "intHP": 7500000, "intHPMax": 7500000, "intState": 1},
                    {"MonMapID": 2, "intHP": 400, "intHPMax": 400, "intState": 1},
                    {"MonMapID": 3, "intHP": 400, "intHPMax": 400, "intState": 1},
                    {"MonMapID": 4, "intHP": 100, "intHPMax": 100, "intState": 1}
                ],
                "uoBranch": [
                    {"uoName": "questwalker", "strUsername": "Questwalker", "strFrame": "Boss"},
                    {"uoName": "moonfarer", "strUsername": "Moonfarer", "strFrame": "Enter"}
                ]
            }),
            Some("Questwalker"),
        );
        hud
    }

    fn tick(hud: &MonsterHud, m: Value) {
        hud.on_monsters(m.as_object().unwrap());
    }

    #[test]
    fn the_room_packet_gives_the_cells_monsters_and_pairs_the_crystals() {
        let hud = gramiel();
        // Everything came with the packet but the crystals' places.
        assert!(!hud.table.lock().stale);
        let view = hud.snapshot(Instant::now()).unwrap();
        assert_eq!(view.cell, "Boss");
        assert_eq!(view.alive, 3);
        let names: Vec<&str> = view.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["Gramiel the Graceful", "Grace Crystal", "Grace Crystal"]
        );
        assert_eq!(view.rows[1].tag.as_deref(), Some("#2"));
        assert_eq!(view.rows[0].tag, None);
        assert_eq!(
            view.groups,
            [GroupView {
                first: 1,
                len: 2,
                state: GroupState::Gap {
                    gap: 0,
                    wide: false,
                    higher: None
                }
            }]
        );
        assert!(hud.refresh_due(), "the crystals' places are read once");
    }

    #[test]
    fn the_gap_names_the_higher_crystal_and_turns_wide_past_five_percent() {
        let hud = gramiel();
        tick(&hud, json!({"2": {"intHP": 300}, "3": {"intHP": 285}}));
        let view = hud.snapshot(Instant::now()).unwrap();
        assert_eq!(
            view.groups[0].state,
            GroupState::Gap {
                gap: 15,
                wide: false,
                higher: Some(2)
            }
        );
        tick(&hud, json!({"3": {"intHP": 250}}));
        let view = hud.snapshot(Instant::now()).unwrap();
        assert_eq!(
            view.groups[0].state,
            GroupState::Gap {
                gap: 50,
                wide: true,
                higher: Some(2)
            }
        );
    }

    #[test]
    fn a_broken_crystal_counts_up_and_a_respawn_forgets_it() {
        let hud = gramiel();
        tick(&hud, json!({"3": {"intHP": 0, "intState": 0}}));
        let later = Instant::now() + Duration::from_millis(2400);
        let view = hud.snapshot(later).unwrap();
        assert!(view.rows[2].dead);
        assert_eq!(view.alive, 2);
        match &view.groups[0].state {
            GroupState::Broke { ago: Some(ago) } => assert!(ago.as_secs_f32() >= 2.3),
            other => panic!("{other:?}"),
        }
        tick(&hud, json!({"2": {"intHP": 0, "intState": 0}}));
        assert_eq!(
            hud.snapshot(later).unwrap().groups[0].state,
            GroupState::Down
        );
        // A wipe: they come back (a string `mtls`).
        hud.on_monster_text("2", "intHP:400,intState:1");
        hud.on_monster_text("3", "intHP:400,intState:1");
        let view = hud.snapshot(later).unwrap();
        assert_eq!(view.alive, 3);
        assert_eq!(
            view.groups[0].state,
            GroupState::Gap {
                gap: 0,
                wide: false,
                higher: None
            }
        );
    }

    #[test]
    fn a_respawn_with_only_its_state_comes_back_whole_and_a_dead_target_goes() {
        let hud = gramiel();
        hud.on_attack("aa>m:2");
        tick(&hud, json!({"2": {"intHP": 0, "intState": 0}}));
        let view = hud.snapshot(Instant::now()).unwrap();
        assert!(view.rows[1].dead && !view.rows[1].target);
        hud.on_monster(2, json!({"intState": 1}).as_object().unwrap());
        let view = hud.snapshot(Instant::now()).unwrap();
        assert!(!view.rows[1].dead);
        assert_eq!(view.rows[1].hp, Some(400));
        // A string `mtls` of a shape not seen: the game is read.
        hud.table.lock().placed = Some("Boss".into());
        hud.on_monster_text("2", "respawned");
        assert!(hud.refresh_due());
    }

    #[test]
    fn hp_back_without_a_state_lives_and_a_new_cell_drops_the_target() {
        let hud = gramiel();
        tick(&hud, json!({"3": {"intHP": 0, "intState": 0}}));
        tick(&hud, json!({"3": {"intHP": 400}}));
        assert!(!hud.snapshot(Instant::now()).unwrap().rows[2].dead);
        hud.on_attack("aa>m:2");
        hud.on_my_cell("Enter");
        hud.on_my_cell("Boss");
        let view = hud.snapshot(Instant::now()).unwrap();
        assert!(view.rows.iter().all(|r| !r.target));
    }

    #[test]
    fn a_mark_during_a_read_isnt_lost() {
        let hud = gramiel();
        let marks = hud.table.lock().stale_marks;
        hud.on_respawn();
        assert_ne!(hud.table.lock().stale_marks, marks);
    }

    #[test]
    fn only_your_own_return_to_life_reads_the_room() {
        let hud = gramiel();
        hud.table.lock().placed = Some("Boss".into());
        hud.on_my_state(2);
        assert!(!hud.refresh_due());
        hud.on_my_state(0);
        hud.on_my_state(1);
        assert!(hud.refresh_due());
    }

    #[test]
    fn places_call_the_pair_left_and_right() {
        let hud = gramiel();
        {
            let mut table = hud.table.lock();
            table.get_mut(2).unwrap().x = Some(640.0);
            table.get_mut(3).unwrap().x = Some(310.0);
        }
        let view = hud.snapshot(Instant::now()).unwrap();
        assert_eq!(view.rows[1].tag.as_deref(), Some("Right"));
        assert_eq!(view.rows[2].tag.as_deref(), Some("Left"));
    }

    #[test]
    fn your_cell_and_target_follow_what_you_send() {
        let hud = gramiel();
        hud.on_attack("aa>m:3");
        let view = hud.snapshot(Instant::now()).unwrap();
        assert!(view.rows[2].target && !view.rows[1].target);
        hud.on_my_cell("Enter");
        let view = hud.snapshot(Instant::now()).unwrap();
        assert_eq!(view.rows.len(), 1);
        assert!(view.groups.is_empty());
        hud.on_my_cell("Nowhere");
        assert_eq!(hud.snapshot(Instant::now()), None);
    }

    #[test]
    fn an_unknown_monster_or_a_respawn_asks_for_a_read() {
        let hud = gramiel();
        hud.table.lock().placed = Some("Boss".into());
        assert!(!hud.refresh_due());
        tick(&hud, json!({"9": {"intHP": 5}}));
        assert!(hud.refresh_due());
        let hud = gramiel();
        hud.table.lock().placed = Some("Boss".into());
        hud.on_respawn();
        assert!(hud.refresh_due());
        hud.clear();
        assert!(!hud.refresh_due());
        assert_eq!(hud.snapshot(Instant::now()), None);
    }
}
