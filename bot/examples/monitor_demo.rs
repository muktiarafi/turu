//! Turu Monitor & Control with made-up bots, to see the page without a game: two machines, a bot
//! that stalled, one that failed, one logged out, and one from its last run.
//!
//! `cargo run -p turu_bot --example monitor_demo [port]`, then <http://127.0.0.1:9121>. Commands
//! are answered but change nothing beyond the demo. With `--read-only`, Allow Control is off; with
//! `--locked`, vps-1 takes no commands; with `--older`, it doesn't say what it can do, as before M1.
//!
//! In the Vault, Questwalker's bank was loaded and the others' wasn't (Duskwarden's never, the rest
//! two hours ago). The game doesn't let go of "Guardian of Virtue's Seal" or take "The Assistant"
//! without a reward chosen, and picks up everything but the treasure potion. Quest 2857 exists.
//!
//! Every command takes Duskwarden five seconds. On the skill bar, 1 and 4 work (1 only with a
//! target), 2 isn't ready, 3 costs too much mana and 5 is empty. Leaving combat doesn't end it
//! while a script runs. Joining "nowhere" leaves the bot in battleon, and going to "Nobody" is refused.
//!
//! In the Chat, someone says something every 8 seconds. Kestrelle's host can't read chat, nobody has
//! said anything to Ashenfold, and nobody is in a party, so a line to one never shows. With
//! `--eventful`, something to be notified of happens every 8 seconds to one of the first three bots.
//!
//! Search Scripts lists made-up statuses of scripts by their real names. Loading one takes
//! Duskwarden five seconds, and fails the first time on Ashenfold.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use turu_bot::monitor::Hub;
use turu_bot::monitor::host::{HostCapabilities, HostControl, HostReply};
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
    vault: Vault,
    /// What its chat says; `None` where the host can't read it.
    chat: Option<Vec<Value>>,
    /// Per-bot Scheduler playlist entries and whether it runs.
    playlist: Vec<Value>,
    playlist_running: bool,
    /// Butler followers summoned by this bot, and optional master it follows.
    butler_followers: Vec<String>,
    butler_following: Option<String>,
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
        snapshot["pendingDrops"] = json!(self.vault.drops.len());
        snapshot["inventory"]["used"] = json!(self.vault.bag.len());
        snapshot["quests"] = json!(
            self.vault
                .quests
                .iter()
                .map(|q| &q["name"])
                .collect::<Vec<_>>()
        );
        snapshot
    }
}

fn monster_row(&(_, id, name): &(&str, i64, &str)) -> Value {
    json!({ "id": 100 + id, "mapId": id, "name": name, "level": 80, "hp": 62_000, "maxHp": 62_000, "alive": true })
}

/// How often someone says something in the zone.
const TALK_EVERY: u64 = 8_000;
/// What happens every [`TALK_EVERY`] with `--eventful`, to one of the first three bots.
const NEWS: [(&str, &str); 5] = [
    ("drop", "Void Aura x1"),
    (
        "scriptError",
        "GoldFarm failed: no monster called Moonfarer",
    ),
    ("death", "Died"),
    ("connectionLost", "Connection lost"),
    ("scriptStopped", "Leveling finished"),
];

/// Who says what in the zone as time goes by.
const TALK: [(&str, &str); 6] = [
    ("Moonfarer", "anyone for the weekly?"),
    ("Astra", "need one more healer, room 7731"),
    ("Lumenward", "gz!"),
    ("Moon Farer", "<b>brb</b> & back in 5%"),
    (
        "Moonfarer",
        "does the larva drop the voucher or only the blademaster? I've been at it for an hour and the wiki says both, which can't be right for the non-member one",
    ),
    ("Astra", "ty all"),
];

fn chat_line(seq: usize, at: u64, region: &str, sender: &str, text: &str) -> Value {
    json!({ "seq": seq, "at": at, "region": region, "sender": sender, "text": text, "mine": false, "map": "tercessuinotlim" })
}

/// What a bot's chat says at the start; Ashenfold's says nothing yet.
fn chat(bot: usize, me: &str) -> Vec<Value> {
    if me == "Ashenfold" {
        return Vec::new();
    }
    let at = |minutes: u64| now() - minutes * MINUTE;
    let mut lines = vec![
        chat_line(
            0,
            at(1500),
            "guild",
            "Lumenward",
            "war starts at eight, server time",
        ),
        chat_line(1, at(31), "zone", "Moonfarer", TALK[0].1),
        chat_line(2, at(30), "zone", "Astra", TALK[1].1),
        chat_line(3, at(12), "party", "Lumenward", "pulling in 3"),
        chat_line(
            4,
            at(9),
            "whisper",
            "Moon Farer",
            "are you there? you've been in this room all day",
        ),
        chat_line(5, at(8), "whisper", me, "yes, farming gems"),
        chat_line(6, at(4), "zone", TALK[4].0, TALK[4].1),
        chat_line(
            7,
            at(2),
            "zone",
            "AVeryLongCharacterNameThatGoesOnAndOn",
            TALK[3].1,
        ),
    ];
    lines[5]["mine"] = json!(true);
    lines[5]["to"] = json!("Moon Farer");
    lines.truncate(8 - bot % 2);
    for older in 0..24 {
        let (sender, text) = TALK[older % TALK.len()];
        let at = at(1400 - older as u64 * 55);
        lines.insert(1 + older, chat_line(0, at, "zone", sender, text));
    }
    for (seq, line) in lines.iter_mut().enumerate() {
        line["seq"] = json!(seq);
    }
    lines
}

/// The answers of the Chat section's routes; `None` for any other. Nobody is in a party, so what's
/// said there isn't shown.
fn talked(
    path: &str,
    query: &dyn Fn(&str) -> String,
    sent: &Value,
    me: &str,
    now: &mut Now,
) -> Option<(u16, Value)> {
    match path {
        "/chat" => {
            let Some(lines) = &now.chat else {
                return Some((
                    200,
                    json!({ "lines": [], "cursor": 0, "available": false, "gap": null }),
                ));
            };
            let since = query("since").parse().unwrap_or(0usize).min(lines.len());
            Some((
                200,
                json!({ "lines": lines[since..], "cursor": lines.len(), "available": true, "gap": null }),
            ))
        }
        "/packet/send" => {
            let packet = sent["packet"].as_str().unwrap_or_default();
            let target = sent["target"].as_str().unwrap_or("server");
            let kind =
                sent["kind"]
                    .as_str()
                    .unwrap_or(if target == "client" { "str" } else { "String" });
            if packet.trim().is_empty() {
                Some((400, json!({ "error": "packet is empty" })))
            } else {
                Some((200, json!({ "sent": true, "target": target, "kind": kind })))
            }
        }
        "/chat/send" => {
            let text = |name: &str| sent[name].as_str();
            let saying = match turu_bot::chat::saying(
                text("channel"),
                text("to"),
                text("text").unwrap_or_default(),
            ) {
                Ok(saying) => saying,
                Err(why) => {
                    return Some((400, json!({ "error": why, "code": "invalid_parameter" })));
                }
            };
            let region = saying.region.name();
            if let Some(lines) = now.chat.as_mut().filter(|_| region != "party") {
                let mut line = chat_line(lines.len(), self::now(), region, me, &saying.text);
                line["mine"] = json!(true);
                if let Some(to) = &saying.to {
                    line["to"] = json!(to);
                }
                lines.push(line);
            }
            Some((200, json!({ "channel": region, "to": saying.to })))
        }
        _ => None,
    }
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

/// What a made-up bot has: rows as the control API gives them.
struct Vault {
    bag: Vec<Value>,
    bank: Vec<Value>,
    /// When the bank was last seen (0: never), and whether that was this session.
    bank_as_of: u64,
    bank_loaded: bool,
    sets: Vec<(String, &'static str, Vec<&'static str>)>,
    drops: Vec<Value>,
    quests: Vec<Value>,
    registered: Vec<i64>,
}

/// Name, category, slot, AC, how many, the most of a stack, worn.
type DemoItem = (
    &'static str,
    &'static str,
    &'static str,
    bool,
    u64,
    u64,
    bool,
);
const GEAR: [DemoItem; 18] = [
    ("LightCaster", "Class", "Class", true, 1, 1, true),
    ("Void Highlord", "Class", "Class", true, 1, 1, false),
    ("Legion Revenant", "Class", "Class", true, 1, 1, false),
    ("ArchPaladin", "Class", "Class", false, 1, 1, false),
    (
        "Necrotic Sword of Doom",
        "Sword",
        "Weapon",
        false,
        1,
        1,
        true,
    ),
    (
        "Burning Blade of Abezeth",
        "Sword",
        "Weapon",
        true,
        1,
        1,
        false,
    ),
    (
        "Hollowborn Reaper's Scythe",
        "Polearm",
        "Weapon",
        true,
        1,
        1,
        false,
    ),
    ("Polly Roger", "Pet", "Pet", true, 1, 1, false),
    ("Ascended Paragon Armor", "Armor", "Armor", true, 1, 1, true),
    ("Void Highlord Armor", "Armor", "Armor", true, 1, 1, false),
    ("Ascended Paragon Helm", "Helm", "Helm", true, 1, 1, true),
    ("Dragonheart Cape", "Cape", "Cape", false, 1, 1, true),
    ("Tainted Gem", "Resource", "", true, 412, 1000, false),
    ("Dark Crystal Shard", "Resource", "", true, 96, 1000, false),
    ("Unidentified 13", "Item", "", true, 8, 13, false),
    ("Gold Voucher 500k", "Resource", "", true, 22, 300, false),
    ("Diamond of Nulgath", "Resource", "", true, 188, 1000, false),
    (
        "Guardian of Virtue's Seal",
        "Quest Item",
        "",
        false,
        1,
        1,
        false,
    ),
];

fn item(id: usize, of: DemoItem) -> Value {
    let (name, category, slot, ac, quantity, max, equipped) = of;
    let mut row = json!({
        "id": id, "name": name, "category": category, "quantity": quantity, "maxStack": max,
        "ac": ac, "equipped": equipped, "enhancementLevel": if slot.is_empty() || slot == "Pet" { 0 } else { 100 },
    });
    if !slot.is_empty() {
        row["slot"] = json!(slot);
    }
    row
}

fn quest(id: i64, name: &str, needs: &[(&str, i64, i64, bool)], rewards: &[&str]) -> Value {
    json!({
        "id": id, "name": name, "level": 80, "inProgress": true,
        "completable": needs.iter().all(|n| n.1 >= n.2),
        "requirements": needs.iter().zip(1..).map(|((name, have, quantity, temp), i)| json!({ "id": id * 10 + i, "name": name, "have": have, "quantity": quantity, "temp": temp })).collect::<Vec<_>>(),
        "rewards": rewards.iter().zip(1..).map(|(name, i)| json!({ "id": id * 100 + i, "name": name, "quantity": 1 })).collect::<Vec<_>>(),
    })
}

impl Vault {
    fn new(seed: usize) -> Self {
        let filler = |from: usize, count: usize, what: &'static str| {
            let kinds = ["Sword", "Helm", "Cape", "Armor", "Resource"];
            (0..count).map(move |n| {
                let kind = kinds[n % 5];
                let slot = if kind == "Sword" { "Weapon" } else { kind };
                let plain = kind == "Resource";
                let mut row = item(
                    from + n,
                    (
                        "",
                        kind,
                        if plain { "" } else { slot },
                        n % 3 == 0,
                        if plain { 40 + n as u64 } else { 1 },
                        if plain { 500 } else { 1 },
                        false,
                    ),
                );
                row["name"] = json!(format!("{what} {kind} {}", n + 1));
                row
            })
        };
        Self {
            bag: GEAR
                .iter()
                .enumerate()
                .map(|(i, g)| item(1000 + i, *g))
                .chain(filler(2000, 214 - GEAR.len(), "Skyguard"))
                .collect(),
            bank: filler(5000, 1180, "Darkovian").collect(),
            bank_as_of: if seed == 1 { 0 } else { now() - 124 * MINUTE },
            bank_loaded: seed == 0,
            sets: vec![
                (
                    "Farm".into(),
                    "account",
                    vec!["LightCaster", "Necrotic Sword of Doom"],
                ),
                (
                    "Solo".into(),
                    "account",
                    vec!["Void Highlord", "Void Highlord Armor"],
                ),
                (
                    "Boss set".into(),
                    "army",
                    if seed == 4 {
                        vec!["Legion Revenant", "Cape of Awe", "Helm of Awe"]
                    } else {
                        vec!["Legion Revenant", "Cape of Awe"]
                    },
                ),
                ("Solo".into(), "cbo", vec!["Void Highlord"]),
                (
                    "Farm".into(),
                    "cbo",
                    vec!["Legion Revenant", "Burning Blade of Abezeth"],
                ),
            ],
            drops: vec![
                item(
                    9001,
                    ("Nulgath's Chest Key", "Item", "", true, 2, 99, false),
                ),
                item(9002, ("Treasure Potion", "Item", "", true, 1, 500, false)),
                item(
                    9003,
                    ("Larva Claw Cape", "Cape", "Cape", false, 1, 1, false),
                ),
            ],
            quests: vec![
                quest(
                    2857,
                    "Supplies to Spin The Wheel of Chance",
                    &[
                        ("Nulgath Larva Husk", 7, 10, true),
                        ("Tainted Gem", 412, 25, false),
                    ],
                    &["Tainted Gem"],
                ),
                quest(
                    869,
                    "The Assistant",
                    &[("War-Torn Memorabilia", 25, 25, false)],
                    &["Tainted Gem", "Dark Crystal Shard", "Diamond of Nulgath"],
                ),
            ],
            registered: vec![2857],
        }
    }
}

fn the_name(row: &Value) -> &str {
    row["name"].as_str().unwrap_or_default()
}

/// The answers of the Vault section's routes; `None` for any other.
fn kept(path: &str, query: &dyn Fn(&str) -> String, now: &mut Now) -> Option<(u16, Value)> {
    let changes_gear = matches!(
        path,
        "/equip"
            | "/inventory/to-bank"
            | "/bank/to-inventory"
            | "/bank/load"
            | "/bank/deposit-ac-misc"
            | "/loadout/equip"
    );
    let mut stopped = Value::Null;
    if changes_gear && matches!(now.how, How::Running | How::Stalled(_) | How::Paused) {
        if query("stop") != "1" {
            return Some((
                409,
                json!({ "error": "a script is running; stop it first" }),
            ));
        }
        now.how = How::Idle;
        stopped = json!("SuppliesToSpinTheWheel.ts");
    }
    let v = &mut now.vault;
    let id = |name: &str| query(name).parse::<i64>().unwrap_or_default();
    let mut body = match path {
        "/inventory" => match query("container").as_str() {
            "bank" => {
                json!({ "bank": { "loaded": v.bank_loaded, "asOf": v.bank_loaded.then_some(v.bank_as_of), "used": if v.bank_loaded { v.bank.len() } else { 0 }, "slots": 1400, "items": if v.bank_loaded { v.bank.clone() } else { vec![] } } })
            }
            "temp" => {
                json!({ "temp": { "items": [item(7001, ("Nulgath Larva Husk", "Item", "", false, 7, 10, false))] } })
            }
            _ => json!({ "inventory": { "used": v.bag.len(), "slots": 300, "items": v.bag } }),
        },
        "/gear" => {
            let saved = v
                .bank
                .iter()
                .filter(|i| v.bank_as_of > 0 && i["slot"].is_string())
                .map(|i| {
                    let mut row = i.clone();
                    row["where"] = json!("bank");
                    row
                });
            json!({ "bankAsOf": v.bank_as_of, "items": saved.collect::<Vec<_>>() })
        }
        "/loadouts" => {
            let place = |name: &str| match v.bag.iter().find(|i| the_name(i) == name) {
                Some(i) if i["equipped"] == true => "worn",
                Some(_) => "bag",
                None if v.bank_as_of == 0 => "unknown",
                None => "missing",
            };
            let rows = v.sets.iter().map(|(name, source, items)| {
                let items: Vec<Value> = items.iter().map(|i| json!({ "name": i, "place": place(i) })).collect();
                json!({ "id": if *source == "cbo" { format!("cbo:{name}") } else { name.clone() }, "name": name, "source": source, "worn": items.iter().all(|i| i["place"] == "worn"), "items": items })
            });
            json!({ "loadouts": rows.collect::<Vec<_>>(), "problems": [] })
        }
        "/drops" => {
            json!({ "items": v.drops, "refused": [], "running": now.how == How::Running, "names": ["Tainted Gem", "Unidentified 13"], "rejectElse": false })
        }
        "/quests" => json!({ "quests": v.quests, "registered": v.registered }),
        "/quests/data" => {
            let found: Vec<Value> = (id("id") == 2857)
                .then(|| json!({ "id": 2857, "name": "Supplies to Spin The Wheel of Chance", "level": 80, "requirements": [{ "name": "Nulgath Larva Husk", "quantity": 10 }] }))
                .into_iter()
                .collect();
            json!({ "quests": found, "matched": found.len() })
        }
        "/equip" => {
            let from_bank = v.bank.iter().position(|i| i["id"] == id("item"));
            if let Some(at) = from_bank {
                let row = v.bank.remove(at);
                v.bag.push(row);
            }
            let Some(at) = v.bag.iter().position(|i| i["id"] == id("item")) else {
                return Some((200, json!({ "missing": [query("item")] })));
            };
            let slot = v.bag[at]["slot"].clone();
            for i in v.bag.iter_mut().filter(|i| i["slot"] == slot) {
                i["equipped"] = json!(false);
            }
            v.bag[at]["equipped"] = json!(true);
            let name = the_name(&v.bag[at]);
            json!({ "equipped": [name], "fromBank": if from_bank.is_some() { vec![name] } else { vec![] } })
        }
        "/loadout/equip" => {
            let wanted = query("name");
            let role = wanted.strip_prefix("cbo:");
            let name = role.unwrap_or(&wanted);
            let Some((_, _, items)) = v
                .sets
                .iter()
                .find(|s| s.0 == name && (s.1 == "cbo") == role.is_some())
            else {
                return Some((404, json!({ "error": format!("no loadout called {name}") })));
            };
            let (mut on, mut missing) = (Vec::new(), Vec::new());
            for item in items {
                let Some(at) = v.bag.iter().position(|i| the_name(i) == *item) else {
                    missing.push(*item);
                    continue;
                };
                let slot = v.bag[at]["slot"].clone();
                for i in v.bag.iter_mut().filter(|i| i["slot"] == slot) {
                    i["equipped"] = json!(false);
                }
                v.bag[at]["equipped"] = json!(true);
                on.push(*item);
            }
            json!({ "name": name, "equipped": on, "missing": missing })
        }
        "/loadout/save" => {
            let name = query("name");
            if v.sets.iter().any(|s| s.0 == name && s.1 != "cbo") && query("replace") != "1" {
                json!({ "saved": false, "name": name, "reason": "exists", "message": "there's one of that name" })
            } else {
                v.sets.retain(|s| s.0 != name || s.1 == "cbo");
                let to = if query("to") == "army" {
                    "army"
                } else {
                    "account"
                };
                v.sets.push((
                    name.clone(),
                    to,
                    vec!["LightCaster", "Necrotic Sword of Doom"],
                ));
                json!({ "saved": true, "name": name, "source": to })
            }
        }
        "/inventory/to-bank" | "/bank/to-inventory" => {
            let (from, to) = if path == "/bank/to-inventory" {
                (&mut v.bank, &mut v.bag)
            } else {
                (&mut v.bag, &mut v.bank)
            };
            let Some(at) = from.iter().position(|i| i["id"] == id("item")) else {
                return Some((
                    200,
                    json!({ "moved": false, "item": query("item"), "message": "it isn't there any more" }),
                ));
            };
            if the_name(&from[at]).starts_with("Guardian") {
                json!({ "moved": false, "item": from[at]["name"], "reason": "refused", "message": "the game kept it in the bag: this item can't be banked" })
            } else {
                let row = from.remove(at);
                let reply = json!({ "moved": true, "item": row["name"] });
                to.push(row);
                reply
            }
        }
        "/bank/load" => {
            (v.bank_loaded, v.bank_as_of) = (true, self::now());
            json!({})
        }
        "/bank/deposit-ac-misc" => {
            let misc = |i: &Value| i["ac"] == true && i["category"] == "Resource";
            let (gone, kept): (Vec<Value>, Vec<Value>) = v.bag.drain(..).partition(misc);
            v.bag = kept;
            let banked: Vec<Value> = gone.iter().take(20).map(|i| i["name"].clone()).collect();
            let left = gone.len() - banked.len();
            v.bag.extend(gone[banked.len()..].iter().cloned());
            v.bank.extend(gone.into_iter().take(20));
            json!({ "banked": banked, "left": left })
        }
        "/drops/pickup" | "/drops/pickup-all" => {
            let all = path == "/drops/pickup-all";
            let wanted =
                |i: &Value| (all || i["id"] == id("id")) && the_name(i) != "Treasure Potion";
            let refused = v
                .drops
                .iter()
                .any(|i| (all || i["id"] == id("id")) && the_name(i) == "Treasure Potion");
            let (picked, left): (Vec<Value>, Vec<Value>) = v.drops.drain(..).partition(wanted);
            v.drops = left;
            let names: Vec<Value> = picked.iter().map(|i| i["name"].clone()).collect();
            v.bag.extend(picked);
            json!({ "picked": names, "rejected": [], "left": if refused { json!([{ "item": "Treasure Potion", "reason": "the game refused it" }]) } else { json!([]) } })
        }
        "/drops/reject-all" => {
            let names: Vec<Value> = v.drops.drain(..).map(|i| i["name"].clone()).collect();
            json!({ "picked": [], "rejected": names, "left": [] })
        }
        "/quests/accept" => {
            v.quests.retain(|q| q["id"] != id("id"));
            v.quests.push(quest(
                id("id"),
                "Supplies to Spin The Wheel of Chance",
                &[("Nulgath Larva Husk", 0, 10, true)],
                &["Tainted Gem"],
            ));
            json!({ "id": id("id"), "name": "Supplies to Spin The Wheel of Chance", "done": true })
        }
        "/quests/complete" | "/quests/abandon" => {
            let Some(at) = v.quests.iter().position(|q| q["id"] == id("id")) else {
                return Some((
                    200,
                    json!({ "id": id("id"), "done": false, "message": "it isn't in progress" }),
                ));
            };
            let name = v.quests[at]["name"].clone();
            if path == "/quests/complete"
                && query("reward").is_empty()
                && v.quests[at]["rewards"]
                    .as_array()
                    .is_some_and(|r| r.len() > 1)
            {
                json!({ "id": id("id"), "name": name, "done": false, "reason": "refused", "message": "the game didn't take it: choose a reward" })
            } else {
                v.quests.remove(at);
                json!({ "id": id("id"), "name": name, "done": true })
            }
        }
        "/quest/register" => {
            v.registered.push(id("id"));
            json!({ "registered": v.registered })
        }
        "/quest/unregister" => {
            v.registered.retain(|q| *q != id("id"));
            json!({ "registered": v.registered })
        }
        _ => return None,
    };
    if !stopped.is_null() {
        body["stoppedScript"] = stopped;
    }
    Some((200, body))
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
fn answer(route: &str, body: &str, me: &str, now: &mut Now, library: &mut Library) -> (u16, Value) {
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
    if let Some(answered) = talked(path, &query, &sent, me, now) {
        return answered;
    }
    if let Some(answered) = kept(path, &query, now) {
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
        "/scheduler" => demo_scheduler(now),
        "/scheduler/add" => {
            if now.playlist_running {
                return (
                    409,
                    json!({ "error": "Cannot add scripts while the playlist is running." }),
                );
            }
            let p = query("path");
            let file = p.rsplit('/').next().unwrap_or(&p);
            let id = format!("demo-{}", now.playlist.len() + 1);
            now.playlist.push(
                json!({ "id": id, "name": file, "path": p, "status": "Queued", "seconds": null }),
            );
            demo_scheduler(now)
        }
        "/scheduler/remove" => {
            if now.playlist_running {
                return (
                    409,
                    json!({ "error": "Cannot remove scripts while the playlist is running." }),
                );
            }
            let id = query("id");
            now.playlist
                .retain(|e| e["id"].as_str() != Some(id.as_str()));
            demo_scheduler(now)
        }
        "/scheduler/move" => {
            if now.playlist_running {
                return (
                    409,
                    json!({ "error": "Cannot reorder scripts while the playlist is running." }),
                );
            }
            let id = query("id");
            let by: isize = query("by").parse().unwrap_or(0);
            if let Some(i) = now
                .playlist
                .iter()
                .position(|e| e["id"].as_str() == Some(id.as_str()))
            {
                let to = i as isize + by.signum();
                if (0..now.playlist.len() as isize).contains(&to) {
                    now.playlist.swap(i, to as usize);
                }
            }
            demo_scheduler(now)
        }
        "/scheduler/clear" => {
            if now.playlist_running {
                return (
                    409,
                    json!({ "error": "Cannot remove scripts while the playlist is running." }),
                );
            }
            now.playlist.clear();
            demo_scheduler(now)
        }
        "/scheduler/start" => {
            if now.playlist.is_empty() {
                return (409, json!({ "error": "The playlist is empty." }));
            }
            now.playlist_running = true;
            if let Some(first) = now.playlist.first_mut() {
                first["status"] = json!("Running");
            }
            demo_scheduler(now)
        }
        "/scheduler/stop" => {
            now.playlist_running = false;
            for entry in &mut now.playlist {
                if entry["status"] == "Running" {
                    entry["status"] = json!("Stopped");
                }
            }
            demo_scheduler(now)
        }
        "/butler" => demo_butler(me, now, None),
        "/butler/summon" => {
            let user = query("user");
            if !now
                .butler_followers
                .iter()
                .any(|u| u.eq_ignore_ascii_case(&user))
            {
                now.butler_followers.push(user.clone());
            }
            demo_butler(me, now, Some(format!("Summoned {user}.")))
        }
        "/butler/release" => {
            let user = query("user");
            now.butler_followers
                .retain(|u| !u.eq_ignore_ascii_case(&user));
            demo_butler(me, now, Some(format!("Released {user}.")))
        }
        "/butler/summon-all" => {
            for user in ["Miravane", "Duskwarden"] {
                if !user.eq_ignore_ascii_case(me)
                    && !now
                        .butler_followers
                        .iter()
                        .any(|u| u.eq_ignore_ascii_case(user))
                {
                    now.butler_followers.push(user.into());
                }
            }
            demo_butler(me, now, Some("Summoned available accounts.".into()))
        }
        "/butler/release-all" => {
            now.butler_followers.clear();
            demo_butler(me, now, Some("Released all followers.".into()))
        }
        "/butler/follow" => {
            let master = query("master");
            now.butler_following = Some(master.clone());
            demo_butler(me, now, Some(format!("Following {master}.")))
        }
        "/butler/unfollow" => {
            now.butler_following = None;
            demo_butler(me, now, Some("Stopped following.".into()))
        }
        _ => json!({ "ok": true }),
    };
    (200, body)
}

fn demo_scheduler(now: &Now) -> Value {
    let count = now.playlist.len();
    let summary = if now.playlist_running {
        format!("Started at 14:20:00 · running 1 of {count}")
    } else if count == 1 {
        "1 script".into()
    } else {
        format!("{count} scripts")
    };
    json!({
        "running": now.playlist_running,
        "summary": summary,
        "current": now.playlist_running.then_some(0),
        "entries": now.playlist,
    })
}

fn demo_butler(who: &str, now: &Now, message: Option<String>) -> Value {
    let following = now
        .butler_following
        .as_ref()
        .map(|master| json!({ "master": master, "summoned": false, "parked": false }));
    let summoned = |u: &str| {
        now.butler_followers
            .iter()
            .any(|f| f.eq_ignore_ascii_case(u))
    };
    let roster = [
        (
            "Miravane",
            "Twig",
            "tercessuinotlim-7731",
            "m2",
            "ArchPaladin",
            None,
            None,
        ),
        (
            "Duskwarden",
            "Twig",
            "battleon-1",
            "Enter",
            "Lord of Order",
            None,
            None,
        ),
        (
            "Tinderfox",
            "Twig",
            "icestormarena-4402",
            "r3",
            "Legion Revenant",
            Some("SwagTokenA"),
            Some("Running SwagTokenA"),
        ),
        (
            "Oakhollow",
            "Yorumi",
            "battleon-1",
            "Enter",
            "LightCaster",
            None,
            Some("On Yorumi, not Twig"),
        ),
    ];
    let accounts: Vec<Value> = roster
        .iter()
        .filter(|(u, ..)| !u.eq_ignore_ascii_case(who))
        .map(|(u, server, map, cell, class, script, unavail)| {
            let is_sum = summoned(u);
            json!({
                "username": u,
                "server": server,
                "map": map,
                "cell": cell,
                "class": class,
                "attacking": is_sum,
                "following": if is_sum { who } else { "" },
                "followers": [],
                "script": script,
                "parking": false,
                "summoned": is_sum,
                "unavailable": if is_sum { None } else { *unavail },
            })
        })
        .collect();
    let mut out = json!({
        "enabled": true,
        "username": who,
        "server": "Twig",
        "following": following,
        "followers": now.butler_followers,
        "suspended": null,
        "accounts": accounts,
    });
    if let Some(msg) = message {
        out["message"] = json!(msg);
    }
    out
}

struct DemoHost {
    available: bool,
    with_update: bool,
    updating: Mutex<bool>,
    launched: Mutex<Vec<String>>,
    queue_state: Mutex<Value>,
    library: Mutex<Library>,
}

impl DemoHost {
    fn new(available: bool, with_update: bool) -> Self {
        Self {
            available,
            with_update,
            updating: Mutex::new(false),
            launched: Mutex::new(Vec::new()),
            queue_state: Mutex::new(demo_queue_initial()),
            library: Mutex::new(Library::new()),
        }
    }
}

fn demo_queue_initial() -> Value {
    json!({
        "available": true,
        "config": {
            "name": "Daily Ultras",
            "delayBetweenStepsSeconds": 5,
            "delayBetweenLaunchesSeconds": 3,
            "timeoutMinutes": 30,
            "steps": [
                {
                    "name": "Squad 1",
                    "scriptPath": "nation/EmblemofNulgath.ts",
                    "status": "Pending",
                    "accounts": [
                        { "username": "Questwalker", "displayName": "Questwalker", "label": "Questwalker", "scriptPath": null, "scriptLabel": "(Uses Squad Script)", "status": "Idle" },
                        { "username": "Duskwarden", "displayName": "Duskwarden", "label": "Duskwarden", "scriptPath": null, "scriptLabel": "(Uses Squad Script)", "status": "Idle" },
                        { "username": "Miravane", "displayName": "Miravane", "label": "Miravane", "scriptPath": "farm/GoldFarm.ts", "scriptLabel": "GoldFarm.ts", "status": "Idle" }
                    ]
                },
                {
                    "name": "Squad 2",
                    "scriptPath": "farm/GoldFarm.ts",
                    "status": "Pending",
                    "accounts": [
                        { "username": "Briarwick", "displayName": "Briarwick", "label": "Briarwick", "scriptPath": null, "scriptLabel": "(Uses Squad Script)", "status": "Idle" },
                        { "username": "Cindervale", "displayName": "Cindervale", "label": "Cindervale", "scriptPath": null, "scriptLabel": "(Uses Squad Script)", "status": "Idle" }
                    ]
                }
            ]
        },
        "presets": ["Daily Ultras", "Nation Farm"],
        "status": {
            "running": false,
            "paused": false,
            "canPause": false,
            "canResume": false,
            "text": "Ready to start queue.",
            "activeStep": 0,
            "progress": 0.0
        }
    })
}

impl HostControl for DemoHost {
    fn capabilities(&self) -> HostCapabilities {
        HostCapabilities {
            can_launch_accounts: self.available,
            can_focus_tabs: self.available,
            can_close_tabs: self.available,
            has_army_queue: self.available,
        }
    }

    fn update_status(&self) -> Option<Value> {
        if !self.with_update {
            return None;
        }
        let busy = *self.updating.lock().unwrap();
        Some(json!({
            "version": "v0.5.0",
            "current": env!("CARGO_PKG_VERSION"),
            "url": "https://github.com/muktiarafi/turu/releases/tag/v0.5.0",
            "download": "https://github.com/muktiarafi/turu/releases/download/v0.5.0/turu.tar.gz",
            "prerelease": false,
            "canInstall": self.available,
            "install": if busy {
                json!({ "state": "busy", "message": "Downloading Turu v0.5.0…" })
            } else {
                json!({ "state": "idle" })
            },
        }))
    }

    fn install_update(&self, _stop_running: bool) -> Option<HostReply> {
        if !self.with_update {
            return None;
        }
        if !self.available {
            return Some((409, json!({ "error": "This client can't update itself." })));
        }
        *self.updating.lock().unwrap() = true;
        Some((202, json!({ "updating": "Downloading Turu v0.5.0…" })))
    }

    fn accounts(&self, _online_names: &[String]) -> Value {
        if !self.available {
            return json!({ "available": false, "accounts": [], "groups": [] });
        }
        let launched = self.launched.lock().unwrap();
        let is_on = |u: &str| {
            matches!(u, "Questwalker" | "Duskwarden" | "Miravane" | "Tinderfox")
                || launched.iter().any(|x| x.eq_ignore_ascii_case(u))
        };
        let list = [
            ("Questwalker", "", &["Farm", "Ultras"][..], &["Main"][..]),
            ("Duskwarden", "", &["Ultras"][..], &["Support"][..]),
            ("Miravane", "", &["Farm"][..], &["Gold"][..]),
            ("Tinderfox", "", &["Ultras"][..], &[][..]),
            ("Briarwick", "", &["Farm"][..], &["Alt"][..]),
            ("Cindervale", "", &["Ultras"][..], &["Alt"][..]),
        ];
        let accounts: Vec<Value> = list
            .iter()
            .map(|(u, dn, groups, tags)| {
                json!({
                    "username": u, "displayName": dn, "label": u,
                    "tags": tags, "groups": groups, "online": is_on(u),
                })
            })
            .collect();
        let groups: Vec<Value> = [
            ("Farm", &["Questwalker", "Miravane", "Briarwick"][..]),
            ("Ultras", &["Questwalker", "Duskwarden", "Tinderfox", "Cindervale"][..]),
        ]
        .iter()
        .map(|(name, members)| {
            let online = members.iter().filter(|m| is_on(m)).count();
            json!({ "name": name, "accounts": members, "onlineCount": online, "totalCount": members.len() })
        })
        .collect();
        json!({
            "available": true,
            "accounts": accounts,
            "groups": groups,
            "server": "Twig",
            "mode": "tab",
            "autoStart": true,
            "script": "GoldFarm.ts",
        })
    }

    fn launch_accounts(&self, body: &[u8], _online_names: &[String]) -> HostReply {
        let req: Value = serde_json::from_slice(body).unwrap_or_default();
        let mut launched = self.launched.lock().unwrap();
        if let Some(u) = req["username"].as_str() {
            launched.push(u.to_owned());
            return (200, json!({ "launched": [u], "skipped": [], "failed": [] }));
        }
        if let Some(g) = req["group"].as_str() {
            let add = if g.eq_ignore_ascii_case("Farm") {
                "Briarwick"
            } else {
                "Cindervale"
            };
            launched.push(add.to_owned());
            return (
                200,
                json!({ "launched": [add], "skipped": ["Questwalker"], "failed": [] }),
            );
        }
        (400, json!({ "error": "Specify username or group." }))
    }

    fn focus_tab(&self, tab_id: u32) -> HostReply {
        (200, json!({ "focused": format!("tab:{tab_id}") }))
    }

    fn close_tab(&self, tab_id: u32) -> HostReply {
        (200, json!({ "closed": format!("tab:{tab_id}") }))
    }

    fn army_queue(&self) -> Value {
        if !self.available {
            return json!({ "available": false });
        }
        self.queue_state.lock().unwrap().clone()
    }

    fn army_queue_action(&self, action: &str, body: &[u8]) -> HostReply {
        let mut q = self.queue_state.lock().unwrap();
        match action {
            "start" => {
                q["status"] = json!({ "running": true, "paused": false, "canPause": true, "canResume": false, "text": "Running Squad 1 (3 accounts)...", "activeStep": 1, "progress": 25.0 });
                q["config"]["steps"][0]["status"] = json!("Running");
                q["config"]["steps"][0]["accounts"][0]["status"] = json!("Running");
                q["config"]["steps"][0]["accounts"][1]["status"] = json!("Launching...");
                q["config"]["steps"][0]["accounts"][2]["status"] = json!("Waiting");
            }
            "pause" => {
                q["status"]["paused"] = json!(true);
                q["status"]["canPause"] = json!(false);
                q["status"]["canResume"] = json!(true);
                q["status"]["text"] =
                    json!("Queue PAUSED. Current squad will finish, then wait for Resume.");
            }
            "resume" => {
                q["status"]["paused"] = json!(false);
                q["status"]["canPause"] = json!(true);
                q["status"]["canResume"] = json!(false);
                q["status"]["text"] = json!("Running Squad 1 (3 accounts)...");
            }
            "stop" => {
                *q = demo_queue_initial();
            }
            "preset" => {
                let req: Value = serde_json::from_slice(body).unwrap_or_default();
                if let Some(name) = req["name"].as_str() {
                    q["config"]["name"] = json!(name);
                }
            }
            "step-script" => {
                let req: Value = serde_json::from_slice(body).unwrap_or_default();
                let step = req["step"].as_u64().unwrap_or(0) as usize;
                let path = req["path"].as_str().unwrap_or_default().trim();
                let file = path.rsplit('/').next().unwrap_or(path);
                if let Some(m) = req["member"].as_u64() {
                    let m = m as usize;
                    q["config"]["steps"][step]["accounts"][m]["scriptPath"] = if path.is_empty() {
                        Value::Null
                    } else {
                        json!(path)
                    };
                    q["config"]["steps"][step]["accounts"][m]["scriptLabel"] =
                        json!(if path.is_empty() {
                            "(Uses Squad Script)"
                        } else {
                            file
                        });
                } else {
                    q["config"]["steps"][step]["scriptPath"] = if path.is_empty() {
                        Value::Null
                    } else {
                        json!(path)
                    };
                }
            }
            _ => return (404, json!({ "error": "no such Army Queue action" })),
        }
        (200, q.clone())
    }

    fn scripts_search(&self, query: &str) -> Option<HostReply> {
        let lib = self.library.lock().unwrap();
        let params: Vec<(String, String)> = reqwest::Url::parse(&format!("http://turu/?{query}"))
            .map(|u| {
                u.query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let get = |k: &str| {
            params
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        Some((200, lib.search(&get)))
    }

    fn scripts_info(&self, query: &str) -> Option<HostReply> {
        let mut lib = self.library.lock().unwrap();
        let path = reqwest::Url::parse(&format!("http://turu/?{query}"))
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "path")
                    .map(|(_, v)| v.into_owned())
            })
            .unwrap_or_default();
        let Some(row) = lib.find(&path) else {
            return Some((404, json!({ "error": format!("no script at {path}") })));
        };
        let mut row = row.clone();
        row["maps"] = json!(["tercessuinotlim", "evilwarnul", "battleon"]);
        row["deps"] = json!(["core/CoreBots.ts", "core/CoreFarms.ts"]);
        Some((200, row))
    }

    fn scripts_refresh(&self) -> Option<HostReply> {
        let mut lib = self.library.lock().unwrap();
        lib.fetched = ago(0);
        Some((200, json!({ "fetched": lib.fetched })))
    }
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
            vault: Vault::new(i),
            chat: (b.3 != "Kestrelle").then(|| chat(i, b.3)),
            playlist: if i == 0 {
                vec![
                    json!({ "id": "p1", "name": "SuppliesToSpinTheWheel.ts", "path": "nation/various/SuppliesToSpinTheWheel.ts", "status": "Queued", "seconds": 1840 }),
                    json!({ "id": "p2", "name": "GoldFarm.ts", "path": "farm/GoldFarm.ts", "status": "Queued", "seconds": null }),
                    json!({ "id": "p3", "name": "SwagTokenA.ts", "path": "nation/various/SwagTokenA.ts", "status": "Queued", "seconds": null }),
                ]
            } else {
                Vec::new()
            },
            playlist_running: false,
            butler_followers: if i == 0 { vec!["Miravane".into()] } else { Vec::new() },
            butler_following: None,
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
    let allow_raw = allow_control && !asked("--no-raw-packets");
    let (locked, older, headless, with_update) = (
        asked("--locked"),
        asked("--older"),
        asked("--headless"),
        asked("--update"),
    );
    hub.set_host(Arc::new(DemoHost::new(!headless, with_update)));
    let server = Server::start(
        ([127, 0, 0, 1], port).into(),
        key(),
        key(),
        hub.clone(),
        env!("CARGO_PKG_VERSION").into(),
        allow_control,
    )
    .expect("the server");
    server.set_allow_raw_packets(allow_raw);
    println!("http://{}", server.addr());

    // Each with when it's ready.
    let mut results: HashMap<&str, Vec<(u64, CommandResult)>> = HashMap::new();
    let mut first = true;
    // What happened to the bots since: the next number, and the events not reported yet.
    let (mut next, mut happened) = ([8u64; BOTS.len()], vec![Vec::<Value>::new(); BOTS.len()]);
    let mut beat = now() / TALK_EVERY;
    loop {
        bots.iter_mut().for_each(Now::fight);
        if now() / TALK_EVERY != beat {
            beat = now() / TALK_EVERY;
            let (sender, text) = TALK[beat as usize % TALK.len()];
            for lines in bots.iter_mut().filter_map(|b| b.chat.as_mut()) {
                if !lines.is_empty() {
                    lines.push(chat_line(lines.len(), now(), "zone", sender, text));
                }
            }
            if asked("--eventful") {
                let (i, (kind, text)) = (beat as usize % 3, NEWS[beat as usize % NEWS.len()]);
                happened[i]
                    .push(json!({ "seq": next[i], "at": now(), "kind": kind, "text": text }));
                next[i] += 1;
            }
        }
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
                        "events": if first { events(seed, bots[i].how) } else { json!(std::mem::take(&mut happened[i])) },
                        "next": next[i], "process": process,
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
                "capabilities": Capabilities::new(!(locked && machine == VPS)).with_raw_packets(allow_raw),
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
                let (status, body) = answer(
                    &command.route,
                    &command.body,
                    BOTS[i].3,
                    &mut bots[i],
                    library,
                );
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
