//! The journal: what happened to the bot that a watcher wants to resume from, numbered so a
//! reader can ask for everything after the last number it saw (docs/AQW_MCP_PROPOSAL.md, M1a).
//! The control API's `/events` sends its entries; `?since_news=` replays them after a reconnect,
//! and a run's start answers the number to follow it from, so nothing that happens between the
//! start and the first read is missed.
//!
//! Entries come from the event bus ([`Journal::on_event`]: deaths, turn-ins, maps, items, levels,
//! logins) and from the runners themselves ([`Journal::run_started`], [`Journal::run_ended`]: a
//! script, a Console snippet or Auto starting and ending). Recording never blocks on the game: it runs inside `on_flash_call`.

use crate::events::BotEvent;
use crate::runs::Run;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many entries are kept. A reader further behind gets a `gap`.
pub const KEPT: usize = 1000;

/// One entry, as `/events` sends it (its `kind` is the server-sent event's name).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Counts up from 0 in this bot.
    pub seq: u64,
    /// ms since 1970.
    pub at: u64,
    #[serde(skip)]
    pub kind: &'static str,
    /// What the frame carries besides `seq` and `at`.
    #[serde(flatten)]
    pub data: Value,
}

/// What ran: the `kind` of a `run` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Script,
    Snippet,
    Auto,
    /// Human operator holds manual control (signals external drivers like guild-driver or MCP
    /// without blocking direct Control/Vault actions).
    Manual,
}

impl RunKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Snippet => "snippet",
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// `main` returned.
    Finished,
    /// Stop (from anyone), or the bot's own stop.
    Stopped,
    /// A script stopped by an auto-relogin, which starts it again once logged in. Not an end:
    /// the run is `suspended`, then `started` again with the same `runId` and `resumed`, or
    /// `ended` (`stopped`) if the relogin gives up (`crate::runs`). Scripts only: a relogin
    /// neither stops nor restarts Auto or a snippet.
    Relogin,
    /// Its deadline stopped it (the agent's hunt): neither the user's Stop nor a failure, so it
    /// doesn't count toward the agent's back-off.
    TimedOut,
    /// It threw or failed: the first line of the error.
    Failed(String),
}

impl RunEnd {
    /// The journal's `outcome`: `finished`, `stopped`, `timedOut` or `failed`; `None` for
    /// [`RunEnd::Relogin`], which isn't an end.
    pub fn outcome(&self) -> Option<&'static str> {
        match self {
            Self::Finished => Some("finished"),
            Self::Stopped => Some("stopped"),
            Self::Relogin => None,
            Self::TimedOut => Some("timedOut"),
            Self::Failed(_) => Some("failed"),
        }
    }

    /// A script stopped: by an auto-relogin that will start it again, else by Stop.
    pub fn script_stopped(bot: &crate::Bot) -> Self {
        if bot
            .servers
            .stopping_for_relogin
            .load(std::sync::atomic::Ordering::Acquire)
        {
            Self::Relogin
        } else {
            Self::Stopped
        }
    }

    /// Failed, with the error's first line.
    pub fn failed(error: &str) -> Self {
        Self::Failed(error.lines().next().unwrap_or_default().to_owned())
    }
}

#[derive(Default)]
struct Entries {
    next: u64,
    list: VecDeque<Entry>,
}

/// The entries since a number: see [`Journal::since`].
#[derive(Debug, Clone, PartialEq)]
pub struct Since {
    pub entries: Vec<Entry>,
    /// The number to ask from next time.
    pub next: u64,
    /// Where reading resumes when it can't resume where asked: entries asked for were dropped
    /// before they could be read (the first one still kept, where `entries` starts), or the
    /// number is past the end (from before the bot restarted: the end). `None` otherwise.
    pub gap_until: Option<u64>,
}

#[derive(Default)]
pub struct Journal {
    entries: Mutex<Entries>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Journal {
    /// Adds an entry and answers its number.
    pub fn record(&self, kind: &'static str, data: Value) -> u64 {
        let mut entries = self.entries.lock();
        let seq = entries.next;
        entries.next += 1;
        entries.list.push_back(Entry {
            seq,
            at: now_ms(),
            kind,
            data,
        });
        if entries.list.len() > KEPT {
            entries.list.pop_front();
        }
        seq
    }

    /// The next entry's number: where a reader starting now begins.
    pub fn next(&self) -> u64 {
        self.entries.lock().next
    }

    /// The entries numbered `from` and later, and whether reading can't start there. A `from`
    /// past the end (a number from before the bot restarted) reads from the end.
    pub fn since(&self, from: u64) -> Since {
        let entries = self.entries.lock();
        let next = entries.next;
        let first = next - entries.list.len() as u64;
        let gap_until = if from > next {
            Some(next)
        } else {
            (from < first).then_some(first)
        };
        let from = from.min(next);
        let skip = usize::try_from(from.saturating_sub(first)).unwrap_or(usize::MAX);
        Since {
            entries: entries.list.iter().skip(skip).cloned().collect(),
            next,
            gap_until,
        }
    }

    /// A run started (or resumed after an auto-relogin).
    pub fn run_started(&self, run: &Run) -> u64 {
        self.record(
            "run",
            json!({
                "runId": run.id,
                "kind": run.kind.name(),
                "holder": run.holder,
                "state": "started",
                "what": run.what,
                "resumed": run.resumed,
            }),
        )
    }

    /// A run ended, or was suspended by an auto-relogin ([`RunEnd::Relogin`]).
    pub fn run_ended(&self, run: &Run, end: &RunEnd) -> u64 {
        let base = json!({
            "runId": run.id,
            "kind": run.kind.name(),
            "holder": run.holder,
            "what": run.what,
        });
        let (state, outcome) = match end.outcome() {
            Some(outcome) => ("ended", Some(outcome)),
            None => ("suspended", None),
        };
        let error = match end {
            RunEnd::Failed(e) => Some(e.as_str()),
            _ => None,
        };
        let mut data = base;
        data["state"] = json!(state);
        if let Some(outcome) = outcome {
            data["outcome"] = json!(outcome);
            data["error"] = json!(error);
        }
        self.record("run", data)
    }

    /// Records what a watcher would follow from the event bus; ignores the rest (packets,
    /// combat, shops...).
    pub fn on_event(&self, event: &BotEvent) {
        match event {
            BotEvent::PlayerDeath => {
                self.record("death", json!({}));
            }
            BotEvent::QuestTurnedIn { quest_id } => {
                self.record("quest", json!({ "questId": quest_id }));
            }
            BotEvent::MapChanged { map } => {
                self.record("map", json!({ "map": map }));
            }
            BotEvent::ItemAdded { item, quantity_now } => {
                self.record("item", item_data(item, *quantity_now, false));
            }
            BotEvent::ItemAddedToBank { item, quantity_now } => {
                self.record("item", item_data(item, *quantity_now, true));
            }
            BotEvent::LevelUp {
                level,
                exp_to_level,
            } => {
                self.record(
                    "level",
                    json!({ "level": level, "expToLevel": exp_to_level }),
                );
            }
            BotEvent::Login { username } => {
                self.record("session", json!({ "what": "login", "username": username }));
            }
            BotEvent::Logout => {
                self.record("session", json!({ "what": "logout" }));
            }
            BotEvent::ConnectionLost => {
                self.record("session", json!({ "what": "connectionLost" }));
            }
            BotEvent::ReloginTriggered { was_kicked } => {
                self.record(
                    "session",
                    json!({ "what": "relogin", "wasKicked": was_kicked }),
                );
            }
            _ => {}
        }
    }
}

/// An `item` entry: which item and how many there are now. Only arrivals are reported (the game
/// sends no event when a turn-in, merge or sale takes some), so a reader waiting on a count reads
/// the count again when it's done.
fn item_data(item: &crate::models::ItemBase, quantity_now: i64, bank: bool) -> Value {
    json!({
        "id": item.id,
        "name": item.name,
        "quantityNow": quantity_now,
        "temp": item.temp,
        "bank": bank,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_entries_and_reads_from_a_number() {
        let journal = Journal::default();
        assert_eq!(journal.next(), 0);
        journal.record("death", json!({}));
        journal.record("map", json!({ "map": "battleon" }));
        let read = journal.since(1);
        assert_eq!(read.next, 2);
        assert_eq!(read.gap_until, None);
        assert_eq!(read.entries.len(), 1);
        assert_eq!(read.entries[0].kind, "map");
        assert_eq!(read.entries[0].data["map"], "battleon");
        assert!(journal.since(2).entries.is_empty());
    }

    #[test]
    fn a_reader_too_far_behind_gets_a_gap() {
        let journal = Journal::default();
        for _ in 0..KEPT + 10 {
            journal.record("death", json!({}));
        }
        let read = journal.since(3);
        assert_eq!(read.gap_until, Some(10));
        assert_eq!(read.entries.len(), KEPT);
        assert_eq!(read.entries[0].seq, 10);
    }

    #[test]
    fn a_number_from_the_future_reads_from_the_end_with_a_gap() {
        let journal = Journal::default();
        journal.record("death", json!({}));
        let read = journal.since(500);
        assert!(read.entries.is_empty());
        assert_eq!((read.next, read.gap_until), (1, Some(1)));
    }

    #[test]
    fn records_what_a_watcher_follows_from_the_bus() {
        use crate::models::ItemBase;
        let journal = Journal::default();
        let item = ItemBase {
            id: 7,
            name: "Gold Voucher".into(),
            temp: true,
            ..ItemBase::default()
        };
        for event in [
            BotEvent::PlayerDeath,
            BotEvent::QuestTurnedIn { quest_id: 4567 },
            BotEvent::MapChanged {
                map: "battleon".into(),
            },
            BotEvent::ItemAdded {
                item: item.clone(),
                quantity_now: 3,
            },
            BotEvent::ItemAddedToBank {
                item,
                quantity_now: 1,
            },
            BotEvent::Login {
                username: "Questwalker".into(),
            },
            BotEvent::Logout,
            BotEvent::ConnectionLost,
            BotEvent::ReloginTriggered { was_kicked: true },
            BotEvent::ItemBought,
            BotEvent::PacketSent("%xt%zm%".into()),
        ] {
            journal.on_event(&event);
        }
        let entries = journal.since(0).entries;
        let kinds: Vec<_> = entries.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [
                "death", "quest", "map", "item", "item", "session", "session", "session", "session"
            ]
        );
        assert_eq!(entries[1].data["questId"], 4567);
        assert_eq!(
            (
                &entries[3].data["quantityNow"],
                &entries[3].data["temp"],
                &entries[3].data["bank"]
            ),
            (&json!(3), &json!(true), &json!(false))
        );
        assert_eq!(entries[4].data["bank"], true);
        assert_eq!(entries[5].data["username"], "Questwalker");
        assert_eq!(entries[8].data["wasKicked"], true);
    }

    fn run(what: &str) -> Run {
        Run {
            id: 4,
            kind: RunKind::Script,
            holder: crate::runs::Holder::Agent,
            what: Some(what.into()),
            path: None,
            started: crate::control::ClockTime::default(),
            resumed: false,
        }
    }

    #[test]
    fn a_stop_by_a_relogin_suspends_the_run() {
        let journal = Journal::default();
        journal.run_ended(&run("X.ts"), &RunEnd::Relogin);
        let value = serde_json::to_value(&journal.since(0).entries[0]).unwrap();
        assert_eq!(
            (&value["state"], &value["runId"]),
            (&json!("suspended"), &json!(4))
        );
        assert!(value.get("outcome").is_none());
    }

    #[test]
    fn serializes_without_its_kind() {
        let journal = Journal::default();
        journal.run_ended(&run("X.ts"), &RunEnd::failed("boom\nat line 3"));
        let entry = &journal.since(0).entries[0];
        let value = serde_json::to_value(entry).unwrap();
        assert_eq!(value["outcome"], "failed");
        assert_eq!(value["error"], "boom");
        assert_eq!(value["what"], "X.ts");
        assert_eq!(value["kind"], "script");
        assert_eq!(
            (&value["holder"], &value["runId"]),
            (&json!("agent"), &json!(4))
        );
        assert_eq!(value["seq"], 0);
    }
}
