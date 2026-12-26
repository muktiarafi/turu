//! What the engine asks of the user over the game, one at a time, for a native shell (the plan's
//! L3, docs/NATIVE_UI_PROPOSAL.md): a script's message box (`bot.showMessageBox`), Butler's "a
//! script started while following", the crash notice, "Send crash reports?", the Tab Limit's notice
//! and the graphics tips.
//! The egui dialogs draw the same ones from here and step aside while a shell reads the view
//! ([`native_shown`]), so each is answered once, natively or in egui.
//!
//! The crash notice's reports and the refused tab are kept here (one per process); the message
//! box and Butler's notice are the tab's bot's, the tips `crate::graphics_tips`'.

use super::tab_state::lock;
use crate::crash_reports::{self, Report};
use crate::graphics_tips::{self, Tip};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::butler::SuspendNotice;
use turu_bot::startup::{HeadlessBackend, Startup};

/// How long after a shell last read the view egui still leaves the dialogs to it.
const SHELL_FRESH: Duration = Duration::from_secs(3);
/// The most tabs Options > Application > Tab Limit allows (`Host::tab_max`).
pub fn tab_max() -> i32 {
    crate::host::host().tab_max()
}

/// The most tabs open at once whatever their mode (`Host::tab_pool`).
fn tab_pool() -> i32 {
    crate::host::host().tab_pool()
}

static SHELL_READ: Mutex<Option<Instant>> = Mutex::new(None);
/// Set by a native shell (Android's `SlotService`) that always owns prompts from frame 0, so
/// egui never flashes a duplicate modal before the shell's `PromptsPanel` makes its first read.
static NATIVE_HOST: AtomicBool = AtomicBool::new(false);

/// Marks that a native shell owns prompts for this process.
pub fn set_native_host(on: bool) {
    NATIVE_HOST.store(on, Ordering::Relaxed);
}

/// A native shell shows the prompts: egui's dialogs step aside.
pub fn native_shown() -> bool {
    NATIVE_HOST.load(Ordering::Relaxed) || lock(&SHELL_READ).is_some_and(|at| at.elapsed() < SHELL_FRESH)
}

// --- the crash notice ------------------------------------------------------------------------

/// How long after the first check [`unseen_crashes`] re-scans while empty, so reports written
/// asynchronously on Android's background `CrashReports` thread still appear.
const CRASH_SCAN_WINDOW: Duration = Duration::from_secs(15);
/// Minimum interval between re-scans during [`CRASH_SCAN_WINDOW`].
const CRASH_SCAN_EVERY: Duration = Duration::from_secs(2);

struct CrashNotice {
    unseen: Vec<Report>,
    started: Option<Instant>,
    last_check: Option<Instant>,
    /// Set once the user dismisses the notice, or when no further startup re-scans are needed.
    answered: bool,
}

enum ScanKind {
    None,
    Initial,
    Rescan,
}

impl CrashNotice {
    const fn new() -> Self {
        Self {
            unseen: Vec::new(),
            started: None,
            last_check: None,
            answered: false,
        }
    }

    fn plan_scan(&mut self, now: Instant) -> ScanKind {
        match self.started {
            None => {
                self.started = Some(now);
                self.last_check = Some(now);
                ScanKind::Initial
            }
            Some(started)
                if !self.answered
                    && self.unseen.is_empty()
                    && now.saturating_duration_since(started) < CRASH_SCAN_WINDOW
                    && self
                        .last_check
                        .is_none_or(|last| now.saturating_duration_since(last) >= CRASH_SCAN_EVERY) =>
            {
                self.last_check = Some(now);
                ScanKind::Rescan
            }
            Some(_) => ScanKind::None,
        }
    }

    fn record_scan(&mut self, more: Vec<Report>) -> Vec<Report> {
        if !self.answered && self.unseen.is_empty() && !more.is_empty() {
            self.unseen = more;
        }
        self.unseen.clone()
    }

    fn answer(&mut self) -> Option<Report> {
        self.answered = true;
        std::mem::take(&mut self.unseen).into_iter().next()
    }
}

/// Refreshes `notice` against `dir` without holding the mutex during disk I/O.
fn refresh_crash_notice(notice: &Mutex<CrashNotice>, dir: &Path, now: Instant) -> Vec<Report> {
    let scan = {
        let mut guard = lock(notice);
        let scan = guard.plan_scan(now);
        if matches!(scan, ScanKind::None) {
            return guard.unseen.clone();
        }
        scan
    };
    let more = crash_reports::take_unseen_in(dir);
    if matches!(scan, ScanKind::Initial) {
        // What a Delete kept aside for Undo last run.
        super::crashes::purge_in(dir);
    }
    lock(notice).record_scan(more)
}

static CRASH_NOTICE: Mutex<CrashNotice> = Mutex::new(CrashNotice::new());

/// The crash reports written since the last notice, the newest first.
pub fn unseen_crashes() -> Vec<Report> {
    // A test build never reads (and marks seen) the real data folder's reports.
    if cfg!(test) {
        return Vec::new();
    }
    let dir = crash_reports::dir();
    refresh_crash_notice(&CRASH_NOTICE, &dir, Instant::now())
}

/// The notice was answered: the reports are no longer unseen. Returns the newest, which Show
/// report opens.
pub fn answer_crashes() -> Option<Report> {
    lock(&CRASH_NOTICE).answer()
}

/// The notice's heading, text and note.
pub fn crash_texts(reports: &[Report]) -> (String, String, String) {
    // "Turu", or "Turu Mas".
    let app = turu_bot::updates::app_name();
    let more = reports.len().saturating_sub(1);
    let mut text = reports.first().map(|r| r.summary.clone()).unwrap_or_default();
    if more > 0 {
        text.push_str(&format!("\n\nAnd {more} more since the last notice."));
    }
    (
        format!("{app} closed unexpectedly"),
        text,
        format!("Diagnostics > Logs > Crashes has the report. Share it with whoever helps you with {app}."),
    )
}

// --- "Send crash reports?" ---------------------------------------------------------------------

/// What Turu sends and where (`PRIVACY.md`).
pub const PRIVACY_POLICY_URL: &str = "https://github.com/muktiarafi/turu/blob/main/PRIVACY.md";

/// "Send crash reports?" was closed without an answer: not again this run.
static UPLOADS_DISMISSED: AtomicBool = AtomicBool::new(false);
/// Android's native "Send crash reports?" dialog (`Host::ask_crash_uploads`) is currently on
/// screen: hold lower-priority egui modals until it answers so two dialogs don't stack.
static UPLOADS_ASKING: AtomicBool = AtomicBool::new(false);
/// When the saved settings were last read for another process's answer.
static UPLOADS_LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
/// How often the saved settings are read for it.
const UPLOADS_LOOK_EVERY: Duration = Duration::from_secs(3);

/// Whether "Send crash reports?" waits for an answer: where the build can send them
/// (`Host::uploads_crash_reports`), the user hasn't answered (`send_crash_reports`) and didn't
/// close it this run. Each tab is a process of its own (Android, M6) with its own copy of the
/// settings, so an answer given in another tab is read from the saved file and taken up here,
/// uploads included, instead of asking again.
pub fn crash_uploads_waiting(bot: &Bot) -> bool {
    if UPLOADS_DISMISSED.load(Ordering::Relaxed) || bot.settings.read().send_crash_reports.is_some() {
        return false;
    }
    if !crate::host::host().uploads_crash_reports() {
        return false;
    }
    if let Some(on) = saved_crash_uploads(bot) {
        bot.settings.write().send_crash_reports = Some(on);
        crate::host::host().set_crash_uploads(on);
        return false;
    }
    true
}

/// `sendCrashReports` in the saved settings, read at most every few seconds (never in a test).
fn saved_crash_uploads(bot: &Bot) -> Option<bool> {
    if cfg!(test) {
        return None;
    }
    {
        let mut looked = lock(&UPLOADS_LOOKED);
        if looked.is_some_and(|at| at.elapsed() < UPLOADS_LOOK_EVERY) {
            return None;
        }
        *looked = Some(Instant::now());
    }
    let text = std::fs::read_to_string(bot.paths.settings_file()).ok()?;
    serde_json::from_str::<Json>(&text)
        .ok()?
        .get("sendCrashReports")?
        .as_bool()
}

/// "Send crash reports?": what it says and its buttons, in a shell's dialog, egui's or the
/// system's.
pub fn crash_upload_question() -> crate::host::Question {
    // "Turu", or "Turu Mas".
    let app = turu_bot::updates::app_name();
    crate::host::Question {
        title: "Send crash reports?".into(),
        message: format!(
            "When {app} crashes, it can send a report to its developers so they can fix it: what crashed, \
             the device and system version, and {app}'s version."
        ),
        note: "No account names, passwords or game data. You can change this in Options > Application.".into(),
        link: "Privacy policy".into(),
        link_url: PRIVACY_POLICY_URL.into(),
        no: "Don't send".into(),
        yes: "Send reports".into(),
    }
}

/// Marks that the system's native "Send crash reports?" dialog was shown and is waiting for an
/// answer (`Host::ask_crash_uploads`), so egui neither asks again nor stacks another modal behind it.
pub fn begin_crash_upload_question() {
    UPLOADS_DISMISSED.store(true, Ordering::Relaxed);
    UPLOADS_ASKING.store(true, Ordering::Relaxed);
}

/// The answer to "Send crash reports?": `Some(on)` is kept in `settings.json`
/// (`send_crash_reports`) and turns the uploads on or off now; `None` (closed without one) asks
/// again at the next start. From a shell's dialog, egui's or the system's (any thread).
pub fn answer_crash_upload_question(answer: Option<bool>) {
    UPLOADS_ASKING.store(false, Ordering::Relaxed);
    let Some(on) = answer else {
        UPLOADS_DISMISSED.store(true, Ordering::Relaxed);
        return;
    };
    let bot = crate::turu::bot();
    let mut settings = bot.settings.read().clone();
    settings.send_crash_reports = Some(on);
    *bot.settings.write() = settings;
    bot.save_settings();
    crate::host::host().set_crash_uploads(on);
}

// --- the Tab Limit ---------------------------------------------------------------------------

/// Limit that refused the last tab open (`0`: none): [`tab_pool`] (every slot taken), [`tab_max`]
/// (no more Ruffle tabs) or [`tab_limit`] (Ruffle Tab Limit reached).
static REFUSED_LIMIT: AtomicUsize = AtomicUsize::new(0);

/// The Tab Limit (for Ruffle tabs), where the platform limits tabs.
pub fn tab_limit() -> Option<usize> {
    crate::host::host()
        .limits_tabs()
        .then(|| crate::turu::bot().settings.read().tab_limit.clamp(1, tab_max()) as usize)
}

/// How many tabs the platform runs at once.
#[derive(Debug, Clone, Copy)]
struct TabCaps {
    /// The most Ruffle tabs, as high as Tab Limit goes ([`tab_max`]).
    ruffle: usize,
    /// The most tabs of any mode ([`tab_pool`]).
    pool: usize,
}

impl TabCaps {
    fn now() -> Self {
        let ruffle = tab_max().max(1) as usize;
        Self {
            ruffle,
            pool: (tab_pool().max(1) as usize).max(ruffle),
        }
    }
}

/// Pure check for which limit (the pool, the most Ruffle tabs, or Tab Limit `limit`) blocks
/// opening a tab.
fn blocking_limit_for(total: usize, ruffle: usize, limit: usize, caps: TabCaps, protocol: bool) -> Option<usize> {
    if total >= caps.pool {
        Some(caps.pool)
    } else if protocol {
        None
    } else if ruffle >= caps.ruffle {
        // Also with Tab Limit lowered under the tabs open: raising it wouldn't help.
        Some(caps.ruffle)
    } else {
        (ruffle >= limit).then_some(limit)
    }
}

/// Which limit (see [`blocking_limit_for`]) blocks opening a tab with `protocol` backend.
fn blocking_limit(protocol: bool) -> Option<usize> {
    let limit = tab_limit()?;
    let (total, ruffle) = crate::turu::shell_tabs().map_or_else(
        || {
            let n = crate::turu::tabs().len();
            (n, n)
        },
        |(tabs, _)| {
            let ruffle = tabs.iter().filter(|t| !t.protocol).count();
            (tabs.len(), ruffle)
        },
    );
    blocking_limit_for(total, ruffle, limit, TabCaps::now(), protocol)
}

/// Why no tab with `protocol` backend opens now, for a row's status; `None` while one can.
pub fn tab_refusal(protocol: bool) -> Option<&'static str> {
    blocking_limit(protocol).map(|hit| tab_refusal_for(hit, TabCaps::now()))
}

/// [`tab_refusal`]'s words, given the `hit` limit: Tab Limit isn't to blame for a full pool it
/// doesn't count.
fn tab_refusal_for(hit: usize, caps: TabCaps) -> &'static str {
    if caps.pool > caps.ruffle && hit >= caps.pool {
        "every tab is in use"
    } else {
        "the Tab Limit is reached"
    }
}

/// Asks for a new tab, unless the pool or (for Ruffle tabs) Tab Limit is reached: then the notice
/// shows and it's false. Any thread.
pub fn open_tab(startup: Startup) -> bool {
    let protocol = startup.headless && startup.headless_backend == HeadlessBackend::Protocol;
    if let Some(hit) = blocking_limit(protocol) {
        REFUSED_LIMIT.store(hit, Ordering::Relaxed);
        return false;
    }
    crate::turu::request_tab(crate::turu::TabRequest::Open(Box::new(startup)))
}

/// The refused tab's notice is waiting: the limit that was hit, while the platform limits tabs.
pub fn tab_refused() -> Option<usize> {
    let hit = REFUSED_LIMIT.load(Ordering::Relaxed);
    if hit == 0 {
        return None;
    }
    if tab_limit().is_none() {
        REFUSED_LIMIT.store(0, Ordering::Relaxed);
        return None;
    }
    Some(hit)
}

pub fn answer_tab_refused() {
    REFUSED_LIMIT.store(0, Ordering::Relaxed);
}

/// Pure formatter for the refused-tab notice, given the hit `limit` and the platform's `caps`;
/// and whether raising Tab Limit wouldn't help.
fn tab_limit_text_for(limit: usize, caps: TabCaps) -> (String, bool) {
    let at_most = limit >= caps.ruffle;
    let text = if limit >= caps.pool {
        format!("{limit} tabs are open, the most Turu runs at once. Close a tab to open another.")
    } else if at_most {
        format!(
            "{limit} Ruffle tabs are open, the most Turu runs at once. Close a Ruffle tab to open another, or use No \
             Flash."
        )
    } else if caps.pool > caps.ruffle {
        format!(
            // Not "{limit} are open": more may be, from before Tab Limit was lowered.
            "You've reached your Ruffle Tab Limit ({limit}). Raise it in Options > Application, close a Ruffle tab, or \
             use No Flash."
        )
    } else {
        format!(
            "{limit} {} open, as many as your Tab Limit allows. Raise it in Options > Application, or close a tab \
             first.",
            if limit == 1 { "tab is" } else { "tabs are" }
        )
    };
    (text, at_most)
}

/// The notice's text and whether Turu's most is reached (no Raise Tab Limit then).
pub fn tab_limit_text(limit: usize) -> (String, bool) {
    tab_limit_text_for(limit, TabCaps::now())
}

// --- the graphics tips -----------------------------------------------------------------------

/// A tip's heading, text and note.
pub fn tip_texts(tip: &Tip) -> (&'static str, String, &'static str) {
    match tip {
        Tip::QualityLow { chip, quality } => (
            "Set Quality to Low for more FPS",
            format!(
                "AQW is running on your built-in graphics ({chip}) with Quality set to {quality}, which is slow on \
                 built-in graphics. Open AQW's Options and change Quality to Low: edges are a little less smooth, \
                 but built-in graphics usually run AQW several times faster."
            ),
            "Turu won't show this again.",
        ),
        Tip::PerformanceMode { chip, .. } => (
            "Turn on Performance mode?",
            format!(
                "AQW is running slower than it should on your built-in graphics ({chip}). Performance mode draws \
                 the game with fewer pixels and stretches it over its area: the picture gets a little softer, and \
                 the game runs faster."
            ),
            "It applies to this tab now and to the others when they start again. You can change it any time in \
             Options > Application. Turu won't ask again.",
        ),
    }
}

/// The tip was answered: `turn_on` turns Performance mode on.
pub fn answer_tip(tip: &Tip, turn_on: bool) {
    if turn_on && let Tip::PerformanceMode { level, .. } = tip {
        crate::host::host().set_performance(*level);
    }
    graphics_tips::answered();
}

// --- Turu Mas deprecation notice -------------------------------------------------------------

/// "Switch to Turu" was dismissed or acted on for this run of Turu Mas.
static MAS_MIGRATION_DISMISSED: AtomicBool = AtomicBool::new(false);

/// Dismisses the once-per-launch "Switch to Turu" prompt (e.g., when the user already opened the
/// window from the rail or Menu).
pub fn dismiss_mas_migration() {
    MAS_MIGRATION_DISMISSED.store(true, Ordering::Relaxed);
}

fn mas_migration_prompt(main_app_installed: bool) -> PromptView {
    if main_app_installed {
        PromptView {
            id: "mas-migration".into(),
            title: "Switch to Turu".into(),
            text: "Turu Mas is being discontinued, and Turu is already installed on this device. \
                   All future updates go to Turu."
                .into(),
            note: "Once you've moved your accounts and settings over, you can uninstall Turu Mas.".into(),
            buttons: vec!["Later".into(), "Open Turu".into()],
            long: false,
            link: String::new(),
            link_url: String::new(),
        }
    } else {
        PromptView {
            id: "mas-migration".into(),
            title: "Switch to Turu".into(),
            text: "Turu Mas is being discontinued. The main Turu app now runs smoothly on almost all \
                   Android devices and is where all future updates will go."
                .into(),
            note: "Turu installs alongside Turu Mas as a separate app. Accounts, settings and scripts \
                   don't transfer automatically; Search Scripts will re-download your scripts."
                .into(),
            buttons: vec!["Later".into(), "Download Turu".into()],
            long: false,
            link: String::new(),
            link_url: String::new(),
        }
    }
}

fn mas_migration_waiting_for(
    is_mas: bool,
    dismissed: bool,
    uploads_asking: bool,
    script_active: bool,
    any_running: bool,
) -> bool {
    is_mas && !dismissed && !uploads_asking && !script_active && !any_running
}

fn mas_migration_waiting(bot: &Bot) -> bool {
    !cfg!(test)
        && mas_migration_waiting_for(
            turu_bot::updates::is_turu_mas(),
            MAS_MIGRATION_DISMISSED.load(Ordering::Relaxed),
            UPLOADS_ASKING.load(Ordering::Relaxed),
            bot.scripts.status().is_active(),
            crate::turu::any_script_running(),
        )
}

// --- the view --------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PromptsView {
    /// The one waiting, if any.
    pub prompt: Option<PromptView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PromptView {
    /// What it is and which: answers name it, so an answer to one gone does nothing.
    pub id: String,
    pub title: String,
    pub text: String,
    /// A smaller line under the text; empty for none.
    pub note: String,
    /// Left to right; the last is the main one.
    pub buttons: Vec<String>,
    /// The text is a script's or a report's own (shown as it is, scrolling when long).
    pub long: bool,
    /// A link under the note (its label; empty for none): it opens `link_url` and leaves the
    /// prompt waiting.
    pub link: String,
    pub link_url: String,
}

/// The prompt waiting for `bot`'s tab, the most pressing first: the script's (it waits on it),
/// Butler's, the crash notice, "Send crash reports?", the Tab Limit, a graphics tip.
pub fn current(bot: &Arc<Bot>) -> Option<PromptView> {
    if let Some(m) = bot.scripts.message_box() {
        return Some(PromptView {
            id: format!("box:{}", m.id),
            title: m.caption,
            text: m.message,
            note: String::new(),
            buttons: m.buttons,
            long: true,
            link: String::new(),
            link_url: String::new(),
        });
    }
    if let Some(notice) = bot.butler.suspend_notice() {
        return Some(PromptView {
            id: format!("butler:{}", notice.id),
            title: SuspendNotice::CAPTION.into(),
            text: notice.message(),
            note: String::new(),
            buttons: vec!["No".into(), "Yes".into()],
            long: false,
            link: String::new(),
            link_url: String::new(),
        });
    }
    let crashes = unseen_crashes();
    if !crashes.is_empty() {
        let (title, text, note) = crash_texts(&crashes);
        return Some(PromptView {
            id: format!("crash:{}", crashes.len()),
            title,
            text,
            note,
            buttons: vec!["Close".into(), "Show report".into()],
            long: true,
            link: String::new(),
            link_url: String::new(),
        });
    }
    if crash_uploads_waiting(bot) {
        let q = crash_upload_question();
        return Some(PromptView {
            id: "uploads".into(),
            title: q.title,
            text: q.message,
            note: q.note,
            buttons: vec![q.no, q.yes],
            long: false,
            link: q.link,
            link_url: q.link_url,
        });
    }
    if let Some(limit) = tab_refused() {
        let (text, at_most) = tab_limit_text(limit);
        return Some(PromptView {
            id: "tab-limit".into(),
            title: "Tab limit reached".into(),
            text,
            note: String::new(),
            buttons: if at_most {
                vec!["OK".into()]
            } else {
                vec!["Not now".into(), "Raise Tab Limit".into()]
            },
            long: false,
            link: String::new(),
            link_url: String::new(),
        });
    }
    if let Some(tip) = graphics_tips::pending() {
        let (title, text, note) = tip_texts(&tip);
        let (id, buttons) = match tip {
            Tip::QualityLow { .. } => ("tip:quality", vec!["OK".to_owned()]),
            Tip::PerformanceMode { .. } => ("tip:performance", vec!["Not now".to_owned(), "Turn on".to_owned()]),
        };
        return Some(PromptView {
            id: id.into(),
            title: title.into(),
            text,
            note: note.into(),
            buttons,
            long: false,
            link: String::new(),
            link_url: String::new(),
        });
    }
    if mas_migration_waiting(bot) {
        return Some(mas_migration_prompt(crate::host::host().main_app_installed()));
    }
    None
}

/// The view, for a shell: reading it takes the dialogs from egui for a few seconds.
pub fn view(bot: &Arc<Bot>) -> PromptsView {
    *lock(&SHELL_READ) = Some(Instant::now());
    PromptsView { prompt: current(bot) }
}

/// The prompts' actions (`POST /models/prompts/do`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum PromptsAct {
    /// Answers the prompt `id` with its `button` (its index; none when closed without one: Back,
    /// a tap outside). See [`answer`].
    Answer { id: String, button: Option<u32> },
}

pub fn act(bot: &Arc<Bot>, act: PromptsAct) -> Result<Json, String> {
    match act {
        PromptsAct::Answer { id, button } => answer(bot, &id, button.map(|b| b as usize)),
    }
}

/// What answering a prompt opens: `window` (an egui window), `open` (a native screen:
/// "app_options" for Raise Tab Limit, "crashes" for Show report) and `report` (the crash report
/// Show report opens, by its name), each empty when nothing opens.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PromptAnswer {
    pub window: String,
    pub open: String,
    pub report: String,
}

fn answered(window: &str, open: &str, report: String) -> Result<PromptAnswer, String> {
    Ok(PromptAnswer {
        window: window.to_owned(),
        open: open.to_owned(),
        report,
    })
}

/// Answers the prompt `id` with `button`, as [`answer_prompt`] does: its answer as the control
/// API gives it.
pub fn answer(bot: &Arc<Bot>, id: &str, button: Option<usize>) -> Result<Json, String> {
    serde_json::to_value(answer_prompt(bot, id, button)?).map_err(|e| e.to_string())
}

/// Answers the prompt `id` with `button` (its index; none when closed without one). Only the
/// prompt still waiting is answered: an answer to one already gone does nothing.
pub fn answer_prompt(bot: &Arc<Bot>, id: &str, button: Option<usize>) -> Result<PromptAnswer, String> {
    // Only the prompt still waiting: an answer to one already gone does nothing.
    let Some(now) = current(bot) else {
        return answered("", "", String::new());
    };
    if now.id != id {
        return answered("", "", String::new());
    }
    let (window, mut open) = ("", "");
    let mut report = String::new();
    let main = |b: Option<usize>| b.is_some_and(|b| b + 1 == now.buttons.len());
    match id.split_once(':').map_or(id, |(kind, _)| kind) {
        "box" => {
            if let Some(m) = bot.scripts.message_box() {
                bot.scripts
                    .answer_message_box(m.id, button.filter(|b| *b < m.buttons.len()));
            }
        }
        "butler" => {
            if let Some(notice) = bot.butler.suspend_notice() {
                // Closing it keeps the follow suspended, as Yes does.
                turu_bot::butler::answer_suspend(bot, notice.id, button != Some(0));
            }
        }
        "crash" => {
            let newest = answer_crashes();
            if main(button)
                && let Some(newest) = newest
            {
                open = "crashes";
                report = newest.name;
            }
        }
        "uploads" => answer_crash_upload_question(button.map(|b| b == 1)),
        "tab-limit" => {
            answer_tab_refused();
            if now.buttons.len() > 1 && main(button) {
                open = "app_options";
            }
        }
        "tip" => {
            if let Some(tip) = graphics_tips::pending() {
                answer_tip(&tip, main(button));
            }
        }
        "mas-migration" => {
            MAS_MIGRATION_DISMISSED.store(true, Ordering::Relaxed);
            if main(button) {
                let platform = crate::host::host();
                if !(platform.main_app_installed() && platform.open_main_app()) {
                    if turu_bot::updates::available().is_none() {
                        crate::turu::check_client_updates_now();
                    }
                    open = "client_update";
                }
            }
        }
        other => return Err(format!("no prompt {other}")),
    }
    answered(window, open, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stale_answer_does_nothing() {
        let bot = Bot::new();
        assert_eq!(view(&bot).prompt, None);
        assert!(native_shown());
        let reply = answer(&bot, "box:7", Some(0)).unwrap();
        assert_eq!(reply, json!({ "window": "", "open": "", "report": "" }));
        let read = |body: Json| serde_json::from_value::<PromptsAct>(body);
        assert!(read(json!({ "action": "answer" })).is_err());
        assert_eq!(
            read(json!({ "action": "answer", "id": "box:7", "button": null })).unwrap(),
            PromptsAct::Answer {
                id: "box:7".into(),
                button: None
            }
        );
        // Default host (tab_max == 4, as Turu Mas / AIR): generic tab wording, no Ruffle/No Flash.
        let (text, at_most) = tab_limit_text(4);
        assert!(at_most && text.starts_with("4 tabs are open"));
        let (air_one, air_at_most) = tab_limit_text(1);
        assert!(!air_at_most);
        assert!(!air_one.contains("Ruffle") && !air_one.contains("No Flash"));
        assert_eq!(air_one.split(' ').take(3).collect::<Vec<_>>(), ["1", "tab", "is"]);

        // Android host: Ruffle + No Flash wording below the most Ruffle tabs (9), no Raise Tab
        // Limit at it, and every tab named once the pool (20) is full.
        let android = TabCaps {
            ruffle: crate::slots::RUFFLE_MOST as usize,
            pool: crate::slots::POOL as usize,
        };
        let (android_four, android_at_most) = tab_limit_text_for(4, android);
        assert!(!android_at_most);
        assert!(android_four.contains("Ruffle Tab Limit (4)") && android_four.contains("No Flash"));
        let (android_nine, nine_at_most) = tab_limit_text_for(9, android);
        assert!(nine_at_most && android_nine.starts_with("9 Ruffle tabs are open"));
        assert!(android_nine.contains("No Flash"));
        let (android_full, full_at_most) = tab_limit_text_for(20, android);
        assert!(full_at_most && android_full.starts_with("20 tabs are open"));

        // blocking_limit_for: Ruffle hits Tab Limit at 4, Protocol bypasses it up to the pool.
        assert_eq!(blocking_limit_for(4, 4, 4, android, false), Some(4));
        assert_eq!(blocking_limit_for(4, 4, 4, android, true), None);
        assert_eq!(blocking_limit_for(5, 0, 4, android, false), None);
        assert_eq!(blocking_limit_for(19, 4, 4, android, true), None);
        assert_eq!(blocking_limit_for(20, 4, 4, android, true), Some(20));
        assert_eq!(blocking_limit_for(20, 4, 4, android, false), Some(20));
        // The most Ruffle tabs, also with Tab Limit lowered since: No Flash still opens.
        assert_eq!(blocking_limit_for(9, 9, 9, android, false), Some(9));
        assert_eq!(blocking_limit_for(9, 9, 4, android, false), Some(9));
        assert_eq!(blocking_limit_for(9, 9, 9, android, true), None);
        // Tab Limit lowered under the tabs open.
        assert_eq!(blocking_limit_for(6, 6, 4, android, false), Some(4));
        assert_eq!(tab_refusal_for(4, android), "the Tab Limit is reached");
        assert_eq!(tab_refusal_for(9, android), "the Tab Limit is reached");
        assert_eq!(tab_refusal_for(20, android), "every tab is in use");
        // Turu Mas: one limit for every tab.
        let mas = TabCaps { ruffle: 4, pool: 4 };
        assert_eq!(tab_refusal_for(4, mas), "the Tab Limit is reached");
        assert_eq!(blocking_limit_for(2, 2, 2, mas, false), Some(2));
        assert_eq!(blocking_limit_for(4, 4, 4, mas, false), Some(4));

        // Turu Mas deprecation prompt: Download Turu when not installed, Open Turu when installed,
        // and gating rules (only Turu Mas, not dismissed, not behind native crash dialog, no script).
        assert!(mas_migration_waiting_for(true, false, false, false, false));
        assert!(!mas_migration_waiting_for(false, false, false, false, false));
        assert!(!mas_migration_waiting_for(true, true, false, false, false));
        assert!(!mas_migration_waiting_for(true, false, true, false, false));
        assert!(!mas_migration_waiting_for(true, false, false, true, false));
        assert!(!mas_migration_waiting_for(true, false, false, false, true));

        let download = mas_migration_prompt(false);
        assert_eq!(download.id, "mas-migration");
        assert_eq!(download.buttons, ["Later", "Download Turu"]);
        assert!(download.note.contains("alongside Turu Mas"));
        let installed = mas_migration_prompt(true);
        assert_eq!(installed.id, "mas-migration");
        assert_eq!(installed.buttons, ["Later", "Open Turu"]);
        assert!(installed.note.contains("uninstall Turu Mas"));

        // Native crash-upload dialog holds off mas-migration until answered.
        begin_crash_upload_question();
        assert!(UPLOADS_ASKING.load(Ordering::Relaxed));
        answer_crash_upload_question(None);
        assert!(!UPLOADS_ASKING.load(Ordering::Relaxed));
    }

    #[test]
    fn crash_notice_picks_up_async_reports_during_startup_window() {
        let dir = std::env::temp_dir().join(format!("turu-crash-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp crash dir");

        let notice = Mutex::new(CrashNotice::new());
        let t0 = Instant::now();
        // Initial scan before async CrashReports.collect() finishes sees nothing.
        assert!(refresh_crash_notice(&notice, &dir, t0).is_empty());

        // Async collector writes a report shortly after.
        std::fs::write(dir.join("exit-2026-12-17.txt"), "Turu closed\n").expect("write report");
        // Within CRASH_SCAN_EVERY, re-scan is throttled.
        assert!(refresh_crash_notice(&notice, &dir, t0 + Duration::from_secs(1)).is_empty());
        // After CRASH_SCAN_EVERY, the report is picked up.
        let found = refresh_crash_notice(&notice, &dir, t0 + CRASH_SCAN_EVERY);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "exit-2026-12-17.txt");

        // Answering clears the notice and stops further re-scans for this run.
        assert!(lock(&notice).answer().is_some());
        std::fs::write(dir.join("exit-2026-12-17-after-answer.txt"), "Second\n").expect("write second report");
        assert!(refresh_crash_notice(&notice, &dir, t0 + CRASH_SCAN_EVERY * 2).is_empty());

        // A fresh notice with no unseen reports (answered == false) stops scanning after
        // CRASH_SCAN_WINDOW expires.
        let empty_dir = std::env::temp_dir().join(format!("turu-crash-notice-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty_dir);
        std::fs::create_dir_all(&empty_dir).expect("create temp expired dir");
        let expired = Mutex::new(CrashNotice::new());
        assert!(refresh_crash_notice(&expired, &empty_dir, t0).is_empty());
        std::fs::write(empty_dir.join("exit-2026-12-17-late.txt"), "Late\n").expect("write late report");
        assert!(refresh_crash_notice(&expired, &empty_dir, t0 + CRASH_SCAN_WINDOW).is_empty());
        let _ = std::fs::remove_dir_all(&empty_dir);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
