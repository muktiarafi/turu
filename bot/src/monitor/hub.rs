//! The hub: every bot the monitor shows, one entry each, and the one place their game state
//! is kept (decision 4 of docs/WEB_MONITOR_PROPOSAL.md).
//!
//! * **Tabs:** the "Turu Monitor Hub" thread copies each tab's latest snapshot and new events
//!   from its [`Sampler`](super::Sampler) every second. A closed tab's entry goes.
//! * **Army clients:** the Army poll (`crate::army`) hands over what each client's
//!   `GET /snapshot` answered. Army > Army Control reads them back from here.
//! * **Peers:** tabs in other processes of this window (docs/TAB_PROCESSES_PROPOSAL.md, M5):
//!   the shell's clients, each with a control API of its own. A "Turu Monitor Peers" thread asks
//!   each for its `GET /snapshot` every [`crate::army::POLL_INTERVAL`]; commands go to it over
//!   HTTP. They show as tabs. The shell lists them all; each client lists the others.
//! * **Remote clients:** Turu on other machines reporting here (`POST /api/ingest`,
//!   [`super::push`]): their tabs and Army clients, as [`Report`]s. Commands for them wait in
//!   a queue that the next report's reply carries; the results come with the report after.
//!   Several processes may report under one machine name (one per account on a server, all
//!   sharing a data folder and so a name): each report carries its process's `instance`, and
//!   entries and queues are kept per process, under the one machine heading.
//! * **Offline:** what was saved in `monitor.json` (every minute) for a character that isn't
//!   live now; at most a day old. A live entry for the same character replaces it.
//!
//! Each entry keeps its last [`EVENTS_KEPT`] events and a point a minute for
//! [`HISTORY_KEPT`] minutes. From them the state carries each bot's last hour ([`View::hour`])
//! and, for a running script that gains nothing, since when ([`View::stalled_since`]).

use super::host::{HostCapabilities, HostControl, HostReply};
use super::resources::{
    self, HostHistory, MachineReading, MachineResources, MachineView, MinuteRing, ProcessHistory,
    ProcessReading, Recorder, TuruProcess,
};
use super::snapshot::now_ms;
use super::{EVENTS_KEPT, Event, Snapshot};
use crate::Bot;
use crate::army::{Army, Client};
use crossbeam_channel::{Sender, bounded};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// An Army client or a remote machine that hasn't answered for this long is offline.
pub const OFFLINE_AFTER_MS: u64 = 15_000;
/// Six hours of one point a minute.
pub const HISTORY_KEPT: usize = 360;
const POINT_EVERY_MS: u64 = 60_000;
const SAVED_FOR_MS: u64 = 24 * 60 * 60 * 1000;
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// A peer's `GET /snapshot`.
const PEER_TIMEOUT: Duration = Duration::from_secs(3);
/// Events each entry carries in the state: the page marks the last hour's on its trace.
const RECENT: usize = 12;
/// [`View::hour`]: 30 slots of two minutes.
pub const HOUR_SLOTS: usize = 30;
const SLOT_MS: u64 = 2 * 60_000;
/// Less of a slot seen than this says nothing about it.
const SLOT_SEEN_MS: u64 = 20_000;
/// Nothing is known of the time between two readings further apart than this: the machine slept,
/// or the bot wasn't playing.
const GAP_MS: u64 = 10 * 60_000;
/// A running script without a kill, gold, XP, a drop or a finished quest for this long is stalled.
pub const STALLED_AFTER_MS: u64 = 20 * 60_000;

/// The control API's reads the page may ask for.
pub const READS: [&str; 17] = [
    "/map",
    "/game/options",
    "/skills/bar",
    "/log",
    "/script/options",
    "/scripts/search",
    "/scripts/info",
    "/inventory",
    "/gear",
    "/loadouts",
    "/drops",
    "/quests",
    "/quests/data",
    "/chat",
    "/scheduler",
    "/scheduler/options",
    "/butler",
];

/// The control API routes a command may name: the page's buttons, its Script Options form, its
/// Search Scripts, its game options ([`OPTION_SWITCHES`], [`OPTION_NUMBERS`]), its Vault
/// ([`vault_query`]), its Chat, its Scheduler ([`fleet_query`]), its Butler, and (when explicitly
/// enabled via `Allow Raw Packets`) `/packet/send`.
pub const COMMANDS: [&str; 58] = [
    "/script/load",
    "/scripts/refresh",
    "/script/start",
    "/script/options",
    "/script/stop",
    "/script/pause",
    "/script/resume",
    "/login",
    "/logout",
    "/relogin",
    "/map/join",
    "/map/jump",
    "/map/house",
    "/player/goto",
    "/player/rest",
    "/auto/attack",
    "/auto/hunt",
    "/auto/stop",
    "/combat/attack",
    "/combat/cancel-target",
    "/combat/exit",
    "/skills/use",
    "/game/options",
    "/equip",
    "/bank/load",
    "/bank/to-inventory",
    "/bank/deposit-ac-misc",
    "/inventory/to-bank",
    "/loadout/equip",
    "/loadout/save",
    "/drops/pickup",
    "/drops/pickup-all",
    "/drops/reject-all",
    "/quests/accept",
    "/quests/complete",
    "/quests/abandon",
    "/quest/register",
    "/quest/unregister",
    "/chat/send",
    "/packet/send",
    "/scheduler/add",
    "/scheduler/remove",
    "/scheduler/move",
    "/scheduler/rename",
    "/scheduler/clear",
    "/scheduler/load",
    "/scheduler/save",
    "/scheduler/options",
    "/scheduler/start",
    "/scheduler/stop",
    "/butler/summon",
    "/butler/release",
    "/butler/summon-all",
    "/butler/release-all",
    "/butler/follow",
    "/butler/unfollow",
    "/manual/hold",
    "/manual/release",
];

/// Whether `route` waits for Allow Control, or Accept Commands on a machine that reports: every
/// command, and looking a quest up, a read that may download the quest data.
pub fn needs_control(post: bool, route: &str) -> bool {
    post || route.split('?').next() == Some("/quests/data")
}

/// The bot options the page shows as switches: the only ones `POST /game/options` takes from a
/// monitor, with [`OPTION_NUMBERS`]. The rest (the Relogin Server, the custom name, drops...) are
/// set in Turu itself.
pub const OPTION_SWITCHES: [&str; 13] = [
    "lagKiller",
    "autoRelogin",
    "infiniteRange",
    "headlessMode",
    "streamerMode",
    "skipCutscenes",
    "disableFx",
    "hidePlayers",
    "magnetise",
    "attackWithoutTarget",
    "disableCollisions",
    "restPackets",
    "aggroMonsters",
];

/// The options the page shows as whole numbers, each with its least and most. Set FPS is as
/// Options > Game takes it (0 leaves the game's own rate). That window has no top for Walk Speed;
/// it's pixels a frame, so at 100 a walk across the whole 960 pixel stage takes ten frames, and
/// more would only skip the walk.
pub const OPTION_NUMBERS: [(&str, std::ops::RangeInclusive<i64>); 2] =
    [("walkSpeed", 1..=100), ("setFps", 0..=240)];

/// What this Turu lets a monitor do with its bots, by the name the page asks for. A milestone
/// that adds routes adds its name, so a page shows only what a bot's machine can do.
///
/// `move` is joining a map and the house, `goto` a jump to a cell, going to a player and resting;
/// `auto` is Auto Attack, `fight` the rest of fighting: attack once, Auto Hunt, cancel the target,
/// leave combat and the skill bar. `vault` is the bag, the bank, loadouts, drops and quests.
/// `chat` is reading the game's chat and saying things in it. `scheduler` is a bot's playlist,
/// `butler` is Butler summoning and following.
pub const FEATURES: [&str; 14] = [
    "script",
    "scriptOptions",
    "scriptLoad",
    "move",
    "goto",
    "auto",
    "fight",
    "gameOptions",
    "log",
    "vault",
    "chat",
    "scheduler",
    "butler",
    "manualHold",
];
/// What a Turu that says nothing of its features can do: the routes v0.4.0-beta.10, the last
/// release before [`Capabilities`], passed on. It never grows with [`FEATURES`]. The page has the
/// same list (`BEFORE` in `assets/monitor/model.js`).
const FEATURES_BEFORE: [&str; 5] = ["script", "scriptOptions", "move", "auto", "log"];
/// A reporting machine's feature names past this, or longer than this, are dropped.
const MAX_FEATURES: usize = 64;

/// What a machine allows, for the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Capabilities {
    /// It runs commands: Allow Control here, Accept Commands on a machine reporting here.
    pub commands: bool,
    /// [`FEATURES`] there.
    pub features: Vec<String>,
    /// Allows raw server/client packet injection (`POST /packet/send`); off by default and always
    /// false when `commands` is false.
    pub allow_raw_packets: bool,
    /// Can read saved accounts and launch accounts or groups from this host.
    pub can_launch_accounts: bool,
    /// Can bring a local desktop tab (and its window) to the front.
    pub can_focus_tabs: bool,
    /// Can close a local desktop tab.
    pub can_close_tabs: bool,
    /// Can read and control this host's Army Queue.
    pub has_army_queue: bool,
}

impl Default for Capabilities {
    /// What a Turu that reports could do before it said so ([`FEATURES_BEFORE`]).
    fn default() -> Self {
        Self {
            commands: true,
            features: FEATURES_BEFORE.iter().map(|f| (*f).to_owned()).collect(),
            allow_raw_packets: false,
            can_launch_accounts: false,
            can_focus_tabs: false,
            can_close_tabs: false,
            has_army_queue: false,
        }
    }
}

impl Capabilities {
    pub fn new(commands: bool) -> Self {
        Self::with_host(commands, HostCapabilities::default())
    }

    pub fn with_host(commands: bool, host: HostCapabilities) -> Self {
        Self {
            commands,
            features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
            allow_raw_packets: false,
            can_launch_accounts: host.can_launch_accounts,
            can_focus_tabs: host.can_focus_tabs,
            can_close_tabs: host.can_close_tabs,
            has_army_queue: host.has_army_queue,
        }
    }

    /// Sets `allow_raw_packets` (always false when `commands` is false).
    pub fn with_raw_packets(mut self, allow: bool) -> Self {
        self.allow_raw_packets = self.commands && allow;
        self
    }

    /// As another machine sent it.
    fn trimmed(mut self) -> Self {
        self.allow_raw_packets = self.commands && self.allow_raw_packets;
        self.features.retain(|f| f.len() <= MAX_FEATURES);
        self.features.truncate(MAX_FEATURES);
        self
    }
}

/// A command or a read the monitor may pass on: a POST in [`COMMANDS`] or a GET in [`READS`],
/// spelled exactly so (no `..`, no escapes). A script it names is one of Search Scripts' paths
/// ([`script_path`]), once: in the query, or for `/script/start` in the body's JSON form. The
/// options it sets are the page's ([`page_options`]). A read downloads nothing: reads pass where
/// commands don't (`/quests/data` may, so it waits with them: [`needs_control`]). The
/// Vault's routes take only the parameters the page sends, each once ([`vault_query`]), and so do
/// the Chat's.
pub fn allowed_route(post: bool, route: &str, body: &[u8]) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    if !(if post { &COMMANDS[..] } else { &READS[..] }).contains(&path) {
        return false;
    }
    // The query as the control API reads it: names decoded (`%70ath` is `path`).
    let Ok(url) = reqwest::Url::parse(&format!("http://turu{route}")) else {
        return false;
    };
    let given = |name: &str| url.query_pairs().filter(|(n, _)| n == name).count();
    // The hub's own words to the control API ([`confined`]).
    if given("confined") > 0 || given("known") > 0 {
        return false;
    }
    let names_a_script = || {
        given("path") == 1
            && url
                .query_pairs()
                .any(|(name, path)| name == "path" && script_path(&path))
    };
    match path {
        "/script/load" => names_a_script(),
        "/scripts/info" => names_a_script() && given("download") == 0,
        // A map's items are read from its SWF, which may be downloaded for it.
        "/map" => !url
            .query_pairs()
            .any(|(name, _)| name.trim().eq_ignore_ascii_case("items")),
        "/game/options" if post => page_options(body),
        // What's said is in the body alone: a query would end up in logs of routes.
        "/chat/send" => {
            url.query().is_none()
                && url.fragment().is_none()
                && crate::control_api::says_something(body)
        }
        "/packet/send" => {
            url.query().is_none()
                && url.fragment().is_none()
                && crate::control_api::valid_packet_send(body)
        }
        "/chat" => url.query_pairs().all(|(name, value)| {
            (name == "since" || name == "limit")
                && given(&name) == 1
                && !value.is_empty()
                && value.bytes().all(|b| b.is_ascii_digit())
        }),
        "/script/start" => {
            given("path") == 0
                && crate::control_api::start_path(body)
                    .is_ok_and(|path| path.is_none_or(|path| script_path(&path)))
        }
        _ => fleet_query(post, path, &url)
            .or_else(|| vault_query(post, path, &url))
            .unwrap_or(true),
    }
}

/// Whether a Scheduler or Butler route's query is one the page sends; `None` for another route.
fn fleet_query(post: bool, path: &str, url: &reqwest::Url) -> Option<bool> {
    let (needs, may): (&[&str], &[&str]) = match (post, path) {
        (false, "/scheduler" | "/butler") => (&[], &[]),
        (false, "/scheduler/options") => (&["id"], &[]),
        (true, "/scheduler/add") => (&["path"], &["download"]),
        (true, "/scheduler/remove") => (&["id"], &[]),
        (true, "/scheduler/move") => (&["id", "by"], &[]),
        (true, "/scheduler/rename") => (&["id", "name"], &[]),
        (true, "/scheduler/clear" | "/scheduler/start" | "/scheduler/stop") => (&[], &[]),
        (true, "/scheduler/load") => (&[], &["path"]),
        (true, "/scheduler/save") => (&["path"], &[]),
        (true, "/scheduler/options") => (&["id"], &["reset"]),
        (true, "/butler/summon" | "/butler/release") => (&["user"], &[]),
        (true, "/butler/summon-all" | "/butler/release-all" | "/butler/unfollow") => (&[], &[]),
        (true, "/butler/follow") => (&["master"], &[]),
        _ => return None,
    };
    let pairs: Vec<_> = url.query_pairs().collect();
    let count = |name: &str| pairs.iter().filter(|(n, _)| n == name).count();
    Some(
        needs.iter().all(|name| count(name) == 1)
            && may.iter().all(|name| count(name) <= 1)
            && pairs.iter().all(|(name, value)| {
                let name = name.as_ref();
                (needs.contains(&name) || may.contains(&name))
                    && match name {
                        "path" if path == "/scheduler/add" => script_path(value),
                        "path" => safe_playlist_name(value),
                        "download" | "reset" => value == "1",
                        "by" => value == "-1" || value == "1",
                        "id" => crate::scheduler::is_safe_id(value),
                        "name" => !value.trim().is_empty() && value.len() <= 200,
                        "user" | "master" => !value.trim().is_empty() && value.len() <= 64,
                        _ => !value.trim().is_empty() && value.len() <= 128,
                    }
            }),
    )
}

/// A playlist file name safe to read or write inside `<data>/playlists/`: one normal path
/// component, not hidden, no separators, colons, or traversal.
fn safe_playlist_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 120
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains("..")
        || name.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return false;
    }
    let mut comps = std::path::Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

/// Whether a Vault route's query is one the page sends; `None` for another route. The game's
/// server disconnects a client that asks for a quest that doesn't exist, so `/quests` takes no IDs
/// here, and the routes that take one look it up first.
fn vault_query(post: bool, path: &str, url: &reqwest::Url) -> Option<bool> {
    // What it must have, then what it may.
    let (needs, may): (&[&str], &[&str]) = match (post, path) {
        (false, "/inventory") => (&["container"], &["full"]),
        (false, "/gear" | "/loadouts" | "/drops" | "/quests") => (&[], &[]),
        (false, "/quests/data") => (&["id"], &[]),
        (true, "/equip" | "/inventory/to-bank" | "/bank/to-inventory") => (&["item"], &["stop"]),
        (true, "/bank/load" | "/bank/deposit-ac-misc") => (&[], &["stop"]),
        (true, "/loadout/equip") => (&["name"], &["stop"]),
        (true, "/loadout/save") => (&["name"], &["to", "replace"]),
        (true, "/drops/pickup") => (&["id"], &[]),
        (true, "/drops/pickup-all") => (&[], &[]),
        // Only what the person saw on the ground.
        (true, "/drops/reject-all") => (&["ids"], &[]),
        (true, "/quests/complete" | "/quest/register") => (&["id"], &["reward"]),
        (true, "/quests/accept" | "/quests/abandon" | "/quest/unregister") => (&["id"], &[]),
        _ => return None,
    };
    let pairs: Vec<_> = url.query_pairs().collect();
    let count = |name: &str| pairs.iter().filter(|(n, _)| n == name).count();
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    Some(
        needs.iter().all(|name| count(name) == 1)
            && may.iter().all(|name| count(name) <= 1)
            && pairs.iter().all(|(name, value)| {
                let name = name.as_ref();
                (needs.contains(&name) || may.contains(&name))
                    && match name {
                        "id" | "reward" => number(value),
                        "ids" => value.split(',').all(number),
                        "stop" | "full" | "replace" => value == "1",
                        "container" => value == "inventory" || value == "bank" || value == "temp",
                        "to" => value == "account" || value == "army",
                        _ => !value.trim().is_empty(),
                    }
            }),
    )
}

/// `body` sets one or more of the options the page shows, each to a value it takes, and nothing
/// else: no other option, no number in quotes or with a fraction.
fn page_options(body: &[u8]) -> bool {
    let Ok(Value::Object(options)) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    !options.is_empty()
        && options.iter().all(|(name, value)| {
            if OPTION_SWITCHES.contains(&name.as_str()) {
                return value.is_boolean();
            }
            OPTION_NUMBERS
                .iter()
                .find(|(number, _)| number == name)
                .is_some_and(|(_, range)| value.as_i64().is_some_and(|n| range.contains(&n)))
        })
}

/// `path` is written as Search Scripts writes one: a script in the scripts folder, in no hidden
/// folder of it (the agent's own scripts are in one).
pub(crate) fn script_path(path: &str) -> bool {
    crate::repo::safe_relative(path).is_some() && !path.split('/').any(|part| part.starts_with('.'))
}

/// Validates that `rel` is a safe script path AND that no existing component or target inside
/// `scripts_dir` is a symlink escaping `scripts_dir` (including dangling links) or pointing into
/// `scripts/.agent/`. Also checks `with_extension("ts")` whenever it differs from `rel` (e.g.
/// `foo.js` -> `foo.ts`), matching `script::resolve`.
pub(crate) fn confined_script_path(
    scripts_dir: &std::path::Path,
    rel: &str,
) -> Result<(), &'static str> {
    if !script_path(rel) {
        return Err("invalid script path");
    }
    let Ok(canonical_root) = scripts_dir.canonicalize() else {
        // scripts_dir does not exist yet on disk; lexical check above holds.
        return Ok(());
    };
    let agent_dir = canonical_root.join(crate::script::AGENT_GOALS);
    let check_candidate = |candidate: &str| -> Result<(), &'static str> {
        let mut cur = scripts_dir.to_path_buf();
        for part in candidate.split('/') {
            cur.push(part);
            if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    let real = cur.canonicalize().map_err(|_| "dangling symlink")?;
                    if !real.starts_with(&canonical_root) || real.starts_with(&agent_dir) {
                        return Err("symlink escapes scripts folder");
                    }
                } else {
                    let real = cur.canonicalize().map_err(|_| "unreadable path")?;
                    if !real.starts_with(&canonical_root) || real.starts_with(&agent_dir) {
                        return Err("path escapes scripts folder");
                    }
                }
            }
        }
        Ok(())
    };
    check_candidate(rel)?;
    // `script::resolve` tries `path.with_extension("ts")` (e.g. `foo.js` -> `foo.ts`), so check
    // that candidate too whenever it differs from `rel`.
    let with_ts = std::path::Path::new(rel).with_extension("ts");
    if let Some(with_ts) = with_ts.to_str()
        && with_ts != rel
    {
        check_candidate(with_ts)?;
    }
    Ok(())
}

/// `route` as the control API gets it: a script the page picked has to be in the scripts folder,
/// which only the bot's own machine can tell (a link there may lead elsewhere, and a name that
/// isn't there would be looked for in the working folder). A search leaves such links out. A quest
/// to register has to be in the game's quest data.
fn confined(route: &str) -> String {
    let (path, query) = route.split_once('?').unwrap_or((route, ""));
    match path {
        "/script/load" | "/script/start" | "/scripts/search" | "/scripts/info"
        | "/scheduler/add" | "/scheduler/load" | "/scheduler/save"
            if query.is_empty() =>
        {
            format!("{path}?confined=1")
        }
        "/script/load" | "/script/start" | "/scripts/search" | "/scripts/info"
        | "/scheduler/add" | "/scheduler/load" | "/scheduler/save" => {
            format!("{path}?confined=1&{query}")
        }
        "/quest/register" => format!("{path}?known=1&{query}"),
        _ => route.to_owned(),
    }
}

/// A tab the page shows.
pub struct Source {
    /// Stays the same while the tab exists (`tab:3`).
    pub id: String,
    /// What the page calls it ("Tab 2").
    pub label: String,
    pub bot: Arc<Bot>,
}

/// This window's tabs now; the app answers.
pub type Sources = Arc<dyn Fn() -> Vec<Source> + Send + Sync>;

/// A tab in another process of this window, reached through its control API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSource {
    /// Its id on the page (`tab:<n>`, the shell's number).
    pub id: String,
    pub label: String,
    pub api: SocketAddr,
    pub token: String,
    /// Its client's agent token (`crate::agent`): a shell forwards the agent's requests with it,
    /// so the client applies the agent's rules. `None` where nobody forwards the agent's.
    pub agent_token: Option<String>,
}

/// This window's tabs in other processes now; the app answers.
pub type Peers = Arc<dyn Fn() -> Vec<PeerSource> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Tab,
    Army,
    /// On another machine that reports here.
    Remote,
    Offline,
}

/// A minute of a bot's progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub at: u64,
    pub gold: i64,
    pub xp: i64,
    pub kills: u64,
    pub drops: u64,
}

/// Where commands for an entry go.
pub enum Control {
    Tab(Arc<Bot>),
    Army(Arc<Army>, Arc<Client>),
    /// A tab in another process of this window: its control API.
    Peer {
        api: SocketAddr,
        token: String,
    },
    /// The reporting process's queue, and the bot's id there.
    Remote {
        machine: String,
        instance: String,
        bot: String,
    },
}

enum Target {
    Tab(Weak<Bot>),
    Army(Weak<Army>, Weak<Client>),
    Peer {
        api: SocketAddr,
        token: String,
    },
    Remote {
        machine: String,
        instance: String,
        bot: String,
    },
    None,
}

/// A script runs and isn't paused, so it should gain something.
fn script_gains(snapshot: &Snapshot) -> bool {
    snapshot.script.running && snapshot.script.status != "[Paused]"
}

/// What a running script has gained, to notice when it stops gaining.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gains {
    /// When a counter last moved, in ms since 1970 here: what "no gains since" counts from.
    since: u64,
    /// When they were last read.
    at: u64,
    run_seconds: Option<u64>,
    counters: [i64; 5],
}

impl Gains {
    /// After `snapshot`, read at `now`: `None` while no script runs or it's paused.
    fn after(earlier: Option<Self>, snapshot: &Snapshot, now: u64) -> Option<Self> {
        if !script_gains(snapshot) {
            return None;
        }
        if !snapshot.playing() {
            // Relogging, loading or dead: nothing to compare with until it plays again.
            return earlier;
        }
        let stats = &snapshot.stats;
        let counters = [
            stats.kills as i64,
            stats.drops as i64,
            stats.quests_completed as i64,
            snapshot.gold,
            snapshot.xp,
        ];
        let mut gains = Self {
            since: now,
            at: now,
            run_seconds: stats.run_seconds,
            counters,
        };
        if let Some(earlier) = earlier {
            gains.carry_on(&earlier);
        }
        Some(gains)
    }

    /// Counts from where `earlier` did if this is the same run and no counter moved since. Any
    /// change counts as a gain: gold spent is the script doing something, and a lower XP is a
    /// level.
    fn carry_on(&mut self, earlier: &Self) {
        if earlier.counters == self.counters
            && earlier.run_seconds <= self.run_seconds
            && within(earlier.at, self.at, GAP_MS)
        {
            self.since = earlier.since;
        }
    }
}

/// `then` is at most `ms` before `now`; not if it's after it, which only a clock set back does.
fn within(then: u64, now: u64, ms: u64) -> bool {
    now.checked_sub(then).is_some_and(|passed| passed <= ms)
}

/// Kills in each of the last [`HOUR_SLOTS`] two-minute slots, the current one last, from a point a
/// minute. The points don't fall on the slots' edges, so each pair's kills are spread over its
/// time, and a slot seen in part is scaled up. `None`: nothing known of it.
fn last_hour(history: &VecDeque<Point>, now: u64) -> Vec<Option<u32>> {
    let first = (now / SLOT_MS + 1).saturating_sub(HOUR_SLOTS as u64);
    let mut slots = [(0.0f64, 0u64); HOUR_SLOTS];
    for (a, b) in history.iter().zip(history.iter().skip(1)) {
        let took = b.at.saturating_sub(a.at);
        if took == 0 || took > GAP_MS || b.at / SLOT_MS < first {
            continue;
        }
        // A lower count: another run started, and counted from 0.
        let kills = b.kills.checked_sub(a.kills).unwrap_or(b.kills) as f64;
        for slot in (a.at / SLOT_MS).max(first)..=b.at / SLOT_MS {
            let Some((sum, seen)) = slots.get_mut((slot - first) as usize) else {
                break;
            };
            let within = b.at.min((slot + 1) * SLOT_MS) - a.at.max(slot * SLOT_MS);
            *sum += kills * within as f64 / took as f64;
            *seen += within;
        }
    }
    slots
        .iter()
        .map(|&(sum, seen)| {
            (seen >= SLOT_SEEN_MS).then(|| (sum * SLOT_MS as f64 / seen as f64).round() as u32)
        })
        .collect()
}

struct Entry {
    label: String,
    /// The machine of a remote entry (or of the offline entry it became).
    machine: Option<String>,
    kind: Kind,
    target: Target,
    snapshot: Option<Snapshot>,
    /// ms since 1970.
    last_seen: u64,
    events: VecDeque<Event>,
    /// The bot's next event number: what to ask for next.
    next_event: u64,
    history: VecDeque<Point>,
    /// The running script's counters, and when they last moved.
    gains: Option<Gains>,
    /// When its snapshot was last taken in. [`Self::last_seen`] goes on while a tab's stays the
    /// same.
    read_at: u64,
    /// Whose history and gains these are: the last character seen here, also once it logged out.
    whose: Option<String>,
    /// What its machine allows; `None` for this machine's, and from a Turu that doesn't say.
    capabilities: Option<Capabilities>,
    /// An Army client's own process (tabs share this one's), and its memory a minute at a time.
    process: Option<ProcessReading>,
    process_history: MinuteRing,
}

impl Entry {
    fn new(label: String, kind: Kind, target: Target) -> Self {
        Self {
            label,
            machine: None,
            kind,
            target,
            snapshot: None,
            last_seen: 0,
            events: VecDeque::new(),
            next_event: 0,
            history: VecDeque::new(),
            gains: None,
            read_at: 0,
            whose: None,
            capabilities: None,
            process: None,
            process_history: MinuteRing::default(),
        }
    }

    /// An Army client's process reading, from its `/snapshot` or a report.
    fn set_process(&mut self, process: Option<ProcessReading>) {
        if let Some(process) = &process {
            self.process_history.push((now_ms(), process.memory(), 0));
        }
        self.process = process;
    }

    fn online(&self, now: u64) -> bool {
        match (&self.kind, &self.target) {
            (Kind::Tab, Target::Peer { .. }) => {
                now.saturating_sub(self.last_seen) < OFFLINE_AFTER_MS
            }
            (Kind::Tab, _) => true,
            (Kind::Army, Target::Army(_, client)) => {
                client.upgrade().is_some_and(|c| c.is_running())
                    && now.saturating_sub(self.last_seen) < OFFLINE_AFTER_MS
            }
            (Kind::Remote, _) => now.saturating_sub(self.last_seen) < OFFLINE_AFTER_MS,
            _ => false,
        }
    }

    fn record(&mut self, snapshot: Option<Snapshot>, events: Vec<Event>, next_event: u64) {
        self.record_at(now_ms(), snapshot, events, next_event);
    }

    fn record_at(
        &mut self,
        now: u64,
        snapshot: Option<Snapshot>,
        events: Vec<Event>,
        next_event: u64,
    ) {
        self.last_seen = now;
        if next_event < self.next_event {
            // The bot started counting again (a new client process).
            self.events.clear();
        }
        self.next_event = next_event;
        self.events.extend(events);
        while self.events.len() > EVENTS_KEPT {
            self.events.pop_front();
        }
        let Some(snapshot) = snapshot else { return };
        if let Some(name) = character_of(&snapshot) {
            if (self.whose.as_deref()).is_some_and(|w| !w.eq_ignore_ascii_case(name)) {
                // Another account logged in here: its gold and XP don't follow on from these.
                self.history.clear();
                self.gains = None;
            }
            self.whose = Some(name.to_owned());
        }
        // The clock was set back: without this nothing would be noted until it caught up.
        while self.history.back().is_some_and(|p| p.at > now) {
            self.history.pop_back();
        }
        if !within(self.read_at, now, GAP_MS) {
            // The machine slept: nothing is known of that time.
            self.gains = None;
        }
        self.read_at = now;
        self.gains = Gains::after(self.gains.take(), &snapshot, now);
        let due = self
            .history
            .back()
            .is_none_or(|p| now.saturating_sub(p.at) >= POINT_EVERY_MS);
        if snapshot.playing() && due {
            self.history.push_back(Point {
                at: now,
                gold: snapshot.gold,
                xp: snapshot.xp,
                kills: snapshot.stats.kills,
                drops: snapshot.stats.drops,
            });
            if self.history.len() > HISTORY_KEPT {
                self.history.pop_front();
            }
        }
        self.snapshot = Some(snapshot);
    }

    fn view(&self, id: &str, now: u64) -> View {
        View {
            id: id.to_owned(),
            label: self.label.clone(),
            machine: self.machine.clone(),
            kind: self.kind,
            online: self.online(now),
            last_seen: self.last_seen,
            snapshot: self.snapshot.clone(),
            recent: self.events.iter().rev().take(RECENT).cloned().collect(),
            hour: last_hour(&self.history, now),
            stalled_since: self
                .gains
                .as_ref()
                // Read lately: after the machine slept, the next reading decides.
                .filter(|_| self.online(now) && within(self.read_at, now, GAP_MS))
                .map(|g| g.since)
                .filter(|since| now.saturating_sub(*since) >= STALLED_AFTER_MS),
            capabilities: self.capabilities.clone(),
            process: self.process.clone().filter(|_| self.online(now)),
        }
    }

    /// A remote entry from the process `instance` on `machine`.
    fn reported_by(&self, machine: &str, instance: &str) -> bool {
        matches!(&self.target, Target::Remote { machine: m, instance: i, .. }
            if m.eq_ignore_ascii_case(machine) && i == instance)
    }

    /// The character, when the bot has logged in once.
    fn character(&self) -> Option<&str> {
        self.snapshot.as_ref().and_then(character_of)
    }
}

fn character_of(snapshot: &Snapshot) -> Option<&str> {
    Some(snapshot)
        .filter(|s| s.state != super::snapshot::BotState::NotLoaded)
        .map(|s| s.name.as_str())
        .filter(|n| !n.trim().is_empty() && *n != "Turu Bot")
}

/// `id` is live: its character's offline entry goes, and what that kept of the last hours carries
/// on in the live one.
fn replace_offline(entries: &mut BTreeMap<String, Entry>, id: &str) {
    let Some(offline) = entries
        .get(id)
        .and_then(Entry::character)
        .map(offline_id)
        .and_then(|offline| entries.remove(&offline))
    else {
        return;
    };
    let Some(entry) = entries.get_mut(id) else {
        return;
    };
    let first = entry.history.front().map_or(u64::MAX, |p| p.at);
    let mut history = offline.history;
    history.retain(|p| p.at < first);
    history.append(&mut entry.history);
    history.drain(..history.len().saturating_sub(HISTORY_KEPT));
    entry.history = history;
    match (&mut entry.gains, offline.gains) {
        (Some(gains), Some(earlier)) => gains.carry_on(&earlier),
        // Its script runs and it's relogging or loading: what it had gained waits with it.
        (None, earlier) if entry.snapshot.as_ref().is_some_and(|s| !s.playing()) => {
            let runs_on = entry.snapshot.as_ref().is_some_and(script_gains)
                && within(offline.last_seen, entry.last_seen, GAP_MS);
            entry.gains = earlier.filter(|_| runs_on);
        }
        _ => {}
    }
}

/// An entry as the page gets it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub id: String,
    pub label: String,
    /// `None` for this machine's bots.
    pub machine: Option<String>,
    pub kind: Kind,
    pub online: bool,
    pub last_seen: u64,
    pub snapshot: Option<Snapshot>,
    /// The newest events first.
    pub recent: Vec<Event>,
    /// Kills per two minutes over the last hour, oldest first ([`HOUR_SLOTS`] of them, on the
    /// clock's even minutes); null where nothing is known. It moves once a minute.
    pub hour: Vec<Option<u32>>,
    /// ms since 1970: its script runs and has gained nothing since then, for
    /// [`STALLED_AFTER_MS`] or longer.
    pub stalled_since: Option<u64>,
    /// What its machine allows, for a bot reported from another one; null when it doesn't say
    /// (a Turu before this) and for this machine's (the state's `capabilities`).
    pub capabilities: Option<Capabilities>,
    /// An Army client's own process, while it's live (tabs share the window's: the machine's
    /// line has it).
    pub process: Option<ProcessReading>,
}

/// An entry with all its events and history.
#[derive(Debug, Clone, Serialize)]
pub struct Detail {
    #[serde(flatten)]
    pub view: View,
    pub events: Vec<Event>,
    pub history: Vec<Point>,
}

/// What `monitor.json` keeps of an entry.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    label: String,
    #[serde(default)]
    machine: Option<String>,
    snapshot: Snapshot,
    last_seen: u64,
    events: Vec<Event>,
    history: Vec<Point>,
    /// A bot elsewhere runs on while this Turu restarts: "no gains" goes on counting.
    #[serde(default)]
    gains: Option<Gains>,
}

/// What a machine reporting here sends (`POST /api/ingest`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Report {
    /// Its name on the page ("vps-1").
    pub machine: String,
    /// The reporting process, random for each run (`push::instance`): processes on one machine
    /// share its name. Empty from a Turu before 2026-11 (one process per name, as then).
    pub instance: String,
    pub version: String,
    /// The computer it runs on ([`resources::host_id`]): processes and containers on one
    /// computer share it. Empty from a Turu before 2026-11.
    pub host: String,
    /// Its machine's CPU and memory and its own, with its last hour. `None` from a Turu before
    /// 2026-11.
    pub resources: Option<MachineResources>,
    /// What it lets this monitor do. `None` from a Turu before 2026-12.
    pub capabilities: Option<Capabilities>,
    /// Its live tabs and Army clients.
    pub bots: Vec<Pushed>,
    /// What the commands of earlier replies did.
    pub results: Vec<CommandResult>,
}

/// One bot in a [`Report`]: its snapshot, and its events from the last number acknowledged.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pushed {
    /// Its id where it runs (`tab:0`, `army:alt`).
    pub id: String,
    pub label: String,
    pub snapshot: Option<Snapshot>,
    pub events: Vec<Event>,
    pub next: u64,
    /// An Army client's own process; `None` for a tab, and from a Turu before 2026-11.
    #[serde(default)]
    pub process: Option<ProcessReading>,
}

/// A command waiting for a remote machine's next report.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommand {
    pub seq: u64,
    /// The bot's id on that machine.
    pub bot: String,
    pub post: bool,
    /// A control API route ([`allowed_route`]).
    pub route: String,
    /// The request's body (`/script/options`' values), if any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandResult {
    pub seq: u64,
    pub status: u16,
    pub body: Value,
}

/// The reply to a [`Report`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReportReply {
    pub commands: Vec<RemoteCommand>,
    /// Whether someone is currently watching the hub's monitor UI (`monitor::watched()`).
    pub watched: bool,
}

#[derive(Default)]
struct Queue {
    next_seq: u64,
    /// By reporting process ([`remote_source`]).
    pending: HashMap<String, Vec<RemoteCommand>>,
    /// Who waits for each command's result.
    waiting: HashMap<u64, Sender<(u16, Value)>>,
}

pub struct Hub {
    entries: Mutex<BTreeMap<String, Entry>>,
    queue: Mutex<Queue>,
    tabs: Mutex<Option<Sources>>,
    peers: Mutex<Option<Peers>>,
    host: Mutex<Option<Arc<dyn HostControl>>>,
    file: Option<PathBuf>,
    /// Whether this process saves `file` (one of several on a data folder may: M3).
    saving: std::sync::atomic::AtomicBool,
    started: Instant,
    /// This process's and this machine's CPU and memory.
    resources: Mutex<Recorder>,
    /// What each process reporting here sent of its resources, by [`remote_source`]: sorted, so
    /// a machine's processes keep their order on the page.
    reporters: Mutex<BTreeMap<String, Reported>>,
}

/// A reporting process's resources.
struct Reported {
    /// Its machine's name on the page.
    machine: String,
    /// [`resources::host_id`] there; empty from a Turu before 2026-11.
    host: String,
    /// ms since 1970 here, of its last report.
    last_seen: u64,
    latest: Option<(MachineReading, ProcessReading, u64)>,
    history: MinuteRing,
}

/// A Turu process for [`Hub::machines`] and [`Hub::machine_history`].
struct Part {
    host: String,
    turu: TuruProcess,
    /// Its machine's reading, and when it was taken.
    machine: Option<(MachineReading, u64)>,
    history: Vec<resources::Point>,
}

impl Hub {
    /// With `file`, loads the entries saved there as offline ones and saves to it.
    pub fn new(file: Option<PathBuf>) -> Arc<Self> {
        let mut entries = BTreeMap::new();
        let saved: Vec<Saved> = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let now = now_ms();
        for saved in saved {
            if now.saturating_sub(saved.last_seen) > SAVED_FOR_MS {
                continue;
            }
            let id = offline_id(&saved.snapshot.name);
            let mut entry = Entry::new(saved.label, Kind::Offline, Target::None);
            entry.machine = saved.machine;
            entry.snapshot = Some(saved.snapshot);
            entry.last_seen = saved.last_seen;
            entry.events = saved.events.into();
            entry.history = saved.history.into();
            entry.gains = saved.gains;
            entries.insert(id, entry);
        }
        Arc::new(Self {
            entries: Mutex::new(entries),
            queue: Mutex::default(),
            tabs: Mutex::new(None),
            peers: Mutex::new(None),
            host: Mutex::new(None),
            file,
            saving: std::sync::atomic::AtomicBool::new(true),
            started: Instant::now(),
            resources: Mutex::default(),
            reporters: Mutex::default(),
        })
    }

    pub fn set_tabs(&self, sources: Sources) {
        *self.tabs.lock() = Some(sources);
    }

    /// Installs host-level orchestration hooks (account spawner, Army Queue, tab focus/close).
    pub fn set_host(&self, host: Arc<dyn HostControl>) {
        *self.host.lock() = Some(host);
    }

    /// The installed host controller, if any.
    pub fn host(&self) -> Option<Arc<dyn HostControl>> {
        self.host.lock().clone()
    }

    /// Host capabilities advertised in `GET /api/state`.
    pub fn host_capabilities(&self) -> HostCapabilities {
        self.host()
            .map_or_else(HostCapabilities::default, |h| h.capabilities())
    }

    /// Full [`Capabilities`] for this machine's monitor state.
    pub fn capabilities(&self, commands: bool, allow_raw_packets: bool) -> Capabilities {
        Capabilities::with_host(commands, self.host_capabilities())
            .with_raw_packets(allow_raw_packets)
    }

    /// Counts live local bots (tabs and Army clients) currently running a script or playlist.
    /// Reads in-process tabs directly from `Bot` so idle 30 s sampling windows cannot hide a
    /// freshly started run.
    pub fn running_local_scripts(&self) -> usize {
        let now = now_ms();
        self.entries
            .lock()
            .values()
            .filter(|e| {
                if !matches!(e.kind, Kind::Tab | Kind::Army) || !e.online(now) {
                    return false;
                }
                if let Target::Tab(weak) = &e.target
                    && let Some(bot) = weak.upgrade()
                {
                    return bot.scripts.is_running() || bot.scheduler.is_running();
                }
                e.snapshot
                    .as_ref()
                    .is_some_and(|s| s.script.running || s.script.scheduler)
            })
            .count()
    }

    /// Update status for `GET /api/state`: host override if present, else `crate::updates::status_json()`.
    pub fn update_status(&self) -> Value {
        self.host()
            .and_then(|host| host.update_status())
            .unwrap_or_else(crate::updates::status_json)
    }

    /// Triggers an in-place self-update on this host (`POST /api/host/update`).
    pub fn install_update(&self, stop_running: bool) -> HostReply {
        if let Some(reply) = self
            .host()
            .and_then(|host| host.install_update(stop_running))
        {
            return reply;
        }
        if crate::updates::this_is_nightly() {
            return (
                409,
                json!({ "error": crate::updates::NIGHTLY_NO_UPDATES, "code": "not_supported" }),
            );
        }
        let Some(release) = crate::updates::available() else {
            return (
                409,
                json!({ "error": "No update is available.", "code": "no_update" }),
            );
        };
        if !crate::updates::can_self_update() || !release.installable() {
            return (
                409,
                json!({ "error": "This client can't update itself.", "code": "not_supported" }),
            );
        }
        if matches!(
            crate::updates::state().install,
            crate::updates::Install::Busy(_)
        ) {
            return (
                409,
                json!({
                    "error": "An update is already being installed.",
                    "code": "already_updating",
                }),
            );
        }
        let running = self.running_local_scripts();
        if running > 0 && !stop_running {
            return (
                409,
                json!({
                    "error": "A script is running (pass stop=1 to update anyway).",
                    "code": "script_running",
                    "runningScripts": running,
                }),
            );
        }
        match crate::updates::installer() {
            None => (
                409,
                json!({ "error": "This client can't update itself.", "code": "not_supported" }),
            ),
            Some(install) => match install() {
                Ok(message) => (202, json!({ "updating": message })),
                Err(e) => (500, json!({ "error": e, "code": "update_failed" })),
            },
        }
    }

    /// Lowercased character and label names of live local bots (tabs and Army clients), for
    /// marking which saved accounts are already running.
    pub fn local_online_names(&self) -> Vec<String> {
        let now = now_ms();
        let entries = self.entries.lock();
        let mut names = Vec::new();
        for entry in entries.values() {
            if !matches!(entry.kind, Kind::Tab | Kind::Army) || !entry.online(now) {
                continue;
            }
            if let Some(character) = entry.character() {
                names.push(character.to_lowercase());
            }
            if !entry.label.trim().is_empty() {
                names.push(entry.label.trim().to_lowercase());
            }
        }
        names
    }

    /// Focuses a local desktop tab (`tab:<n>`).
    pub fn focus_bot(&self, id: &str) -> HostReply {
        let tab_id = {
            let entries = self.entries.lock();
            let Some(entry) = entries.get(id) else {
                return (404, json!({ "error": "no such bot" }));
            };
            if entry.kind != Kind::Tab || !entry.online(now_ms()) {
                return (
                    409,
                    json!({ "error": "Only a running local tab can be focused on PC." }),
                );
            }
            id.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok())
        };
        let Some(tab_id) = tab_id else {
            return (
                409,
                json!({ "error": "Only a local tab can be focused on PC." }),
            );
        };
        let Some(host) = self.host() else {
            return (
                409,
                json!({ "error": "This host doesn't support focusing tabs." }),
            );
        };
        if !host.capabilities().can_focus_tabs {
            return (
                409,
                json!({ "error": "This host doesn't support focusing tabs." }),
            );
        }
        host.focus_tab(tab_id)
    }

    /// Closes a local desktop tab (`tab:<n>`) or a local Army client (`army:<user>`).
    pub fn close_bot(&self, id: &str) -> HostReply {
        enum CloseTarget {
            Tab(u32),
            Army(Arc<Army>, Arc<Client>),
        }
        let target = {
            let entries = self.entries.lock();
            let Some(entry) = entries.get(id) else {
                return (404, json!({ "error": "no such bot" }));
            };
            match &entry.target {
                Target::Tab(_) | Target::Peer { .. } => {
                    match id.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) {
                        Some(tab_id) => CloseTarget::Tab(tab_id),
                        None => {
                            return (
                                409,
                                json!({ "error": "This tab can't be closed from here." }),
                            );
                        }
                    }
                }
                Target::Army(army, client) => match (army.upgrade(), client.upgrade()) {
                    (Some(army), Some(client)) => CloseTarget::Army(army, client),
                    _ => return (404, json!({ "error": "that Army client is already gone" })),
                },
                _ => {
                    return (
                        409,
                        json!({ "error": "Only a local tab or Army client can be closed from here." }),
                    );
                }
            }
        };
        match target {
            CloseTarget::Tab(tab_id) => {
                let Some(host) = self.host() else {
                    return (
                        409,
                        json!({ "error": "This host doesn't support closing tabs." }),
                    );
                };
                if !host.capabilities().can_close_tabs {
                    return (
                        409,
                        json!({ "error": "This host doesn't support closing tabs." }),
                    );
                }
                host.close_tab(tab_id)
            }
            CloseTarget::Army(army, client) => {
                army.close(&client.username);
                (200, json!({ "closed": id }))
            }
        }
    }

    /// Restarts a local Army client (`army:<user>`). May read the OS keychain; call off the async
    /// runtime thread.
    pub fn restart_bot(&self, id: &str) -> HostReply {
        let target = {
            let entries = self.entries.lock();
            let Some(entry) = entries.get(id) else {
                return (404, json!({ "error": "no such bot" }));
            };
            match &entry.target {
                Target::Army(army, client) => match (army.upgrade(), client.upgrade()) {
                    (Some(army), Some(client)) => (army, client),
                    _ => return (404, json!({ "error": "that Army client is already gone" })),
                },
                _ => {
                    return (
                        409,
                        json!({ "error": "Only a local Army client can be restarted from here." }),
                    );
                }
            }
        };
        match target.0.restart(&target.1.username) {
            Ok(_) => (200, json!({ "restarted": id })),
            Err(e) => (500, json!({ "error": e })),
        }
    }

    /// Lists this window's tabs in other processes, and starts polling them (once).
    pub fn set_peers(self: &Arc<Self>, peers: Peers) {
        let first = self.peers.lock().replace(peers).is_none();
        if !first {
            return;
        }
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("Turu Monitor Peers".into())
            .spawn(move || {
                let http = reqwest::blocking::Client::new();
                while let Some(hub) = weak.upgrade() {
                    hub.poll_peers(&http);
                    drop(hub);
                    std::thread::sleep(crate::army::POLL_INTERVAL);
                }
            });
        if let Err(e) = spawned {
            tracing::error!("Couldn't start polling the other tabs' processes: {e}");
        }
    }

    /// Asks each peer for its snapshot and new events; forgets peers no longer listed.
    fn poll_peers(&self, http: &reqwest::blocking::Client) {
        let Some(peers) = self.peers.lock().clone() else {
            return;
        };
        let peers = peers();
        self.entries.lock().retain(|id, entry| {
            !matches!(entry.target, Target::Peer { .. }) || peers.iter().any(|p| p.id == *id)
        });
        let slow = u8::from(super::watched());
        for peer in peers {
            let since = self
                .entries
                .lock()
                .get(&peer.id)
                .map_or(0, |e| e.next_event);
            let path = format!("/snapshot?since={since}&slow={slow}");
            let reply = crate::army::api_request(
                http,
                peer.api,
                &peer.token,
                false,
                &path,
                Vec::new(),
                PEER_TIMEOUT,
            );
            let mut entries = self.entries.lock();
            let target = || Target::Peer {
                api: peer.api,
                token: peer.token.clone(),
            };
            let entry = entries
                .entry(peer.id.clone())
                .or_insert_with(|| Entry::new(peer.label.clone(), Kind::Tab, target()));
            entry.target = target();
            entry.kind = Kind::Tab;
            entry.label = peer.label;
            // Starting up (its API isn't listening yet), restarting, or busy: it goes offline.
            let reply = match reply {
                Ok(reply) => reply,
                Err(e) => {
                    if entry.online(now_ms()) || entry.last_seen == 0 {
                        tracing::info!("Monitor: {} ({}) doesn't answer: {e}", peer.id, peer.api);
                        // Logged once until it answers again.
                        entry.last_seen = 1;
                    }
                    continue;
                }
            };
            let snapshot = serde_json::from_value(reply["snapshot"].clone()).ok();
            let events = serde_json::from_value(reply["events"].clone()).unwrap_or_default();
            let next = reply["next"].as_u64().unwrap_or(since);
            entry.record(snapshot, events, next);
            entry.set_process(serde_json::from_value(reply["process"].clone()).ok());
            replace_offline(&mut entries, &peer.id);
        }
    }

    /// An entry's latest snapshot, by its id (Army Control reads a peer's).
    pub fn snapshot(&self, id: &str) -> Option<Snapshot> {
        self.entries.lock().get(id).and_then(|e| e.snapshot.clone())
    }

    /// Whether an entry is live now.
    pub fn online(&self, id: &str) -> bool {
        self.entries
            .lock()
            .get(id)
            .is_some_and(|e| e.online(now_ms()))
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// The "Turu Monitor Hub" thread: refreshes the tabs every second, reads this process's and
    /// this machine's CPU and memory every 2 s while the page is open and every minute always,
    /// and saves every minute, until the hub is gone.
    pub fn start(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("Turu Monitor Hub".into())
            .spawn(move || {
                let mut saved = Instant::now();
                while let Some(hub) = weak.upgrade() {
                    hub.refresh_tabs();
                    hub.resources.lock().tick(now_ms(), super::watched());
                    if saved.elapsed() >= SAVE_EVERY {
                        saved = Instant::now();
                        hub.save();
                    }
                    drop(hub);
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        if let Err(e) = spawned {
            tracing::error!("Couldn't start the monitor hub: {e}");
        }
    }

    /// Copies the tabs' snapshots and events; forgets closed tabs.
    pub fn refresh_tabs(&self) {
        let Some(sources) = self.tabs.lock().clone() else {
            return;
        };
        // Read the bots first, then lock the entries.
        let tabs: Vec<_> = sources()
            .into_iter()
            .map(|source| {
                let since = self
                    .entries
                    .lock()
                    .get(&source.id)
                    .map_or(0, |e| e.next_event);
                let (events, next) = source.bot.monitor.events_since(since);
                let snapshot = source.bot.monitor.latest();
                (source, snapshot, events, next)
            })
            .collect();
        let mut entries = self.entries.lock();
        entries.retain(|id, entry| {
            !id.starts_with("tab:")
                || matches!(entry.target, Target::Peer { .. })
                || tabs.iter().any(|t| t.0.id == *id)
        });
        for (source, snapshot, events, next) in tabs {
            let fresh = snapshot.as_ref().map(|s| s.sampled_at);
            let entry = entries.entry(source.id.clone()).or_insert_with(|| {
                Entry::new(
                    source.label.clone(),
                    Kind::Tab,
                    Target::Tab(Arc::downgrade(&source.bot)),
                )
            });
            entry.label = source.label;
            let changed = fresh != entry.snapshot.as_ref().map(|s| s.sampled_at);
            entry.record(changed.then_some(snapshot).flatten(), events, next);
            replace_offline(&mut entries, &source.id);
        }
    }

    /// What an Army client's `GET /snapshot` answered.
    pub(crate) fn record_army(
        &self,
        army: &Arc<Army>,
        client: &Arc<Client>,
        snapshot: Snapshot,
        events: Vec<Event>,
        next_event: u64,
        process: Option<ProcessReading>,
    ) {
        let id = army_id(&client.username);
        let mut entries = self.entries.lock();
        let entry = entries.entry(id.clone()).or_insert_with(|| {
            Entry::new(
                client.label.clone(),
                Kind::Army,
                Target::Army(Arc::downgrade(army), Arc::downgrade(client)),
            )
        });
        entry.target = Target::Army(Arc::downgrade(army), Arc::downgrade(client));
        entry.label = client.label.clone();
        entry.record(Some(snapshot), events, next_event);
        entry.set_process(process);
        replace_offline(&mut entries, &id);
    }

    /// Takes in a remote process's report: its bots replace that process's entries, and the
    /// results go to whoever waits for them.
    pub fn record_report(&self, report: Report) {
        let machine = machine_name(&report.machine);
        let instance = instance_name(&report.instance);
        let capabilities = report.capabilities.map(Capabilities::trimmed);
        {
            let now = now_ms();
            let mut reporters = self.reporters.lock();
            // A process that stopped reporting an hour ago won't again (a new run has a new
            // instance).
            reporters.retain(|_, r| now.saturating_sub(r.last_seen) < 60 * POINT_EVERY_MS);
            let reported = reporters
                .entry(remote_source(&machine, &instance))
                .or_insert_with(|| Reported {
                    machine: machine.clone(),
                    host: String::new(),
                    last_seen: now,
                    latest: None,
                    history: MinuteRing::default(),
                });
            reported.machine = machine.clone();
            reported.host = host_name(&report.host);
            reported.last_seen = now;
            if let Some(res) = report.resources {
                reported.history.seed(&res.history);
                reported
                    .history
                    .push((res.at, res.process.memory(), res.machine.memory_available));
                reported.latest = Some((res.machine, res.process, res.at));
            }
        }
        {
            let mut entries = self.entries.lock();
            let prefix = format!("remote:{}:", remote_source(&machine, &instance));
            let ids: Vec<String> = report
                .bots
                .iter()
                .map(|b| format!("{prefix}{}", b.id))
                .collect();
            entries.retain(|id, e| !e.reported_by(&machine, &instance) || ids.contains(id));
            let mut characters = Vec::new();
            for (pushed, id) in report.bots.into_iter().zip(ids) {
                let target = || Target::Remote {
                    machine: machine.clone(),
                    instance: instance.clone(),
                    bot: pushed.id.clone(),
                };
                let entry = entries
                    .entry(id.clone())
                    .or_insert_with(|| Entry::new(pushed.label.clone(), Kind::Remote, target()));
                entry.target = target();
                entry.machine = Some(machine.clone());
                entry.capabilities.clone_from(&capabilities);
                entry.label = pushed.label;
                entry.record(pushed.snapshot, pushed.events, pushed.next);
                entry.set_process(pushed.process);
                characters.extend(entry.character().map(str::to_lowercase));
                replace_offline(&mut entries, &id);
            }
            // An earlier run of a process on this machine (each run has its own instance) left
            // entries that went offline: drop those this report now shows, and those that never
            // had a character, which would pile up as unnamed rows with every restart.
            let now = now_ms();
            entries.retain(|_, e| {
                let earlier = match &e.target {
                    Target::Remote {
                        machine: m,
                        instance: i,
                        ..
                    } => m.eq_ignore_ascii_case(&machine) && *i != instance,
                    _ => false,
                };
                !earlier
                    || e.online(now)
                    || e.character()
                        .is_some_and(|c| !characters.contains(&c.to_lowercase()))
            });
        }
        let mut queue = self.queue.lock();
        for result in report.results {
            if let Some(waiter) = queue.waiting.remove(&result.seq) {
                let _ = waiter.send((result.status, result.body));
            }
        }
    }

    /// The commands waiting for a reporting process, for the reply to its report.
    pub fn take_commands(&self, machine: &str, instance: &str) -> Vec<RemoteCommand> {
        let key = remote_source(&machine_name(machine), &instance_name(instance));
        self.queue.lock().pending.remove(&key).unwrap_or_default()
    }

    /// Runs a control API route (checked with [`allowed_route`]) for an entry and waits for its
    /// answer: in this process for a tab, over HTTP for an Army client, through the queue for a
    /// remote one. Blocks up to a couple of minutes (a login).
    pub fn run(&self, control: Control, post: bool, route: &str, body: &[u8]) -> (u16, Value) {
        if !allowed_route(post, route, body) {
            return (403, json!({ "error": "the monitor doesn't pass that on" }));
        }
        // A reporting machine's own hub confines it there, after its own check of the route.
        let confined = confined(route);
        match control {
            Control::Tab(bot) => crate::control_api::local(&bot, post, &confined, body),
            Control::Army(army, client) => {
                match army.forward(&client, post, &confined, body.to_vec()) {
                    Ok(value) => (200, value),
                    Err(e) => (502, json!({ "error": e })),
                }
            }
            Control::Peer { api, token } => {
                let http = reqwest::blocking::Client::new();
                let timeout = crate::army::COMMAND_TIMEOUT;
                match crate::army::api_request(
                    &http,
                    api,
                    &token,
                    post,
                    &confined,
                    body.to_vec(),
                    timeout,
                ) {
                    Ok(value) => (200, value),
                    Err(e) => (502, json!({ "error": e })),
                }
            }
            Control::Remote {
                machine,
                instance,
                bot,
            } => {
                let (tx, rx) = bounded(1);
                let seq = {
                    let mut queue = self.queue.lock();
                    let seq = queue.next_seq;
                    queue.next_seq += 1;
                    queue.waiting.insert(seq, tx);
                    let command = RemoteCommand {
                        seq,
                        bot,
                        post,
                        route: route.to_owned(),
                        body: String::from_utf8_lossy(body).into_owned(),
                    };
                    queue
                        .pending
                        .entry(remote_source(&machine, &instance))
                        .or_default()
                        .push(command);
                    seq
                };
                match rx.recv_timeout(crate::army::COMMAND_TIMEOUT) {
                    Ok(answer) => answer,
                    Err(_) => {
                        let mut queue = self.queue.lock();
                        queue.waiting.remove(&seq);
                        queue.pending.retain(|_, list| {
                            list.retain(|c| c.seq != seq);
                            !list.is_empty()
                        });
                        (504, json!({ "error": format!("{machine} didn't answer") }))
                    }
                }
            }
        }
    }

    /// This machine's live bots for a report, with their events from the numbers in `sent`.
    pub fn export(&self, sent: &HashMap<String, u64>) -> Vec<Pushed> {
        let now = now_ms();
        self.entries
            .lock()
            .iter()
            .filter(|(_, e)| matches!(e.kind, Kind::Tab | Kind::Army) && e.online(now))
            .map(|(id, e)| {
                let since = sent.get(id).copied().unwrap_or(0);
                Pushed {
                    id: id.clone(),
                    label: e.label.clone(),
                    snapshot: e.snapshot.clone(),
                    events: e
                        .events
                        .iter()
                        .filter(|ev| ev.seq >= since)
                        .cloned()
                        .collect(),
                    next: e.next_event,
                    process: e.process.clone(),
                }
            })
            .collect()
    }

    /// This process's latest reading and last hour, for a report.
    pub fn resources(&self) -> Option<MachineResources> {
        self.resources.lock().resources()
    }

    /// The event number an Army client's next `/snapshot` asks from.
    pub(crate) fn next_event(&self, username: &str) -> u64 {
        self.entries
            .lock()
            .get(&army_id(username))
            .map_or(0, |e| e.next_event)
    }

    pub fn remove(&self, id: &str) {
        self.entries.lock().remove(id);
    }

    /// Forgets an entry that isn't live (an offline one, or an Army client that ended).
    pub fn forget(&self, id: &str) -> bool {
        let now = now_ms();
        let mut entries = self.entries.lock();
        match entries.get(id) {
            Some(entry) if entry.kind != Kind::Tab && !entry.online(now) => {
                entries.remove(id);
                true
            }
            _ => false,
        }
    }

    /// An Army client's latest snapshot (Army Control reads it).
    pub fn army_snapshot(&self, username: &str) -> Option<Snapshot> {
        self.entries
            .lock()
            .get(&army_id(username))
            .and_then(|e| e.snapshot.clone())
    }

    /// Every entry: tabs, then Army clients, then remote ones by machine, then offline ones.
    pub fn views(&self) -> Vec<View> {
        let now = now_ms();
        let entries = self.entries.lock();
        let mut views: Vec<View> = entries.iter().map(|(id, e)| e.view(id, now)).collect();
        let rank = |v: &View| match v.kind {
            Kind::Tab => 0,
            Kind::Army => 1,
            Kind::Remote => 2,
            Kind::Offline => 3,
        };
        let tab_number = |v: &View| {
            v.id.strip_prefix("tab:")
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let key = |v: &View| {
            (
                rank(v),
                v.machine.as_deref().unwrap_or_default().to_lowercase(),
                tab_number(v),
                v.label.to_lowercase(),
            )
        };
        views.sort_by_key(key);
        views
    }

    /// Every live Turu process this monitor knows of: this one, its Army clients, the processes
    /// reporting here and their Army clients.
    fn parts(&self) -> Vec<Part> {
        let now = now_ms();
        let this_host = resources::host_id();
        let mut parts = Vec::new();
        {
            let recorder = self.resources.lock();
            if let Some(sample) = recorder.latest() {
                parts.push(Part {
                    host: this_host.clone(),
                    turu: TuruProcess {
                        id: None,
                        machine: None,
                        label: "Turu".into(),
                        process: sample.process,
                    },
                    machine: Some((sample.machine, sample.at)),
                    history: recorder.history(),
                });
            }
        }
        // Each reporting process's host, for its Army clients.
        let mut hosts: HashMap<String, String> = HashMap::new();
        for (source, reported) in self.reporters.lock().iter() {
            // A Turu before 2026-11 sends no host: its own, so it's never merged with another.
            let host = if reported.host.is_empty() {
                format!("remote:{source}")
            } else {
                reported.host.clone()
            };
            hosts.insert(source.clone(), host.clone());
            let Some((machine, process, at)) = &reported.latest else {
                continue;
            };
            if now.saturating_sub(reported.last_seen) >= OFFLINE_AFTER_MS {
                continue;
            }
            parts.push(Part {
                host,
                turu: TuruProcess {
                    id: Some(format!("remote:{source}:")),
                    machine: Some(reported.machine.clone()),
                    label: format!("Turu on {}", reported.machine),
                    process: process.clone(),
                },
                machine: Some((machine.clone(), *at)),
                history: reported.history.points(),
            });
        }
        for (id, entry) in self.entries.lock().iter() {
            let Some(process) = entry.process.clone().filter(|_| entry.online(now)) else {
                continue;
            };
            let host = match &entry.target {
                Target::Remote {
                    machine, instance, ..
                } => match hosts.get(&remote_source(machine, instance)) {
                    Some(host) => host.clone(),
                    None => continue,
                },
                _ => this_host.clone(),
            };
            parts.push(Part {
                host,
                turu: TuruProcess {
                    id: Some(id.clone()),
                    machine: entry.machine.clone(),
                    label: entry.label.clone(),
                    process,
                },
                machine: None,
                history: entry.process_history.points(),
            });
        }
        parts
    }

    /// The machines and the Turu processes on each, one per computer ([`resources::host_id`]):
    /// this one first, then the others by name. A machine's reading is the latest any of its
    /// processes took.
    pub fn machines(&self) -> Vec<MachineView> {
        let mut machines: Vec<MachineView> = Vec::new();
        for part in self.parts() {
            let view = match machines.iter_mut().find(|m| m.host == part.host) {
                Some(view) => view,
                None => {
                    machines.push(MachineView {
                        host: part.host.clone(),
                        at: 0,
                        machine: MachineReading::default(),
                        turu: Vec::new(),
                    });
                    machines.last_mut().expect("just pushed")
                }
            };
            if let Some((machine, at)) = part.machine
                && at >= view.at
            {
                view.machine = machine;
                view.at = at;
            }
            view.turu.push(part.turu);
        }
        // A host whose processes are all Army clients has no machine reading yet.
        machines.retain(|m| m.at > 0);
        let this_host = resources::host_id();
        machines.sort_by_key(|m| {
            (
                m.host != this_host,
                m.turu
                    .iter()
                    .find_map(|t| t.machine.clone())
                    .unwrap_or_default()
                    .to_lowercase(),
            )
        });
        machines
    }

    /// A machine's last hour, by its host id: the line's points and each process's own.
    pub fn machine_history(&self, host: &str) -> Option<HostHistory> {
        let parts: Vec<Part> = self
            .parts()
            .into_iter()
            .filter(|p| p.host == host)
            .collect();
        let base = parts
            .iter()
            .filter(|p| p.machine.is_some())
            .max_by_key(|p| p.history.len())?
            .history
            .clone();
        let turu = parts
            .into_iter()
            .map(|p| ProcessHistory {
                id: p.turu.id,
                points: p.history,
            })
            .collect();
        Some(HostHistory::new(&base, turu))
    }

    pub fn detail(&self, id: &str) -> Option<Detail> {
        let entries = self.entries.lock();
        let entry = entries.get(id)?;
        Some(Detail {
            view: entry.view(id, now_ms()),
            events: entry.events.iter().cloned().collect(),
            history: entry.history.iter().cloned().collect(),
        })
    }

    /// Where commands for `id` go, while it's live.
    pub fn control(&self, id: &str) -> Option<Control> {
        let entries = self.entries.lock();
        match &entries.get(id)?.target {
            Target::Tab(bot) => bot.upgrade().map(Control::Tab),
            Target::Peer { api, token } => entries[id].online(now_ms()).then(|| Control::Peer {
                api: *api,
                token: token.clone(),
            }),
            Target::Army(army, client) => {
                let client = client.upgrade().filter(|c| c.is_running())?;
                Some(Control::Army(army.upgrade()?, client))
            }
            Target::Remote {
                machine,
                instance,
                bot,
            } => entries.get(id)?.online(now_ms()).then(|| Control::Remote {
                machine: machine.clone(),
                instance: instance.clone(),
                bot: bot.clone(),
            }),
            Target::None => None,
        }
    }

    /// Writes every entry that has a character to `monitor.json`, newest per character.
    /// Whether this process saves the entries to the hub's file.
    pub fn set_saving(&self, on: bool) {
        self.saving.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        if !self.saving.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let mut saved: BTreeMap<String, Saved> = BTreeMap::new();
        for entry in self.entries.lock().values() {
            let (Some(name), Some(snapshot)) = (entry.character(), &entry.snapshot) else {
                continue;
            };
            let key = name.to_lowercase();
            if saved
                .get(&key)
                .is_some_and(|s| s.last_seen >= entry.last_seen)
            {
                continue;
            }
            saved.insert(
                key,
                Saved {
                    label: entry.label.clone(),
                    machine: entry.machine.clone(),
                    snapshot: snapshot.clone(),
                    last_seen: entry.last_seen,
                    events: entry.events.iter().cloned().collect(),
                    history: entry.history.iter().cloned().collect(),
                    gains: entry.gains.clone(),
                },
            );
        }
        let list: Vec<Saved> = saved.into_values().collect();
        let written = serde_json::to_vec(&list)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                let temp = file.with_extension("json.tmp");
                std::fs::write(&temp, bytes)
                    .and_then(|()| std::fs::rename(&temp, file))
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            tracing::warn!("Couldn't save {}: {e}", file.display());
        }
    }
}

pub fn army_id(username: &str) -> String {
    format!("army:{}", username.to_lowercase())
}

fn offline_id(name: &str) -> String {
    format!("offline:{}", name.to_lowercase())
}

/// A machine name as the page shows it: letters, digits, `-`, `_`, `.` and spaces, at most 40;
/// "remote" when nothing is left.
pub fn machine_name(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    let clean = clean.trim().to_owned();
    if clean.is_empty() {
        "remote".into()
    } else {
        clean
    }
}

/// A reported host id: letters, digits, `-`, `_` and `.`, at most 64.
fn host_name(host: &str) -> String {
    host.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect::<String>()
        .to_lowercase()
}

/// A reporting process's instance as ids carry it: letters and digits, at most 16.
fn instance_name(instance: &str) -> String {
    instance
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect::<String>()
        .to_lowercase()
}

/// A reporting process in ids and queue keys: the machine (lowercase), then its instance
/// (`vps-1:3fa9c2`); the machine alone for a Turu that sends none.
fn remote_source(machine: &str, instance: &str) -> String {
    let machine = machine.to_lowercase();
    if instance.is_empty() {
        machine
    } else {
        format!("{machine}:{instance}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::EventKind;
    use crate::monitor::snapshot::BotState;

    /// The JSON a constant of the page is written as: `const <name> = <JSON>;`.
    fn page_list(script: &str, name: &str) -> Vec<Value> {
        let start = format!("const {name} = ");
        let (_, rest) = script.split_once(&start).expect(name);
        let (json, _) = rest.split_once(";\n").expect(name);
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{name} isn't written as JSON: {e}"))
    }

    /// The page offers just what a monitor may set, with the same limits, and takes a Turu that
    /// doesn't say what it can do for what the hub does.
    #[test]
    fn the_page_agrees_with_the_hub() {
        let control = include_str!("../../assets/monitor/control.js");
        let switches: Vec<String> = ["DAILY", "MORE"]
            .iter()
            .flat_map(|list| page_list(control, list))
            .map(|option| option[0].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(switches, OPTION_SWITCHES);
        let numbers: Vec<_> = page_list(control, "NUMBERS")
            .iter()
            .map(|option| {
                let limit = |i: usize| option[i].as_i64().unwrap();
                (option[0].as_str().unwrap().to_owned(), limit(3)..=limit(4))
            })
            .collect();
        let hubs: Vec<_> = OPTION_NUMBERS
            .iter()
            .map(|(name, range)| ((*name).to_owned(), range.clone()))
            .collect();
        assert_eq!(numbers, hubs);
        let model = include_str!("../../assets/monitor/model.js");
        assert_eq!(page_list(model, "BEFORE"), FEATURES_BEFORE);
    }

    /// `contracts.json`, the shared source of truth for the Svelte Monitor & Control UI
    /// (`docs/MONITOR_SVELTE_PROPOSAL.md`), agrees with the hub's option and feature tables.
    #[test]
    fn contracts_agree_with_the_hub() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Contracts {
            option_switches: OptionSwitches,
            option_numbers: Vec<NumberOption>,
            features: Vec<String>,
            features_before: Vec<String>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OptionSwitches {
            daily: Vec<DailySwitch>,
            more: Vec<MoreSwitch>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DailySwitch {
            name: String,
            label: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct MoreSwitch {
            name: String,
            label: String,
            description: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct NumberOption {
            name: String,
            label: String,
            description: String,
            min: i64,
            max: i64,
        }

        let contracts: Contracts = serde_json::from_str(include_str!("contracts.json"))
            .expect("contracts.json must be valid JSON matching the schema");

        for sw in &contracts.option_switches.daily {
            assert!(!sw.label.trim().is_empty(), "empty label for {}", sw.name);
        }
        for sw in &contracts.option_switches.more {
            assert!(!sw.label.trim().is_empty(), "empty label for {}", sw.name);
            assert!(
                !sw.description.trim().is_empty(),
                "empty description for {}",
                sw.name
            );
        }
        let switches: Vec<&str> = contracts
            .option_switches
            .daily
            .iter()
            .map(|sw| sw.name.as_str())
            .chain(
                contracts
                    .option_switches
                    .more
                    .iter()
                    .map(|sw| sw.name.as_str()),
            )
            .collect();
        assert_eq!(switches, OPTION_SWITCHES);

        let numbers: Vec<(&str, std::ops::RangeInclusive<i64>)> = contracts
            .option_numbers
            .iter()
            .map(|opt| {
                assert!(!opt.label.trim().is_empty(), "empty label for {}", opt.name);
                assert!(
                    !opt.description.trim().is_empty(),
                    "empty description for {}",
                    opt.name
                );
                assert!(opt.min <= opt.max, "invalid range for {}", opt.name);
                (opt.name.as_str(), opt.min..=opt.max)
            })
            .collect();
        assert_eq!(numbers, OPTION_NUMBERS);

        assert_eq!(contracts.features, FEATURES);
        assert_eq!(contracts.features_before, FEATURES_BEFORE);
    }

    fn playing(name: &str, gold: i64) -> Snapshot {
        Snapshot {
            name: name.into(),
            state: BotState::Playing,
            gold,
            sampled_at: now_ms(),
            ..Snapshot::default()
        }
    }

    #[test]
    fn tabs_come_and_go() {
        let hub = Hub::new(None);
        let bot = Bot::new();
        bot.monitor.event(EventKind::Death, "Died");
        let tabs = Arc::new(Mutex::new(vec![bot]));
        let list = tabs.clone();
        hub.set_tabs(Arc::new(move || {
            list.lock()
                .iter()
                .enumerate()
                .map(|(i, bot)| Source {
                    id: format!("tab:{i}"),
                    label: format!("Tab {}", i + 1),
                    bot: bot.clone(),
                })
                .collect()
        }));
        hub.refresh_tabs();
        let views = hub.views();
        assert_eq!(views.len(), 1);
        assert_eq!((views[0].kind, views[0].online), (Kind::Tab, true));
        assert_eq!(views[0].recent[0].text, "Died");
        assert!(matches!(hub.control("tab:0"), Some(Control::Tab(_))));
        assert!(!hub.forget("tab:0"), "a live tab can't be forgotten");

        // Events are copied once.
        hub.refresh_tabs();
        assert_eq!(hub.detail("tab:0").unwrap().events.len(), 1);

        tabs.lock().clear();
        hub.refresh_tabs();
        assert!(hub.views().is_empty());
    }

    #[test]
    fn saves_characters_and_brings_them_back_offline() {
        let file = std::env::temp_dir().join(format!("turu-monitor-{}.json", std::process::id()));
        let hub = Hub::new(Some(file.clone()));
        {
            let mut entries = hub.entries.lock();
            let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
            entry.record(Some(playing("Hero", 10)), Vec::new(), 0);
            entries.insert("tab:0".into(), entry);
            // Without a character: not saved.
            entries.insert(
                "tab:1".into(),
                Entry::new("Tab 2".into(), Kind::Tab, Target::None),
            );
        }
        hub.save();

        let again = Hub::new(Some(file.clone()));
        let views = again.views();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, "offline:hero");
        assert_eq!((views[0].kind, views[0].online), (Kind::Offline, false));
        assert_eq!(again.detail("offline:hero").unwrap().history.len(), 1);
        assert!(again.control("offline:hero").is_none());

        // The same character live again replaces it.
        let bot = Bot::new();
        *bot.monitor.latest.lock() = Some(playing("HERO", 20));
        again.set_tabs(Arc::new(move || {
            vec![Source {
                id: "tab:0".into(),
                label: "Tab 1".into(),
                bot: bot.clone(),
            }]
        }));
        again.refresh_tabs();
        let ids: Vec<String> = again.views().into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["tab:0"]);
        assert!(!again.forget("offline:hero"));
        let _ = std::fs::remove_file(file);
    }

    fn pushed(id: &str, name: &str) -> Pushed {
        Pushed {
            id: id.into(),
            label: "Tab 1".into(),
            snapshot: Some(playing(name, 1)),
            events: Vec::new(),
            next: 0,
            process: None,
        }
    }

    #[test]
    fn remote_machines_come_and_go() {
        let hub = Hub::new(None);
        let report = |bots: Vec<Pushed>| Report {
            machine: "VPS/1".into(),
            instance: String::new(),
            version: "test".into(),
            bots,
            results: Vec::new(),
            ..Default::default()
        };
        hub.record_report(report(vec![
            pushed("tab:0", "Hero"),
            pushed("army:alt", "Alt"),
        ]));
        let views = hub.views();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].machine.as_deref(), Some("VPS-1"));
        assert!(views.iter().all(|v| v.kind == Kind::Remote && v.online));
        // The machine's report is the whole list: a bot left out has gone.
        hub.record_report(report(vec![pushed("tab:0", "Hero")]));
        assert_eq!(hub.views().len(), 1);
        // A machine that stops reporting goes offline, and loses its control.
        hub.entries
            .lock()
            .values_mut()
            .for_each(|e| e.last_seen -= OFFLINE_AFTER_MS);
        assert!(!hub.views()[0].online);
        assert!(hub.control("remote:vps-1:tab:0").is_none());
        assert!(hub.forget("remote:vps-1:tab:0"));
    }

    #[test]
    fn remote_commands_wait_for_the_next_report() {
        let hub = Hub::new(None);
        let report = |results| Report {
            machine: "vps".into(),
            instance: String::new(),
            version: "test".into(),
            bots: vec![pushed("tab:0", "Hero")],
            results,
            ..Default::default()
        };
        hub.record_report(report(Vec::new()));
        let control = hub.control("remote:vps:tab:0").expect("online");
        let waiting = {
            let hub = hub.clone();
            std::thread::spawn(move || hub.run(control, true, "/script/stop", b""))
        };
        let commands = loop {
            let commands = hub.take_commands("VPS", "");
            if !commands.is_empty() {
                break commands;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            (commands[0].bot.as_str(), commands[0].route.as_str()),
            ("tab:0", "/script/stop")
        );
        hub.record_report(report(vec![CommandResult {
            seq: commands[0].seq,
            status: 200,
            body: json!({ "stopping": true }),
        }]));
        assert_eq!(waiting.join().unwrap(), (200, json!({ "stopping": true })));
        // Routes the page can't send aren't queued.
        let control = hub.control("remote:vps:tab:0").unwrap();
        assert_eq!(hub.run(control, true, "/game/options", b"").0, 403);
        assert!(hub.take_commands("vps", "").is_empty());
    }

    fn from(instance: &str, bots: Vec<Pushed>) -> Report {
        Report {
            machine: "vps".into(),
            instance: instance.into(),
            version: "test".into(),
            bots,
            results: Vec::new(),
            ..Default::default()
        }
    }

    const MB: u64 = 1 << 20;

    fn resources(at: u64, memory: u64, available: u64) -> MachineResources {
        MachineResources {
            at,
            machine: MachineReading {
                os: "linux".into(),
                cores: 4,
                memory_total: 8192 * MB,
                memory_available: available,
                ..Default::default()
            },
            process: ProcessReading {
                rss: memory,
                ..Default::default()
            },
            history: vec![(at - 60_000, memory - MB, available)],
        }
    }

    fn reporting(
        instance: &str,
        host: &str,
        res: Option<MachineResources>,
        bots: Vec<Pushed>,
    ) -> Report {
        Report {
            host: host.into(),
            resources: res,
            ..from(instance, bots)
        }
    }

    #[test]
    fn machines_are_kept_by_host() {
        let hub = Hub::new(None);
        let now = now_ms();
        let mut army = pushed("army:alt", "Alt");
        army.process = Some(ProcessReading {
            rss: 300 * MB,
            ..Default::default()
        });
        // Two processes on one VPS (one with an Army client), and an older Turu elsewhere.
        hub.record_report(reporting(
            "aaaa",
            "BOOT-1",
            Some(resources(now - 5_000, 400 * MB, 2048 * MB)),
            vec![pushed("tab:0", "Hero"), army],
        ));
        hub.record_report(reporting(
            "bbbb",
            "boot-1",
            Some(resources(now - 1_000, 420 * MB, 2000 * MB)),
            vec![pushed("tab:0", "Mage")],
        ));
        hub.record_report(reporting("cccc", "", None, vec![pushed("tab:0", "Old")]));
        let machines = hub.machines();
        // The older Turu sent no reading: no machine for it.
        assert_eq!(machines.len(), 1, "{machines:?}");
        let vps = &machines[0];
        assert_eq!(vps.host, "boot-1");
        // The latest reading of the two.
        assert_eq!(vps.machine.memory_available, 2000 * MB);
        let ids: Vec<_> = vps.turu.iter().map(|t| t.id.clone().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "remote:vps:aaaa:",
                "remote:vps:bbbb:",
                "remote:vps:aaaa:army:alt"
            ]
        );
        assert!(vps.turu.iter().all(|t| t.machine.as_deref() == Some("vps")));
        // The Army client's process shows on its entry too.
        let view = hub
            .views()
            .into_iter()
            .find(|v| v.id == "remote:vps:aaaa:army:alt")
            .unwrap();
        assert_eq!(view.process.unwrap().rss, 300 * MB);
        // Its hour: the first report's hour taken on, and the processes added up.
        let history = hub.machine_history("boot-1").unwrap();
        assert_eq!(history.turu.len(), 3);
        assert_eq!(history.turu[0].points.len(), 2);
        assert!(hub.machine_history("elsewhere").is_none());
        // A process that stops reporting leaves the machine.
        hub.reporters
            .lock()
            .values_mut()
            .for_each(|r| r.last_seen -= OFFLINE_AFTER_MS);
        assert!(hub.machines().is_empty());
    }

    #[test]
    fn takes_reports_from_older_turu() {
        // A report as a Turu before 2026-11 sends it: no host, resources or process.
        let report: Report = serde_json::from_value(json!({
            "machine": "old", "instance": "dddd", "version": "0.2.0", "results": [],
            "bots": [{ "id": "tab:0", "label": "Tab 1", "snapshot": null, "events": [], "next": 0 }]
        }))
        .unwrap();
        assert!(report.host.is_empty() && report.resources.is_none());
        assert!(report.bots[0].process.is_none());
        let hub = Hub::new(None);
        hub.record_report(report);
        assert_eq!(hub.views().len(), 1);
        assert!(hub.machines().is_empty());
    }

    #[test]
    fn processes_on_one_machine_stay_apart() {
        let hub = Hub::new(None);
        // Two clients on one server, both called "vps", both with a tab 0.
        hub.record_report(from("aaaa", vec![pushed("tab:0", "Hero")]));
        hub.record_report(from("bbbb", vec![pushed("tab:0", "Alt")]));
        hub.record_report(from("aaaa", vec![pushed("tab:0", "Hero")]));
        let views = hub.views();
        let ids: Vec<&str> = views.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, ["remote:vps:aaaa:tab:0", "remote:vps:bbbb:tab:0"]);
        assert!(
            views
                .iter()
                .all(|v| v.online && v.machine.as_deref() == Some("vps"))
        );

        // A command goes to the process whose bot it names, not to whichever reports first.
        let control = hub.control("remote:vps:bbbb:tab:0").unwrap();
        let waiting = {
            let hub = hub.clone();
            std::thread::spawn(move || hub.run(control, true, "/script/stop", b""))
        };
        let commands = loop {
            assert!(hub.take_commands("vps", "aaaa").is_empty());
            let commands = hub.take_commands("vps", "bbbb");
            if !commands.is_empty() {
                break commands;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut done = from("bbbb", vec![pushed("tab:0", "Alt")]);
        done.results.push(CommandResult {
            seq: commands[0].seq,
            status: 200,
            body: json!({}),
        });
        hub.record_report(done);
        assert_eq!(waiting.join().unwrap().0, 200);
    }

    #[test]
    fn a_restarted_process_replaces_its_old_entries() {
        let hub = Hub::new(None);
        hub.record_report(from(
            "aaaa",
            vec![pushed("tab:0", "Hero"), pushed("tab:1", "Turu Bot")],
        ));
        hub.record_report(from("bbbb", vec![pushed("tab:0", "Other")]));
        // The first process stops; the second is still reporting.
        hub.entries
            .lock()
            .iter_mut()
            .filter(|(id, _)| id.contains(":aaaa:"))
            .for_each(|(_, e)| e.last_seen -= OFFLINE_AFTER_MS);
        // It starts again with a new instance and the same character.
        hub.record_report(from("cccc", vec![pushed("tab:0", "Hero")]));
        let ids: Vec<String> = hub.views().into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["remote:vps:bbbb:tab:0", "remote:vps:cccc:tab:0"]);
    }

    #[test]
    fn checks_routes() {
        assert!(allowed_route(true, "/script/stop", b""));
        assert!(allowed_route(true, "/map/join?map=battleon", b""));
        assert!(allowed_route(true, "/script/start", b" "));
        assert!(!allowed_route(true, "/script/start?path=/tmp/evil.ts", b""));
        assert!(!allowed_route(
            true,
            "/script/start?%70ath=/tmp/evil.ts",
            b""
        ));
        assert!(allowed_route(true, "/script/start?configure=1", b""));
        // The body's JSON form names a script of Search Scripts, or none.
        let starts = |body: &str| allowed_route(true, "/script/start", body.as_bytes());
        assert!(starts(r#"{"path":"farm/GoldFarm.ts","download":true}"#));
        assert!(allowed_route(
            true,
            "/script/start?stop=1",
            br#"{"path":"farm/GoldFarm.ts"}"#
        ));
        assert!(starts(r#"{"options":{"a":1}}"#));
        for bad in [
            r#"{"path":"/tmp/evil.ts"}"#,
            r#"{"path":"../evil.ts"}"#,
            r#"{"path":"farm/../../evil.ts"}"#,
            r#"{"path":"farm\\evil.ts"}"#,
            r#"{"path":"C:/evil.ts"}"#,
            r#"{"path":".agent/questwalker/Left.ts"}"#,
            r#"{"path":"farm/GoldFarm"}"#,
            r#"{"path":""}"#,
            r#"{"path":"farm/GoldFarm.ts","path":"/tmp/evil.ts"}"#,
            r#"{"p\u0061th":"/tmp/evil.ts"}"#,
            r#"{"run":"farm/GoldFarm.ts"}"#,
            "farm/GoldFarm.ts",
        ] {
            assert!(!starts(bad), "{bad}");
        }
        // So do a load and a script's details, in the query.
        for (post, route) in [(true, "/script/load"), (false, "/scripts/info")] {
            let names = |query: &str| allowed_route(post, &format!("{route}?{query}"), b"");
            assert!(names("path=farm/GoldFarm.ts"), "{route}");
            assert!(names("path=nation%2FVoid%20Highlord.ts"), "{route}");
            for bad in [
                "",
                "path=",
                "path=/tmp/evil.ts",
                "path=../evil.ts",
                "path=farm/%2e%2e/%2e%2e/evil.ts",
                "path=farm%5Cevil.ts",
                "path=C:/evil.ts",
                "path=.agent/questwalker/Left.ts",
                "path=farm/GoldFarm.ts&path=/tmp/evil.ts",
                "path=farm/GoldFarm.ts&%70ath=/tmp/evil.ts",
                "path=farm/GoldFarm.ts&confined=0",
            ] {
                assert!(!names(bad), "{route}?{bad}");
            }
            assert!(!allowed_route(post, route, b""), "{route}");
        }
        // Reads pass with Accept Commands off: none downloads.
        let load = "/script/load?path=farm/GoldFarm.ts&download=1&stop=1";
        assert!(allowed_route(true, load, b""));
        for info in ["download=1", "download=0", "d%6Fwnload=1"] {
            let info = format!("/scripts/info?path=farm/GoldFarm.ts&{info}");
            assert!(!allowed_route(false, &info, b""), "{info}");
        }
        assert!(allowed_route(
            false,
            "/scripts/search?q=gold&sort=size",
            b""
        ));
        assert!(allowed_route(true, "/scripts/refresh", b""));
        assert!(!allowed_route(false, "/scripts/refresh", b""));
        assert!(!allowed_route(true, "/game/options", b""));
        assert!(allowed_route(false, "/log?type=script&since=0", b""));
        assert!(!allowed_route(false, "/script/stop", b""));
        assert!(allowed_route(false, "/script/options", b""));
        assert!(allowed_route(
            true,
            "/script/options?reset=1",
            br#"{"a":1}"#
        ));
        assert!(allowed_route(false, "/scheduler/options?id=1", b""));
        assert!(allowed_route(
            true,
            "/scheduler/options?id=1&reset=1",
            br#"{"a":1}"#
        ));
        assert!(allowed_route(false, "/scheduler", b""));
        assert!(allowed_route(
            true,
            "/scheduler/add?path=farm/GoldFarm.ts&download=1",
            b""
        ));
        assert!(allowed_route(true, "/scheduler/move?id=abc&by=-1", b""));
        assert!(allowed_route(true, "/scheduler/move?id=abc&by=1", b""));
        assert!(allowed_route(true, "/scheduler/remove?id=abc", b""));
        assert!(allowed_route(
            true,
            "/scheduler/rename?id=abc&name=Farm",
            b""
        ));
        assert!(allowed_route(true, "/scheduler/clear", b""));
        assert!(allowed_route(true, "/scheduler/start", b""));
        assert!(allowed_route(true, "/scheduler/stop", b""));
        assert!(allowed_route(true, "/scheduler/save?path=daily.json", b""));
        assert!(allowed_route(true, "/scheduler/load?path=daily.json", b""));
        for bad in [
            "/scheduler/add?path=../evil.ts",
            "/scheduler/add?path=/tmp/evil.ts",
            "/scheduler/add?path=.agent/x.ts",
            "/scheduler/add?path=farm/GoldFarm.ts&confined=0",
            "/scheduler/move?id=abc&by=2",
            "/scheduler/save?path=../settings.json",
            "/scheduler/save?path=/tmp/x.json",
            "/scheduler/save?path=.hidden.json",
            "/scheduler/save?path=C:evil.json",
            "/scheduler/save?path=foo:bar.json",
            "/scheduler/load?path=sub/file.json",
            "/scheduler/clear?extra=1",
        ] {
            assert!(!allowed_route(true, bad, b""), "{bad}");
        }
        assert_eq!(
            confined("/scheduler/add?path=farm/GoldFarm.ts"),
            "/scheduler/add?confined=1&path=farm/GoldFarm.ts"
        );
        assert_eq!(
            confined("/scheduler/load?path=daily.json"),
            "/scheduler/load?confined=1&path=daily.json"
        );
        assert_eq!(
            confined("/scheduler/save?path=daily.json"),
            "/scheduler/save?confined=1&path=daily.json"
        );
        assert_eq!(
            confined("/scripts/info?path=farm/GoldFarm.ts"),
            "/scripts/info?confined=1&path=farm/GoldFarm.ts"
        );
        assert!(allowed_route(false, "/butler", b""));
        assert!(allowed_route(true, "/butler/summon?user=Miravane", b""));
        assert!(allowed_route(true, "/butler/release?user=Miravane", b""));
        assert!(allowed_route(true, "/butler/summon-all", b""));
        assert!(allowed_route(true, "/butler/release-all", b""));
        assert!(allowed_route(
            true,
            "/butler/follow?master=Questwalker",
            b""
        ));
        assert!(allowed_route(true, "/butler/unfollow", b""));
        for bad in [
            "/butler/summon",
            "/butler/summon?user=",
            "/butler/follow?master=",
            "/butler/unfollow?extra=1",
        ] {
            assert!(!allowed_route(true, bad, b""), "{bad}");
        }
        // The map, but not its items: they may download its SWF.
        assert!(allowed_route(false, "/map", b""));
        assert!(allowed_route(false, "/map?players=1", b""));
        for items in [
            "items=1",
            "items=0",
            "items",
            "%69tems=1",
            "ITEMS=1",
            "+items=1",
        ] {
            for route in [format!("/map?{items}"), format!("/map?players=1&{items}")] {
                assert!(!allowed_route(false, &route, b""), "{route}");
            }
        }
        for command in [
            "/map/jump?cell=r2&pad=Left",
            "/player/goto?name=Questwalker",
            "/player/rest",
            "/auto/hunt?maps=1,2",
            "/combat/attack?monster=Frogzard",
            "/combat/cancel-target",
            "/combat/exit",
            "/skills/use?index=1",
        ] {
            assert!(allowed_route(true, command, b""), "{command}");
            assert!(!allowed_route(false, command, b""), "{command}");
        }
        assert!(allowed_route(false, "/skills/bar", b""));
        assert!(!allowed_route(true, "/skills/bar", b""));
        assert!(!allowed_route(false, "/skills", b""));
        // Only a listed route, spelled as it's listed.
        for route in [
            "/script/stop/../../snippet",
            "/script/../game/options",
            "/script/%73top",
            "/script/stop/",
            "//script/stop",
            "/map/",
            "/map/jump/",
            "/map/../call",
            "/combat",
            "/combat/%61ttack",
            "/skills/use/../../call",
            "/skills/bar/",
            "/game/options/",
            "/player/Rest",
            "/inventory/discard",
            "/hunt",
            "/follow",
            "/log/../snippet",
            "/snippet",
            "/script/run-source",
            "/call",
            "",
        ] {
            assert!(!allowed_route(true, route, b""), "POST {route}");
            assert!(!allowed_route(false, route, b""), "GET {route}");
        }
        // A read is no command, and a command no read.
        assert!(!allowed_route(true, "/log", b""));
        for command in COMMANDS.iter().filter(|c| !READS.contains(c)) {
            assert!(!allowed_route(false, command, b""), "GET {command}");
        }
    }

    /// A line goes out in the form `/chat/send` takes and no other; what it says is the route's to
    /// judge.
    #[test]
    fn checks_the_chats_routes() {
        let says = |body: &str| allowed_route(true, "/chat/send", body.as_bytes());
        for good in [
            r#"{"channel":"zone","text":"hi"}"#,
            r#"{"channel":"whisper","to":"Moonfarer","text":"hi"}"#,
            r#"{"text":"/p ready"}"#,
            r#"{"channel":null,"text":"hi"}"#,
        ] {
            assert!(says(good), "{good}");
        }
        for bad in [
            "",
            "{}",
            "null",
            r#""hi""#,
            r#"{"channel":"zone"}"#,
            r#"{"channel":"zone","text":1}"#,
            r#"{"channel":"zone","text":"hi","packet":"%xt%"}"#,
            r#"{"channel":"zone","channel":"whisper","text":"hi"}"#,
            r#"{"text":"hi","te\u0078t":"/w Moonfarer hi"}"#,
            r#"{"text":"hi"} {}"#,
        ] {
            assert!(!says(bad), "{bad}");
        }
        let body = br#"{"text":"hi"}"#;
        for route in [
            "/chat/send?text=hi",
            "/chat/send?",
            "/chat/send#x",
            "/chat/send/",
            "/chat",
        ] {
            assert!(!allowed_route(true, route, body), "POST {route}");
        }
        let reads = |query: &str| allowed_route(false, &format!("/chat{query}"), b"");
        assert!(reads("") && reads("?since=0") && reads("?since=12&limit=300"));
        for bad in [
            "?since=",
            "?since=-1",
            "?since=x",
            "?since=0&since=1",
            "?limit=5&l%69mit=6",
            "?from=1",
            "/send",
            "/",
        ] {
            assert!(!reads(bad), "GET /chat{bad}");
        }
        assert!(needs_control(true, "/chat/send") && !needs_control(false, "/chat?since=0"));
    }

    /// What a monitor may set on a machine: the options the page shows, and nothing else.
    #[test]
    fn only_the_pages_options_are_set() {
        let sets = |body: &str| allowed_route(true, "/game/options", body.as_bytes());
        // Each is an option of the engine's, of the type checked here.
        let mut options = crate::options::BotOptions::default();
        for name in OPTION_SWITCHES {
            assert!(options.get(name).unwrap().is_boolean(), "{name}");
            for on in [true, false] {
                let body = json!({ name: on });
                assert!(sets(&body.to_string()), "{body}");
                options.set(name, json!(on)).unwrap();
            }
            for bad in [json!(1), json!("true"), json!(null), json!([true])] {
                assert!(!sets(&json!({ name: bad }).to_string()), "{name}: {bad}");
            }
        }
        for (name, range) in OPTION_NUMBERS {
            let (least, most) = range.into_inner();
            let usual = options.get(name).unwrap().as_i64().unwrap();
            assert!((least..=most).contains(&usual), "{name}");
            for n in [least, most] {
                assert!(sets(&json!({ name: n }).to_string()), "{name}: {n}");
                options.set(name, json!(n)).unwrap();
            }
            for bad in [
                json!(least - 1),
                json!(most + 1),
                json!(i64::MAX),
                json!(u64::MAX),
                json!(8.0),
                json!(8.5),
                json!("8"),
                json!(true),
                json!(null),
            ] {
                assert!(!sets(&json!({ name: bad }).to_string()), "{name}: {bad}");
            }
        }
        assert!(sets(r#"{"lagKiller":true,"walkSpeed":12,"setFps":0}"#));
        for bad in [
            "",
            "{}",
            "null",
            "[]",
            "true",
            r#"["lagKiller"]"#,
            r#"{"lagKiller":true"#,
            r#"{"lagKiller":true} {}"#,
            r#"{"LagKiller":true}"#,
            r#"{"reloginServer":"Yorumi"}"#,
            r#"{"lagKiller":true,"reloginServer":"Yorumi"}"#,
            r#"{"lagKiller":true,"customName":"Questwalker"}"#,
            r#"{"relogin\u0053erver":"Yorumi"}"#,
            r#"{"privateRooms":false}"#,
            r#"{"noSuchOption":true}"#,
        ] {
            assert!(!sets(bad), "{bad}");
        }
        // Reading them takes no body.
        assert!(allowed_route(false, "/game/options", b""));
    }

    /// An older Turu doesn't gain a feature when this one does.
    #[test]
    fn a_machine_that_says_nothing_has_the_old_features() {
        let before = Capabilities::default();
        assert!(before.commands);
        assert_eq!(
            before.features,
            ["script", "scriptOptions", "move", "auto", "log"]
        );
        // Said in part: the rest is as before too.
        let part: Capabilities = serde_json::from_value(json!({ "commands": false })).unwrap();
        assert_eq!((part.commands, part.features), (false, before.features));
        let now = Capabilities::new(true).features;
        assert!(FEATURES_BEFORE.iter().all(|f| now.iter().any(|n| n == f)));
        for new in [
            "scriptLoad",
            "goto",
            "fight",
            "gameOptions",
            "vault",
            "chat",
        ] {
            assert!(now.iter().any(|f| f == new), "{new}");
        }
    }

    /// The Vault's routes: what the page sends, and nothing that would reach the server unchecked.
    #[test]
    fn checks_the_vaults_queries() {
        for (post, route) in [
            (false, "/inventory?container=bank"),
            (false, "/inventory?container=inventory&full=1"),
            (false, "/gear"),
            (false, "/loadouts"),
            (false, "/drops"),
            (false, "/quests"),
            (false, "/quests/data?id=2857"),
            (true, "/equip?item=6789&stop=1"),
            (true, "/bank/load"),
            (true, "/bank/deposit-ac-misc?stop=1"),
            (true, "/inventory/to-bank?item=12"),
            (true, "/bank/to-inventory?item=12&stop=1"),
            (true, "/loadout/equip?name=cbo%3ASolo"),
            (true, "/loadout/save?name=Farm&to=army&replace=1"),
            (true, "/drops/pickup?id=12"),
            (true, "/drops/pickup-all"),
            (true, "/drops/reject-all?ids=12,13"),
            (true, "/quests/accept?id=2857"),
            (true, "/quests/complete?id=2857&reward=12"),
            (true, "/quests/abandon?id=2857"),
            (true, "/quest/register?id=2857"),
            (true, "/quest/unregister?id=2857"),
        ] {
            assert!(allowed_route(post, route, b""), "{route}");
            assert!(
                !allowed_route(
                    post,
                    &format!("{route}{}x=1", if route.contains('?') { '&' } else { '?' }),
                    b""
                ),
                "{route}"
            );
            assert!(!allowed_route(!post, route, b""), "{route}");
            let waits = post || route.starts_with("/quests/data");
            assert_eq!(needs_control(post, route), waits, "{route}");
        }
        for (post, route) in [
            // Asking the game for a quest by ID, or for many.
            (false, "/quests?id=1"),
            (false, "/quests/data"),
            (false, "/quests/data?id=1,2"),
            (false, "/quests/data?q=void"),
            (false, "/quests/data?id=1&id=2"),
            (true, "/quests/accept?id=-1"),
            (true, "/quests/accept?id="),
            (true, "/quest/register?id=1&known=0"),
            (true, "/quest/register?id=1&%6Bnown=1"),
            (true, "/drops/reject-all"),
            (true, "/drops/reject-all?ids="),
            (true, "/drops/reject-all?ids=1,x"),
            (true, "/equip"),
            (true, "/equip?item=1&item=2"),
            (true, "/equip?item=1&stop=yes"),
            (true, "/loadout/save?name=Farm&to=/tmp"),
            // All of them, the house too.
            (false, "/inventory"),
            (false, "/inventory?full=1"),
            (false, "/inventory?container=house"),
            (true, "/inventory/discard?item=12"),
            (true, "/inventory/discard?item=12&stop=1"),
        ] {
            assert!(!allowed_route(post, route, b""), "{route}");
        }
        assert_eq!(
            confined("/quest/register?id=2857"),
            "/quest/register?known=1&id=2857"
        );
    }

    #[test]
    fn a_script_the_page_names_is_confined() {
        assert_eq!(
            confined("/script/load?path=a.ts"),
            "/script/load?confined=1&path=a.ts"
        );
        assert_eq!(confined("/script/start"), "/script/start?confined=1");
        assert_eq!(confined("/script/stop"), "/script/stop");
        assert_eq!(
            confined("/scripts/search?q=a"),
            "/scripts/search?confined=1&q=a"
        );
    }

    fn running(gold: i64, kills: u64, run_seconds: u64) -> Snapshot {
        let mut snapshot = playing("Hero", gold);
        snapshot.script.running = true;
        snapshot.script.status = "[Running]".into();
        snapshot.stats.kills = kills;
        snapshot.stats.run_seconds = Some(run_seconds);
        snapshot
    }

    const MINUTE: u64 = 60_000;

    /// Feeds `Gains` a snapshot a minute from minute `from`; answers since when nothing came in.
    fn gains(from: u64, snapshots: &[Snapshot]) -> Option<u64> {
        let mut gains = None;
        for (i, snapshot) in snapshots.iter().enumerate() {
            gains = Gains::after(gains, snapshot, (from + i as u64) * MINUTE);
        }
        gains.map(|g| g.since / MINUTE)
    }

    #[test]
    fn notices_a_script_that_gains_nothing() {
        // Nothing moves from minute 101 on.
        let still = |n: u64| running(10, 5, 60 * n);
        assert_eq!(
            gains(
                100,
                &[running(9, 5, 0), still(1), still(2), still(3), still(4)]
            ),
            Some(101)
        );
        // A kill, gold (spent too), XP, a drop and a quest each count.
        let mut moved = [(); 5].map(|()| still(2));
        moved[0].stats.kills += 1;
        moved[1].gold -= 1;
        moved[2].xp += 1;
        moved[3].stats.drops += 1;
        moved[4].stats.quests_completed += 1;
        for snapshot in moved {
            assert_eq!(gains(100, &[still(0), still(1), snapshot]), Some(102));
        }
        // Another run starts the count again, and so does a pause.
        assert_eq!(gains(100, &[still(8), still(9), still(0)]), Some(102));
        let mut paused = still(1);
        paused.script.status = "[Paused]".into();
        assert_eq!(gains(100, &[still(0), paused.clone(), still(2)]), Some(102));
        assert_eq!(gains(100, &[still(0), paused]), None);
        // A relogin that changes nothing doesn't hide it.
        let mut away = still(1);
        away.state = BotState::Loading;
        away.gold = 0;
        assert_eq!(gains(100, &[still(0), away, still(2)]), Some(100));
        // No script.
        assert_eq!(gains(100, &[still(0), playing("Hero", 10)]), None);
        // The machine slept: nothing is known of that time.
        let slept = Gains::after(None, &still(0), 0);
        let woke = Gains::after(slept, &still(0), GAP_MS + MINUTE);
        assert_eq!(woke.unwrap().since, GAP_MS + MINUTE);
    }

    #[test]
    fn a_clock_set_back_hides_nothing() {
        let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
        let mut read = |minute: u64, seconds: u64| {
            entry.record_at(
                minute * MINUTE,
                Some(running(10, 5, seconds)),
                Vec::new(),
                0,
            );
            let points = entry.history.iter().map(|p| p.at / MINUTE).collect();
            let gains = entry.gains.as_ref().unwrap().since / MINUTE;
            (points, gains)
        };
        assert_eq!(read(1000, 0), (vec![1000], 1000));
        assert_eq!(read(1001, 60), (vec![1000, 1001], 1000));
        // An hour back: the points ahead of it go, and "no gains" counts from here.
        assert_eq!(read(941, 120), (vec![941], 941));
        assert_eq!(read(942, 180), (vec![941, 942], 941));
    }

    #[test]
    fn a_sleep_is_no_stall() {
        let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
        let stalled =
            |entry: &Entry, minute: u64| entry.view("tab:0", minute * MINUTE).stalled_since;
        let mut loading = running(10, 5, 60);
        loading.state = BotState::Loading;
        for minute in 100..=125 {
            entry.record_at(minute * MINUTE, Some(running(10, 5, 60)), Vec::new(), 0);
        }
        assert_eq!(stalled(&entry, 125), Some(100 * MINUTE));
        // Loading doesn't hide it, however long it takes.
        for minute in 126..=150 {
            entry.record_at(minute * MINUTE, Some(loading.clone()), Vec::new(), 0);
        }
        assert_eq!(stalled(&entry, 150), Some(100 * MINUTE));
        // Awake again: the tab is there before its first reading, which then counts anew.
        entry.record_at(300 * MINUTE, None, Vec::new(), 0);
        assert_eq!(stalled(&entry, 300), None);
        entry.record_at(300 * MINUTE, Some(loading), Vec::new(), 0);
        assert_eq!(stalled(&entry, 300), None);
    }

    #[test]
    fn another_account_starts_its_own_hours() {
        let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
        let mut read = |minute: u64, name: &str, state: BotState| {
            let mut snapshot = running(10, 5, 60);
            snapshot.name = name.into();
            snapshot.state = state;
            entry.record_at(minute * MINUTE, Some(snapshot), Vec::new(), 0);
            entry.history.len()
        };
        assert_eq!(read(1, "Questwalker", BotState::Playing), 1);
        // Logged out with no login remembered, then back: still its hours.
        assert_eq!(read(2, "Turu Bot", BotState::LoggedOut), 1);
        assert_eq!(read(3, "questwalker", BotState::Playing), 2);
        // Another account after that: none of them.
        assert_eq!(read(4, "Turu Bot", BotState::LoggedOut), 2);
        assert_eq!(read(5, "Duskwarden", BotState::Playing), 1);
    }

    #[test]
    fn says_stalled_after_twenty_minutes() {
        let mut entry = Entry::new(
            "Tab 1".into(),
            Kind::Tab,
            Target::Tab(std::sync::Weak::new()),
        );
        entry.record(Some(running(1, 1, 60)), Vec::new(), 0);
        let now = now_ms();
        assert_eq!(entry.view("tab:0", now).stalled_since, None);
        let since = now - STALLED_AFTER_MS;
        entry.gains.as_mut().unwrap().since = since;
        assert_eq!(entry.view("tab:0", now - 1).stalled_since, None);
        assert_eq!(entry.view("tab:0", now).stalled_since, Some(since));
        // The same time a second later, so the stream doesn't move.
        assert_eq!(entry.view("tab:0", now + 1000).stalled_since, Some(since));
        entry.kind = Kind::Offline;
        assert_eq!(entry.view("offline:hero", now).stalled_since, None);
    }

    fn points(list: &[(u64, u64)]) -> VecDeque<Point> {
        list.iter()
            .map(|&(seconds, kills)| Point {
                at: seconds * 1000,
                gold: 0,
                xp: 0,
                kills,
                drops: 0,
            })
            .collect()
    }

    #[test]
    fn the_last_hour_is_kills_per_two_minutes() {
        // 10 kills a minute from minute 60, read every 70 s: no notches where a slot holds one
        // reading instead of two.
        let steady: Vec<_> = (0..52).map(|i| (3600 + i * 70, i * 70 / 6)).collect();
        let now = (3600 + 51 * 70) * 1000;
        let hour = last_hour(&points(&steady), now);
        assert_eq!(hour.len(), HOUR_SLOTS);
        let seen: Vec<u32> = hour.iter().flatten().copied().collect();
        assert!(seen.len() >= 29, "{hour:?}");
        assert!(seen.iter().all(|k| (19..=21).contains(k)), "{hour:?}");

        // Nothing is known before the first point, nor after the last.
        let hour = last_hour(&points(&[(7200, 0), (7320, 8)]), 7600 * 1000);
        assert_eq!(&hour[HOUR_SLOTS - 5..], [None, Some(8), None, None, None]);
        assert!(hour[..HOUR_SLOTS - 5].iter().all(Option::is_none));

        // A new run counts from 0 again; a long gap says nothing.
        let hour = last_hour(
            &points(&[(7200, 500), (7320, 6), (9000, 900)]),
            7320 * 1000 + 1,
        );
        assert_eq!(hour[HOUR_SLOTS - 2], Some(6));
        assert_eq!(hour.iter().flatten().count(), 1);
        assert!(last_hour(&VecDeque::new(), 0).iter().all(Option::is_none));
    }

    #[test]
    fn the_hour_moves_with_the_points_not_the_clock() {
        let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
        entry.history = points(&[(7200, 0), (7260, 4), (7320, 9)]);
        let at = |now: u64| entry.view("tab:0", now * 1000).hour;
        assert_eq!(at(7321), at(7439));
        assert_ne!(at(7439), at(7440));
    }

    #[test]
    fn a_live_bot_carries_on_its_saved_hours() {
        let hub = Hub::new(None);
        let now = now_ms();
        let mut offline = Entry::new("Tab 1".into(), Kind::Offline, Target::None);
        offline.snapshot = Some(playing("Hero", 5));
        offline.history = points(&[]);
        for minutes in (1..=HISTORY_KEPT as u64).rev() {
            offline.history.push_back(Point {
                at: now - minutes * MINUTE,
                gold: 5,
                xp: 0,
                kills: 0,
                drops: 0,
            });
        }
        let last = offline.history.back().unwrap().at;
        hub.entries.lock().insert(offline_id("Hero"), offline);
        hub.record_report(from("aaaa", vec![pushed("tab:0", "Hero")]));
        let views = hub.views();
        assert_eq!(views.len(), 1);
        let history = hub.detail(&views[0].id).unwrap().history;
        assert_eq!(history.len(), HISTORY_KEPT);
        assert_eq!(history[HISTORY_KEPT - 2].at, last);

        // Another account in the same tab starts its own.
        hub.record_report(from("aaaa", vec![pushed("tab:0", "Alt")]));
        let history = hub.detail(&views[0].id).unwrap().history;
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn no_gains_goes_on_counting_over_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("monitor.json");
        let report = || {
            let mut bot = pushed("tab:0", "Hero");
            bot.snapshot = Some(running(1, 1, 3600));
            from("aaaa", vec![bot])
        };
        let hub = Hub::new(Some(file.clone()));
        hub.record_report(report());
        let since = now_ms() - 2 * STALLED_AFTER_MS;
        for entry in hub.entries.lock().values_mut() {
            entry.gains.as_mut().unwrap().since = since;
        }
        hub.save();
        let hub = Hub::new(Some(file));
        assert_eq!(hub.views()[0].stalled_since, None, "offline");
        hub.record_report(report());
        assert_eq!(hub.views()[0].stalled_since, Some(since));
    }

    #[test]
    fn a_machine_says_what_it_allows() {
        let hub = Hub::new(None);
        // A Turu before this one doesn't say.
        hub.record_report(from("aaaa", vec![pushed("tab:0", "Hero")]));
        assert_eq!(hub.views()[0].capabilities, None);
        let mut report = from("aaaa", vec![pushed("tab:0", "Hero")]);
        let mut capabilities = Capabilities::new(false);
        capabilities.features.push("x".repeat(1000));
        report.capabilities = Some(capabilities);
        hub.record_report(report);
        // Too long a name is dropped.
        assert_eq!(hub.views()[0].capabilities, Some(Capabilities::new(false)));
    }

    #[test]
    fn keeps_a_point_a_minute() {
        let mut entry = Entry::new("Tab 1".into(), Kind::Tab, Target::None);
        entry.record(Some(playing("Hero", 1)), Vec::new(), 0);
        entry.record(Some(playing("Hero", 2)), Vec::new(), 0);
        assert_eq!(entry.history.len(), 1);
        entry.history[0].at -= POINT_EVERY_MS;
        entry.record(Some(playing("Hero", 3)), Vec::new(), 0);
        assert_eq!(entry.history.len(), 2);
        assert_eq!(entry.history[1].gold, 3);
    }
}
