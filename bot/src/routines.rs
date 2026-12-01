//! Runs the agent starts with typed fields, whose code the engine writes (docs/AQW_MCP_PROPOSAL.md,
//! M3b): `hunt` (a snippet run with a deadline) and `enhance` (CoreAdvanced's enhancer as a
//! script run, as the Loadouts Manager does). Names given are escaped as JSON strings, and the
//! enhancement type is one of a fixed list, so no field can add code.
//!
//! Each start answers its run at once; its end is kept as a [`turu_api_types::RunResult`]
//! (`GET /runs/result`), with what it got read afterwards (the item's count, the enhancement).

use crate::Bot;
use crate::runs::Holder;
use crate::script::snippet::{self, SnippetRun};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use turu_api_types::{EnhanceReport, HuntReport};

/// A hunt's deadline when none is given (it fits in one of `turu-mcp`'s tool calls), and the
/// longest allowed: a hunt past a tool call becomes a job the agent follows with `wait_job`.
pub const HUNT_TIMEOUT: Duration = Duration::from_secs(60);
pub const HUNT_TIMEOUT_MAX: Duration = Duration::from_secs(30 * 60);
pub const HUNT_TIMEOUT_MIN: Duration = Duration::from_secs(5);
/// The most kills (`count`) or items (`quantity`) one hunt asks for.
pub const HUNT_COUNT_MAX: u64 = 1000;
pub const HUNT_QUANTITY_MAX: i64 = 100_000;
/// The longest monster, item, map or cell name taken.
const LONGEST_NAME: usize = 100;

/// Why a run didn't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// A field is wrong or missing.
    Invalid(String),
    /// Something runs already.
    Busy(String),
    NotLoggedIn,
    /// CoreAdvanced isn't in the scripts folder.
    NoScripts(String),
    /// The game or a file failed.
    Failed(String),
}

/// `POST /hunt`'s fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hunt {
    /// The monster's name (`"A|B"` for either, `"*"` for any).
    pub monster: String,
    /// Joined first, unless you're in it.
    pub map: Option<String>,
    /// Kill in this cell (jumping there first); without it, hunt through the map's cells.
    pub cell: Option<String>,
    pub pad: Option<String>,
    /// Hunt until you have `quantity` (default 1) of this drop.
    pub item: Option<String>,
    pub quantity: Option<i64>,
    /// The item goes to the temp inventory.
    pub temp: bool,
    /// Without `item`: how many to kill (default 1).
    pub count: Option<u64>,
    pub timeout: Option<Duration>,
}

impl Hunt {
    fn check(&self) -> Result<Duration, Refused> {
        let name = |what: &str, value: &str| {
            if value.trim().is_empty() || value.len() > LONGEST_NAME {
                Err(Refused::Invalid(format!(
                    "{what} is empty or longer than {LONGEST_NAME} characters"
                )))
            } else {
                Ok(())
            }
        };
        name("monster", &self.monster)?;
        for (what, value) in [
            ("map", &self.map),
            ("cell", &self.cell),
            ("pad", &self.pad),
            ("item", &self.item),
        ] {
            if let Some(value) = value {
                name(what, value)?;
            }
        }
        // They go into the game's join and jump packets.
        for (what, value) in [("map", &self.map), ("cell", &self.cell), ("pad", &self.pad)] {
            if let Some(value) = value
                && !crate::api::is_packet_safe(value)
            {
                return Err(Refused::Invalid(format!(
                    "{what} can't hold % or a control character"
                )));
            }
        }
        match (&self.item, self.count) {
            (Some(_), Some(_)) => {
                return Err(Refused::Invalid(
                    "give item (and quantity) or count, not both".into(),
                ));
            }
            (None, _) if self.quantity.is_some() || self.temp => {
                return Err(Refused::Invalid("quantity and temp go with item".into()));
            }
            _ => {}
        }
        if let Some(quantity) = self.quantity
            && !(1..=HUNT_QUANTITY_MAX).contains(&quantity)
        {
            return Err(Refused::Invalid(format!(
                "quantity is from 1 to {HUNT_QUANTITY_MAX}"
            )));
        }
        if let Some(count) = self.count
            && !(1..=HUNT_COUNT_MAX).contains(&count)
        {
            return Err(Refused::Invalid(format!(
                "count is from 1 to {HUNT_COUNT_MAX}"
            )));
        }
        let timeout = self.timeout.unwrap_or(HUNT_TIMEOUT);
        if !(HUNT_TIMEOUT_MIN..=HUNT_TIMEOUT_MAX).contains(&timeout) {
            return Err(Refused::Invalid(format!(
                "timeout is from {} to {} seconds",
                HUNT_TIMEOUT_MIN.as_secs(),
                HUNT_TIMEOUT_MAX.as_secs()
            )));
        }
        Ok(timeout)
    }

    /// The snippet: get there, start the class's skill set, take the item's drops, then kill.
    fn source(&self) -> String {
        let text = |value: &Option<String>| value.as_deref().map_or("null".into(), js_string);
        let monster = js_string(&self.monster);
        let (map, cell, pad) = (text(&self.map), text(&self.cell), text(&self.pad));
        // The map's name without its room (`battleon-1234`), as `bot.map.name` has it.
        let map_base = self.map.as_deref().map_or("null".into(), |m| {
            js_string(&m.split('-').next().unwrap_or(m).to_lowercase())
        });
        let kill = if self.cell.is_some() { "kill" } else { "hunt" };
        let work = match &self.item {
            Some(item) => {
                let item = js_string(item);
                // A temp item goes straight to the temp inventory: no drop to take.
                let drops = if self.temp {
                    String::new()
                } else {
                    format!("bot.drops.add({item});\nbot.drops.start();\n")
                };
                format!(
                    "{drops}bot.{kill}.forItem({monster}, {item}, {}, {});\n",
                    self.quantity.unwrap_or(1),
                    self.temp
                )
            }
            // Kills are the game's kill rewards (`monsterKilled`), not the calls: a kill call
            // that found nothing to fight returns too. In a cell, each of "A|B" in turn. The
            // reward can come just after the kill call returns: a short sleep counts it before
            // another fight starts.
            None => format!(
                "const count = {}, names = {monster}.split(\"|\");\n\
                 let kills = 0;\n\
                 bot.events.on(\"monsterKilled\", () => {{ kills++; }});\n\
                 while (kills < count) {{\n    \
                     if (cell !== null) {{\n        \
                         for (const name of names) {{\n            \
                             if (kills >= count) break;\n            \
                             bot.kill.monster(name);\n            \
                             if (kills < count) bot.sleep(300);\n        \
                         }}\n    \
                     }} else {{\n        \
                         bot.hunt.monster({monster});\n        \
                         if (kills < count) bot.sleep(300);\n    \
                     }}\n\
                 }}\n",
                self.count.unwrap_or(1)
            ),
        };
        format!(
            "// Written by Turu for the agent's hunt (POST /hunt).\n\
             const map = {map}, mapBase = {map_base}, cell = {cell}, pad = {pad};\n\
             if (map !== null && bot.map.name.toLowerCase() !== mapBase) {{\n    \
                 bot.map.join(map, cell ?? \"Enter\", pad ?? \"Spawn\");\n\
             }} else if (cell !== null && bot.player.cell.toLowerCase() !== cell.toLowerCase()) {{\n    \
                 bot.map.jump(cell, pad ?? \"Left\");\n\
             }}\n\
             bot.skills.startAdvanced();\n\
             {work}\
             \"done\"\n"
        )
    }
}

/// `POST /hunt`: starts the hunt as a snippet run for `holder`, stopped at its timeout.
pub fn hunt(bot: &Arc<Bot>, hunt: &Hunt, holder: Holder) -> Result<RunResultStart, Refused> {
    let timeout = hunt.check()?;
    logged_in(bot)?;
    let report = HuntReport {
        monster: hunt.monster.clone(),
        count: hunt.item.is_none().then(|| hunt.count.unwrap_or(1)),
        item: hunt.item.clone(),
        wanted: hunt.item.is_some().then(|| hunt.quantity.unwrap_or(1)),
        temp: hunt.temp,
        ..HuntReport::default()
    };
    // The game's kill rewards while it runs (`addGoldExp` for a monster).
    let kills_before = bot.state.lock().stats.kills;
    let after: snippet::After = Box::new(move |bot, _, result| {
        let mut report = report;
        report.kills = Some(bot.state.lock().stats.kills.saturating_sub(kills_before));
        if let Some(item) = &report.item {
            let container = if report.temp { "tempInv" } else { "inventory" };
            report.quantity =
                crate::api::dispatch(bot, &format!("{container}.getQuantity"), &[json!(item)])
                    .ok()
                    .and_then(|v| v.as_i64());
        }
        result.hunt = Some(report);
    });
    let run = snippet::start(
        bot,
        SnippetRun {
            source: hunt.source(),
            what: Some("hunt".into()),
            holder,
            deadline: Some(timeout),
            after: Some(after),
        },
    )
    .map_err(Refused::Busy)?;
    Ok(RunResultStart {
        run,
        deadline: Some(timeout.as_secs()),
    })
}

/// A run started by [`hunt`] or [`enhance`], and its deadline in seconds.
#[derive(Debug, Clone)]
pub struct RunResultStart {
    pub run: crate::runs::Run,
    pub deadline: Option<u64>,
}

/// The enhancement types `enhance` takes (CoreAdvanced's `EnhancementType`), by name and ID.
pub const ENHANCEMENT_TYPES: &[(&str, i64)] = &[
    ("Fighter", 2),
    ("Thief", 3),
    ("Hybrid", 5),
    ("Wizard", 6),
    ("Healer", 7),
    ("SpellBreaker", 8),
    ("Lucky", 9),
];

/// `POST /enhance`'s fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Enhance {
    /// An item in the inventory: a class, a helm, a cape or a weapon.
    pub item: String,
    /// One of [`ENHANCEMENT_TYPES`] (any case).
    pub kind: String,
}

/// Numbers the goal scripts this process writes, so two never share a file.
static NEXT_GOAL: AtomicU64 = AtomicU64::new(1);

/// Numbers the enhancer scripts this process writes, so two never share a file.
static NEXT_ENHANCER: AtomicU64 = AtomicU64::new(1);

/// `POST /enhance`: enhances one inventory item with a gold enhancement of `kind`, through
/// CoreAdvanced's enhancer (the standard enhancement shops, by level), as a script run for
/// `holder`. CoreBots Options' DisableAutoEnhance doesn't stop it: the agent asked.
pub fn enhance(
    bot: &Arc<Bot>,
    enhance: &Enhance,
    holder: Holder,
) -> Result<RunResultStart, Refused> {
    if enhance.item.trim().is_empty() || enhance.item.len() > LONGEST_NAME {
        return Err(Refused::Invalid(format!(
            "item is empty or longer than {LONGEST_NAME} characters"
        )));
    }
    let Some(&(kind, kind_id)) = ENHANCEMENT_TYPES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(enhance.kind.trim()))
    else {
        let names: Vec<_> = ENHANCEMENT_TYPES.iter().map(|(n, _)| *n).collect();
        return Err(Refused::Invalid(format!(
            "type is one of {}",
            names.join(", ")
        )));
    };
    logged_in(bot)?;
    let core = bot.paths.scripts_dir().join("core");
    if !core.join("CoreAdvanced.ts").is_file() {
        return Err(Refused::NoScripts(format!(
            "CoreAdvanced isn't in {}: get the scripts first (Search Scripts)",
            core.display()
        )));
    }
    let Some(before) = enhancement(bot, &enhance.item)? else {
        return Err(Refused::Invalid(format!(
            "no {} in the inventory",
            enhance.item
        )));
    };
    let dir = bot.paths.agent_runs_dir();
    let path = dir.join(format!(
        "Enhance-{}-{}.ts",
        std::process::id(),
        NEXT_ENHANCER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&path, enhancer_source(&enhance.item, kind_id, &core)))
        .map_err(|e| Refused::Failed(format!("couldn't write {}: {e}", path.display())))?;
    let report = EnhanceReport {
        item: enhance.item.clone(),
        wanted: kind.into(),
        level_before: before.0,
        pattern_before: before.1,
        ..EnhanceReport::default()
    };
    let after: crate::script::GeneratedAfter = Box::new(move |bot, _, result| {
        let mut report = report;
        if let Ok(Some((level, pattern))) = enhancement(bot, &report.item) {
            report.level = level;
            report.pattern = pattern;
            report.enhanced = level > 0 && pattern == kind_id;
        }
        bot.gear.mark_dirty();
        result.enhance = Some(report);
    });
    let generated = crate::script::Generated {
        path: path.clone(),
        after,
    };
    let run = crate::script::start_generated(bot, generated, holder).map_err(|e| {
        let _ = std::fs::remove_file(&path);
        Refused::Busy(e)
    })?;
    Ok(RunResultStart {
        run,
        deadline: None,
    })
}

/// The longest snippet or goal script the agent may send (the body's limit is 64 KiB): what the
/// user confirms is shown whole, so it stays readable.
pub const MAX_AGENT_SOURCE: usize = 16 * 1024;
/// The longest a goal script's name may be.
const LONGEST_GOAL_NAME: usize = 64;

/// A follow's deadline when none is given, and the shortest and longest allowed.
pub const FOLLOW_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const FOLLOW_TIMEOUT_MIN: Duration = Duration::from_secs(10);
pub const FOLLOW_TIMEOUT_MAX: Duration = Duration::from_secs(60 * 60);
/// The longest player name a follow takes (AQW's are 20 at most).
pub const LONGEST_PLAYER: usize = 40;
/// A follow's gotos are at least this far apart (the agent's `joinEverySeconds` when longer).
const FOLLOW_GOTO_EVERY_MS: u64 = 5000;
/// What a follow's error says when it lost its player ([`crate::runs`] doesn't back the agent
/// off for it).
pub const FOLLOW_LOST: &str = "not in your room after";
/// Gotos in a row that didn't find the player in your room before a follow gives up.
const FOLLOW_MISSES: u32 = 4;

/// `POST /follow`'s fields (docs/AQW_MCP_PROPOSAL.md, M8). Butler's follow follows another Turu
/// account through its sync file; this follows any player on your server, by what your client
/// sees of them: a jump to their cell when they change cell, a goto when they leave the room.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Follow {
    pub player: String,
    /// In the player's cell, attack the monsters there with the class's skill set.
    pub fight: bool,
    pub timeout: Option<Duration>,
    /// The least time between its gotos, in ms, when more than [`FOLLOW_GOTO_EVERY_MS`].
    pub goto_every_ms: u64,
}

/// Why a player's name can't be followed or gone to: blank, too long, or text that would end a
/// packet's field. `None` when it can. Checked before the agent's budget is taken.
pub fn player_refusal(player: &str) -> Option<String> {
    if !crate::api::is_packet_safe(player) {
        return Some("player can't hold % or a control character".into());
    }
    let player = player.trim();
    (player.is_empty() || player.chars().count() > LONGEST_PLAYER)
        .then(|| format!("player is blank or longer than {LONGEST_PLAYER} characters"))
}

/// Why a follow's `timeout` (seconds, as the query has it) is refused; `None` when it's fine.
/// Checked before the agent's budget is taken.
pub fn follow_timeout_refusal(timeout: &str) -> Option<String> {
    let range = FOLLOW_TIMEOUT_MIN.as_secs()..=FOLLOW_TIMEOUT_MAX.as_secs();
    match timeout.parse::<u64>() {
        Ok(secs) if range.contains(&secs) => None,
        _ => Some(format!(
            "timeout is from {} to {} seconds",
            range.start(),
            range.end()
        )),
    }
}

impl Follow {
    fn check(&self) -> Result<Duration, Refused> {
        if let Some(why) = player_refusal(&self.player) {
            return Err(Refused::Invalid(why));
        }
        let timeout = self.timeout.unwrap_or(FOLLOW_TIMEOUT);
        if !(FOLLOW_TIMEOUT_MIN..=FOLLOW_TIMEOUT_MAX).contains(&timeout) {
            return Err(Refused::Invalid(format!(
                "timeout is from {} to {} seconds",
                FOLLOW_TIMEOUT_MIN.as_secs(),
                FOLLOW_TIMEOUT_MAX.as_secs()
            )));
        }
        Ok(timeout)
    }

    /// The snippet: every half second, a jump to the player's cell, a goto when they aren't in
    /// the room (5 s apart, out of combat and with the skills stopped first), or with `fight` an
    /// attack in their cell; "lost" after 4 gotos that didn't find them.
    fn source(&self) -> String {
        let player = js_string(self.player.trim());
        let goto_every = self.goto_every_ms.max(FOLLOW_GOTO_EVERY_MS);
        format!(
            "// Written by Turu for a follow (POST /follow).\n\
             const player = {player}, fight = {fight};\n\
             let lastGoto = -1e15, misses = 0, fighting = false;\n\
             while (true) {{\n    \
                 const them = bot.map.getPlayer(player);\n    \
                 if (them === null) {{\n        \
                     if (Date.now() - lastGoto >= {goto_every}) {{\n            \
                         if (misses >= {FOLLOW_MISSES}) {{\n                \
                             throw new Error(\"lost \" + player + \": {FOLLOW_LOST} \
                             {FOLLOW_MISSES} gotos (offline, on another server, or ignoring goto)\");\n            \
                         }}\n            \
                         // The skills would pick new targets, and the game refuses a goto in\n            \
                         // combat.\n            \
                         if (fighting) {{\n                \
                             bot.skills.stop();\n                \
                             fighting = false;\n            \
                         }}\n            \
                         if (bot.player.inCombat) bot.combat.exit();\n            \
                         bot.player.goto(player);\n            \
                         lastGoto = Date.now();\n            \
                         misses++;\n        \
                     }}\n    \
                 }} else {{\n        \
                     misses = 0;\n        \
                     if (bot.player.loaded && bot.map.loaded) {{\n            \
                         if (them.cell !== \"\" && them.cell.toLowerCase() !== bot.player.cell.toLowerCase()) {{\n                \
                             bot.map.jump(them.cell, them.pad === \"\" ? \"Left\" : them.pad);\n            \
                         }} else if (fight) {{\n                \
                             if (!fighting) {{\n                    \
                                 bot.skills.startAdvanced();\n                    \
                                 fighting = true;\n                \
                             }}\n                \
                             bot.combat.attack(\"*\");\n            \
                         }}\n        \
                     }}\n    \
                 }}\n    \
                 bot.sleep(500);\n\
             }}\n",
            fight = self.fight,
        )
    }
}

/// `POST /follow`: starts the follow as a snippet run for `holder`, stopped at its timeout.
/// Refuses your own name.
pub fn follow(bot: &Arc<Bot>, follow: &Follow, holder: Holder) -> Result<RunResultStart, Refused> {
    let timeout = follow.check()?;
    // The agent's gotos are spaced as its joins are, when those are further apart.
    let mut follow = follow.clone();
    if holder == Holder::Agent {
        let config = crate::agent::AgentConfig::load(&bot.paths.agent_config_file());
        follow.goto_every_ms = follow
            .goto_every_ms
            .max(u64::from(config.join_every_seconds) * 1000);
    }
    let follow = &follow;
    logged_in(bot)?;
    let me = crate::api::player::username(bot).map_err(|e| Refused::Failed(e.to_string()))?;
    if me.trim().eq_ignore_ascii_case(follow.player.trim()) {
        return Err(Refused::Invalid("that's you: follow another player".into()));
    }
    let run = snippet::start(
        bot,
        SnippetRun {
            source: follow.source(),
            what: Some("follow".into()),
            holder,
            deadline: Some(timeout),
            after: None,
        },
    )
    .map_err(Refused::Busy)?;
    Ok(RunResultStart {
        run,
        deadline: Some(timeout.as_secs()),
    })
}

/// `POST /snippet`'s fields: TypeScript of the agent's, as the Console takes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snippet {
    pub source: String,
    pub timeout: Option<Duration>,
}

fn check_source(source: &str) -> Result<(), Refused> {
    if source.trim().is_empty() || source.len() > MAX_AGENT_SOURCE {
        return Err(Refused::Invalid(format!(
            "source is empty or over {MAX_AGENT_SOURCE} bytes"
        )));
    }
    Ok(())
}

/// `POST /snippet` (gated): the agent's snippet as a snippet run with a deadline (as a hunt's:
/// 60 s by default, 5 s to 30 min), cleaning up as a script does. It doesn't start when it
/// doesn't parse. Its value is at `GET /runs/result`.
pub fn snippet(
    bot: &Arc<Bot>,
    snippet: &Snippet,
    holder: Holder,
) -> Result<RunResultStart, Refused> {
    check_source(&snippet.source)?;
    let timeout = snippet.timeout.unwrap_or(HUNT_TIMEOUT);
    if !(HUNT_TIMEOUT_MIN..=HUNT_TIMEOUT_MAX).contains(&timeout) {
        return Err(Refused::Invalid(format!(
            "timeout is from {} to {} seconds",
            HUNT_TIMEOUT_MIN.as_secs(),
            HUNT_TIMEOUT_MAX.as_secs()
        )));
    }
    crate::script::transpile::transpile_snippet(&snippet.source).map_err(Refused::Invalid)?;
    logged_in(bot)?;
    let run = snippet::start(
        bot,
        SnippetRun {
            source: snippet.source.clone(),
            what: Some("snippet".into()),
            holder,
            deadline: Some(timeout),
            after: None,
        },
    )
    .map_err(Refused::Busy)?;
    Ok(RunResultStart {
        run,
        deadline: Some(timeout.as_secs()),
    })
}

/// `POST /script/run-source`'s fields: a script of the agent's (`export default function
/// main()`, importing the Core libraries as any script does).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Goal {
    /// Its file name, without `.ts`: letters, digits, `-` and `_`.
    pub name: String,
    pub source: String,
}

/// The folder a bot's goal scripts are written to: `scripts/.agent/<account>/`, one per account
/// so accounts sharing a data folder don't overwrite each other's.
fn goal_dir(bot: &Bot) -> Result<std::path::PathBuf, Refused> {
    let user = crate::api::player::username(bot).map_err(|e| Refused::Failed(e.to_string()))?;
    let user: String = user
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(LONGEST_GOAL_NAME)
        .collect::<String>()
        .to_ascii_lowercase();
    if user.is_empty() {
        return Err(Refused::Failed(
            "the account's name couldn't be read".into(),
        ));
    }
    Ok(crate::script::agent_goals_dir(bot).join(user))
}

/// `POST /script/run-source` (gated): writes the agent's script to
/// `scripts/.agent/<account>/<name>-<pid>-<n>.ts` and runs it as a script run, like any script (no
/// deadline: follow it as a job), deleted when it ends. A bad name or source writes nothing. An
/// auto-relogin doesn't start it again, and the agent can't load or start it by its path.
pub fn run_goal(bot: &Arc<Bot>, goal: &Goal, holder: Holder) -> Result<RunResultStart, Refused> {
    let name = goal.name.trim();
    let plain = !name.is_empty()
        && name.len() <= LONGEST_GOAL_NAME
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !plain {
        return Err(Refused::Invalid(format!(
            "name is 1 to {LONGEST_GOAL_NAME} letters, digits, '-' or '_', starting with a letter or digit"
        )));
    }
    check_source(&goal.source)?;
    crate::script::transpile::transpile(&goal.source, Path::new(&format!("{name}.ts")))
        .map_err(Refused::Invalid)?;
    logged_in(bot)?;
    let dir = goal_dir(bot)?;
    // A file of its own, so a second goal of that name (another process, a refused start)
    // never overwrites or deletes a running one's; nor is it a Windows device name.
    let path = dir.join(format!(
        "{name}-{}-{}.ts",
        std::process::id(),
        NEXT_GOAL.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&path, &goal.source))
        .map_err(|e| Refused::Failed(format!("couldn't write {}: {e}", path.display())))?;
    let generated = crate::script::Generated {
        path: path.clone(),
        after: Box::new(|_, _, _| {}),
    };
    let run = crate::script::start_generated(bot, generated, holder).map_err(|e| {
        let _ = std::fs::remove_file(&path);
        Refused::Busy(e)
    })?;
    Ok(RunResultStart {
        run,
        deadline: None,
    })
}

/// The item's enhancement level and pattern ID, if it's in the inventory.
fn enhancement(bot: &Arc<Bot>, item: &str) -> Result<Option<(i64, i64)>, Refused> {
    let found = crate::api::dispatch(bot, "inventory.getItem", &[json!(item)])
        .map_err(|e| Refused::Failed(e.to_string()))?;
    if found.is_null() {
        return Ok(None);
    }
    let number = |key: &str| found.get(key).and_then(Value::as_i64).unwrap_or(0);
    Ok(Some((
        number("enhancementLevel"),
        number("enhancementPatternId"),
    )))
}

/// The enhancer: CoreAdvanced's `enhanceItem` for the one item, past DisableAutoEnhance.
fn enhancer_source(item: &str, kind_id: i64, core: &Path) -> String {
    let core = js_string(
        &core
            .join("CoreAdvanced.ts")
            .to_string_lossy()
            .replace('\\', "/"),
    );
    format!(
        "// Written by Turu for the agent's enhance (POST /enhance); deleted when it ends.\n\
         import {{ CoreAdvanced }} from {core};\n\
         \n\
         export default function main(): void {{\n\
         \x20   new CoreAdvanced().enhanceItem({}, {kind_id}, {{ bypassDisableAutoEnhance: true }});\n\
         }}\n",
        js_string(item)
    )
}

fn logged_in(bot: &Bot) -> Result<(), Refused> {
    match crate::api::player::logged_in(bot) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Refused::NotLoggedIn),
        Err(e) => Err(Refused::Failed(e.to_string())),
    }
}

/// `text` as a JavaScript string literal.
fn js_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hunt_checks_its_fields() {
        let hunt = |f: fn(&mut Hunt)| {
            let mut h = Hunt {
                monster: "Frogzard".into(),
                ..Hunt::default()
            };
            f(&mut h);
            h.check()
        };
        assert_eq!(hunt(|_| {}), Ok(HUNT_TIMEOUT));
        assert!(hunt(|h| h.monster = " ".into()).is_err());
        assert!(
            hunt(|h| {
                h.item = Some("Frog Leg".into());
                h.count = Some(2);
            })
            .is_err()
        );
        assert!(hunt(|h| h.quantity = Some(3)).is_err());
        assert!(hunt(|h| h.count = Some(0)).is_err());
        assert!(hunt(|h| h.timeout = Some(Duration::from_secs(1801))).is_err());
    }

    /// Names can't break out of their string: quotes, backslashes and line ends stay text.
    #[test]
    fn a_hunt_escapes_its_names() {
        let hunt = Hunt {
            monster: "a\"); bot.send.packet(\"x".into(),
            map: Some("b`${1}`".into()),
            item: Some("c\\\n\u{2028}".into()),
            ..Hunt::default()
        };
        let source = hunt.source();
        assert!(
            source.contains(r#""a\"); bot.send.packet(\"x""#),
            "{source}"
        );
        assert!(!source.contains("bot.send.packet(\"x\")"), "{source}");
        assert!(crate::script::transpile::transpile_snippet(&source).is_ok());
    }

    #[test]
    fn an_enhance_takes_the_listed_types_only() {
        let source = enhancer_source("Frost \"Blade\"", 9, Path::new("/s/core"));
        assert!(
            source.contains(r#"enhanceItem("Frost \"Blade\"", 9,"#),
            "{source}"
        );
        assert!(
            ENHANCEMENT_TYPES
                .iter()
                .all(|(name, _)| !name.contains(char::is_whitespace))
        );
    }
}
