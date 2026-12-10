//! Plugins > Daily Tracker view model (`Model::DailyTracker`): tracks daily, weekly, and ultra
//! boss quest completion for this tab's character, persists user customizations
//! (`daily-tracker.json`), and launches or queues scripts via `ScriptRepo` and `Scheduler`.
//!
//! Never calls Flash or blocks on file I/O while holding the state lock or from `view()`.

use super::Control;
use super::scheduler::{Note, Tint};
use super::tab_state::{PerTab, lock};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::daily_tracker::{
    self, BUILTIN_QUESTS, Cadence, Category, Config, CustomQuest, LOO_FIRST_ID, LOO_LAST_ID, LOO_SCRIPT, QuestStatus,
    UltraFamily,
};
use turu_bot::events::BotEvent;

/// How old a refresh may be before an open tracker refreshes automatically while logged in.
const AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Typed cadence for generated shell models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(C)]
pub enum CadenceView {
    Daily,
    Weekly,
    OneTimeChain,
}

impl From<Cadence> for CadenceView {
    fn from(c: Cadence) -> Self {
        match c {
            Cadence::Daily => Self::Daily,
            Cadence::Weekly => Self::Weekly,
            Cadence::OneTimeChain => Self::OneTimeChain,
        }
    }
}

impl From<CadenceView> for Cadence {
    fn from(c: CadenceView) -> Self {
        match c {
            CadenceView::Daily => Self::Daily,
            CadenceView::Weekly => Self::Weekly,
            CadenceView::OneTimeChain => Self::OneTimeChain,
        }
    }
}

/// Typed category for generated shell models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(C)]
pub enum CategoryView {
    Resources,
    Classes,
    LordOfOrder,
    UltraDaily,
    UltraWeekly,
    Custom,
}

impl CategoryView {
    #[must_use]
    pub fn label(self) -> &'static str {
        Category::from(self).label()
    }
}

impl From<Category> for CategoryView {
    fn from(c: Category) -> Self {
        match c {
            Category::Resources => Self::Resources,
            Category::Classes => Self::Classes,
            Category::LordOfOrder => Self::LordOfOrder,
            Category::UltraDaily => Self::UltraDaily,
            Category::UltraWeekly => Self::UltraWeekly,
            Category::Custom => Self::Custom,
        }
    }
}

impl From<CategoryView> for Category {
    fn from(c: CategoryView) -> Self {
        match c {
            CategoryView::Resources => Self::Resources,
            CategoryView::Classes => Self::Classes,
            CategoryView::LordOfOrder => Self::LordOfOrder,
            CategoryView::UltraDaily => Self::UltraDaily,
            CategoryView::UltraWeekly => Self::UltraWeekly,
            CategoryView::Custom => Self::Custom,
        }
    }
}

/// Typed Ultra Boss script family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(C)]
pub enum UltraFamilyView {
    LoneWolf,
    UltrasV3,
}

impl From<UltraFamily> for UltraFamilyView {
    fn from(f: UltraFamily) -> Self {
        match f {
            UltraFamily::LoneWolf => Self::LoneWolf,
            UltraFamily::UltrasV3 => Self::UltrasV3,
        }
    }
}

impl From<UltraFamilyView> for UltraFamily {
    fn from(f: UltraFamilyView) -> Self {
        match f {
            UltraFamilyView::LoneWolf => Self::LoneWolf,
            UltraFamilyView::UltrasV3 => Self::UltrasV3,
        }
    }
}

/// Typed completion status for one quest row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
#[repr(C)]
pub enum QuestStatusView {
    Checking,
    Incomplete,
    Completed,
    Locked,
    Unknown,
}

impl From<QuestStatus> for QuestStatusView {
    fn from(s: QuestStatus) -> Self {
        match s {
            QuestStatus::Checking => Self::Checking,
            QuestStatus::Incomplete => Self::Incomplete,
            QuestStatus::Completed => Self::Completed,
            QuestStatus::Locked => Self::Locked,
            QuestStatus::Unknown => Self::Unknown,
        }
    }
}

/// One tracked quest row in [`DailyTrackerView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct TrackedQuestView {
    pub id: i64,
    pub name: String,
    pub category: CategoryView,
    pub cadence: CadenceView,
    pub status: QuestStatusView,
    pub member_only: bool,
    pub member_locked: bool,
    pub pinned: bool,
    pub hidden: bool,
    pub custom: bool,
    pub script: Option<String>,
    pub script_overridden: bool,
}

/// Snapshot of Plugins > Daily Tracker (`GET /models/daily-tracker`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct DailyTrackerView {
    pub logged_in: bool,
    pub is_member: bool,
    pub refreshing: bool,
    pub checked: bool,
    pub downloading: Option<String>,
    pub ultra_family: UltraFamilyView,
    pub remaining_count: u32,
    pub completed_count: u32,
    pub hidden_count: u32,
    pub loo_completed: u32,
    pub loo_total: u32,
    pub loo_done: bool,
    pub run_control: Control,
    pub queue_control: Control,
    pub queue_remaining: Control,
    pub note: Option<Note>,
    pub quests: Vec<TrackedQuestView>,
}

/// Answer to [`DailyTrackerAct::LookupQuestName`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct QuestNameAnswer {
    pub id: i64,
    pub name: Option<String>,
}

/// Daily Tracker actions (`POST /models/daily-tracker/do`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum DailyTrackerAct {
    /// Ensures config is loaded, subscribes to game events, and refreshes if stale.
    Open,
    /// Marks the tracker closed so background event refreshes stop until opened again.
    Close,
    /// Forces a fresh check of all visible tracked quests (retrying any previously unloaded IDs).
    Refresh,
    /// Periodic background refresh: only refreshes if stale and keeps `failed_load_ids` intact.
    AutoRefresh,
    /// Downloads (if needed), loads, and starts the script mapped to `id`.
    RunQuest { id: i64 },
    /// Downloads (if needed), loads, and starts `dailies/LordOfOrder.ts`.
    RunLordOfOrder,
    /// Downloads (if needed) and appends the script mapped to `id` to Scheduler.
    QueueQuest { id: i64 },
    /// Downloads (if needed) and appends all remaining runnable scripts (optionally for one
    /// category) to Scheduler, deduplicated.
    QueueRemaining { category: Option<CategoryView> },
    /// Switches the default Ultra Boss script family (`LoneWolf` or `UltrasV3`).
    SetUltraFamily { family: UltraFamilyView },
    /// Pins or unpins a quest so it sorts to the top of its category.
    TogglePin { id: i64 },
    /// Hides or unhides a quest.
    SetHidden { id: i64, hidden: bool },
    /// Restores every hidden quest.
    UnhideAll,
    /// Overrides (or resets when `None`) the script mapped to `id`.
    SetScriptOverride { id: i64, script: Option<String> },
    /// Adds or updates a custom tracked quest.
    AddCustom {
        id: i64,
        name: String,
        cadence: CadenceView,
        script: Option<String>,
        member_only: bool,
    },
    /// Removes a custom tracked quest.
    RemoveCustom { id: i64 },
    /// Looks up a quest name in the local `QuestData.json` cache (if downloaded).
    LookupQuestName { id: i64 },
    /// Dismisses the current status note.
    Dismiss,
}

#[derive(Default)]
pub struct State {
    config: Config,
    loaded: bool,
    opened: bool,
    subscribed: bool,
    statuses: HashMap<i64, QuestStatus>,
    failed_load_ids: BTreeSet<i64>,
    is_member: Option<bool>,
    refreshing: bool,
    /// Set when a refresh is requested while one is already in flight so it runs next.
    pending_refresh: bool,
    /// Coalesces delayed event-driven refreshes so burst events don't spawn redundant threads.
    delayed_scheduled: bool,
    /// Bumped on `Login`/`Logout`/`ConnectionLost` so stale in-flight refreshes cannot commit.
    refresh_gen: u64,
    checked_once: bool,
    last_refresh: Option<Instant>,
    downloading: Option<String>,
    note: Option<Note>,
}

pub static STATE: PerTab<State> = PerTab::new();

fn make_note(text: impl Into<String>, tint: Tint) -> Option<Note> {
    Some(Note {
        text: text.into(),
        tint,
    })
}

/// Clears `refreshing` if a worker thread unwinds before completing its refresh.
struct RefreshGuard {
    state: Arc<Mutex<State>>,
    gen_id: u64,
    armed: bool,
}

impl RefreshGuard {
    fn new(state: Arc<Mutex<State>>, gen_id: u64) -> Self {
        Self {
            state,
            gen_id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RefreshGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut s = lock(&self.state);
            if s.refresh_gen == self.gen_id {
                s.refreshing = false;
                s.pending_refresh = false;
            }
        }
    }
}

/// Clears `downloading` if a worker thread unwinds mid-download.
struct DownloadGuard {
    state: Arc<Mutex<State>>,
    armed: bool,
}

impl DownloadGuard {
    fn new(state: Arc<Mutex<State>>) -> Self {
        Self { state, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        if self.armed {
            lock(&self.state).downloading = None;
        }
    }
}

/// Loads `daily-tracker.json` from disk outside `lock(&state)`.
fn load_config_from_disk(bot: &Bot) -> (Config, Option<Note>) {
    let path = bot.paths.daily_tracker_file();
    match Config::load(&path) {
        Ok(cfg) => (cfg, None),
        Err(e) => {
            let bad = path.with_extension("json.bad");
            let _ = std::fs::rename(&path, &bad);
            (
                Config::default(),
                make_note(
                    format!("Couldn't read {} ({e}); reset to defaults", path.display()),
                    Tint::Danger,
                ),
            )
        }
    }
}

/// Reloads `daily-tracker.json` from disk, applies `mutate`, writes it atomically, and updates
/// `state.config` — keeping disk I/O outside `lock(&state)` and avoiding multi-tab clobbering.
fn mutate_config<R>(
    bot: &Bot,
    state: &Arc<Mutex<State>>,
    mutate: impl FnOnce(&mut Config) -> Result<R, String>,
) -> Result<R, String> {
    let path = bot.paths.daily_tracker_file();
    let (mut cfg, load_note) = load_config_from_disk(bot);
    let result = mutate(&mut cfg)?;
    let save_note = match cfg.save(&path) {
        Ok(()) => load_note,
        Err(e) => make_note(format!("Couldn't save {}: {e}", path.display()), Tint::Danger),
    };
    let mut s = lock(state);
    s.config = cfg;
    s.loaded = true;
    if let Some(n) = save_note {
        s.note = Some(n);
    }
    Ok(result)
}

impl State {
    fn build_rows(&self, logged_in: bool) -> Vec<TrackedQuestView> {
        let mut rows = Vec::with_capacity(BUILTIN_QUESTS.len() + self.config.custom.len());
        let known_non_member = logged_in && self.is_member == Some(false);

        for q in BUILTIN_QUESTS {
            let status = if !logged_in {
                QuestStatus::Checking
            } else {
                self.statuses.get(&q.id).copied().unwrap_or(QuestStatus::Checking)
            };
            let script_overridden = self.config.script_overrides.contains_key(&q.id);
            rows.push(TrackedQuestView {
                id: q.id,
                name: q.name.to_owned(),
                category: q.category.into(),
                cadence: q.cadence.into(),
                status: status.into(),
                member_only: q.member_only,
                member_locked: q.member_only && known_non_member,
                pinned: self.config.pinned.contains(&q.id),
                hidden: self.config.hidden.contains(&q.id),
                custom: false,
                script: self.config.script_for(q.id),
                script_overridden,
            });
        }

        for q in &self.config.custom {
            let status = if !logged_in {
                QuestStatus::Checking
            } else {
                self.statuses.get(&q.id).copied().unwrap_or(QuestStatus::Checking)
            };
            let script_overridden = self.config.script_overrides.contains_key(&q.id);
            rows.push(TrackedQuestView {
                id: q.id,
                name: q.name.clone(),
                category: CategoryView::Custom,
                cadence: q.cadence.into(),
                status: status.into(),
                member_only: q.member_only,
                member_locked: q.member_only && known_non_member,
                pinned: self.config.pinned.contains(&q.id),
                hidden: self.config.hidden.contains(&q.id),
                custom: true,
                script: self.config.script_for(q.id),
                script_overridden,
            });
        }

        // Keep category order, sorting pinned quests first within each category.
        rows.sort_by_key(|r| (r.category, !r.pinned));
        rows
    }

    fn view(&self, logged_in: bool, script_running: bool, scheduler_running: bool) -> DailyTrackerView {
        let is_member = self.is_member.unwrap_or(false);
        let rows = self.build_rows(logged_in);

        let mut remaining_count: u32 = 0;
        let mut completed_count: u32 = 0;
        let mut hidden_count: u32 = 0;
        let mut loo_completed: u32 = 0;
        let mut loo_total: u32 = 0;
        let mut runnable_remaining = false;

        for row in &rows {
            // Lord of Order progress always counts all 10 chain steps, even if some are hidden,
            // so hiding incomplete steps never falsely collapses the chain as complete.
            if row.category == CategoryView::LordOfOrder {
                loo_total += 1;
                if logged_in && row.status == QuestStatusView::Completed {
                    loo_completed += 1;
                }
            }
            if row.hidden {
                hidden_count += 1;
                continue;
            }
            if !logged_in || row.member_locked {
                continue;
            }
            match row.status {
                QuestStatusView::Completed => completed_count += 1,
                QuestStatusView::Incomplete => {
                    remaining_count += 1;
                    if row.script.is_some() {
                        runnable_remaining = true;
                    }
                }
                QuestStatusView::Checking | QuestStatusView::Locked | QuestStatusView::Unknown => {}
            }
        }

        let loo_done = logged_in && loo_total > 0 && loo_completed == loo_total;

        let run_control = if !logged_in {
            Control::off("Log in first")
        } else if self.downloading.is_some() {
            Control::off("Downloading a script")
        } else if script_running {
            Control::off("Stop the running script first")
        } else {
            Control::on()
        };

        let queue_control = if self.downloading.is_some() {
            Control::off("Downloading a script")
        } else if scheduler_running {
            Control::off("Stop Scheduler first")
        } else {
            Control::on()
        };

        let queue_remaining = if !logged_in {
            Control::off("Log in first")
        } else if self.downloading.is_some() {
            Control::off("Downloading a script")
        } else if scheduler_running {
            Control::off("Stop Scheduler first")
        } else if !self.checked_once {
            Control::off("Waiting for quest check")
        } else if !runnable_remaining {
            Control::off("No incomplete quests with scripts left")
        } else {
            Control::on()
        };

        DailyTrackerView {
            logged_in,
            is_member,
            refreshing: self.refreshing,
            checked: self.checked_once,
            downloading: self.downloading.clone(),
            ultra_family: self.config.ultra_family.into(),
            remaining_count,
            completed_count,
            hidden_count,
            loo_completed,
            loo_total,
            loo_done,
            run_control,
            queue_control,
            queue_remaining,
            note: self.note.clone(),
            quests: rows,
        }
    }
}

/// Ensures this tab's tracker is subscribed to game events (once per tab).
fn ensure_subscribed(bot: &Arc<Bot>, state: &Arc<Mutex<State>>) {
    {
        let mut s = lock(state);
        if s.subscribed {
            return;
        }
        s.subscribed = true;
    }

    let weak_bot = Arc::downgrade(bot);
    let weak_state = Arc::downgrade(state);
    bot.events.subscribe(move |event| {
        let (Some(bot), Some(state)) = (weak_bot.upgrade(), weak_state.upgrade()) else {
            return;
        };
        match event {
            BotEvent::QuestTurnedIn { quest_id } => {
                let should_refresh = {
                    let mut s = lock(&state);
                    if s.opened && s.config.tracked_ids(true).contains(quest_id) {
                        s.statuses.insert(*quest_id, QuestStatus::Completed);
                        true
                    } else {
                        false
                    }
                };
                if should_refresh {
                    schedule_delayed_refresh(bot, state, Duration::from_millis(800));
                }
            }
            BotEvent::ScriptStopped => {
                let opened = lock(&state).opened;
                if opened {
                    schedule_delayed_refresh(bot, state, Duration::from_millis(500));
                }
            }
            BotEvent::Login { .. } => {
                let opened = {
                    let mut s = lock(&state);
                    s.refresh_gen = s.refresh_gen.wrapping_add(1);
                    s.statuses.clear();
                    s.failed_load_ids.clear();
                    s.is_member = None;
                    s.checked_once = false;
                    s.last_refresh = None;
                    s.refreshing = false;
                    s.pending_refresh = false;
                    s.opened
                };
                if opened {
                    schedule_delayed_refresh(bot, state, Duration::from_millis(1200));
                }
            }
            BotEvent::Logout | BotEvent::ConnectionLost => {
                let mut s = lock(&state);
                s.refresh_gen = s.refresh_gen.wrapping_add(1);
                s.statuses.clear();
                s.failed_load_ids.clear();
                s.is_member = None;
                s.checked_once = false;
                s.last_refresh = None;
                s.refreshing = false;
                s.pending_refresh = false;
            }
            _ => {}
        }
    });
}

fn schedule_delayed_refresh(bot: Arc<Bot>, state: Arc<Mutex<State>>, delay: Duration) {
    {
        let mut s = lock(&state);
        if s.delayed_scheduled {
            return;
        }
        s.delayed_scheduled = true;
    }
    crate::turu::spawn_action_for(bot, "Daily Tracker refresh", move |bot| {
        std::thread::sleep(delay);
        let should_run = {
            let mut s = lock(&state);
            s.delayed_scheduled = false;
            s.opened
        };
        if should_run {
            request_refresh(bot, &state, false);
        }
        Ok(())
    });
}

/// Requests a refresh on a worker thread. If one is already running, marks `pending_refresh` so
/// a single follow-up refresh runs as soon as the current one finishes.
fn request_refresh(bot: &Arc<Bot>, state: &Arc<Mutex<State>>, clear_failed_loads: bool) {
    if !bot.state.lock().in_game {
        return;
    }
    let gen_id = {
        let mut s = lock(state);
        if clear_failed_loads {
            s.failed_load_ids.clear();
        }
        if s.refreshing {
            s.pending_refresh = true;
            return;
        }
        s.refreshing = true;
        s.pending_refresh = false;
        s.refresh_gen
    };
    let state = state.clone();
    crate::turu::spawn_action_for(bot.clone(), "Daily Tracker refresh", move |bot| {
        run_refresh_loop(bot, &state, gen_id);
        Ok(())
    });
}

fn run_refresh_loop(bot: &Arc<Bot>, state: &Arc<Mutex<State>>, mut gen_id: u64) {
    loop {
        let mut guard = RefreshGuard::new(state.clone(), gen_id);

        let needs_load = !lock(state).loaded;
        if needs_load {
            let (cfg, note) = load_config_from_disk(bot);
            let mut s = lock(state);
            if !s.loaded {
                s.config = cfg;
                s.loaded = true;
                if let Some(n) = note {
                    s.note = Some(n);
                }
            }
        }

        let (ids, skip_ids) = {
            let s = lock(state);
            if s.refresh_gen != gen_id {
                guard.disarm();
                return;
            }
            (s.config.tracked_ids(false), s.failed_load_ids.clone())
        };

        let result = daily_tracker::refresh(bot, &ids, &skip_ids);

        let run_again = {
            let mut s = lock(state);
            if s.refresh_gen != gen_id {
                // Session changed mid-refresh; discard stale results without touching new session.
                guard.disarm();
                return;
            }
            match result {
                Ok(Some(outcome)) => {
                    s.is_member = Some(outcome.is_member);
                    for (id, status) in outcome.statuses {
                        s.statuses.insert(id, status);
                    }
                    for id in outcome.unloaded_ids {
                        s.failed_load_ids.insert(id);
                    }
                    s.checked_once = true;
                    s.last_refresh = Some(outcome.checked_at);
                }
                Ok(None) => {
                    s.statuses.clear();
                    s.failed_load_ids.clear();
                    s.is_member = None;
                    s.checked_once = false;
                    s.last_refresh = None;
                }
                Err(e) => {
                    s.note = make_note(format!("Refresh failed: {e}"), Tint::Danger);
                }
            }
            if s.pending_refresh && s.opened {
                s.pending_refresh = false;
                gen_id = s.refresh_gen;
                true
            } else {
                s.refreshing = false;
                false
            }
        };
        guard.disarm();
        if !run_again || !bot.state.lock().in_game {
            if run_again {
                let mut s = lock(state);
                if s.refresh_gen == gen_id {
                    s.refreshing = false;
                }
            }
            return;
        }
    }
}

/// Normalizes a script path relative to `bot.paths.scripts_dir()` when inside it (forward
/// slashes, no leading `./`), keeping external paths cleanly formatted.
pub fn normalize_script_path(bot: &Bot, raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let stripped_dot = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    let path = Path::new(stripped_dot);
    let scripts_dir = bot.paths.scripts_dir();

    if let Ok(rel) = path.strip_prefix(&scripts_dir) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    // Handle symlink differences (e.g. macOS `/var` vs `/private/var`) and Windows drive casing.
    if path.is_absolute()
        && let (Ok(canon_path), Ok(canon_scripts)) = (std::fs::canonicalize(path), std::fs::canonicalize(&scripts_dir))
        && let Ok(rel) = canon_path.strip_prefix(&canon_scripts)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    stripped_dot.to_owned()
}

/// Resolves `script` to a local path on disk, downloading it (and its imports) via `ScriptRepo`
/// under `ScriptRepo::run_here` when it isn't ready locally.
fn ensure_local_script(bot: &Bot, script: &str) -> Result<PathBuf, String> {
    let normalized = normalize_script_path(bot, script);
    let p = Path::new(&normalized);
    if p.is_absolute() {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(format!("script not found: {}", p.display()));
    }

    let repo = crate::turu::script_repo();
    // Validate relative path via `ScriptRepo::local_path` (rejects `..`, `.`, empty).
    let local = repo
        .local_path(&normalized)
        .ok_or_else(|| format!("invalid script path: {normalized}"))?;

    // Fast path: already downloaded and up to date with deps intact.
    if let Some(ready) = repo.ready(&normalized) {
        return Ok(ready);
    }

    // Serialize index refresh / download through `ScriptRepo::run_here` to avoid racing Search Scripts.
    let outcome = repo.run_here("Daily Tracker", |repo| {
        let snap = repo.snapshot();
        if snap.fetched_ago().is_none() {
            let _ = repo.refresh();
        }
        match repo.ensure(&normalized) {
            Ok(path) => Ok(path),
            Err(err) => {
                // Allow a user's own local script that isn't in the remote index.
                if local.is_file() { Ok(local.clone()) } else { Err(err) }
            }
        }
    });

    match outcome {
        Some(res) => res,
        None => {
            if local.is_file() {
                Ok(local)
            } else {
                Err("Script repository is busy; try again in a moment.".into())
            }
        }
    }
}

fn spawn_run_script(bot: &Arc<Bot>, state: &Arc<Mutex<State>>, script: String) -> Result<(), String> {
    {
        let mut s = lock(state);
        if s.downloading.is_some() {
            return Err("A script download is already in progress".into());
        }
        s.downloading = Some(script.clone());
        s.note = make_note(format!("Preparing {script}…"), Tint::Muted);
    }
    let state = state.clone();
    crate::turu::spawn_action_for(bot.clone(), "Daily Tracker run", move |bot| {
        let mut guard = DownloadGuard::new(state.clone());
        let outcome = ensure_local_script(bot, &script).and_then(|local| {
            bot.scripts.load(&local);
            bot.log(format!("Loaded script {}", local.display()));
            turu_bot::script::start(bot)
                .map(|()| format!("Started {script}."))
                .map_err(|e| format!("couldn't start {script}: {e}"))
        });
        let mut s = lock(&state);
        s.downloading = None;
        guard.disarm();
        s.note = Some(match outcome {
            Ok(msg) => Note {
                text: msg,
                tint: Tint::Success,
            },
            Err(e) => Note {
                text: e,
                tint: Tint::Danger,
            },
        });
        Ok(())
    });
    Ok(())
}

fn spawn_queue_scripts(bot: &Arc<Bot>, state: &Arc<Mutex<State>>, scripts: Vec<String>) -> Result<(), String> {
    if bot.scheduler.is_running() {
        return Err("Stop Scheduler first".into());
    }
    let scripts = daily_tracker::deduplicate_scripts(scripts);
    if scripts.is_empty() {
        lock(state).note = make_note("No runnable scripts to queue.", Tint::Muted);
        return Ok(());
    }
    {
        let mut s = lock(state);
        if s.downloading.is_some() {
            return Err("A script download is already in progress".into());
        }
        s.downloading = Some(format!("{} script(s)", scripts.len()));
        s.note = make_note(format!("Queueing {} script(s)…", scripts.len()), Tint::Muted);
    }
    let state = state.clone();
    crate::turu::spawn_action_for(bot.clone(), "Daily Tracker queue", move |bot| {
        let mut guard = DownloadGuard::new(state.clone());
        let mut queued = 0usize;
        let mut errors = Vec::new();
        for script in scripts {
            {
                lock(&state).downloading = Some(script.clone());
            }
            match ensure_local_script(bot, &script) {
                Ok(local) => match bot.scheduler.add(&local) {
                    Ok(()) => queued += 1,
                    Err(e) => errors.push(format!("{script}: {e}")),
                },
                Err(e) => errors.push(format!("{script}: {e}")),
            }
        }
        let mut s = lock(&state);
        s.downloading = None;
        guard.disarm();
        s.note = Some(if errors.is_empty() {
            Note {
                text: format!("Queued {queued} script(s) in Scheduler."),
                tint: Tint::Success,
            }
        } else if queued > 0 {
            Note {
                text: format!("Queued {queued} script(s); {} failed ({})", errors.len(), errors[0]),
                tint: Tint::Danger,
            }
        } else {
            Note {
                text: format!("Couldn't queue: {}", errors[0]),
                tint: Tint::Danger,
            }
        });
        Ok(())
    });
    Ok(())
}

/// Checks if the open tracker is due for its periodic 5-minute refresh (called by the UI loop).
pub fn tick_auto_refresh(bot: &Arc<Bot>) {
    if !bot.state.lock().in_game {
        return;
    }
    let state = STATE.of(bot);
    let due = {
        let s = lock(&state);
        s.opened && !s.refreshing && s.last_refresh.is_none_or(|t| t.elapsed() >= AUTO_REFRESH_INTERVAL)
    };
    if due {
        request_refresh(bot, &state, false);
    }
}

pub fn view(bot: &Arc<Bot>) -> DailyTrackerView {
    let logged_in = bot.state.lock().in_game;
    let script_running = bot.scripts.is_running();
    let scheduler_running = bot.scheduler.is_running();
    let state = STATE.of(bot);
    let s = lock(&state);
    s.view(logged_in, script_running, scheduler_running)
}

pub fn act(bot: &Arc<Bot>, act: DailyTrackerAct) -> Result<serde_json::Value, String> {
    let state = STATE.of(bot);
    ensure_subscribed(bot, &state);
    match act {
        DailyTrackerAct::Open => {
            let (cfg, note) = load_config_from_disk(bot);
            let logged_in = bot.state.lock().in_game;
            let should_refresh = {
                let mut s = lock(&state);
                s.config = cfg;
                s.loaded = true;
                s.opened = true;
                if let Some(n) = note {
                    s.note = Some(n);
                }
                logged_in
                    && !s.refreshing
                    && (!s.checked_once || s.last_refresh.is_none_or(|t| t.elapsed() >= AUTO_REFRESH_INTERVAL))
            };
            if should_refresh {
                request_refresh(bot, &state, false);
            }
        }
        DailyTrackerAct::Close => {
            lock(&state).opened = false;
        }
        DailyTrackerAct::Refresh => {
            if !bot.state.lock().in_game {
                lock(&state).note = make_note("Log in first to check quests.", Tint::Muted);
            } else {
                request_refresh(bot, &state, true);
            }
        }
        DailyTrackerAct::AutoRefresh => {
            tick_auto_refresh(bot);
        }
        DailyTrackerAct::RunQuest { id } => {
            if !bot.state.lock().in_game {
                return Err("Log in first".into());
            }
            if bot.scripts.is_running() {
                return Err("Stop the running script first".into());
            }
            let script = {
                let s = lock(&state);
                let is_member_only = daily_tracker::builtin_by_id(id)
                    .map(|q| q.member_only)
                    .or_else(|| s.config.custom.iter().find(|c| c.id == id).map(|c| c.member_only))
                    .unwrap_or(false);
                if is_member_only && s.is_member == Some(false) {
                    return Err("Requires AQW membership".into());
                }
                s.config
                    .script_for(id)
                    .ok_or_else(|| format!("No script mapped for quest #{id}"))?
            };
            spawn_run_script(bot, &state, script)?;
        }
        DailyTrackerAct::RunLordOfOrder => {
            if !bot.state.lock().in_game {
                return Err("Log in first".into());
            }
            if bot.scripts.is_running() {
                return Err("Stop the running script first".into());
            }
            let script = {
                let s = lock(&state);
                s.config
                    .script_for(LOO_FIRST_ID)
                    .unwrap_or_else(|| LOO_SCRIPT.to_owned())
            };
            spawn_run_script(bot, &state, script)?;
        }
        DailyTrackerAct::QueueQuest { id } => {
            let script = {
                let s = lock(&state);
                s.config
                    .script_for(id)
                    .ok_or_else(|| format!("No script mapped for quest #{id}"))?
            };
            spawn_queue_scripts(bot, &state, vec![script])?;
        }
        DailyTrackerAct::QueueRemaining { category } => {
            let logged_in = bot.state.lock().in_game;
            let script_running = bot.scripts.is_running();
            let scheduler_running = bot.scheduler.is_running();
            let scripts = {
                let s = lock(&state);
                let v = s.view(logged_in, script_running, scheduler_running);
                v.quests
                    .into_iter()
                    .filter(|q| {
                        !q.hidden
                            && !q.member_locked
                            && q.status == QuestStatusView::Incomplete
                            && category.is_none_or(|c| q.category == c)
                    })
                    .filter_map(|q| q.script)
                    .collect::<Vec<_>>()
            };
            spawn_queue_scripts(bot, &state, scripts)?;
        }
        DailyTrackerAct::SetUltraFamily { family } => {
            mutate_config(bot, &state, |cfg| {
                cfg.ultra_family = family.into();
                Ok(())
            })?;
        }
        DailyTrackerAct::TogglePin { id } => {
            mutate_config(bot, &state, |cfg| {
                cfg.toggle_pin(id);
                Ok(())
            })?;
        }
        DailyTrackerAct::SetHidden { id, hidden } => {
            mutate_config(bot, &state, |cfg| {
                cfg.set_hidden(id, hidden);
                Ok(())
            })?;
            if !hidden && bot.state.lock().in_game {
                request_refresh(bot, &state, false);
            }
        }
        DailyTrackerAct::UnhideAll => {
            let had_hidden = mutate_config(bot, &state, |cfg| {
                let had = !cfg.hidden.is_empty();
                cfg.hidden.clear();
                Ok(had)
            })?;
            if had_hidden && bot.state.lock().in_game {
                request_refresh(bot, &state, false);
            }
        }
        DailyTrackerAct::SetScriptOverride { id, script } => {
            let normalized = script.map(|p| normalize_script_path(bot, &p));
            mutate_config(bot, &state, |cfg| {
                if (LOO_FIRST_ID..=LOO_LAST_ID).contains(&id) {
                    for loo_id in LOO_FIRST_ID..=LOO_LAST_ID {
                        cfg.set_script_override(loo_id, normalized.clone());
                    }
                } else {
                    cfg.set_script_override(id, normalized);
                }
                Ok(())
            })?;
        }
        DailyTrackerAct::AddCustom {
            id,
            name,
            cadence,
            script,
            member_only,
        } => {
            if cadence == CadenceView::OneTimeChain {
                return Err("Custom quests must be Daily or Weekly".into());
            }
            let normalized = script.map(|p| normalize_script_path(bot, &p));
            mutate_config(bot, &state, |cfg| {
                cfg.add_custom(CustomQuest {
                    id,
                    name,
                    cadence: cadence.into(),
                    script: normalized,
                    member_only,
                })
            })?;
            {
                lock(&state).failed_load_ids.remove(&id);
            }
            if bot.state.lock().in_game {
                request_refresh(bot, &state, false);
            }
        }
        DailyTrackerAct::RemoveCustom { id } => {
            mutate_config(bot, &state, |cfg| {
                cfg.remove_custom(id);
                Ok(())
            })?;
            let mut s = lock(&state);
            s.statuses.remove(&id);
            s.failed_load_ids.remove(&id);
        }
        DailyTrackerAct::LookupQuestName { id } => {
            let name = daily_tracker::lookup_cached_quest_name(&bot.paths, id);
            return super::to_json(&QuestNameAnswer { id, name });
        }
        DailyTrackerAct::Dismiss => {
            lock(&state).note = None;
        }
    }
    Ok(serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use turu_bot::paths::Paths;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn test_bot() -> (Arc<Bot>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "turu-daily-tracker-model-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths { root: dir.clone() };
        paths.ensure().unwrap();
        (Bot::with_paths(paths), dir)
    }

    #[test]
    fn logged_out_view_gates_run_and_queue_and_hides_false_incomplete() {
        let (bot, dir) = test_bot();
        let v = view(&bot);
        assert!(!v.logged_in);
        assert!(!v.run_control.enabled);
        assert!(!v.queue_remaining.enabled);
        assert_eq!(v.remaining_count, 0);
        assert!(v.quests.iter().all(|q| q.status == QuestStatusView::Checking));
        assert!(v.quests.iter().all(|q| !q.member_locked));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn member_locked_waits_for_known_membership_and_loo_done_ignores_hidden() {
        let (bot, dir) = test_bot();
        bot.state.lock().in_game = true;
        let state = STATE.of(&bot);

        // Before first refresh finishes (`is_member == None`), member-only quests are not locked.
        let v_before = view(&bot);
        assert!(v_before.quests.iter().all(|q| !q.member_locked));

        // After refresh: non-member, 2091 incomplete, 2098 member-only incomplete, LoO step 1 done & steps 2..10 hidden.
        {
            let mut s = lock(&state);
            s.is_member = Some(false);
            s.checked_once = true;
            s.statuses.insert(2091, QuestStatus::Incomplete);
            s.statuses.insert(2098, QuestStatus::Incomplete);
            s.statuses.insert(LOO_FIRST_ID, QuestStatus::Completed);
            for id in (LOO_FIRST_ID + 1)..=LOO_LAST_ID {
                s.statuses.insert(id, QuestStatus::Locked);
                s.config.set_hidden(id, true);
            }
        }

        let v = view(&bot);
        let mine = v.quests.iter().find(|q| q.id == 2091).unwrap();
        let hcm = v.quests.iter().find(|q| q.id == 2098).unwrap();
        assert!(!mine.member_locked);
        assert!(hcm.member_locked);
        assert_eq!(v.remaining_count, 1);
        assert!(v.queue_remaining.enabled);
        // Even with steps 2..10 hidden, LoO still reports 1/10 and loo_done == false.
        assert_eq!(v.loo_completed, 1);
        assert_eq!(v.loo_total, 10);
        assert!(!v.loo_done);

        // Running a member-locked quest is refused.
        assert!(act(&bot, DailyTrackerAct::RunQuest { id: 2098 }).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_script_path_strips_dot_and_scripts_dir() {
        let (bot, dir) = test_bot();
        assert_eq!(
            normalize_script_path(&bot, "./dailies\\MineCrafting.ts"),
            "dailies/MineCrafting.ts"
        );
        let inside = bot.paths.scripts_dir().join("dailies").join("EldersBlood.ts");
        assert_eq!(
            normalize_script_path(&bot, &inside.to_string_lossy()),
            "dailies/EldersBlood.ts"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn act_add_custom_rejects_chain_and_persists_pin_hide_and_override() {
        let (bot, dir) = test_bot();
        assert!(
            act(
                &bot,
                DailyTrackerAct::AddCustom {
                    id: 9991,
                    name: "Bad".into(),
                    cadence: CadenceView::OneTimeChain,
                    script: None,
                    member_only: false,
                }
            )
            .is_err()
        );

        act(
            &bot,
            DailyTrackerAct::AddCustom {
                id: 9992,
                name: "My Daily".into(),
                cadence: CadenceView::Daily,
                script: Some("./dailies/CryptoToken.ts".into()),
                member_only: false,
            },
        )
        .unwrap();
        act(&bot, DailyTrackerAct::TogglePin { id: 9992 }).unwrap();
        act(
            &bot,
            DailyTrackerAct::SetUltraFamily {
                family: UltraFamilyView::UltrasV3,
            },
        )
        .unwrap();

        let v = view(&bot);
        assert_eq!(v.ultra_family, UltraFamilyView::UltrasV3);
        let custom = v.quests.iter().find(|q| q.id == 9992).unwrap();
        assert!(custom.pinned);
        assert_eq!(custom.script.as_deref(), Some("dailies/CryptoToken.ts"));

        act(&bot, DailyTrackerAct::RemoveCustom { id: 9992 }).unwrap();
        assert!(view(&bot).quests.iter().all(|q| q.id != 9992));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logout_event_bumps_generation_and_clears_session_state() {
        let (bot, dir) = test_bot();
        bot.state.lock().in_game = true;
        act(&bot, DailyTrackerAct::Open).unwrap();
        let state = STATE.of(&bot);
        let gen_before = {
            let mut s = lock(&state);
            s.statuses.insert(2091, QuestStatus::Completed);
            s.is_member = Some(true);
            s.checked_once = true;
            s.refresh_gen
        };
        bot.events.emit(BotEvent::Logout);
        let s = lock(&state);
        assert_ne!(s.refresh_gen, gen_before);
        assert!(s.statuses.is_empty());
        assert!(s.is_member.is_none());
        assert!(!s.checked_once);
        drop(s);
        act(&bot, DailyTrackerAct::Close).unwrap();
        assert!(!lock(&state).opened);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
