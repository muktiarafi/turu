//! Headless Live Cockpit (`Model::HeadlessCockpit`, `docs/HEADLESS_COCKPIT_PROPOSAL.md`, M0):
//! live single-bot operational telemetry and quick controls shown over the viewport while a tab
//! runs in Headless Ruffle (`Headless · Standard`) or Headless Lite (`Headless · Lite`).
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
use turu_bot::api::{self, combat, map, monsters, player, send, servers, wait};
use turu_bot::by_hand::{self, Wanted};
use turu_bot::chat;
use turu_bot::control::Topics;
use turu_bot::gear::Slot as GearSlot;
use turu_bot::loadouts::{self, ItemPlace as BotItemPlace};
use turu_bot::monitor::snapshot::{BotState, Snapshot};
use turu_bot::options::BotOptions;
use turu_bot::reads;
use turu_bot::stats::{self as bot_stats, RateUnit};
use turu_bot::vault;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CockpitVault {
    pub drops: Vec<CockpitDrop>,
    pub quests: Vec<CockpitQuest>,
    pub quests_loaded: bool,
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
}

impl ManualRefresh {
    fn any(self) -> bool {
        self.fast || self.combat || self.quests || self.options
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

struct State {
    visible: bool,
    pane: CockpitPane,
    layout: CockpitLayout,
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

    fn combat_pane_active(&self) -> bool {
        self.layout == CockpitLayout::Wide || self.pane == CockpitPane::Combat
    }

    /// Map cell names back the Quick Move Jump dropdown, shown on Wide (left column) and Narrow
    /// `Overview` (as well as `Combat`).
    fn cells_pane_active(&self) -> bool {
        self.combat_pane_active() || self.pane == CockpitPane::Overview
    }

    fn vault_pane_active(&self) -> bool {
        self.pane == CockpitPane::Vault || (self.layout == CockpitLayout::Narrow && self.pane == CockpitPane::Options)
    }

    fn options_pane_active(&self) -> bool {
        self.pane == CockpitPane::Options || (self.layout == CockpitLayout::Narrow && self.pane == CockpitPane::Vault)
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
            "Headless Lite".to_owned()
        } else {
            "Headless Mode".to_owned()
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
    let gear_class = bot
        .gear
        .last()
        .and_then(|g| g.worn(GearSlot::Class).map(|item| item.name.clone()));

    let chat_available = bot.flash.player_packets();
    let chat_end = bot.chat.end();
    let chat_from = chat_end.saturating_sub(MAX_CHAT_LINES as u64);
    let chat_since = bot.chat.since(chat_from, MAX_CHAT_LINES);

    // Read & update per-tab cockpit cache under one short lock, then drop before spawning.
    let shared = STATE.of(bot);
    let (
        pane,
        layout,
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
        }

        let refreshing = st.manual_refresh.any();
        let raw_outcome = st.outcome.as_ref().map(|o| o.outcome.clone());
        let last_join_target = st.last_join_target.clone();
        let equipped_class = gear_class;

        (
            st.pane,
            st.layout,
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
            equipped_class,
            st.loadouts.clone(),
            st.loadouts_loaded,
            st.equipping,
            unread_chat,
            due,
        )
    };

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

    // Ruffle tabs can relogin even after a hand-login (Flash keeps loginInfo); Protocol needs
    // saved login info.
    let can_relog = in_game && !relogging && (has_login || !protocol);

    HeadlessCockpitView {
        backend,
        backend_label: if protocol {
            "Headless · Lite".to_owned()
        } else {
            "Headless · Standard".to_owned()
        },
        backend_short: if protocol {
            "Lite".to_owned()
        } else {
            "Headless".to_owned()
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
        vault: CockpitVault {
            drops: drops_raw,
            quests: quests_cached,
            quests_loaded,
        },
        options,
    }
}

/// Runs a typed cockpit action (`POST /models/headless-cockpit/do`). Returns at once; work that
/// touches the game runs on a bot thread via `spawn_action_for`.
pub fn act(bot: &Arc<Bot>, action: HeadlessCockpitAct) -> Result<(), String> {
    let shared = STATE.of(bot);
    match action {
        HeadlessCockpitAct::SetPane(req) => {
            let mut st = lock(&shared);
            st.pane = req.pane;
            st.layout = req.layout;
            if req.pane == CockpitPane::Chat {
                st.chat_read_cursor = bot.chat.end();
                st.chat_cursor_initialized = true;
            }
            // Invalidate every newly-active lazy pane's timestamp so the next view triggers promptly
            // (including both quests and loadouts when Narrow merges Vault & Opts).
            if st.combat_pane_active() && (req.pane == CockpitPane::Combat || !st.combat_loaded) {
                st.combat_at = None;
            }
            if st.vault_pane_active() {
                st.quests_at = None;
            }
            if st.options_pane_active() {
                st.loadouts_at = None;
            }
        }
        HeadlessCockpitAct::SetVisible { visible } => {
            lock(&shared).visible = visible;
        }
        HeadlessCockpitAct::Refresh => {
            let (in_game, state_hidden_tab) = {
                let s = bot.state.lock();
                (s.in_game, s.hidden_tab)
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
                }
                due
            };
            spawn_due_refreshes(bot, &shared, due);
        }
        HeadlessCockpitAct::ClearOutcome => {
            lock(&shared).outcome = None;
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
                return Err("Headless Lite has no Flash viewport to show".into());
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
                    Ok(q) if q.done => guard.set_outcome(
                        CockpitOutcomeArea::Quests,
                        format!("Turned in {}", q.name),
                        CockpitTone::Success,
                    ),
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
    {
        let mut st = lock(shared);
        if st.equipping {
            return Err("Already equipping a loadout".into());
        }
        st.equipping = true;
        st.set_outcome(
            CockpitOutcomeArea::Loadouts,
            format!("Equipping {display_name}…"),
            CockpitTone::Muted,
        );
    }
    let guard = FlagGuard::new(shared.clone(), |s| s.equipping = false);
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
                let note = super::loadouts::equip_outcome(&set.name, &report);
                let tint = match note.tint {
                    super::scheduler::Tint::Success => CockpitTone::Success,
                    super::scheduler::Tint::Warning => CockpitTone::Warning,
                    super::scheduler::Tint::Danger => CockpitTone::Danger,
                    super::scheduler::Tint::Plain | super::scheduler::Tint::Muted => CockpitTone::Muted,
                };
                let mut st_guard = lock(&st);
                st_guard.invalidate_loadouts();
                st_guard.invalidate_skills();
                st_guard.set_outcome(CockpitOutcomeArea::Loadouts, note.text, tint);
            }
            Err(e) => {
                lock(&st).set_outcome(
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
    fn narrow_vault_segment_activates_both_vault_and_options_tier2_pollers() {
        let mut st = State {
            layout: CockpitLayout::Wide,
            pane: CockpitPane::Vault,
            ..State::default()
        };
        assert!(st.vault_pane_active());
        assert!(!st.options_pane_active(), "Wide keeps Vault and Options separate");

        st.layout = CockpitLayout::Narrow;
        st.pane = CockpitPane::Vault;
        assert!(st.vault_pane_active());
        assert!(
            st.options_pane_active(),
            "Narrow merges Vault & Opts into one segment, so both poll lazily"
        );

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
    fn narrow_set_pane_vault_invalidates_both_quests_and_loadouts_timestamps() {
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
        let st = lock(&shared);
        assert!(st.quests_at.is_none(), "Narrow Vault & Opts must invalidate quests_at");
        assert!(
            st.loadouts_at.is_none(),
            "Narrow Vault & Opts must invalidate loadouts_at"
        );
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
