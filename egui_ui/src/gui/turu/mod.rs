//! Turu's egui UI: VibeSkua's layout (a 34 px top nav bar, tool windows over the game) in
//! Mugetsu's colours. See docs/UI.md.
//!
//! Everything here runs on the UI thread and only reads the bot's cached state (locks held
//! briefly). Anything that touches the game goes through `crate::turu::spawn_action`.

mod accounts;
mod application_options;
mod army;
mod army_queue;
mod army_travel;
mod auto;
mod butler;
mod client_logs;
mod client_update;
mod console;
mod core_bots;
mod cosmetics;
mod current_drops;
mod daily_tracker;
mod fast_travel;
mod files;
mod game_options;
mod gear;
mod grabber;
mod grid_overlay;
mod hotkeys;
mod hotkeys_window;
mod interceptor;
mod junk_items;
mod loader;
mod loadouts;
mod logs;
mod monster_hud;
pub mod native_field;
mod nav_bar;
mod notifications;
mod notify_drop;
mod packet_filters;
mod packet_logger;
mod player_hud;
mod prompt;
mod runtime;
mod scheduler;
mod script_loader;
mod script_options;
mod script_repo;
mod skills;
mod spammer;
mod stats;
mod tab_limit;
mod tab_strip;
mod target_auras;
pub mod theme;
pub use logs::answer_crash_upload_question;
mod widgets;
pub use widgets::{fps_badge, fps_badge_at};

use crate::gui::top_height;
use crate::turu::TabId;
use egui::{Context, Rect, Vec2, Window, pos2, vec2};
use std::collections::HashMap;

/// Which tool windows are open.
#[derive(Default)]
pub struct Windows {
    pub script_loader: bool,
    pub script_options: bool,
    pub script_repo: bool,
    pub scheduler: bool,
    pub game_options: bool,
    pub application_options: bool,
    pub core_bots: bool,
    pub hotkeys: bool,
    pub skills: bool,
    pub stats: bool,
    pub runtime: bool,
    /// Runtime's Notifications: VibeSkua's Notify Drop.
    pub notify_drop: bool,
    pub logs: bool,
    pub console: bool,
    pub packet_logger: bool,
    pub spammer: bool,
    pub interceptor: bool,
    pub current_drops: bool,
    pub loader: bool,
    pub grabber: bool,
    pub junk_items: bool,
    pub fast_travel: bool,
    pub loadouts: bool,
    pub accounts: bool,
    pub army: bool,
    /// Army > Army Queue (VibeSkua Manager's Army Queue tab).
    pub army_queue: bool,
    pub butler: bool,
    pub cosmetics: bool,
    pub daily_tracker: bool,
    /// Diagnostics > Notification Center.
    pub notifications: bool,
    /// The nav bar's "Update" notice: a newer Turu (`client_update`).
    pub client_update: bool,
    /// The windows Android's shell asked to see in egui (a native page's "Full window"): they
    /// stay egui until they close, not handed back to the shell's native page.
    pub egui: Vec<&'static str>,
}

impl Windows {
    /// Opens the window named `key` (its field's name, as `models::rail`'s menus name it);
    /// false for none of that name. "new_tab" opens a tab at the login screen.
    pub fn open(&mut self, key: &str) -> Option<&'static str> {
        let (key, flag): (&'static str, &mut bool) = match key {
            "script_loader" => ("script_loader", &mut self.script_loader),
            "script_options" => ("script_options", &mut self.script_options),
            "script_repo" => ("script_repo", &mut self.script_repo),
            "scheduler" => ("scheduler", &mut self.scheduler),
            "game_options" => ("game_options", &mut self.game_options),
            "application_options" => ("application_options", &mut self.application_options),
            "core_bots" => ("core_bots", &mut self.core_bots),
            "hotkeys" => ("hotkeys", &mut self.hotkeys),
            "skills" => ("skills", &mut self.skills),
            "stats" => ("stats", &mut self.stats),
            "runtime" => ("runtime", &mut self.runtime),
            "notify_drop" => ("notify_drop", &mut self.notify_drop),
            "logs" => ("logs", &mut self.logs),
            "console" => ("console", &mut self.console),
            "packet_logger" => ("packet_logger", &mut self.packet_logger),
            "spammer" => ("spammer", &mut self.spammer),
            "interceptor" => ("interceptor", &mut self.interceptor),
            "current_drops" => ("current_drops", &mut self.current_drops),
            "loader" => ("loader", &mut self.loader),
            "grabber" => ("grabber", &mut self.grabber),
            "junk_items" => ("junk_items", &mut self.junk_items),
            "fast_travel" => ("fast_travel", &mut self.fast_travel),
            "loadouts" => ("loadouts", &mut self.loadouts),
            "accounts" => ("accounts", &mut self.accounts),
            "army" => ("army", &mut self.army),
            "army_queue" => ("army_queue", &mut self.army_queue),
            "butler" => ("butler", &mut self.butler),
            "cosmetics" => ("cosmetics", &mut self.cosmetics),
            "daily_tracker" => ("daily_tracker", &mut self.daily_tracker),
            "notifications" => ("notifications", &mut self.notifications),
            "client_update" => ("client_update", &mut self.client_update),
            "new_tab" => {
                tab_limit::open_tab(Default::default());
                return Some("new_tab");
            }
            _ => return None,
        };
        *flag = true;
        Some(key)
    }
}

/// Where tool windows live: the app window below the nav bar (and the tab strip), or right of
/// the rail.
fn window_area(ctx: &Context) -> Rect {
    let screen = ctx.content_rect();
    let top = (screen.top() + top_height() as f32).min(screen.bottom());
    let left = (screen.left() + crate::gui::left_width() as f32).min(screen.right());
    Rect::from_min_max(pos2(left, top), screen.max)
}

/// A tool window below the nav bar; `slot` staggers the default positions.
///
/// It stays inside [`window_area`] and never gets taller than it, also when the app window
/// shrinks after it opened: content taller than the window scrolls (egui would otherwise grow
/// the window past the screen's bottom and its buttons with it). On a touch screen too small
/// for its default size (a phone) it is a full-screen sheet ([`ToolWindow::sheet`]).
fn window<'a>(ctx: &Context, title: &'a str, size: [f32; 2], slot: u32) -> ToolWindow<'a> {
    let offset = 18.0 * slot as f32;
    let area = window_area(ctx);
    let room = (area.size() - vec2(24.0, 24.0)).max(Vec2::ZERO);
    let min = vec2(260.0, 160.0).min(area.size());
    let window = ToolWindow {
        window: Window::new(title)
            .id(egui::Id::new(("turu_window", title)))
            .default_pos(pos2(16.0 + offset, area.top() + 12.0 + offset))
            .default_size(vec2(size[0], size[1]).min(room).max(min))
            .min_size(min)
            .max_size(area.size())
            .constrain_to(area)
            .vscroll(true)
            .collapsible(false)
            .resizable(true),
        sheet: false,
    };
    if phone_sheet(ctx, size) {
        window.sheet(ctx)
    } else {
        window
    }
}

/// Whether a window of `size` is a full-screen sheet: on a touch screen whose window area can't
/// hold it with a margin around (a phone). A floating window there covers the game anyway, leaves
/// a strip of it to tap by mistake, and its fields end up under the keyboard.
fn phone_sheet(ctx: &Context, size: [f32; 2]) -> bool {
    let area = window_area(ctx);
    widgets::touch() && (area.width() < size[0] + 48.0 || area.height() < size[1] + 48.0)
}

/// An egui [`Window`] made by [`window`].
#[must_use = "call `show`"]
struct ToolWindow<'a> {
    window: Window<'a>,
    /// A full-screen sheet: it can't be moved or resized.
    sheet: bool,
}

impl<'a> ToolWindow<'a> {
    fn open(self, open: &'a mut bool) -> Self {
        Self {
            window: self.window.open(open),
            ..self
        }
    }

    fn resizable(self, resizable: bool) -> Self {
        let resizable = resizable && !self.sheet;
        Self {
            window: self.window.resizable(resizable),
            ..self
        }
    }

    /// The smallest it resizes to, if the app window has room for that; not for a sheet (which
    /// fills the screen).
    fn min_size(self, ctx: &Context, size: Vec2) -> Self {
        if self.sheet {
            return self;
        }
        let room = (window_area(ctx).size() - vec2(24.0, 24.0)).max(Vec2::ZERO);
        Self {
            window: self.window.min_size(size.min(room)),
            ..self
        }
    }

    /// A fixed size, unless it's a sheet (which fills the screen).
    fn fixed_size(self, size: Vec2) -> Self {
        if self.sheet {
            return self;
        }
        Self {
            window: self.window.fixed_size(size),
            ..self
        }
    }

    /// On a phone: the window fills [`window_area`] (less a small margin), as a full-screen
    /// sheet, and follows it when the screen turns. It can't be moved or resized then.
    fn sheet(self, ctx: &Context) -> Self {
        let rect = window_area(ctx).shrink(4.0);
        Self {
            window: self.window.fixed_rect(rect).movable(false).resizable(false),
            sheet: true,
        }
    }

    fn show<R>(self, ctx: &Context, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
        let response = self.window.show(ctx, |ui| {
            let inner = add_contents(ui);
            #[cfg(test)]
            tests::record(ui);
            inner
        })?;
        response.inner
    }
}

/// One tab's windows: each tab is a client of its own, with its own windows and nav bar state
/// (VibeSkua's tabs are whole clients). They show the active tab's bot (`turu::bot()`).
#[derive(Default)]
struct TabUi {
    windows: Windows,
    nav: nav_bar::NavBar,
    script_loader: script_loader::ScriptLoader,
    script_options: script_options::ScriptOptionsWindow,
    script_repo: script_repo::ScriptRepoWindow,
    scheduler: scheduler::SchedulerWindow,
    game_options: game_options::GameOptionsWindow,
    application_options: application_options::ApplicationOptionsWindow,
    core_bots: core_bots::CoreBotsWindow,
    hotkeys: hotkeys_window::HotKeysWindow,
    skills: skills::SkillsWindow,
    stats: stats::StatsWindow,
    runtime: runtime::RuntimeWindow,
    notify_drop: notify_drop::NotifyDropWindow,
    logs: logs::LogsWindow,
    console: console::ConsoleWindow,
    packet_logger: packet_logger::PacketLogger,
    spammer: spammer::SpammerWindow,
    interceptor: interceptor::InterceptorWindow,
    current_drops: current_drops::CurrentDrops,
    loader: loader::LoaderWindow,
    grabber: grabber::GrabberWindow,
    junk_items: junk_items::JunkItemsWindow,
    fast_travel: fast_travel::FastTravelWindow,
    loadouts: loadouts::LoadoutsWindow,
    butler: butler::ButlerWindow,
    cosmetics: cosmetics::CosmeticsWindow,
    daily_tracker: daily_tracker::DailyTrackerWindow,
    notifications: notifications::NotificationCenterWindow,
}

pub struct TuruUi {
    themed: bool,
    tabs: HashMap<TabId, TabUi>,
    tab_strip: tab_strip::TabStrip,
    // Shared by the tabs.
    accounts: accounts::AccountsWindow,
    accounts_open: bool,
    army: army::ArmyWindow,
    army_open: bool,
    army_queue: army_queue::ArmyQueueWindow,
    army_queue_open: bool,
}

impl TuruUi {
    #[allow(clippy::new_without_default)] // It starts the launch updates: not a default value.
    pub fn new() -> Self {
        // Scripts may now ask for the Script Options window (`bot.config.configure`) and show
        // message boxes (`bot.showMessageBox`). New tabs' bots are set up by `turu::add_tab`.
        crate::turu::bot().scripts.set_interactive(true);
        crate::turu::start_updates();
        Self {
            themed: false,
            tabs: HashMap::new(),
            tab_strip: Default::default(),
            accounts: Default::default(),
            accounts_open: false,
            army: Default::default(),
            army_open: false,
            army_queue: Default::default(),
            army_queue_open: false,
        }
    }

    fn ensure_theme(&mut self, ctx: &Context) {
        if !self.themed {
            theme::install(ctx);
            self.themed = true;
        }
    }

    /// The active tab's windows (made the first time), dropping those of closed tabs.
    fn active(&mut self) -> &mut TabUi {
        let tabs = crate::turu::tabs();
        self.tabs.retain(|id, _| tabs.iter().any(|(tab, _)| tab == id));
        self.tabs.entry(crate::turu::active_tab()).or_default()
    }

    /// The tab strip (with two tabs or more) and the nav bar (replaces Ruffle's menu bar): across
    /// the top, or a rail down the left on a touch screen.
    pub fn show_bar(&mut self, ui: &mut egui::Ui) {
        self.ensure_theme(ui.ctx());
        let suppress_shortcuts = {
            let tab = self.active();
            (tab.windows.hotkeys && tab.hotkeys.is_capturing())
                || (!crate::models::prompts::native_shown()
                    && crate::models::prompts::current(&crate::turu::bot()).is_some())
        };
        if !suppress_shortcuts {
            self.tab_strip.handle_shortcuts(ui.ctx());
        }
        if crate::turu::tab_strip_shown() {
            self.tab_strip.show(ui);
        } else {
            self.tab_strip.clear_pending_close();
        }
        self.tab_strip.show_modal(ui.ctx());
        let tab = self.active();
        tab.nav.show(ui, &mut tab.windows);
    }

    /// The tool windows that are open.
    pub fn show_windows(&mut self, ctx: &Context) {
        self.ensure_theme(ctx);
        grid_overlay::show(ctx);
        player_hud::show(ctx);
        target_auras::show(ctx);
        monster_hud::show(ctx);
        // Army Control is one per process, open while its egui window is (a Full window stays).
        let army_open = self.army_open;
        let tab = self.active();
        hotkeys::run_pressed(ctx, tab);
        let w = &mut tab.windows;
        if let Some((key, title)) = take_headless_window(ctx) {
            w.open(key);
            let id = egui::Id::new(("turu_window", title));
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            ctx.request_repaint();
        }
        // Android's shell has these natively (docs/UI.md, "Native shells"): however they were
        // opened here (a menu, the script chip, a hotkey, Search Scripts' Start), the shell shows
        // its own.
        use crate::shell::NativeScreen;
        // The egui windows the shell asked for (not native yet, or a native page's Full window):
        // they stay egui until closed.
        for window in crate::turu::take_window_requests() {
            match w.open(&window) {
                Some(key) => {
                    if !w.egui.contains(&key) {
                        w.egui.push(key);
                    }
                }
                None => tracing::warn!("The shell asked for a window I don't know: {window}"),
            }
        }
        let open_now = [
            ("script_loader", w.script_loader),
            ("accounts", w.accounts),
            ("script_repo", w.script_repo),
            ("game_options", w.game_options),
            ("application_options", w.application_options),
            ("core_bots", w.core_bots),
            ("scheduler", w.scheduler),
            ("army", w.army),
            ("notifications", w.notifications),
            ("stats", w.stats),
            ("current_drops", w.current_drops),
            ("skills", w.skills),
            ("loadouts", w.loadouts),
            ("fast_travel", w.fast_travel),
            ("butler", w.butler),
            ("cosmetics", w.cosmetics),
            ("daily_tracker", w.daily_tracker),
            ("runtime", w.runtime),
            ("notify_drop", w.notify_drop),
            ("loader", w.loader),
            ("grabber", w.grabber),
            ("junk_items", w.junk_items),
            ("console", w.console),
            ("packet_logger", w.packet_logger),
            ("spammer", w.spammer),
            ("interceptor", w.interceptor),
            ("script_options", w.script_options),
            ("client_update", w.client_update),
        ];
        w.egui.retain(|key| open_now.iter().any(|(k, open)| k == key && *open));
        let kept = |w: &Windows, key: &str| w.egui.contains(&key);
        if w.script_loader && !kept(w, "script_loader") && crate::turu::open_shell_screen(NativeScreen::Scripts) {
            w.script_loader = false;
        }
        if w.accounts && !kept(w, "accounts") && crate::turu::open_shell_screen(NativeScreen::Accounts) {
            w.accounts = false;
        }
        // Not while it picks a script for another window (Army Control's Search…): only the egui
        // window does that.
        if w.script_repo
            && !kept(w, "script_repo")
            && !tab.script_repo.picking()
            && crate::turu::open_shell_screen(NativeScreen::Search)
        {
            w.script_repo = false;
        }
        if w.game_options && !kept(w, "game_options") && crate::turu::open_shell_screen(NativeScreen::GameOptions) {
            w.game_options = false;
        }
        if w.application_options
            && !kept(w, "application_options")
            && crate::turu::open_shell_screen(NativeScreen::AppOptions)
        {
            w.application_options = false;
        }
        if w.core_bots && !kept(w, "core_bots") && crate::turu::open_shell_screen(NativeScreen::CoreBots) {
            w.core_bots = false;
        }
        if w.scheduler && !kept(w, "scheduler") && crate::turu::open_shell_screen(NativeScreen::Scheduler) {
            w.scheduler = false;
        }
        if w.army && !army_open && !kept(w, "army") && crate::turu::open_shell_screen(NativeScreen::Army) {
            w.army = false;
        }
        if w.notifications && !kept(w, "notifications") && crate::turu::open_shell_screen(NativeScreen::Notifications) {
            w.notifications = false;
        }
        if w.stats && !kept(w, "stats") && crate::turu::open_shell_screen(NativeScreen::Stats) {
            w.stats = false;
        }
        if w.current_drops && !kept(w, "current_drops") && crate::turu::open_shell_screen(NativeScreen::CurrentDrops) {
            w.current_drops = false;
        }
        if w.skills && !kept(w, "skills") && crate::turu::open_shell_screen(NativeScreen::Skills) {
            w.skills = false;
        }
        if w.loadouts && !kept(w, "loadouts") && crate::turu::open_shell_screen(NativeScreen::Loadouts) {
            w.loadouts = false;
        }
        if w.fast_travel && !kept(w, "fast_travel") && crate::turu::open_shell_screen(NativeScreen::FastTravel) {
            w.fast_travel = false;
        }
        if w.butler && !kept(w, "butler") && crate::turu::open_shell_screen(NativeScreen::Butler) {
            w.butler = false;
        }
        if w.cosmetics && !kept(w, "cosmetics") && crate::turu::open_shell_screen(NativeScreen::Cosmetics) {
            w.cosmetics = false;
        }
        if w.daily_tracker && !kept(w, "daily_tracker") && crate::turu::open_shell_screen(NativeScreen::DailyTracker) {
            w.daily_tracker = false;
        }
        if w.runtime && !kept(w, "runtime") && crate::turu::open_shell_screen(NativeScreen::Runtime) {
            w.runtime = false;
        }
        if w.client_update && !kept(w, "client_update") && crate::turu::open_shell_screen(NativeScreen::ClientUpdate) {
            w.client_update = false;
        }
        if w.notify_drop && !kept(w, "notify_drop") && crate::turu::open_shell_screen(NativeScreen::NotifyDrop) {
            w.notify_drop = false;
        }
        if w.loader && !kept(w, "loader") && crate::turu::open_shell_screen(NativeScreen::Loader) {
            w.loader = false;
        }
        if w.grabber && !kept(w, "grabber") && crate::turu::open_shell_screen(NativeScreen::Grabber) {
            w.grabber = false;
        }
        if w.junk_items && !kept(w, "junk_items") && crate::turu::open_shell_screen(NativeScreen::JunkItems) {
            w.junk_items = false;
        }
        if w.console && !kept(w, "console") && crate::turu::open_shell_screen(NativeScreen::Console) {
            w.console = false;
        }
        if w.packet_logger && !kept(w, "packet_logger") && crate::turu::open_shell_screen(NativeScreen::PacketLogger) {
            w.packet_logger = false;
        }
        if w.spammer && !kept(w, "spammer") && crate::turu::open_shell_screen(NativeScreen::Spammer) {
            w.spammer = false;
        }
        if w.interceptor && !kept(w, "interceptor") && crate::turu::open_shell_screen(NativeScreen::Interceptor) {
            w.interceptor = false;
        }
        // Only from the tab on screen: the native page shows that tab's, and a script waiting in
        // another tab waits in that tab's picture until it's shown.
        if w.script_options
            && !kept(w, "script_options")
            && crate::turu::tab_shown()
            && crate::turu::open_shell_screen(NativeScreen::ScriptOptions)
        {
            w.script_options = false;
            // The page shows the draft: the egui window hiding now isn't a Cancel.
            crate::models::script_options::hand_over(&crate::turu::bot());
        }
        tab.script_loader
            .show(ctx, &mut w.script_loader, &mut w.script_options, &mut w.script_repo);
        tab.scheduler.show(ctx, &mut w.scheduler);
        tab.scheduler.files(ctx);
        w.script_repo |= std::mem::take(&mut tab.scheduler.open_repo);
        if let Some(options) = tab.scheduler.edit_options.take() {
            let bot = crate::turu::bot();
            crate::models::tab_state::lock(&crate::models::script_options::STATE.of(&bot)).edit_queued(options);
            w.script_options = true;
        }
        tab.script_options.show(ctx, &mut w.script_options);
        tab.script_repo.show(ctx, &mut w.script_repo);
        // A Start from Search Scripts worked: the Script Loader shows the run, on top.
        if tab.script_repo.take_open_loader() {
            w.script_loader = true;
            let id = egui::Id::new(("turu_window", "Script Loader"));
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            ctx.request_repaint();
        }
        tab.game_options.show(ctx, &mut w.game_options);
        tab.application_options.show(ctx, &mut w.application_options);
        tab.core_bots.show(ctx, &mut w.core_bots);
        tab.hotkeys.show(ctx, &mut w.hotkeys);
        tab.current_drops.show(ctx, &mut w.current_drops);
        tab.loader.show(ctx, &mut w.loader);
        tab.grabber.show(ctx, &mut w.grabber);
        tab.grabber.save_export(ctx);
        tab.junk_items.show(ctx, &mut w.junk_items);
        tab.fast_travel.show(ctx, &mut w.fast_travel);
        tab.loadouts.show(ctx, &mut w.loadouts);
        tab.stats.show(ctx, &mut w.stats);
        tab.runtime.show(ctx, &mut w.runtime);
        w.notify_drop |= std::mem::take(&mut tab.runtime.open_notify_drop);
        tab.notify_drop.show(ctx, &mut w.notify_drop);
        tab.skills.show(ctx, &mut w.skills);
        tab.notifications.show(ctx, &mut w.notifications);
        tab.logs.show(ctx, &mut w.logs);
        tab.console.show(ctx, &mut w.console);
        tab.packet_logger.show(ctx, &mut w.packet_logger);
        tab.spammer.show(ctx, &mut w.spammer);
        tab.spammer.files(ctx);
        tab.interceptor.show(ctx, &mut w.interceptor);
        tab.interceptor.files(ctx);
        tab.butler.show(ctx, &mut w.butler);
        tab.cosmetics.show(ctx, &mut w.cosmetics);
        tab.daily_tracker.show(ctx, &mut w.daily_tracker);
        if let Some(answer) = tab.daily_tracker.take_script_search() {
            tab.script_repo.pick("Daily Tracker", answer);
            w.script_repo = true;
            let id = egui::Id::new(("turu_window", "Search Scripts"));
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            ctx.request_repaint();
        }
        client_update::show(ctx, &mut w.client_update);
        stop_auto_while_following();
        let (accounts, army) = (std::mem::take(&mut w.accounts), std::mem::take(&mut w.army));
        let army_queue = std::mem::take(&mut w.army_queue);
        self.accounts_open |= accounts;
        self.army_open |= army;
        self.army_queue_open |= army_queue;
        self.accounts.show(ctx, &mut self.accounts_open);
        // Accounts' Search… picks the launch script in the active tab's Search Scripts.
        if let Some(answer) = self.accounts.take_script_search() {
            let tab = self.active();
            tab.script_repo.pick("launched accounts", answer);
            tab.windows.script_repo = true;
            let id = egui::Id::new(("turu_window", "Search Scripts"));
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            ctx.request_repaint();
        }
        self.army.show(ctx, &mut self.army_open);
        // Army Control's Search… picks a script to load in its clients.
        if let Some(answer) = self.army.take_script_search() {
            let tab = self.active();
            tab.script_repo.pick("the Army clients", answer);
            tab.windows.script_repo = true;
            let id = egui::Id::new(("turu_window", "Search Scripts"));
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            ctx.request_repaint();
        }
        self.army_queue.show(ctx, &mut self.army_queue_open);
        // Army Queue's script and options buttons open the active tab's windows.
        let (open_repo, options) = (
            std::mem::take(&mut self.army_queue.open_repo),
            self.army_queue.edit_options.take(),
        );
        if open_repo || options.is_some() {
            let tab = self.active();
            tab.windows.script_repo |= open_repo;
            if let Some(options) = options {
                let bot = crate::turu::bot();
                crate::models::tab_state::lock(&crate::models::script_options::STATE.of(&bot)).edit_queued(options);
                tab.windows.script_options = true;
            }
            ctx.request_repaint();
        }
        // Last, so what the engine asks sits over the other windows (`models::prompts`).
        match prompt::show(ctx) {
            Some(prompt::Opens::TabLimit) => {
                let tab = self.active();
                tab.application_options.find("Tab Limit");
                tab.windows.application_options = true;
                let id = egui::Id::new(("turu_window", "Application Options"));
                ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
            }
            Some(prompt::Opens::CrashReport(name)) => {
                let tab = self.active();
                tab.logs.show_report(&name);
                tab.windows.logs = true;
            }
            None => {}
        }
    }

    /// Whether the bot is doing something the UI shows live (a script, a Console snippet, Auto
    /// Attack).
    pub fn is_busy(&self) -> bool {
        crate::turu::tabs().iter().any(|(_, bot)| busy(bot))
    }
}

/// Headless viewport cover shown over the game area (below the bar, `top` points down, and right
/// of the rail): a calm live status card with backend icon/pill, connection & script status, last
/// log/error line, and contextual quick actions ("Log in", "Scripts", "Logs", plus "Show game" on
/// Ruffle tabs). Absorbs clicks over the suspended stage while tool windows stay above it.
pub fn show_headless_screen(ctx: &Context, top: f32) {
    let screen = ctx.content_rect();
    let left = screen.left() + crate::gui::left_width() as f32;
    let rect = Rect::from_min_max(pos2(left, screen.top() + top), screen.max);
    paint_headless_cover(ctx, rect, true);
}

/// The headless cover drawn inside an explicit rect (the active tile in Grid View).
pub fn show_headless_rect(ctx: &Context, rect: Rect) {
    paint_headless_cover(ctx, rect, true);
}

/// The headless cover drawn on a non-active Grid View tile (no rail offset, no button).
pub fn show_headless_tile(ctx: &Context) {
    paint_headless_cover(ctx, ctx.content_rect(), false);
}

/// Window `(key, title)` queued by the headless cover's quick actions ("Scripts", "Logs") in
/// `ctx`'s temp data, opened and raised on the same frame by [`TuruUi::show_windows`].
const HEADLESS_WINDOW_KEY: &str = "turu_headless_open_window";

fn request_headless_window(ctx: &Context, key: &'static str, title: &'static str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(HEADLESS_WINDOW_KEY), (key, title)));
}

fn take_headless_window(ctx: &Context) -> Option<(&'static str, &'static str)> {
    ctx.data_mut(|d| {
        let id = egui::Id::new(HEADLESS_WINDOW_KEY);
        let pending = d.get_temp::<(&'static str, &'static str)>(id);
        if pending.is_some() {
            d.remove_temp::<(&'static str, &'static str)>(id);
        }
        pending
    })
}

/// Prevents double-clicking "Log in" on the headless cover from launching concurrent relogins.
static HEADLESS_LOGIN_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct HeadlessLoginGuard;
impl Drop for HeadlessLoginGuard {
    fn drop(&mut self) {
        HEADLESS_LOGIN_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Cached live state shown on the headless cover (zero Flash calls).
struct HeadlessStatus {
    protocol: bool,
    title: String,
    backend_pill: &'static str,
    backend_pill_compact: &'static str,
    status_text: String,
    status_color: egui::Color32,
    detail: Option<(String, bool)>,
    can_log_in: bool,
    can_show_game: bool,
}

fn headless_status() -> HeadlessStatus {
    use turu_bot::script::ScriptStatus;

    let bot = crate::turu::bot();
    let protocol = crate::turu::is_protocol_tab();
    let label = crate::turu::tab_label(&bot);
    let title = if label.is_empty() {
        if protocol {
            "Headless Lite".to_owned()
        } else {
            "Headless Mode".to_owned()
        }
    } else {
        label
    };
    let (game_loaded, in_game, ever_in_game, map) = {
        let s = bot.state.lock();
        (
            s.game_loaded,
            s.in_game,
            s.ever_in_game,
            s.map_name.clone().filter(|_| s.in_game),
        )
    };
    let relogging = bot.servers.is_relogging()
        || bot.servers.is_auto_relogging()
        || HEADLESS_LOGIN_IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire);
    let has_login = bot.servers.has_login_info();
    let waits = crate::turu::waits_for(&bot);
    let script_status = bot.scripts.status();
    let script_name = bot
        .scripts
        .loaded()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));
    let where_suffix = map.as_deref().map(|m| format!(" · {m}")).unwrap_or_default();

    let (status_text, status_color) = if let Some(why) = waits {
        (format!("Waiting for you: {why}"), theme::WARNING)
    } else if relogging {
        ("Logging in…".to_owned(), theme::WARNING)
    } else if !game_loaded {
        ("Starting…".to_owned(), theme::MUTED)
    } else if !in_game {
        if ever_in_game {
            ("Disconnected".to_owned(), theme::DANGER)
        } else {
            let text = if protocol {
                "Logged out"
            } else if has_login {
                "Not logged in"
            } else {
                "At the login screen"
            };
            (text.to_owned(), theme::MUTED)
        }
    } else {
        match script_status {
            ScriptStatus::Error => (
                script_name
                    .as_deref()
                    .map_or_else(|| "Script error".to_owned(), |s| format!("Script error · {s}")),
                theme::DANGER,
            ),
            ScriptStatus::Paused => (
                script_name
                    .as_deref()
                    .map_or_else(|| "Paused".to_owned(), |s| format!("Paused · {s}")),
                theme::WARNING,
            ),
            _ if crate::turu::busy(&bot) => {
                let run = script_name
                    .as_deref()
                    .map_or_else(|| "Auto running".to_owned(), |s| format!("Running {s}"));
                (format!("{run}{where_suffix}"), theme::SUCCESS)
            }
            _ => (
                map.as_deref()
                    .map_or_else(|| "Idle".to_owned(), |m| format!("Idle in {m}")),
                theme::MUTED,
            ),
        }
    };

    let format_detail = |raw: String, is_err: bool| -> Option<(String, bool)> {
        let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if single.is_empty() {
            return None;
        }
        let truncated = if single.chars().count() > 120 {
            let head: String = single.chars().take(119).collect();
            format!("{head}…")
        } else {
            single
        };
        Some((truncated, is_err))
    };

    let detail = if script_status == ScriptStatus::Error
        && let (_, Some(end)) = bot.scripts.last_end()
        && let Some(err) = end.error
    {
        format_detail(err, true)
    } else {
        bot.logs
            .script
            .last_text()
            .and_then(|raw| format_detail(raw, status_color == theme::DANGER))
    };

    HeadlessStatus {
        protocol,
        title,
        backend_pill: if protocol {
            "Headless · Lite"
        } else {
            "Headless · Standard"
        },
        backend_pill_compact: if protocol { "Lite" } else { "Headless" },
        status_text,
        status_color,
        detail,
        can_log_in: game_loaded && !in_game && !relogging && has_login,
        can_show_game: !protocol && game_loaded,
    }
}

fn draw_headless_icon(painter: &egui::Painter, center: egui::Pos2, protocol: bool) {
    let stroke = egui::Stroke::new(1.8, theme::MUTED);
    let screen = Rect::from_center_size(center - vec2(0.0, 2.0), vec2(28.0, 19.0));
    painter.rect_stroke(screen, 3.0, stroke, egui::StrokeKind::Middle);
    if protocol {
        // Terminal/wire prompt (`>_`): distinct from Ruffle's slashed monitor.
        let p0 = screen.center() + vec2(-7.0, -3.5);
        let p1 = screen.center() + vec2(-2.5, 0.0);
        let p2 = screen.center() + vec2(-7.0, 3.5);
        painter.line_segment([p0, p1], stroke);
        painter.line_segment([p1, p2], stroke);
        painter.line_segment(
            [screen.center() + vec2(0.5, 3.5), screen.center() + vec2(7.0, 3.5)],
            stroke,
        );
    } else {
        // Monitor with stand and diagonal slash (viewport suspended).
        let foot = screen.bottom() + 4.5;
        painter.line_segment([pos2(center.x, screen.bottom()), pos2(center.x, foot)], stroke);
        painter.line_segment([pos2(center.x - 6.5, foot), pos2(center.x + 6.5, foot)], stroke);
        painter.line_segment([center - vec2(15.5, 13.5), center + vec2(15.5, 13.5)], stroke);
    }
}

fn paint_headless_cover(ctx: &Context, rect: Rect, interactive: bool) {
    let status = headless_status();
    let compact = !interactive || rect.height() < 220.0 || rect.width() < 280.0;
    let height_id = egui::Id::new(("turu_headless_height", compact));
    // Keep live status fresh on Ruffle Headless tabs and non-active Grid View tiles without
    // spinning at 60 FPS.
    ctx.request_repaint_after(std::time::Duration::from_millis(if compact { 1000 } else { 500 }));

    egui::Area::new(egui::Id::new("turu_headless_screen"))
        .order(egui::Order::Background)
        .fixed_pos(rect.min)
        // Exactly where it's drawn: egui moves an area that overflows `content_rect` (here by
        // rounding, 0.2 points on Turu Mas) back in, which put its touch area over the tab strip.
        .constrain(false)
        .interactable(interactive)
        .show(ctx, |ui| {
            ui.allocate_rect(rect, egui::Sense::click_and_drag());
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(rect, 0.0, theme::INSET);

            let card_w = (rect.width() - 32.0)
                .clamp(0.0, 420.0)
                .max(rect.width().min(140.0))
                .min(rect.width());
            let max_h = (rect.height() - 16.0).max(40.0);
            let default_h = if compact { 84.0 } else { 184.0 };
            let prev_h = ctx
                .data(|d| d.get_temp::<f32>(height_id))
                .unwrap_or(default_h)
                .min(max_h);
            let top_y = (rect.center().y - prev_h * 0.5).max(rect.top() + 8.0);
            let inner_rect = Rect::from_min_max(
                pos2(rect.center().x - card_w * 0.5, top_y),
                pos2(rect.center().x + card_w * 0.5, (rect.bottom() - 8.0).max(top_y + 1.0)),
            );

            let inner = ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inner_rect)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
                |ui| {
                    ui.set_clip_rect(rect);
                    ui.spacing_mut().item_spacing = vec2(8.0, if compact { 4.0 } else { 6.0 });

                    // Distinct icon per backend.
                    let (icon_rect, _) = ui.allocate_exact_size(vec2(36.0, 26.0), egui::Sense::hover());
                    draw_headless_icon(ui.painter(), icon_rect.center(), status.protocol);

                    // Heading: character / account name (no eyebrow above heading).
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&status.title)
                                .size(if compact { 14.0 } else { 18.0 })
                                .strong()
                                .color(theme::TEXT),
                        )
                        .wrap(),
                    );

                    // Live status line with colored dot.
                    ui.horizontal_wrapped(|ui| {
                        let gap = ui.spacing().item_spacing.x;
                        let font_size = if compact { 11.5 } else { 13.0 };
                        let text_w = ui
                            .fonts_mut(|f| {
                                f.layout_no_wrap(
                                    status.status_text.clone(),
                                    egui::FontId::proportional(font_size),
                                    theme::TEXT,
                                )
                                .size()
                                .x
                            })
                            .min((card_w - 8.0 - gap).max(0.0));
                        let row_w = 8.0 + gap + text_w;
                        let pad = (ui.available_width() - row_w) * 0.5 - gap;
                        if pad > 0.0 {
                            ui.add_space(pad);
                        }
                        let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 14.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 3.5, status.status_color);
                        let text_color =
                            if status.status_color == theme::DANGER || status.status_color == theme::WARNING {
                                status.status_color
                            } else {
                                theme::MUTED
                            };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&status.status_text)
                                    .size(font_size)
                                    .color(text_color),
                            )
                            .wrap(),
                        );
                    });

                    // Quiet backend pill beneath the status.
                    let pill_text = if compact {
                        status.backend_pill_compact
                    } else {
                        status.backend_pill
                    };
                    egui::Frame::NONE
                        .fill(theme::CARD)
                        .stroke(egui::Stroke::new(1.0, theme::EDGE))
                        .corner_radius(999.0)
                        .inner_margin(egui::Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(pill_text).size(11.0).color(theme::MUTED));
                        });

                    if !compact {
                        if let Some((detail, is_err)) = &status.detail {
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(egui::RichText::new(detail).size(12.0).color(if *is_err {
                                    theme::DANGER
                                } else {
                                    theme::MUTED
                                }))
                                .wrap(),
                            );
                        }

                        if interactive {
                            ui.add_space(8.0);
                            let btn_h = widgets::target(28.0, 38.0);
                            let mut actions: Vec<(&'static str, widgets::Kind, bool, f32)> = Vec::new();
                            if status.can_log_in {
                                actions.push(("Log in", widgets::Kind::Primary, true, 78.0));
                            }
                            actions.push(("Scripts", widgets::Kind::Outline, true, 78.0));
                            actions.push(("Logs", widgets::Kind::Outline, true, 68.0));
                            if !status.protocol {
                                actions.push(("Show game", widgets::Kind::Outline, status.can_show_game, 96.0));
                            }
                            let gap = ui.spacing().item_spacing.x;
                            let total_w: f32 = actions.iter().map(|(_, _, _, w)| *w).sum::<f32>()
                                + (actions.len().saturating_sub(1) as f32) * gap;
                            ui.horizontal_wrapped(|ui| {
                                // `add_space(pad)` itself adds `gap`, so subtract `gap` to avoid
                                // shifting right or forcing a premature wrap when buttons fit.
                                let pad = (ui.available_width() - total_w) * 0.5 - gap;
                                if pad > 0.0 {
                                    ui.add_space(pad);
                                }
                                for (label, kind, enabled, w) in actions {
                                    let size = vec2(w, btn_h);
                                    let resp = ui
                                        .push_id(("turu_headless_action", label), |ui| {
                                            widgets::button(ui, label, kind, enabled, size, "")
                                        })
                                        .inner;
                                    #[cfg(test)]
                                    if label == "Show game" {
                                        ctx.data_mut(|d| {
                                            d.insert_temp(egui::Id::new("turu_headless_show_game_rect"), resp.rect)
                                        });
                                    }
                                    let resp = if label == "Show game" {
                                        resp.on_hover_text("Turn off Headless Mode and show the Flash viewport")
                                    } else {
                                        resp
                                    };
                                    if resp.clicked() {
                                        match label {
                                            "Log in" => {
                                                if HEADLESS_LOGIN_IN_FLIGHT
                                                    .compare_exchange(
                                                        false,
                                                        true,
                                                        std::sync::atomic::Ordering::AcqRel,
                                                        std::sync::atomic::Ordering::Acquire,
                                                    )
                                                    .is_ok()
                                                {
                                                    crate::turu::spawn_action("Login", |bot| {
                                                        let _guard = HeadlessLoginGuard;
                                                        if bot.servers.is_relogging() || bot.servers.is_auto_relogging()
                                                        {
                                                            return Ok(());
                                                        }
                                                        let ctx = turu_bot::api::servers::Ctx::new(bot);
                                                        turu_bot::api::servers::ensure_relogin(&ctx, None).map(|_| ())
                                                    });
                                                }
                                            }
                                            "Scripts" => request_headless_window(ctx, "script_loader", "Script Loader"),
                                            "Logs" => request_headless_window(ctx, "logs", "Logs"),
                                            "Show game" => {
                                                crate::turu::bot().options.write().headless_mode = false;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            });
                        }
                    }
                },
            );
            let measured = inner.response.rect.height().min(max_h);
            if (measured - prev_h).abs() > 1.0 {
                ctx.data_mut(|d| d.insert_temp(height_id, measured));
                ctx.request_repaint();
            }
        });
}

pub use crate::turu::{busy, tab_activity, waits_for};

/// Hides or shows the rail and keeps the choice (the shell's native rail asks, Android).
pub fn set_side_bar_hidden(hidden: bool) {
    nav_bar::set_rail_hidden(hidden);
}

/// Auto Attack/Hunt fights the butler's own movement and skills: a tab that follows stops it
/// (VibeSkua ButlerV5 `StopUserAuto`). Not while a script runs: the follow is suspended then,
/// and Stop would stop the script.
fn stop_auto_while_following() {
    for (_, bot) in crate::turu::tabs() {
        if auto::running(&bot) && !bot.scripts.is_running() && bot.butler.following().is_some() {
            bot.log("[Butler] Stopped Auto Attack/Hunt: it conflicts with following.");
            bot.control.request_stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// How much taller than its window each shown tool window's content is (it scrolls).
        static OVERFLOW: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
        /// How much wider than its window each shown tool window's content is (cut off).
        static WIDE: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(ui: &egui::Ui) {
        let room = ui.clip_rect().height() - ui.spacing().window_margin.sum().y;
        OVERFLOW.with(|o| o.borrow_mut().push(ui.min_rect().height() - room));
        let room = ui.clip_rect().width() - ui.spacing().window_margin.sum().x;
        WIDE.with(|w| w.borrow_mut().push(ui.min_rect().width() - room));
    }

    /// How much wider than its window the last shown tool window's content was.
    pub(super) fn last_wide() -> f32 {
        WIDE.with(|w| w.borrow().last().copied().unwrap_or_default())
    }

    pub(super) type Show = Box<dyn FnMut(&Context, &mut bool)>;

    /// The windows that open no file dialog (none opens in tests).
    fn windows() -> Vec<(&'static str, Show)> {
        fn boxed<W: 'static>(mut w: W, show: fn(&mut W, &Context, &mut bool)) -> Show {
            Box::new(move |ctx, open| show(&mut w, ctx, open))
        }
        vec![
            (
                "Script Options",
                boxed(script_options::ScriptOptionsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Search Scripts",
                boxed(script_repo::ScriptRepoWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Scheduler",
                boxed(scheduler::SchedulerWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Game Options",
                boxed(game_options::GameOptionsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "HotKeys",
                boxed(hotkeys_window::HotKeysWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Application Options",
                boxed(application_options::ApplicationOptionsWindow::default(), |w, c, o| {
                    w.show(c, o)
                }),
            ),
            (
                "CoreBots Options",
                boxed(core_bots::CoreBotsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Current Drops",
                boxed(current_drops::CurrentDrops::default(), |w, c, o| w.show(c, o)),
            ),
            ("Loader", boxed(loader::LoaderWindow::default(), |w, c, o| w.show(c, o))),
            (
                "Grabber",
                boxed(grabber::GrabberWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Junk Items",
                boxed(junk_items::JunkItemsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Fast Travel",
                boxed(fast_travel::FastTravelWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Army Queue",
                boxed(army_queue::ArmyQueueWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Loadouts Manager",
                boxed(loadouts::LoadoutsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            ("Stats", boxed(stats::StatsWindow::default(), |w, c, o| w.show(c, o))),
            (
                "Runtime",
                boxed(runtime::RuntimeWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                notify_drop::TITLE,
                boxed(notify_drop::NotifyDropWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Advanced Skills",
                boxed(skills::SkillsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Console",
                boxed(console::ConsoleWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Spammer",
                boxed(spammer::SpammerWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Interceptor",
                boxed(interceptor::InterceptorWindow::default(), |w, c, o| w.show(c, o)),
            ),
            ("Butler", boxed(butler::ButlerWindow::default(), |w, c, o| w.show(c, o))),
            (
                notifications::TITLE,
                boxed(notifications::NotificationCenterWindow::default(), |w, c, o| {
                    w.show(c, o)
                }),
            ),
            (
                "Cosmetics & Outfits",
                boxed(cosmetics::CosmeticsWindow::default(), |w, c, o| w.show(c, o)),
            ),
            (
                "Daily Tracker",
                boxed(daily_tracker::DailyTrackerWindow::default(), |w, c, o| w.show(c, o)),
            ),
        ]
    }

    /// Shows one window for a few frames on a `screen`-sized app window; returns its rect, the
    /// area it must stay in and how much its content overflows it.
    pub(super) fn run(screen: Vec2, title: &str, show: &mut Show) -> (Rect, Rect, f32) {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut area = Rect::NOTHING;
        for _ in 0..6 {
            OVERFLOW.with(|o| o.borrow_mut().clear());
            WIDE.with(|w| w.borrow_mut().clear());
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let ctx = &ctx;
                area = window_area(ctx);
                show(ctx, &mut true);
            });
            output.textures_delta.clear();
        }
        let rect = ctx
            .memory(|m| m.area_rect(egui::Id::new(("turu_window", title))))
            .expect("shown");
        let overflow = OVERFLOW.with(|o| *o.borrow().last().expect("recorded"));
        (rect, area, overflow)
    }

    /// The update window, in each install state, stays on screen and needs no scrolling.
    #[test]
    fn client_update_window_renders() {
        use turu_bot::updates::{Asset, Install, Release};
        let asset = |name: &str| Asset {
            name: name.into(),
            url: format!("https://example.invalid/{name}"),
            size: 1,
        };
        let release = Release {
            version: "0.2.0-alpha.10".into(),
            tag: "v0.2.0-alpha.10".into(),
            html_url: "https://example.invalid/notes".into(),
            prerelease: true,
            asset: Some(asset("turu-0.2.0-alpha.10-macos-universal.zip")),
            sums: Some(asset(turu_bot::updates::SUMS_NAME)),
        };
        let states = [
            Install::Idle,
            Install::Busy("Downloading Turu 0.2.0-alpha.10…".into()),
            Install::OnQuit("0.2.0-alpha.10".into()),
            Install::Failed(
                "https://example.invalid/turu.zip: error sending request for url: connection refused".into(),
            ),
        ];
        for install in states {
            turu_bot::updates::update_state(|s| {
                s.available = Some(release.clone());
                s.install = install.clone();
            });
            let mut show: Show = Box::new(client_update::show);
            for screen in [vec2(1400.0, 1000.0), vec2(640.0, 420.0)] {
                let (rect, area, overflow) = run(screen, client_update::title(), &mut show);
                assert!(
                    area.expand(1.0).contains_rect(rect),
                    "{install:?} {screen:?}: {rect:?} outside {area:?}"
                );
                if screen.y >= 1000.0 {
                    assert!(overflow <= 0.5, "{install:?}: scrolls by {overflow}");
                }
            }
        }
        turu_bot::updates::update_state(|s| *s = Default::default());
    }

    /// Butler with its settings and debug log open (it scrolls then) stays on screen.
    #[test]
    fn butler_settings_and_log_render() {
        crate::turu::bot()
            .butler
            .record("Follower", "AntiLag ON", turu_bot::butler::Level::Success);
        let mut window = butler::ButlerWindow::expanded();
        let mut show: Show = Box::new(move |ctx, open| window.show(ctx, open));
        for screen in [vec2(1400.0, 1000.0), vec2(640.0, 420.0)] {
            let (rect, area, _) = run(screen, "Butler", &mut show);
            assert!(
                area.expand(1.0).contains_rect(rect),
                "{screen:?}: {rect:?} outside {area:?}"
            );
        }
    }

    /// Every symbol the windows draw is in egui's own fonts or Turu's symbol font, whatever fonts
    /// the system has; a missing one draws egui's ◻ box. (`Fonts::has_glyph` can't tell: it says
    /// no for every symbol of the font ◻ comes from, NotoEmoji's ▶ and ♥ among them.) Add new
    /// symbols here, and to `egui_ui/assets/DejaVuSans-Symbols.ttf` when this fails.
    #[test]
    fn symbols_render() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        theme::add_symbol_font(&mut fonts);
        ctx.set_fonts(fonts);
        theme::install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        let font = egui::FontId::proportional(13.0);
        let uv = |c: char| {
            let galley = ctx.fonts_mut(|f| f.layout_no_wrap(c.to_string(), font.clone(), egui::Color32::WHITE));
            galley.rows[0].glyphs[0].uv_rect
        };
        let replacement = uv('\u{FFFF}');
        assert_eq!(replacement, uv('◻'), "an unknown character draws ◻");
        let missing: Vec<char> = "«·»×–—…‹›←↑→↓≤≥⋮⋯■▶▾★♡♥⚙✕⟳"
            .chars()
            .filter(|&c| uv(c) == replacement)
            .collect();
        assert!(missing.is_empty(), "missing glyphs: {missing:?}");
    }

    /// Every window stays below the nav bar and on screen, however small the app window is
    /// (what doesn't fit scrolls), and needs no scrolling at its default size.
    #[test]
    fn windows_fit_small_screens() {
        let mut failures = Vec::new();
        for screen in [vec2(1400.0, 1000.0), vec2(900.0, 600.0), vec2(640.0, 420.0)] {
            for (title, mut show) in windows() {
                let (rect, area, overflow) = run(screen, title, &mut show);
                println!("{screen:?} {title}: {rect:?} overflows by {overflow:.0}");
                if !area.expand(1.0).contains_rect(rect) {
                    failures.push(format!("{screen:?} {title}: {rect:?} outside {area:?}"));
                }
                if screen.y >= 1000.0 && overflow > 0.5 {
                    failures.push(format!("{title} scrolls at its default size: {overflow} too tall"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Clicking "Show game" on the Ruffle headless cover clears Headless Mode.
    #[test]
    fn show_game_button_on_headless_screen_turns_headless_mode_off() {
        let bot = crate::turu::bot();
        bot.state.lock().game_loaded = true;
        bot.options.write().headless_mode = true;
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 600.0));
        let top = 30.0;
        let step = |events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| show_headless_screen(ui.ctx(), top),
            );
            out.textures_delta.clear();
        };
        // Settle vertical centering across two frames before reading the button rect.
        step(Vec::new());
        step(Vec::new());
        let button_center = ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new("turu_headless_show_game_rect")))
            .expect("Show game button rect should be recorded")
            .center();
        step(vec![egui::Event::PointerMoved(button_center)]);
        step(vec![egui::Event::PointerButton {
            pos: button_center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        step(vec![egui::Event::PointerButton {
            pos: button_center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            !bot.opts().headless_mode,
            "Show game button should turn Headless Mode off"
        );
    }

    /// Active Grid View headless tile draws only inside its tile rect and its Show game button works.
    #[test]
    fn show_headless_rect_stays_in_tile_and_clears_headless_mode() {
        let bot = crate::turu::bot();
        bot.state.lock().game_loaded = true;
        bot.options.write().headless_mode = true;
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 600.0));
        let tile = Rect::from_min_size(pos2(480.0, 30.0), vec2(480.0, 570.0));
        let step = |events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| show_headless_rect(ui.ctx(), tile),
            );
            out.textures_delta.clear();
        };
        step(Vec::new());
        step(Vec::new());
        let button_rect = ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new("turu_headless_show_game_rect")))
            .expect("Show game button rect should be recorded");
        assert!(
            tile.contains_rect(button_rect),
            "Show game button must stay inside the Grid View tile rect"
        );
        let button_center = button_rect.center();
        step(vec![egui::Event::PointerMoved(button_center)]);
        step(vec![egui::Event::PointerButton {
            pos: button_center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        step(vec![egui::Event::PointerButton {
            pos: button_center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            !bot.opts().headless_mode,
            "Show game button inside a Grid View tile should turn Headless Mode off"
        );
    }
}
