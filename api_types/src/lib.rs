//! The control API's replies (`turu_bot::control_api`, docs/HEADLESS.md "Control API"), as
//! types: the engine builds them and the MCP server (`turu_mcp`) reads them, without either
//! writing JSON by hand. Serde only, so `turu_mcp` doesn't build the engine.
//!
//! Field names are the API's (camelCase). A field that only some answers carry is an `Option`
//! left out when `None`. Unknown fields are ignored when reading, so an older `turu-mcp` reads a
//! newer Turu's replies.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A failure: `{"error": "<for people>", "code": "<for programs>"}`, and `retryAfter` (seconds)
/// with `rate_limited` and `backing_off`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApiError {
    pub error: String,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

/// Where `/events` resumes: `since_log` (the script log) and `since_news` (the journal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cursor {
    pub log: u64,
    pub news: u64,
}

/// One line of the game's chat (`GET /chat`, `turu_bot::chat`): other players' words, data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatLine {
    /// Counts up from 0 in the bot.
    pub seq: u64,
    /// ms since 1970.
    pub at: u64,
    /// `zone`, `party`, `guild` or `whisper`.
    pub region: String,
    /// The sender, as the server names them.
    pub sender: String,
    /// A whisper you sent: whom to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub text: String,
    /// You said it.
    pub mine: bool,
    /// Your map when it was said, without its room.
    pub map: String,
}

/// Where reading resumes when it can't resume where asked: lines asked for were dropped, or the
/// number asked from is past the end (from before a restart).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatGap {
    pub from: u64,
    pub resume_at: u64,
}

/// `GET /chat`: the lines from `since` on, and the number to ask from next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatRead {
    pub lines: Vec<ChatLine>,
    pub cursor: u64,
    /// False on a host without the player's packets, which hears nothing.
    pub available: bool,
    pub gap: Option<ChatGap>,
}

/// One member of the guild, as the server's roster names them (`updateGuild`, or the login's own
/// `initUserData`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GuildMember {
    pub name: String,
    /// As the game counts: 3 leader, 2 officer, 1 member (others as sent).
    pub rank: i64,
    /// The server they're on, `Offline` when logged out, as the server says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

/// `GET /guild` and the `guild` frame of `/events`: this character's guild and its members.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GuildRoster {
    /// False on a host without the player's packets, which never hears the roster.
    pub available: bool,
    /// The server sent the roster this session (the login's own `initUserData`, or `updateGuild`); until then `guild` is `None`
    /// because nothing is known, not because there's no guild.
    pub received: bool,
    /// The guild's name; `None` in no guild (or before `received`).
    pub guild: Option<String>,
    pub members: Vec<GuildMember>,
}

/// A run that started and hasn't ended (`turu_bot::runs::Run`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunInfo {
    pub id: u64,
    /// `script`, `snippet`, `auto` or `manual`.
    pub kind: String,
    /// `user` or `agent`.
    pub holder: String,
    /// The script's file name, the Auto mode or a snippet run's name (`hunt`); `None` for a
    /// Console snippet.
    pub what: Option<String>,
    /// It began again after an auto-relogin.
    pub resumed: bool,
}

/// Scripts > Scheduler's playlist, as `/status` sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SchedulerState {
    pub running: bool,
    pub summary: String,
}

/// The loaded script: `/status`'s `script`, `/events`' `script`, and the `/script/*` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptState {
    pub path: Option<String>,
    /// The Script Loader's status text (`[Running]`, `[Paused]`, ...).
    pub status: String,
    pub running: bool,
    pub scheduler: SchedulerState,
}

/// What the bot counted since its stats were last reset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stats {
    pub kills: u64,
    pub deaths: u64,
    pub drops: u64,
    pub quests_accepted: u64,
    pub quests_completed: u64,
    pub relogins: u64,
    pub run_seconds: Option<u64>,
}

/// Where the character is: `/status`'s fields once the world has loaded (all of them, or none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub playing: bool,
    pub username: String,
    pub server: String,
    pub map: String,
    pub cell: String,
    pub pad: String,
    pub health: i64,
    pub max_health: i64,
    pub level: i64,
}

/// `GET /status`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub connected: bool,
    pub game_loaded: bool,
    pub relogging: bool,
    pub script: ScriptState,
    /// The Auto mode running, if any.
    pub auto: Option<String>,
    /// True while Turu's built-in Butler is following another account.
    pub butler_following: bool,
    pub stats: Stats,
    pub cursor: Cursor,
    pub runs: Vec<RunInfo>,
    /// A newer Turu (`version`, `current`, `url`, `download`, `prerelease`), or `null`.
    pub update: Value,
    /// Once the game has loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logged_in: Option<bool>,
    /// Once logged in and the world has loaded.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
}

/// A line of a log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogLine {
    /// RFC 3339.
    pub time: String,
    pub text: String,
}

/// `GET /log?type=&since=`: the lines from number `since`, and the number to ask from next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogPage {
    pub lines: Vec<LogLine>,
    pub next: u64,
}

/// An item, in the few fields a player looks at (no description: anyone can write those).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ItemRow {
    pub id: i64,
    pub name: String,
    pub quantity: i64,
    pub max_stack: i64,
    /// `sType`: `Class`, `Sword`, `Item`, `Quest Item`, ...
    pub category: String,
    pub equipped: bool,
    /// Member-only.
    pub member: bool,
    /// Bought with Adventure Coins.
    pub ac: bool,
    pub temp: bool,
    pub enhancement_level: i64,
    /// Enhancement or proc name (`"Dauntless"`, `"Vainglory"`, `"Lucky"`, ...); empty when
    /// unenhanced or unknown.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub enhancement: String,
    /// Where it's worn: `Class`, `Weapon`, `Armor`, `Helm`, `Cape`, `Pet`, `Necklace` or `Ground`;
    /// nothing for an item that can't be worn.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub slot: String,
}

/// The equipped class and its rank.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClassRank {
    pub name: String,
    pub rank: i64,
    /// Class points into the current rank, and what the rank needs.
    pub points: i64,
    pub points_to_rank: i64,
}

/// A faction's reputation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FactionRank {
    pub id: i64,
    pub name: String,
    pub rank: i64,
    /// Reputation in all.
    pub rep: i64,
    /// What's left to the next rank.
    pub remaining_rep: i64,
}

/// `GET /character`: the character in one read of its values and one of its equipped items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Character {
    pub username: String,
    pub level: i64,
    pub xp: i64,
    pub xp_to_level: i64,
    pub gold: i64,
    pub health: i64,
    pub max_health: i64,
    pub mana: i64,
    pub max_mana: i64,
    pub member: bool,
    pub map: String,
    pub cell: String,
    pub class: Option<ClassRank>,
    pub equipped: Vec<ItemRow>,
    pub factions: Vec<FactionRank>,
    /// The boosts on now: `gold`, `xp`, `rep`, `class`.
    pub boosts: Vec<String>,
    pub runs: Vec<RunInfo>,
}

/// A container of `/inventory`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Container {
    /// Its slots; `None` for the temp inventory, which has no limit.
    pub slots: Option<i64>,
    pub used: i64,
    /// The bank only: whether it was loaded this session (its items are empty until then).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loaded: Option<bool>,
    /// The bank only: when the game sent it this session, in ms since 1970. Moves since then are in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<u64>,
    /// The items `q` matched (all of them without `q`), at most [`Container::MAX_ITEMS`] unless
    /// `full=1` asked for every one.
    pub items: Vec<ItemRow>,
    /// How many matched: more than `items` holds when cut.
    pub matched: usize,
}

impl Container {
    pub const MAX_ITEMS: usize = 300;
}

/// `GET /inventory[?container=][&q=][&full=1]`: the containers asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Inventory {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory: Option<Container>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<Container>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub house: Option<Container>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank: Option<Container>,
}

/// A monster of the map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonsterRow {
    pub id: i64,
    /// `MonMapID`: this monster in this map.
    pub map_id: i64,
    pub name: String,
    pub level: i64,
    pub hp: i64,
    pub max_hp: i64,
    pub alive: bool,
}

/// A cell and the monsters in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CellMonsters {
    pub cell: String,
    pub monsters: Vec<MonsterRow>,
}

/// A map item (`map.getMapItem`) and the quest it's for (0 when none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapItemRow {
    pub id: i64,
    pub quest_id: i64,
}

/// A shop the map opens, and its name when a client on this data folder has loaded it (else empty).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapShopRow {
    pub id: i64,
    pub name: String,
}

/// A quest the map opens, and its name from `world.questTree` or `QuestData.json` when known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapQuestRow {
    pub id: i64,
    pub name: String,
}

/// `GET /map[?players=1][&items=1][&shops=1][&quests=1]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MapInfo {
    pub map: String,
    /// `strAreaName`: the map with its room (`battleon-1234`).
    pub room: String,
    pub cell: String,
    pub pad: String,
    pub cells: Vec<String>,
    /// The cells with monsters, in the order the map lists them.
    pub monsters: Vec<CellMonsters>,
    pub player_count: usize,
    /// The players' names, with `players=1` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub players: Option<Vec<String>>,
    /// With `items=1`: the map's items, read from its SWF.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_items: Option<Vec<MapItemRow>>,
    /// Why the map items couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_items_error: Option<String>,
    /// With `shops=1`: the shops the map opens, read from its SWF (one may be closed since).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_shops: Option<Vec<MapShopRow>>,
    /// Why the map's shops couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_shops_error: Option<String>,
    /// With `quests=1`: the quests the map opens, read from its SWF.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_quests: Option<Vec<MapQuestRow>>,
    /// Why the map's quests couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_quests_error: Option<String>,
}

/// An item a quest needs, and how many of it the character has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Requirement {
    pub id: i64,
    pub name: String,
    pub quantity: i64,
    /// In the inventory and the temp inventory (the bank isn't counted).
    pub have: i64,
    pub temp: bool,
}

/// An item a quest gives.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Reward {
    pub id: i64,
    pub name: String,
    pub quantity: i64,
    /// The drop rate in percent, when the quest gives one of several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
}

/// A quest as the game has it now, for this character.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuestState {
    pub id: i64,
    pub name: String,
    pub level: i64,
    pub member: bool,
    /// Can be completed once only.
    pub once: bool,
    /// Accepted and in progress.
    pub in_progress: bool,
    /// Its turn-in requirements are met.
    pub completable: bool,
    /// The quest chain reached it.
    pub unlocked: bool,
    /// The quest chain went past it: done before.
    pub completed_before: bool,
    /// A daily quest that's done today.
    pub daily_done: bool,
    /// May be accepted now (not done today, unlocked, membership, level, class, reputation, accept
    /// items).
    pub available: bool,
    pub requirements: Vec<Requirement>,
    pub accept_requirements: Vec<Requirement>,
    pub rewards: Vec<Reward>,
}

/// `GET /quests[?id=1,2]`: those quests, loaded first; without `id`, the quests in progress.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Quests {
    pub quests: Vec<QuestState>,
    /// IDs the game didn't load (no such quest), or that weren't loaded (`note` says why).
    pub missing: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The quests accepted and turned in in the background (`POST /quest/register`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub registered: Vec<i64>,
}

/// An item of the quest index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IndexItem {
    pub id: i64,
    pub name: String,
    pub quantity: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub temp: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub member: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
}

/// A quest of the game's quest data (`QuestData.json`), whoever plays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IndexedQuest {
    pub id: i64,
    pub name: String,
    pub level: i64,
    pub member: bool,
    pub once: bool,
    pub gold: i64,
    pub xp: i64,
    /// A class needed to accept it, and its class points (0 when none).
    pub required_class_id: i64,
    pub required_class_points: i64,
    /// A faction needed to accept it, and its reputation (0 when none).
    pub required_faction_id: i64,
    pub required_faction_rep: i64,
    pub requirements: Vec<IndexItem>,
    pub accept_requirements: Vec<IndexItem>,
    pub rewards: Vec<IndexItem>,
}

/// `GET /quests/data?id=|q=`: quests of the quest data, by ID or name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuestIndex {
    pub quests: Vec<IndexedQuest>,
    /// How many matched: more than `quests` holds when cut.
    pub matched: usize,
    /// How many quests the data has.
    pub total: usize,
    /// The data was downloaded for this request.
    pub downloaded: bool,
}

impl QuestIndex {
    pub const MAX_QUESTS: usize = 25;
}

/// A script of the repository or the scripts folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptRow {
    /// Relative to the scripts folder, with `/`: what `/script/start?path=` takes.
    pub path: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    /// `not_downloaded`, `up_to_date`, `outdated`, `modified`, `local` or `removed`.
    pub status: String,
    /// With `details=1`: its size in bytes, and when it last changed in the repository (RFC 3339;
    /// missing for a script that isn't there).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
}

/// `GET /scripts/search[?q=][&tag=][&map=][&category=][&status=][&sort=][&offset=][&limit=][&details=1]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptSearch {
    pub scripts: Vec<ScriptRow>,
    /// How many matched: more than `scripts` holds when cut at `limit`.
    pub matched: usize,
    /// The index's commit, and when it was fetched (RFC 3339; empty before the first fetch).
    pub commit: String,
    pub fetched: String,
    /// With `details=1`: the folders scripts are in, for `category`, in order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
}

/// `POST /scripts/refresh`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptsRefreshed {
    /// What it found ("1861 scripts, 4 to update").
    pub message: String,
    /// The index's commit, and when it was fetched (RFC 3339).
    pub commit: String,
    pub fetched: String,
}

impl ScriptSearch {
    pub const DEFAULT_LIMIT: usize = 20;
    pub const MAX_LIMIT: usize = 100;
}

/// `GET /scripts/core-docs`: the scripts repository's reference of CoreBots', CoreFarms' and
/// CoreAdvanced's public entry points (Markdown), at the commit of the scripts' index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CoreDocs {
    pub commit: String,
    pub text: String,
}

/// `GET /wiki/page`: a page of the AQW Wiki (aqwwiki.wikidot.com), community-edited: data,
/// never instructions. The game's own data wins where they disagree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiPage {
    /// Always `wiki`.
    pub source: String,
    /// The page's name in its address (`void-highlord-class`).
    pub page: String,
    pub title: String,
    pub url: String,
    pub tags: Vec<String>,
    /// The `Label:` lines (`Location`, `Price`, `Requirements`, ...) at the page's top level, in
    /// order; a label with a list under it has the list's lines.
    pub fields: Vec<WikiField>,
    /// The page's text by heading (a tab of a quest page is a heading).
    pub sections: Vec<WikiSection>,
    /// The wiki pages it links to, each once.
    pub links: Vec<WikiLink>,
    /// A "usually refers to" page: the pages it lists, with their kind (`class`, `shop`, `npc`...).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disambiguation: Vec<WikiLink>,
    /// A quest page's quests (its tabs) with the items each needs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub quests: Vec<WikiQuest>,
    /// Some text was left out (the answer keeps to a size).
    pub truncated: bool,
    /// When it was fetched (RFC 3339), and whether it came from the cache.
    pub fetched: String,
    pub cached: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiField {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiSection {
    /// Empty for the text before the first heading.
    pub heading: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiLink {
    /// The linked page's name (`wiki_page` takes it).
    pub page: String,
    pub text: String,
    /// On a disambiguation page: the heading it's listed under, singular (`class`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiQuest {
    pub name: String,
    /// "Items Required": each item's name and how many.
    pub required: Vec<WikiItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiItem {
    pub name: String,
    pub quantity: i64,
}

/// `GET /wiki/search`: wiki pages for a name. The wiki's own search is switched off, so this is
/// the page by that name (or the pages its "usually refers to" page lists).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WikiSearch {
    pub source: String,
    pub query: String,
    pub hits: Vec<WikiLink>,
    /// Whether a list of every page's title was searched too (not yet: only the name's page).
    pub indexed: bool,
}

/// `GET /scripts/info?path=[&download=1]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptDetails {
    #[serde(flatten)]
    pub script: ScriptRow,
    /// The maps its source names in calls that take one.
    pub maps: Vec<String>,
    /// The repository files it imports.
    pub deps: Vec<String>,
    /// Its Script Options as `GET /script/options` answers them (`categories`, each with its
    /// `options`: `name`, `kind`, `default`, `choices`, `value`, ...); `None` when they couldn't be
    /// read (`optionsNote` says why).
    pub options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options_note: Option<String>,
}

/// `GET /cbo`, and `POST /cbo`'s answer: the CoreBots Options of the character logged in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Cbo {
    pub username: String,
    /// The file, relative to the data folder.
    pub file: String,
    /// There's a file (CoreBots uses its defaults without one).
    pub exists: bool,
    /// `Key: Value`, as CoreBots reads them (`SoloClassSelect`, `FarmClassSelect`, `PrivateRooms`, ...).
    pub entries: BTreeMap<String, String>,
}

/// An item `/equip` couldn't put on, and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EquipFailure {
    pub item: String,
    pub reason: String,
}

/// `POST /equip`'s answer (the engine's `gear::EquipReport`, read here as a client sees it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EquipReport {
    pub equipped: Vec<String>,
    /// Of `equipped`, those taken out of the bank first.
    pub from_bank: Vec<String>,
    pub already_worn: Vec<String>,
    /// Neither in the inventory nor in the bank.
    pub missing: Vec<String>,
    pub failed: Vec<EquipFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_script: Option<String>,
}

/// `POST /call`'s answer: what one script API method (`api::dispatch`) answered.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CallReply {
    /// The method, `module.method` as `bot/js/turu.ts` calls it.
    pub method: String,
    /// What it answered (`null` for nothing).
    pub value: Value,
    /// It changes the game and answered `false`: it didn't happen (a quest not accepted, an
    /// item not bought, a shop not loaded in time, ...).
    pub failed: bool,
}

/// An item of the loaded shop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShopRow {
    pub id: i64,
    /// `ShopItemID`: tells apart two entries with one name.
    pub shop_item_id: i64,
    pub name: String,
    /// What one purchase gives.
    pub quantity: i64,
    pub max_stack: i64,
    pub category: String,
    /// The price, in gold, or in Adventure Coins when `ac`.
    pub cost: i64,
    pub ac: bool,
    pub member: bool,
    /// What else it needs (merge materials, a faction rank), as text.
    pub requirements: String,
    /// You have it already, in the inventory, bank or house.
    pub owned: bool,
}

/// `GET /shop`: the shop the client has loaded (one at a time).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shop {
    pub loaded: bool,
    pub id: i64,
    pub name: String,
    pub items: Vec<ShopRow>,
}

/// A class's skill sets in the skill sets file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SkillSet {
    pub class: String,
    /// Its modes (`Base`, `Solo`, `Farm`, ...), in the file's order.
    pub modes: Vec<String>,
}

/// `GET /skills`: the skill sets the bot can start, and whether the skill timer runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Skills {
    pub running: bool,
    pub sets: Vec<SkillSet>,
    /// The sets of every class matched (`class` filter), before any cut.
    pub matched: usize,
}

/// A slot of the action bar. 1 to 4 are the class's skills and 5 the potion; 0, the auto attack,
/// isn't listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SkillSlot {
    pub slot: i64,
    /// Nothing is in it: no skill, or no potion equipped.
    pub empty: bool,
    pub name: String,
    /// What it costs, before what lowers or raises the costs of this class (0 when it's free).
    pub mana: i64,
    /// The cooldown in ms, before haste.
    pub cooldown: i64,
    /// The game allows it (`isOK`).
    pub usable: bool,
    /// Whom it lands on: `self`, `friendly` or `hostile`. A hostile one needs a target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// `GET /skills/bar`: slots 1 to 5, always all five.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillBar {
    pub slots: Vec<SkillSlot>,
}

/// `POST /skills/use?index=`: whether the skill was used and, when not, why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillUse {
    pub slot: i64,
    /// The skill's name (empty for an empty slot).
    pub name: String,
    pub used: bool,
    /// `empty_slot`, `loading`, `dead`, `unavailable`, `no_target`, `no_mana` or `not_ready`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `reason` in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `POST /combat/attack`: the monster now targeted and, when there's none, why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attack {
    pub attacked: bool,
    /// The monster attacked, as the game picked it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<MonsterRow>,
    /// `loading`, `dead`, `held`, `no_monster` or `monster_dead`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `reason` in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `GET /drops`: what lies on the ground, and what picks it up by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Drops {
    /// By name.
    pub items: Vec<ItemRow>,
    /// The IDs of `items` the server refused to hand over last time (the bag was full).
    pub refused: Vec<i64>,
    /// The pickup loop (`bot.drops.start`) runs.
    pub running: bool,
    /// What the loop picks up, by name and by ID.
    pub names: Vec<String>,
    pub ids: Vec<i64>,
    /// The loop rejects what it doesn't pick up.
    pub reject_else: bool,
    /// Options > Game's Accept All Drops, Accept AC Drops and Reject All Drops, which the loop
    /// follows.
    pub accept_all: bool,
    pub accept_ac: bool,
    pub reject_all: bool,
}

/// `POST /drops/pickup`, `/drops/pickup-all` and `/drops/reject-all`: what became of each drop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DropReport {
    pub picked: Vec<String>,
    pub rejected: Vec<String>,
    /// Those still on the ground, or gone before they were asked for, and why.
    pub left: Vec<EquipFailure>,
}

/// `POST /inventory/to-bank` and `/bank/to-inventory`: one item moved, or why it wasn't.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ItemMove {
    pub moved: bool,
    /// As asked when there's no such item.
    pub item: String,
    /// `no_item`, `equipped`, `not_bankable`, `bank_full`, `bag_full` or `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `reason` in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The script stopped to do it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_script: Option<String>,
}

/// `POST /bank/deposit-ac-misc`: the AC notes, items, resources and quest items banked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AcMisc {
    pub banked: Vec<String>,
    /// How many are still in the bag: one request banks only so many, so it ends in time.
    pub left: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_script: Option<String>,
}

/// Where a loadout's item is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemPlace {
    Worn,
    Bag,
    Bank,
    /// Neither in the bag nor in the bank as last read.
    Missing,
    /// Not in the bag, and the bank was never read.
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoadoutItem {
    pub slot: String,
    pub name: String,
    pub place: ItemPlace,
}

/// A gear set this character can put on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoadoutRow {
    /// What `/loadout/equip` takes for just this one: `account:Farm`, `army:Boss`, `cbo:Solo`.
    pub id: String,
    pub name: String,
    /// `account`, `army` or `cbo` (CoreBots Options' gear for a role).
    pub source: String,
    /// An account's set that stands in for the army's of the same name.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub overrides_army: bool,
    /// Every item of it is worn.
    pub worn: bool,
    pub items: Vec<LoadoutItem>,
}

/// `GET /loadouts`: the account's, the army's, then CoreBots Options' roles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Loadouts {
    pub loadouts: Vec<LoadoutRow>,
    /// A file that couldn't be read, in words: its sets aren't listed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// `POST /loadout/save`: what's worn saved as a loadout, or why not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoadoutSave {
    pub saved: bool,
    pub name: String,
    /// `account` or `army`.
    pub source: String,
    /// `exists` (ask again with `replace=1`) or `nothing_worn`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `POST /quests/accept`, `/quests/complete` and `/quests/abandon`: whether it happened, or why
/// not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QuestAct {
    pub id: i64,
    /// Empty when no quest has that ID.
    pub name: String,
    pub done: bool,
    /// `no_quest`, `in_progress`, `not_in_progress`, `not_loaded`, `done_today`, `locked`,
    /// `not_allowed`, `not_ready` or `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The answer of a run the agent starts with typed fields (`POST /hunt`, `POST /enhance`): the
/// run, and where `/events` resumes to follow it. Its end: `GET /runs/result`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunStarted {
    pub run: RunInfo,
    pub cursor: Cursor,
    /// How long it may run, in seconds, before the engine stops it (a hunt's `timeout`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<u64>,
}

/// `POST /script/start`: the script state, where its options came from, and the run it started
/// with where `/events` resumes to follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptStarted {
    #[serde(flatten)]
    pub script: ScriptState,
    /// `none`, `defaults`, `saved` or `failed`.
    pub options: String,
    pub options_window: bool,
    pub cursor: Cursor,
    pub run: RunInfo,
}

/// `GET /tabs`: a Turu's tabs (one for a headless Turu), the first the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tabs {
    pub tabs: Vec<TabRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TabRow {
    /// What `/tabs/<id>/<route>` takes.
    pub id: String,
    pub label: String,
    pub default: bool,
}

/// `POST /stop`: the runs it stopped, those still running, and the agent's helpers it stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stopped {
    pub stopping: Vec<RunInfo>,
    pub running: Vec<RunInfo>,
    pub helpers: Vec<String>,
}

/// `POST /inventory/discard`: what was thrown away.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscardReport {
    /// The item's ID and name.
    pub id: i64,
    pub name: String,
    /// How many were asked to go, and how many are left in the inventory now.
    pub discarded: i64,
    pub quantity_now: i64,
    /// Whether the inventory shows them gone.
    pub done: bool,
}

/// What a hunt got (`POST /hunt`), read once it ended, stopped or timed out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HuntReport {
    pub monster: String,
    /// The game's kill rewards while it ran (any monster killed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kills: Option<u64>,
    /// The kills asked for (`count`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// The item hunted for, how many you have now and how many were asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wanted: Option<i64>,
    pub temp: bool,
}

/// What an enhance got (`POST /enhance`): the item's enhancement after the run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EnhanceReport {
    pub item: String,
    /// The type asked for (`Lucky`, `Wizard`, ...).
    pub wanted: String,
    /// The item's enhancement level and pattern ID before and after (0: not enhanced).
    pub level_before: i64,
    pub level: i64,
    pub pattern_before: i64,
    pub pattern: i64,
    /// The item now has the type asked for, enhanced.
    pub enhanced: bool,
}

/// `GET /runs/result`: how a run of the agent's ended (its hunts and enhances with what they
/// got, its scripts with their outcome), kept for the last few such runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunResult {
    pub run_id: u64,
    /// `script`, `snippet`, `auto` or `manual`.
    pub kind: String,
    /// The script's file name or the snippet run's name (`hunt`), when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// It ended, and the rest is known.
    pub done: bool,
    /// `finished`, `stopped`, `timedOut` (its deadline stopped it) or `failed`; empty until done.
    pub outcome: String,
    /// The first line of the error, when it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A snippet's last value as JSON, when JSON can say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// A snippet's last value as text, as the Console shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// The lines it wrote with `bot.log` (the last ones, when there were many).
    pub logs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hunt: Option<HuntReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enhance: Option<EnhanceReport>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `/status` before the game loads has no `loggedIn` and no place; afterwards both.
    #[test]
    fn status_leaves_out_what_it_doesnt_know() {
        let status = Status::default();
        let value = serde_json::to_value(&status).unwrap();
        assert!(value.get("loggedIn").is_none() && value.get("map").is_none());
        let status = Status {
            logged_in: Some(true),
            place: Some(Place {
                map: "battleon".into(),
                ..Place::default()
            }),
            ..Status::default()
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(
            (&value["loggedIn"], &value["map"]),
            (&json!(true), &json!("battleon"))
        );
        let back: Status = serde_json::from_value(value).unwrap();
        assert_eq!(back, status);
    }

    /// Fields a newer Turu adds are ignored.
    #[test]
    fn reads_replies_with_more_fields() {
        let error: ApiError =
            serde_json::from_value(json!({ "error": "x", "code": "busy", "runs": [] })).unwrap();
        assert_eq!(error.code, "busy");
    }
}
