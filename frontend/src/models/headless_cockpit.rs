//! Headless Live Cockpit (`Model::HeadlessCockpit`, `docs/HEADLESS_COCKPIT_PROPOSAL.md`, M0):
//! live single-bot operational telemetry and quick controls shown over the viewport while a tab
//! runs in Headless Ruffle ("Hidden Game") or Flashless ("No Flash").
//!
//! Both the desktop egui overlay and Android's Compose overlay read [`HeadlessCockpitView`] and
//! send [`HeadlessCockpitAct`]. Nothing in [`view`] ever calls Flash; background refreshes are
//! demand-driven across three tiers and stay idle when the tab is hidden or out of game:
//!
//! * **Tier 0 (packet/memory, zero Flash):** script log tail, live game chat, pending drops,
//!   session counters and rates, script/auto status, waiting prompts, Streamer Mode.
//! * **Tier 1 (~1 s while visible & in game):** quick `Snapshot::read` vitals, target, map/cell,
//!   server, level, gold/AC, XP.
//! * **Tier 2 (lazy, only while the relevant pane is open or on class/map change / manual
//!   Refresh):** cell monsters and 1–5 active skill bar (`Combat`), active quests (`Vault`), and
//!   equipped class + saved loadouts (`Options`).

use super::Control;
use super::game_options::PUBLIC_ROOMS;
use super::jump::PADS;
use super::scripts::Status as ScriptState;
use super::tab_state::{PerTab, Shared, lock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::api::{self, NameOrId, combat, inventory, map, monsters, player, send, servers, wait};
use turu_bot::by_hand::{self, Wanted};
use turu_bot::chat;
use turu_bot::control::Topics;
use turu_bot::gear::{self, GearFile, GearItem, Place as GearPlace, Slot as GearSlot};
use turu_bot::loadouts::{self, ItemPlace as BotItemPlace, Source as LoadoutSource};
use turu_bot::monitor::snapshot::{BotState, Snapshot};
use turu_bot::options::BotOptions;
use turu_bot::reads::{self, Which as ReadWhich};
use turu_bot::stats::{self as bot_stats, RateUnit};
use turu_bot::vault::{self, MoveTo};

/// Tier 1 quick vitals refresh interval while the cockpit is visible and in game.
const FAST_POLL_EVERY: Duration = Duration::from_secs(1);
/// Tier 2 cell monsters refresh (and skill/cell retry backoff) while the Combat pane is active.
const COMBAT_POLL_EVERY: Duration = Duration::from_secs(2);
/// Tier 2 active quests refresh interval while the Vault pane is active.
const VAULT_POLL_EVERY: Duration = Duration::from_secs(4);
/// Tier 2 loadouts refresh interval while the Options pane is active.
const OPTIONS_POLL_EVERY: Duration = Duration::from_secs(5);
/// Inline action outcome messages clear automatically after this duration.
const OUTCOME_TTL: Duration = Duration::from_secs(6);
/// Maximum script log lines kept in [`HeadlessCockpitView::logs`].
const MAX_LOG_LINES: usize = 120;
/// Maximum display characters per log line so multi-KB log blobs do not bloat SSE hashing.
const MAX_LOG_LINE_CHARS: usize = 500;
/// Maximum chat lines kept in [`HeadlessCockpitView::chat`].
const MAX_CHAT_LINES: usize = 100;
/// Maximum characters for single-line summary detail text (last log / error banner).
const MAX_DETAIL_CHARS: usize = 120;
/// Maximum input length for map/cell/pad travel fields (matches `control_api::short_text`).
const MAX_TRAVEL_FIELD_CHARS: usize = 64;
/// Maximum characters for server-side vault search queries.
const MAX_VAULT_SEARCH_CHARS: usize = 128;
/// Maximum characters for a saved loadout name (matches Monitor's form limit).
const MAX_LOADOUT_NAME_CHARS: usize = 64;

/// Which headless backend runs this tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitBackend {
    /// Ruffle player with Headless Mode active.
    Standard,
    /// Flashless wire-protocol host (`turu_protocol`).
    Lite,
}

/// High-level session stage shown by the cockpit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitStage {
    Starting,
    LoggingIn,
    LoggedOut,
    Disconnected,
    Loading,
    InGame,
    Dead,
}

/// Semantic state tone (never decorative; always paired with a word).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitTone {
    Muted,
    Success,
    Warning,
    Danger,
}

/// Which switchable pane is open on the cockpit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitPane {
    #[default]
    Overview,
    Combat,
    Log,
    Chat,
    Vault,
    Options,
}

/// Layout density reported by the shell so adaptive Tier-2 polling knows whether Combat is pinned
/// beside the switched pane (`Wide`, desktop >= 860 px) or switched individually (`Narrow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitLayout {
    #[default]
    Narrow,
    Wide,
}

/// Active sub-view inside the cockpit's Vault pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitVaultTab {
    /// Pending drops and active quests (default).
    #[default]
    DropsQuests,
    /// Character bag items (on-demand read).
    Bag,
    /// Bank items (cached wearables preview until explicitly loaded).
    Bank,
    /// Daily game options and class/loadouts (used on Narrow/Android 4-way Vault & Opts switcher).
    Options,
}

/// Container targeted by vault search, refresh, and item actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitVaultContainer {
    Bag,
    Bank,
}

/// Where a newly saved loadout is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitLoadoutScope {
    #[default]
    Account,
    Army,
}

/// Which control area produced the latest inline feedback message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum CockpitOutcomeArea {
    Session,
    Script,
    Move,
    Combat,
    Chat,
    Drops,
    Quests,
    Options,
    Loadouts,
    Bag,
    Bank,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitOutcome {
    pub area: CockpitOutcomeArea,
    pub text: String,
    pub tint: CockpitTone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitTarget {
    pub name: String,
    pub hp: i64,
    pub hp_max: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVitals {
    pub hp: i64,
    pub hp_max: i64,
    pub mp: i64,
    pub mp_max: i64,
    pub in_combat: bool,
    pub level: i64,
    /// `None` while Streamer Mode is active.
    pub gold: Option<i64>,
    /// AdventureCoins; `None` while Streamer Mode is active.
    pub coins: Option<i64>,
    pub xp: i64,
    pub class_name: Option<String>,
    pub class_rank: i64,
    pub server: String,
    /// `map-room`, or bare `map` while Streamer Mode is active.
    pub map: String,
    pub cell: String,
    pub pad: String,
    pub target: Option<CockpitTarget>,
    pub pending_drops_count: u32,
    pub active_quests_count: u32,
    pub unread_chat_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitScript {
    pub name: Option<String>,
    /// `None` while Streamer Mode is active (avoids exposing OS user directory paths).
    pub path: Option<String>,
    pub status: ScriptState,
    pub state_text: String,
    pub elapsed_secs: Option<u64>,
    pub last_run_text: Option<String>,
    pub last_log_stale: bool,
    pub start: Option<Control>,
    pub stop: Option<Control>,
    pub pause: Option<Control>,
    pub paused: bool,
    pub force_stop: Option<Control>,
    pub scheduler_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitAuto {
    pub running: bool,
    pub mode: Option<String>,
    pub start: Control,
    pub stop: Control,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitTelemetry {
    pub run_clock: String,
    pub kills: u64,
    pub deaths: u64,
    pub drops: u64,
    pub quests_accepted: u64,
    pub quests_completed: u64,
    pub relogins: u64,
    pub kills_per_hour: Option<String>,
    /// `None` while Streamer Mode is active.
    pub gold_per_hour: Option<String>,
    pub xp_per_hour: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitMonster {
    pub map_id: i64,
    pub name: String,
    pub hp: i64,
    pub hp_max: i64,
    pub level: i64,
    pub alive: bool,
    pub targeted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitSkill {
    pub slot: i64,
    pub name: String,
    pub mana: i64,
    pub usable: bool,
    pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitCombat {
    pub loaded: bool,
    pub monsters: Vec<CockpitMonster>,
    pub skills: Vec<CockpitSkill>,
    pub cells: Vec<String>,
    pub pads: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitLogLine {
    pub seq: u64,
    pub time: String,
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitChatLine {
    pub seq: u64,
    pub time: String,
    pub region: String,
    pub sender: String,
    pub to: Option<String>,
    pub text: String,
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitChat {
    pub available: bool,
    pub unread: u32,
    pub lines: Vec<CockpitChatLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitDrop {
    pub id: i64,
    pub name: String,
    pub quantity: i64,
    pub coins: bool,
    pub refused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitQuestReward {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitQuest {
    pub id: i64,
    pub name: String,
    pub completable: bool,
    pub progress: String,
    pub rewards: Vec<CockpitQuestReward>,
}

/// One item row in Bag or Bank (capped at `Container::MAX_ITEMS` = 300 per container).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVaultItem {
    pub id: i64,
    pub name: String,
    pub category: String,
    /// Equipment slot label (`"Class"`, `"Weapon"`, `"Armor"`, `"Helm"`, `"Cape"`, `"Pet"`,
    /// `"Necklace"`, `"Ground"`), or empty when not wearable.
    pub slot: String,
    pub quantity: i64,
    pub max_stack: i64,
    pub enhancement_level: i64,
    /// Enhancement or proc name (`"Dauntless"`, `"Vainglory"`, `"Lucky"`, ...); empty when unknown.
    pub enhancement: String,
    /// Compact badge text (`"Lv 100 Dauntless"`, `"Lv 100"`, `"Dauntless"`, or `""`).
    pub enhancement_label: String,
    pub equipped: bool,
    pub ac: bool,
    pub member: bool,
    /// Whether `To Bank` is allowed (false on equipped items or non-bankable classes in Bag).
    pub bankable: bool,
    /// Reason when `To Bank` is disabled (empty when allowed or in Bank).
    pub bank_disabled_reason: String,
}

/// One worn slot in the compact Equipped strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitEquippedSlot {
    pub slot: String,
    pub item_id: i64,
    pub name: String,
    pub enhancement_label: String,
}

/// Pending inline overwrite prompt when saving a loadout whose name already exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitLoadoutOverwrite {
    pub name: String,
    pub scope: CockpitLoadoutScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVault {
    pub drops: Vec<CockpitDrop>,
    pub quests: Vec<CockpitQuest>,
    pub quests_loaded: bool,
    pub tab: CockpitVaultTab,
    /// True while a vault mutation (Equip, Move, Load bank, Bank AC misc) is running.
    pub busy: bool,

    pub bag_loaded: bool,
    pub bag_loading: bool,
    pub bag_used: i64,
    pub bag_slots: i64,
    pub bag_total: u32,
    pub bag_search: String,
    pub bag_items: Vec<CockpitVaultItem>,
    pub bag_error: Option<String>,

    pub bank_loaded: bool,
    pub bank_loading: bool,
    pub bank_used: i64,
    pub bank_slots: i64,
    pub bank_total: u32,
    pub bank_as_of: Option<u64>,
    pub bank_as_of_text: Option<String>,
    pub bank_search: String,
    pub bank_items: Vec<CockpitVaultItem>,
    pub bank_error: Option<String>,

    pub equipped: Vec<CockpitEquippedSlot>,
    pub saving_loadout: bool,
    /// Monotonic counter incremented each time a loadout is saved so UIs close the Save Loadout
    /// form only for a new save, not a stale `OUTCOME_TTL` success banner.
    pub loadout_save_seq: u64,
    pub pending_loadout_overwrite: Option<CockpitLoadoutOverwrite>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitOption {
    pub key: String,
    pub label: String,
    pub description: String,
    pub on: bool,
    pub warn_off: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitWarning {
    pub title: String,
    pub text: String,
    pub confirm: String,
    pub cancel: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitLoadout {
    /// Qualified loadout id (`"account:Farm"`, `"army:Solo"`, `"cbo:Solo"`) for [`CockpitEquipReq`].
    pub id: String,
    pub name: String,
    pub source: String,
    pub worn: bool,
    pub missing_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitOptions {
    pub toggles: Vec<CockpitOption>,
    pub public_rooms_warning: CockpitWarning,
    pub equipped_class: Option<String>,
    pub loadouts: Vec<CockpitLoadout>,
    pub loadouts_loaded: bool,
    pub equipping: bool,
    pub script_running_name: Option<String>,
}

/// Complete typed view for the Headless Live Cockpit (`GET /models/headless-cockpit`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct HeadlessCockpitView {
    pub backend: CockpitBackend,
    pub backend_label: String,
    pub backend_short: String,
    pub title: String,
    pub streamer: bool,
    pub stage: CockpitStage,
    pub status_text: String,
    pub status_tint: CockpitTone,
    pub waits: Option<String>,
    pub error_banner: Option<String>,
    pub last_log_line: Option<String>,
    pub can_show_game: bool,
    pub can_log_in: bool,
    pub can_relog: bool,
    pub can_log_out: bool,
    pub logging_in: bool,
    pub relogin_server: String,
    pub pane: CockpitPane,
    pub layout: CockpitLayout,
    /// `true` only while an explicit [`HeadlessCockpitAct::Refresh`] is in progress (routine
    /// background polls stay quiet so SSE `/events` revisions do not churn while idle).
    pub refreshing: bool,
    pub outcome: Option<CockpitOutcome>,
    pub vitals: Option<CockpitVitals>,
    pub script: CockpitScript,
    pub auto: CockpitAuto,
    pub telemetry: CockpitTelemetry,
    pub combat: CockpitCombat,
    pub logs: Vec<CockpitLogLine>,
    pub chat: CockpitChat,
    pub vault: CockpitVault,
    pub options: CockpitOptions,
}

/// Request payload for [`HeadlessCockpitAct::JoinMap`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitJoinReq {
    pub map: String,
    pub cell: String,
    pub pad: String,
}

/// Request payload for [`HeadlessCockpitAct::JumpCell`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitJumpReq {
    pub cell: String,
    pub pad: String,
}

/// Request payload for [`HeadlessCockpitAct::SendChat`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitChatReq {
    /// `"zone"`, `"party"`, `"guild"`, `"whisper"`, or `""` to parse `/p`, `/g`, `/w <name>`.
    pub channel: String,
    pub to: Option<String>,
    pub text: String,
}

/// Request payload for [`HeadlessCockpitAct::CompleteQuest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitQuestCompleteReq {
    pub id: i64,
    pub reward: Option<i64>,
}

/// Request payload for [`HeadlessCockpitAct::SetOption`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitOptionReq {
    pub key: String,
    pub on: bool,
    /// Must be `true` when turning `"private_rooms"` off (confirms [`PUBLIC_ROOMS`]).
    pub confirmed: bool,
}

/// Request payload for [`HeadlessCockpitAct::EquipLoadout`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitEquipReq {
    /// Qualified loadout id (`"account:Farm"`, `"army:Solo"`, `"cbo:Solo"`) or plain name.
    pub id: String,
    /// Must be `true` to stop a running script or playlist before equipping.
    pub stop: bool,
}

/// Request payload for [`HeadlessCockpitAct::SetPane`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitPaneReq {
    pub pane: CockpitPane,
    pub layout: CockpitLayout,
}

/// Request payload for [`HeadlessCockpitAct::SetVaultSearch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVaultSearchReq {
    pub container: CockpitVaultContainer,
    pub query: String,
}

/// Request payload for [`HeadlessCockpitAct::EquipItem`], [`HeadlessCockpitAct::MoveItemToBank`],
/// and [`HeadlessCockpitAct::MoveItemToBag`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVaultItemReq {
    pub container: CockpitVaultContainer,
    pub id: i64,
    pub name: String,
    /// Must be `true` to stop a running script or playlist before changing gear or banking.
    pub stop: bool,
}

/// Request payload for [`HeadlessCockpitAct::SaveLoadout`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitSaveLoadoutReq {
    pub name: String,
    pub scope: CockpitLoadoutScope,
    pub replace: bool,
}

/// Actions sent by desktop egui and Android Compose (`POST /models/headless-cockpit/do`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum HeadlessCockpitAct {
    SetPane(CockpitPaneReq),
    SetVisible { visible: bool },
    Refresh,
    ClearOutcome,
    LogIn,
    Relogin,
    LogOut,
    ShowGame,
    ScriptStart,
    ScriptPause,
    ScriptResume,
    ScriptStop,
    JoinMap(CockpitJoinReq),
    JumpCell(CockpitJumpReq),
    GoHome,
    Rest,
    AutoAttack,
    AutoHunt,
    AutoStop,
    AttackMonster { id: i64 },
    AttackAny,
    CancelTarget,
    LeaveCombat,
    UseSkill { slot: i64 },
    SendChat(CockpitChatReq),
    MarkChatRead,
    PickupDrop { id: i64 },
    PickupAllDrops,
    RejectAllDrops,
    CompleteQuest(CockpitQuestCompleteReq),
    SetOption(CockpitOptionReq),
    EquipLoadout(CockpitEquipReq),
    SetVaultTab { tab: CockpitVaultTab },
    SetVaultSearch(CockpitVaultSearchReq),
    RefreshVault { container: CockpitVaultContainer },
    LoadBank { stop: bool },
    EquipItem(CockpitVaultItemReq),
    MoveItemToBank(CockpitVaultItemReq),
    MoveItemToBag(CockpitVaultItemReq),
    DepositAcMisc { stop: bool },
    SaveLoadout(CockpitSaveLoadoutReq),
    DismissLoadoutOverwrite,
}

// ---------------------------------------------------------------------------------------
// Per-tab cached state and adaptive poller
// ---------------------------------------------------------------------------------------

#[derive(Clone)]
struct CachedFast {
    state: BotState,
    hp: i64,
    hp_max: i64,
    mp: i64,
    mp_max: i64,
    in_combat: bool,
    level: i64,
    gold: i64,
    coins: i64,
    xp: i64,
    server: String,
    map: String,
    cell: String,
    pad: String,
    target: Option<CockpitTarget>,
}

#[derive(Clone)]
struct StoredOutcome {
    outcome: CockpitOutcome,
    at: Instant,
}

/// Tracks explicit manual-refresh flags separately from routine background polls so idle SSE
/// `/events` revisions never churn.
#[derive(Default, Clone, Copy)]
struct ManualRefresh {
    fast: bool,
    combat: bool,
    quests: bool,
    options: bool,
    bag: bool,
    bank: bool,
}

impl ManualRefresh {
    fn any(self) -> bool {
        self.fast || self.combat || self.quests || self.options || self.bag || self.bank
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

struct State {
    visible: bool,
    pane: CockpitPane,
    layout: CockpitLayout,
    vault_tab: CockpitVaultTab,
    last_streamer: bool,
    session_was_in_game: bool,
    session_username: Option<String>,
    /// Monotonic generation bumped whenever session caches are cleared so late async workers
    /// from an older session or character never overwrite fresh state.
    session_gen: u64,
    chat_read_cursor: u64,
    chat_cursor_initialized: bool,

    // Tier 1 (fast vitals)
    fast: Option<CachedFast>,
    fast_at: Option<Instant>,
    fast_in_flight: bool,
    fast_gen: u64,

    // Tier 2 (Combat: cell monsters, 1–5 skill bar, current map cells)
    monsters: Vec<CockpitMonster>,
    combat_loaded: bool,
    combat_at: Option<Instant>,
    combat_in_flight: bool,
    combat_gen: u64,
    skills: Vec<CockpitSkill>,
    skills_class: Option<String>,
    skills_loaded: bool,
    skills_attempted_at: Option<Instant>,
    skills_gen: u64,
    cells: Vec<String>,
    /// Normalized bare map name (without `-<digits>` room suffix) matching `bot.state.map_name`.
    cells_map: Option<String>,
    cells_attempted_at: Option<Instant>,
    cells_gen: u64,

    // Tier 2 (Vault: active quests)
    quests: Vec<CockpitQuest>,
    quests_loaded: bool,
    quests_at: Option<Instant>,
    quests_in_flight: bool,
    quests_gen: u64,

    // Tier 2 (Options: saved loadouts)
    loadouts: Vec<CockpitLoadout>,
    loadouts_loaded: bool,
    loadouts_at: Option<Instant>,
    loadouts_in_flight: bool,
    loadouts_gen: u64,
    equipping: bool,

    // On-demand Vault Bag (zero background polling)
    bag_loaded: bool,
    bag_dirty: bool,
    bag_in_flight: bool,
    bag_failed: bool,
    bag_gen: u64,
    bag_used: i64,
    bag_slots: i64,
    bag_total: u32,
    bag_search: String,
    bag_items: Vec<CockpitVaultItem>,
    bag_error: Option<String>,

    // On-demand Vault Bank (zero background polling; cached preview before loaded)
    bank_live_loaded: bool,
    bank_dirty: bool,
    bank_in_flight: bool,
    bank_failed: bool,
    bank_gen: u64,
    bank_used: i64,
    bank_slots: i64,
    bank_total: u32,
    bank_as_of: Option<u64>,
    bank_search: String,
    bank_items: Vec<CockpitVaultItem>,
    bank_error: Option<String>,
    bank_preview_loaded: bool,
    bank_preview_in_flight: bool,
    bank_preview: Option<GearFile>,
    bank_preview_cache_key: Option<(bool, u64, String)>,
    bank_preview_cached_items: Vec<CockpitVaultItem>,
    bank_preview_cached_total: u32,
    bank_preview_cached_as_of: Option<u64>,

    // Equipped strip & Vault mutations / Save Loadout
    bag_equipped: Vec<CockpitEquippedSlot>,
    bag_equipped_at_ms: u64,
    vault_busy: bool,
    saving_loadout: bool,
    loadout_save_seq: u64,
    pending_loadout_overwrite: Option<CockpitLoadoutOverwrite>,

    // Explicit manual refresh indicator
    manual_refresh: ManualRefresh,

    // Session login / relogin guard
    login_in_flight: bool,
    last_login_error: Option<String>,

    // Last requested join target (so Streamer Mode can mask its room suffix in outcome text)
    last_join_target: Option<String>,

    // Inline feedback message
    outcome: Option<StoredOutcome>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            visible: true,
            pane: CockpitPane::Overview,
            layout: CockpitLayout::Narrow,
            vault_tab: CockpitVaultTab::DropsQuests,
            last_streamer: false,
            session_was_in_game: false,
            session_username: None,
            session_gen: 0,
            chat_read_cursor: 0,
            chat_cursor_initialized: false,
            fast: None,
            fast_at: None,
            fast_in_flight: false,
            fast_gen: 0,
            monsters: Vec::new(),
            combat_loaded: false,
            combat_at: None,
            combat_in_flight: false,
            combat_gen: 0,
            skills: Vec::new(),
            skills_class: None,
            skills_loaded: false,
            skills_attempted_at: None,
            skills_gen: 0,
            cells: Vec::new(),
            cells_map: None,
            cells_attempted_at: None,
            cells_gen: 0,
            quests: Vec::new(),
            quests_loaded: false,
            quests_at: None,
            quests_in_flight: false,
            quests_gen: 0,
            loadouts: Vec::new(),
            loadouts_loaded: false,
            loadouts_at: None,
            loadouts_in_flight: false,
            loadouts_gen: 0,
            equipping: false,
            bag_loaded: false,
            bag_dirty: false,
            bag_in_flight: false,
            bag_failed: false,
            bag_gen: 0,
            bag_used: 0,
            bag_slots: 0,
            bag_total: 0,
            bag_search: String::new(),
            bag_items: Vec::new(),
            bag_error: None,
            bank_live_loaded: false,
            bank_dirty: false,
            bank_in_flight: false,
            bank_failed: false,
            bank_gen: 0,
            bank_used: 0,
            bank_slots: 0,
            bank_total: 0,
            bank_as_of: None,
            bank_search: String::new(),
            bank_items: Vec::new(),
            bank_error: None,
            bank_preview_loaded: false,
            bank_preview_in_flight: false,
            bank_preview: None,
            bank_preview_cache_key: None,
            bank_preview_cached_items: Vec::new(),
            bank_preview_cached_total: 0,
            bank_preview_cached_as_of: None,
            bag_equipped: Vec::new(),
            bag_equipped_at_ms: 0,
            vault_busy: false,
            saving_loadout: false,
            loadout_save_seq: 0,
            pending_loadout_overwrite: None,
            manual_refresh: ManualRefresh::default(),
            login_in_flight: false,
            last_login_error: None,
            last_join_target: None,
            outcome: None,
        }
    }
}

impl State {
    fn clear_session_caches(&mut self) {
        self.session_gen = self.session_gen.wrapping_add(1);
        self.vault_tab = CockpitVaultTab::DropsQuests;
        self.fast = None;
        self.fast_at = None;
        self.fast_gen = self.fast_gen.wrapping_add(1);
        self.monsters.clear();
        self.combat_loaded = false;
        self.combat_at = None;
        self.combat_gen = self.combat_gen.wrapping_add(1);
        self.skills.clear();
        self.skills_class = None;
        self.skills_loaded = false;
        self.skills_attempted_at = None;
        self.skills_gen = self.skills_gen.wrapping_add(1);
        self.cells.clear();
        self.cells_map = None;
        self.cells_attempted_at = None;
        self.cells_gen = self.cells_gen.wrapping_add(1);
        self.quests.clear();
        self.quests_loaded = false;
        self.quests_at = None;
        self.quests_gen = self.quests_gen.wrapping_add(1);
        self.loadouts.clear();
        self.loadouts_loaded = false;
        self.loadouts_at = None;
        self.loadouts_gen = self.loadouts_gen.wrapping_add(1);
        self.bag_loaded = false;
        self.bag_dirty = false;
        self.bag_failed = false;
        self.bag_gen = self.bag_gen.wrapping_add(1);
        self.bag_used = 0;
        self.bag_slots = 0;
        self.bag_total = 0;
        self.bag_search.clear();
        self.bag_items.clear();
        self.bag_error = None;
        self.bank_live_loaded = false;
        self.bank_dirty = false;
        self.bank_failed = false;
        self.bank_gen = self.bank_gen.wrapping_add(1);
        self.bank_used = 0;
        self.bank_slots = 0;
        self.bank_total = 0;
        self.bank_as_of = None;
        self.bank_search.clear();
        self.bank_items.clear();
        self.bank_error = None;
        self.bank_preview_loaded = false;
        self.bank_preview = None;
        self.bank_preview_cache_key = None;
        self.bank_preview_cached_items.clear();
        self.bank_preview_cached_total = 0;
        self.bank_preview_cached_as_of = None;
        self.bag_equipped.clear();
        self.bag_equipped_at_ms = 0;
        self.pending_loadout_overwrite = None;
        self.manual_refresh.clear();
    }

    fn invalidate_fast(&mut self) {
        self.fast_at = None;
        self.fast_gen = self.fast_gen.wrapping_add(1);
    }

    fn invalidate_combat(&mut self) {
        self.combat_at = None;
        self.combat_gen = self.combat_gen.wrapping_add(1);
    }

    fn invalidate_skills(&mut self) {
        self.skills_class = None;
        self.skills_loaded = false;
        self.skills_attempted_at = None;
        self.skills_gen = self.skills_gen.wrapping_add(1);
    }

    fn invalidate_cells(&mut self) {
        self.cells_map = None;
        self.cells_attempted_at = None;
        self.cells_gen = self.cells_gen.wrapping_add(1);
    }

    fn invalidate_quests(&mut self) {
        self.quests_at = None;
        self.quests_gen = self.quests_gen.wrapping_add(1);
    }

    fn invalidate_loadouts(&mut self) {
        self.loadouts_at = None;
        self.loadouts_gen = self.loadouts_gen.wrapping_add(1);
    }

    fn mark_bag_dirty(&mut self) {
        self.bag_dirty = true;
        self.bag_failed = false;
        self.bag_gen = self.bag_gen.wrapping_add(1);
    }

    fn mark_bank_dirty(&mut self) {
        self.bank_dirty = true;
        self.bank_failed = false;
        self.bank_gen = self.bank_gen.wrapping_add(1);
    }

    fn effective_vault_tab(&self) -> CockpitVaultTab {
        if self.layout == CockpitLayout::Wide && self.vault_tab == CockpitVaultTab::Options {
            CockpitVaultTab::DropsQuests
        } else {
            self.vault_tab
        }
    }

    fn combat_pane_active(&self) -> bool {
        self.layout == CockpitLayout::Wide || self.pane == CockpitPane::Combat
    }

    /// Map cell names back the Quick Move Jump dropdown, shown on Wide (left column) and Narrow
    /// `Overview` (as well as `Combat`).
    fn cells_pane_active(&self) -> bool {
        self.combat_pane_active() || self.pane == CockpitPane::Overview
    }

    /// Active Quests Tier-2 poll runs only while `Drops & Quests` sub-view is open.
    fn vault_pane_active(&self) -> bool {
        self.pane == CockpitPane::Vault && self.effective_vault_tab() == CockpitVaultTab::DropsQuests
    }

    fn bag_view_active(&self) -> bool {
        self.pane == CockpitPane::Vault && self.effective_vault_tab() == CockpitVaultTab::Bag
    }

    fn bank_view_active(&self) -> bool {
        self.pane == CockpitPane::Vault && self.effective_vault_tab() == CockpitVaultTab::Bank
    }

    fn options_pane_active(&self) -> bool {
        (self.layout == CockpitLayout::Wide && self.pane == CockpitPane::Options)
            || (self.layout == CockpitLayout::Narrow
                && self.pane == CockpitPane::Vault
                && self.vault_tab == CockpitVaultTab::Options)
    }

    fn set_outcome(&mut self, area: CockpitOutcomeArea, text: impl Into<String>, tint: CockpitTone) {
        self.outcome = Some(StoredOutcome {
            outcome: CockpitOutcome {
                area,
                text: text.into(),
                tint,
            },
            at: Instant::now(),
        });
    }
}

static STATE: PerTab<State> = PerTab::new();

/// RAII guard created before spawning a worker thread and moved into the closure so both normal
/// completion and thread-spawn failure clear the flag(s).
struct FlagGuard {
    state: Shared<State>,
    clear: fn(&mut State),
}

impl FlagGuard {
    fn new(state: Shared<State>, clear: fn(&mut State)) -> Self {
        Self { state, clear }
    }
}

impl Drop for FlagGuard {
    fn drop(&mut self) {
        (self.clear)(&mut lock(&self.state));
    }
}

/// Which background refreshes should launch right now, with the captured generations they must
/// still match when committing results.
#[derive(Default)]
struct DueRefreshes {
    session_gen: u64,
    fast: Option<u64>,
    combat: Option<CombatRefreshPlan>,
    quests: Option<u64>,
    options: Option<u64>,
    bag: Option<(u64, String)>,
    bank: Option<(u64, String)>,
    bank_preview: Option<String>,
}

struct CombatRefreshPlan {
    monsters: Option<u64>,
    skills: Option<u64>,
    cells: Option<u64>,
}

/// Whether this tab/process runs the Flashless wire-protocol host (including standalone
/// `--headless --backend=protocol` without a shell).
fn is_lite_backend() -> bool {
    crate::turu::is_protocol_tab()
        || (crate::turu::headless() && crate::turu::headless_backend() == crate::turu::HeadlessBackend::Protocol)
}

/// Whether this tab is currently hidden from view.
///
/// On Ruffle tabs (and standalone windowless Protocol runs such as `turu-headless`),
/// `bot.state.hidden_tab` tracks visibility. On shell-hosted Protocol tabs, `ClientScreen` /
/// Android slots keep `hidden_tab = true` because there is no Flash player to throttle, so
/// visibility is tracked via `turu::tab_shown()` instead.
fn is_tab_hidden(protocol: bool, state_hidden_tab: bool) -> bool {
    if protocol && crate::turu::shell_tab() {
        !crate::turu::tab_shown()
    } else {
        state_hidden_tab
    }
}

/// Status line and tone for pre-session (`LoggedOut`) and `Disconnected` stages, honoring
/// auto-relogin retry backoff (`waiting_retry`) on both initial logins and post-session drops.
fn offline_stage_status(
    stage: CockpitStage,
    waiting_retry: bool,
    protocol: bool,
    has_login: bool,
) -> (String, CockpitTone) {
    match stage {
        CockpitStage::Disconnected => {
            if waiting_retry {
                ("Disconnected · retrying relogin…".to_owned(), CockpitTone::Warning)
            } else {
                ("Disconnected".to_owned(), CockpitTone::Danger)
            }
        }
        CockpitStage::LoggedOut => {
            if waiting_retry {
                ("Retrying login…".to_owned(), CockpitTone::Warning)
            } else {
                let text = if protocol {
                    "Logged out"
                } else if has_login {
                    "Not logged in"
                } else {
                    "At the login screen"
                };
                (text.to_owned(), CockpitTone::Muted)
            }
        }
        _ => (String::new(), CockpitTone::Muted),
    }
}

/// Reads the live cockpit view and triggers any due adaptive background refreshes when visible.
pub fn view(bot: &Arc<Bot>) -> HeadlessCockpitView {
    view_inner(bot, true)
}

/// Reads the cached cockpit view without mutating read cursors or triggering background refreshes
/// (non-active Grid View tiles and pure snapshot tests).
pub fn view_passive(bot: &Arc<Bot>) -> HeadlessCockpitView {
    view_inner(bot, false)
}

fn view_inner(bot: &Arc<Bot>, allow_poll: bool) -> HeadlessCockpitView {
    let protocol = is_lite_backend();
    let backend = if protocol {
        CockpitBackend::Lite
    } else {
        CockpitBackend::Standard
    };
    let opts = bot.opts();
    let streamer = opts.streamer_mode;
    let raw_title = crate::turu::tab_label(bot);
    let title = if raw_title.is_empty() {
        if protocol {
            "No Flash".to_owned()
        } else {
            "Hidden Game".to_owned()
        }
    } else {
        raw_title
    };

    // Snapshot Tier-0 bot state under one short lock.
    let (
        game_loaded,
        in_game,
        ever_in_game,
        player_dead,
        state_hidden_tab,
        game_bank_loaded,
        game_bank_loaded_at,
        username,
        cached_map,
        drops_raw,
        stats_copy,
        gameplay_rates,
        class_rank_cached,
    ) = {
        let s = bot.state.lock();
        let refused = &s.refused_drops;
        let mut drops: Vec<CockpitDrop> = s
            .drops
            .values()
            .map(|d| CockpitDrop {
                id: d.id,
                name: d.name.trim().to_owned(),
                quantity: d.quantity,
                coins: d.coins,
                refused: refused.contains_key(&d.id),
            })
            .collect();
        drops.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        let g = &s.stats.gameplay;
        let has_rates = g.session_time >= Duration::from_secs(5);
        let rates = has_rates.then(|| {
            (
                bot_stats::format_number(g.kills_per_minute * 60.0, 1),
                bot_stats::format_number(g.gold_per_hour as f64, 0),
                bot_stats::format_number(g.experience_per_hour as f64, 0),
            )
        });
        let stats_copy = (
            s.stats.kills,
            s.stats.deaths,
            s.stats.drops,
            s.stats.quests_accepted,
            s.stats.quests_completed,
            s.stats.relogins,
        );
        (
            s.game_loaded,
            s.in_game,
            s.ever_in_game,
            s.player_dead,
            s.hidden_tab,
            s.bank_loaded,
            s.bank_loaded_at,
            s.username.clone(),
            s.map_name.clone().filter(|_| s.in_game),
            drops,
            stats_copy,
            rates,
            g.current_class_rank,
        )
    };

    let login_name = servers::login_name(bot);
    let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
    let scripts_view = super::scripts::view(bot);
    let auto_view = super::auto::view(bot);
    let run_clock = format_hms(super::stats::script_time(bot));
    let waits = crate::turu::waits_for(bot).map(str::to_owned);
    let has_login = bot.servers.has_login_info();
    let has_host = bot.flash.has_host();
    let (live_gear_present, live_gear_saved_at, live_gear_worn) = bot.gear.with_last(|g| match g {
        Some(gear) => (true, gear.saved_at, equipped_from_gear(gear)),
        None => (false, 0, Vec::new()),
    });
    let gear_class = live_gear_worn
        .iter()
        .find(|s| s.slot == "Class")
        .map(|s| s.name.clone());

    let chat_available = bot.flash.player_packets();
    let chat_end = bot.chat.end();
    let chat_from = chat_end.saturating_sub(MAX_CHAT_LINES as u64);
    let chat_since = bot.chat.since(chat_from, MAX_CHAT_LINES);

    // Read & update per-tab cockpit cache under one short lock, then drop before spawning.
    let shared = STATE.of(bot);
    let (
        pane,
        layout,
        vault_tab,
        login_in_flight,
        last_login_error,
        refreshing,
        raw_outcome,
        last_join_target,
        fast,
        combat_loaded,
        monsters_cached,
        skills_cached,
        cells_cached,
        quests_cached,
        quests_loaded,
        equipped_class,
        loadouts_cached,
        loadouts_loaded,
        equipping,
        vault_busy,
        bag_loaded,
        bag_loading,
        bag_used,
        bag_slots,
        bag_total,
        bag_search,
        bag_items,
        bag_error,
        bank_live_loaded,
        bank_loading,
        bank_used,
        bank_slots,
        bank_total,
        bank_as_of,
        bank_search,
        bank_items,
        bank_error,
        bank_preview_cached,
        need_live_bank_preview,
        bag_equipped,
        bag_equipped_at_ms,
        saving_loadout,
        loadout_save_seq,
        pending_loadout_overwrite,
        unread_chat,
        due,
    ) = {
        let mut st = lock(&shared);
        let session_changed =
            st.session_was_in_game != in_game || (in_game && username.is_some() && st.session_username != username);
        if session_changed {
            st.clear_session_caches();
            st.session_was_in_game = in_game;
            st.session_username = if in_game { username.clone() } else { None };
        }
        if in_game {
            st.last_login_error = None;
        }
        if streamer && !st.last_streamer {
            st.pending_loadout_overwrite = None;
            if !st.bag_search.is_empty() {
                st.bag_search.clear();
                st.mark_bag_dirty();
            }
            if !st.bank_search.is_empty() {
                st.bank_search.clear();
                st.bank_preview_cache_key = None;
                if game_bank_loaded {
                    st.mark_bank_dirty();
                }
            }
        }
        st.last_streamer = streamer;

        let cockpit_active = protocol || opts.headless_mode;
        let actively_visible = allow_poll && cockpit_active && st.visible && !tab_hidden;
        let unread_chat = if actively_visible {
            if !st.chat_cursor_initialized || st.pane == CockpitPane::Chat {
                st.chat_read_cursor = chat_end;
                st.chat_cursor_initialized = true;
            } else if st.chat_read_cursor > chat_end {
                st.chat_read_cursor = chat_end;
            }
            u32::try_from(chat_end.saturating_sub(st.chat_read_cursor)).unwrap_or(u32::MAX)
        } else if st.chat_cursor_initialized {
            let cursor = st.chat_read_cursor.min(chat_end);
            u32::try_from(chat_end.saturating_sub(cursor)).unwrap_or(u32::MAX)
        } else {
            u32::try_from(chat_end).unwrap_or(u32::MAX)
        };

        // Expire stale inline outcomes cleanly.
        if st.outcome.as_ref().is_some_and(|o| o.at.elapsed() >= OUTCOME_TTL) {
            st.outcome = None;
        }

        // Decide due background refreshes (zero work when hidden, passive, logged out, or no host).
        let mut due = DueRefreshes {
            session_gen: st.session_gen,
            ..DueRefreshes::default()
        };
        if actively_visible && in_game && has_host {
            let now = Instant::now();
            if !st.fast_in_flight
                && st
                    .fast_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= FAST_POLL_EVERY)
            {
                st.fast_in_flight = true;
                due.fast = Some(st.fast_gen);
            }
            let combat_active = st.combat_pane_active();
            let cells_active = st.cells_pane_active();
            if (combat_active || cells_active) && !st.combat_in_flight {
                let monsters_due = combat_active
                    && st
                        .combat_at
                        .is_none_or(|t| now.saturating_duration_since(t) >= COMBAT_POLL_EVERY);
                let current_class = gear_class.as_deref();
                let skills_retry_ready = st
                    .skills_attempted_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= COMBAT_POLL_EVERY);
                let skills_needed = combat_active
                    && (!st.skills_loaded || (current_class.is_some() && st.skills_class.as_deref() != current_class));
                let skills_due = skills_needed && skills_retry_ready;

                let current_bare_map = st
                    .fast
                    .as_ref()
                    .map(|f| f.map.as_str())
                    .filter(|m| !m.is_empty())
                    .or(cached_map.as_deref())
                    .map(bare_map_name)
                    .filter(|m| !m.is_empty());
                let cells_retry_ready = st
                    .cells_attempted_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= COMBAT_POLL_EVERY);
                let cells_needed = cells_active && current_bare_map.is_some_and(|m| st.cells_map.as_deref() != Some(m));
                let cells_due = cells_needed && cells_retry_ready;

                if monsters_due || skills_due || cells_due {
                    st.combat_in_flight = true;
                    if skills_due {
                        st.skills_attempted_at = Some(now);
                    }
                    if cells_due {
                        st.cells_attempted_at = Some(now);
                    }
                    due.combat = Some(CombatRefreshPlan {
                        monsters: monsters_due.then_some(st.combat_gen),
                        skills: skills_due.then_some(st.skills_gen),
                        cells: cells_due.then_some(st.cells_gen),
                    });
                }
            }
            if st.vault_pane_active()
                && !st.quests_in_flight
                && st
                    .quests_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= VAULT_POLL_EVERY)
            {
                st.quests_in_flight = true;
                due.quests = Some(st.quests_gen);
            }
            if st.options_pane_active()
                && !st.loadouts_in_flight
                && st
                    .loadouts_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= OPTIONS_POLL_EVERY)
            {
                st.loadouts_in_flight = true;
                due.options = Some(st.loadouts_gen);
            }
            // On-demand Vault Bag read (zero timer polling: runs only on first open or after a mutation).
            if st.bag_view_active() && !st.bag_in_flight && ((!st.bag_loaded && !st.bag_failed) || st.bag_dirty) {
                st.bag_in_flight = true;
                st.bag_dirty = false;
                due.bag = Some((st.bag_gen, st.bag_search.clone()));
            }
            // On-demand Vault Bank read (only if the bank was already loaded this session; never auto-loads).
            if st.bank_view_active()
                && game_bank_loaded
                && !st.bank_in_flight
                && ((!st.bank_live_loaded && !st.bank_failed) || st.bank_dirty)
            {
                st.bank_in_flight = true;
                st.bank_dirty = false;
                due.bank = Some((st.bank_gen, st.bank_search.clone()));
            }
        }
        // Unloaded bank cached wearables preview (reads disk cache once off-thread, zero Flash calls).
        if actively_visible
            && in_game
            && st.bank_view_active()
            && !game_bank_loaded
            && !live_gear_present
            && !st.bank_preview_loaded
            && !st.bank_preview_in_flight
            && let Some(ref user) = username
            && !user.trim().is_empty()
        {
            st.bank_preview_in_flight = true;
            due.bank_preview = Some(user.clone());
        }

        // Compute or reuse cached bank preview ONLY when the Bank sub-view is open and unloaded.
        let mut need_live_bank_preview: Option<String> = None;
        let bank_preview_cached: (Vec<CockpitVaultItem>, u32, Option<u64>) =
            if !game_bank_loaded && st.bank_view_active() {
                if live_gear_present {
                    let desired = Some((true, live_gear_saved_at, st.bank_search.clone()));
                    if st.bank_preview_cache_key == desired {
                        (
                            st.bank_preview_cached_items.clone(),
                            st.bank_preview_cached_total,
                            st.bank_preview_cached_as_of,
                        )
                    } else {
                        need_live_bank_preview = Some(st.bank_search.clone());
                        (Vec::new(), 0, None)
                    }
                } else if let Some(ref file) = st.bank_preview {
                    let desired = Some((false, file.saved_at, st.bank_search.clone()));
                    if st.bank_preview_cache_key != desired {
                        let (items, total, as_of) = cached_bank_preview(file, &st.bank_search);
                        st.bank_preview_cache_key = desired;
                        st.bank_preview_cached_items = items;
                        st.bank_preview_cached_total = total;
                        st.bank_preview_cached_as_of = as_of;
                    }
                    (
                        st.bank_preview_cached_items.clone(),
                        st.bank_preview_cached_total,
                        st.bank_preview_cached_as_of,
                    )
                } else {
                    (Vec::new(), 0, None)
                }
            } else {
                (Vec::new(), 0, None)
            };

        let refreshing = st.manual_refresh.any();
        let raw_outcome = st.outcome.as_ref().map(|o| o.outcome.clone());
        let last_join_target = st.last_join_target.clone();
        let vault_tab = st.effective_vault_tab();

        (
            st.pane,
            st.layout,
            vault_tab,
            st.login_in_flight,
            st.last_login_error.clone(),
            refreshing,
            raw_outcome,
            last_join_target,
            st.fast.clone(),
            st.combat_loaded,
            st.monsters.clone(),
            st.skills.clone(),
            st.cells.clone(),
            st.quests.clone(),
            st.quests_loaded,
            gear_class,
            st.loadouts.clone(),
            st.loadouts_loaded,
            st.equipping,
            st.vault_busy,
            st.bag_loaded,
            st.bag_in_flight,
            st.bag_used,
            st.bag_slots,
            st.bag_total,
            st.bag_search.clone(),
            st.bag_items.clone(),
            st.bag_error.clone(),
            st.bank_live_loaded,
            st.bank_in_flight,
            st.bank_used,
            st.bank_slots,
            st.bank_total,
            st.bank_as_of,
            st.bank_search.clone(),
            st.bank_items.clone(),
            st.bank_error.clone(),
            bank_preview_cached,
            need_live_bank_preview,
            st.bag_equipped.clone(),
            st.bag_equipped_at_ms,
            st.saving_loadout,
            st.loadout_save_seq,
            st.pending_loadout_overwrite.clone(),
            unread_chat,
            due,
        )
    };

    // Recompute live-gear bank preview outside `lock(&shared)` so we never nest `bot.gear` under it.
    let bank_preview_cached = if let Some(search_q) = need_live_bank_preview {
        let computed = bot
            .gear
            .with_last(|g| g.map(|gear| (gear.saved_at, cached_bank_preview(gear, &search_q))));
        if let Some((saved_at, (items, total, as_of))) = computed {
            let mut st = lock(&shared);
            if st.bank_search == search_q {
                st.bank_preview_cache_key = Some((true, saved_at, search_q));
                st.bank_preview_cached_items = items.clone();
                st.bank_preview_cached_total = total;
                st.bank_preview_cached_as_of = as_of;
            }
            (items, total, as_of)
        } else {
            (Vec::new(), 0, None)
        }
    } else {
        bank_preview_cached
    };

    // Build the compact Equipped strip before `vitals` and `options` so newly equipped classes
    // show immediately without waiting up to 5 s for `bot.gear` to refresh.
    let equipped = if live_gear_present
        && !live_gear_worn.is_empty()
        && (bag_equipped.is_empty() || live_gear_saved_at > bag_equipped_at_ms)
    {
        live_gear_worn
    } else if !bag_equipped.is_empty() {
        bag_equipped
    } else {
        live_gear_worn
    };
    let equipped_class = equipped
        .iter()
        .find(|s| s.slot == "Class")
        .map(|s| s.name.clone())
        .or(equipped_class);

    // Spawn due refreshes outside the lock.
    spawn_due_refreshes(bot, &shared, due);

    // Streamer Mode text scrubber (masks username, saved login name, and active/joined room numbers).
    let raw_map_str = fast
        .as_ref()
        .map(|f| f.map.as_str())
        .filter(|m| !m.is_empty())
        .or(cached_map.as_deref())
        .unwrap_or_default();
    let names_to_mask: Vec<&str> = [username.as_deref(), login_name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    let mut rooms_to_mask: Vec<&str> = [Some(raw_map_str), last_join_target.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|m| mask_map(m, true) != *m)
        .collect();
    // Longest first so `"battleon-12345"` is scrubbed before `"battleon-1"`.
    rooms_to_mask.sort_by_key(|r| std::cmp::Reverse(r.len()));
    rooms_to_mask.dedup();
    let mask_text = |text: &str| -> String {
        if !streamer {
            return text.to_owned();
        }
        let mut out = text.to_owned();
        for name in &names_to_mask {
            out = super::replace_word(&out, name, &title);
        }
        for room_map in &rooms_to_mask {
            let bare = mask_map(room_map, true);
            out = replace_token_ascii_case(&out, room_map, &bare);
        }
        out
    };

    // Packet-driven log tail (Tier 0, capped per line to keep SSE hashing cheap).
    let (raw_logs, _) = bot.logs.script.tail(MAX_LOG_LINES);
    let logs: Vec<CockpitLogLine> = raw_logs
        .into_iter()
        .map(|(seq, line)| {
            let masked = truncate_chars(&mask_text(&line.text), MAX_LOG_LINE_CHARS);
            let is_error = masked.contains("Error:") || masked.contains("[Error]") || masked.starts_with("Failed");
            CockpitLogLine {
                seq,
                time: line.time.format("%H:%M:%S").to_string(),
                text: masked,
                is_error,
            }
        })
        .collect();

    let chat_lines = format_chat_lines(&chat_since.lines, streamer, &names_to_mask, &rooms_to_mask, &title);

    let outcome = raw_outcome.map(|o| CockpitOutcome {
        area: o.area,
        text: mask_text(&o.text),
        tint: o.tint,
    });

    let waiting_retry = bot.servers.is_waiting_to_retry();
    let relogging =
        ((bot.servers.is_relogging() || bot.servers.is_auto_relogging()) && !waiting_retry) || login_in_flight;

    let stage = if relogging {
        CockpitStage::LoggingIn
    } else if !game_loaded {
        CockpitStage::Starting
    } else if !in_game {
        if ever_in_game {
            CockpitStage::Disconnected
        } else {
            CockpitStage::LoggedOut
        }
    } else if player_dead || fast.as_ref().is_some_and(|f| f.state == BotState::Dead) {
        CockpitStage::Dead
    } else if fast.as_ref().is_some_and(|f| f.state == BotState::Loading) {
        CockpitStage::Loading
    } else {
        CockpitStage::InGame
    };

    let display_map = mask_map(raw_map_str, streamer);
    let where_suffix = if display_map.is_empty() {
        String::new()
    } else {
        format!(" · {display_map}")
    };

    let script_stem = bot
        .scripts
        .loaded()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));

    let (status_text, status_tint) = if let Some(why) = waits.as_deref() {
        (format!("Waiting for you: {why}"), CockpitTone::Warning)
    } else {
        match stage {
            CockpitStage::LoggingIn => ("Logging in…".to_owned(), CockpitTone::Warning),
            CockpitStage::Starting => ("Starting…".to_owned(), CockpitTone::Muted),
            CockpitStage::Disconnected | CockpitStage::LoggedOut => {
                offline_stage_status(stage, waiting_retry, protocol, has_login)
            }
            CockpitStage::Dead => ("Dead".to_owned(), CockpitTone::Danger),
            CockpitStage::Loading => ("Loading map…".to_owned(), CockpitTone::Muted),
            CockpitStage::InGame => {
                if scripts_view.status == ScriptState::Paused {
                    (
                        script_stem
                            .as_deref()
                            .map_or_else(|| "Paused".to_owned(), |s| format!("Paused · {s}")),
                        CockpitTone::Warning,
                    )
                } else if scripts_view.status.is_active() {
                    let run = script_stem
                        .as_deref()
                        .map_or_else(|| "Running script".to_owned(), |s| format!("Running {s}"));
                    (format!("{run}{where_suffix}"), CockpitTone::Success)
                } else if auto_view.running {
                    let run = auto_view
                        .running_mode
                        .as_deref()
                        .map_or_else(|| "Auto running".to_owned(), |m| format!("Auto {m}"));
                    (format!("{run}{where_suffix}"), CockpitTone::Success)
                } else if bot.scripts.is_snippet_running() {
                    (format!("Running snippet{where_suffix}"), CockpitTone::Success)
                } else if scripts_view.status == ScriptState::Error {
                    (
                        script_stem
                            .as_deref()
                            .map_or_else(|| "Script error".to_owned(), |s| format!("Script error · {s}")),
                        CockpitTone::Danger,
                    )
                } else {
                    (
                        if display_map.is_empty() {
                            "In game".to_owned()
                        } else {
                            format!("In {display_map}")
                        },
                        CockpitTone::Muted,
                    )
                }
            }
        }
    };

    let error_banner = if scripts_view.status == ScriptState::Error {
        scripts_view
            .error
            .as_ref()
            .map(|e| truncate_single_line(&mask_text(&e.first_line), MAX_DETAIL_CHARS))
    } else if !in_game {
        last_login_error
            .as_deref()
            .map(|e| truncate_single_line(&mask_text(e), MAX_DETAIL_CHARS))
    } else {
        None
    };

    let last_log_line = logs
        .last()
        .map(|l| truncate_single_line(&l.text, MAX_DETAIL_CHARS))
        .filter(|s| !s.is_empty());

    let relogin_server = preferred_relogin_server(bot, &opts).unwrap_or_default();

    let vitals = in_game.then(|| {
        let f = fast.as_ref();
        let server = f
            .map(|f| f.server.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| bot.servers.last_name());
        CockpitVitals {
            hp: f.map_or(0, |f| f.hp),
            hp_max: f.map_or(0, |f| f.hp_max),
            mp: f.map_or(0, |f| f.mp),
            mp_max: f.map_or(0, |f| f.mp_max),
            in_combat: f.is_some_and(|f| f.in_combat),
            level: f.map_or(0, |f| f.level),
            gold: (!streamer).then(|| f.map_or(0, |f| f.gold)),
            coins: (!streamer).then(|| f.map_or(0, |f| f.coins)),
            xp: f.map_or(0, |f| f.xp),
            class_name: equipped_class.clone(),
            class_rank: class_rank_cached,
            server,
            map: display_map.clone(),
            cell: f.map_or_else(String::new, |f| f.cell.clone()),
            pad: f.map_or_else(String::new, |f| f.pad.clone()),
            target: f.and_then(|f| f.target.clone()),
            pending_drops_count: u32::try_from(drops_raw.len()).unwrap_or(u32::MAX),
            active_quests_count: u32::try_from(quests_cached.len()).unwrap_or(u32::MAX),
            unread_chat_count: unread_chat,
        }
    });

    let last_run_text = scripts_view.last_run.as_ref().map(|r| {
        let dur = format_short_duration(r.ran_secs);
        if r.finished {
            format!("Finished · ran {dur}")
        } else if scripts_view.status == ScriptState::Error {
            format!("Stopped with an error · ran {dur}")
        } else {
            format!("Stopped · ran {dur}")
        }
    });

    let script = CockpitScript {
        name: scripts_view.script.as_ref().map(|s| s.name.clone()),
        path: (!streamer)
            .then(|| scripts_view.script.as_ref().map(|s| s.path.clone()))
            .flatten(),
        status: scripts_view.status,
        state_text: scripts_view.state.to_owned(),
        elapsed_secs: scripts_view.elapsed_secs,
        last_run_text,
        last_log_stale: scripts_view.last_log.as_ref().is_some_and(|l| l.stale),
        start: scripts_view.controls.start,
        stop: scripts_view.controls.stop,
        pause: scripts_view.controls.pause,
        paused: scripts_view.controls.paused,
        force_stop: scripts_view.controls.force_stop,
        scheduler_running: bot.scheduler.is_running(),
    };

    let auto = CockpitAuto {
        running: auto_view.running,
        mode: auto_view.running_mode,
        start: auto_view.start,
        stop: auto_view.stop,
    };

    let (kills, deaths, drops_total, quests_accepted, quests_completed, relogins) = stats_copy;
    let unit = RateUnit::Hour.label();
    let telemetry = CockpitTelemetry {
        run_clock,
        kills,
        deaths,
        drops: drops_total,
        quests_accepted,
        quests_completed,
        relogins,
        kills_per_hour: gameplay_rates.as_ref().map(|(k, _, _)| format!("{k}{unit}")),
        gold_per_hour: (!streamer)
            .then(|| gameplay_rates.as_ref().map(|(_, g, _)| format!("{g}{unit}")))
            .flatten(),
        xp_per_hour: gameplay_rates.as_ref().map(|(_, _, x)| format!("{x}{unit}")),
    };

    let combat = CockpitCombat {
        loaded: combat_loaded,
        monsters: monsters_cached,
        skills: skills_cached,
        cells: cells_cached,
        pads: PADS.iter().map(|&p| p.to_owned()).collect(),
    };

    let script_running_name = if bot.scripts.is_running() {
        Some(
            bot.scripts
                .loaded()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "the script".into()),
        )
    } else if bot.scheduler.is_running() {
        Some("the playlist".into())
    } else {
        None
    };

    let options = CockpitOptions {
        toggles: daily_options(&opts),
        public_rooms_warning: CockpitWarning {
            title: PUBLIC_ROOMS.title.to_owned(),
            text: PUBLIC_ROOMS.text.to_owned(),
            confirm: PUBLIC_ROOMS.confirm.to_owned(),
            cancel: PUBLIC_ROOMS.cancel.to_owned(),
        },
        equipped_class,
        loadouts: loadouts_cached,
        loadouts_loaded,
        equipping,
        script_running_name,
    };

    // Bank rows: live `reads::inventory` when loaded this session; otherwise cached bank wearables
    // preview (computed and cached only when viewing the Bank sub-tab) with zero Flash calls.
    let (bank_loaded_view, bank_as_of_view, bank_items_view, bank_total_view) = if game_bank_loaded {
        (
            bank_live_loaded,
            bank_as_of.or(game_bank_loaded_at),
            bank_items,
            bank_total,
        )
    } else {
        let (preview_items, preview_total, preview_as_of) = bank_preview_cached;
        (false, preview_as_of, preview_items, preview_total)
    };
    let bank_as_of_text = bank_as_of_view.filter(|&ms| ms > 0).map(super::army_client::ago);
    let pending_loadout_overwrite = pending_loadout_overwrite.map(|mut ow| {
        ow.name = mask_text(&ow.name);
        ow
    });

    let vault_view = CockpitVault {
        drops: drops_raw,
        quests: quests_cached,
        quests_loaded,
        tab: vault_tab,
        busy: vault_busy || equipping,
        bag_loaded,
        bag_loading,
        bag_used,
        bag_slots,
        bag_total,
        bag_search: mask_text(&bag_search),
        bag_items,
        bag_error: bag_error.as_deref().map(mask_text),
        bank_loaded: bank_loaded_view,
        bank_loading,
        bank_used,
        bank_slots,
        bank_total: bank_total_view,
        bank_as_of: bank_as_of_view,
        bank_as_of_text,
        bank_search: mask_text(&bank_search),
        bank_items: bank_items_view,
        bank_error: bank_error.as_deref().map(mask_text),
        equipped,
        saving_loadout,
        loadout_save_seq,
        pending_loadout_overwrite,
    };

    // Ruffle tabs can relogin even after a hand-login (Flash keeps loginInfo); Protocol needs
    // saved login info.
    let can_relog = in_game && !relogging && (has_login || !protocol);

    HeadlessCockpitView {
        backend,
        backend_label: if protocol {
            "No Flash".to_owned()
        } else {
            "Hidden Game".to_owned()
        },
        backend_short: if protocol {
            "No Flash".to_owned()
        } else {
            "Hidden Game".to_owned()
        },
        title,
        streamer,
        stage,
        status_text,
        status_tint,
        waits,
        error_banner,
        last_log_line,
        can_show_game: !protocol && game_loaded,
        can_log_in: game_loaded && !in_game && !relogging && has_login,
        can_relog,
        can_log_out: in_game && !relogging,
        logging_in: relogging,
        relogin_server,
        pane,
        layout,
        refreshing,
        outcome,
        vitals,
        script,
        auto,
        telemetry,
        combat,
        logs,
        chat: CockpitChat {
            available: chat_available,
            unread: unread_chat,
            lines: chat_lines,
        },
        vault: vault_view,
        options,
    }
}

/// Runs a typed cockpit action (`POST /models/headless-cockpit/do`). Returns at once; work that
/// touches the game runs on a bot thread via `spawn_action_for`.
pub fn act(bot: &Arc<Bot>, action: HeadlessCockpitAct) -> Result<(), String> {
    let shared = STATE.of(bot);
    match action {
        HeadlessCockpitAct::SetPane(req) => {
            let (in_game, state_hidden_tab, game_bank_loaded, username) = {
                let s = bot.state.lock();
                (s.in_game, s.hidden_tab, s.bank_loaded, s.username.clone())
            };
            let protocol = is_lite_backend();
            let cockpit_active = protocol || bot.opts().headless_mode;
            let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
            let has_host = bot.flash.has_host();
            let live_gear_none = bot.gear.with_last(|g| g.is_none());
            let due = {
                let mut st = lock(&shared);
                if req.layout == CockpitLayout::Narrow && req.pane == CockpitPane::Options {
                    st.pane = CockpitPane::Vault;
                    st.layout = CockpitLayout::Narrow;
                    st.vault_tab = CockpitVaultTab::Options;
                } else {
                    st.pane = req.pane;
                    st.layout = req.layout;
                }
                if req.pane == CockpitPane::Chat {
                    st.chat_read_cursor = bot.chat.end();
                    st.chat_cursor_initialized = true;
                }
                if st.combat_pane_active() && (req.pane == CockpitPane::Combat || !st.combat_loaded) {
                    st.combat_at = None;
                }
                if st.vault_pane_active() {
                    st.quests_at = None;
                }
                if st.options_pane_active() {
                    st.loadouts_at = None;
                }
                let mut due = DueRefreshes {
                    session_gen: st.session_gen,
                    ..DueRefreshes::default()
                };
                if cockpit_active && st.visible && !tab_hidden && in_game {
                    if has_host && st.bag_view_active() && !st.bag_in_flight && (!st.bag_loaded || st.bag_dirty) {
                        st.bag_failed = false;
                        st.bag_in_flight = true;
                        st.bag_dirty = false;
                        due.bag = Some((st.bag_gen, st.bag_search.clone()));
                    }
                    if has_host
                        && st.bank_view_active()
                        && game_bank_loaded
                        && !st.bank_in_flight
                        && (!st.bank_live_loaded || st.bank_dirty)
                    {
                        st.bank_failed = false;
                        st.bank_in_flight = true;
                        st.bank_dirty = false;
                        due.bank = Some((st.bank_gen, st.bank_search.clone()));
                    } else if st.bank_view_active()
                        && !game_bank_loaded
                        && live_gear_none
                        && !st.bank_preview_loaded
                        && !st.bank_preview_in_flight
                        && let Some(user) = username.filter(|u| !u.trim().is_empty())
                    {
                        st.bank_preview_in_flight = true;
                        due.bank_preview = Some(user);
                    }
                }
                due
            };
            spawn_due_refreshes(bot, &shared, due);
        }
        HeadlessCockpitAct::SetVisible { visible } => {
            lock(&shared).visible = visible;
        }
        HeadlessCockpitAct::Refresh => {
            let (in_game, state_hidden_tab, game_bank_loaded, username) = {
                let s = bot.state.lock();
                (s.in_game, s.hidden_tab, s.bank_loaded, s.username.clone())
            };
            let protocol = is_lite_backend();
            let cockpit_active = protocol || bot.opts().headless_mode;
            let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
            let has_host = bot.flash.has_host();
            let due = {
                let mut st = lock(&shared);
                st.invalidate_fast();
                st.invalidate_combat();
                st.invalidate_skills();
                st.invalidate_cells();
                st.invalidate_quests();
                st.invalidate_loadouts();
                st.mark_bag_dirty();
                st.mark_bank_dirty();
                let mut due = DueRefreshes {
                    session_gen: st.session_gen,
                    ..DueRefreshes::default()
                };
                if cockpit_active && st.visible && !tab_hidden && in_game && has_host {
                    let now = Instant::now();
                    if !st.fast_in_flight {
                        st.fast_in_flight = true;
                        st.manual_refresh.fast = true;
                        due.fast = Some(st.fast_gen);
                    }
                    let combat_active = st.combat_pane_active();
                    let cells_active = st.cells_pane_active();
                    if (combat_active || cells_active) && !st.combat_in_flight {
                        st.combat_in_flight = true;
                        st.manual_refresh.combat = true;
                        if combat_active {
                            st.skills_attempted_at = Some(now);
                        }
                        if cells_active {
                            st.cells_attempted_at = Some(now);
                        }
                        due.combat = Some(CombatRefreshPlan {
                            monsters: combat_active.then_some(st.combat_gen),
                            skills: combat_active.then_some(st.skills_gen),
                            cells: cells_active.then_some(st.cells_gen),
                        });
                    }
                    if st.vault_pane_active() && !st.quests_in_flight {
                        st.quests_in_flight = true;
                        st.manual_refresh.quests = true;
                        due.quests = Some(st.quests_gen);
                    }
                    if st.options_pane_active() && !st.loadouts_in_flight {
                        st.loadouts_in_flight = true;
                        st.manual_refresh.options = true;
                        due.options = Some(st.loadouts_gen);
                    }
                    if st.bag_view_active() && !st.bag_in_flight {
                        st.bag_in_flight = true;
                        st.bag_dirty = false;
                        st.manual_refresh.bag = true;
                        due.bag = Some((st.bag_gen, st.bag_search.clone()));
                    }
                    if st.bank_view_active() {
                        if game_bank_loaded && !st.bank_in_flight {
                            st.bank_in_flight = true;
                            st.bank_dirty = false;
                            st.manual_refresh.bank = true;
                            due.bank = Some((st.bank_gen, st.bank_search.clone()));
                        } else if !game_bank_loaded
                            && !st.bank_preview_in_flight
                            && let Some(user) = username.filter(|u| !u.trim().is_empty())
                        {
                            st.bank_preview_loaded = false;
                            st.bank_preview_in_flight = true;
                            due.bank_preview = Some(user);
                        }
                    }
                }
                due
            };
            spawn_due_refreshes(bot, &shared, due);
        }
        HeadlessCockpitAct::ClearOutcome => {
            let mut st = lock(&shared);
            st.outcome = None;
            st.pending_loadout_overwrite = None;
        }
        HeadlessCockpitAct::LogIn => start_login(bot, &shared, false)?,
        HeadlessCockpitAct::Relogin => start_login(bot, &shared, true)?,
        HeadlessCockpitAct::LogOut => {
            if !bot.state.lock().in_game {
                let err = "Not logged in".to_owned();
                lock(&shared).set_outcome(CockpitOutcomeArea::Session, err.clone(), CockpitTone::Warning);
                return Err(err);
            }
            lock(&shared).set_outcome(CockpitOutcomeArea::Session, "Logging out…", CockpitTone::Muted);
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit logout", move |bot| {
                match servers::logout(bot) {
                    Ok(()) => {
                        let mut guard = lock(&st);
                        guard.clear_session_caches();
                        guard.set_outcome(CockpitOutcomeArea::Session, "Logged out", CockpitTone::Muted);
                    }
                    Err(e) => lock(&st).set_outcome(
                        CockpitOutcomeArea::Session,
                        format!("Logout failed: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::ShowGame => {
            if is_lite_backend() {
                return Err("No Flash tabs have no game to show".into());
            }
            bot.options.write().headless_mode = false;
        }
        HeadlessCockpitAct::ScriptStart => match super::scripts::start(bot) {
            Ok(()) => lock(&shared).set_outcome(CockpitOutcomeArea::Script, "Starting script…", CockpitTone::Muted),
            Err(e) => {
                lock(&shared).set_outcome(CockpitOutcomeArea::Script, e.clone(), CockpitTone::Warning);
                return Err(e);
            }
        },
        HeadlessCockpitAct::ScriptPause => {
            if !bot.scripts.is_running() {
                let err = "No script is running".to_owned();
                lock(&shared).set_outcome(CockpitOutcomeArea::Script, err.clone(), CockpitTone::Warning);
                return Err(err);
            }
            super::scripts::set_paused(bot, true);
            lock(&shared).set_outcome(CockpitOutcomeArea::Script, "Paused", CockpitTone::Warning);
        }
        HeadlessCockpitAct::ScriptResume => {
            if !bot.scripts.is_running() {
                let err = "No script is running".to_owned();
                lock(&shared).set_outcome(CockpitOutcomeArea::Script, err.clone(), CockpitTone::Warning);
                return Err(err);
            }
            super::scripts::set_paused(bot, false);
            lock(&shared).set_outcome(CockpitOutcomeArea::Script, "Resumed", CockpitTone::Success);
        }
        HeadlessCockpitAct::ScriptStop => {
            super::scripts::stop(bot);
            lock(&shared).set_outcome(CockpitOutcomeArea::Script, "Stopping script…", CockpitTone::Muted);
        }
        HeadlessCockpitAct::JoinMap(req) => join_map(bot, &shared, req)?,
        HeadlessCockpitAct::JumpCell(req) => jump_cell(bot, &shared, req)?,
        HeadlessCockpitAct::GoHome => {
            lock(&shared).set_outcome(CockpitOutcomeArea::Move, "Joining house…", CockpitTone::Muted);
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit go home", move |bot| {
                let logged_in = player::logged_in(bot).unwrap_or(false);
                if !logged_in {
                    lock(&st).set_outcome(CockpitOutcomeArea::Move, "Not logged in", CockpitTone::Warning);
                    return Ok(());
                }
                let result = player::username(bot).and_then(|name| {
                    let trimmed = name.trim();
                    if trimmed.is_empty() {
                        return Err(turu_bot::BotError::Other("character name is empty".into()));
                    }
                    api::packet_field("character name", trimmed)?;
                    send::packet(bot, &format!("%xt%zm%house%1%{trimmed}%"), "String")
                });
                let mut guard = lock(&st);
                match result {
                    Ok(()) => {
                        guard.invalidate_fast();
                        guard.invalidate_cells();
                        guard.invalidate_combat();
                        guard.set_outcome(CockpitOutcomeArea::Move, "Joined house", CockpitTone::Success);
                    }
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Move,
                        format!("Couldn't join house: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::Rest => {
            lock(&shared).set_outcome(CockpitOutcomeArea::Move, "Resting…", CockpitTone::Muted);
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit rest", move |bot| {
                if !player::logged_in(bot).unwrap_or(false) {
                    lock(&st).set_outcome(CockpitOutcomeArea::Move, "Not logged in", CockpitTone::Warning);
                    return Ok(());
                }
                let result = player::rest(bot, false);
                let mut guard = lock(&st);
                match result {
                    Ok(()) => {
                        guard.invalidate_fast();
                        guard.set_outcome(CockpitOutcomeArea::Move, "Resting", CockpitTone::Success);
                    }
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Move,
                        format!("Rest failed: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::AutoAttack => match super::auto::start(bot, turu_bot::auto::AutoMode::Attack) {
            Ok(()) => {
                lock(&shared).set_outcome(CockpitOutcomeArea::Combat, "Started Auto Attack", CockpitTone::Success);
            }
            Err(e) => {
                lock(&shared).set_outcome(CockpitOutcomeArea::Combat, e.clone(), CockpitTone::Warning);
                return Err(e);
            }
        },
        HeadlessCockpitAct::AutoHunt => match super::auto::start(bot, turu_bot::auto::AutoMode::Hunt) {
            Ok(()) => {
                lock(&shared).set_outcome(CockpitOutcomeArea::Combat, "Started Auto Hunt", CockpitTone::Success);
            }
            Err(e) => {
                lock(&shared).set_outcome(CockpitOutcomeArea::Combat, e.clone(), CockpitTone::Warning);
                return Err(e);
            }
        },
        HeadlessCockpitAct::AutoStop => {
            super::auto::stop(bot);
            lock(&shared).set_outcome(CockpitOutcomeArea::Combat, "Stopped automation", CockpitTone::Muted);
        }
        HeadlessCockpitAct::AttackMonster { id } => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit attack monster", move |bot| {
                let ids = [id];
                let res = by_hand::attack(bot, Wanted::MapIds(&ids));
                record_attack_outcome(&st, res.map(|a| (a.attacked, a.target.map(|t| t.name), a.message)));
                Ok(())
            });
        }
        HeadlessCockpitAct::AttackAny => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit attack any", move |bot| {
                let res = by_hand::attack(bot, Wanted::Monster("*"));
                record_attack_outcome(&st, res.map(|a| (a.attacked, a.target.map(|t| t.name), a.message)));
                Ok(())
            });
        }
        HeadlessCockpitAct::CancelTarget => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit cancel target", move |bot| {
                let res = by_hand::cancel_target(bot);
                let mut guard = lock(&st);
                guard.invalidate_fast();
                guard.invalidate_combat();
                match res {
                    Ok(None) => guard.set_outcome(CockpitOutcomeArea::Combat, "Target cleared", CockpitTone::Muted),
                    Ok(Some(t)) => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        format!("Still targeting {}", t.name),
                        CockpitTone::Warning,
                    ),
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        format!("Cancel target failed: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::LeaveCombat => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit leave combat", move |bot| {
                if !player::logged_in(bot).unwrap_or(false) {
                    lock(&st).set_outcome(CockpitOutcomeArea::Combat, "Not logged in", CockpitTone::Warning);
                    return Ok(());
                }
                let res = combat::exit(bot).and_then(|()| player::in_combat(bot));
                let mut guard = lock(&st);
                guard.invalidate_fast();
                match res {
                    Ok(false) => guard.set_outcome(CockpitOutcomeArea::Combat, "Left combat", CockpitTone::Muted),
                    Ok(true) => guard.set_outcome(CockpitOutcomeArea::Combat, "Still in combat", CockpitTone::Warning),
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        format!("Couldn't leave combat: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::UseSkill { slot } => {
            if !by_hand::SLOTS.contains(&slot) {
                return Err(format!("Skill slot must be 1 to 5, not {slot}"));
            }
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit use skill", move |bot| {
                let res = by_hand::use_skill(bot, slot);
                let mut guard = lock(&st);
                guard.invalidate_fast();
                match res {
                    Ok(u) if u.used => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        format!("Used {}", u.name),
                        CockpitTone::Success,
                    ),
                    Ok(u) => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        u.message.unwrap_or_else(|| format!("Slot {slot} unavailable")),
                        CockpitTone::Warning,
                    ),
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Combat,
                        format!("Skill failed: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::SendChat(req) => send_chat(bot, &shared, req)?,
        HeadlessCockpitAct::MarkChatRead => {
            let mut st = lock(&shared);
            st.chat_read_cursor = bot.chat.end();
            st.chat_cursor_initialized = true;
        }
        HeadlessCockpitAct::PickupDrop { id } => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit pickup drop", move |bot| {
                let res = vault::pickup(bot, id).map(|r| DropOutcome {
                    picked: r.picked,
                    rejected: Vec::new(),
                    left: r.left.into_iter().map(|f| (f.item, f.reason)).collect(),
                });
                record_drop_report(&st, res);
                Ok(())
            });
        }
        HeadlessCockpitAct::PickupAllDrops => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit pickup all drops", move |bot| {
                let res = vault::pickup_all(bot).map(|r| DropOutcome {
                    picked: r.picked,
                    rejected: Vec::new(),
                    left: r.left.into_iter().map(|f| (f.item, f.reason)).collect(),
                });
                record_drop_report(&st, res);
                Ok(())
            });
        }
        HeadlessCockpitAct::RejectAllDrops => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit reject all drops", move |bot| {
                let res = vault::reject_all(bot, None).map(|r| DropOutcome {
                    picked: r.picked,
                    rejected: r.rejected,
                    left: r.left.into_iter().map(|f| (f.item, f.reason)).collect(),
                });
                record_drop_report(&st, res);
                Ok(())
            });
        }
        HeadlessCockpitAct::CompleteQuest(req) => {
            let st = shared.clone();
            crate::turu::spawn_action_for(bot.clone(), "Cockpit complete quest", move |bot| {
                let res = vault::complete_quest(bot, req.id, req.reward);
                let mut guard = lock(&st);
                guard.invalidate_quests();
                guard.invalidate_fast();
                match res {
                    Ok(q) if q.done => {
                        guard.mark_bag_dirty();
                        guard.set_outcome(
                            CockpitOutcomeArea::Quests,
                            format!("Turned in {}", q.name),
                            CockpitTone::Success,
                        );
                    }
                    Ok(q) => guard.set_outcome(
                        CockpitOutcomeArea::Quests,
                        q.message
                            .unwrap_or_else(|| format!("Couldn't turn in quest {}", req.id)),
                        CockpitTone::Warning,
                    ),
                    Err(e) => guard.set_outcome(
                        CockpitOutcomeArea::Quests,
                        format!("Quest turn-in failed: {e}"),
                        CockpitTone::Danger,
                    ),
                }
                Ok(())
            });
        }
        HeadlessCockpitAct::SetOption(req) => set_daily_option(bot, &shared, req)?,
        HeadlessCockpitAct::EquipLoadout(req) => equip_loadout(bot, &shared, req)?,
        HeadlessCockpitAct::SetVaultTab { tab } => set_vault_tab(bot, &shared, tab),
        HeadlessCockpitAct::SetVaultSearch(req) => set_vault_search(bot, &shared, req),
        HeadlessCockpitAct::RefreshVault { container } => refresh_vault(bot, &shared, container),
        HeadlessCockpitAct::LoadBank { stop } => load_bank(bot, &shared, stop)?,
        HeadlessCockpitAct::EquipItem(req) => equip_item(bot, &shared, req)?,
        HeadlessCockpitAct::MoveItemToBank(req) => move_vault_item(bot, &shared, req, MoveTo::Bank)?,
        HeadlessCockpitAct::MoveItemToBag(req) => move_vault_item(bot, &shared, req, MoveTo::Bag)?,
        HeadlessCockpitAct::DepositAcMisc { stop } => deposit_ac_misc(bot, &shared, stop)?,
        HeadlessCockpitAct::SaveLoadout(req) => save_loadout(bot, &shared, req)?,
        HeadlessCockpitAct::DismissLoadoutOverwrite => {
            lock(&shared).pending_loadout_overwrite = None;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Refresh workers
// ---------------------------------------------------------------------------------------

fn spawn_due_refreshes(bot: &Arc<Bot>, shared: &Shared<State>, due: DueRefreshes) {
    let session_gen = due.session_gen;

    if let Some(fast_gen) = due.fast {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.fast_in_flight = false;
            s.manual_refresh.fast = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit vitals", move |bot| {
            let _guard = guard;
            let snap = Snapshot::read(bot);
            let still_in_game = bot.state.lock().in_game;
            if !still_in_game {
                return Ok(());
            }
            let fast = (snap.state != BotState::NotLoaded && snap.state != BotState::LoggedOut).then(|| CachedFast {
                state: snap.state,
                hp: snap.hp.cur,
                hp_max: snap.hp.max,
                mp: snap.mp.cur,
                mp_max: snap.mp.max,
                in_combat: snap.in_combat,
                level: snap.level,
                gold: snap.gold,
                coins: snap.coins,
                xp: snap.xp,
                server: snap.server,
                map: snap.map,
                cell: snap.cell,
                pad: snap.pad,
                target: snap.target.map(|t| CockpitTarget {
                    name: t.name,
                    hp: t.hp,
                    hp_max: t.max_hp,
                }),
            });
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen || st_guard.fast_gen != fast_gen {
                return Ok(());
            }
            if let Some(ref f) = fast {
                let bare = bare_map_name(&f.map);
                // Only invalidate cells when a previously loaded map actually changed; when
                // `cells_map` is `None`, `view_inner` already schedules a cell read without
                // clobbering an in-flight `due.combat` worker's `cells_gen`.
                if !bare.is_empty() && st_guard.cells_map.as_deref().is_some_and(|prev| prev != bare) {
                    st_guard.invalidate_cells();
                }
            }
            st_guard.fast = fast;
            st_guard.fast_at = Some(Instant::now());
            Ok(())
        });
    }

    if let Some(plan) = due.combat {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.combat_in_flight = false;
            s.manual_refresh.combat = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit combat", move |bot| {
            let _guard = guard;
            let list = plan.monsters.map(|_| {
                let target_id = player::target(bot).ok().flatten().map(|m| m.map_id);
                let mut list: Vec<CockpitMonster> = monsters::current_available(bot)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| {
                        let alive = m.alive();
                        CockpitMonster {
                            map_id: m.map_id,
                            name: m.name,
                            hp: m.hp,
                            hp_max: m.max_hp,
                            level: m.level,
                            alive,
                            targeted: target_id == Some(m.map_id),
                        }
                    })
                    .collect();
                list.sort_by_key(|m| m.map_id);
                list
            });

            let skills = plan.skills.and_then(|_| by_hand::skill_bar(bot).ok()).map(|bar| {
                bar.slots
                    .into_iter()
                    .map(|s| CockpitSkill {
                        slot: s.slot,
                        name: s.name,
                        mana: s.mana,
                        usable: s.usable,
                        empty: s.empty,
                    })
                    .collect::<Vec<_>>()
            });

            let cells = plan.cells.map(|_| {
                let bare = bare_map_name(&map::name(bot).unwrap_or_default()).to_owned();
                let cell_list = map::cells(bot).unwrap_or_default();
                (bare, cell_list)
            });

            let gear_class = plan.skills.and_then(|_| {
                bot.gear
                    .last()
                    .and_then(|g| g.worn(GearSlot::Class).map(|i| i.name.clone()))
            });

            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen {
                return Ok(());
            }
            let now = Instant::now();
            if let (Some(combat_gen), Some(list)) = (plan.monsters, list)
                && st_guard.combat_gen == combat_gen
            {
                st_guard.monsters = list;
                st_guard.combat_loaded = true;
                st_guard.combat_at = Some(now);
            }
            if let Some(skills_gen) = plan.skills
                && st_guard.skills_gen == skills_gen
            {
                st_guard.skills_attempted_at = Some(now);
                if let Some(skills) = skills {
                    st_guard.skills = skills;
                    st_guard.skills_loaded = true;
                    st_guard.skills_class = gear_class;
                }
            }
            if let Some(cells_gen) = plan.cells
                && st_guard.cells_gen == cells_gen
            {
                st_guard.cells_attempted_at = Some(now);
                if let Some((bare, cell_list)) = cells
                    && !bare.is_empty()
                {
                    st_guard.cells = cell_list;
                    st_guard.cells_map = Some(bare);
                }
            }
            Ok(())
        });
    }

    if let Some(quests_gen) = due.quests {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.quests_in_flight = false;
            s.manual_refresh.quests = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit quests", move |bot| {
            let _guard = guard;
            let quests = reads::quests(bot, &[]).ok().map(|q| {
                let mut rows: Vec<CockpitQuest> = q
                    .quests
                    .into_iter()
                    .map(|quest| {
                        let progress = if quest.completable {
                            "Ready to turn in".to_owned()
                        } else if quest.requirements.is_empty() {
                            "In progress".to_owned()
                        } else {
                            quest
                                .requirements
                                .iter()
                                .take(2)
                                .map(|r| format!("{} {}/{}", r.name, r.have, r.quantity))
                                .collect::<Vec<_>>()
                                .join(" · ")
                        };
                        CockpitQuest {
                            id: quest.id,
                            name: quest.name,
                            completable: quest.completable,
                            progress,
                            rewards: quest
                                .rewards
                                .into_iter()
                                .map(|r| CockpitQuestReward { id: r.id, name: r.name })
                                .collect(),
                        }
                    })
                    .collect();
                rows.sort_by(|a, b| b.completable.cmp(&a.completable).then(a.id.cmp(&b.id)));
                rows
            });
            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen || st_guard.quests_gen != quests_gen {
                return Ok(());
            }
            if let Some(rows) = quests {
                st_guard.quests = rows;
                st_guard.quests_loaded = true;
            }
            st_guard.quests_at = Some(Instant::now());
            Ok(())
        });
    }

    if let Some(loadouts_gen) = due.options {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.loadouts_in_flight = false;
            s.manual_refresh.options = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit loadouts", move |bot| {
            let _guard = guard;
            // `vault::loadouts(bot)` already refreshes gear once; read equipped class from the
            // updated gear cache right after instead of calling `gear::refresh` twice.
            let rows = vault::loadouts(bot).ok().map(|l| {
                l.loadouts
                    .into_iter()
                    .map(|row| {
                        let missing = row
                            .items
                            .iter()
                            .filter(|i| matches!(i.place, BotItemPlace::Missing))
                            .count();
                        CockpitLoadout {
                            id: row.id,
                            name: row.name,
                            source: row.source,
                            worn: row.worn,
                            missing_count: u32::try_from(missing).unwrap_or(u32::MAX),
                        }
                    })
                    .collect::<Vec<_>>()
            });
            let equipped = bot
                .gear
                .last()
                .and_then(|g| g.worn(GearSlot::Class).map(|i| i.name.clone()));
            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen || st_guard.loadouts_gen != loadouts_gen {
                return Ok(());
            }
            if equipped
                .as_deref()
                .is_some_and(|eq| st_guard.skills_class.as_deref().is_some_and(|prev| prev != eq))
            {
                st_guard.invalidate_skills();
            }
            if let Some(rows) = rows {
                st_guard.loadouts = rows;
                st_guard.loadouts_loaded = true;
            }
            st_guard.loadouts_at = Some(Instant::now());
            Ok(())
        });
    }

    if let Some((bag_gen, query)) = due.bag {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.bag_in_flight = false;
            s.manual_refresh.bag = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit bag", move |bot| {
            let _guard = guard;
            let q = (!query.is_empty()).then_some(query.as_str());
            let has_categories = inventory::has_categories(bot).unwrap_or(false);
            let inv_res = reads::inventory(bot, &[ReadWhich::Inventory], q, false);
            let equipped_res = match &inv_res {
                Ok(inv) => {
                    let container = inv.inventory.as_ref();
                    let full_bag_in_reply = q.is_none() && container.is_some_and(|c| c.matched <= c.items.len());
                    if full_bag_in_reply {
                        container.map(|c| equipped_from_item_rows(&c.items))
                    } else {
                        inventory::equipped_items(bot)
                            .ok()
                            .map(|items| equipped_from_item_bases(&items))
                    }
                }
                Err(_) => None,
            };
            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen || st_guard.bag_gen != bag_gen {
                return Ok(());
            }
            match inv_res {
                Ok(inv) => {
                    if let Some(bag) = inv.inventory {
                        let mut rows: Vec<CockpitVaultItem> = bag
                            .items
                            .iter()
                            .map(|row| vault_item_from_row(row, CockpitVaultContainer::Bag, has_categories))
                            .collect();
                        sort_vault_items(&mut rows);
                        st_guard.bag_used = bag.used;
                        st_guard.bag_slots = bag.slots.unwrap_or(0);
                        st_guard.bag_total = u32::try_from(bag.matched).unwrap_or(u32::MAX);
                        st_guard.bag_items = rows;
                        st_guard.bag_loaded = true;
                        st_guard.bag_failed = false;
                        st_guard.bag_error = None;
                    }
                    if let Some(equipped) = equipped_res {
                        st_guard.bag_equipped = equipped;
                        st_guard.bag_equipped_at_ms = gear::now_ms();
                    }
                }
                Err(e) => {
                    st_guard.bag_failed = true;
                    st_guard.bag_error = Some(format!("Couldn't read bag: {e}"));
                }
            }
            Ok(())
        });
    }

    if let Some((bank_gen, query)) = due.bank {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.bank_in_flight = false;
            s.manual_refresh.bank = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit bank", move |bot| {
            let _guard = guard;
            let q = (!query.is_empty()).then_some(query.as_str());
            let inv_res = reads::inventory(bot, &[ReadWhich::Bank], q, false);
            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen || st_guard.bank_gen != bank_gen {
                return Ok(());
            }
            match inv_res {
                Ok(inv) => {
                    if let Some(bank) = inv.bank {
                        let loaded = bank.loaded.unwrap_or(false);
                        st_guard.bank_used = bank.used;
                        st_guard.bank_slots = bank.slots.unwrap_or(0);
                        if loaded {
                            let mut rows: Vec<CockpitVaultItem> = bank
                                .items
                                .iter()
                                .map(|row| vault_item_from_row(row, CockpitVaultContainer::Bank, false))
                                .collect();
                            sort_vault_items(&mut rows);
                            st_guard.bank_total = u32::try_from(bank.matched).unwrap_or(u32::MAX);
                            st_guard.bank_items = rows;
                            st_guard.bank_as_of = bank.as_of;
                            st_guard.bank_live_loaded = true;
                            st_guard.bank_failed = false;
                            st_guard.bank_error = None;
                        }
                    }
                }
                Err(e) => {
                    st_guard.bank_failed = true;
                    st_guard.bank_error = Some(format!("Couldn't read bank: {e}"));
                }
            }
            Ok(())
        });
    }

    if let Some(username) = due.bank_preview {
        let guard = FlagGuard::new(shared.clone(), |s| {
            s.bank_preview_in_flight = false;
        });
        let st = shared.clone();
        crate::turu::spawn_action_for(bot.clone(), "Cockpit bank preview", move |bot| {
            let _guard = guard;
            let file = gear::read(&bot.paths.gear_dir(), &username);
            if !bot.state.lock().in_game {
                return Ok(());
            }
            let mut st_guard = lock(&st);
            if st_guard.session_gen != session_gen {
                return Ok(());
            }
            st_guard.bank_preview = file;
            st_guard.bank_preview_cache_key = None;
            st_guard.bank_preview_loaded = true;
            Ok(())
        });
    }
}

// ---------------------------------------------------------------------------------------
// Action helpers
// ---------------------------------------------------------------------------------------

/// Preferred server for manual LogIn/Relogin: the last connected server, else the configured
/// `relogin_server` option (never hardcoding crowded servers).
fn preferred_relogin_server(bot: &Bot, opts: &BotOptions) -> Option<String> {
    let last = bot.servers.last_name();
    if !last.trim().is_empty() {
        return Some(last.trim().to_owned());
    }
    let configured = opts.relogin_server.trim();
    if !configured.is_empty() {
        return Some(configured.to_owned());
    }
    None
}

fn fail_outcome(shared: &Shared<State>, area: CockpitOutcomeArea, err: impl Into<String>) -> Result<(), String> {
    let msg = err.into();
    lock(shared).set_outcome(area, msg.clone(), CockpitTone::Warning);
    Err(msg)
}

fn start_login(bot: &Arc<Bot>, shared: &Shared<State>, relog: bool) -> Result<(), String> {
    let in_game = bot.state.lock().in_game;
    let protocol = is_lite_backend();
    if relog && !in_game {
        return fail_outcome(shared, CockpitOutcomeArea::Session, "Not logged in");
    }
    if !relog && in_game {
        return fail_outcome(shared, CockpitOutcomeArea::Session, "Already in game");
    }
    if (!relog || protocol) && !bot.servers.has_login_info() {
        return fail_outcome(shared, CockpitOutcomeArea::Session, "No saved login info for this tab");
    }
    // Match `control_api::login`: an auto-relogin sleeping in Retry Relogin yields to a manual tap.
    if bot.servers.is_waiting_to_retry() {
        servers::cancel_relogin(bot);
    }
    if bot.servers.is_relogging() || bot.servers.is_auto_relogging() {
        return fail_outcome(shared, CockpitOutcomeArea::Session, "Already logging in");
    }
    let target_server = preferred_relogin_server(bot, &bot.opts());
    {
        let mut st = lock(shared);
        if st.login_in_flight {
            st.set_outcome(CockpitOutcomeArea::Session, "Already logging in", CockpitTone::Warning);
            return Err("Already logging in".into());
        }
        st.login_in_flight = true;
        st.last_login_error = None;
        st.set_outcome(
            CockpitOutcomeArea::Session,
            if relog { "Relogging…" } else { "Logging in…" },
            CockpitTone::Muted,
        );
    }
    let guard = FlagGuard::new(shared.clone(), |s| s.login_in_flight = false);
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit login", move |bot| {
        let _guard = guard;
        let ctx = servers::Ctx::new(bot);
        let result = if relog {
            match target_server.as_deref() {
                Some(name) => servers::relogin_named(&ctx, name),
                None => servers::relogin(&ctx, None),
            }
        } else {
            servers::ensure_relogin(&ctx, target_server.as_deref())
        };
        match result {
            Ok(true) => {
                let mut st_guard = lock(&st);
                st_guard.invalidate_fast();
                st_guard.set_outcome(CockpitOutcomeArea::Session, "Logged in", CockpitTone::Success);
            }
            Ok(false) => {
                let mut st_guard = lock(&st);
                st_guard.last_login_error = Some("Couldn't log in".into());
                st_guard.set_outcome(CockpitOutcomeArea::Session, "Couldn't log in", CockpitTone::Danger);
            }
            Err(e) => {
                let msg = format!("Login failed: {e}");
                let mut st_guard = lock(&st);
                st_guard.last_login_error = Some(msg.clone());
                st_guard.set_outcome(CockpitOutcomeArea::Session, msg, CockpitTone::Danger);
            }
        }
        Ok(())
    });
    Ok(())
}

fn validate_travel_field(label: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.chars().count() > MAX_TRAVEL_FIELD_CHARS {
        return Err(format!("{label} is too long"));
    }
    if !api::is_packet_safe(trimmed) {
        return Err(format!("{label} contains invalid characters"));
    }
    Ok(trimmed.to_owned())
}

fn join_map(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitJoinReq) -> Result<(), String> {
    let target = match validate_travel_field("Map", &req.map) {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => return fail_outcome(shared, CockpitOutcomeArea::Move, "Enter a map name first"),
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Move, e),
    };
    let cell = match validate_travel_field("Cell", &req.cell) {
        Ok(v) => v,
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Move, e),
    };
    let pad = match validate_travel_field("Pad", &req.pad) {
        Ok(v) => v,
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Move, e),
    };
    let cell = if cell.is_empty() { "Enter".to_owned() } else { cell };
    let pad = if pad.is_empty() {
        if cell.eq_ignore_ascii_case("Enter") {
            "Spawn".to_owned()
        } else {
            "Left".to_owned()
        }
    } else {
        pad
    };
    {
        let mut st = lock(shared);
        st.last_join_target = Some(target.clone());
        st.set_outcome(
            CockpitOutcomeArea::Move,
            format!("Joining {target}…"),
            CockpitTone::Muted,
        );
    }
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit join map", move |bot| {
        if !player::logged_in(bot).unwrap_or(false) {
            lock(&st).set_outcome(CockpitOutcomeArea::Move, "Not logged in", CockpitTone::Warning);
            return Ok(());
        }
        if !player::playing(bot).unwrap_or(false) {
            lock(&st).set_outcome(
                CockpitOutcomeArea::Move,
                "You're dead: wait to respawn before traveling",
                CockpitTone::Warning,
            );
            return Ok(());
        }
        if !player::loaded(bot).unwrap_or(false) {
            lock(&st).set_outcome(
                CockpitOutcomeArea::Move,
                "The map is still loading",
                CockpitTone::Warning,
            );
            return Ok(());
        }
        // Jump when already in the target map/room; perform a direct `tfer` packet for explicit
        // same-map room hops (since `map::join` short-circuits whenever bare `map::name` matches);
        // otherwise call `map::join` and verify actual arrival.
        let here_bare = map::name(bot).unwrap_or_default();
        let here_full = map::full_name(bot).unwrap_or_default();
        let target_bare = bare_map_name(&target);
        let has_explicit_room = target_bare != target;
        let already_there = if has_explicit_room {
            here_full.eq_ignore_ascii_case(&target)
        } else {
            !here_bare.is_empty() && here_bare.eq_ignore_ascii_case(target_bare)
        };
        let same_map_room_hop =
            has_explicit_room && !here_bare.is_empty() && here_bare.eq_ignore_ascii_case(target_bare) && !already_there;

        let outcome: Result<(String, CockpitTone, Option<String>), turu_bot::BotError> = if already_there {
            map::jump(bot, &cell, &pad, false, false)
                .map(|()| (format!("Jumped to {cell} ({pad})"), CockpitTone::Success, None))
        } else if same_map_room_hop {
            let old_room_id = map::room_id(bot).unwrap_or(0);
            wait::for_action_cooldown(bot, "tfer", 40)
                .and_then(|_| map::join_packet(bot, &target, &cell, &pad))
                .and_then(|()| {
                    wait::until_on(
                        bot,
                        Topics::MAP | Topics::SESSION,
                        || {
                            if !player::playing(bot)? {
                                return Ok(true);
                            }
                            if !map::loaded(bot)? {
                                return Ok(false);
                            }
                            let full = map::full_name(bot)?;
                            if full.eq_ignore_ascii_case(&target) {
                                return Ok(true);
                            }
                            Ok(old_room_id > 0 && map::room_id(bot)? != old_room_id)
                        },
                        40,
                    )
                })
                .and_then(|_| {
                    let actual_full = map::full_name(bot).unwrap_or_default();
                    let actual_bare = map::name(bot).unwrap_or_default();
                    let moved = !actual_full.is_empty() && !actual_full.eq_ignore_ascii_case(&here_full);
                    if actual_full.eq_ignore_ascii_case(&target) {
                        map::jump(bot, &cell, &pad, false, false)?;
                        Ok((format!("Joined {target}"), CockpitTone::Success, Some(actual_full)))
                    } else if moved && actual_bare.eq_ignore_ascii_case(target_bare) {
                        map::jump(bot, &cell, &pad, false, false)?;
                        Ok((format!("Joined {actual_full}"), CockpitTone::Success, Some(actual_full)))
                    } else {
                        Ok((
                            format!("Didn't reach {target}"),
                            CockpitTone::Warning,
                            Some(target.clone()),
                        ))
                    }
                })
        } else {
            map::join(bot, &target, &cell, &pad, true, false).map(|()| {
                let actual_bare = map::name(bot).unwrap_or_default();
                let actual_full = map::full_name(bot).unwrap_or_default();
                let actual_opt = (!actual_full.is_empty()).then(|| actual_full.clone());
                let exact_match = if has_explicit_room {
                    actual_full.eq_ignore_ascii_case(&target)
                } else {
                    actual_bare.eq_ignore_ascii_case(target_bare)
                };
                if exact_match {
                    (format!("Joined {target}"), CockpitTone::Success, actual_opt)
                } else if has_explicit_room && actual_bare.eq_ignore_ascii_case(target_bare) && !actual_full.is_empty()
                {
                    (format!("Joined {actual_full}"), CockpitTone::Success, actual_opt)
                } else {
                    (
                        format!("Didn't reach {target}"),
                        CockpitTone::Warning,
                        Some(target.clone()),
                    )
                }
            })
        };
        let mut guard = lock(&st);
        match outcome {
            Ok((msg, tint, actual_room)) => {
                if let Some(room) = actual_room {
                    guard.last_join_target = Some(room);
                }
                guard.invalidate_fast();
                guard.invalidate_cells();
                guard.invalidate_combat();
                guard.set_outcome(CockpitOutcomeArea::Move, msg, tint);
            }
            Err(e) => guard.set_outcome(
                CockpitOutcomeArea::Move,
                format!("Join failed: {e}"),
                CockpitTone::Danger,
            ),
        }
        Ok(())
    });
    Ok(())
}

fn jump_cell(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitJumpReq) -> Result<(), String> {
    let cell = match validate_travel_field("Cell", &req.cell) {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => return fail_outcome(shared, CockpitOutcomeArea::Move, "Pick a cell first"),
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Move, e),
    };
    let pad = match validate_travel_field("Pad", &req.pad) {
        Ok(v) => v,
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Move, e),
    };
    let pad = if pad.is_empty() {
        if cell.eq_ignore_ascii_case("Enter") {
            "Spawn".to_owned()
        } else {
            "Left".to_owned()
        }
    } else {
        pad
    };
    lock(shared).set_outcome(
        CockpitOutcomeArea::Move,
        format!("Jumping to {cell} ({pad})…"),
        CockpitTone::Muted,
    );
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit jump cell", move |bot| {
        if !player::logged_in(bot).unwrap_or(false) {
            lock(&st).set_outcome(CockpitOutcomeArea::Move, "Not logged in", CockpitTone::Warning);
            return Ok(());
        }
        let res = map::jump(bot, &cell, &pad, true, false);
        let mut guard = lock(&st);
        match res {
            Ok(()) => {
                guard.invalidate_fast();
                guard.invalidate_combat();
                guard.set_outcome(
                    CockpitOutcomeArea::Move,
                    format!("Jumped to {cell} ({pad})"),
                    CockpitTone::Success,
                );
            }
            Err(e) => guard.set_outcome(
                CockpitOutcomeArea::Move,
                format!("Jump failed: {e}"),
                CockpitTone::Danger,
            ),
        }
        Ok(())
    });
    Ok(())
}

fn send_chat(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitChatReq) -> Result<(), String> {
    let channel = req.channel.trim();
    let channel = (!channel.is_empty()).then_some(channel);
    let to = req.to.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let saying = match chat::saying(channel, to, &req.text) {
        Ok(s) => s,
        Err(e) => return fail_outcome(shared, CockpitOutcomeArea::Chat, e),
    };
    let label = saying.region.name();
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit send chat", move |bot| {
        let res = send::by_hand(bot, &saying);
        let mut guard = lock(&st);
        match res {
            Ok(()) => guard.set_outcome(CockpitOutcomeArea::Chat, format!("Sent to {label}"), CockpitTone::Muted),
            Err(send::Unsaid::NotLoggedIn) => {
                guard.set_outcome(CockpitOutcomeArea::Chat, "Not logged in", CockpitTone::Warning);
            }
            Err(send::Unsaid::Busy) => {
                guard.set_outcome(
                    CockpitOutcomeArea::Chat,
                    "Previous message is still sending…",
                    CockpitTone::Warning,
                );
            }
            Err(send::Unsaid::Failed(e)) => {
                guard.set_outcome(
                    CockpitOutcomeArea::Chat,
                    format!("Chat failed: {e}"),
                    CockpitTone::Danger,
                );
            }
        }
        Ok(())
    });
    Ok(())
}

fn set_daily_option(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitOptionReq) -> Result<(), String> {
    if req.key == "private_rooms" && !req.on && !req.confirmed {
        return Err("Confirm before turning Private Rooms off".into());
    }
    let label = {
        let mut opts = bot.options.write();
        match req.key.as_str() {
            "infinite_range" => {
                opts.infinite_range = req.on;
                "Infinite Range"
            }
            "aggro_monsters" => {
                opts.aggro_monsters = req.on;
                "Aggro Monsters"
            }
            "skip_cutscenes" => {
                opts.skip_cutscenes = req.on;
                "Skip Cutscenes"
            }
            "lag_killer" => {
                opts.lag_killer = req.on;
                "Lag Killer"
            }
            "auto_relogin" => {
                opts.auto_relogin = req.on;
                "Auto Relogin"
            }
            "private_rooms" => {
                opts.private_rooms = req.on;
                "Private Rooms"
            }
            other => return Err(format!("Unknown cockpit option {other:?}")),
        }
    };
    let state_word = if req.on { "on" } else { "off" };
    lock(shared).set_outcome(
        CockpitOutcomeArea::Options,
        format!("{label} {state_word}"),
        CockpitTone::Muted,
    );
    Ok(())
}

fn equip_loadout(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitEquipReq) -> Result<(), String> {
    let id = req.id.trim().to_owned();
    if id.is_empty() {
        return Err("Loadout id is empty".into());
    }
    if !req.stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
        let msg = "Stop the running script or playlist before equipping a loadout".to_owned();
        lock(shared).set_outcome(CockpitOutcomeArea::Loadouts, msg.clone(), CockpitTone::Warning);
        return Err(msg);
    }
    let display_name = id.split_once(':').map_or(id.as_str(), |(_, n)| n).to_owned();
    let session_gen = {
        let mut st = lock(shared);
        if st.equipping || st.vault_busy {
            drop(st);
            return fail_outcome(
                shared,
                CockpitOutcomeArea::Loadouts,
                "Wait for the current gear action to finish",
            );
        }
        st.equipping = true;
        st.vault_busy = true;
        st.set_outcome(
            CockpitOutcomeArea::Loadouts,
            format!("Equipping {display_name}…"),
            CockpitTone::Muted,
        );
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| {
        s.equipping = false;
        s.vault_busy = false;
    });
    let st = shared.clone();
    let stop_running = req.stop;
    crate::turu::spawn_action_for(bot.clone(), "Cockpit equip loadout", move |bot| {
        let _guard = guard;
        let username = match player::logged_in(bot) {
            Ok(true) => match player::username(bot) {
                Ok(u) => u,
                Err(e) => {
                    lock(&st).set_outcome(
                        CockpitOutcomeArea::Loadouts,
                        format!("Couldn't read character: {e}"),
                        CockpitTone::Danger,
                    );
                    return Ok(());
                }
            },
            Ok(false) => {
                lock(&st).set_outcome(CockpitOutcomeArea::Loadouts, "Not logged in", CockpitTone::Warning);
                return Ok(());
            }
            Err(e) => {
                lock(&st).set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("Equip failed: {e}"),
                    CockpitTone::Danger,
                );
                return Ok(());
            }
        };
        let set = match loadouts::find(&bot.paths, &username, &id) {
            Ok(Some(set)) => set,
            Ok(None) => {
                lock(&st).set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("No loadout named {display_name}"),
                    CockpitTone::Warning,
                );
                return Ok(());
            }
            Err(e) => {
                lock(&st).set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("Couldn't read loadouts: {e}"),
                    CockpitTone::Danger,
                );
                return Ok(());
            }
        };
        // Re-check inside the worker in case a script or playlist started after `act()` returned.
        if !stop_running && (bot.scripts.is_running() || bot.scheduler.is_running()) {
            lock(&st).set_outcome(
                CockpitOutcomeArea::Loadouts,
                "Stop the running script or playlist before equipping a loadout",
                CockpitTone::Warning,
            );
            return Ok(());
        }
        if stop_running && bot.scheduler.is_running() {
            bot.scheduler.stop(bot);
        }
        match loadouts::equip_set(bot, &set, stop_running) {
            Ok(report) => {
                let bank_loaded_now = bot.state.lock().bank_loaded;
                let note = super::loadouts::equip_outcome(&set.name, &report);
                let tint = match note.tint {
                    super::scheduler::Tint::Success => CockpitTone::Success,
                    super::scheduler::Tint::Warning => CockpitTone::Warning,
                    super::scheduler::Tint::Danger => CockpitTone::Danger,
                    super::scheduler::Tint::Plain | super::scheduler::Tint::Muted => CockpitTone::Muted,
                };
                let mut st_guard = lock(&st);
                if st_guard.session_gen != session_gen {
                    return Ok(());
                }
                st_guard.invalidate_loadouts();
                st_guard.invalidate_skills();
                st_guard.invalidate_fast();
                st_guard.mark_bag_dirty();
                if !report.from_bank.is_empty() || bank_loaded_now {
                    st_guard.mark_bank_dirty();
                }
                st_guard.set_outcome(CockpitOutcomeArea::Loadouts, note.text, tint);
            }
            Err(e) => {
                let mut st_guard = lock(&st);
                if st_guard.session_gen != session_gen {
                    return Ok(());
                }
                st_guard.set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("Equip failed: {e}"),
                    CockpitTone::Danger,
                );
            }
        }
        Ok(())
    });
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Vault Bag, Bank, Equip, Move & Save Loadout helpers (M4)
// ---------------------------------------------------------------------------------------

fn vault_item_from_row(
    row: &reads::ItemRow,
    container: CockpitVaultContainer,
    has_categories: bool,
) -> CockpitVaultItem {
    let enhancement_label = if !row.slot.is_empty() && (row.enhancement_level > 0 || !row.enhancement.is_empty()) {
        loadouts::format_enhancement_label(row.enhancement_level, &row.enhancement)
    } else {
        String::new()
    };
    let (bankable, bank_disabled_reason) = match container {
        CockpitVaultContainer::Bank => (true, String::new()),
        CockpitVaultContainer::Bag => {
            if row.equipped {
                (false, "Equipped: put something else on first".to_owned())
            } else if has_categories && row.slot == "Class" {
                (
                    false,
                    "Classes can't be banked while inventory pools are active".to_owned(),
                )
            } else {
                (true, String::new())
            }
        }
    };
    CockpitVaultItem {
        id: row.id,
        name: row.name.clone(),
        category: row.category.clone(),
        slot: row.slot.clone(),
        quantity: row.quantity,
        max_stack: row.max_stack,
        enhancement_level: row.enhancement_level,
        enhancement: row.enhancement.clone(),
        enhancement_label,
        equipped: row.equipped,
        ac: row.ac,
        member: row.member,
        bankable,
        bank_disabled_reason,
    }
}

fn vault_item_from_gear(item: &GearItem) -> CockpitVaultItem {
    let enh = item.enhancement_name().to_owned();
    let enhancement_label = item.enhancement_label();
    CockpitVaultItem {
        id: item.id,
        name: item.name.clone(),
        category: item.category.clone(),
        slot: item.slot.label().to_owned(),
        quantity: 1,
        max_stack: 1,
        enhancement_level: item.enhancement_level,
        enhancement: enh,
        enhancement_label,
        equipped: item.equipped,
        ac: false,
        member: false,
        bankable: true,
        bank_disabled_reason: String::new(),
    }
}

fn sort_vault_items(items: &mut [CockpitVaultItem]) {
    items.sort_by_cached_key(|i| (!i.equipped, i.name.to_lowercase(), i.id));
}

fn slot_order_key(slot: &str) -> usize {
    GearSlot::ALL
        .iter()
        .position(|s| s.label() == slot)
        .unwrap_or(GearSlot::ALL.len())
}

fn equipped_from_gear(gear: &GearFile) -> Vec<CockpitEquippedSlot> {
    GearSlot::ALL
        .iter()
        .filter_map(|&slot| {
            let item = gear.worn(slot)?;
            Some(CockpitEquippedSlot {
                slot: slot.label().to_owned(),
                item_id: item.id,
                name: item.name.clone(),
                enhancement_label: item.enhancement_label(),
            })
        })
        .collect()
}

fn equipped_from_item_rows(rows: &[reads::ItemRow]) -> Vec<CockpitEquippedSlot> {
    let mut out: Vec<CockpitEquippedSlot> = rows
        .iter()
        .filter(|r| r.equipped && !r.slot.is_empty())
        .map(|r| CockpitEquippedSlot {
            slot: r.slot.clone(),
            item_id: r.id,
            name: r.name.clone(),
            enhancement_label: loadouts::format_enhancement_label(r.enhancement_level, &r.enhancement),
        })
        .collect();
    out.sort_by_key(|s| slot_order_key(&s.slot));
    out
}

fn equipped_from_item_bases(items: &[turu_bot::models::ItemBase]) -> Vec<CockpitEquippedSlot> {
    let rows: Vec<reads::ItemRow> = items.iter().map(reads::item_row).collect();
    equipped_from_item_rows(&rows)
}

fn cached_bank_preview(gear: &GearFile, search: &str) -> (Vec<CockpitVaultItem>, u32, Option<u64>) {
    let q = search.trim().to_lowercase();
    let mut rows: Vec<CockpitVaultItem> = gear
        .items
        .iter()
        .filter(|i| i.place == GearPlace::Bank)
        .map(vault_item_from_gear)
        .filter(|i| {
            q.is_empty()
                || i.name.to_lowercase().contains(&q)
                || i.category.to_lowercase().contains(&q)
                || i.enhancement.to_lowercase().contains(&q)
                || i.enhancement_label.to_lowercase().contains(&q)
                || q.parse::<i64>().is_ok_and(|id| id == i.id)
        })
        .collect();
    sort_vault_items(&mut rows);
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    rows.truncate(reads::MAX_INVENTORY_ITEMS);
    (rows, total, gear.bank_as_of)
}

fn sanitize_vault_search(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_VAULT_SEARCH_CHARS {
        trimmed.chars().take(MAX_VAULT_SEARCH_CHARS).collect()
    } else {
        trimmed.to_owned()
    }
}

fn set_vault_tab(bot: &Arc<Bot>, shared: &Shared<State>, tab: CockpitVaultTab) {
    let (in_game, state_hidden_tab, game_bank_loaded, username) = {
        let s = bot.state.lock();
        (s.in_game, s.hidden_tab, s.bank_loaded, s.username.clone())
    };
    let protocol = is_lite_backend();
    let cockpit_active = protocol || bot.opts().headless_mode;
    let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
    let has_host = bot.flash.has_host();
    let live_gear_none = bot.gear.with_last(|g| g.is_none());
    let due = {
        let mut st = lock(shared);
        st.vault_tab = tab;
        if st.vault_pane_active() {
            st.quests_at = None;
        }
        if st.options_pane_active() {
            st.loadouts_at = None;
        }
        let mut due = DueRefreshes {
            session_gen: st.session_gen,
            ..DueRefreshes::default()
        };
        if cockpit_active && st.visible && !tab_hidden && in_game {
            if has_host && st.bag_view_active() && !st.bag_in_flight && (!st.bag_loaded || st.bag_dirty) {
                st.bag_failed = false;
                st.bag_in_flight = true;
                st.bag_dirty = false;
                due.bag = Some((st.bag_gen, st.bag_search.clone()));
            }
            if has_host
                && st.bank_view_active()
                && game_bank_loaded
                && !st.bank_in_flight
                && (!st.bank_live_loaded || st.bank_dirty)
            {
                st.bank_failed = false;
                st.bank_in_flight = true;
                st.bank_dirty = false;
                due.bank = Some((st.bank_gen, st.bank_search.clone()));
            } else if st.bank_view_active()
                && !game_bank_loaded
                && live_gear_none
                && !st.bank_preview_loaded
                && !st.bank_preview_in_flight
                && let Some(user) = username.filter(|u| !u.trim().is_empty())
            {
                st.bank_preview_in_flight = true;
                due.bank_preview = Some(user);
            }
        }
        due
    };
    spawn_due_refreshes(bot, shared, due);
}

fn set_vault_search(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitVaultSearchReq) {
    let query = sanitize_vault_search(&req.query);
    let (in_game, state_hidden_tab, game_bank_loaded) = {
        let s = bot.state.lock();
        (s.in_game, s.hidden_tab, s.bank_loaded)
    };
    let protocol = is_lite_backend();
    let cockpit_active = protocol || bot.opts().headless_mode;
    let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
    let has_host = bot.flash.has_host();
    let due = {
        let mut st = lock(shared);
        let mut due = DueRefreshes {
            session_gen: st.session_gen,
            ..DueRefreshes::default()
        };
        let can_read = cockpit_active && st.visible && !tab_hidden && in_game && has_host;
        match req.container {
            CockpitVaultContainer::Bag => {
                if st.bag_search == query && st.bag_loaded && !st.bag_dirty {
                    return;
                }
                st.bag_search = query.clone();
                st.mark_bag_dirty();
                if can_read && !st.bag_in_flight {
                    st.bag_in_flight = true;
                    st.bag_dirty = false;
                    due.bag = Some((st.bag_gen, query));
                }
            }
            CockpitVaultContainer::Bank => {
                if st.bank_search == query && (st.bank_live_loaded || !game_bank_loaded) && !st.bank_dirty {
                    return;
                }
                st.bank_search = query.clone();
                if game_bank_loaded {
                    st.mark_bank_dirty();
                    if can_read && !st.bank_in_flight {
                        st.bank_in_flight = true;
                        st.bank_dirty = false;
                        due.bank = Some((st.bank_gen, query));
                    }
                }
            }
        }
        due
    };
    spawn_due_refreshes(bot, shared, due);
}

fn refresh_vault(bot: &Arc<Bot>, shared: &Shared<State>, container: CockpitVaultContainer) {
    let (in_game, state_hidden_tab, game_bank_loaded, username) = {
        let s = bot.state.lock();
        (s.in_game, s.hidden_tab, s.bank_loaded, s.username.clone())
    };
    let protocol = is_lite_backend();
    let cockpit_active = protocol || bot.opts().headless_mode;
    let tab_hidden = is_tab_hidden(protocol, state_hidden_tab);
    let has_host = bot.flash.has_host();
    let due = {
        let mut st = lock(shared);
        let mut due = DueRefreshes {
            session_gen: st.session_gen,
            ..DueRefreshes::default()
        };
        let can_read = cockpit_active && st.visible && !tab_hidden && in_game && has_host;
        match container {
            CockpitVaultContainer::Bag => {
                st.mark_bag_dirty();
                if can_read && !st.bag_in_flight {
                    st.bag_in_flight = true;
                    st.bag_dirty = false;
                    st.manual_refresh.bag = true;
                    due.bag = Some((st.bag_gen, st.bag_search.clone()));
                }
            }
            CockpitVaultContainer::Bank => {
                if game_bank_loaded {
                    st.mark_bank_dirty();
                    if can_read && !st.bank_in_flight {
                        st.bank_in_flight = true;
                        st.bank_dirty = false;
                        st.manual_refresh.bank = true;
                        due.bank = Some((st.bank_gen, st.bank_search.clone()));
                    }
                } else if in_game
                    && !st.bank_preview_in_flight
                    && let Some(user) = username.filter(|u| !u.trim().is_empty())
                {
                    st.bank_error = None;
                    st.bank_preview_loaded = false;
                    st.bank_preview_in_flight = true;
                    due.bank_preview = Some(user);
                }
            }
        }
        due
    };
    spawn_due_refreshes(bot, shared, due);
}

fn stopped_suffix(stopped_script: Option<&str>) -> String {
    match stopped_script {
        Some(name) if !name.trim().is_empty() => format!(" · stopped {name}"),
        _ => String::new(),
    }
}

fn equip_item(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitVaultItemReq) -> Result<(), String> {
    let area = match req.container {
        CockpitVaultContainer::Bag => CockpitOutcomeArea::Bag,
        CockpitVaultContainer::Bank => CockpitOutcomeArea::Bank,
    };
    if req.id <= 0 {
        return fail_outcome(shared, area, "Invalid item ID");
    }
    if !req.stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
        return fail_outcome(shared, area, "Stop the running script or playlist before changing gear");
    }
    let display_name = if req.name.trim().is_empty() {
        format!("Item {}", req.id)
    } else {
        req.name.trim().to_owned()
    };
    let session_gen = {
        let mut st = lock(shared);
        if st.vault_busy || st.equipping {
            drop(st);
            return fail_outcome(shared, area, "Wait for the current gear action to finish");
        }
        st.vault_busy = true;
        st.equipping = true;
        st.set_outcome(area, format!("Equipping {display_name}…"), CockpitTone::Muted);
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| {
        s.vault_busy = false;
        s.equipping = false;
    });
    let st = shared.clone();
    let stop_running = req.stop;
    let item_id = req.id;
    crate::turu::spawn_action_for(bot.clone(), "Cockpit equip item", move |bot| {
        let _guard = guard;
        if !player::logged_in(bot).unwrap_or(false) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(area, "Not logged in", CockpitTone::Warning);
            }
            return Ok(());
        }
        if !stop_running && (bot.scripts.is_running() || bot.scheduler.is_running()) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(
                    area,
                    "Stop the running script or playlist before changing gear",
                    CockpitTone::Warning,
                );
            }
            return Ok(());
        }
        if stop_running && bot.scheduler.is_running() {
            bot.scheduler.stop(bot);
        }
        let res = gear::equip(bot, &[NameOrId::Id(item_id)], stop_running);
        let refreshed_equipped = res
            .as_ref()
            .ok()
            .and_then(|_| inventory::equipped_items(bot).ok())
            .map(|items| equipped_from_item_bases(&items));
        let bank_loaded_now = bot.state.lock().bank_loaded;
        let mut st_guard = lock(&st);
        if st_guard.session_gen != session_gen {
            return Ok(());
        }
        match res {
            Ok(report) => {
                let suffix = stopped_suffix(report.stopped_script.as_deref());
                let (msg, tint) = if let Some(f) = report.failed.first() {
                    (format!("{}: {}{suffix}", f.item, f.reason), CockpitTone::Warning)
                } else if let Some(missing) = report.missing.first() {
                    (
                        format!("{missing} isn't in your bag or bank{suffix}"),
                        CockpitTone::Warning,
                    )
                } else if let Some(worn) = report.already_worn.first() {
                    (format!("{worn} is already equipped{suffix}"), CockpitTone::Muted)
                } else if let Some(name) = report.equipped.first() {
                    if report.from_bank.iter().any(|b| b == name) {
                        (format!("Equipped {name} (from bank){suffix}"), CockpitTone::Success)
                    } else {
                        (format!("Equipped {name}{suffix}"), CockpitTone::Success)
                    }
                } else {
                    (format!("Nothing changed{suffix}"), CockpitTone::Muted)
                };
                if let Some(equipped) = refreshed_equipped {
                    st_guard.bag_equipped = equipped;
                    st_guard.bag_equipped_at_ms = gear::now_ms();
                }
                st_guard.invalidate_skills();
                st_guard.invalidate_loadouts();
                st_guard.invalidate_fast();
                st_guard.mark_bag_dirty();
                if !report.from_bank.is_empty() || bank_loaded_now {
                    st_guard.mark_bank_dirty();
                }
                st_guard.set_outcome(area, msg, tint);
            }
            Err(e) => {
                st_guard.set_outcome(area, format!("Equip failed: {e}"), CockpitTone::Danger);
            }
        }
        Ok(())
    });
    Ok(())
}

fn move_vault_item(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitVaultItemReq, to: MoveTo) -> Result<(), String> {
    let area = match to {
        MoveTo::Bank => CockpitOutcomeArea::Bag,
        MoveTo::Bag => CockpitOutcomeArea::Bank,
    };
    if req.id <= 0 {
        return fail_outcome(shared, area, "Invalid item ID");
    }
    if !req.stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
        return fail_outcome(shared, area, "Stop the running script or playlist before moving items");
    }
    let display_name = if req.name.trim().is_empty() {
        format!("Item {}", req.id)
    } else {
        req.name.trim().to_owned()
    };
    let verb = match to {
        MoveTo::Bank => "Banking",
        MoveTo::Bag => "Withdrawing",
    };
    let session_gen = {
        let mut st = lock(shared);
        if st.vault_busy || st.equipping {
            drop(st);
            return fail_outcome(shared, area, "Wait for the current gear action to finish");
        }
        st.vault_busy = true;
        st.set_outcome(area, format!("{verb} {display_name}…"), CockpitTone::Muted);
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| s.vault_busy = false);
    let st = shared.clone();
    let stop_running = req.stop;
    let item_id = req.id;
    crate::turu::spawn_action_for(bot.clone(), "Cockpit move vault item", move |bot| {
        let _guard = guard;
        if !player::logged_in(bot).unwrap_or(false) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(area, "Not logged in", CockpitTone::Warning);
            }
            return Ok(());
        }
        if !stop_running && (bot.scripts.is_running() || bot.scheduler.is_running()) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(
                    area,
                    "Stop the running script or playlist before moving items",
                    CockpitTone::Warning,
                );
            }
            return Ok(());
        }
        if stop_running && bot.scheduler.is_running() {
            bot.scheduler.stop(bot);
        }
        let res = vault::move_item(bot, NameOrId::Id(item_id), to, stop_running);
        let mut st_guard = lock(&st);
        if st_guard.session_gen != session_gen {
            return Ok(());
        }
        match res {
            Ok(report) => {
                let suffix = stopped_suffix(report.stopped_script.as_deref());
                if report.moved {
                    let dest = match to {
                        MoveTo::Bank => "bank",
                        MoveTo::Bag => "bag",
                    };
                    st_guard.mark_bag_dirty();
                    st_guard.mark_bank_dirty();
                    st_guard.invalidate_loadouts();
                    st_guard.set_outcome(
                        area,
                        format!("Moved {} to {dest}{suffix}", report.item),
                        CockpitTone::Success,
                    );
                } else {
                    let msg = report
                        .message
                        .unwrap_or_else(|| format!("Couldn't move {}", report.item));
                    st_guard.set_outcome(area, format!("{msg}{suffix}"), CockpitTone::Warning);
                }
            }
            Err(e) => {
                st_guard.set_outcome(area, format!("Move failed: {e}"), CockpitTone::Danger);
            }
        }
        Ok(())
    });
    Ok(())
}

fn load_bank(bot: &Arc<Bot>, shared: &Shared<State>, stop: bool) -> Result<(), String> {
    if !stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
        return fail_outcome(
            shared,
            CockpitOutcomeArea::Bank,
            "Stop the running script or playlist before loading the bank",
        );
    }
    let session_gen = {
        let mut st = lock(shared);
        if st.vault_busy || st.equipping || st.bank_in_flight {
            drop(st);
            return fail_outcome(
                shared,
                CockpitOutcomeArea::Bank,
                "Wait for the current bank or gear action to finish",
            );
        }
        st.vault_busy = true;
        st.bank_in_flight = true;
        st.bank_failed = false;
        st.bank_error = None;
        st.set_outcome(CockpitOutcomeArea::Bank, "Loading bank…", CockpitTone::Muted);
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| {
        s.vault_busy = false;
        s.bank_in_flight = false;
    });
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit load bank", move |bot| {
        let _guard = guard;
        if !player::logged_in(bot).unwrap_or(false) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(CockpitOutcomeArea::Bank, "Not logged in", CockpitTone::Warning);
            }
            return Ok(());
        }
        if !stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(
                    CockpitOutcomeArea::Bank,
                    "Stop the running script or playlist before loading the bank",
                    CockpitTone::Warning,
                );
            }
            return Ok(());
        }
        if stop && bot.scheduler.is_running() {
            bot.scheduler.stop(bot);
        }
        match gear::load_bank(bot, stop) {
            Ok((_gear, stopped)) => {
                // Re-read the latest bank search/gen after `gear::load_bank` finishes so any
                // search submitted while the bank was opening is honored immediately.
                let (read_gen, query) = {
                    let st_guard = lock(&st);
                    if st_guard.session_gen != session_gen {
                        return Ok(());
                    }
                    (st_guard.bank_gen, st_guard.bank_search.clone())
                };
                let q = (!query.is_empty()).then_some(query.as_str());
                let inv_res = reads::inventory(bot, &[ReadWhich::Bank], q, false);
                let mut st_guard = lock(&st);
                if st_guard.session_gen != session_gen {
                    return Ok(());
                }
                let suffix = stopped_suffix(stopped.as_deref());
                let newer_query_pending = st_guard.bank_gen != read_gen;
                match inv_res {
                    Ok(inv) => {
                        if newer_query_pending {
                            st_guard.bank_dirty = true;
                        } else if let Some(bank) = inv.bank {
                            let mut rows: Vec<CockpitVaultItem> = bank
                                .items
                                .iter()
                                .map(|row| vault_item_from_row(row, CockpitVaultContainer::Bank, false))
                                .collect();
                            sort_vault_items(&mut rows);
                            st_guard.bank_used = bank.used;
                            st_guard.bank_slots = bank.slots.unwrap_or(0);
                            st_guard.bank_total = u32::try_from(bank.matched).unwrap_or(u32::MAX);
                            st_guard.bank_items = rows;
                            st_guard.bank_as_of = bank.as_of;
                            st_guard.bank_live_loaded = bank.loaded.unwrap_or(true);
                            st_guard.bank_dirty = false;
                            st_guard.bank_failed = false;
                            st_guard.bank_error = None;
                        }
                        st_guard.invalidate_loadouts();
                        st_guard.set_outcome(
                            CockpitOutcomeArea::Bank,
                            format!("Bank loaded{suffix}"),
                            CockpitTone::Success,
                        );
                    }
                    Err(e) => {
                        if newer_query_pending {
                            st_guard.bank_dirty = true;
                        } else {
                            st_guard.bank_failed = true;
                            st_guard.bank_error = Some(format!("Couldn't read bank: {e}"));
                        }
                        st_guard.set_outcome(
                            CockpitOutcomeArea::Bank,
                            format!("Bank read failed: {e}"),
                            CockpitTone::Danger,
                        );
                    }
                }
            }
            Err(e) => {
                let loaded_now = bot.state.lock().bank_loaded;
                let mut st_guard = lock(&st);
                if st_guard.session_gen != session_gen {
                    return Ok(());
                }
                // Only latch `bank_failed` and `bank_error` if the bank actually became loaded
                // (so the Retry banner retries a live bank read); when `!loaded_now`, surface the
                // failure once in `outcome` directly under the primary `Load bank` button.
                if loaded_now {
                    st_guard.bank_failed = true;
                    st_guard.bank_error = Some(format!("Couldn't load bank: {e}"));
                } else {
                    st_guard.bank_error = None;
                }
                st_guard.set_outcome(
                    CockpitOutcomeArea::Bank,
                    format!("Couldn't load bank: {e}"),
                    CockpitTone::Danger,
                );
            }
        }
        Ok(())
    });
    Ok(())
}

fn deposit_ac_misc(bot: &Arc<Bot>, shared: &Shared<State>, stop: bool) -> Result<(), String> {
    let area = match lock(shared).effective_vault_tab() {
        CockpitVaultTab::Bank => CockpitOutcomeArea::Bank,
        _ => CockpitOutcomeArea::Bag,
    };
    if !stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
        return fail_outcome(
            shared,
            area,
            "Stop the running script or playlist before banking AC misc items",
        );
    }
    let session_gen = {
        let mut st = lock(shared);
        if st.vault_busy || st.equipping {
            drop(st);
            return fail_outcome(shared, area, "Wait for the current gear action to finish");
        }
        st.vault_busy = true;
        st.set_outcome(area, "Banking AC misc items…", CockpitTone::Muted);
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| s.vault_busy = false);
    let st = shared.clone();
    crate::turu::spawn_action_for(bot.clone(), "Cockpit deposit AC misc", move |bot| {
        let _guard = guard;
        if !player::logged_in(bot).unwrap_or(false) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(area, "Not logged in", CockpitTone::Warning);
            }
            return Ok(());
        }
        if !stop && (bot.scripts.is_running() || bot.scheduler.is_running()) {
            let mut st_guard = lock(&st);
            if st_guard.session_gen == session_gen {
                st_guard.set_outcome(
                    area,
                    "Stop the running script or playlist before banking AC misc items",
                    CockpitTone::Warning,
                );
            }
            return Ok(());
        }
        if stop && bot.scheduler.is_running() {
            bot.scheduler.stop(bot);
        }
        let res = vault::deposit_ac_misc(bot, stop);
        let mut st_guard = lock(&st);
        if st_guard.session_gen != session_gen {
            return Ok(());
        }
        match res {
            Ok(report) => {
                let suffix = stopped_suffix(report.stopped_script.as_deref());
                let n = report.banked.len();
                let (msg, tint) = if n > 0 && report.left > 0 {
                    let noun = if n == 1 { "item" } else { "items" };
                    (
                        format!("Banked {n} AC misc {noun} ({} left — press again){suffix}", report.left),
                        CockpitTone::Success,
                    )
                } else if n > 0 {
                    let noun = if n == 1 { "item" } else { "items" };
                    (format!("Banked {n} AC misc {noun}{suffix}"), CockpitTone::Success)
                } else if report.left > 0 {
                    (
                        format!("Couldn't bank remaining {} AC misc items{suffix}", report.left),
                        CockpitTone::Warning,
                    )
                } else {
                    (format!("No AC misc items to bank{suffix}"), CockpitTone::Muted)
                };
                if n > 0 {
                    st_guard.mark_bag_dirty();
                    st_guard.mark_bank_dirty();
                    st_guard.invalidate_loadouts();
                }
                st_guard.set_outcome(area, msg, tint);
            }
            Err(e) => {
                st_guard.set_outcome(area, format!("Bank AC misc failed: {e}"), CockpitTone::Danger);
            }
        }
        Ok(())
    });
    Ok(())
}

fn save_loadout(bot: &Arc<Bot>, shared: &Shared<State>, req: CockpitSaveLoadoutReq) -> Result<(), String> {
    let name = req.name.trim().to_owned();
    if name.chars().count() > MAX_LOADOUT_NAME_CHARS {
        return fail_outcome(
            shared,
            CockpitOutcomeArea::Loadouts,
            format!("Loadout name must be at most {MAX_LOADOUT_NAME_CHARS} characters"),
        );
    }
    if let Some(problem) = loadouts::name_problem(&name) {
        return fail_outcome(shared, CockpitOutcomeArea::Loadouts, problem);
    }
    let streamer_at_start = bot.opts().streamer_mode;
    let session_gen = {
        let mut st = lock(shared);
        if st.saving_loadout {
            drop(st);
            return fail_outcome(shared, CockpitOutcomeArea::Loadouts, "Already saving a loadout");
        }
        st.saving_loadout = true;
        st.pending_loadout_overwrite = None;
        st.set_outcome(
            CockpitOutcomeArea::Loadouts,
            format!("Saving \"{name}\"…"),
            CockpitTone::Muted,
        );
        st.session_gen
    };
    let guard = FlagGuard::new(shared.clone(), |s| s.saving_loadout = false);
    let st = shared.clone();
    let scope = req.scope;
    let replace = req.replace;
    crate::turu::spawn_action_for(bot.clone(), "Cockpit save loadout", move |bot| {
        let _guard = guard;
        let source = match scope {
            CockpitLoadoutScope::Account => LoadoutSource::Account,
            CockpitLoadoutScope::Army => LoadoutSource::Army,
        };
        let res = vault::save_loadout(bot, &name, source, replace);
        let streamer_now = bot.opts().streamer_mode;
        let mut st_guard = lock(&st);
        if st_guard.session_gen != session_gen {
            return Ok(());
        }
        match res {
            Ok(report) if report.saved => {
                st_guard.pending_loadout_overwrite = None;
                st_guard.loadout_save_seq = st_guard.loadout_save_seq.wrapping_add(1);
                st_guard.invalidate_loadouts();
                let scope_note = if scope == CockpitLoadoutScope::Army {
                    " (Army)"
                } else {
                    ""
                };
                st_guard.set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("Saved loadout \"{}\"{scope_note}", report.name),
                    CockpitTone::Success,
                );
            }
            Ok(report) if report.reason.as_deref() == Some("exists") => {
                if !(streamer_now && !streamer_at_start) {
                    st_guard.pending_loadout_overwrite = Some(CockpitLoadoutOverwrite {
                        name: name.clone(),
                        scope,
                    });
                    st_guard.set_outcome(
                        CockpitOutcomeArea::Loadouts,
                        format!("Loadout \"{name}\" already exists"),
                        CockpitTone::Warning,
                    );
                }
            }
            Ok(report) => {
                let msg = report.message.unwrap_or_else(|| "Couldn't save loadout".into());
                st_guard.set_outcome(CockpitOutcomeArea::Loadouts, msg, CockpitTone::Warning);
            }
            Err(e) => {
                st_guard.set_outcome(
                    CockpitOutcomeArea::Loadouts,
                    format!("Save failed: {e}"),
                    CockpitTone::Danger,
                );
            }
        }
        Ok(())
    });
    Ok(())
}

fn record_attack_outcome(
    shared: &Shared<State>,
    res: Result<(bool, Option<String>, Option<String>), reads::ReadError>,
) {
    let mut guard = lock(shared);
    guard.invalidate_fast();
    guard.invalidate_combat();
    match res {
        Ok((true, target, _)) => {
            let label = target.map_or_else(|| "Attacking".to_owned(), |name| format!("Attacking {name}"));
            guard.set_outcome(CockpitOutcomeArea::Combat, label, CockpitTone::Success);
        }
        Ok((false, _, message)) => guard.set_outcome(
            CockpitOutcomeArea::Combat,
            message.unwrap_or_else(|| "Couldn't attack".into()),
            CockpitTone::Warning,
        ),
        Err(e) => guard.set_outcome(
            CockpitOutcomeArea::Combat,
            format!("Attack failed: {e}"),
            CockpitTone::Danger,
        ),
    }
}

struct DropOutcome {
    picked: Vec<String>,
    rejected: Vec<String>,
    left: Vec<(String, String)>,
}

fn format_drop_summary(outcome: &DropOutcome) -> (String, CockpitTone) {
    let picked = outcome.picked.len();
    let rejected = outcome.rejected.len();
    let done_summary = match (picked, rejected) {
        (0, 0) => String::new(),
        (1, 0) => format!("Picked up {}", outcome.picked[0]),
        (p, 0) => format!("Picked up {p} drops"),
        (0, 1) => format!("Rejected {}", outcome.rejected[0]),
        (0, r) => format!("Rejected {r} drops"),
        (p, r) => format!("Rejected {r}, picked up {p} AC"),
    };
    if let Some((item, reason)) = outcome.left.first() {
        let text = if done_summary.is_empty() {
            format!("{item}: {reason}")
        } else {
            format!("{done_summary}; {item} ({reason})")
        };
        (text, CockpitTone::Warning)
    } else if done_summary.is_empty() {
        ("No drops to act on".to_owned(), CockpitTone::Muted)
    } else {
        (done_summary, CockpitTone::Success)
    }
}

fn record_drop_report(shared: &Shared<State>, res: Result<DropOutcome, reads::ReadError>) {
    let mut guard = lock(shared);
    match res {
        Ok(outcome) => {
            if !outcome.picked.is_empty() {
                guard.mark_bag_dirty();
            }
            let (text, tint) = format_drop_summary(&outcome);
            guard.set_outcome(CockpitOutcomeArea::Drops, text, tint);
        }
        Err(e) => guard.set_outcome(
            CockpitOutcomeArea::Drops,
            format!("Drop action failed: {e}"),
            CockpitTone::Danger,
        ),
    }
}

// ---------------------------------------------------------------------------------------
// Formatting & Streamer Mode helpers
// ---------------------------------------------------------------------------------------

fn daily_options(opts: &BotOptions) -> Vec<CockpitOption> {
    vec![
        CockpitOption {
            key: "infinite_range".into(),
            label: "Infinite Range".into(),
            description: "Hits targets at any distance without walking".into(),
            on: opts.infinite_range,
            warn_off: false,
        },
        CockpitOption {
            key: "aggro_monsters".into(),
            label: "Aggro Monsters".into(),
            description: "Pulls every monster in your room".into(),
            on: opts.aggro_monsters,
            warn_off: false,
        },
        CockpitOption {
            key: "skip_cutscenes".into(),
            label: "Skip Cutscenes".into(),
            description: "Skips map and story cutscenes".into(),
            on: opts.skip_cutscenes,
            warn_off: false,
        },
        CockpitOption {
            key: "lag_killer".into(),
            label: "Lag Killer".into(),
            description: "Hides the game world to cut CPU use".into(),
            on: opts.lag_killer,
            warn_off: false,
        },
        CockpitOption {
            key: "auto_relogin".into(),
            label: "Auto Relogin".into(),
            description: "Logs back in automatically after disconnects".into(),
            on: opts.auto_relogin,
            warn_off: false,
        },
        CockpitOption {
            key: "private_rooms".into(),
            label: "Private Rooms".into(),
            description: "Joins private rooms instead of public ones".into(),
            on: opts.private_rooms,
            warn_off: true,
        },
    ]
}

/// Bare map name without a trailing `-<digits>` room suffix.
fn bare_map_name(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((base, room)) = trimmed.rsplit_once('-')
        && !base.is_empty()
        && !room.is_empty()
        && room.bytes().all(|b| b.is_ascii_digit())
    {
        return base;
    }
    trimmed
}

/// Strips `-<digits>` room suffix when Streamer Mode is on (e.g. `"battleon-12345"` -> `"battleon"`).
pub fn mask_map(raw: &str, streamer: bool) -> String {
    let trimmed = raw.trim();
    if !streamer || trimmed.is_empty() {
        return trimmed.to_owned();
    }
    bare_map_name(trimmed).to_owned()
}

/// Case-insensitive (ASCII) whole-token replacement for Streamer Mode room-number scrubbing so a
/// shorter room like `"battleon-1"` never corrupts `"battleon-12345"`.
fn replace_token_ascii_case(text: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() || text.len() < needle.len() {
        return text.to_owned();
    }
    let (bytes, nbytes) = (text.as_bytes(), needle.as_bytes());
    let is_token_byte = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
    let mut out = String::with_capacity(text.len());
    let (mut i, mut from) = (0, 0);
    while i + nbytes.len() <= bytes.len() {
        if bytes[i..i + nbytes.len()].eq_ignore_ascii_case(nbytes)
            && !is_token_byte(i.checked_sub(1).and_then(|j| bytes.get(j)))
            && !is_token_byte(bytes.get(i + nbytes.len()))
            && text.is_char_boundary(i)
            && text.is_char_boundary(i + nbytes.len())
        {
            out.push_str(&text[from..i]);
            out.push_str(with);
            i += nbytes.len();
            from = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[from..]);
    out
}

fn format_chat_lines(
    lines: &[chat::Line],
    streamer: bool,
    names_to_mask: &[&str],
    rooms_to_mask: &[&str],
    tab_title: &str,
) -> Vec<CockpitChatLine> {
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut next_player: usize = 1;
    let mut alias_for = |name: &str| -> String {
        let key = name.trim().to_ascii_lowercase();
        if let Some(existing) = aliases.get(&key) {
            return existing.clone();
        }
        let label = format!("Player {next_player}");
        next_player += 1;
        aliases.insert(key, label.clone());
        label
    };

    lines
        .iter()
        .map(|line| {
            let time = chrono::DateTime::from_timestamp_millis(line.at as i64)
                .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
                .unwrap_or_default();
            let (sender, to, text) = if streamer {
                let sender = if line.mine {
                    "You".to_owned()
                } else {
                    alias_for(&line.sender)
                };
                let to = line.to.as_deref().map(&mut alias_for);
                let mut text = line.text.clone();
                for name in names_to_mask {
                    text = super::replace_word(&text, name, tab_title);
                }
                for room_map in rooms_to_mask {
                    let bare = mask_map(room_map, true);
                    text = replace_token_ascii_case(&text, room_map, &bare);
                }
                (sender, to, text)
            } else {
                (line.sender.clone(), line.to.clone(), line.text.clone())
            };
            CockpitChatLine {
                seq: line.seq,
                time,
                region: line.region.name().to_owned(),
                sender,
                to,
                text,
                mine: line.mine,
            }
        })
        .collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() > max_chars {
        let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    } else {
        text.to_owned()
    }
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&single, max_chars)
}

fn format_hms(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

fn format_short_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use turu_bot::host::{FlashArg, FlashHost, HostError};
    use turu_bot::models::ItemBase;

    struct CountingHost {
        /// Counts `world.myAvatar.dataLeaf.intHP` reads (unique to `Snapshot::read`, not called by
        /// the engine's own background thread).
        snapshot_reads: AtomicUsize,
    }

    impl CountingHost {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                snapshot_reads: AtomicUsize::new(0),
            })
        }

        fn snapshot_reads(&self) -> usize {
            self.snapshot_reads.load(Ordering::SeqCst)
        }
    }

    impl FlashHost for CountingHost {
        fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
            if name == "getGameObject"
                && matches!(args.first(), Some(FlashArg::String(p)) if p == "world.myAvatar.dataLeaf.intHP")
            {
                self.snapshot_reads.fetch_add(1, Ordering::SeqCst);
                return Ok("3200".into());
            }
            match name {
                "snapshot" => {
                    Ok(r#"{"loggedIn":true,"world":true,"avatar":true,"state":1,"loaded":true,"rank":10}"#.into())
                }
                "getGameObject" => Ok("0".into()),
                _ => Ok("null".into()),
            }
        }
    }

    #[test]
    fn logged_out_and_starting_stages_report_cleanly() {
        let bot = Bot::new();
        let v = view_passive(&bot);
        assert_eq!(v.stage, CockpitStage::Starting);
        assert!(v.vitals.is_none());
        assert!(!v.can_log_in);
        assert!(!v.can_relog);
        assert!(!v.can_log_out);
        assert!(!v.can_show_game);

        bot.state.lock().game_loaded = true;
        let v = view_passive(&bot);
        assert_eq!(v.stage, CockpitStage::LoggedOut);
        assert!(v.can_show_game);
        assert!(!v.can_log_in, "no saved login info yet");

        turu_bot::api::servers::set_login_info(&bot, "Questwalker", "secret");
        let v = view_passive(&bot);
        assert!(v.can_log_in);
        assert_eq!(v.status_text, "Not logged in");

        bot.state.lock().ever_in_game = true;
        let v = view_passive(&bot);
        assert_eq!(v.stage, CockpitStage::Disconnected);
        assert_eq!(v.status_tint, CockpitTone::Danger);
    }

    #[test]
    fn streamer_mode_masks_identity_login_name_map_gold_logs_chat_outcome_and_script_path() {
        let bot = Bot::new();
        servers::set_login_info(&bot, "Questwalker", "secret");
        let tmp = std::env::temp_dir().join(format!("turu-cockpit-streamer-{}.ts", std::process::id()));
        std::fs::write(&tmp, "export default function main() {}").unwrap();
        bot.scripts.load(&tmp);
        let _ = std::fs::remove_file(&tmp);

        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.username = Some("Questwalker".into());
            s.map_name = Some("battleon-12345".into());
        }
        bot.log("Questwalker defeated Frogzard");
        if let Some(heard) = chat::from_message("%xt%chatm%-1%zone~hi Questwalker%Moonfarer%") {
            bot.chat.record(heard, Some("Questwalker"), "battleon");
        }
        if let Some(heard) = chat::from_message("%xt%whisper%1%ready%Questwalker%Moonfarer%") {
            bot.chat.record(heard, Some("Questwalker"), "battleon");
        }
        {
            let shared = STATE.of(&bot);
            let mut st = lock(&shared);
            st.session_was_in_game = true;
            st.session_username = Some("Questwalker".into());
            st.last_join_target = Some("yulgar-54321".into());
            st.set_outcome(
                CockpitOutcomeArea::Move,
                "Joined yulgar-54321 as Questwalker",
                CockpitTone::Success,
            );
            st.fast = Some(CachedFast {
                state: BotState::Playing,
                hp: 3200,
                hp_max: 4000,
                mp: 95,
                mp_max: 100,
                in_combat: true,
                level: 100,
                gold: 12_345_678,
                coins: 4_500,
                xp: 0,
                server: "Twig".into(),
                map: "battleon-12345".into(),
                cell: "r2".into(),
                pad: "Left".into(),
                target: Some(CockpitTarget {
                    name: "Frogzard".into(),
                    hp: 500,
                    hp_max: 1000,
                }),
            });
        }

        // With Streamer Mode off: real values visible.
        let plain = view_passive(&bot);
        assert!(!plain.streamer);
        assert_eq!(plain.title, "Questwalker");
        assert!(plain.script.path.is_some());
        let vitals = plain.vitals.as_ref().expect("vitals present in game");
        assert_eq!(vitals.map, "battleon-12345");
        assert_eq!(vitals.gold, Some(12_345_678));
        assert_eq!(vitals.coins, Some(4_500));
        assert_eq!(plain.chat.lines[0].sender, "Moonfarer");
        assert_eq!(plain.chat.lines[1].to.as_deref(), Some("Moonfarer"));

        // With Streamer Mode on: masked consistently.
        bot.options.write().streamer_mode = true;
        let masked = view_passive(&bot);
        assert!(masked.streamer);
        assert!(masked.title.starts_with("Tab"), "got {}", masked.title);
        assert_eq!(masked.script.path, None, "filesystem path hidden in Streamer Mode");
        let vitals = masked.vitals.as_ref().expect("vitals present in game");
        assert_eq!(vitals.map, "battleon");
        assert_eq!(vitals.gold, None);
        assert_eq!(vitals.coins, None);
        assert_eq!(masked.telemetry.gold_per_hour, None);
        assert!(!masked.logs[0].text.contains("Questwalker"));
        assert_eq!(masked.chat.lines[0].sender, "Player 1");
        assert!(!masked.chat.lines[0].text.contains("Questwalker"));
        assert_eq!(masked.chat.lines[1].sender, "You");
        assert_eq!(masked.chat.lines[1].to.as_deref(), Some("Player 1"));
        let outcome = masked.outcome.as_ref().expect("outcome present");
        assert!(!outcome.text.contains("54321"), "room number leaked: {}", outcome.text);
        assert!(!outcome.text.contains("Questwalker"), "name leaked: {}", outcome.text);
        assert!(outcome.text.contains("yulgar"), "map name preserved: {}", outcome.text);

        // Logged out (state.username = None): login_name is still masked in error_banner/logs.
        {
            let mut s = bot.state.lock();
            s.in_game = false;
            s.username = None;
        }
        lock(&STATE.of(&bot)).last_login_error = Some("Login failed for Questwalker".into());
        let logged_out = view_passive(&bot);
        let banner = logged_out.error_banner.as_deref().unwrap_or_default();
        assert!(!banner.contains("Questwalker"), "login_name leaked: {banner}");
    }

    #[test]
    fn mask_map_strips_only_numeric_room_suffix() {
        assert_eq!(mask_map("battleon-12345", true), "battleon");
        assert_eq!(mask_map("shadow-vault-99999", true), "shadow-vault");
        assert_eq!(mask_map("shadow-vault", true), "shadow-vault");
        assert_eq!(mask_map("battleon-12345", false), "battleon-12345");
    }

    #[test]
    fn private_rooms_requires_confirmation_and_other_options_toggle_immediately() {
        let bot = Bot::new();
        bot.options.write().private_rooms = true;
        let refused = act(
            &bot,
            HeadlessCockpitAct::SetOption(CockpitOptionReq {
                key: "private_rooms".into(),
                on: false,
                confirmed: false,
            }),
        );
        assert!(refused.is_err());
        assert!(bot.opts().private_rooms, "must remain on until confirmed");

        act(
            &bot,
            HeadlessCockpitAct::SetOption(CockpitOptionReq {
                key: "private_rooms".into(),
                on: false,
                confirmed: true,
            }),
        )
        .unwrap();
        assert!(!bot.opts().private_rooms);

        act(
            &bot,
            HeadlessCockpitAct::SetOption(CockpitOptionReq {
                key: "infinite_range".into(),
                on: true,
                confirmed: false,
            }),
        )
        .unwrap();
        assert!(bot.opts().infinite_range);

        let unknown = act(
            &bot,
            HeadlessCockpitAct::SetOption(CockpitOptionReq {
                key: "not_a_real_option".into(),
                on: true,
                confirmed: true,
            }),
        );
        assert!(unknown.is_err());
    }

    #[test]
    fn chat_unread_tracks_without_passive_mutation_and_clears_when_chat_pane_opens() {
        let bot = Bot::new();
        bot.options.write().headless_mode = true;
        let initial = view(&bot);
        assert_eq!(initial.chat.unread, 0);

        if let Some(heard) = chat::from_message("%xt%chatm%-1%zone~hello%Moonfarer%") {
            bot.chat.record(heard, Some("Questwalker"), "battleon");
        }
        assert_eq!(view_passive(&bot).chat.unread, 1);

        // Switching to Chat while hidden must not clear unread during passive reads; opening Chat
        // via SetPane marks it read.
        act(
            &bot,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Chat,
                layout: CockpitLayout::Narrow,
            }),
        )
        .unwrap();
        assert_eq!(view_passive(&bot).chat.unread, 0);

        // Hide cockpit while Chat is still the selected pane: new messages stay unread!
        act(&bot, HeadlessCockpitAct::SetVisible { visible: false }).unwrap();
        if let Some(heard) = chat::from_message("%xt%chatm%-1%zone~ping%Moonfarer%") {
            bot.chat.record(heard, Some("Questwalker"), "battleon");
        }
        assert_eq!(view_passive(&bot).chat.unread, 1);
        assert_eq!(view(&bot).chat.unread, 1, "hidden view must not clear unread");

        // Turning Headless Mode off while Chat is selected also keeps unread untouched.
        act(&bot, HeadlessCockpitAct::SetVisible { visible: true }).unwrap();
        bot.options.write().headless_mode = false;
        assert_eq!(
            view(&bot).chat.unread,
            1,
            "non-headless Ruffle tab must not clear unread"
        );

        // Re-enabling Headless Mode while visible with Chat active marks the message read.
        bot.options.write().headless_mode = true;
        assert_eq!(view(&bot).chat.unread, 0);
    }

    #[test]
    fn drops_are_sorted_and_refused_marked_from_cached_state() {
        let bot = Bot::new();
        {
            let mut s = bot.state.lock();
            s.add_drop(ItemBase {
                id: 20,
                name: "Zard Scale".into(),
                quantity: 2,
                coins: false,
                ..ItemBase::default()
            });
            s.add_drop(ItemBase {
                id: 10,
                name: "AC Token".into(),
                quantity: 1,
                coins: true,
                ..ItemBase::default()
            });
            s.refused_drops.insert(20, 0);
        }
        let v = view_passive(&bot);
        assert_eq!(v.vault.drops.len(), 2);
        assert_eq!(v.vault.drops[0].name, "AC Token");
        assert!(v.vault.drops[0].coins);
        assert!(!v.vault.drops[0].refused);
        assert_eq!(v.vault.drops[1].name, "Zard Scale");
        assert!(v.vault.drops[1].refused);
    }

    #[test]
    fn travel_and_skill_validation_rejects_bad_inputs() {
        let bot = Bot::new();
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                    map: "   ".into(),
                    cell: String::new(),
                    pad: String::new(),
                })
            )
            .is_err()
        );
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                    map: "battleon%xt%zm%bad".into(),
                    cell: String::new(),
                    pad: String::new(),
                })
            )
            .is_err()
        );
        // Control characters like tab or ESC are rejected synchronously by `is_packet_safe`.
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                    map: "battleon\t1".into(),
                    cell: String::new(),
                    pad: String::new(),
                })
            )
            .is_err()
        );
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                    map: "a".repeat(MAX_TRAVEL_FIELD_CHARS + 1),
                    cell: String::new(),
                    pad: String::new(),
                })
            )
            .is_err()
        );
        assert!(act(&bot, HeadlessCockpitAct::UseSkill { slot: 0 }).is_err());
        assert!(act(&bot, HeadlessCockpitAct::UseSkill { slot: 6 }).is_err());
    }

    #[test]
    fn session_disconnect_clears_stale_caches_and_bumps_generation() {
        let bot = Bot::new();
        bot.state.lock().game_loaded = true;
        bot.state.lock().in_game = true;
        let gen_before = {
            let shared = STATE.of(&bot);
            let mut st = lock(&shared);
            st.session_was_in_game = true;
            st.combat_loaded = true;
            st.monsters.push(CockpitMonster {
                map_id: 1,
                name: "Slime".into(),
                hp: 100,
                hp_max: 100,
                level: 1,
                alive: true,
                targeted: false,
            });
            st.quests_loaded = true;
            st.session_gen
        };
        // Simulate disconnect.
        bot.state.lock().in_game = false;
        let v = view_passive(&bot);
        assert!(!v.combat.loaded);
        assert!(v.combat.monsters.is_empty());
        assert!(!v.vault.quests_loaded);
        assert!(v.vitals.is_none());
        assert_ne!(
            lock(&STATE.of(&bot)).session_gen,
            gen_before,
            "disconnect must bump session_gen to reject late workers"
        );
    }

    #[test]
    fn actions_deserialize_from_kebab_case_shell_json() {
        let parsed: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"set-pane","pane":"combat","layout":"wide"}"#).unwrap();
        assert_eq!(
            parsed,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Combat,
                layout: CockpitLayout::Wide,
            })
        );
        let parsed: HeadlessCockpitAct = serde_json::from_str(r#"{"action":"use-skill","slot":3}"#).unwrap();
        assert_eq!(parsed, HeadlessCockpitAct::UseSkill { slot: 3 });
        let parsed: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"complete-quest","id":1234,"reward":null}"#).unwrap();
        assert_eq!(
            parsed,
            HeadlessCockpitAct::CompleteQuest(CockpitQuestCompleteReq { id: 1234, reward: None })
        );
        let parsed: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"equip-loadout","id":"cbo:Solo","stop":true}"#).unwrap();
        assert_eq!(
            parsed,
            HeadlessCockpitAct::EquipLoadout(CockpitEquipReq {
                id: "cbo:Solo".into(),
                stop: true,
            })
        );
    }

    #[test]
    fn polling_gates_on_visible_and_hidden_tab_with_live_host_and_keeps_idle_revision_stable() {
        let bot = Bot::new();
        let host = CountingHost::new();
        bot.flash.set_host(Some(host.clone()));
        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.hidden_tab = false;
        }

        // Non-headless Ruffle tab (`headless_mode == false`) must perform zero cockpit polls,
        // even on explicit Refresh.
        let _ = view(&bot);
        act(&bot, HeadlessCockpitAct::Refresh).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            host.snapshot_reads(),
            0,
            "non-headless Ruffle tab must perform zero cockpit polls"
        );
        assert!(lock(&STATE.of(&bot)).fast_at.is_none());

        // Hidden tab (`hidden_tab == true`) must perform zero cockpit Snapshot polls even with
        // Headless Mode on.
        bot.options.write().headless_mode = true;
        bot.state.lock().hidden_tab = true;
        let _ = view(&bot);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(host.snapshot_reads(), 0, "hidden_tab must block polling");
        assert!(lock(&STATE.of(&bot)).fast_at.is_none());

        // Visible flag off (`visible == false`) must also perform zero cockpit polls even when tab is shown.
        bot.state.lock().hidden_tab = false;
        act(&bot, HeadlessCockpitAct::SetVisible { visible: false }).unwrap();
        let _ = view(&bot);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(host.snapshot_reads(), 0, "SetVisible(false) must block polling");
        assert!(lock(&STATE.of(&bot)).fast_at.is_none());

        // Re-enabling visibility triggers the Tier-1 fast poll, while `refreshing` stays false
        // so routine background polls do not churn SSE revisions.
        act(&bot, HeadlessCockpitAct::SetVisible { visible: true }).unwrap();
        let during_poll = view(&bot);
        assert!(!during_poll.refreshing, "routine poll must not toggle refreshing");
        let deadline = Instant::now() + Duration::from_secs(2);
        while host.snapshot_reads() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(host.snapshot_reads() > 0, "visible in-game tab with host should poll");

        // Wait for worker completion, then verify two consecutive idle views serialize identically.
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock(&STATE.of(&bot)).fast_in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let first = serde_json::to_string(&view(&bot)).unwrap();
        let second = serde_json::to_string(&view(&bot)).unwrap();
        assert_eq!(first, second, "idle view must produce stable SSE revisions");

        // Stale-generation write rejection while in_game == true (simulating reconnect into a new
        // session after session_gen bumped, so the worker runs past `!still_in_game` and hits the
        // generation check).
        bot.state.lock().in_game = false;
        let after_dc = view_passive(&bot);
        assert!(after_dc.vitals.is_none());
        bot.state.lock().in_game = true;
        let _ = view_passive(&bot);
        let shared = STATE.of(&bot);
        let (stale_session_gen, current_session_gen, stale_fast_gen, current_fast_gen) = {
            let mut st = lock(&shared);
            st.fast = None;
            st.fast_in_flight = true;
            let stale_fast_gen = st.fast_gen;
            st.invalidate_fast();
            (
                st.session_gen.wrapping_sub(1),
                st.session_gen,
                stale_fast_gen,
                st.fast_gen,
            )
        };
        // Orthogonal check 1: matching fast_gen, stale session_gen -> must be discarded.
        spawn_due_refreshes(
            &bot,
            &shared,
            DueRefreshes {
                session_gen: stale_session_gen,
                fast: Some(current_fast_gen),
                ..DueRefreshes::default()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock(&shared).fast_in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!lock(&shared).fast_in_flight);
        assert!(
            lock(&shared).fast.is_none(),
            "stale session_gen worker must not write into fresh session"
        );

        // Same session_gen, but stale fast_gen after invalidation: must also be discarded.
        lock(&shared).fast_in_flight = true;
        spawn_due_refreshes(
            &bot,
            &shared,
            DueRefreshes {
                session_gen: current_session_gen,
                fast: Some(stale_fast_gen),
                ..DueRefreshes::default()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock(&shared).fast_in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!lock(&shared).fast_in_flight);
        assert!(
            lock(&shared).fast.is_none(),
            "stale fast_gen worker must not overwrite invalidated fast cache"
        );
    }

    #[test]
    fn streamer_mode_room_prefix_does_not_corrupt_longer_room_number() {
        let bot = Bot::new();
        bot.options.write().streamer_mode = true;
        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.username = Some("Questwalker".into());
            s.map_name = Some("battleon-1".into());
        }
        if let Some(heard) = chat::from_message("%xt%chatm%-1%zone~meet at battleon-12345%Moonfarer%") {
            bot.chat.record(heard, Some("Questwalker"), "battleon");
        }
        {
            let shared = STATE.of(&bot);
            let mut st = lock(&shared);
            st.session_was_in_game = true;
            st.session_username = Some("Questwalker".into());
            st.last_join_target = Some("battleon-12345".into());
            st.set_outcome(CockpitOutcomeArea::Move, "Joining battleon-12345…", CockpitTone::Muted);
        }
        let v = view_passive(&bot);
        assert_eq!(v.outcome.as_ref().unwrap().text, "Joining battleon…");
        assert_eq!(v.chat.lines[0].text, "meet at battleon");
    }

    #[test]
    fn equip_loadout_rejects_empty_id() {
        let bot = Bot::new();
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::EquipLoadout(CockpitEquipReq {
                    id: "  ".into(),
                    stop: false,
                })
            )
            .is_err()
        );
    }

    #[test]
    fn drop_summary_reports_ac_pickups_during_reject_all() {
        let only_ac = DropOutcome {
            picked: vec!["AC Token".into()],
            rejected: Vec::new(),
            left: Vec::new(),
        };
        let (text, tint) = format_drop_summary(&only_ac);
        assert_eq!(text, "Picked up AC Token");
        assert_eq!(tint, CockpitTone::Success);

        let mixed = DropOutcome {
            picked: vec!["AC Token".into()],
            rejected: vec!["Junk 1".into(), "Junk 2".into()],
            left: Vec::new(),
        };
        let (text, tint) = format_drop_summary(&mixed);
        assert_eq!(text, "Rejected 2, picked up 1 AC");
        assert_eq!(tint, CockpitTone::Success);
    }

    #[test]
    fn log_lines_cap_oversized_entries() {
        let bot = Bot::new();
        bot.log("x".repeat(MAX_LOG_LINE_CHARS + 200));
        let v = view_passive(&bot);
        assert_eq!(v.logs.len(), 1);
        assert_eq!(v.logs[0].text.chars().count(), MAX_LOG_LINE_CHARS);
        assert!(v.logs[0].text.ends_with('…'));
    }

    #[test]
    fn login_and_relogin_validate_stage_and_pause_requires_running_script() {
        let bot = Bot::new();
        servers::set_login_info(&bot, "Questwalker", "secret");
        assert!(
            act(&bot, HeadlessCockpitAct::Relogin).is_err(),
            "cannot relogin while logged out"
        );
        assert!(act(&bot, HeadlessCockpitAct::ScriptPause).is_err());
        assert!(act(&bot, HeadlessCockpitAct::ScriptResume).is_err());

        bot.state.lock().in_game = true;
        assert!(
            act(&bot, HeadlessCockpitAct::LogIn).is_err(),
            "cannot login when already in game"
        );
    }

    #[test]
    fn narrow_vault_sub_tabs_gate_quests_and_options_separately() {
        let mut st = State {
            layout: CockpitLayout::Wide,
            pane: CockpitPane::Vault,
            vault_tab: CockpitVaultTab::DropsQuests,
            ..State::default()
        };
        assert!(st.vault_pane_active());
        assert!(!st.options_pane_active(), "Wide keeps Vault and Options separate");
        assert!(!st.bag_view_active());
        assert!(!st.bank_view_active());

        // Switching to Bag inside Vault pauses quests polling and activates on-demand Bag.
        st.vault_tab = CockpitVaultTab::Bag;
        assert!(!st.vault_pane_active());
        assert!(st.bag_view_active());
        assert!(!st.bank_view_active());

        // Wide normalizes CockpitVaultTab::Options back to DropsQuests because Options has its
        // own top-level chip.
        st.vault_tab = CockpitVaultTab::Options;
        assert_eq!(st.effective_vault_tab(), CockpitVaultTab::DropsQuests);
        assert!(st.vault_pane_active());
        assert!(!st.options_pane_active());

        // Narrow keeps Drops & Quests, Bag, Bank, and Opts as distinct 4-way sub-tabs.
        st.layout = CockpitLayout::Narrow;
        st.pane = CockpitPane::Vault;
        st.vault_tab = CockpitVaultTab::DropsQuests;
        assert!(st.vault_pane_active());
        assert!(!st.options_pane_active());

        st.vault_tab = CockpitVaultTab::Options;
        assert!(!st.vault_pane_active());
        assert!(st.options_pane_active());

        st.pane = CockpitPane::Overview;
        assert!(!st.vault_pane_active());
        assert!(!st.options_pane_active());
        assert!(
            !st.combat_pane_active(),
            "Narrow Overview does not poll monsters/skills"
        );
        assert!(
            st.cells_pane_active(),
            "Narrow Overview Quick Move dropdown must fetch map cells"
        );
    }

    #[test]
    fn narrow_set_pane_options_selects_vault_options_subtab_and_invalidates_loadouts() {
        let bot = Bot::new();
        let shared = STATE.of(&bot);
        {
            let mut st = lock(&shared);
            st.quests_at = Some(Instant::now());
            st.loadouts_at = Some(Instant::now());
        }
        act(
            &bot,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Vault,
                layout: CockpitLayout::Narrow,
            }),
        )
        .unwrap();
        {
            let st = lock(&shared);
            assert!(
                st.quests_at.is_none(),
                "Narrow Drops & Quests must invalidate quests_at"
            );
            assert!(
                st.loadouts_at.is_some(),
                "Drops & Quests sub-tab should not needlessly invalidate loadouts_at"
            );
        }
        // Sending SetPane(Options, Narrow) directly must route to Vault -> Options and invalidate loadouts.
        act(
            &bot,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Options,
                layout: CockpitLayout::Narrow,
            }),
        )
        .unwrap();
        {
            let st = lock(&shared);
            assert_eq!(st.pane, CockpitPane::Vault);
            assert_eq!(st.vault_tab, CockpitVaultTab::Options);
            assert!(
                st.loadouts_at.is_none(),
                "SetPane(Options, Narrow) must invalidate loadouts_at"
            );
        }
        // Reset and verify SetVaultTab(Options) also invalidates loadouts_at.
        lock(&shared).loadouts_at = Some(Instant::now());
        act(
            &bot,
            HeadlessCockpitAct::SetVaultTab {
                tab: CockpitVaultTab::Options,
            },
        )
        .unwrap();
        assert!(
            lock(&shared).loadouts_at.is_none(),
            "Switching to Opts sub-tab must invalidate loadouts_at"
        );
    }

    #[test]
    fn m4_vault_actions_deserialize_from_kebab_case_json() {
        let tab: HeadlessCockpitAct = serde_json::from_str(r#"{"action":"set-vault-tab","tab":"bank"}"#).unwrap();
        assert_eq!(
            tab,
            HeadlessCockpitAct::SetVaultTab {
                tab: CockpitVaultTab::Bank
            }
        );
        let search: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"set-vault-search","container":"bank","query":"dauntless"}"#).unwrap();
        assert_eq!(
            search,
            HeadlessCockpitAct::SetVaultSearch(CockpitVaultSearchReq {
                container: CockpitVaultContainer::Bank,
                query: "dauntless".into(),
            })
        );
        let equip: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"equip-item","container":"bank","id":42,"name":"NSoD","stop":true}"#)
                .unwrap();
        assert_eq!(
            equip,
            HeadlessCockpitAct::EquipItem(CockpitVaultItemReq {
                container: CockpitVaultContainer::Bank,
                id: 42,
                name: "NSoD".into(),
                stop: true,
            })
        );
        let load: HeadlessCockpitAct = serde_json::from_str(r#"{"action":"load-bank","stop":false}"#).unwrap();
        assert_eq!(load, HeadlessCockpitAct::LoadBank { stop: false });
        let ac_misc: HeadlessCockpitAct = serde_json::from_str(r#"{"action":"deposit-ac-misc","stop":true}"#).unwrap();
        assert_eq!(ac_misc, HeadlessCockpitAct::DepositAcMisc { stop: true });
        let save: HeadlessCockpitAct =
            serde_json::from_str(r#"{"action":"save-loadout","name":"Farm","scope":"army","replace":true}"#).unwrap();
        assert_eq!(
            save,
            HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                name: "Farm".into(),
                scope: CockpitLoadoutScope::Army,
                replace: true,
            })
        );
        let dismiss: HeadlessCockpitAct = serde_json::from_str(r#"{"action":"dismiss-loadout-overwrite"}"#).unwrap();
        assert_eq!(dismiss, HeadlessCockpitAct::DismissLoadoutOverwrite);
    }

    #[test]
    fn vault_bag_and_bank_are_strictly_on_demand_with_no_background_polling_or_auto_bank_load() {
        struct VaultCountingHost {
            bag_reads: AtomicUsize,
            bank_reads: AtomicUsize,
            bank_opens: AtomicUsize,
        }
        impl FlashHost for VaultCountingHost {
            fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
                if name == "callGameFunction"
                    && matches!(args.first(), Some(FlashArg::String(p)) if p.contains("Bank") || p.contains("bank"))
                {
                    self.bank_opens.fetch_add(1, Ordering::SeqCst);
                }
                if name == "getMany"
                    && let Some(FlashArg::Object(paths)) = args.first()
                {
                    let mut map = serde_json::Map::new();
                    map.insert("bagSlots".into(), serde_json::json!(40));
                    map.insert("bankSlots".into(), serde_json::json!(100));
                    map.insert("houseSlots".into(), serde_json::json!(20));
                    map.insert("bankCount".into(), serde_json::json!(5));
                    for (k, v) in paths {
                        if let FlashArg::String(s) = v {
                            if s == "world.myAvatar.items" {
                                self.bag_reads.fetch_add(1, Ordering::SeqCst);
                                map.insert(
                                    k.clone(),
                                    serde_json::json!([
                                        {
                                            "ItemID": 10,
                                            "sName": "Legion Revenant",
                                            "iQty": 1,
                                            "sType": "Class",
                                            "sES": "ar",
                                            "bEquip": 1,
                                            "EnhLvl": 100,
                                            "EnhPatternID": 6
                                        },
                                        {
                                            "ItemID": 11,
                                            "sName": "Necrotic Sword of Doom",
                                            "iQty": 1,
                                            "sType": "Sword",
                                            "sES": "Weapon",
                                            "bEquip": 0,
                                            "bCoins": 1,
                                            "EnhLvl": 100,
                                            "EnhPatternID": 9,
                                            "ProcID": 14
                                        },
                                        {
                                            "ItemID": 12,
                                            "sName": "ArchPaladin",
                                            "iQty": 1,
                                            "sType": "Class",
                                            "sES": "ar",
                                            "bEquip": 0
                                        }
                                    ]),
                                );
                            } else if s == "world.bankinfo.items" {
                                self.bank_reads.fetch_add(1, Ordering::SeqCst);
                                map.insert(
                                    k.clone(),
                                    serde_json::json!([
                                        {
                                            "ItemID": 20,
                                            "sName": "Vainglory Cape",
                                            "iQty": 1,
                                            "sType": "Cape",
                                            "sES": "ba",
                                            "EnhLvl": 100,
                                            "EnhPatternID": 24
                                        }
                                    ]),
                                );
                            }
                        }
                    }
                    return Ok(serde_json::Value::Object(map).to_string());
                }
                match name {
                    "hasInventoryCategories" => Ok("true".into()),
                    "inventoryBagUsedSlots" => Ok("3".into()),
                    "isNull" => Ok("false".into()),
                    "getGameObject" => match args.first() {
                        Some(FlashArg::String(p)) if p == "world.myAvatar.dataLeaf.intState" => Ok("1".into()),
                        Some(FlashArg::String(p)) if p == "world.myAvatar.objData.strUsername" => {
                            Ok(r#""Questwalker""#.into())
                        }
                        _ => Ok("1".into()),
                    },
                    "snapshot" => {
                        Ok(r#"{"loggedIn":true,"world":true,"avatar":true,"state":1,"loaded":true,"rank":10}"#.into())
                    }
                    _ => Ok("null".into()),
                }
            }
        }

        let bot = Bot::new();
        let host = Arc::new(VaultCountingHost {
            bag_reads: AtomicUsize::new(0),
            bank_reads: AtomicUsize::new(0),
            bank_opens: AtomicUsize::new(0),
        });
        bot.flash.set_host(Some(host.clone()));
        bot.options.write().headless_mode = true;
        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.hidden_tab = false;
            s.username = Some("Questwalker".into());
        }

        // Stay on Drops & Quests: zero Bag or Bank reads!
        act(
            &bot,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Vault,
                layout: CockpitLayout::Wide,
            }),
        )
        .unwrap();
        let _ = view(&bot);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(host.bag_reads.load(Ordering::SeqCst), 0);
        assert_eq!(host.bank_reads.load(Ordering::SeqCst), 0);

        // Open Bag: exactly ONE read, populates items with enhancement labels and bankable rules.
        act(
            &bot,
            HeadlessCockpitAct::SetVaultTab {
                tab: CockpitVaultTab::Bag,
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !view_passive(&bot).vault.bag_loaded && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let v = view(&bot);
        assert!(v.vault.bag_loaded);
        assert_eq!(v.vault.bag_used, 3);
        assert_eq!(v.vault.bag_slots, 40);
        assert_eq!(v.vault.bag_items.len(), 3);
        let lr = v.vault.bag_items.iter().find(|i| i.id == 10).unwrap();
        assert!(lr.equipped);
        assert!(!lr.bankable, "equipped item cannot be banked");
        assert_eq!(lr.enhancement_label, "Lv 100 Wizard");
        let nsod = v.vault.bag_items.iter().find(|i| i.id == 11).unwrap();
        assert_eq!(nsod.enhancement, "Dauntless");
        assert_eq!(nsod.enhancement_label, "Lv 100 Dauntless");
        assert!(nsod.bankable);
        let ap = v.vault.bag_items.iter().find(|i| i.id == 12).unwrap();
        assert!(!ap.bankable, "class cannot be banked when inventory pools are active");
        assert!(!ap.bank_disabled_reason.is_empty());
        assert_eq!(v.vault.equipped.len(), 1);
        assert_eq!(v.vault.equipped[0].name, "Legion Revenant");

        // Repeated view() calls must NOT trigger extra background Bag reads.
        let count_after_open = host.bag_reads.load(Ordering::SeqCst);
        for _ in 0..5 {
            let _ = view(&bot);
        }
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            host.bag_reads.load(Ordering::SeqCst),
            count_after_open,
            "Bag must never poll in the background"
        );

        // Open Bank while bank_loaded == false: NEVER auto-loads bank, zero bank reads!
        act(
            &bot,
            HeadlessCockpitAct::SetVaultTab {
                tab: CockpitVaultTab::Bank,
            },
        )
        .unwrap();
        let _ = view(&bot);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(host.bank_reads.load(Ordering::SeqCst), 0);
        assert_eq!(host.bank_opens.load(Ordering::SeqCst), 0);
        assert!(!view_passive(&bot).vault.bank_loaded);

        // Once the bank is loaded in session, opening Bank reads it once and supports server search.
        bot.state.lock().bank_loaded = true;
        let _ = view(&bot);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !view_passive(&bot).vault.bank_loaded && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let bank_view = view(&bot);
        assert!(bank_view.vault.bank_loaded);
        assert_eq!(bank_view.vault.bank_items.len(), 1);
        assert_eq!(bank_view.vault.bank_items[0].enhancement_label, "Lv 100 Vainglory");

        // Server-side search filters by enhancement name.
        act(
            &bot,
            HeadlessCockpitAct::SetVaultSearch(CockpitVaultSearchReq {
                container: CockpitVaultContainer::Bank,
                query: "dauntless".into(),
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock(&STATE.of(&bot)).bank_in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let filtered = view_passive(&bot);
        assert_eq!(filtered.vault.bank_search, "dauntless");
        assert!(filtered.vault.bank_items.is_empty());
        assert_eq!(filtered.vault.bank_total, 0);
    }

    #[test]
    fn vault_mutations_validate_and_save_loadout_checks_name_and_streamer_clears_overwrite() {
        let bot = Bot::new();
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::EquipItem(CockpitVaultItemReq {
                    container: CockpitVaultContainer::Bag,
                    id: 0,
                    name: "Bad".into(),
                    stop: false,
                })
            )
            .is_err()
        );
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                    name: "   ".into(),
                    scope: CockpitLoadoutScope::Account,
                    replace: false,
                })
            )
            .is_err()
        );
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                    name: "x".repeat(MAX_LOADOUT_NAME_CHARS + 1),
                    scope: CockpitLoadoutScope::Account,
                    replace: false,
                })
            )
            .is_err()
        );

        // Enabling Streamer Mode clears pending overwrite and active server-side Bag/Bank searches.
        {
            let shared = STATE.of(&bot);
            let mut st = lock(&shared);
            st.pending_loadout_overwrite = Some(CockpitLoadoutOverwrite {
                name: "Questwalker Farm".into(),
                scope: CockpitLoadoutScope::Account,
            });
            st.bag_search = "Questwalker".into();
            st.bank_search = "dauntless".into();
        }
        assert!(view_passive(&bot).vault.pending_loadout_overwrite.is_some());
        bot.options.write().streamer_mode = true;
        let scrubbed = view_passive(&bot);
        assert!(scrubbed.vault.pending_loadout_overwrite.is_none());
        assert!(scrubbed.vault.bag_search.is_empty());
        assert!(scrubbed.vault.bank_search.is_empty());

        // Concurrent busy calls must return Err without self-deadlocking `STATE`.
        lock(&STATE.of(&bot)).vault_busy = true;
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::EquipItem(CockpitVaultItemReq {
                    container: CockpitVaultContainer::Bag,
                    id: 10,
                    name: "Blade".into(),
                    stop: false,
                })
            )
            .is_err()
        );
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::MoveItemToBank(CockpitVaultItemReq {
                    container: CockpitVaultContainer::Bag,
                    id: 10,
                    name: "Blade".into(),
                    stop: false,
                })
            )
            .is_err()
        );
        assert!(act(&bot, HeadlessCockpitAct::LoadBank { stop: false }).is_err());
        assert!(act(&bot, HeadlessCockpitAct::DepositAcMisc { stop: false }).is_err());
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::EquipLoadout(CockpitEquipReq {
                    id: "account:Solo".into(),
                    stop: false,
                })
            )
            .is_err()
        );
        lock(&STATE.of(&bot)).vault_busy = false;
        lock(&STATE.of(&bot)).saving_loadout = true;
        assert!(
            act(
                &bot,
                HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                    name: "Solo".into(),
                    scope: CockpitLoadoutScope::Account,
                    replace: false,
                })
            )
            .is_err()
        );
    }

    #[test]
    fn vault_mutations_reject_while_script_runs_and_equip_invalidates_skills_and_save_overwrite_round_trips() {
        let dir = std::env::temp_dir().join(format!("turu-cockpit-m4-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bot = Bot::with_paths(turu_bot::paths::Paths { root: dir.clone() });

        struct M4ActionHost {
            equipped_class_id: std::sync::atomic::AtomicI64,
        }
        impl FlashHost for M4ActionHost {
            fn call(&self, name: &str, args: Vec<FlashArg>) -> Result<String, HostError> {
                let items_json = || {
                    let cur = self.equipped_class_id.load(Ordering::SeqCst);
                    serde_json::json!([
                        {
                            "ItemID": 10,
                            "sName": "Legion Revenant",
                            "iQty": 1,
                            "sType": "Class",
                            "sES": "ar",
                            "bEquip": i32::from(cur == 10),
                            "EnhLvl": 100,
                            "EnhPatternID": 6
                        },
                        {
                            "ItemID": 20,
                            "sName": "ArchPaladin",
                            "iQty": 1,
                            "sType": "Class",
                            "sES": "ar",
                            "bEquip": i32::from(cur == 20),
                            "EnhLvl": 100,
                            "EnhPatternID": 9
                        }
                    ])
                    .to_string()
                };
                match name {
                    "isNull" => Ok("false".into()),
                    "isActionAvailable" => Ok("true".into()),
                    "selectArrayObjectsWhere" => Ok(items_json()),
                    "getGameObjectS" => Ok(r#""Questwalker""#.into()),
                    "callGameFunction" => {
                        if matches!(args.first(), Some(FlashArg::String(fn_name)) if fn_name == "sfc.sendString")
                            && matches!(args.get(1), Some(FlashArg::String(pkt)) if pkt.contains("%equipItem%"))
                        {
                            self.equipped_class_id.store(20, Ordering::SeqCst);
                        }
                        Ok("true".into())
                    }
                    "getGameObject" => match args.first() {
                        Some(FlashArg::String(p)) if p == "world.myAvatar.dataLeaf.intState" => Ok("1".into()),
                        Some(FlashArg::String(p)) if p == "world.myAvatar.objData.strUsername" => {
                            Ok(r#""Questwalker""#.into())
                        }
                        Some(FlashArg::String(p)) if p == "world.myAvatar.items" => Ok(items_json()),
                        Some(FlashArg::String(p)) if p.starts_with("world.lock.") => Ok(r#"{"ts":0,"cd":0}"#.into()),
                        _ => Ok("1".into()),
                    },
                    "snapshot" => {
                        Ok(r#"{"loggedIn":true,"world":true,"avatar":true,"state":1,"loaded":true,"rank":10}"#.into())
                    }
                    _ => Ok("null".into()),
                }
            }
        }

        let host = Arc::new(M4ActionHost {
            equipped_class_id: std::sync::atomic::AtomicI64::new(10),
        });
        bot.flash.set_host(Some(host));
        bot.options.write().headless_mode = true;
        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.username = Some("Questwalker".into());
        }
        // Enter the in-game session so subsequent actions share its `session_gen`.
        let _ = view_passive(&bot);

        // 1. Running script blocks all mutating Vault actions when `stop: false`.
        let script_path = dir.join("busy.ts");
        std::fs::write(
            &script_path,
            "import { bot } from \"turu\";\nexport default function main(): void { while (true) bot.sleep(50); }\n",
        )
        .unwrap();
        bot.scripts.load(&script_path);
        turu_bot::script::start_silent(&bot).unwrap();
        // `is_running` is true from the start, before the script is compiled: wait for its `main`.
        let wait_start = Instant::now();
        while bot.scripts.status() != turu_bot::script::ScriptStatus::Running
            && wait_start.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(bot.scripts.status(), turu_bot::script::ScriptStatus::Running);

        for action in [
            HeadlessCockpitAct::EquipItem(CockpitVaultItemReq {
                container: CockpitVaultContainer::Bag,
                id: 20,
                name: "ArchPaladin".into(),
                stop: false,
            }),
            HeadlessCockpitAct::MoveItemToBank(CockpitVaultItemReq {
                container: CockpitVaultContainer::Bag,
                id: 20,
                name: "ArchPaladin".into(),
                stop: false,
            }),
            HeadlessCockpitAct::MoveItemToBag(CockpitVaultItemReq {
                container: CockpitVaultContainer::Bank,
                id: 20,
                name: "ArchPaladin".into(),
                stop: false,
            }),
            HeadlessCockpitAct::LoadBank { stop: false },
            HeadlessCockpitAct::DepositAcMisc { stop: false },
        ] {
            assert!(
                act(&bot, action).is_err(),
                "mutating vault action must reject with stop=false while a script runs"
            );
        }
        assert!(
            bot.scripts.is_running(),
            "the script ended by itself: {:?}",
            bot.scripts.last_end()
        );
        turu_bot::script::stop(&bot);
        let wait_stop = Instant::now();
        while bot.scripts.is_running() && wait_stop.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!bot.scripts.is_running(), "Stop must end the script");

        // 2. EquipItem invalidates 1-5 skills and immediately updates equipped_class / vitals.class_name.
        {
            let shared = STATE.of(&bot);
            let mut st = lock(&shared);
            st.skills_loaded = true;
            st.skills_class = Some("Legion Revenant".into());
        }
        act(
            &bot,
            HeadlessCockpitAct::EquipItem(CockpitVaultItemReq {
                container: CockpitVaultContainer::Bag,
                id: 20,
                name: "ArchPaladin".into(),
                stop: false,
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&STATE.of(&bot)).vault_busy && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !lock(&STATE.of(&bot)).skills_loaded,
            "EquipItem must invalidate cached 1-5 skill bar"
        );
        let after_equip = view_passive(&bot);
        assert_eq!(after_equip.options.equipped_class.as_deref(), Some("ArchPaladin"));
        assert_eq!(
            after_equip.vitals.as_ref().and_then(|v| v.class_name.as_deref()),
            Some("ArchPaladin")
        );

        // 3. SaveLoadout overwrite lifecycle: first save increments loadout_save_seq, second without
        //    replace sets pending_loadout_overwrite, Dismiss clears it, replace: true saves again.
        act(
            &bot,
            HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                name: "Solo".into(),
                scope: CockpitLoadoutScope::Account,
                replace: false,
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&STATE.of(&bot)).saving_loadout && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let v1 = view_passive(&bot);
        assert_eq!(v1.vault.loadout_save_seq, 1);
        assert!(v1.vault.pending_loadout_overwrite.is_none());

        act(
            &bot,
            HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                name: "Solo".into(),
                scope: CockpitLoadoutScope::Account,
                replace: false,
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&STATE.of(&bot)).saving_loadout && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let v2 = view_passive(&bot);
        assert_eq!(v2.vault.loadout_save_seq, 1);
        assert_eq!(
            v2.vault.pending_loadout_overwrite,
            Some(CockpitLoadoutOverwrite {
                name: "Solo".into(),
                scope: CockpitLoadoutScope::Account,
            })
        );

        act(&bot, HeadlessCockpitAct::DismissLoadoutOverwrite).unwrap();
        assert!(view_passive(&bot).vault.pending_loadout_overwrite.is_none());

        act(
            &bot,
            HeadlessCockpitAct::SaveLoadout(CockpitSaveLoadoutReq {
                name: "Solo".into(),
                scope: CockpitLoadoutScope::Account,
                replace: true,
            }),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&STATE.of(&bot)).saving_loadout && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let v3 = view_passive(&bot);
        assert_eq!(v3.vault.loadout_save_seq, 2);
        assert!(v3.vault.pending_loadout_overwrite.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_bank_preview_surfaces_enhancement_names_and_caps_at_max_items() {
        let mut items = Vec::new();
        for id in 1..=(reads::MAX_INVENTORY_ITEMS as i64 + 10) {
            items.push(GearItem {
                id,
                name: format!("Blade {id}"),
                category: "Sword".into(),
                slot: GearSlot::Weapon,
                equipped: false,
                place: GearPlace::Bank,
                enhancement_level: 100,
                enhancement_pattern_id: 9,
                proc_id: if id == 1 { 14 } else { 0 },
                enhancement: if id == 1 { "Dauntless".into() } else { "Lucky".into() },
            });
        }
        let gear = GearFile {
            username: "Questwalker".into(),
            saved_at: 1_000,
            bank_as_of: Some(1_000),
            items,
        };
        let (rows, total, as_of) = cached_bank_preview(&gear, "");
        assert_eq!(rows.len(), reads::MAX_INVENTORY_ITEMS);
        assert_eq!(total as usize, reads::MAX_INVENTORY_ITEMS + 10);
        assert_eq!(as_of, Some(1_000));

        let (dauntless, count, _) = cached_bank_preview(&gear, "dauntless");
        assert_eq!(count, 1);
        assert_eq!(dauntless[0].id, 1);
        assert_eq!(dauntless[0].enhancement_label, "Lv 100 Dauntless");

        let (by_label, label_count, _) = cached_bank_preview(&gear, "Lv 100 Dauntless");
        assert_eq!(label_count, 1);
        assert_eq!(by_label[0].id, 1);

        let (by_cat, cat_count, _) = cached_bank_preview(&gear, "sword");
        assert_eq!(by_cat.len(), reads::MAX_INVENTORY_ITEMS);
        assert_eq!(cat_count as usize, reads::MAX_INVENTORY_ITEMS + 10);
    }

    #[test]
    fn synchronous_validation_errors_surface_inline_outcome() {
        let bot = Bot::new();
        let err = act(
            &bot,
            HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                map: "battleon%xt%bad".into(),
                cell: String::new(),
                pad: String::new(),
            }),
        );
        assert!(err.is_err());
        let outcome = view_passive(&bot).outcome.expect("validation error sets Move outcome");
        assert_eq!(outcome.area, CockpitOutcomeArea::Move);
        assert_eq!(outcome.tint, CockpitTone::Warning);

        let chat_err = act(
            &bot,
            HeadlessCockpitAct::SendChat(CockpitChatReq {
                channel: String::new(),
                to: None,
                text: "/dance".into(),
            }),
        );
        assert!(chat_err.is_err());
        let outcome = view_passive(&bot)
            .outcome
            .expect("chat validation error sets Chat outcome");
        assert_eq!(outcome.area, CockpitOutcomeArea::Chat);
        assert_eq!(outcome.tint, CockpitTone::Warning);
    }

    #[test]
    fn windowless_protocol_tab_hidden_policy_blocks_polling() {
        // Standalone non-shell runs (`turu-headless` sets `hidden_tab = true`) must count as
        // hidden on both Ruffle and Protocol so no cockpit polls ever launch without a UI.
        assert!(is_tab_hidden(false, true));
        assert!(!is_tab_hidden(false, false));
        assert!(
            is_tab_hidden(true, true),
            "windowless Protocol (turu-headless) must stay hidden when hidden_tab is true"
        );
        assert!(!is_tab_hidden(true, false));
    }

    #[test]
    fn preferred_relogin_server_prefers_configured_quiet_server_and_never_hardcodes_crowded() {
        let bot = Bot::new();
        let mut opts = BotOptions {
            relogin_server: String::new(),
            ..BotOptions::default()
        };
        assert_eq!(
            preferred_relogin_server(&bot, &opts),
            None,
            "unset server must stay None rather than hardcoding a crowded server"
        );

        opts.relogin_server = "Twig".into();
        assert_eq!(preferred_relogin_server(&bot, &opts).as_deref(), Some("Twig"));
    }

    #[test]
    fn rapid_tab_switching_keeps_per_tab_state_isolated() {
        let bot_a = Bot::new();
        let bot_b = Bot::new();
        for (bot, name, map) in [
            (&bot_a, "Questwalker", "battleon-101"),
            (&bot_b, "Moonfarer", "yulgar-202"),
        ] {
            bot.options.write().headless_mode = true;
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = true;
            s.username = Some(name.into());
            s.map_name = Some(map.into());
        }

        act(
            &bot_a,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Combat,
                layout: CockpitLayout::Narrow,
            }),
        )
        .unwrap();
        act(
            &bot_b,
            HeadlessCockpitAct::SetPane(CockpitPaneReq {
                pane: CockpitPane::Chat,
                layout: CockpitLayout::Wide,
            }),
        )
        .unwrap();
        lock(&STATE.of(&bot_a)).set_outcome(CockpitOutcomeArea::Move, "Joined battleon-101", CockpitTone::Success);

        for _ in 0..5 {
            let va = view_passive(&bot_a);
            let vb = view_passive(&bot_b);
            assert_eq!(va.pane, CockpitPane::Combat);
            assert_eq!(va.layout, CockpitLayout::Narrow);
            assert_eq!(va.vitals.as_ref().unwrap().map, "battleon-101");
            assert_eq!(va.outcome.as_ref().unwrap().text, "Joined battleon-101");

            assert_eq!(vb.pane, CockpitPane::Chat);
            assert_eq!(vb.layout, CockpitLayout::Wide);
            assert_eq!(vb.vitals.as_ref().unwrap().map, "yulgar-202");
            assert!(vb.outcome.is_none());
        }
    }

    #[test]
    fn long_names_and_error_banners_truncate_and_mask_cleanly() {
        let bot = Bot::new();
        bot.options.write().streamer_mode = true;
        let long_name = "QuestwalkerOfTheEternalShadowbladeOrder1234567890ABCDEF";
        servers::set_login_info(&bot, long_name, "secret");
        {
            let mut s = bot.state.lock();
            s.game_loaded = true;
            s.in_game = false;
            s.ever_in_game = true;
        }
        let long_err = format!("Login failed for {long_name}: {}", "detail ".repeat(40));
        lock(&STATE.of(&bot)).last_login_error = Some(long_err);

        let v = view_passive(&bot);
        assert_eq!(v.stage, CockpitStage::Disconnected);
        let banner = v.error_banner.as_deref().expect("error banner present");
        assert!(!banner.contains(long_name), "character name leaked in banner: {banner}");
        assert!(
            banner.chars().count() <= MAX_DETAIL_CHARS,
            "banner exceeded cap: {}",
            banner.chars().count()
        );
    }

    #[test]
    fn offline_stage_status_reports_retry_backoff_for_both_disconnected_and_initial_login() {
        assert_eq!(
            offline_stage_status(CockpitStage::Disconnected, true, false, true),
            ("Disconnected · retrying relogin…".into(), CockpitTone::Warning)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::Disconnected, true, true, true),
            ("Disconnected · retrying relogin…".into(), CockpitTone::Warning)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::Disconnected, false, true, true),
            ("Disconnected".into(), CockpitTone::Danger)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::LoggedOut, true, true, true),
            ("Retrying login…".into(), CockpitTone::Warning)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::LoggedOut, true, false, true),
            ("Retrying login…".into(), CockpitTone::Warning)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::LoggedOut, false, true, true),
            ("Logged out".into(), CockpitTone::Muted)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::LoggedOut, false, false, true),
            ("Not logged in".into(), CockpitTone::Muted)
        );
        assert_eq!(
            offline_stage_status(CockpitStage::LoggedOut, false, false, false),
            ("At the login screen".into(), CockpitTone::Muted)
        );
    }
}
