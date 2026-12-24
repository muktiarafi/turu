//! Tools & Helpers > Grabber (VibeSkua `GrabberView` / `GrabberListView`): lists of shops,
//! quests, items and monsters; each grabs its game data on a bot thread into a searchable list
//! with each row's details, Copy / Export, and its own actions (Buy, Accept, Equip, Kill, ...).
//! The readers and actions are `turu_bot::grabber`.
//!
//! Per tab ([`State`]): each list's rows as last grabbed (with a revision), what runs, its status
//! text, the quantity an action asks for and the message box it shows (both shells answer the same
//! question), and a native page's list, search, page and the row whose details it shows. Shells
//! keep their own selection, as rows' positions in the list. Every function here locks the state
//! only briefly and never while calling the bot, so a shell may call them from a frame.

use super::Control;
use super::tab_state::{PerTab, Shared, lock};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use turu_bot::Bot;
use turu_bot::grabber::{self, GrabAction, GrabKind, Grabbed, MapScanners, OpenShop, Prepared};
use turu_bot::map_quests;
use turu_bot::models::MapQuest;
use turu_bot::quest_cache::{HttpSource, QuestSource};

/// A native page's rows per page.
pub const PAGE_SIZE: usize = 100;

/// One list's state (VibeSkua `GrabberListViewModel`).
#[derive(Default)]
pub struct List {
    items: Arc<Vec<Grabbed>>,
    revision: u64,
    /// Grabbing or running an action.
    busy: bool,
    /// The status text, and when it goes away (never while busy).
    message: Option<(String, Option<Instant>)>,
    /// A message box an action asked for (title, text).
    notice: Option<(String, String)>,
    /// The quantity an action asks for first.
    ask: Option<Ask>,
    cancel: Arc<AtomicBool>,
}

struct Ask {
    action: GrabAction,
    selected: Vec<Grabbed>,
    title: String,
    prompt: String,
}

pub struct State {
    lists: HashMap<GrabKind, List>,
    native: Native,
}

impl Default for State {
    fn default() -> Self {
        Self {
            lists: GrabKind::ALL.into_iter().map(|k| (k, List::default())).collect(),
            native: Native::default(),
        }
    }
}

/// A native page's list, search and page, the rows as last filtered, and the row whose details
/// it shows.
struct Native {
    kind: GrabKind,
    search: String,
    page: usize,
    made: Option<(GrabKind, String, u64)>,
    filtered: Vec<usize>,
    detail: Option<usize>,
}

impl Default for Native {
    fn default() -> Self {
        Self {
            kind: GrabKind::Shops,
            search: String::new(),
            page: 0,
            made: None,
            filtered: Vec::new(),
            detail: None,
        }
    }
}

pub static STATE: PerTab<State> = PerTab::new();

impl State {
    fn list(&mut self, kind: GrabKind) -> &mut List {
        self.lists.entry(kind).or_default()
    }

    /// Fresh rows for `kind`.
    fn set_items(&mut self, kind: GrabKind, items: Vec<Grabbed>) {
        let list = self.list(kind);
        list.items = Arc::new(items);
        list.revision += 1;
        if self.native.kind == kind {
            self.native.detail = None;
        }
    }

    /// After Load Shop: the shop's row gets its name, in its place (so the revision, and what's
    /// checked, stay), and its items are Open Shop Items' rows.
    fn show_open_shop(&mut self, open: OpenShop) {
        let shops = self.list(GrabKind::Shops);
        if let Some(at) = shops.items.iter().position(|row| row.id() == open.shop.id()) {
            Arc::make_mut(&mut shops.items)[at] = open.shop;
            // The search may match the name.
            self.native.made = None;
        }
        self.set_items(GrabKind::ShopItems, open.items);
    }

    /// After Open / Accept / Fake Complete on unloaded SWF quests: upgrade each matching row in
    /// place to a full `Grabbed::Quest`, keeping revision and selection intact.
    fn show_loaded_quests(&mut self, loaded: Vec<turu_bot::models::Quest>) {
        if loaded.is_empty() {
            return;
        }
        let quests = self.list(GrabKind::Quests);
        let mut changed = false;
        for quest in loaded {
            if let Some(at) = quests.items.iter().position(|row| row.id() == quest.id) {
                Arc::make_mut(&mut quests.items)[at] = Grabbed::Quest(quest);
                changed = true;
            }
        }
        if changed {
            self.native.made = None;
        }
    }

    /// The names of quests that weren't known when they were grabbed, in place as
    /// [`Self::show_loaded_quests`].
    fn show_quest_names(&mut self, named: Vec<MapQuest>) {
        let quests = self.list(GrabKind::Quests);
        for quest in named.into_iter().filter(|q| !q.name.is_empty()) {
            if let Some(at) = quests.items.iter().position(|row| row.id() == quest.id) {
                Arc::make_mut(&mut quests.items)[at] = Grabbed::MapQuest(quest);
            }
        }
        self.native.made = None;
    }
}

/// A list's key, as the views and actions name it: its title.
pub fn kind_of(key: &str) -> Option<GrabKind> {
    GrabKind::ALL.into_iter().find(|k| k.title() == key)
}

fn action_of(kind: GrabKind, key: &str) -> Option<GrabAction> {
    kind.actions().iter().copied().find(|a| a.label() == key)
}

/// VibeSkua `ApplyFilter`: the rows whose summary contains the search, ignoring case.
pub fn filter(items: &[Grabbed], search: &str) -> Vec<usize> {
    let query = search.trim().to_lowercase();
    (0..items.len())
        .filter(|&i| query.is_empty() || items[i].summary().to_lowercase().contains(&query))
        .collect()
}

/// Whether fights (Kill) must wait: a script, a Console snippet or Auto Attack/Hunt runs.
pub fn fights_blocked(bot: &Bot) -> bool {
    bot.scripts.status().is_active() || bot.scripts.is_snippet_running() || bot.auto.is_running()
}

// --- what a shell reads ----------------------------------------------------------------------

/// One list as a shell shows it: its rows and what runs.
pub struct Snapshot {
    pub items: Arc<Vec<Grabbed>>,
    pub revision: u64,
    pub busy: bool,
    pub message: Option<String>,
    pub notice: Option<(String, String)>,
    /// The quantity question (title, prompt).
    pub ask: Option<(String, String)>,
}

pub fn snapshot(bot: &Arc<Bot>, kind: GrabKind) -> Snapshot {
    let state = STATE.of(bot);
    let mut s = lock(&state);
    let list = s.list(kind);
    expire(list);
    Snapshot {
        items: list.items.clone(),
        revision: list.revision,
        busy: list.busy,
        message: list.message.as_ref().map(|(text, _)| text.clone()),
        notice: list.notice.clone(),
        ask: list.ask.as_ref().map(|a| (a.title.clone(), a.prompt.clone())),
    }
}

fn expire(list: &mut List) {
    if list
        .message
        .as_ref()
        .is_some_and(|(_, until)| until.is_some_and(|u| Instant::now() >= u))
    {
        list.message = None;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabberView {
    pub lists: Vec<GrabListView>,
    /// The list on show (its title).
    pub kind: String,
    /// Several rows may be checked (not Shops, Temp Inventory).
    pub multiple: bool,
    pub actions: Vec<GrabActionView>,
    pub busy: bool,
    /// "Working...", "Buying 3 items...", "Copied 4 item(s) to clipboard." ...
    pub message: Option<String>,
    pub notice: Option<GrabNoticeView>,
    /// An action asks for a quantity first.
    pub ask: Option<GrabNoticeView>,
    /// The rows' revision: a shell's checked rows belong to one revision.
    pub revision: u64,
    pub grabbed: u32,
    /// The search as the slot has it, so the page knows its typing reached it.
    pub search: String,
    pub matches: u32,
    pub page: u32,
    pub pages: u32,
    pub rows: Vec<GrabRowView>,
    /// The fields of the row whose details are asked for.
    pub details: Option<GrabDetailsView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabListView {
    pub title: String,
    /// "SHOPS", "QUESTS", "ITEMS", "MONSTERS".
    pub group: String,
    /// Rows grabbed into it.
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabActionView {
    pub label: String,
    /// Sell and Sell All, shown in red.
    pub destructive: bool,
    pub control: Control,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabNoticeView {
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabRowView {
    /// Its place in the list (the actions' `positions`).
    pub position: u32,
    pub id: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabDetailsView {
    pub position: u32,
    pub title: String,
    pub fields: Vec<GrabFieldView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(facet::Facet), facet(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct GrabFieldView {
    pub key: String,
    pub value: String,
}

pub fn view(bot: &Arc<Bot>) -> GrabberView {
    let blocked = fights_blocked(bot);
    let state = STATE.of(bot);
    // Filter outside the lock when the list, the search or the rows changed.
    let (want, made, items) = {
        let mut s = lock(&state);
        let (kind, search) = (s.native.kind, s.native.search.clone());
        let list = s.list(kind);
        (
            (kind, search, list.revision),
            s.native.made.clone(),
            s.lists[&kind].items.clone(),
        )
    };
    if made.as_ref() != Some(&want) {
        let filtered = filter(&items, &want.1);
        let mut s = lock(&state);
        if (s.native.kind, s.native.search.as_str()) == (want.0, want.1.as_str())
            && s.lists[&want.0].revision == want.2
            && Arc::ptr_eq(&s.lists[&want.0].items, &items)
        {
            s.native.filtered = filtered;
            s.native.made = Some(want);
        }
    }
    let mut s = lock(&state);
    let kind = s.native.kind;
    let lists = GrabKind::ALL
        .into_iter()
        .map(|k| GrabListView {
            title: k.title().to_owned(),
            group: k.group().to_owned(),
            count: s.lists.get(&k).map_or(0, |l| l.items.len() as u32),
        })
        .collect();
    let detail = s.native.detail;
    let list = s.list(kind);
    expire(list);
    let busy = list.busy;
    let actions = kind
        .actions()
        .iter()
        .map(|&a| GrabActionView {
            label: a.label().to_owned(),
            destructive: a.destructive(),
            control: if busy {
                Control::off("Busy")
            } else if a.fights() && blocked {
                Control::off("Stop the script, Console snippet or Auto Attack/Hunt first")
            } else {
                Control::on()
            },
        })
        .collect();
    let message = list.message.as_ref().map(|(text, _)| text.clone());
    let notice = list.notice.as_ref().map(|(title, text)| GrabNoticeView {
        title: title.clone(),
        text: text.clone(),
    });
    let ask = list.ask.as_ref().map(|a| GrabNoticeView {
        title: a.title.clone(),
        text: a.prompt.clone(),
    });
    let (items, revision) = (list.items.clone(), list.revision);
    let details = detail
        .and_then(|i| items.get(i).map(|item| (i, item)))
        .map(|(i, item)| GrabDetailsView {
            position: i as u32,
            title: item.name().to_owned(),
            fields: item
                .details()
                .into_iter()
                .map(|(key, value)| GrabFieldView { key, value })
                .collect(),
        });
    let n = &s.native;
    let pages = n.filtered.len().div_ceil(PAGE_SIZE).max(1);
    let page = n.page.min(pages - 1);
    let rows = n
        .filtered
        .iter()
        .skip(page * PAGE_SIZE)
        .take(PAGE_SIZE)
        .filter_map(|&i| items.get(i).map(|item| (i, item)))
        .map(|(i, item)| GrabRowView {
            position: i as u32,
            id: item.id(),
            text: item.row(),
        })
        .collect();
    GrabberView {
        lists,
        kind: kind.title().to_owned(),
        multiple: kind.select_multiple(),
        actions,
        busy,
        message,
        notice,
        ask,
        revision,
        grabbed: items.len() as u32,
        search: n.search.clone(),
        matches: n.filtered.len() as u32,
        page: page as u32,
        pages: pages as u32,
        rows,
        details,
    }
}

// --- what a shell does -----------------------------------------------------------------------

/// Shows `text` as `kind`'s status for `seconds` (0: until replaced).
pub fn report(bot: &Arc<Bot>, kind: GrabKind, text: impl Into<String>, seconds: u64) {
    report_in(&STATE.of(bot), kind, text, seconds);
}

fn report_in(state: &Shared<State>, kind: GrabKind, text: impl Into<String>, seconds: u64) {
    let until = (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds));
    lock(state).list(kind).message = Some((text.into(), until));
}

/// VibeSkua `Grab`.
pub fn grab(bot: &Arc<Bot>, kind: GrabKind) {
    let state = STATE.of(bot);
    {
        let mut s = lock(&state);
        let list = s.list(kind);
        if list.busy {
            return;
        }
        list.busy = true;
        list.message = Some(("Working...".into(), None));
    }
    crate::turu::spawn_action_for(bot.clone(), "Grab", move |bot| {
        let scan = MapScanners {
            items: &crate::map_items::scan,
            shops: &crate::map_shops::scan,
            quests: &crate::map_quests::scan,
        };
        let grabbed = match kind {
            GrabKind::Shops => grabber::shops(bot, scan.shops),
            GrabKind::Quests => grabber::quests(bot, scan.quests),
            _ => grabber::grab(bot, kind, scan).map(|items| (items, None)),
        };
        match grabbed {
            Ok((items, note)) => {
                let unnamed = unnamed_quests(&items);
                lock(&state).set_items(kind, items);
                let names = name_quests(bot, &state, unnamed, &HttpSource::from_env());
                match note.or(names.err()) {
                    Some(note) => report_in(&state, kind, note, 4),
                    None => report_in(&state, kind, "Finished.", 1),
                }
            }
            Err(e) => report_in(&state, kind, format!("Grab failed: {e}"), 4),
        }
        lock(&state).list(kind).busy = false;
        Ok(())
    });
}

/// The quests among `rows` nothing has named yet.
fn unnamed_quests(rows: &[Grabbed]) -> Vec<MapQuest> {
    rows.iter()
        .filter_map(|row| match row {
            Grabbed::MapQuest(q) if q.name.is_empty() => Some(q.clone()),
            _ => None,
        })
        .collect()
}

/// Names the `unnamed` quests just listed when the quest data that names them was never
/// downloaded. The rows show meanwhile. An error is a note for the status.
///
/// Turu: VibeSkua ships `QuestData.json`; Turu doesn't, and only the Loader downloaded it.
fn name_quests(
    bot: &Bot,
    state: &Shared<State>,
    mut unnamed: Vec<MapQuest>,
    source: &dyn QuestSource,
) -> Result<(), String> {
    // With the file there, a quest it lacks has no name to find until the game loads it.
    if unnamed.is_empty() || bot.paths.quest_data_file().is_file() {
        return Ok(());
    }
    report_in(state, GrabKind::Quests, "Downloading quest names...", 0);
    map_quests::download_names(bot, &mut unnamed, source)
        .map_err(|e| format!("Couldn't download the quest names: {e}"))?;
    lock(state).show_quest_names(unnamed);
    Ok(())
}

/// The rows at `positions` of `kind`'s rows of `revision` (a shell's checked rows).
fn rows(state: &Shared<State>, kind: GrabKind, positions: &[usize], revision: u64) -> Result<Vec<Grabbed>, String> {
    let mut s = lock(state);
    let list = s.list(kind);
    if list.revision != revision {
        return Err("The list was grabbed again: check the rows again".into());
    }
    Ok(positions.iter().filter_map(|&i| list.items.get(i).cloned()).collect())
}

/// An action's button: VibeSkua's checks first (`grabber::prepare`), then it runs, asks for a
/// quantity, shows a message box or a status.
pub fn start(bot: &Arc<Bot>, kind: GrabKind, action: GrabAction, selected: Vec<Grabbed>) {
    let refs: Vec<&Grabbed> = selected.iter().collect();
    match grabber::prepare(action, &refs) {
        Prepared::Run => run(bot, kind, action, selected, None),
        Prepared::AskQuantity { title, prompt } => {
            report(bot, kind, format!("{title}, input quantity..."), 0);
            lock(&STATE.of(bot)).list(kind).ask = Some(Ask {
                action,
                selected,
                title,
                prompt,
            });
        }
        Prepared::Warn {
            title,
            message,
            progress,
        } => {
            if !progress.is_empty() {
                report(bot, kind, progress, 2);
            }
            lock(&STATE.of(bot)).list(kind).notice = Some((title, message));
        }
        Prepared::Report(text) => report(bot, kind, text, 2),
    }
}

/// The quantity question's answer: `None` is Cancel. VibeSkua does nothing for a quantity that
/// isn't a number.
pub fn answer(bot: &Arc<Bot>, kind: GrabKind, text: Option<&str>) {
    let Some(ask) = lock(&STATE.of(bot)).list(kind).ask.take() else {
        return;
    };
    match text.map(|t| t.trim().parse::<i64>().ok()) {
        Some(Some(quantity)) => run(bot, kind, ask.action, ask.selected, Some(quantity)),
        Some(None) => lock(&STATE.of(bot)).list(kind).message = None,
        None => report(bot, kind, "Cancelled.", 1),
    }
}

/// Closes the message box.
pub fn dismiss(bot: &Arc<Bot>, kind: GrabKind) {
    lock(&STATE.of(bot)).list(kind).notice = None;
}

/// Cancel: the task stops between items and ends a kill.
pub fn cancel(bot: &Arc<Bot>, kind: GrabKind) {
    lock(&STATE.of(bot)).list(kind).cancel.store(true, Ordering::Release);
}

/// VibeSkua `GrabberTask`: runs the action on the selected rows.
fn run(bot: &Arc<Bot>, kind: GrabKind, action: GrabAction, selected: Vec<Grabbed>, quantity: Option<i64>) {
    let state = STATE.of(bot);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut s = lock(&state);
        let list = s.list(kind);
        list.cancel = cancel.clone();
        list.busy = true;
    }
    crate::turu::spawn_action_for(bot.clone(), action.label(), move |bot| {
        let refs: Vec<&Grabbed> = selected.iter().collect();
        let progress = |text: String| report_in(&state, kind, text, 0);
        let done = grabber::run(bot, action, &refs, quantity, &progress, &cancel).and_then(|notice| {
            if action == GrabAction::LoadShop
                && let Some(row) = selected.first()
                && let Some(open) = grabber::open_shop(bot, row)?
            {
                let name = open.shop.name().trim();
                let label = if name.is_empty() {
                    format!("Shop {}", open.shop.id())
                } else {
                    name.to_owned()
                };
                progress(format!("{label} is open: see Open Shop Items."));
                lock(&state).show_open_shop(open);
            } else if !cancel.load(Ordering::Acquire)
                && kind == GrabKind::Quests
                && matches!(action, GrabAction::Open | GrabAction::Accept | GrabAction::FakeComplete)
            {
                let unloaded_ids: Vec<i64> = selected
                    .iter()
                    .filter_map(|row| match row {
                        Grabbed::MapQuest(q) => Some(q.id),
                        _ => None,
                    })
                    .collect();
                if !unloaded_ids.is_empty() {
                    let loaded = grabber::loaded_quests_from_tree(bot, &unloaded_ids)?;
                    lock(&state).show_loaded_quests(loaded);
                }
            }
            Ok(notice)
        });
        match done {
            Ok(notice) => lock(&state).list(kind).notice = notice,
            Err(_) if cancel.load(Ordering::Acquire) => progress("Task cancelled.".into()),
            Err(e) => progress(format!("Operation failed: {e}")),
        }
        let mut s = lock(&state);
        let list = s.list(kind);
        list.busy = false;
        // VibeSkua clears the status a second after the task. Load Shop's says where to look, or
        // that the shop didn't load: longer to read.
        let seconds = if action == GrabAction::LoadShop { 4 } else { 1 };
        if let Some((_, until)) = list.message.as_mut() {
            *until = Some(Instant::now() + Duration::from_secs(seconds));
        }
        Ok(())
    });
}

/// Copy's text for `targets` (the selected rows, or every shown row), with its status.
pub fn copy_text(bot: &Arc<Bot>, kind: GrabKind, targets: &[&Grabbed]) -> Option<String> {
    if targets.is_empty() {
        report(bot, kind, "No items to copy.", 3);
        return None;
    }
    report(bot, kind, format!("Copied {} item(s) to clipboard.", targets.len()), 3);
    Some(grabber::export_text(kind.title(), targets))
}

/// Grabber's actions (`POST /models/grabber/do`). `kind` is a list's title ("Inventory"); without
/// one, the list the page shows. `positions` and `revision` are rows checked in that grab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "typegen",
    derive(facet::Facet),
    facet(tag = "action", rename_all = "kebab-case")
)]
#[serde(tag = "action", rename_all = "kebab-case")]
#[repr(C)]
pub enum GrabberAct {
    /// Shows another list (a fresh search and page).
    Select {
        kind: Option<String>,
    },
    /// Searches the list (back to its first page), and or turns to `page`.
    Search {
        search: Option<String>,
        page: Option<u32>,
    },
    /// Shows a row's details, or closes them (none).
    Detail {
        position: Option<u32>,
    },
    Grab {
        kind: Option<String>,
    },
    /// Runs the list's action labelled `label` on the checked rows.
    Run {
        kind: Option<String>,
        label: String,
        positions: Vec<u32>,
        revision: u64,
    },
    /// Answers the quantity an action asks for.
    Quantity {
        kind: Option<String>,
        value: Option<String>,
    },
    CancelAsk {
        kind: Option<String>,
    },
    Dismiss {
        kind: Option<String>,
    },
    Cancel {
        kind: Option<String>,
    },
    /// The checked rows (or, none checked, every shown row) as text: answers `{ "text": ... }`.
    Copy {
        kind: Option<String>,
        positions: Vec<u32>,
        revision: u64,
    },
}

/// Runs `act`; Copy answers `{ "text": ... }`.
pub fn act(bot: &Arc<Bot>, act: GrabberAct) -> Result<Json, String> {
    let state = STATE.of(bot);
    let kind = |key: Option<String>| match key {
        Some(key) => kind_of(&key).ok_or_else(|| format!("no list {key}")),
        None => Ok(lock(&state).native.kind),
    };
    let positions = |p: Vec<u32>| -> Vec<usize> { p.into_iter().map(|p| p as usize).collect() };
    match act {
        GrabberAct::Select { kind: key } => {
            let kind = kind(key)?;
            let mut s = lock(&state);
            if s.native.kind != kind {
                s.native.kind = kind;
                s.native.search.clear();
                s.native.page = 0;
                s.native.detail = None;
            }
        }
        GrabberAct::Search { search, page } => {
            let mut s = lock(&state);
            if let Some(search) = search
                && search != s.native.search
            {
                s.native.search = search;
                s.native.page = 0;
            }
            if let Some(page) = page {
                s.native.page = page as usize;
            }
        }
        GrabberAct::Detail { position } => lock(&state).native.detail = position.map(|p| p as usize),
        GrabberAct::Grab { kind: key } => grab(bot, kind(key)?),
        GrabberAct::Run {
            kind: key,
            label,
            positions: picked,
            revision,
        } => {
            let kind = kind(key)?;
            let action = action_of(kind, &label).ok_or_else(|| format!("{} has no {label}", kind.title()))?;
            if action.fights() && fights_blocked(bot) {
                return Err("Stop the script, Console snippet or Auto Attack/Hunt first".into());
            }
            let selected = rows(&state, kind, &positions(picked), revision)?;
            start(bot, kind, action, selected);
        }
        GrabberAct::Quantity { kind: key, value } => answer(bot, kind(key)?, Some(value.as_deref().unwrap_or(""))),
        GrabberAct::CancelAsk { kind: key } => answer(bot, kind(key)?, None),
        GrabberAct::Dismiss { kind: key } => dismiss(bot, kind(key)?),
        GrabberAct::Cancel { kind: key } => cancel(bot, kind(key)?),
        GrabberAct::Copy {
            kind: key,
            positions: picked,
            revision,
        } => {
            let kind = kind(key)?;
            let picked = rows(&state, kind, &positions(picked), revision)?;
            // None checked: every row the search shows.
            let all: Vec<Grabbed> = if picked.is_empty() {
                let mut s = lock(&state);
                let filtered = s.native.filtered.clone();
                let list = s.list(kind);
                filtered.iter().filter_map(|&i| list.items.get(i).cloned()).collect()
            } else {
                picked
            };
            let refs: Vec<&Grabbed> = all.iter().collect();
            return super::to_json(&super::CopiedText {
                text: copy_text(bot, kind, &refs),
            });
        }
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use turu_bot::models::{MapQuestSource, MapShop, Quest, ShopInfo, ShopItem};

    #[test]
    fn every_list_and_action_has_a_key() {
        for kind in GrabKind::ALL {
            assert_eq!(kind_of(kind.title()), Some(kind));
            for &action in kind.actions() {
                assert_eq!(action_of(kind, action.label()), Some(action));
            }
        }
    }

    fn run(positions: Vec<u32>, revision: u64) -> GrabberAct {
        GrabberAct::Run {
            kind: None,
            label: "To Inventory".into(),
            positions,
            revision,
        }
    }

    /// The body a shell sends, as the generated Kotlin writes it (a `null` for an option left out).
    #[test]
    fn actions_read_the_shells_json() {
        let read = |body: Json| serde_json::from_value::<GrabberAct>(body).unwrap();
        assert_eq!(
            read(json!({ "action": "cancel-ask", "kind": null })),
            GrabberAct::CancelAsk { kind: None }
        );
        assert_eq!(
            read(json!({ "action": "search", "search": "x", "page": null })),
            GrabberAct::Search {
                search: Some("x".into()),
                page: None
            }
        );
        // An option may also be left out.
        assert_eq!(
            read(json!({ "action": "detail" })),
            GrabberAct::Detail { position: None }
        );
        assert_eq!(
            read(
                json!({ "action": "run", "kind": "Inventory", "label": "To Inventory", "positions": [1, 2], "revision": 3 })
            ),
            GrabberAct::Run {
                kind: Some("Inventory".into()),
                label: "To Inventory".into(),
                positions: vec![1, 2],
                revision: 3,
            }
        );
        assert!(serde_json::from_value::<GrabberAct>(json!({ "action": "nope" })).is_err());
    }

    #[test]
    fn the_page_follows_the_list_and_its_search() {
        let bot = Bot::new();
        let v = view(&bot);
        assert_eq!(
            (v.kind.as_str(), v.grabbed, v.lists.len()),
            ("Shops", 0, GrabKind::ALL.len())
        );
        assert_eq!(v.actions.len(), 1);
        act(
            &bot,
            GrabberAct::Select {
                kind: Some("Inventory".into()),
            },
        )
        .unwrap();
        act(
            &bot,
            GrabberAct::Search {
                search: Some("x".into()),
                page: None,
            },
        )
        .unwrap();
        let v = view(&bot);
        assert_eq!((v.kind.as_str(), v.search.as_str()), ("Inventory", "x"));
        // Another list starts unsearched.
        act(
            &bot,
            GrabberAct::Select {
                kind: Some("Bank Items".into()),
            },
        )
        .unwrap();
        assert_eq!(view(&bot).search, "");
        // Rows checked in another revision are refused.
        let err = act(&bot, run(vec![0], 9));
        assert!(err.is_err());
        // Nothing checked: VibeSkua's "No items found/selected."
        act(&bot, run(vec![], 0)).unwrap();
        assert_eq!(view(&bot).message.as_deref(), Some("No items found/selected."));
    }

    /// Load Shop names the shop's row where it is and shows its items in the other list.
    #[test]
    fn a_loaded_shop_gets_its_name_and_shows_its_items() {
        let row = |id| {
            Grabbed::MapShop(MapShop {
                id,
                ..MapShop::default()
            })
        };
        let mut state = State::default();
        state.set_items(GrabKind::Shops, vec![row(250), row(2455)]);
        let revision = state.list(GrabKind::Shops).revision;
        state.show_open_shop(OpenShop {
            shop: Grabbed::ShopInfo(ShopInfo {
                id: 2455,
                name: "Blacksmith".into(),
                ..ShopInfo::default()
            }),
            items: vec![Grabbed::Shop(ShopItem::default())],
        });
        let shops = state.list(GrabKind::Shops);
        let texts: Vec<String> = shops.items.iter().map(Grabbed::summary).collect();
        assert_eq!(texts, ["[250] Not loaded yet", "[2455] Blacksmith"]);
        // The checked row stays checked.
        assert_eq!(shops.revision, revision);
        let items = state.list(GrabKind::ShopItems);
        assert_eq!((items.items.len(), items.revision), (1, 1));
    }

    /// Opening an unloaded SWF quest upgrades its row in place without resetting selection,
    /// and clears the native search filter cache so the new name matches active searches.
    #[test]
    fn a_loaded_quest_upgrades_in_place() {
        let mut state = State::default();
        state.native.kind = GrabKind::Quests;
        state.native.search = "crag".into();
        state.set_items(
            GrabKind::Quests,
            vec![
                Grabbed::MapQuest(MapQuest {
                    id: 5814,
                    source: MapQuestSource::Pet,
                    ..MapQuest::default()
                }),
                Grabbed::MapQuest(MapQuest {
                    id: 8154,
                    name: "Ultra Engineer".into(),
                    source: MapQuestSource::Map,
                    ..MapQuest::default()
                }),
            ],
        );
        let revision = state.list(GrabKind::Quests).revision;
        state.native.made = Some((GrabKind::Quests, "crag".into(), revision));
        state.show_loaded_quests(vec![Quest {
            id: 5814,
            name: "Assisting Crag and Bamboozle".into(),
            slot: 12,
            ..Quest::default()
        }]);
        assert!(state.native.made.is_none());
        let quests = state.list(GrabKind::Quests);
        let texts: Vec<String> = quests.items.iter().map(Grabbed::summary).collect();
        assert_eq!(
            texts,
            [
                "[5814] Assisting Crag and Bamboozle (Slot: 12)",
                "[8154] Ultra Engineer [Map]",
            ]
        );
        assert_eq!(quests.revision, revision);
        assert_eq!(filter(&quests.items, "crag"), [0]);
    }

    struct Names(Result<&'static str, &'static str>);

    impl QuestSource for Names {
        fn fetch(&self, _etag: Option<&str>) -> Result<turu_bot::quest_cache::Fetched, String> {
            let body = self.0?.as_bytes().to_vec();
            Ok(turu_bot::quest_cache::Fetched::File { body, etag: None })
        }
    }

    /// Quests grabbed before their names were ever downloaded: the rows stay, a failure is a note,
    /// and the names come in place, keeping what's checked.
    #[test]
    fn grabbed_quests_get_their_names_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let bot = Bot::with_paths(turu_bot::paths::Paths {
            root: dir.path().to_owned(),
        });
        let state = STATE.of(&bot);
        let unloaded = |id| {
            Grabbed::MapQuest(MapQuest {
                id,
                ..MapQuest::default()
            })
        };
        let loaded = Grabbed::Quest(Quest {
            id: 7,
            name: "Loaded".into(),
            ..Quest::default()
        });
        lock(&state).set_items(GrabKind::Quests, vec![unloaded(30), loaded, unloaded(40)]);
        let texts = || -> Vec<String> {
            let items = lock(&state).list(GrabKind::Quests).items.clone();
            items.iter().map(Grabbed::summary).collect()
        };
        let revision = lock(&state).list(GrabKind::Quests).revision;
        let name = |source: Names| {
            let unnamed = unnamed_quests(&lock(&state).list(GrabKind::Quests).items);
            assert_eq!(unnamed.iter().map(|q| q.id).collect::<Vec<_>>(), [30, 40]);
            name_quests(&bot, &state, unnamed, &source)
        };

        let before = texts();
        assert_eq!(
            name(Names(Err("offline"))),
            Err("Couldn't download the quest names: offline".into())
        );
        assert_eq!(texts(), before);

        name(Names(Ok(r#"[{ "ID": 30, "Name": "Dragon Hunt" }]"#))).unwrap();
        assert_eq!(
            texts(),
            ["[30] Dragon Hunt [Map]", "[7] Loaded", "[40] Not loaded yet [Map]"]
        );
        assert_eq!(lock(&state).list(GrabKind::Quests).revision, revision);
    }
}
