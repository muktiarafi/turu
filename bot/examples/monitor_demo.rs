//! Turu Monitor & Control with made-up bots, to see the page without a game: two machines, a bot
//! that stalled, one that failed, one logged out, and one from its last run.
//!
//! `cargo run -p turu_bot --example monitor_demo [port]`, then <http://127.0.0.1:9121>. Commands
//! are answered but change nothing beyond the demo. With `--read-only`, Allow Control is off; with
//! `--locked`, vps-1 takes no commands; with `--older`, it doesn't say what it can do, as before M1.
//!
//! Every command takes Duskwarden five seconds. On the skill bar, 1 and 4 work (1 only with a
//! target), 2 isn't ready, 3 costs too much mana and 5 is empty. Leaving combat doesn't end it
//! while a script runs. Joining "nowhere" leaves the bot in battleon, and going to "Nobody" is refused.
//!
//! Search Scripts lists made-up statuses of scripts by their real names. Loading one takes
//! Duskwarden five seconds, and fails the first time on Ashenfold.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turu_bot::monitor::Hub;
use turu_bot::monitor::hub::{Capabilities, CommandResult, Report};
use turu_bot::monitor::server::{Key, Server};

const MINUTE: u64 = 60_000;
const GB: u64 = 1 << 30;
const MB: u64 = 1 << 20;

/// A made-up bot: its machine, id there, label, character, script, minutes it has run, gold and
/// kills a minute, and how it is.
struct Demo(
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    u64,
    u64,
    u64,
    How,
);

#[derive(Clone, Copy, PartialEq)]
enum How {
    Running,
    /// Runs, but has gained nothing for this many minutes.
    Stalled(u64),
    Failed,
    Paused,
    Relogging,
    LoggedOut,
    AutoAttack,
    AutoHunt,
    Idle,
}

impl How {
    /// A script or Auto does the fighting.
    fn fights(self) -> bool {
        matches!(
            self,
            How::Running | How::Stalled(_) | How::AutoAttack | How::AutoHunt
        )
    }
}

const HOME: &str = "Study PC";
const VPS: &str = "vps-1";
const MAPS: [&str; 3] = ["tercessuinotlim-7731", "battleon-1", "icestormarena-4402"];

const BOTS: [Demo; 10] = [
    Demo(
        HOME,
        "tab:0",
        "Tab 1",
        "Questwalker",
        Some("SuppliesToSpinTheWheel"),
        372,
        6970,
        5,
        How::Running,
    ),
    Demo(
        HOME,
        "tab:1",
        "Tab 2",
        "Duskwarden",
        Some("EmblemofNulgath"),
        96,
        900,
        7,
        How::Failed,
    ),
    Demo(
        HOME,
        "tab:2",
        "Tab 3",
        "Miravane",
        Some("GoldFarm"),
        185,
        20_075,
        11,
        How::Running,
    ),
    Demo(
        HOME,
        "tab:3",
        "Tab 4",
        "Tinderfox",
        Some("SwagTokenA"),
        161,
        18,
        4,
        How::Stalled(24),
    ),
    Demo(
        HOME,
        "army:oak",
        "Oakhollow",
        "Oakhollow",
        Some("Leveling"),
        48,
        1605,
        6,
        How::Paused,
    ),
    Demo(
        VPS,
        "army:grim",
        "Grimlark",
        "Grimlark",
        Some("InfiniteLegionDarkCaster"),
        570,
        4381,
        8,
        How::Running,
    ),
    Demo(
        VPS,
        "army:pell",
        "Pellwyn",
        "Pellwyn",
        Some("DirtyDeedsDoneDirtCheapWithAVeryLongScriptNameIndeed"),
        317,
        3140,
        5,
        How::Relogging,
    ),
    Demo(
        VPS,
        "army:ash",
        "Ashenfold",
        "Ashenfold",
        Some("CombatTrophy"),
        82,
        911,
        3,
        How::Running,
    ),
    Demo(
        VPS,
        "army:kest",
        "Kestrelle",
        "Kestrelle",
        None,
        40,
        1183,
        6,
        How::AutoAttack,
    ),
    Demo(
        VPS,
        "army:fenn",
        "Fennimore",
        "Fennimore",
        Some("TheEdgeOfAnEra"),
        0,
        0,
        0,
        How::LoggedOut,
    ),
];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The monsters of a map: cell, map ID, name.
fn monsters(map: &str) -> &'static [(&'static str, i64, &'static str)] {
    match map.split('-').next() {
        Some("tercessuinotlim") => &[
            ("m1", 1, "Dark Makai"),
            ("m1", 2, "Dark Makai"),
            ("m2", 3, "Nulgath Larva"),
            ("m2", 4, "Nulgath Larva"),
            ("m2", 5, "Dark Makai"),
            ("Taro", 6, "Taro Blademaster"),
            ("Boss2", 7, "Nulgath the Archfiend of the Seventh Circle"),
        ],
        Some("icestormarena") => &[("r3", 1, "Icy Wind"), ("m2", 2, "Frost Spirit")],
        Some("battleon") => &[],
        _ => &[("r2", 1, "Frogzard"), ("r3", 2, "Slime")],
    }
}

fn cells(map: &str) -> &'static [&'static str] {
    match map.split('-').next() {
        Some("tercessuinotlim") => &["Enter", "m1", "m2", "Swindle", "Taro", "Boss2"],
        Some("battleon") => &["Enter", "Shops", "House", "m2"],
        _ => &["Enter", "r2", "r3", "m2"],
    }
}

/// Slots 1 to 5: name, mana, whom it's for.
const SKILLS: [(&str, u64, &str); 5] = [
    ("Light Burst", 10, "hostile"),
    ("Radiant Guard", 20, "self"),
    ("Dawn Strike", 90, "hostile"),
    ("Everlasting Luminous Ward", 15, "friendly"),
    ("", 0, ""),
];

/// Kills (or gold, with its own rate) after `minute` minutes: uneven, the same each time.
fn gained(rate: u64, minutes: u64, seed: u64) -> u64 {
    (0..minutes)
        .map(|m| {
            let wobble = (m * 7919 + seed * 104_729) % 11;
            rate * (6 + wobble) / 11
        })
        .sum()
}

/// Search Scripts' scripts: path, name, description, size, the day in November it changed, status.
const SCRIPTS: [(&str, &str, &str, u64, u64, &str); 24] = [
    (
        "nation/various/SuppliesToSpinTheWheel.ts",
        "Supplies To Spin The Wheel",
        "Farms Nulgath's nation items from Supplies to Spin the Wheel of Chance and Swindle's Return, and keeps the reward chosen in the options.",
        4120,
        28,
        "up_to_date",
    ),
    (
        "nation/EmblemofNulgath.ts",
        "Emblem of Nulgath",
        "Farms Emblems of Nulgath from Nation Recruits: Seal Your Fate.",
        1804,
        11,
        "outdated",
    ),
    (
        "farm/GoldFarm.ts",
        "Gold Farm",
        "Farms gold up to the amount set in the options: the Honor Hall for members, Battlegrounds E for everyone else.",
        980,
        14,
        "up_to_date",
    ),
    (
        "farm/Leveling.ts",
        "Leveling",
        "This script will level your character to the level set in the options.",
        2210,
        2,
        "up_to_date",
    ),
    (
        "nation/various/SwagTokenA.ts",
        "Swag Token A",
        "null",
        1290,
        4,
        "modified",
    ),
    (
        "legion/InfiniteLegionDarkCaster.ts",
        "Infinite Legion Dark Caster",
        "This script will get the Infinite Legion Dark Caster class and rank it.",
        5300,
        9,
        "up_to_date",
    ),
    (
        "nation/DirtyDeedsDoneDirtCheap.ts",
        "Dirty Deeds Done Dirt Cheap",
        "Farms Diamonds of Nulgath, Dark Crystal Shards and Tainted Gems from Dirty Deeds Done Dirt Cheap.",
        2480,
        20,
        "up_to_date",
    ),
    (
        "evil/CombatTrophy.ts",
        "Combat Trophy",
        "Farms Combat Trophies in Bludrutbrawl.",
        1120,
        1,
        "up_to_date",
    ),
    (
        "story/TheEdgeOfAnEra.ts",
        "The Edge of an Era",
        "This will finish The Edge of an Era story.",
        6840,
        30,
        "outdated",
    ),
    (
        "my/CakeRun.ts",
        "Cake run",
        "Collects the birthday cakes in Yulgar's, then goes back to farming.",
        1430,
        0,
        "local",
    ),
    (
        "my/EveningDailies.ts",
        "EveningDailies",
        "",
        760,
        0,
        "local",
    ),
    (
        "farm/OldTokenFarm.ts",
        "Old Token Farm",
        "Farms the tokens of an event that has ended.",
        2050,
        0,
        "removed",
    ),
    (
        "other/GachaponMachineQuests.ts",
        "Gachapon Machine",
        "Does either \"I heard you like Gacha\" or \"Kotapon II: Get'cha Gear\" for a bunch of items.",
        3784,
        1,
        "not_downloaded",
    ),
    (
        "other/mergeshops/LiaTaraHillLootMerge.ts",
        "LiaTaraHill Loot Merge",
        "This bot will farm the items belonging to the selected mode for the LiaTaraHill Loot Merge [2460] in /liatarahill",
        5418,
        1,
        "not_downloaded",
    ),
    (
        "nation/mergeshops/NulgathDiamondMerge.ts",
        "Nulgath Diamond Merge",
        "This bot will farm the items belonging to the selected mode for the Nulgath Diamond Merge [456] in /evilwarnul",
        19_627,
        3,
        "not_downloaded",
    ),
    (
        "seasonal/grenwog(easter)/BringmetheMULTICOLOREDEggs!(House).ts",
        "Easter Egg House",
        "This will finish the Bring me the MULTICOLORED Egg quest to obtain the Easter Egg House.",
        1130,
        5,
        "not_downloaded",
    ),
    (
        "seasonal/staffbirthdays/bido/ToxicBloodBlade[Mem].ts",
        "Toxic Blood Blade (Mem)",
        "This script will complete the quest for Toxic Blood Blade.",
        2206,
        6,
        "not_downloaded",
    ),
    (
        "story/throneofdarkness/07aStranger(AntiqueShop).ts",
        "(Stranger) Antique Shop Story",
        "This will finish the Antique Shop story.",
        604,
        7,
        "not_downloaded",
    ),
    (
        "chaos/EternalDrakathSet.ts",
        "Eternal Drakath Set",
        "Gets the Eternal Drakath Set",
        3581,
        8,
        "not_downloaded",
    ),
    (
        "other/badges/SkyPirateSlayerBadge.ts",
        "SkyPirateSlayerBadge",
        "null",
        1155,
        9,
        "not_downloaded",
    ),
    (
        "dailies/BrightKnightArmor.ts",
        "Bright Knight Armor Daily",
        "Bright Knight Armor",
        560,
        10,
        "not_downloaded",
    ),
    (
        "hollowborn/HollowbornPaladin.ts",
        "Hollowborn Paladin",
        "This script farms the Hollowborn Paladin armor set.",
        8800,
        12,
        "not_downloaded",
    ),
    (
        "darkon/mergeshops/MagiciansMerge.ts",
        "Magicians Merge",
        "This bot will farm the items belonging to the selected mode for the Magicians Merge [2519] in /magician",
        5973,
        13,
        "not_downloaded",
    ),
    (
        "good/GoldenShieldofDracoPaladin.ts",
        "Golden Shield of the Draconic Paladin",
        "This script farms the Golden Shield of the Draconic Paladin and everything it takes.",
        2750,
        15,
        "not_downloaded",
    ),
];
/// A reputation script each, to have a list worth scrolling.
const FACTIONS: [&str; 44] = [
    "Aegis",
    "Arcangrove",
    "Artistry",
    "Bacon Cat",
    "Baconcat",
    "Blacksmithing",
    "Brethwren",
    "Bright Oak",
    "Chaos",
    "Chaos Militia",
    "ChronoSpan",
    "Craggle Rock",
    "Creatures of Rock",
    "Doom Wood",
    "Drakel",
    "Dreadrock",
    "Druid Grove",
    "Dwarfhold",
    "Elemental Master",
    "Embersea",
    "Ether Storm",
    "Etherstorm",
    "Evil",
    "Fae",
    "Fishing",
    "Glacera",
    "Good",
    "Hollowborn",
    "Horc",
    "Infernal Army",
    "Loremaster",
    "Lycan",
    "Monster Hunter",
    "Mysterious Dungeon",
    "Mythsong",
    "Necro Crypt",
    "Northpointe",
    "Pet Tamer",
    "Ravenloss",
    "Sandsea",
    "Skyguard",
    "Somnia",
    "Spellcrafting",
    "Swordhaven",
];

/// What a machine's scripts are called and whether it has them, as the demo's bots change them.
struct Library {
    rows: Vec<Value>,
    /// When its list was fetched, as the index says it.
    fetched: String,
}

/// `minutes` ago, in RFC 3339.
fn ago(minutes: i64) -> String {
    (chrono::Utc::now() - chrono::TimeDelta::minutes(minutes)).to_rfc3339()
}

impl Library {
    fn new() -> Self {
        let mut rows: Vec<Value> = SCRIPTS
            .iter()
            .map(|(path, name, description, size, day, status)| {
                let mut row = json!({ "path": path, "name": name, "description": description, "tags": [], "status": status, "size": size });
                if *day > 0 {
                    row["updated"] = json!(format!("2026-11-{day:02}T02:16:26Z"));
                }
                row
            })
            .collect();
        rows.extend(FACTIONS.iter().zip(1..).map(|(faction, i)| {
            json!({
                "path": format!("farm/rep/{}REP.ts", faction.replace(' ', "")), "name": format!("{faction} REP"),
                "description": format!("This script will farm {faction} reputation to rank 10."), "tags": ["rep"],
                "status": "not_downloaded", "size": 560 + i * 13, "updated": format!("2026-10-{:02}T02:05:53Z", i % 28 + 1),
            })
        }));
        Self {
            rows,
            fetched: ago(200),
        }
    }

    fn find(&mut self, path: &str) -> Option<&mut Value> {
        self.rows.iter_mut().find(|row| row["path"] == path)
    }

    fn search(&self, query: &dyn Fn(&str) -> String) -> Value {
        let text = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
        let (q, category, status) = (
            query("q").to_lowercase(),
            query("category"),
            query("status"),
        );
        let mut found: Vec<&Value> = self
            .rows
            .iter()
            .filter(|row| {
                format!(
                    "{} {} {}",
                    text(row, "name"),
                    text(row, "path"),
                    text(row, "description")
                )
                .to_lowercase()
                .contains(&q)
            })
            .filter(|row| {
                category.is_empty() || text(row, "path").starts_with(&format!("{category}/"))
            })
            .filter(|row| match status.as_str() {
                "" => true,
                "downloaded" => row["status"] != "not_downloaded",
                status => row["status"] == status,
            })
            .collect();
        found.sort_by_key(|row| text(row, "name").to_lowercase());
        match query("sort").as_str() {
            "updated" => found.sort_by_key(|row| std::cmp::Reverse(text(row, "updated"))),
            "size" => found.sort_by_key(|row| std::cmp::Reverse(row["size"].as_u64())),
            _ => {}
        }
        let folders: std::collections::BTreeSet<String> = self
            .rows
            .iter()
            .filter_map(|row| Some(text(row, "path").split_once('/')?.0.to_owned()))
            .collect();
        let number = |name: &str, or: usize| query(name).parse().unwrap_or(or);
        let page: Vec<_> = found
            .iter()
            .skip(number("offset", 0))
            .take(number("limit", 20))
            .collect();
        json!({
            "scripts": page, "matched": found.len(), "commit": "demo", "fetched": self.fetched,
            "categories": folders,
        })
    }
}

/// A made-up bot now: how it is, its script and its Script Options.
struct Now {
    how: How,
    script: Option<String>,
    options: Value,
    /// Its next load fails.
    unlucky: bool,
    /// Where it is, with the room.
    map: String,
    cell: String,
    pad: String,
    /// What it's fighting, by map ID.
    target: Option<i64>,
    /// Options > Game's options.
    game: Value,
}

impl Now {
    /// Its monster again, when something fights for it.
    fn fight(&mut self) {
        let here = |m: &&(&str, i64, &str)| m.0 == self.cell;
        if self.how.fights() && self.target.is_none() {
            self.target = monsters(&self.map).iter().find(here).map(|m| m.1);
        }
    }

    fn target_row(&self) -> Value {
        let found = monsters(&self.map)
            .iter()
            .find(|m| Some(m.1) == self.target);
        found.map_or(Value::Null, monster_row)
    }

    /// `snapshot` with where it is now and what it fights.
    fn live(&self, mut snapshot: Value) -> Value {
        snapshot["map"] = json!(self.map);
        snapshot["cell"] = json!(self.cell);
        snapshot["pad"] = json!(self.pad);
        let playing = snapshot["state"] == "playing";
        let target = self.target_row();
        let fights = playing && !target.is_null();
        let hp = 62_000 - now() / 2000 * 3100 % 62_000;
        snapshot["target"] = if fights {
            json!({ "name": target["name"], "hp": hp, "maxHp": 62_000 })
        } else {
            Value::Null
        };
        snapshot["inCombat"] = json!(fights);
        snapshot["pendingDrops"] = json!(if self.how.fights() { 3 } else { 0 });
        snapshot
    }
}

fn monster_row(&(_, id, name): &(&str, i64, &str)) -> Value {
    json!({ "id": 100 + id, "mapId": id, "name": name, "level": 80, "hp": 62_000, "maxHp": 62_000, "alive": true })
}

/// The answers of the Control section's routes; `None` for any other.
fn controlled(
    path: &str,
    query: &dyn Fn(&str) -> String,
    sent: &Value,
    now: &mut Now,
) -> Option<(u16, Value)> {
    let not_there =
        |message: String| json!({ "attacked": false, "reason": "no_monster", "message": message });
    let body = match path {
        "/map" => {
            let mut by_cell: Vec<Value> = Vec::new();
            for m in monsters(&now.map) {
                match by_cell.iter_mut().find(|c| c["cell"] == m.0) {
                    Some(cell) => cell["monsters"]
                        .as_array_mut()
                        .expect("a list")
                        .push(monster_row(m)),
                    None => by_cell.push(json!({ "cell": m.0, "monsters": [monster_row(m)] })),
                }
            }
            json!({
                "map": now.map.split('-').next(), "room": 7731, "cell": now.cell, "pad": now.pad,
                "cells": cells(&now.map), "monsters": by_cell, "playerCount": 1,
            })
        }
        "/map/join" | "/map/jump" | "/map/house" | "/player/goto" | "/player/rest" => {
            if query("name") == "Nobody" {
                return Some((
                    400,
                    json!({ "error": "that's you: goto another player", "code": "invalid_parameter" }),
                ));
            }
            let (before, cell) = (now.cell.clone(), query("cell"));
            if path == "/map/house" {
                now.map = "house-1".into();
            } else if path == "/map/join" {
                let map = query("map");
                now.map = match map.as_str() {
                    "nowhere" => "battleon-1".into(),
                    map if map.contains('-') => map.into(),
                    map => format!("{map}-100000"),
                };
            }
            if path.starts_with("/map/") {
                now.cell = if cell.is_empty() {
                    "Enter".into()
                } else {
                    cell
                };
                now.pad = if now.cell == "Enter" { "Spawn" } else { "Left" }.into();
            }
            if now.cell != before {
                now.target = None;
            }
            json!({ "map": now.map.split('-').next(), "cell": now.cell, "pad": now.pad })
        }
        "/skills/bar" => {
            let slots = SKILLS.iter().zip(1..).map(|((name, mana, target), slot)| {
                json!({ "slot": slot, "empty": name.is_empty(), "name": name, "mana": mana, "cooldown": 6000, "usable": !name.is_empty(), "target": target })
            });
            json!({ "slots": slots.collect::<Vec<_>>() })
        }
        "/skills/use" => {
            let slot = query("index").parse().unwrap_or(1usize).clamp(1, 5);
            let name = SKILLS[slot - 1].0;
            let refused = match slot {
                1 if now.target.is_none() => Some(("no_target", "No target".to_owned())),
                2 => Some(("not_ready", format!("{name} isn't ready yet"))),
                3 => Some(("no_mana", "Not enough mana".to_owned())),
                5 => Some(("empty_slot", "There's no skill in slot 5".to_owned())),
                _ => None,
            };
            let mut reply = json!({ "slot": slot, "name": name, "used": refused.is_none() });
            if let Some((reason, message)) = refused {
                reply["reason"] = json!(reason);
                reply["message"] = json!(message);
            }
            reply
        }
        "/combat/attack" => {
            let maps = query("maps");
            let ids: Vec<i64> = maps.split(',').filter_map(|id| id.parse().ok()).collect();
            let found = monsters(&now.map)
                .iter()
                .find(|m| m.0 == now.cell && (ids.is_empty() || ids.contains(&m.1)));
            match found {
                Some(m) => {
                    now.target = Some(m.1);
                    json!({ "attacked": true, "target": monster_row(m) })
                }
                None => not_there("There's no monster in this cell".into()),
            }
        }
        "/combat/cancel-target" => {
            now.target = None;
            now.fight();
            json!({ "target": now.target_row() })
        }
        "/combat/exit" => {
            now.target = None;
            now.fight();
            json!({ "map": now.map.split('-').next(), "cell": now.cell, "pad": now.pad, "inCombat": now.target.is_some() })
        }
        "/game/options" => {
            for (name, value) in sent.as_object().into_iter().flatten() {
                now.game[name] = value.clone();
            }
            now.game.clone()
        }
        _ => return None,
    };
    Some((200, body))
}

fn game_options() -> Value {
    json!({
        "lagKiller": true, "autoRelogin": true, "infiniteRange": true, "headlessMode": false, "streamerMode": false,
        "skipCutscenes": true, "disableFx": true, "hidePlayers": false, "magnetise": false, "attackWithoutTarget": false,
        "disableCollisions": false, "restPackets": true, "aggroMonsters": false, "walkSpeed": 8, "setFps": 0,
    })
}

fn snapshot(bot: &Demo, seed: u64, how: How, script: Option<&str>, started: u64) -> Value {
    let Demo(_, _, _, name, _, ran, gold, kills, _) = *bot;
    let minutes = ran + (now() - started) / MINUTE;
    let earning = match how {
        How::Stalled(since) => ran - since,
        How::Failed => ran - 14,
        How::Running | How::AutoAttack | How::AutoHunt => minutes,
        _ => ran,
    };
    let (gold, kills) = (gained(gold, earning, seed), gained(kills, earning, seed));
    let running = matches!(
        how,
        How::Running | How::Stalled(_) | How::Paused | How::Relogging
    );
    let status = match how {
        How::Failed => "[Error]",
        How::Paused => "[Paused]",
        _ if running => "[Running]",
        _ => "[Stopped]",
    };
    let state = match how {
        How::LoggedOut => "loggedOut",
        How::Relogging => "loading",
        _ => "playing",
    };
    let beat = now() / 2000 + seed;
    json!({
        "name": name,
        "state": state,
        "relogging": how == How::Relogging,
        "script": { "name": script.map(|s| s.rsplit('/').next().unwrap_or(s).trim_end_matches(".ts")), "path": script.map(|s| format!("/home/questwalker/Turu/scripts/{s}")), "status": status, "running": running },
        "auto": match how {
            How::AutoAttack => Some("Auto Attack"),
            How::AutoHunt => Some("Auto Hunt"),
            _ => None,
        },
        "server": "Galanoth",
        "map": MAPS[seed as usize % 3],
        "roomId": 7731,
        "cell": "m2",
        "pad": "Left",
        "level": 100,
        "gold": 61_204_880 + gold,
        "coins": 1250,
        "xp": kills * 4400,
        "hp": { "cur": 3000 + (beat * 37 % 2230), "max": 5230 },
        "mp": { "cur": 40 + (beat * 13 % 60), "max": 100 },
        "target": (state == "playing" && how != How::Failed && how != How::Idle)
            .then(|| json!({ "name": "Nulgath Larva", "hp": 62_000 - beat * 3100 % 62_000, "maxHp": 62_000 })),
        "stats": {
            "kills": kills, "deaths": seed % 3, "drops": kills / 160, "questsAccepted": kills / 50,
            "questsCompleted": kills / 50, "relogins": seed % 2,
            "runSeconds": (running || how == How::Failed).then_some(minutes * 60),
        },
        "session": running.then(|| json!({ "seconds": minutes * 60, "gold": gold, "xp": kills * 4400 })),
        "class": "LightCaster",
        "equipment": ["LightCaster", "Necrotic Sword of Doom", "Ascended Paragon Helm", "Dragonheart Cape"],
        "quests": ["Supplies to Spin The Wheel of Chance", "The Assistant"],
        "inventory": { "items": 231, "used": 214, "slots": 300 },
        "sampledAt": now(),
    })
}

fn events(seed: u64, how: How) -> Value {
    let at = |minutes: u64| now() - minutes * MINUTE;
    let mut list = vec![
        json!({ "at": at(52), "kind": "scriptStarted", "text": "Started" }),
        json!({ "at": at(46 - seed), "kind": "drop", "text": "Unidentified 13 x1" }),
        json!({ "at": at(21 + seed), "kind": "drop", "text": "Dark Crystal Shard x2" }),
        json!({ "at": at(8 + seed), "kind": "drop", "text": "Tainted Gem x3" }),
    ];
    if seed % 3 == 1 {
        list.push(json!({ "at": at(17), "kind": "death", "text": "Died" }));
    }
    match how {
        How::Failed => list.push(json!({ "at": at(14), "kind": "scriptError", "text": "Not enough Unidentified 13: quest 2857 can't be turned in" })),
        How::Relogging => list.push(json!({ "at": at(0), "kind": "relogin", "text": "Disconnected, relogging" })),
        _ => {}
    }
    list.sort_by_key(|event| event["at"].as_u64());
    for (seq, event) in list.iter_mut().enumerate() {
        event["seq"] = json!(seq);
    }
    Value::Array(list)
}

/// Six hours of points, as they'd be in `monitor.json`.
fn history(bot: &Demo, seed: u64) -> Value {
    let Demo(.., ran, gold, kills, how) = *bot;
    let quiet = match how {
        How::Stalled(minutes) => minutes,
        How::Failed => 14,
        _ => 0,
    };
    let points = (1..=ran.min(359)).rev().map(|ago| {
        let minute = (ran - ago).min(ran - quiet);
        let kills = gained(kills, minute, seed);
        json!({
            "at": now() - ago * MINUTE, "gold": 61_204_880 + gained(gold, minute, seed),
            "xp": kills * 4400, "kills": kills, "drops": kills / 160,
        })
    });
    points.collect()
}

fn saved(bot: &Demo, seed: u64, how: How, started: u64) -> Value {
    let Demo(machine, _, label, _, script, ..) = *bot;
    let snapshot = snapshot(bot, seed, how, script, started);
    let stats = &snapshot["stats"];
    let gains = match how {
        How::Stalled(minutes) => json!({
            "since": now() - minutes * MINUTE, "at": now(), "runSeconds": stats["runSeconds"],
            "counters": [stats["kills"], stats["drops"], stats["questsCompleted"], snapshot["gold"], snapshot["xp"]],
        }),
        _ => Value::Null,
    };
    json!({
        "label": label, "machine": machine, "lastSeen": now(), "events": events(seed, how),
        "history": history(bot, seed), "gains": gains, "snapshot": snapshot,
    })
}

fn resources(machine: &str) -> Value {
    let (os, version, cores, total, free, cpu) = if machine == VPS {
        (
            "linux",
            "Debian GNU/Linux 12 (bookworm) in a container",
            2,
            4 * GB,
            290 * MB,
            71.0,
        )
    } else {
        (
            "windows",
            "Windows 11 (build 22631)",
            12,
            24 * GB,
            9 * GB,
            38.0,
        )
    };
    let base = if machine == VPS { 520 } else { 912 };
    let hour: Vec<_> = (1..=60u64)
        .rev()
        .map(|ago| {
            json!([
                now() - ago * MINUTE,
                (base - ago * 3 + ago * ago % 17) * MB,
                free + ago * MB / 4
            ])
        })
        .collect();
    let container = (machine == VPS).then(|| json!({ "used": 1700 * MB, "limit": 2 * GB }));
    json!({
        "at": now(),
        "machine": {
            "os": os, "osVersion": version, "cores": cores, "cpuPercent": cpu,
            "memoryTotal": total, "memoryAvailable": free,
        },
        "process": {
            "cpuPercent": 34.0, "rss": base * MB, "peakRss": (base + 80) * MB, "container": container,
        },
        "history": hour,
    })
}

/// What the control API would answer, and what it does to the bot.
/// The control API's answer, with its status.
fn answer(route: &str, body: &str, now: &mut Now, library: &mut Library) -> (u16, Value) {
    let url = reqwest::Url::parse(&format!("http://turu{route}")).expect("a route");
    let query = |name: &str| {
        url.query_pairs()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    let path = url.path();
    let sent: Value = serde_json::from_str(body).unwrap_or_default();
    let no = |status: u16, why: &str| (status, json!({ "error": why }));
    // A script named in the query or the body is downloaded and loaded first.
    let named = match path {
        "/script/load" | "/scripts/info" => Some(query("path")),
        "/script/start" => sent["path"].as_str().map(str::to_owned),
        _ => None,
    };
    if let Some(named) = named {
        let Some(row) = library.find(&named) else {
            return no(404, &format!("no script at {named}"));
        };
        if path == "/scripts/info" {
            let mut row = row.clone();
            row["maps"] = json!(["tercessuinotlim", "evilwarnul", "battleon"]);
            row["deps"] = json!([
                "core/CoreBots.ts",
                "core/CoreFarms.ts",
                "core/CoreNation.ts"
            ]);
            return (200, row);
        }
        let busy = matches!(
            now.how,
            How::Running | How::Stalled(_) | How::Paused | How::Relogging
        );
        if busy && query("stop") != "1" {
            return no(409, "a script is running; stop it first");
        }
        if std::mem::take(&mut now.unlucky) {
            return no(
                502,
                "couldn't download core/CoreNation.ts: the connection was reset",
            );
        }
        if ["not_downloaded", "outdated"].contains(&row["status"].as_str().unwrap_or_default()) {
            row["status"] = json!("up_to_date");
        }
        now.script = Some(named);
        if path == "/script/load" {
            now.how = How::Idle;
        }
    }
    if let Some(answered) = controlled(path, &query, &sent, now) {
        return answered;
    }
    if path == "/auto/stop" || path == "/script/stop" {
        now.target = None;
    }
    let how = &mut now.how;
    let options = &mut now.options;
    *how = match path {
        "/script/start" | "/script/resume" => How::Running,
        "/script/pause" => How::Paused,
        "/script/stop" | "/auto/stop" | "/login" => How::Idle,
        "/auto/attack" => How::AutoAttack,
        "/auto/hunt" => How::AutoHunt,
        "/logout" => How::LoggedOut,
        _ => *how,
    };
    let body = match path {
        "/scripts/search" => library.search(&query),
        "/scripts/refresh" => {
            library.fetched = ago(0);
            json!({ "message": "68 scripts, 2 to update", "commit": "demo", "fetched": library.fetched })
        }
        "/script/start" => {
            json!({ "running": true, "options": "defaults", "optionsWindow": false })
        }
        "/script/options" => {
            let mut saved = false;
            for category in options["categories"].as_array_mut().into_iter().flatten() {
                for option in category["options"].as_array_mut().into_iter().flatten() {
                    let name = option["name"].as_str().unwrap_or_default().to_owned();
                    if !sent[&name].is_null() {
                        option["value"] = sent[&name].clone();
                        saved = true;
                    }
                }
            }
            if saved {
                options["options"] = json!("saved");
            }
            options.clone()
        }
        "/log" => {
            let since = query("since").parse::<u64>().unwrap_or(0);
            let next = self::now() / 5000;
            let from = if since == 0 { next - 40 } else { since };
            let lines: Vec<_> = (from..next)
                .map(|n| json!({ "time": n * 5000, "text": format!("Killing Nulgath Larva for Tainted Gem ({}/25)", n % 25) }))
                .collect();
            json!({ "lines": lines, "next": next })
        }
        _ => json!({ "ok": true }),
    };
    (200, body)
}

fn script_options() -> Value {
    json!({
        "script": "nation/SuppliesToSpinTheWheel.ts", "options": "defaults",
        "file": "SuppliesToSpinTheWheel.cfg",
        "categories": [{ "name": "Options", "options": [
            { "name": "maxUni", "displayName": "Unidentified 13 to farm", "description": "Stops at this many", "kind": "int", "value": 13 },
            { "name": "sellMems", "displayName": "Sell member items", "description": "Sells what only members can use", "kind": "bool", "value": true },
            { "name": "reward", "displayName": "Reward", "description": "What to take from each turn-in", "kind": "choice", "value": "Tainted_Gem", "choices": ["Tainted_Gem", "Dark_Crystal_Shard", "Diamond_of_Nulgath"] },
            { "name": "room", "displayName": "Room number", "description": "", "kind": "string", "value": "7731" },
        ] }],
    })
}

fn main() {
    let port = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(9121u16);
    let started = now();
    let mut libraries = HashMap::from([(HOME, Library::new()), (VPS, Library::new())]);
    // Where each bot's script is in the library.
    let script_of = |bot: &Demo| {
        let name = bot.4?;
        let known = SCRIPTS
            .iter()
            .find(|s| s.0.ends_with(&format!("/{name}.ts")));
        Some(known.map_or_else(|| format!("{name}.ts"), |s| s.0.to_owned()))
    };
    let mut bots: Vec<Now> = BOTS
        .iter()
        .enumerate()
        .map(|(i, b)| Now {
            map: MAPS[i % 3].into(),
            cell: "m2".into(),
            pad: "Left".into(),
            target: None,
            game: game_options(),
            how: b.8,
            script: script_of(b),
            options: script_options(),
            unlucky: b.3 == "Ashenfold",
        })
        .collect();

    // What an earlier run would have saved, so the hours are there at once.
    let dir = std::env::temp_dir().join(format!("turu-monitor-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let file = dir.join("monitor.json");
    let mut list: Vec<Value> = (0..BOTS.len())
        .map(|i| saved(&BOTS[i], i as u64, BOTS[i].8, started))
        .collect();
    let gone = Demo(
        HOME,
        "tab:9",
        "Tab 5",
        "Wrenlow",
        Some("Leveling"),
        120,
        800,
        4,
        How::Idle,
    );
    let mut gone = saved(&gone, 4, How::Idle, started);
    gone["lastSeen"] = json!(now() - 190 * MINUTE);
    list.push(gone);
    std::fs::write(&file, serde_json::to_vec(&list).expect("JSON")).expect("the saved bots");
    let hub = Hub::new(Some(file));
    let _ = std::fs::remove_dir_all(&dir);

    let key = || Key::new("demo-demo-demo-demo-demo-demo-demo".into());
    let asked = |flag: &str| std::env::args().any(|a| a == flag);
    let allow_control = !asked("--read-only");
    let (locked, older) = (asked("--locked"), asked("--older"));
    let server = Server::start(
        ([127, 0, 0, 1], port).into(),
        key(),
        key(),
        hub.clone(),
        env!("CARGO_PKG_VERSION").into(),
        allow_control,
    )
    .expect("the server");
    println!("http://{}", server.addr());

    // Each with when it's ready.
    let mut results: HashMap<&str, Vec<(u64, CommandResult)>> = HashMap::new();
    let mut first = true;
    loop {
        bots.iter_mut().for_each(Now::fight);
        for machine in [HOME, VPS] {
            let shown: Vec<Value> = BOTS
                .iter()
                .enumerate()
                .filter(|(_, b)| b.0 == machine)
                .map(|(i, b)| {
                    let seed = i as u64;
                    let process = b.1.starts_with("army:").then(|| {
                        json!({ "cpuPercent": 12.5 + seed as f64, "rss": (310 + seed * 9) * MB, "peakRss": (380 + seed * 9) * MB })
                    });
                    json!({
                        "id": b.1, "label": b.2, "snapshot": bots[i].live(snapshot(b, seed, bots[i].how, bots[i].script.as_deref(), started)),
                        "events": if first { events(seed, bots[i].how) } else { json!([]) },
                        "next": 8, "process": process,
                    })
                })
                .collect();
            let (due, waiting) = results
                .remove(machine)
                .unwrap_or_default()
                .into_iter()
                .partition::<Vec<_>, _>(|(at, _)| *at <= now());
            results.insert(machine, waiting);
            let ready: Vec<CommandResult> = due.into_iter().map(|(_, result)| result).collect();
            let mut report = json!({
                "machine": machine, "instance": "demo", "version": "demo", "host": machine,
                "resources": resources(machine), "bots": shown,
                "capabilities": Capabilities::new(!(locked && machine == VPS)),
                "results": ready,
            });
            if older && machine == VPS {
                report
                    .as_object_mut()
                    .expect("a report")
                    .remove("capabilities");
            }
            let report: Report = serde_json::from_value(report).expect("a report");
            hub.record_report(report);
            for command in hub.take_commands(machine, "demo") {
                let Some(i) = BOTS
                    .iter()
                    .position(|b| b.0 == machine && b.1 == command.bot)
                else {
                    continue;
                };
                println!("{} {} {}", BOTS[i].3, command.route, command.body);
                let library = libraries.get_mut(machine).expect("its library");
                let (status, body) = answer(&command.route, &command.body, &mut bots[i], library);
                let slow = BOTS[i].3 == "Duskwarden" && command.post;
                let at = now() + if slow { 5000 } else { 0 };
                let result = CommandResult {
                    seq: command.seq,
                    status,
                    body,
                };
                results.entry(machine).or_default().push((at, result));
            }
        }
        first = false;
        std::thread::sleep(Duration::from_millis(500));
    }
}
