//! The one-line `summary` that leads every tool's answer: what a person would say at a glance,
//! so the model needn't dig through the JSON for the gist.

use turu_api_types::{
    Character, Container, Inventory, LogLine, MapInfo, QuestIndex, Quests, RunInfo, ScriptDetails,
    ScriptSearch, Status,
};

/// `1234567` -> `1,234,567`.
pub fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What runs, and whose.
pub fn runs(runs: &[RunInfo]) -> String {
    match runs.first() {
        None => "nothing runs".into(),
        Some(run) => {
            let what = run.what.as_deref().unwrap_or("a Console snippet");
            format!(
                "{what} runs ({}'s {}, job {})",
                run.holder, run.kind, run.id
            )
        }
    }
}

pub fn status(status: &Status, character: Option<&Character>) -> String {
    if !status.connected || !status.game_loaded {
        return format!("The game isn't loaded yet; {}.", runs(&status.runs));
    }
    if status.relogging {
        return "An auto-relogin is under way.".into();
    }
    let Some(place) = status
        .place
        .as_ref()
        .filter(|_| status.logged_in == Some(true))
    else {
        return format!("Not logged in; {}.", runs(&status.runs));
    };
    let who = match character {
        Some(c) => {
            let class = c
                .class
                .as_ref()
                .map(|k| format!(" {} (rank {})", k.name, k.rank))
                .unwrap_or_default();
            format!(
                "{}, level {}{class}, {}/{} HP, {} gold",
                c.username,
                c.level,
                c.health,
                c.max_health,
                thousands(c.gold)
            )
        }
        None => format!(
            "{}, level {}, {}/{} HP",
            place.username, place.level, place.health, place.max_health
        ),
    };
    format!(
        "{who}, in {} ({}) on {}; {}.",
        place.map,
        place.cell,
        if place.server.is_empty() {
            "?"
        } else {
            &place.server
        },
        runs(&status.runs)
    )
}

fn container(name: &str, c: &Container, q: bool) -> String {
    let space = match c.slots {
        Some(slots) => format!("{}/{slots} used", c.used),
        None => plural(c.used as usize, "item", "items"),
    };
    if c.loaded == Some(false) {
        return format!("{name} not loaded this session");
    }
    if q {
        format!("{name} {space}, {} matching", c.matched)
    } else {
        format!("{name} {space}")
    }
}

pub fn inventory(inv: &Inventory, q: bool) -> String {
    let parts: Vec<String> = [
        ("inventory", &inv.inventory),
        ("temp", &inv.temp),
        ("house", &inv.house),
        ("bank", &inv.bank),
    ]
    .into_iter()
    .filter_map(|(name, c)| c.as_ref().map(|c| container(name, c, q)))
    .collect();
    format!("{}.", parts.join("; "))
}

pub fn map(map: &MapInfo) -> String {
    let monsters: Vec<String> = map
        .monsters
        .iter()
        .map(|cell| {
            let mut names: Vec<&str> = Vec::new();
            for m in &cell.monsters {
                if !names.contains(&m.name.as_str()) {
                    names.push(&m.name);
                }
            }
            format!("{}: {}", cell.cell, names.join(", "))
        })
        .collect();
    let monsters = if monsters.is_empty() {
        "no monsters".into()
    } else {
        monsters.join("; ")
    };
    format!(
        "{} ({}), at {} / {}, {}; {}.",
        map.map,
        map.room,
        map.cell,
        map.pad,
        plural(map.player_count, "player", "players"),
        monsters
    )
}

pub fn quests(game: Option<&Quests>, data: Option<&QuestIndex>) -> String {
    let mut parts = Vec::new();
    if let Some(game) = game {
        let each: Vec<String> = game
            .quests
            .iter()
            .map(|q| {
                let state = if q.completable {
                    "ready to turn in"
                } else if q.in_progress {
                    "in progress"
                } else if q.daily_done {
                    "done today"
                } else if q.available {
                    "available"
                } else if !q.unlocked {
                    "locked"
                } else {
                    "not available"
                };
                format!("{} {} ({state})", q.id, q.name)
            })
            .collect();
        if !each.is_empty() {
            parts.push(each.join("; "));
        } else if game.missing.is_empty() {
            parts.push("No quests in progress".to_owned());
        }
        if !game.missing.is_empty() {
            let ids: Vec<String> = game.missing.iter().map(i64::to_string).collect();
            parts.push(match &game.note {
                Some(note) => format!("{} {note}", ids.join(", ")),
                None => format!("the game didn't load {}", ids.join(", ")),
            });
        }
    }
    if let Some(data) = data {
        let shown = data.quests.len();
        parts.push(if data.matched > shown {
            format!("quest data: {} matched, first {shown} shown", data.matched)
        } else {
            format!("quest data: {}", plural(data.matched, "quest", "quests"))
        });
    }
    format!("{}.", parts.join("; "))
}

pub fn search(search: &ScriptSearch) -> String {
    if search.commit.is_empty() && search.matched == 0 {
        return "The scripts' index hasn't been fetched yet and no script matched.".into();
    }
    let names: Vec<&str> = search
        .scripts
        .iter()
        .take(5)
        .map(|s| s.path.as_str())
        .collect();
    if names.is_empty() {
        return "No script matched.".into();
    }
    let more = if search.matched > names.len() {
        format!(" and {} more", search.matched - names.len())
    } else {
        String::new()
    };
    format!(
        "{} matched: {}{more}. Read one's options with script_info before running it.",
        plural(search.matched, "script", "scripts"),
        names.join(", ")
    )
}

pub fn script(info: &ScriptDetails) -> String {
    let options = match &info.options {
        Some(options) => {
            let count = options["categories"].as_array().map_or(0, |c| {
                c.iter()
                    .map(|c| c["options"].as_array().map_or(0, Vec::len))
                    .sum()
            });
            plural(count, "option", "options")
        }
        None => format!(
            "options unknown ({})",
            info.options_note.as_deref().unwrap_or("unreadable")
        ),
    };
    format!(
        "{} ({}, {}): {options}.",
        info.script.name,
        info.script.path,
        info.script.status.replace('_', " ")
    )
}

pub fn logs(lines: &[LogLine], skipped: usize) -> String {
    let earlier = if skipped > 0 {
        format!(" ({skipped} earlier left out)")
    } else {
        String::new()
    };
    match lines.last() {
        None => "No new log lines.".into(),
        Some(last) => format!(
            "{}{earlier}; the last: {}",
            plural(lines.len(), "line", "lines"),
            last.text.chars().take(160).collect::<String>()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(-1000), "-1,000");
    }

    #[test]
    fn says_what_runs() {
        assert_eq!(runs(&[]), "nothing runs");
        let run = RunInfo {
            id: 41,
            kind: "script".into(),
            holder: "agent".into(),
            what: Some("FarmRep.ts".into()),
            resumed: false,
        };
        assert_eq!(runs(&[run]), "FarmRep.ts runs (agent's script, job 41)");
    }
}
