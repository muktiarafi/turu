//! The tab strip above the nav bar (VibeSkua's `TabbedHostWindow`), once there are two tabs (on
//! macOS from the first: it is the window's title bar, beside the close, minimize and zoom buttons):
//! one tab per game client, named after its character, with a status dot (green while its script
//! or Auto runs, amber while paused, red on script error, an amber "!" badge while its script or
//! Butler waits for you, red "!" when its process closed), "×" to close it (shown on hover for
//! inactive desktop tabs, active tab only on touch), and a pinned "+" for a new tab at the login
//! screen. In a client process (`--client`) the tabs are the shell's, each another process
//! (docs/TAB_PROCESSES_PROPOSAL.md, M5): the strip shows the shell's list and asks the shell to
//! switch or close.

use super::theme::{ACCENT, DANGER, EDGE, HOVER, MUTED, PANEL, SUCCESS, TEXT, TRACK, WARNING};
use super::widgets::{self, Kind};
use crate::gui::tab_strip_height;
use crate::shell::TabActivity;
use crate::turu::{self, ShellTabAction, TabRequest};
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Align2, Color32, Context, CornerRadius, Event, FontId, Frame, Key, Layout, Margin, Modal, Modifiers, Panel,
    Rect, ScrollArea, Sense, Ui, pos2, vec2,
};

/// The widest a tab gets; longer names truncate with "…".
const TAB_WIDTH: f32 = 168.0;
/// Width of the desktop overflow chevron buttons ("‹" and "›").
const SCROLL_BTN_WIDTH: f32 = 20.0;
/// Gap between the tab scroll area and the trailing controls ("‹", "›", "+").
const CONTROLS_GAP: f32 = 4.0;
/// Room left at the strip's end while it is the window's title bar, however many tabs there are: the
/// window is dragged by it.
const DRAG_ROOM: f32 = 48.0;

#[derive(Default)]
pub struct TabStrip {
    scroll_x: f32,
    max_scroll: f32,
    overflowing: bool,
    /// Active tab last ensured visible in the scroll viewport (`None` on first render or after
    /// returning to a previously hidden client process).
    last_active: Option<Target>,
    /// The tabs' scroll viewport's width, for noticing that the window was resized.
    viewport_w: f32,
    /// Last observed `turu::tab_shown_generation()`, used to detect returning to this process.
    last_shown_gen: u64,
    confirm_close: Option<CloseAsk>,
    /// The part of the strip that takes clicks, as last told to the shell, while the strip is the
    /// window's title bar.
    title_bar: Option<(f32, f32)>,
}

/// A tab (or all tabs other than `keep`) waiting for confirmation before closing because
/// automation is running or waiting for user input.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CloseAsk {
    One {
        target: Target,
        label: String,
        reason: String,
    },
    Others {
        keep: Target,
    },
}

/// Visual status of a tab in the strip, in display priority order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TabVisualState {
    /// Process gave up restarting (`down == "closed"`): clicking restarts it.
    Closed,
    /// Process is starting or restarting (`down == "starting" | "restarting"`): in progress.
    Starting(String),
    Waiting(String),
    Error,
    Paused,
    Running,
    Idle,
}

impl TabVisualState {
    fn from_shell(tab: &turu::ShellTab) -> Self {
        if let Some(why) = &tab.down {
            return if why == "closed" {
                Self::Closed
            } else {
                Self::Starting(why.clone())
            };
        }
        if let Some(what) = &tab.waits {
            return Self::Waiting(what.clone());
        }
        match tab.activity {
            TabActivity::Error => Self::Error,
            TabActivity::Paused => Self::Paused,
            TabActivity::Running => Self::Running,
            TabActivity::Idle | TabActivity::Unknown => {
                if tab.busy {
                    Self::Running
                } else {
                    Self::Idle
                }
            }
        }
    }

    fn from_local(bot: &turu_bot::Bot) -> Self {
        if let Some(what) = super::waits_for(bot) {
            return Self::Waiting(what.to_owned());
        }
        match super::tab_activity(bot) {
            TabActivity::Error => Self::Error,
            TabActivity::Paused => Self::Paused,
            TabActivity::Running => Self::Running,
            TabActivity::Idle | TabActivity::Unknown => {
                if super::busy(bot) {
                    Self::Running
                } else {
                    Self::Idle
                }
            }
        }
    }

    fn is_down(&self) -> bool {
        matches!(self, Self::Closed | Self::Starting(_))
    }

    fn is_restartable(&self) -> bool {
        matches!(self, Self::Closed)
    }

    fn is_waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }

    fn tooltip(&self, base_label: &str) -> String {
        match self {
            Self::Closed => format!("{base_label} — closed (click to restart)"),
            Self::Starting(why) => format!("{base_label} — {why}…"),
            Self::Waiting(what) => format!("{base_label} — Needs attention: {what}"),
            Self::Error => format!("{base_label} — Script error"),
            Self::Paused => format!("{base_label} — Paused"),
            Self::Running => format!("{base_label} — Running"),
            Self::Idle => format!("{base_label} — Idle"),
        }
    }

    fn close_warning(&self) -> Option<String> {
        match self {
            Self::Waiting(what) => Some(format!("It is waiting for you ({what}).")),
            Self::Running => Some("Its script or Auto Attack is still running.".into()),
            Self::Paused => Some("Its script is paused and will be stopped.".into()),
            Self::Closed | Self::Starting(_) | Self::Error | Self::Idle => None,
        }
    }
}

#[derive(Debug, Clone)]
struct TabEntry {
    target: Target,
    /// Display text inside the tab (appends `({why})` when down).
    display_label: String,
    /// Base character/tab name without the `({why})` suffix, for tooltips and modals.
    base_label: String,
    active: bool,
    state: TabVisualState,
    confirm_close: bool,
}

impl TabEntry {
    fn from_shell(tab: &turu::ShellTab, shown: u32) -> Self {
        let state = TabVisualState::from_shell(tab);
        let display_label = match &tab.down {
            Some(why) => format!("{} ({why})", tab.label),
            None => tab.label.clone(),
        };
        let confirm_close = state.close_warning().is_some();
        Self {
            target: Target::Shell(tab.id),
            display_label,
            base_label: tab.label.clone(),
            active: tab.id == shown,
            state,
            confirm_close,
        }
    }

    fn from_local(tab: turu::TabId, bot: &turu_bot::Bot, active: turu::TabId) -> Self {
        let state = TabVisualState::from_local(bot);
        let label = turu::tab_label(bot);
        let confirm_close = state.close_warning().is_some();
        Self {
            target: Target::Local(tab),
            display_label: label.clone(),
            base_label: label,
            active: tab == active,
            state,
            confirm_close,
        }
    }
}

/// Actions collected while painting the tab strip, executed after the layout pass.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StripEvent {
    Select(Target),
    CloseOne { target: Target },
    CloseOthers { keep: Target },
    NewTab,
}

impl TabStrip {
    /// Clears any pending close confirmation (called when the strip hides with a single tab).
    pub fn clear_pending_close(&mut self) {
        self.confirm_close = None;
    }

    /// Handles desktop keyboard shortcuts for tabs (`Ctrl/Cmd+T`, `Ctrl/Cmd+W`, `Ctrl+Tab`,
    /// `Ctrl+Shift+Tab`, `Ctrl/Cmd+1..9`). Called from `TuruUi::show_bar` even with a single tab
    /// so `Ctrl/Cmd+T` can open a second tab.
    pub fn handle_shortcuts(&mut self, ctx: &Context) {
        if widgets::touch() || self.confirm_close.is_some() {
            return;
        }
        // Fast path: inspect key-press events (not just `i.modifiers`, which can already be false
        // if a fast shortcut was pressed and released within one 33 ms frame).
        let has_mod_key = ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command || modifiers.ctrl
                )
            })
        });
        if !has_mod_key {
            return;
        }
        let entries = collect_entries();
        if let Some(event) = self.shortcut_event(ctx, &entries) {
            self.dispatch_event(event, &entries);
        }
    }

    fn shortcut_event(&self, ctx: &Context, entries: &[TabEntry]) -> Option<StripEvent> {
        let wants_kb = ctx.egui_wants_keyboard_input();

        if !wants_kb && consume_key_no_repeat(ctx, Modifiers::COMMAND, Key::T) {
            return Some(StripEvent::NewTab);
        }
        if entries.len() < 2 {
            return None;
        }

        // Ctrl+Tab / Ctrl+Shift+Tab cycles live tabs even while a tool window has focus.
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)) {
            return adjacent_tab(entries, -1).map(StripEvent::Select);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Tab)) {
            return adjacent_tab(entries, 1).map(StripEvent::Select);
        }

        if wants_kb {
            return None;
        }

        if consume_key_no_repeat(ctx, Modifiers::COMMAND, Key::W) {
            return entries
                .iter()
                .find(|e| e.active)
                .map(|active| StripEvent::CloseOne { target: active.target });
        }

        const NUM_KEYS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        for (idx, key) in NUM_KEYS.iter().enumerate() {
            if consume_key_no_repeat(ctx, Modifiers::COMMAND, *key) {
                let target_idx = if idx == 8 { entries.len() - 1 } else { idx };
                if let Some(entry) = entries.get(target_idx)
                    && !entry.active
                    && !entry.state.is_down()
                {
                    return Some(StripEvent::Select(entry.target));
                }
                return None;
            }
        }
        None
    }

    fn dispatch_event(&mut self, event: StripEvent, entries: &[TabEntry]) {
        match event {
            StripEvent::Select(target) => select_target(target),
            StripEvent::CloseOne { target } => {
                if let Some(entry) = entries.iter().find(|e| e.target == target) {
                    self.request_close_one(entry);
                }
            }
            StripEvent::CloseOthers { keep } => {
                self.request_close_others(entries, keep);
            }
            StripEvent::NewTab => {
                super::tab_limit::open_tab(Default::default());
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let entries = collect_entries();
        let controls = crate::gui::window_controls();
        let taken = self.show_entries(ui, &entries, controls);
        // The shell drags the window by the rest. An open menu may reach over the strip: all of it
        // takes clicks then.
        let taken = controls.map(|_| {
            if ui.ctx().any_popup_open() {
                (0.0, ui.ctx().content_rect().right())
            } else {
                taken
            }
        });
        if self.title_bar != taken {
            self.title_bar = taken;
            if let Some((left, right)) = taken {
                turu::shell_tab_action(ShellTabAction::TitleBar { left, right });
            }
        }
    }

    /// Draws the strip, right of the window's `controls` where they are over it, and returns where
    /// its tabs and buttons start and end.
    fn show_entries(&mut self, ui: &mut Ui, entries: &[TabEntry], controls: Option<f32>) -> (f32, f32) {
        let height = tab_strip_height() as f32 - 3.0;
        let plus_size = widgets::target(24.0, height);
        let touch = widgets::touch();

        // The track runs under a display cutout, edge to edge; the tabs stay clear of it, 8 points
        // in from where it ends (matching NavBar's 8-point horizontal margin).
        let (cutout_left, cutout_right) = crate::gui::cutout();
        let side = |cutout: f32| (8.0 + cutout.ceil()).min(i8::MAX as f32) as i8;
        let frame = Frame::new().fill(TRACK).inner_margin(Margin {
            left: side(controls.unwrap_or(cutout_left)),
            right: side(controls.map_or(cutout_right, |_| DRAG_ROOM - 8.0)),
            top: 3,
            bottom: 0,
        });

        // The only tab isn't closed (the window is), so it has no "×".
        let closable = entries.len() > 1;
        let mut events = Vec::new();
        let taken = Panel::top("turu_tabs")
            .exact_size(tab_strip_height() as f32)
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                let strip = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Measure overflow against the width available *without* scroll chevrons so
                    // closing a tab or widening the window cleanly exits overflow mode.
                    let unpinned_tabs_w = (ui.available_width() - CONTROLS_GAP - plus_size).max(0.0);
                    let show_scroll_btns = self.overflowing && !touch;
                    let scroll_btns_w = if show_scroll_btns {
                        SCROLL_BTN_WIDTH * 2.0 + 4.0
                    } else {
                        0.0
                    };
                    let tabs_max_w = (unpinned_tabs_w - scroll_btns_w).max(0.0);

                    let mut active_range: Option<(f32, f32)> = None;
                    let output = ScrollArea::horizontal()
                        .id_salt("turu_tabs_scroll")
                        .max_width(tabs_max_w)
                        .auto_shrink([true, false])
                        .horizontal_scroll_offset(self.scroll_x)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let origin_x = ui.min_rect().left();
                                for (i, entry) in entries.iter().enumerate() {
                                    let is_last = i + 1 == entries.len();
                                    let next_active = entries.get(i + 1).is_some_and(|next| next.active);
                                    let rect =
                                        tab_button(ui, entry, closable, is_last, next_active, height, &mut events);
                                    if entry.active {
                                        active_range = Some((rect.left() - origin_x, rect.right() - origin_x));
                                    }
                                }
                            });
                        });

                    let was_overflowing = self.overflowing;
                    self.overflowing = output.content_size.x > unpinned_tabs_w + 1.0;
                    self.max_scroll = (output.content_size.x - output.inner_rect.width()).max(0.0);
                    self.scroll_x = if self.overflowing {
                        output.state.offset.x.clamp(0.0, self.max_scroll)
                    } else {
                        0.0
                    };
                    if self.overflowing != was_overflowing {
                        ui.ctx().request_repaint();
                    }

                    // If this client process was hidden and re-shown, force auto-scroll to re-check
                    // that the active tab is visible even if `last_active` still names this tab.
                    let shown_gen = turu::tab_shown_generation();
                    if shown_gen != self.last_shown_gen {
                        self.last_shown_gen = shown_gen;
                        self.last_active = None;
                    }

                    // A narrower window (or the chevrons coming in) may leave the active tab outside.
                    let viewport_w = output.inner_rect.width();
                    if (viewport_w - self.viewport_w).abs() > 0.5 {
                        self.viewport_w = viewport_w;
                        self.last_active = None;
                    }

                    // Ensure the active tab is scrolled into view on first render and whenever the
                    // active tab changes. Wait until `overflowing` has settled so `viewport_w`
                    // reflects the final chevron state instead of clipping by 44 px on Frame 2.
                    let active_target = entries.iter().find(|e| e.active).map(|e| e.target);
                    if self.overflowing == was_overflowing && active_target != self.last_active {
                        self.last_active = active_target;
                        if let Some((start, end)) = active_range {
                            let desired = if start < self.scroll_x {
                                start
                            } else if end > self.scroll_x + viewport_w {
                                end - viewport_w
                            } else {
                                self.scroll_x
                            }
                            .clamp(0.0, self.max_scroll);
                            if (desired - self.scroll_x).abs() > 0.5 {
                                self.scroll_x = desired;
                                ui.ctx().request_repaint();
                            }
                        }
                    }

                    // Convert vertical wheel over an overflowing tab strip into horizontal scroll.
                    if self.overflowing && !touch && ui.rect_contains_pointer(output.inner_rect) {
                        let delta = ui.input(|i| i.smooth_scroll_delta);
                        if delta.x == 0.0 && delta.y != 0.0 {
                            self.scroll_x = (self.scroll_x - delta.y).clamp(0.0, self.max_scroll);
                            ui.ctx().request_repaint();
                        }
                    }

                    ui.add_space(CONTROLS_GAP);

                    if show_scroll_btns {
                        let can_left = self.scroll_x > 0.5;
                        let can_right = self.scroll_x + 0.5 < self.max_scroll;
                        if strip_icon_button(
                            ui,
                            "‹",
                            vec2(SCROLL_BTN_WIDTH, height),
                            24.0,
                            can_left,
                            "Scroll tabs left",
                        )
                        .clicked()
                        {
                            self.scroll_x = (self.scroll_x - TAB_WIDTH).max(0.0);
                            ui.ctx().request_repaint();
                        }
                        ui.add_space(2.0);
                        if strip_icon_button(
                            ui,
                            "›",
                            vec2(SCROLL_BTN_WIDTH, height),
                            24.0,
                            can_right,
                            "Scroll tabs right",
                        )
                        .clicked()
                        {
                            self.scroll_x = (self.scroll_x + TAB_WIDTH).min(self.max_scroll);
                            ui.ctx().request_repaint();
                        }
                        ui.add_space(2.0);
                    }

                    if strip_icon_button(
                        ui,
                        "+",
                        vec2(plus_size, height),
                        plus_size,
                        true,
                        "New tab (Ctrl/Cmd+T — log in there, or start an account from Army > Accounts)",
                    )
                    .clicked()
                    {
                        events.push(StripEvent::NewTab);
                    }
                });
                (strip.response.rect.left(), strip.response.rect.right())
            })
            .inner;

        for event in events {
            self.dispatch_event(event, entries);
        }
        taken
    }

    /// Shows the confirmation modal when closing a tab (or other tabs) with running/waiting work.
    pub fn show_modal(&mut self, ctx: &Context) {
        if self.confirm_close.is_none() {
            return;
        }
        let entries = collect_entries();
        self.show_modal_with_entries(ctx, &entries);
    }

    fn show_modal_with_entries(&mut self, ctx: &Context, entries: &[TabEntry]) {
        let Some(ask) = self.confirm_close.clone() else {
            return;
        };

        let (title, body, confirm_label, targets): (String, String, String, Vec<Target>) = match &ask {
            CloseAsk::One { target, label, reason } => {
                let Some(live) = entries.iter().find(|e| e.target == *target) else {
                    self.confirm_close = None;
                    return;
                };
                let live_reason = live.state.close_warning().unwrap_or_else(|| reason.clone());
                (
                    format!("Close {label}?"),
                    format!("{live_reason} Closing this tab stops it immediately."),
                    "Close tab".to_owned(),
                    vec![*target],
                )
            }
            CloseAsk::Others { keep } => {
                if !entries.iter().any(|e| e.target == *keep) {
                    self.confirm_close = None;
                    return;
                }
                let others: Vec<&TabEntry> = entries.iter().filter(|e| e.target != *keep).collect();
                if others.is_empty() {
                    self.confirm_close = None;
                    return;
                }
                let targets: Vec<Target> = others.iter().map(|e| e.target).collect();
                if others.len() == 1 {
                    let only = others[0];
                    let body = match only.state.close_warning() {
                        Some(reason) => format!("{reason} Closing this tab stops it immediately."),
                        None => "This tab will be closed.".into(),
                    };
                    (
                        format!("Close {}?", only.base_label),
                        body,
                        "Close tab".to_owned(),
                        targets,
                    )
                } else {
                    let total = others.len();
                    let busy_count = others.iter().filter(|e| e.confirm_close).count();
                    let body = match busy_count {
                        0 => format!("Close all {total} other tabs?"),
                        1 => format!(
                            "1 of the {total} other tabs has an active script or pending prompt that will be stopped."
                        ),
                        n => format!(
                            "{n} of the {total} other tabs have active scripts or pending prompts that will be stopped."
                        ),
                    };
                    (
                        format!("Close {total} other tabs?"),
                        body,
                        format!("Close {total} tabs"),
                        targets,
                    )
                }
            }
        };

        let mut close_modal = false;
        let mut confirmed = false;
        let response = Modal::new(egui::Id::new("turu_close_tab_confirm")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.heading(title);
            ui.add_space(4.0);
            ui.label(body);
            ui.add_space(8.0);
            let btn_h = widgets::target(28.0, 48.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, &confirm_label, Kind::Danger, true, vec2(96.0, btn_h), "").clicked() {
                    confirmed = true;
                    close_modal = true;
                }
                if widgets::button(ui, "Cancel", Kind::Normal, true, vec2(76.0, btn_h), "").clicked() {
                    close_modal = true;
                }
            });
        });

        if confirmed {
            for target in targets {
                close_target(target);
            }
        }
        if close_modal || response.should_close() {
            self.confirm_close = None;
        }
    }

    fn request_close_one(&mut self, entry: &TabEntry) {
        if let Some(reason) = entry.state.close_warning() {
            self.confirm_close = Some(CloseAsk::One {
                target: entry.target,
                label: entry.base_label.clone(),
                reason,
            });
        } else {
            close_target(entry.target);
        }
    }

    fn request_close_others(&mut self, entries: &[TabEntry], keep: Target) {
        let others: Vec<&TabEntry> = entries.iter().filter(|e| e.target != keep).collect();
        if others.is_empty() {
            return;
        }
        if others.len() == 1 {
            self.request_close_one(others[0]);
            return;
        }
        if others.iter().any(|e| e.confirm_close) {
            self.confirm_close = Some(CloseAsk::Others { keep });
        } else {
            for entry in others {
                close_target(entry.target);
            }
        }
    }
}

/// A tab: this window's, or the shell's (in a client).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Target {
    Local(turu::TabId),
    Shell(u32),
}

fn collect_entries() -> Vec<TabEntry> {
    if let Some((tabs, shown)) = turu::shell_tabs() {
        tabs.iter().map(|tab| TabEntry::from_shell(tab, shown)).collect()
    } else {
        let active = turu::active_tab();
        turu::tabs()
            .into_iter()
            .map(|(tab, bot)| TabEntry::from_local(tab, &bot, active))
            .collect()
    }
}

/// Consumes a matching key press only when `repeat == false`, preventing held `Cmd/Ctrl+T` or
/// `Cmd/Ctrl+W` from spawning multiple processes or closing multiple tabs.
fn consume_key_no_repeat(ctx: &Context, modifiers: Modifiers, key: Key) -> bool {
    ctx.input_mut(|i| {
        let mut found = false;
        i.events.retain(|event| {
            if !found
                && let Event::Key {
                    key: k,
                    pressed: true,
                    repeat: false,
                    modifiers: m,
                    ..
                } = event
                && *k == key
                && m.matches_logically(modifiers)
            {
                found = true;
                return false;
            }
            true
        });
        found
    })
}

/// Returns the next or previous live (non-down) tab wrapping around, or `None` if no other live
/// tab exists.
fn adjacent_tab(entries: &[TabEntry], delta: isize) -> Option<Target> {
    if entries.len() < 2 {
        return None;
    }
    let current = entries.iter().position(|e| e.active).unwrap_or(0) as isize;
    let len = entries.len() as isize;
    for step in 1..entries.len() as isize {
        let idx = (current + delta * step).rem_euclid(len) as usize;
        let entry = &entries[idx];
        if !entry.state.is_down() {
            return Some(entry.target);
        }
    }
    None
}

fn select_target(target: Target) {
    match target {
        Target::Local(tab) => {
            turu::request_tab(TabRequest::Select(tab));
        }
        Target::Shell(id) => turu::shell_tab_action(ShellTabAction::Select(id)),
    }
}

fn close_target(target: Target) {
    match target {
        Target::Local(tab) => {
            turu::request_tab(TabRequest::Close(tab));
        }
        Target::Shell(id) => turu::shell_tab_action(ShellTabAction::Close(id)),
    }
}

/// Compact icon button ("+", "‹", "›") vertically centered inside the tab strip.
fn strip_icon_button(
    ui: &mut Ui,
    symbol: &str,
    alloc_size: egui::Vec2,
    box_height: f32,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(alloc_size, sense);
    let box_rect = Rect::from_center_size(
        rect.center(),
        vec2(alloc_size.x.min(box_height), box_height.min(alloc_size.y)),
    );
    if enabled && response.hovered() {
        ui.painter().rect_filled(box_rect, CornerRadius::same(6), HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if !enabled {
        MUTED.gamma_multiply(0.45)
    } else if response.hovered() {
        TEXT
    } else {
        MUTED
    };
    let font_size = if symbol == "+" { 16.0 } else { 15.0 };
    ui.painter().text(
        box_rect.center(),
        Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(font_size),
        color,
    );
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

fn tab_button(
    ui: &mut Ui,
    entry: &TabEntry,
    closable: bool,
    is_last: bool,
    next_active: bool,
    height: f32,
    events: &mut Vec<StripEvent>,
) -> Rect {
    let touch = widgets::touch();
    let font = FontId::proportional(12.0);
    let measured = ui
        .painter()
        .layout_no_wrap(entry.display_label.clone(), font.clone(), TEXT);
    // Reserve close-button room on desktop tabs (and the active touch tab) so hovering an
    // inactive tab to reveal "×" never shifts tab widths. Add 1 px slack so float rounding on
    // touch active tabs does not spuriously ellipsize short labels.
    let reserve_close = closable && (entry.active || !touch);
    let close_size = widgets::target(16.0, 28.0);
    let trailing = match (closable, reserve_close) {
        (true, true) => (close_size + 9.0).max(30.0),
        (true, false) => 30.0,
        // Never an "×": as much room as left of the dot.
        (false, _) => 12.0,
    };
    let width = (measured.size().x + 22.0 + trailing + 1.0).min(TAB_WIDTH);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());

    let tab_hovered = !touch && ui.rect_contains_pointer(rect);
    let show_close = closable && (entry.active || tab_hovered);
    let close_rect = Rect::from_center_size(
        pos2(rect.right() - 5.0 - close_size / 2.0, rect.center().y),
        vec2(close_size, close_size),
    );
    let close = show_close.then(|| {
        ui.interact(
            close_rect,
            ui.id().with(("turu_tab_close", entry.target)),
            Sense::click(),
        )
    });

    let fill = if entry.active {
        PANEL
    } else if tab_hovered {
        HOVER
    } else if entry.state.is_waiting() {
        Color32::from_rgba_unmultiplied(WARNING.r(), WARNING.g(), WARNING.b(), 24)
    } else {
        Color32::TRANSPARENT
    };
    let radius = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    ui.painter().rect_filled(rect, radius, fill);
    if entry.active {
        let inset = 6.0_f32.min(rect.width() * 0.25);
        let top = Rect::from_min_max(
            pos2(rect.left() + inset, rect.top()),
            pos2(rect.right() - inset, rect.top() + 2.0),
        );
        ui.painter().rect_filled(top, CornerRadius::same(1), ACCENT);
    } else if !is_last && !next_active && !tab_hovered {
        let edge = Rect::from_min_size(pos2(rect.right() - 1.0, rect.top() + 6.0), vec2(1.0, height - 12.0));
        ui.painter().rect_filled(edge, 0.0, EDGE);
    }

    let dot = pos2(rect.left() + 12.0, rect.center().y);
    match &entry.state {
        TabVisualState::Waiting(_) => {
            ui.painter().circle_filled(dot, 6.0, WARNING);
            ui.painter().text(
                dot,
                Align2::CENTER_CENTER,
                "!",
                FontId::proportional(10.0),
                Color32::BLACK,
            );
        }
        TabVisualState::Closed => {
            ui.painter().circle_filled(dot, 6.0, DANGER);
            ui.painter().text(
                dot,
                Align2::CENTER_CENTER,
                "!",
                FontId::proportional(10.0),
                Color32::WHITE,
            );
        }
        TabVisualState::Starting(_) => {
            ui.painter().circle_filled(dot, 3.5, WARNING.gamma_multiply(0.75));
        }
        TabVisualState::Error => {
            ui.painter().circle_filled(dot, 4.0, DANGER);
        }
        TabVisualState::Paused => {
            ui.painter().circle_filled(dot, 3.5, WARNING);
        }
        TabVisualState::Running => {
            ui.painter().circle_filled(dot, 3.5, SUCCESS);
        }
        TabVisualState::Idle => {
            ui.painter().circle_filled(dot, 3.5, MUTED);
        }
    }

    let text_right = if reserve_close {
        close_rect.left() - 4.0
    } else {
        rect.right() - 8.0
    };
    let text_rect = Rect::from_min_max(pos2(rect.left() + 22.0, rect.top()), pos2(text_right, rect.bottom()));
    let text_color = if entry.active || entry.state.is_waiting() {
        TEXT
    } else {
        MUTED
    };
    let mut job = LayoutJob::simple_singleline(entry.display_label.clone(), font, text_color);
    job.wrap = TextWrapping::truncate_at_width(text_rect.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let text_pos = pos2(text_rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(text_pos, galley, text_color);

    let close_hovered = close.as_ref().is_some_and(|c| c.hovered());
    if close.is_some() {
        if close_hovered {
            // Use PANEL on inactive hovered tabs so the pill contrasts against the tab's HOVER fill.
            let pill = if entry.active { HOVER } else { PANEL };
            ui.painter().rect_filled(close_rect, CornerRadius::same(4), pill);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.painter().text(
            close_rect.center(),
            Align2::CENTER_CENTER,
            "×",
            FontId::proportional(13.0),
            if close_hovered { TEXT } else { MUTED },
        );
    }

    let can_select = (!entry.active && !entry.state.is_down())
        || (matches!(entry.target, Target::Shell(_)) && entry.state.is_restartable());
    if tab_hovered && !close_hovered && can_select {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let close_middle = close.as_ref().is_some_and(|c| c.middle_clicked());
    let close_clicked = close.is_some_and(|c| c.on_hover_text("Close this tab").clicked());
    if closable && (close_clicked || response.middle_clicked() || close_middle) {
        events.push(StripEvent::CloseOne { target: entry.target });
    } else {
        let tooltip = entry.state.tooltip(&entry.base_label);
        let resp = response.on_hover_text(tooltip);
        // A shell's closed tab starts again when clicked, even if it is the tab on screen.
        if resp.clicked() && can_select {
            events.push(StripEvent::Select(entry.target));
        }
        resp.context_menu(|ui| {
            if entry.state.is_restartable() && ui.button("Restart tab").clicked() {
                events.push(StripEvent::Select(entry.target));
                ui.close();
            }
            if ui.button("New tab").clicked() {
                events.push(StripEvent::NewTab);
                ui.close();
            }
            if !closable {
                return;
            }
            ui.separator();
            if ui.button("Close tab").clicked() {
                events.push(StripEvent::CloseOne { target: entry.target });
                ui.close();
            }
            if ui.button("Close other tabs").clicked() {
                events.push(StripEvent::CloseOthers { keep: entry.target });
                ui.close();
            }
        });
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_tab(id: u32, label: &str) -> turu::ShellTab {
        turu::ShellTab {
            id,
            label: label.into(),
            busy: false,
            waits: None,
            activity: TabActivity::Idle,
            down: None,
            api: None,
            token: String::new(),
            me: id == 1,
            user: None,
            protocol: false,
        }
    }

    #[test]
    fn visual_state_prioritizes_down_then_waiting_then_activity() {
        let mut tab = shell_tab(1, "Questwalker");
        assert_eq!(TabVisualState::from_shell(&tab), TabVisualState::Idle);
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — Idle"
        );

        // Backwards compatibility: busy=true with default Idle activity reads as Running.
        tab.busy = true;
        assert_eq!(TabVisualState::from_shell(&tab), TabVisualState::Running);
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — Running"
        );

        tab.activity = TabActivity::Paused;
        assert_eq!(TabVisualState::from_shell(&tab), TabVisualState::Paused);
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — Paused"
        );

        tab.activity = TabActivity::Error;
        assert_eq!(TabVisualState::from_shell(&tab), TabVisualState::Error);
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — Script error"
        );

        tab.waits = Some("Script Options".into());
        assert_eq!(
            TabVisualState::from_shell(&tab),
            TabVisualState::Waiting("Script Options".into())
        );
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — Needs attention: Script Options"
        );

        tab.down = Some("starting".into());
        assert_eq!(
            TabVisualState::from_shell(&tab),
            TabVisualState::Starting("starting".into())
        );
        assert!(!TabVisualState::from_shell(&tab).is_restartable());
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — starting…"
        );

        tab.down = Some("closed".into());
        assert_eq!(TabVisualState::from_shell(&tab), TabVisualState::Closed);
        assert!(TabVisualState::from_shell(&tab).is_restartable());
        assert_eq!(
            TabVisualState::from_shell(&tab).tooltip("Questwalker"),
            "Questwalker — closed (click to restart)"
        );
    }

    #[test]
    fn close_guard_prompts_for_busy_or_waiting_but_not_idle_or_down() {
        let mut strip = TabStrip::default();

        let idle = TabEntry::from_shell(&shell_tab(2, "Questwalker"), 1);
        assert!(!idle.confirm_close);

        let mut waiting_tab = shell_tab(3, "Questwalker");
        waiting_tab.waits = Some("Script Options".into());
        let waiting = TabEntry::from_shell(&waiting_tab, 1);
        assert!(waiting.confirm_close);
        strip.request_close_one(&waiting);
        assert_eq!(
            strip.confirm_close,
            Some(CloseAsk::One {
                target: Target::Shell(3),
                label: "Questwalker".into(),
                reason: "It is waiting for you (Script Options).".into(),
            })
        );

        let mut down_tab = shell_tab(4, "Questwalker");
        down_tab.busy = true;
        down_tab.down = Some("closed".into());
        let down = TabEntry::from_shell(&down_tab, 1);
        assert!(!down.confirm_close);
    }

    #[test]
    fn close_others_delegates_singular_and_tracks_keep_for_multiple() {
        let mut strip = TabStrip::default();
        let tab1 = TabEntry::from_shell(&shell_tab(1, "Questwalker"), 1);
        let mut t2 = shell_tab(2, "AltOne");
        t2.busy = true;
        let tab2 = TabEntry::from_shell(&t2, 1);
        let tab3 = TabEntry::from_shell(&shell_tab(3, "AltTwo"), 1);

        // With 2 tabs total, "Close other tabs" delegates to CloseAsk::One for clean singular copy.
        strip.request_close_others(&[tab1.clone(), tab2.clone()], Target::Shell(1));
        assert_eq!(
            strip.confirm_close,
            Some(CloseAsk::One {
                target: Target::Shell(2),
                label: "AltOne".into(),
                reason: "Its script or Auto Attack is still running.".into(),
            })
        );

        // With 3 tabs total, "Close other tabs" stores keep so counts stay live.
        strip.request_close_others(&[tab1, tab2, tab3], Target::Shell(1));
        assert_eq!(strip.confirm_close, Some(CloseAsk::Others { keep: Target::Shell(1) }));
    }

    #[test]
    fn adjacent_tab_wraps_and_skips_down_tabs() {
        let mut down = shell_tab(2, "Starting");
        down.down = Some("starting".into());
        let entries = vec![
            TabEntry::from_shell(&shell_tab(1, "One"), 1),
            TabEntry::from_shell(&down, 1),
            TabEntry::from_shell(&shell_tab(3, "Three"), 1),
        ];
        assert_eq!(adjacent_tab(&entries, 1), Some(Target::Shell(3)));
        assert_eq!(adjacent_tab(&entries, -1), Some(Target::Shell(3)));

        // If every other tab is down, returns None instead of trapping on a down tab.
        let mut closed = shell_tab(3, "Closed");
        closed.down = Some("closed".into());
        let all_others_down = vec![
            TabEntry::from_shell(&shell_tab(1, "One"), 1),
            TabEntry::from_shell(&down, 1),
            TabEntry::from_shell(&closed, 1),
        ];
        assert_eq!(adjacent_tab(&all_others_down, 1), None);
    }

    #[test]
    fn overflow_recovers_when_tabs_shrink_and_active_tab_scrolls_into_view() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        let mut strip = TabStrip::default();

        let make_entries = |count: u32, shown: u32| -> Vec<TabEntry> {
            (1..=count)
                .map(|id| {
                    let mut tab = shell_tab(id, &format!("QuestwalkerLongName{id}"));
                    match id {
                        2 => {
                            tab.busy = true;
                            tab.activity = TabActivity::Running;
                        }
                        3 => {
                            tab.busy = true;
                            tab.waits = Some("Script Options".into());
                        }
                        4 => {
                            tab.activity = TabActivity::Error;
                        }
                        5 => {
                            tab.down = Some("restarting".into());
                        }
                        _ => {}
                    }
                    TabEntry::from_shell(&tab, shown)
                })
                .collect()
        };

        // 560 px screen -> 544 px inside 8 px margins -> unpinned_tabs_w = 516 px,
        // chevron-shrunk tabs_max_w = 472 px. Three 168 px tabs = 508 px sits strictly inside the
        // hysteresis zone (472, 516], so a regression to `overflowing = max_scroll > 1.0` fails.
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(560.0, 420.0))),
            ..Default::default()
        };

        // 10 tabs (~1698 px) with tab 10 active: Frame 1 flips `overflowing` on; Frame 2 runs with
        // the chevron-shrunk 472 px viewport and auto-scrolls tab 10 fully into view (no 44 px clip).
        let ten_tabs = make_entries(10, 10);
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            strip.show_entries(ui, &ten_tabs, None);
        });
        out.textures_delta.clear();
        assert!(strip.overflowing, "10 tabs at 560px wide should overflow");
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            strip.show_entries(ui, &ten_tabs, None);
        });
        out.textures_delta.clear();
        assert!(
            strip.scroll_x + 472.0 >= 1697.0,
            "tab 10 right edge (~1698) must fit inside [scroll_x={}, scroll_x+472]",
            strip.scroll_x
        );

        // A narrower window keeps the active tab in view (400 px -> 312 px beside the chevrons).
        let narrow = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 420.0))),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut out = ctx.run_ui(narrow.clone(), |ui| {
                strip.show_entries(ui, &ten_tabs, None);
            });
            out.textures_delta.clear();
        }
        assert!(
            strip.scroll_x + 312.0 >= 1697.0,
            "tab 10 stays in view, at {}",
            strip.scroll_x
        );

        // Shrink back to 3 tabs (508 px, inside (472, 516]): must cleanly exit overflow.
        let three_tabs = make_entries(3, 1);
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            strip.show_entries(ui, &three_tabs, None);
        });
        out.textures_delta.clear();
        assert!(
            !strip.overflowing,
            "3 tabs (508px) must exit overflow inside 516px unpinned width"
        );
        assert_eq!(strip.scroll_x, 0.0);

        // CloseOthers modal auto-dismisses when `keep` disappears.
        strip.confirm_close = Some(CloseAsk::Others {
            keep: Target::Shell(99),
        });
        let mut out = ctx.run_ui(raw, |ui| strip.show_modal_with_entries(ui.ctx(), &three_tabs));
        out.textures_delta.clear();
        assert_eq!(strip.confirm_close, None);
    }

    #[test]
    fn title_bar_strip_keeps_clear_of_the_controls_and_leaves_room_to_drag() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(560.0, 420.0))),
            ..Default::default()
        };
        let show = |count: u32, controls: Option<f32>| {
            let entries: Vec<_> = (1..=count)
                .map(|id| TabEntry::from_shell(&shell_tab(id, &format!("QuestwalkerLongName{id}")), 1))
                .collect();
            let mut strip = TabStrip::default();
            let mut taken = (0.0, 0.0);
            // Two frames: overflowing settles in the first.
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| taken = strip.show_entries(ui, &entries, controls));
                out.textures_delta.clear();
            }
            taken
        };

        // Beside macOS's controls: 8 points right of them, and one tab leaves the rest empty.
        let (left, right) = show(1, Some(70.0));
        assert_eq!(left, 78.0);
        assert!(right < 300.0, "one tab ends at {right}");
        // Tabs that don't fit scroll before the room the window is dragged by.
        let (left, right) = show(10, Some(70.0));
        assert_eq!(left, 78.0);
        assert!(right <= 560.0 - DRAG_ROOM + 0.5, "ten tabs end at {right}");
        // Without them, the strip starts at the nav bar's margin.
        assert_eq!(show(2, None).0, 8.0);
    }

    #[test]
    fn shortcuts_ignore_key_repeat_and_skip_down_tabs() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        let strip = TabStrip::default();

        let mut down = shell_tab(2, "Starting");
        down.down = Some("starting".into());
        let entries = vec![
            TabEntry::from_shell(&shell_tab(1, "One"), 1),
            TabEntry::from_shell(&down, 1),
            TabEntry::from_shell(&shell_tab(3, "Three"), 1),
        ];

        // Fresh Cmd+T produces NewTab.
        let key_t = egui::RawInput {
            events: vec![Event::Key {
                key: Key::T,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut got = None;
        let mut out = ctx.run_ui(key_t.clone(), |ui| {
            got = strip.shortcut_event(ui.ctx(), &entries);
        });
        out.textures_delta.clear();
        assert_eq!(got, Some(StripEvent::NewTab));

        // A second Cmd+T while T is still held (OS key repeat) must be ignored.
        let mut out = ctx.run_ui(key_t, |ui| {
            got = strip.shortcut_event(ui.ctx(), &entries);
        });
        out.textures_delta.clear();
        assert_eq!(got, None);

        // Cmd+2 targeting a down tab does not select it.
        let num2_raw = egui::RawInput {
            events: vec![Event::Key {
                key: Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(num2_raw, |ui| {
            got = strip.shortcut_event(ui.ctx(), &entries);
        });
        out.textures_delta.clear();
        assert_eq!(got, None);
    }
}
