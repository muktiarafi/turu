//! Headless Live Cockpit & Grid View cover (`docs/HEADLESS_COCKPIT_PROPOSAL.md`, M1).
//!
//! Renders over the suspended viewport whenever a tab runs in **Headless Ruffle**
//! (`Headless · Standard`) or **Headless Lite** (`Headless · Lite`, Flashless `turu_protocol`).
//! All state comes from [`crate::models::headless_cockpit`] (never calling Flash on the UI thread)
//! and all mutations flow through [`headless_cockpit::act`].
//!
//! Four layout modes adapt to the available rect and interactivity:
//! * **Compact / Grid View tile** (`!interactive` or `< 280 × 220`): lightweight status card using
//!   [`headless_cockpit::view_passive`] with zero extra polling.
//! * **Recovery card** (`Starting`, `LoggingIn`, `LoggedOut`, `Disconnected`): calm centered card
//!   with login/script/log actions (and `Show game` on Ruffle).
//! * **Wide desktop cockpit** (`>= 860 × 420`, in game / `Loading` / `Dead`): pinned vitals &
//!   action header over a two-column split (Session/Move + Combat/Skills left, switched `Log` /
//!   `Chat` / `Drops & Quests` / `Options` pane right).
//! * **Narrow desktop cockpit** (`< 860` wide or `< 420` tall, `>= 280 × 220`, in game): compact
//!   pinned vitals strip over a 5-segment switcher (`Overview`, `Combat`, `Log`, `Chat`,
//!   `Vault & Opts`).

use super::theme::{
    ACCENT, ACCENT_HOVER, CARD, DANGER, EDGE, HOVER, INSET, MANA, MUTED, PANEL, RADIUS, SMALL_RADIUS, SUCCESS, TEXT,
    TRACK, WARNING,
};
use super::widgets::{self, Kind};
use crate::models::headless_cockpit::{
    self as model, CockpitBackend, CockpitChatLine, CockpitChatReq, CockpitEquipReq, CockpitEquippedSlot,
    CockpitJoinReq, CockpitJumpReq, CockpitLayout, CockpitLoadoutScope, CockpitMonster, CockpitOption,
    CockpitOptionReq, CockpitOutcome, CockpitOutcomeArea, CockpitPane, CockpitPaneReq, CockpitQuest,
    CockpitQuestCompleteReq, CockpitSaveLoadoutReq, CockpitSkill, CockpitStage, CockpitTone, CockpitVaultContainer,
    CockpitVaultItem, CockpitVaultItemReq, CockpitVaultSearchReq, CockpitVaultTab, CockpitVitals, HeadlessCockpitAct,
    HeadlessCockpitView,
};
use egui::{
    Align, Color32, Context, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Order, Painter, Pos2, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextWrapMode, Ui, pos2, vec2,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::Bot;

/// Breakpoints from `docs/HEADLESS_COCKPIT_PROPOSAL.md`.
const WIDE_MIN_W: f32 = 860.0;
const WIDE_MIN_H: f32 = 420.0;
const COMPACT_MIN_W: f32 = 280.0;
const COMPACT_MIN_H: f32 = 220.0;

/// Guard against accidental double-clicks immediately confirming an inline destructive prompt.
const CONFIRM_GUARD: Duration = Duration::from_millis(350);

/// Window `(key, title)` queued by the headless cockpit's quick links, drained on the same frame
/// by `TuruUi::show_windows`.
const HEADLESS_WINDOW_KEY: &str = "turu_headless_open_window";

/// Test-only key storing the rendered `"Show game"` button rect for click tests.
#[cfg(test)]
pub(super) const SHOW_GAME_RECT_KEY: &str = "turu_headless_show_game_rect";

fn request_window(ctx: &Context, key: &'static str, title: &'static str) {
    ctx.data_mut(|d| d.insert_temp(Id::new(HEADLESS_WINDOW_KEY), (key, title)));
}

pub(super) fn take_window_request(ctx: &Context) -> Option<(&'static str, &'static str)> {
    ctx.data_mut(|d| {
        let id = Id::new(HEADLESS_WINDOW_KEY);
        let pending = d.get_temp::<(&'static str, &'static str)>(id);
        if pending.is_some() {
            d.remove_temp::<(&'static str, &'static str)>(id);
        }
        pending
    })
}

/// Headless viewport cover shown over the game area (below the bar, `top` points down, and right
/// of the rail). Absorbs clicks over the suspended stage while tool windows stay above it.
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

/// The headless cover drawn on a non-active Grid View tile (no rail offset, non-interactive, zero
/// extra polling).
pub fn show_headless_tile(ctx: &Context) {
    paint_headless_cover(ctx, ctx.content_rect(), false);
}

/// Pending inline confirmation (never a blocking modal).
#[derive(Clone, PartialEq, Eq)]
enum InlineConfirm {
    StopScript {
        asked: Instant,
    },
    LogOut {
        asked: Instant,
    },
    PublicRoomsOff {
        asked: Instant,
    },
    EquipLoadout {
        id: String,
        name: String,
        asked: Instant,
    },
    EquipItem {
        container: CockpitVaultContainer,
        id: i64,
        name: String,
        asked: Instant,
    },
    MoveItem {
        to_bank: bool,
        id: i64,
        name: String,
        asked: Instant,
    },
    LoadBank {
        asked: Instant,
    },
    DepositAcMisc {
        asked: Instant,
    },
    OverwriteLoadout {
        name: String,
        scope: CockpitLoadoutScope,
        asked: Instant,
    },
}

impl InlineConfirm {
    fn asked(&self) -> Instant {
        match self {
            Self::StopScript { asked }
            | Self::LogOut { asked }
            | Self::PublicRoomsOff { asked }
            | Self::EquipLoadout { asked, .. }
            | Self::EquipItem { asked, .. }
            | Self::MoveItem { asked, .. }
            | Self::LoadBank { asked }
            | Self::DepositAcMisc { asked }
            | Self::OverwriteLoadout { asked, .. } => *asked,
        }
    }

    fn remaining(&self) -> Duration {
        CONFIRM_GUARD.saturating_sub(self.asked().elapsed())
    }

    fn ready(&self) -> bool {
        self.remaining().is_zero()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum VaultCategory {
    #[default]
    All,
    Wearable,
    Class,
    Weapon,
    Gear,
    Ac,
    Equipped,
}

impl VaultCategory {
    const BAG_ALL: [Self; 7] = [
        Self::All,
        Self::Wearable,
        Self::Class,
        Self::Weapon,
        Self::Gear,
        Self::Ac,
        Self::Equipped,
    ];
    const BANK_ALL: [Self; 6] = [
        Self::All,
        Self::Wearable,
        Self::Class,
        Self::Weapon,
        Self::Gear,
        Self::Ac,
    ];
    /// Unloaded bank preview (`GearItem`) does not persist AC status, so omit the AC chip until
    /// live bank data is loaded.
    const BANK_PREVIEW: [Self; 5] = [Self::All, Self::Wearable, Self::Class, Self::Weapon, Self::Gear];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Wearable => "Wearable",
            Self::Class => "Class",
            Self::Weapon => "Weapon",
            Self::Gear => "Gear",
            Self::Ac => "AC",
            Self::Equipped => "Equipped",
        }
    }

    fn matches(self, item: &CockpitVaultItem) -> bool {
        match self {
            Self::All => true,
            Self::Wearable => !item.slot.is_empty(),
            Self::Class => item.slot == "Class",
            Self::Weapon => item.slot == "Weapon",
            Self::Gear => matches!(
                item.slot.as_str(),
                "Armor" | "Helm" | "Cape" | "Pet" | "Necklace" | "Ground"
            ),
            Self::Ac => item.ac,
            Self::Equipped => item.equipped,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnActOk {
    None,
    ClearChatText,
    ClearMoveMap,
}

struct QueuedAction {
    act: HeadlessCockpitAct,
    on_ok: OnActOk,
}

impl QueuedAction {
    fn plain(act: HeadlessCockpitAct) -> Self {
        Self {
            act,
            on_ok: OnActOk::None,
        }
    }
}

/// Per-tab UI draft state stored in `egui::Context` temp data keyed by the tab's `Bot` pointer.
#[derive(Clone)]
struct CockpitDraft {
    /// Active switched pane in Wide mode (`Log`, `Chat`, `Vault`, or `Options`).
    wide_pane: CockpitPane,
    /// Active segment in Narrow mode (`Overview`, `Combat`, `Log`, `Chat`, or `Vault`).
    narrow_pane: CockpitPane,
    /// Active sub-view inside `Vault` (Wide: 3-way) or `Vault & Opts` (Narrow: 4-way).
    vault_tab: CockpitVaultTab,
    /// Vault Bag search input and category filter.
    bag_search: String,
    bag_category: VaultCategory,
    /// Vault Bank search input and category filter.
    bank_search: String,
    bank_category: VaultCategory,
    /// Inline Save Loadout form state.
    save_loadout_open: bool,
    save_loadout_name: String,
    save_loadout_scope: CockpitLoadoutScope,
    /// `view.vault.loadout_save_seq` observed when the form was opened, so reopening the form
    /// within `OUTCOME_TTL` (6 s) does not auto-close on the previous save's banner.
    seen_loadout_save_seq: u64,
    /// When the current server `pending_loadout_overwrite` was first shown, for the 350 ms guard.
    pending_overwrite_seen: Option<(String, CockpitLoadoutScope, Instant)>,
    /// Quick-move map draft (`map` or `map-room`).
    move_map: String,
    /// Quick-move cell selection (empty means follow current cell).
    move_cell: String,
    /// Quick-move pad selection (empty means follow current pad).
    move_pad: String,
    /// Last map observed so cell/pad drafts reset when the character travels to a new map.
    last_map: String,
    /// Chat composer channel (`"zone"`, `"party"`, `"guild"`, `"whisper"`).
    chat_channel: String,
    /// Chat composer whisper target.
    chat_to: String,
    /// Chat composer draft text.
    chat_text: String,
    /// Selected single-choice reward id per active quest id.
    quest_rewards: HashMap<i64, i64>,
    /// Active inline confirmation, if any.
    confirm: Option<InlineConfirm>,
    /// Whether the previous rendered frame had in-game vitals (`view.vitals.is_some()`).
    was_in_game: bool,
    /// Last observed Streamer Mode state so enabling it mid-session scrubs drafts.
    last_streamer: bool,
}

impl Default for CockpitDraft {
    fn default() -> Self {
        Self {
            wide_pane: CockpitPane::Log,
            narrow_pane: CockpitPane::Overview,
            vault_tab: CockpitVaultTab::DropsQuests,
            bag_search: String::new(),
            bag_category: VaultCategory::All,
            bank_search: String::new(),
            bank_category: VaultCategory::All,
            save_loadout_open: false,
            save_loadout_name: String::new(),
            save_loadout_scope: CockpitLoadoutScope::Account,
            seen_loadout_save_seq: 0,
            pending_overwrite_seen: None,
            move_map: String::new(),
            move_cell: String::new(),
            move_pad: String::new(),
            last_map: String::new(),
            chat_channel: "zone".to_owned(),
            chat_to: String::new(),
            chat_text: String::new(),
            quest_rewards: HashMap::new(),
            confirm: None,
            was_in_game: false,
            last_streamer: false,
        }
    }
}

impl CockpitDraft {
    fn active_pane(&self, wide: bool) -> CockpitPane {
        if wide {
            match self.wide_pane {
                CockpitPane::Log | CockpitPane::Chat | CockpitPane::Vault | CockpitPane::Options => self.wide_pane,
                _ => CockpitPane::Log,
            }
        } else {
            match self.narrow_pane {
                CockpitPane::Overview
                | CockpitPane::Combat
                | CockpitPane::Log
                | CockpitPane::Chat
                | CockpitPane::Vault => self.narrow_pane,
                CockpitPane::Options => CockpitPane::Vault,
            }
        }
    }

    fn active_vault_tab(&self, wide: bool) -> CockpitVaultTab {
        if wide && self.vault_tab == CockpitVaultTab::Options {
            CockpitVaultTab::DropsQuests
        } else {
            self.vault_tab
        }
    }

    fn sync_with_view(&mut self, view: &HeadlessCockpitView, wide: bool) {
        let in_game = view.vitals.is_some();
        if !in_game && self.was_in_game {
            self.confirm = None;
            self.vault_tab = CockpitVaultTab::DropsQuests;
            self.bag_search.clear();
            self.bag_category = VaultCategory::All;
            self.bank_search.clear();
            self.bank_category = VaultCategory::All;
            self.save_loadout_open = false;
            self.save_loadout_name.clear();
            self.save_loadout_scope = CockpitLoadoutScope::Account;
            self.pending_overwrite_seen = None;
            self.move_map.clear();
            self.move_cell.clear();
            self.move_pad.clear();
            self.last_map.clear();
            self.chat_channel = "zone".to_owned();
            self.chat_to.clear();
            self.chat_text.clear();
            self.quest_rewards.clear();
        }
        self.was_in_game = in_game;

        if view.streamer && !self.last_streamer {
            // Scrub any room number, whisper target, or unsaved loadout draft before Streamer Mode.
            self.move_map.clear();
            self.chat_to.clear();
            self.chat_text.clear();
            self.save_loadout_open = false;
            self.save_loadout_name.clear();
            self.pending_overwrite_seen = None;
            self.bag_search.clear();
            self.bank_search.clear();
        }
        self.last_streamer = view.streamer;

        if self.save_loadout_open && view.vault.loadout_save_seq > self.seen_loadout_save_seq {
            self.save_loadout_open = false;
            self.save_loadout_name.clear();
            self.seen_loadout_save_seq = view.vault.loadout_save_seq;
        }
        match &view.vault.pending_loadout_overwrite {
            Some(ow) => {
                let same = self
                    .pending_overwrite_seen
                    .as_ref()
                    .is_some_and(|(n, s, _)| n == &ow.name && *s == ow.scope);
                if !same {
                    self.pending_overwrite_seen = Some((ow.name.clone(), ow.scope, Instant::now()));
                }
            }
            None => self.pending_overwrite_seen = None,
        }
        if !view.vault.bank_loaded && self.bank_category == VaultCategory::Ac {
            self.bank_category = VaultCategory::All;
        }

        if let Some(vitals) = &view.vitals {
            if !vitals.map.is_empty() && vitals.map != self.last_map {
                self.last_map = vitals.map.clone();
                self.move_cell.clear();
                self.move_pad.clear();
            }
            if !self.move_cell.is_empty()
                && !view.combat.cells.is_empty()
                && !view.combat.cells.iter().any(|c| c == &self.move_cell)
            {
                self.move_cell.clear();
            }
        }

        let active_vault = self.active_vault_tab(wide);
        let vault_open = self.active_pane(wide) == CockpitPane::Vault;
        let options_visible = if wide {
            self.active_pane(true) == CockpitPane::Options
        } else {
            vault_open && active_vault == CockpitVaultTab::Options
        };
        let bag_visible = vault_open && active_vault == CockpitVaultTab::Bag;
        let bank_visible = vault_open && active_vault == CockpitVaultTab::Bank;

        // Drop stale confirmations once the underlying state already resolved or left the pane.
        match &self.confirm {
            Some(InlineConfirm::StopScript { .. }) if view.script.stop.as_ref().is_none_or(|c| !c.enabled) => {
                self.confirm = None;
            }
            Some(InlineConfirm::LogOut { .. }) if !view.can_log_out => self.confirm = None,
            Some(InlineConfirm::PublicRoomsOff { .. })
                if !options_visible
                    || view
                        .options
                        .toggles
                        .iter()
                        .find(|t| t.key == "private_rooms")
                        .is_some_and(|t| !t.on) =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::EquipLoadout { id, .. })
                if !options_visible
                    || view.options.equipping
                    || view.vault.busy
                    || view.options.script_running_name.is_none()
                    || !view.options.loadouts.iter().any(|l| l.id == *id) =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::EquipItem { container, .. })
                if view.vault.busy
                    || view.options.script_running_name.is_none()
                    || (*container == CockpitVaultContainer::Bag && !bag_visible)
                    || (*container == CockpitVaultContainer::Bank && !bank_visible) =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::MoveItem { to_bank, .. })
                if view.vault.busy
                    || view.options.script_running_name.is_none()
                    || (*to_bank && !bag_visible)
                    || (!*to_bank && !bank_visible) =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::LoadBank { .. })
                if view.vault.busy || view.options.script_running_name.is_none() || !bank_visible =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::DepositAcMisc { .. })
                if view.vault.busy || view.options.script_running_name.is_none() || (!bag_visible && !bank_visible) =>
            {
                self.confirm = None;
            }
            Some(InlineConfirm::OverwriteLoadout { .. })
                if !self.save_loadout_open || !(bag_visible || options_visible) =>
            {
                self.confirm = None;
            }
            _ => {}
        }
    }
}

fn bot_key(bot: &Arc<Bot>) -> usize {
    Arc::as_ptr(bot) as usize
}

fn draft_id(bot: &Arc<Bot>) -> Id {
    Id::new(("turu_headless_draft", bot_key(bot)))
}

fn paint_headless_cover(ctx: &Context, rect: Rect, interactive: bool) {
    let bot = crate::turu::bot();
    let compact = !interactive || rect.width() < COMPACT_MIN_W || rect.height() < COMPACT_MIN_H;
    let view = if compact {
        model::view_passive(&bot)
    } else {
        model::view(&bot)
    };
    paint_headless_view(ctx, rect, interactive, &bot, &view, true);
}

/// Renders the headless cockpit or compact tile for `view`.
///
/// Separated from [`paint_headless_cover`] so tests and visual renders can drive deterministic
/// snapshots without waiting on live Flash/protocol threads.
pub(super) fn paint_headless_view(
    ctx: &Context,
    rect: Rect,
    interactive: bool,
    bot: &Arc<Bot>,
    view: &HeadlessCockpitView,
    sync_model_pane: bool,
) {
    #[cfg(test)]
    ctx.data_mut(|d| d.remove::<Rect>(Id::new(SHOW_GAME_RECT_KEY)));

    let compact = !interactive || rect.width() < COMPACT_MIN_W || rect.height() < COMPACT_MIN_H;
    let wide = rect.width() >= WIDE_MIN_W && rect.height() >= WIDE_MIN_H;
    let tab_id = bot_key(bot);
    let key = draft_id(bot);
    let mut draft = ctx.data(|d| d.get_temp::<CockpitDraft>(key)).unwrap_or_default();
    let prev_pane = draft.active_pane(wide);
    let prev_vault_tab = draft.active_vault_tab(wide);
    let prev_confirm = draft.confirm.clone();
    draft.sync_with_view(view, wide);

    let desired_layout = if wide {
        CockpitLayout::Wide
    } else {
        CockpitLayout::Narrow
    };
    let desired_pane = draft.active_pane(wide);
    let desired_vault_tab = draft.active_vault_tab(wide);

    let mut need_repaint = false;
    if sync_model_pane && !compact && view.vitals.is_some() {
        if view.layout != desired_layout || view.pane != desired_pane {
            let _ = model::act(
                bot,
                HeadlessCockpitAct::SetPane(CockpitPaneReq {
                    pane: desired_pane,
                    layout: desired_layout,
                }),
            );
            need_repaint = true;
        }
        if desired_pane == CockpitPane::Vault && view.vault.tab != desired_vault_tab {
            let _ = model::act(bot, HeadlessCockpitAct::SetVaultTab { tab: desired_vault_tab });
            need_repaint = true;
        }
    }

    let mut actions: Vec<QueuedAction> = Vec::new();
    let mut open_window: Option<(&'static str, &'static str)> = None;

    egui::Area::new(Id::new("turu_headless_screen"))
        .order(Order::Background)
        .fixed_pos(rect.min)
        .fade_in(false)
        // Exactly where it's drawn: egui moves an area that overflows `content_rect` (here by
        // rounding, 0.2 points on Turu Mas) back in, which put its touch area over the tab strip.
        .constrain(false)
        .interactable(interactive)
        .show(ctx, |ui| {
            ui.allocate_rect(rect, Sense::click_and_drag());
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(rect, 0.0, PANEL);

            ui.push_id(tab_id, |ui| {
                if compact {
                    draw_compact_tile(ui, tab_id, rect, view);
                } else if view.vitals.is_none() {
                    draw_recovery_card(ui, tab_id, rect, view, &mut actions, &mut open_window);
                } else if wide {
                    draw_wide_cockpit(ui, rect, view, &mut draft, &mut actions, &mut open_window);
                } else {
                    draw_narrow_cockpit(ui, rect, view, &mut draft, &mut actions, &mut open_window);
                }
            });
        });

    let mut acted = false;
    for req in actions {
        acted = true;
        if model::act(bot, req.act).is_ok() {
            match req.on_ok {
                OnActOk::None => {}
                OnActOk::ClearChatText => draft.chat_text.clear(),
                OnActOk::ClearMoveMap => draft.move_map.clear(),
            }
        }
    }

    if draft.active_pane(wide) != prev_pane
        || draft.active_vault_tab(wide) != prev_vault_tab
        || draft.confirm != prev_confirm
        || acted
        || open_window.is_some()
    {
        need_repaint = true;
    }

    if let Some(confirm) = &draft.confirm
        && !confirm.ready()
    {
        ctx.request_repaint_after(confirm.remaining());
    }

    ctx.data_mut(|d| d.insert_temp(key, draft));

    if let Some((wkey, title)) = open_window {
        request_window(ctx, wkey, title);
    }

    if need_repaint {
        ctx.request_repaint();
    } else {
        // Keep live vitals, run clock, and packet-driven logs/chat fresh without spinning at 60 FPS.
        ctx.request_repaint_after(Duration::from_millis(if compact { 1000 } else { 500 }));
    }
}

// -----------------------------------------------------------------------------------------------
// Mode 1: Compact / Grid View tile (< 280x220 or non-interactive)
// -----------------------------------------------------------------------------------------------

fn draw_compact_tile(ui: &mut Ui, tab_id: usize, rect: Rect, view: &HeadlessCockpitView) {
    let ctx = ui.ctx().clone();
    let width_bucket = (rect.width() / 16.0).round() as i32;
    let height_id = Id::new(("turu_headless_compact_height", tab_id, width_bucket));
    let card_w = (rect.width() - 24.0)
        .clamp(0.0, 320.0)
        .max(rect.width().min(120.0))
        .min(rect.width());
    let max_h = (rect.height() - 16.0).max(40.0);
    let prev_h = ctx.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(96.0).min(max_h);
    let top_y = (rect.center().y - prev_h * 0.5).max(rect.top() + 8.0);
    let inner_rect = Rect::from_min_max(
        pos2(rect.center().x - card_w * 0.5, top_y),
        pos2(rect.center().x + card_w * 0.5, (rect.bottom() - 8.0).max(top_y + 1.0)),
    );

    let inner = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.set_clip_rect(rect);
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);

            let (icon_rect, _) = ui.allocate_exact_size(vec2(32.0, 22.0), Sense::hover());
            draw_headless_icon(
                ui.painter(),
                icon_rect.center(),
                0.85,
                view.backend == CockpitBackend::Lite,
            );

            ui.add(
                egui::Label::new(RichText::new(&view.title).size(14.0).strong().color(TEXT))
                    .wrap_mode(TextWrapMode::Truncate),
            );

            draw_centered_status_line(ui, card_w, &view.status_text, tone_color(view.status_tint), 11.5);

            draw_pill(ui, &view.backend_short, CARD, EDGE, MUTED, 10.5);

            if let Some(vitals) = &view.vitals {
                let (summary, color) = compact_vitals_summary(view.stage, vitals);
                if !summary.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(summary).font(FontId::monospace(11.0)).color(color))
                            .wrap_mode(TextWrapMode::Truncate),
                    );
                }
            }
        },
    );

    let measured = inner.response.rect.height().min(max_h);
    if (measured - prev_h).abs() > 1.0 {
        ctx.data_mut(|d| d.insert_temp(height_id, measured));
        ctx.request_repaint();
    }
}

fn compact_vitals_summary(stage: CockpitStage, vitals: &CockpitVitals) -> (String, Color32) {
    let map = if vitals.map.is_empty() {
        "In game"
    } else {
        vitals.map.as_str()
    };
    if stage == CockpitStage::Dead || (vitals.hp_max > 0 && vitals.hp <= 0) {
        return (format!("{map} · Dead"), DANGER);
    }
    if vitals.hp_max > 0 {
        return (
            format!("{map} · HP {}", format_hp_pair(vitals.hp, vitals.hp_max)),
            MUTED,
        );
    }
    (map.to_owned(), MUTED)
}

// -----------------------------------------------------------------------------------------------
// Mode 2: Recovery / Pre-session card (Starting, LoggingIn, LoggedOut, Disconnected)
// -----------------------------------------------------------------------------------------------

fn draw_recovery_card(
    ui: &mut Ui,
    tab_id: usize,
    rect: Rect,
    view: &HeadlessCockpitView,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    let ctx = ui.ctx().clone();
    let tight = rect.height() < 300.0;
    let width_bucket = (rect.width() / 16.0).round() as i32;
    let height_id = Id::new(("turu_headless_recovery_height", tab_id, width_bucket, tight));
    let card_w = (rect.width() - 32.0)
        .clamp(240.0, 500.0)
        .min(rect.width() - 16.0)
        .max(200.0);
    let pad_y = if tight { 6.0 } else { 12.0 };
    let max_h = (rect.height() - 2.0 * pad_y).max(120.0);
    let prev_h = ctx.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(240.0).min(max_h);
    let top_y = (rect.center().y - prev_h * 0.5).max(rect.top() + pad_y);
    let card_rect = Rect::from_min_max(
        pos2(rect.center().x - card_w * 0.5, top_y),
        pos2(rect.center().x + card_w * 0.5, (rect.bottom() - pad_y).max(top_y + 1.0)),
    );
    let (mx, my): (i8, i8) = if tight { (12, 10) } else { (20, 18) };
    let scroll_max_h = (max_h - 2.0 * f32::from(my) - 2.0).max(80.0);

    let inner = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(card_rect)
            .layout(Layout::top_down(Align::Center)),
        |ui| {
            ui.set_clip_rect(rect);
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, EDGE))
                .corner_radius(CornerRadius::same(RADIUS))
                .inner_margin(Margin::symmetric(mx, my))
                .show(ui, |ui| {
                    let inner_w = (card_w - 2.0 * f32::from(mx) - 2.0).max(160.0);
                    ui.set_width(inner_w);
                    ScrollArea::vertical()
                        .id_salt("turu_cockpit_recovery")
                        .max_height(scroll_max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            ui.set_max_width(inner_w);
                            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing =
                                    vec2(if tight { 6.0 } else { 8.0 }, if tight { 5.0 } else { 8.0 });

                                if !tight {
                                    let (icon_rect, _) = ui.allocate_exact_size(vec2(38.0, 28.0), Sense::hover());
                                    draw_headless_icon(
                                        ui.painter(),
                                        icon_rect.center(),
                                        1.0,
                                        view.backend == CockpitBackend::Lite,
                                    );
                                }

                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&view.title)
                                            .size(if tight { 16.0 } else { 19.0 })
                                            .strong()
                                            .color(TEXT),
                                    )
                                    .wrap(),
                                );

                                draw_centered_status_line(
                                    ui,
                                    ui.available_width(),
                                    &view.status_text,
                                    tone_color(view.status_tint),
                                    if tight { 12.0 } else { 13.0 },
                                );

                                draw_pill(ui, &view.backend_label, INSET, EDGE, MUTED, 11.0);

                                if let Some(waits) = &view.waits {
                                    draw_inline_banner(
                                        ui,
                                        WARNING,
                                        &format!("Waiting for you: {waits}"),
                                        (waits == "Script Options").then_some("Open Script Options"),
                                        || *open_window = Some(("script_options", "Script Options")),
                                    );
                                }

                                if let Some(err) = &view.error_banner {
                                    draw_inline_banner(ui, DANGER, err, Some("Logs"), || {
                                        *open_window = Some(("logs", "Logs"));
                                    });
                                } else if let Some(last) = &view.last_log_line {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(last).font(FontId::monospace(11.5)).color(MUTED),
                                        )
                                        .wrap(),
                                    );
                                }

                                if let Some(outcome) = &view.outcome {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&outcome.text).size(12.0).color(tone_color(outcome.tint)),
                                        )
                                        .wrap(),
                                    );
                                }

                                ui.add_space(if tight { 2.0 } else { 4.0 });
                                let btn_h = widgets::target(if tight { 26.0 } else { 30.0 }, 42.0);
                                let login_label = if view.logging_in {
                                    "Logging in…"
                                } else if view.stage == CockpitStage::Disconnected {
                                    "Log in again"
                                } else {
                                    "Log in"
                                };
                                #[derive(Clone, Copy)]
                                enum RecoveryAction {
                                    LogIn,
                                    SearchScripts,
                                    ScriptLoader,
                                    Logs,
                                    ShowGame,
                                }
                                let mut buttons: Vec<WrapBtn<'_, RecoveryAction>> = Vec::new();
                                if view.can_log_in || view.logging_in {
                                    buttons.push(WrapBtn::new(
                                        login_label,
                                        Kind::Primary,
                                        view.can_log_in && !view.logging_in,
                                        "",
                                        RecoveryAction::LogIn,
                                    ));
                                } else if matches!(view.stage, CockpitStage::LoggedOut | CockpitStage::Disconnected) {
                                    let reason = if view.backend == CockpitBackend::Lite {
                                        "Save an account in Army > Accounts"
                                    } else {
                                        "Save an account in Army > Accounts or log in via Show game"
                                    };
                                    buttons.push(WrapBtn::new(
                                        login_label,
                                        Kind::Normal,
                                        false,
                                        reason,
                                        RecoveryAction::LogIn,
                                    ));
                                }
                                buttons.push(WrapBtn::new(
                                    "Change script…",
                                    Kind::Outline,
                                    true,
                                    "",
                                    RecoveryAction::SearchScripts,
                                ));
                                buttons.push(WrapBtn::new(
                                    "Scripts",
                                    Kind::Outline,
                                    true,
                                    "",
                                    RecoveryAction::ScriptLoader,
                                ));
                                buttons.push(WrapBtn::new("Logs", Kind::Outline, true, "", RecoveryAction::Logs));
                                if view.can_show_game {
                                    buttons.push(
                                        WrapBtn::new("Show game", Kind::Outline, true, "", RecoveryAction::ShowGame)
                                            .hover("Turn off Headless Mode and show the Flash viewport")
                                            .show_game(),
                                    );
                                }
                                if let Some(act) = draw_wrapped_buttons(ui, inner_w, btn_h, 6.0, true, &buttons) {
                                    match act {
                                        RecoveryAction::LogIn => {
                                            actions.push(QueuedAction::plain(HeadlessCockpitAct::LogIn));
                                        }
                                        RecoveryAction::SearchScripts => {
                                            *open_window = Some(("script_repo", "Search Scripts"));
                                        }
                                        RecoveryAction::ScriptLoader => {
                                            *open_window = Some(("script_loader", "Script Loader"));
                                        }
                                        RecoveryAction::Logs => {
                                            *open_window = Some(("logs", "Logs"));
                                        }
                                        RecoveryAction::ShowGame => {
                                            actions.push(QueuedAction::plain(HeadlessCockpitAct::ShowGame));
                                        }
                                    }
                                }
                            });
                        });
                });
        },
    );

    let measured = inner.response.rect.height().min(max_h);
    if (measured - prev_h).abs() > 1.0 {
        ctx.data_mut(|d| d.insert_temp(height_id, measured));
        ctx.request_repaint();
    }
}

// -----------------------------------------------------------------------------------------------
// Mode 3: Wide Desktop In-Game Cockpit (>= 860 x 420)
// -----------------------------------------------------------------------------------------------

fn draw_wide_cockpit(
    ui: &mut Ui,
    rect: Rect,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    let pad = 12.0;
    let gap = 10.0;
    let content = rect.shrink(pad);
    if content.width() <= 0.0 || content.height() <= 0.0 {
        return;
    }

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(rect);
            ui.spacing_mut().item_spacing = vec2(8.0, gap);

            // 1. Pinned top strip (identity, status, primary controls, vitals & location).
            draw_wide_header(ui, view, draft, actions, open_window);

            // 2. Two-column body filling the remaining height.
            let body_h = ui.available_height().max(120.0);
            let total_w = ui.available_width();
            let left_w = (total_w * 0.43).clamp(340.0, 470.0).min((total_w - gap) * 0.5);
            let right_w = (total_w - left_w - gap).max(260.0);

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                // Left column: Session Telemetry + Quick Move card, and Combat & Skills card.
                ui.allocate_ui_with_layout(vec2(left_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left_w);
                    ui.spacing_mut().item_spacing.y = gap;
                    ScrollArea::vertical()
                        .id_salt("turu_cockpit_left")
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width((left_w - 6.0).max(200.0));
                            ui.set_min_height(body_h);
                            ui.spacing_mut().item_spacing.y = gap;
                            draw_session_and_move_card(ui, view, draft, actions, open_window);
                            let remaining_h = ui.available_height().max(220.0);
                            draw_combat_card(ui, view, actions, Some(remaining_h));
                        });
                });

                // Right column: Switched pane (Log | Chat | Drops & Quests | Options).
                ui.allocate_ui_with_layout(vec2(right_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right_w);
                    draw_wide_right_card(ui, right_w, body_h, view, draft, actions, open_window);
                });
            });
        },
    );
}

fn draw_wide_header(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    let Some(vitals) = &view.vitals else { return };
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

            let btn_h = widgets::target(28.0, 38.0);
            let avail_w = ui.available_width();

            // Above 980 px, keep identity + actions on a single row (right-first so actions never
            // overlap left text). Between 860 and 980 px, stack controls cleanly on row 2.
            if avail_w >= 980.0 {
                draw_row_right_first(
                    ui,
                    btn_h,
                    |ui| draw_wide_header_actions_rtl(ui, view, draft, actions, open_window, btn_h),
                    |ui| draw_identity_status_strip(ui, view, 16.0, 0.68, false),
                );
            } else {
                ui.horizontal(|ui| {
                    draw_identity_status_strip(ui, view, 16.0, 0.68, false);
                });
                draw_wrapped_header_actions(
                    ui,
                    view,
                    draft,
                    actions,
                    open_window,
                    btn_h,
                    HeaderActions {
                        primary: true,
                        session: true,
                        scripts_loader: false,
                    },
                );
            }

            // Conditional inline confirmations or alerts inside header (zero modals).
            draw_header_confirm_and_banners(ui, view, draft, actions, open_window, true);

            // Vitals bars (HP, MP, Target) + Location & Character Economy.
            let row_w = ui.available_width();
            let bars_w = (row_w * 0.56).clamp(320.0, 560.0).min(row_w);
            let meta_w = (row_w - bars_w - 14.0).max(160.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                // HP / MP / Target bars.
                ui.allocate_ui_with_layout(vec2(bars_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(bars_w);
                    ui.spacing_mut().item_spacing.y = 5.0;
                    let half = ((bars_w - 10.0) * 0.5).max(120.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let hp_color = hp_bar_color(view.stage, vitals.hp, vitals.hp_max);
                        let hp_val = if view.stage == CockpitStage::Dead || (vitals.hp_max > 0 && vitals.hp <= 0) {
                            "DEAD".to_owned()
                        } else {
                            format_hp_pair(vitals.hp, vitals.hp_max)
                        };
                        draw_vital_bar(ui, half, "HP", vitals.hp, vitals.hp_max, hp_color, &hp_val);

                        let mp_val = format_hp_pair(vitals.mp, vitals.mp_max);
                        draw_vital_bar(ui, half, "MP", vitals.mp, vitals.mp_max, MANA, &mp_val);
                    });

                    if let Some(target) = &vitals.target {
                        let tval = format_hp_pair(target.hp, target.hp_max);
                        draw_vital_bar(ui, bars_w, &target.name, target.hp, target.hp_max, DANGER, &tval);
                    } else {
                        draw_empty_target_bar(ui, bars_w);
                    }
                });

                // Location, class, level, gold/AC metadata.
                ui.allocate_ui_with_layout(vec2(meta_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(meta_w);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let loc = format_location(vitals);
                    ui.add(
                        egui::Label::new(RichText::new(&loc).size(12.5).color(TEXT)).wrap_mode(TextWrapMode::Truncate),
                    )
                    .on_hover_text(&loc);

                    let class_line = format_class_and_economy(vitals, view.streamer);
                    ui.add(
                        egui::Label::new(RichText::new(&class_line).font(FontId::monospace(11.5)).color(MUTED))
                            .wrap_mode(TextWrapMode::Truncate),
                    )
                    .on_hover_text(class_line);
                });
            });
        });
}

fn draw_identity_status_strip(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    title_size: f32,
    icon_scale: f32,
    compact_pill: bool,
) {
    let icon_size = if compact_pill {
        vec2(20.0, 18.0)
    } else {
        vec2(24.0, 20.0)
    };
    let (icon_rect, _) = ui.allocate_exact_size(icon_size, Sense::hover());
    draw_headless_icon(
        ui.painter(),
        icon_rect.center(),
        icon_scale,
        view.backend == CockpitBackend::Lite,
    );

    // Cap the title width so long character names (up to 60+ chars) never push the backend pill
    // and live status indicator off the row.
    let pill_text = if compact_pill {
        view.backend_short.as_str()
    } else {
        view.backend_label.as_str()
    };
    let pill_size = if compact_pill { 10.0 } else { 11.0 };
    let pill_w = ui
        .painter()
        .layout_no_wrap(pill_text.to_owned(), FontId::proportional(pill_size), MUTED)
        .size()
        .x
        + 16.0;
    let reserve_for_rest = pill_w + 8.0 + 48.0 + ui.spacing().item_spacing.x * 3.0;
    let max_title_w = (ui.available_width() - reserve_for_rest).clamp(48.0, 220.0);
    let natural_title_w = ui
        .painter()
        .layout_no_wrap(view.title.clone(), FontId::proportional(title_size), TEXT)
        .size()
        .x
        + 2.0;
    let title_w = natural_title_w.min(max_title_w);
    let title_resp = ui
        .allocate_ui_with_layout(
            vec2(title_w, icon_size.y.max(title_size + 4.0)),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_max_width(title_w);
                ui.add(
                    egui::Label::new(RichText::new(&view.title).size(title_size).strong().color(TEXT))
                        .wrap_mode(TextWrapMode::Truncate),
                )
            },
        )
        .inner;
    title_resp.on_hover_text(&view.title);

    draw_pill(ui, pill_text, INSET, EDGE, MUTED, pill_size);

    let dot_color = tone_color(view.status_tint);
    let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
    ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
    let status_color = match view.status_tint {
        CockpitTone::Danger | CockpitTone::Warning | CockpitTone::Success => dot_color,
        CockpitTone::Muted => MUTED,
    };
    let status_size = if compact_pill { 11.5 } else { 12.5 };
    ui.add(
        egui::Label::new(RichText::new(&view.status_text).size(status_size).color(status_color))
            .wrap_mode(TextWrapMode::Truncate),
    )
    .on_hover_text(&view.status_text);
}

fn draw_wide_header_actions_rtl(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
    btn_h: f32,
) {
    ui.spacing_mut().item_spacing.x = 6.0;
    if view.can_show_game {
        draw_show_game_button(ui, actions, btn_h);
    }
    draw_refresh_button(ui, view, actions, btn_h);
    if view.can_log_out && widgets::button(ui, "Log out", Kind::Normal, true, vec2(0.0, btn_h), "").clicked() {
        draft.confirm = Some(InlineConfirm::LogOut { asked: Instant::now() });
    }
    if view.can_relog {
        draw_relogin_button(ui, view, actions, btn_h);
    }
    if widgets::button(ui, "Change script…", Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
        *open_window = Some(("script_repo", "Search Scripts"));
    }
    draw_script_run_buttons_rtl(ui, view, draft, actions, btn_h);
}

#[derive(Clone, Copy)]
enum HeaderBtnAct {
    ScriptStart,
    ScriptPause,
    ScriptResume,
    ScriptStopConfirm,
    ScriptForceStop,
    ChangeScript,
    Scripts,
    Relogin,
    LogOutConfirm,
    Refresh,
    ShowGame,
}

#[derive(Clone, Copy)]
struct HeaderActions {
    primary: bool,
    session: bool,
    scripts_loader: bool,
}

fn draw_wrapped_header_actions(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
    btn_h: f32,
    which: HeaderActions,
) {
    let mut buttons: Vec<WrapBtn<'_, HeaderBtnAct>> = Vec::new();
    if which.primary {
        if let Some(start) = &view.script.start {
            buttons.push(WrapBtn::new(
                "Start",
                Kind::Primary,
                start.enabled,
                &start.reason,
                HeaderBtnAct::ScriptStart,
            ));
        }
        if let Some(pause) = &view.script.pause {
            let (label, kind, act) = if view.script.paused {
                ("Resume", Kind::Primary, HeaderBtnAct::ScriptResume)
            } else {
                ("Pause", Kind::Normal, HeaderBtnAct::ScriptPause)
            };
            buttons.push(WrapBtn::new(label, kind, pause.enabled, &pause.reason, act));
        }
        if let Some(stop) = &view.script.stop {
            buttons.push(WrapBtn::new(
                "Stop",
                Kind::Danger,
                stop.enabled,
                &stop.reason,
                HeaderBtnAct::ScriptStopConfirm,
            ));
        }
        if let Some(force) = &view.script.force_stop {
            buttons.push(WrapBtn::new(
                "Force Stop",
                Kind::Danger,
                force.enabled,
                &force.reason,
                HeaderBtnAct::ScriptForceStop,
            ));
        }
    }
    if which.session {
        buttons.push(WrapBtn::new(
            "Change script…",
            Kind::Outline,
            true,
            "",
            HeaderBtnAct::ChangeScript,
        ));
        if which.scripts_loader {
            buttons.push(WrapBtn::new("Scripts", Kind::Outline, true, "", HeaderBtnAct::Scripts));
        }
        if view.can_relog {
            let tip = if view.relogin_server.is_empty() {
                "Reconnect to the server".to_owned()
            } else {
                format!("Relogin on {}", view.relogin_server)
            };
            buttons.push(
                WrapBtn::new(
                    "Relogin",
                    Kind::Normal,
                    !view.logging_in,
                    "Already relogging",
                    HeaderBtnAct::Relogin,
                )
                .hover(tip),
            );
        }
        if view.can_log_out {
            buttons.push(WrapBtn::new(
                "Log out",
                Kind::Normal,
                true,
                "",
                HeaderBtnAct::LogOutConfirm,
            ));
        }
    }
    if which.primary {
        buttons.push(
            WrapBtn::new(
                "⟳",
                Kind::Normal,
                !view.refreshing,
                "Refreshing…",
                HeaderBtnAct::Refresh,
            )
            .hover("Refresh vitals, monsters, skills, quests, and loadouts")
            .min_w(widgets::target(28.0, 38.0)),
        );
        if view.can_show_game {
            buttons.push(
                WrapBtn::new("Show game", Kind::Outline, true, "", HeaderBtnAct::ShowGame)
                    .hover("Turn off Headless Mode and show the Flash viewport")
                    .show_game(),
            );
        }
    }

    if let Some(clicked) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &buttons) {
        match clicked {
            HeaderBtnAct::ScriptStart => actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptStart)),
            HeaderBtnAct::ScriptPause => actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptPause)),
            HeaderBtnAct::ScriptResume => actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptResume)),
            HeaderBtnAct::ScriptStopConfirm => {
                draft.confirm = Some(InlineConfirm::StopScript { asked: Instant::now() });
            }
            HeaderBtnAct::ScriptForceStop => actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptStop)),
            HeaderBtnAct::ChangeScript => *open_window = Some(("script_repo", "Search Scripts")),
            HeaderBtnAct::Scripts => *open_window = Some(("script_loader", "Script Loader")),
            HeaderBtnAct::Relogin => actions.push(QueuedAction::plain(HeadlessCockpitAct::Relogin)),
            HeaderBtnAct::LogOutConfirm => {
                draft.confirm = Some(InlineConfirm::LogOut { asked: Instant::now() });
            }
            HeaderBtnAct::Refresh => actions.push(QueuedAction::plain(HeadlessCockpitAct::Refresh)),
            HeaderBtnAct::ShowGame => actions.push(QueuedAction::plain(HeadlessCockpitAct::ShowGame)),
        }
    }
}

fn draw_show_game_button(ui: &mut Ui, actions: &mut Vec<QueuedAction>, btn_h: f32) {
    let resp = widgets::button(ui, "Show game", Kind::Outline, true, vec2(0.0, btn_h), "");
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new(SHOW_GAME_RECT_KEY), resp.rect));
    if resp
        .on_hover_text("Turn off Headless Mode and show the Flash viewport")
        .clicked()
    {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::ShowGame));
    }
}

fn draw_refresh_button(ui: &mut Ui, view: &HeadlessCockpitView, actions: &mut Vec<QueuedAction>, btn_h: f32) {
    let refresh_size = vec2(widgets::target(28.0, 38.0), btn_h);
    if widgets::button(ui, "⟳", Kind::Normal, !view.refreshing, refresh_size, "Refreshing…")
        .on_hover_text("Refresh vitals, monsters, skills, quests, and loadouts")
        .clicked()
    {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::Refresh));
    }
}

fn draw_relogin_button(ui: &mut Ui, view: &HeadlessCockpitView, actions: &mut Vec<QueuedAction>, btn_h: f32) {
    let tip = if view.relogin_server.is_empty() {
        "Reconnect to the server".to_owned()
    } else {
        format!("Relogin on {}", view.relogin_server)
    };
    if widgets::button(
        ui,
        "Relogin",
        Kind::Normal,
        !view.logging_in,
        vec2(0.0, btn_h),
        "Already relogging",
    )
    .on_hover_text(tip)
    .clicked()
    {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::Relogin));
    }
}

fn draw_script_run_buttons_rtl(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    btn_h: f32,
) {
    if let Some(force) = &view.script.force_stop
        && widgets::button(
            ui,
            "Force Stop",
            Kind::Danger,
            force.enabled,
            vec2(0.0, btn_h),
            &force.reason,
        )
        .clicked()
    {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptStop));
    }
    if let Some(stop) = &view.script.stop
        && widgets::button(ui, "Stop", Kind::Danger, stop.enabled, vec2(0.0, btn_h), &stop.reason).clicked()
    {
        draft.confirm = Some(InlineConfirm::StopScript { asked: Instant::now() });
    }
    if let Some(pause) = &view.script.pause {
        let (label, kind, act) = if view.script.paused {
            ("Resume", Kind::Primary, HeadlessCockpitAct::ScriptResume)
        } else {
            ("Pause", Kind::Normal, HeadlessCockpitAct::ScriptPause)
        };
        if widgets::button(ui, label, kind, pause.enabled, vec2(0.0, btn_h), &pause.reason).clicked() {
            actions.push(QueuedAction::plain(act));
        }
    }
    if let Some(start) = &view.script.start
        && widgets::button(
            ui,
            "Start",
            Kind::Primary,
            start.enabled,
            vec2(0.0, btn_h),
            &start.reason,
        )
        .clicked()
    {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptStart));
    }
}

fn draw_header_confirm_and_banners(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
    wide: bool,
) {
    match draft.confirm.clone() {
        Some(ref c @ InlineConfirm::StopScript { .. }) => {
            let prompt = match &view.script.name {
                Some(name) => format!("Stop running script \"{name}\"?"),
                None => "Stop the running script?".to_owned(),
            };
            match draw_confirm_strip(ui, DANGER, &prompt, "Stop script", "Cancel", c.ready()) {
                Some(ConfirmChoice::Confirm) => {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::ScriptStop));
                    draft.confirm = None;
                }
                Some(ConfirmChoice::Cancel) => draft.confirm = None,
                None => {}
            }
        }
        Some(ref c @ InlineConfirm::LogOut { .. }) => {
            match draw_confirm_strip(
                ui,
                DANGER,
                "Log out of this session? Any running script will stop.",
                "Log out",
                "Cancel",
                c.ready(),
            ) {
                Some(ConfirmChoice::Confirm) => {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::LogOut));
                    draft.confirm = None;
                }
                Some(ConfirmChoice::Cancel) => draft.confirm = None,
                None => {}
            }
        }
        _ => {}
    }

    if let Some(waits) = &view.waits {
        draw_inline_banner(
            ui,
            WARNING,
            &format!("Waiting for you: {waits}"),
            (waits == "Script Options").then_some("Open Script Options"),
            || *open_window = Some(("script_options", "Script Options")),
        );
    }

    if let Some(err) = &view.error_banner {
        draw_inline_banner(ui, DANGER, err, Some("View Log"), || {
            if wide {
                draft.wide_pane = CockpitPane::Log;
                actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                    pane: CockpitPane::Log,
                    layout: CockpitLayout::Wide,
                })));
            } else {
                draft.narrow_pane = CockpitPane::Log;
                actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                    pane: CockpitPane::Log,
                    layout: CockpitLayout::Narrow,
                })));
            }
        });
    }

    if let Some(outcome) = &view.outcome
        && matches!(outcome.area, CockpitOutcomeArea::Session | CockpitOutcomeArea::Script)
    {
        draw_outcome_line(ui, outcome);
    }
}

// -----------------------------------------------------------------------------------------------
// Left Column Cards (Wide) & Overview / Combat Panes (Narrow)
// -----------------------------------------------------------------------------------------------

fn draw_session_and_move_card(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            draw_telemetry_section(ui, view, open_window);
            ui.separator();
            draw_move_section(ui, view, draft, actions);
        });
}

fn draw_telemetry_section(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    let t = &view.telemetry;
    let btn_h = widgets::target(24.0, 34.0);
    draw_row_right_first(
        ui,
        btn_h,
        |ui| {
            if widgets::button(ui, "Stats…", Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                *open_window = Some(("stats", "Stats"));
            }
        },
        |ui| {
            ui.label(RichText::new("Session").size(13.5).strong().color(TEXT));
            ui.label(
                RichText::new(&t.run_clock)
                    .font(FontId::monospace(12.5))
                    .color(ACCENT_HOVER),
            );
            if let Some(script_name) = &view.script.name {
                ui.add(
                    egui::Label::new(RichText::new(format!("· {script_name}")).size(12.0).color(MUTED))
                        .wrap_mode(TextWrapMode::Truncate),
                )
                .on_hover_text(script_name);
            }
        },
    );

    let quests_val = format!("{}/{}", t.quests_completed, t.quests_accepted);
    let metrics = [
        ("Kills", format_u64(t.kills)),
        ("Drops", format_u64(t.drops)),
        ("Quests", quests_val),
        ("Deaths", format_u64(t.deaths)),
        ("Relogins", format_u64(t.relogins)),
    ];
    let avail = ui.available_width().max(64.0);
    let gap = 6.0;
    let min_tile_w = 64.0;
    let cols = ((avail + gap) / (min_tile_w + gap)).floor().clamp(1.0, 5.0) as usize;
    let tile_w = ((avail - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(46.0);
    let inner_tile_w = (tile_w - 16.0).max(30.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = gap;
        for row in metrics.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (label, value) in row {
                    Frame::new()
                        .fill(INSET)
                        .stroke(Stroke::new(1.0, EDGE))
                        .corner_radius(CornerRadius::same(SMALL_RADIUS))
                        .inner_margin(Margin::symmetric(7, 5))
                        .show(ui, |ui| {
                            ui.set_min_width(inner_tile_w);
                            ui.set_max_width(inner_tile_w);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(
                                    egui::Label::new(RichText::new(*label).size(10.5).color(MUTED))
                                        .wrap_mode(TextWrapMode::Truncate),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(value).font(FontId::monospace(12.5)).strong().color(TEXT),
                                    )
                                    .wrap_mode(TextWrapMode::Truncate),
                                )
                                .on_hover_text(value);
                            });
                        });
                }
            });
        }
    });

    // Rates already carry their unit suffix (e.g. "356.2/hr") from `headless_cockpit::view`.
    let mut rates: Vec<String> = Vec::new();
    if let Some(kph) = &t.kills_per_hour {
        rates.push(format!("{kph} kills"));
    }
    if let Some(gph) = &t.gold_per_hour {
        rates.push(format!("{gph} gold"));
    }
    if let Some(xph) = &t.xp_per_hour {
        rates.push(format!("{xph} XP"));
    }
    if !rates.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(rates.join(" · "))
                    .font(FontId::monospace(11.5))
                    .color(MUTED),
            )
            .wrap(),
        );
    } else if let Some(last_run) = &view.script.last_run_text {
        ui.add(egui::Label::new(RichText::new(last_run).size(11.5).color(MUTED)).wrap());
    }
}

fn draw_move_section(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    let Some(vitals) = &view.vitals else { return };
    let btn_h = widgets::target(28.0, 38.0);
    let avail = ui.available_width();
    let map_id = ui.make_persistent_id("cockpit_move_map");

    ui.label(RichText::new("Quick Move").size(13.0).strong().color(TEXT));

    // Row 1: Map input + Join (+ House + Rest on the same row when >= 310 px, else wrapped below).
    let join_w = 48.0;
    let house_w = 56.0;
    let rest_w = 50.0;
    let single_row = avail >= 310.0;
    let map_w = if single_row {
        (avail - join_w - house_w - rest_w - 34.0).max(80.0)
    } else {
        (avail - join_w - 22.0).max(60.0)
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let resp = text_box_with_id_sized(ui, map_id, &mut draft.move_map, "map or map-room", vec2(map_w, btn_h));
        let enter_join = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let can_join = !draft.move_map.trim().is_empty();
        if widgets::button(
            ui,
            "Join",
            Kind::Primary,
            can_join,
            vec2(join_w, btn_h),
            "Enter a map name",
        )
        .clicked()
            || (enter_join && can_join)
        {
            // Leave cell/pad empty on JoinMap so the previous map's Jump selection is never carried
            // over to a new map.
            actions.push(QueuedAction {
                act: HeadlessCockpitAct::JoinMap(CockpitJoinReq {
                    map: draft.move_map.trim().to_owned(),
                    cell: String::new(),
                    pad: String::new(),
                }),
                on_ok: if view.streamer {
                    OnActOk::ClearMoveMap
                } else {
                    OnActOk::None
                },
            });
        }
        if single_row {
            if widgets::button(ui, "House", Kind::Outline, true, vec2(house_w, btn_h), "").clicked() {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::GoHome));
            }
            if widgets::button(ui, "Rest", Kind::Outline, true, vec2(rest_w, btn_h), "").clicked() {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::Rest));
            }
        }
    });

    if !single_row {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if widgets::button(ui, "House", Kind::Outline, true, vec2(house_w, btn_h), "").clicked() {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::GoHome));
            }
            if widgets::button(ui, "Rest", Kind::Outline, true, vec2(rest_w, btn_h), "").clicked() {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::Rest));
            }
        });
    }

    // Row 2: Cell dropdown + Pad dropdown + Jump.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let jump_w = 52.0;
        let remaining = (avail - jump_w - 14.0).max(100.0);
        let cell_w = (remaining * 0.56).max(52.0);
        let pad_w = (remaining - cell_w).max(48.0);

        let selected_cell = if draft.move_cell.is_empty() {
            if vitals.cell.is_empty() {
                "Enter".to_owned()
            } else {
                vitals.cell.clone()
            }
        } else {
            draft.move_cell.clone()
        };
        widgets::dropdown(
            ui,
            "cockpit_move_cell",
            &selected_cell,
            vec2(cell_w, btn_h),
            cell_w.max(120.0),
            220.0,
            |ui| {
                ui.spacing_mut().interact_size.y = widgets::target(24.0, 40.0);
                if view.combat.cells.is_empty() {
                    ui.label(RichText::new("No cells cached yet").small().color(MUTED));
                } else {
                    for cell in &view.combat.cells {
                        if ui.selectable_label(&selected_cell == cell, cell).clicked() {
                            draft.move_cell = cell.clone();
                        }
                    }
                }
            },
        );

        let selected_pad = if draft.move_pad.is_empty() {
            if vitals.pad.is_empty() {
                "Left".to_owned()
            } else {
                vitals.pad.clone()
            }
        } else {
            draft.move_pad.clone()
        };
        widgets::dropdown(
            ui,
            "cockpit_move_pad",
            &selected_pad,
            vec2(pad_w, btn_h),
            pad_w.max(100.0),
            200.0,
            |ui| {
                ui.spacing_mut().interact_size.y = widgets::target(24.0, 40.0);
                for pad in &view.combat.pads {
                    if ui.selectable_label(&selected_pad == pad, pad).clicked() {
                        draft.move_pad = pad.clone();
                    }
                }
            },
        );

        if widgets::button(ui, "Jump", Kind::Normal, true, vec2(jump_w, btn_h), "").clicked() {
            let cell = selected_cell.clone();
            let pad = if cell.eq_ignore_ascii_case("Enter") && draft.move_pad.is_empty() {
                "Spawn".to_owned()
            } else {
                selected_pad.clone()
            };
            actions.push(QueuedAction::plain(HeadlessCockpitAct::JumpCell(CockpitJumpReq {
                cell,
                pad,
            })));
        }
    });

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Move
    {
        draw_outcome_line(ui, outcome);
    }
}

fn draw_combat_card(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    actions: &mut Vec<QueuedAction>,
    fill_height: Option<f32>,
) {
    let Some(vitals) = &view.vitals else { return };
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(h) = fill_height {
                ui.set_min_height((h - 22.0).max(160.0));
            }
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Combat & Skills").size(13.5).strong().color(TEXT));
                if vitals.in_combat {
                    draw_pill(ui, "In combat", INSET, WARNING, WARNING, 10.5);
                } else {
                    draw_pill(ui, "Idle", INSET, EDGE, MUTED, 10.5);
                }
                if view.auto.running
                    && let Some(mode) = &view.auto.mode
                {
                    draw_pill(ui, mode, INSET, SUCCESS, SUCCESS, 10.5);
                }
            });

            draw_combat_action_row(ui, view, vitals, actions);
            draw_skill_bar(ui, &view.combat.skills, actions);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Cell monsters").size(12.0).strong().color(MUTED));
                widgets::count_badge(ui, view.combat.monsters.len());
            });

            let outcome_reserve = if view
                .outcome
                .as_ref()
                .is_some_and(|o| o.area == CockpitOutcomeArea::Combat)
            {
                24.0
            } else {
                0.0
            };
            let list_h = (ui.available_height() - outcome_reserve).max(140.0);
            widgets::list_well(ui, list_h, |ui| {
                if !view.combat.loaded {
                    ui.label(RichText::new("Loading cell monsters…").small().color(MUTED));
                    return;
                }
                if view.combat.monsters.is_empty() {
                    ui.label(RichText::new("No monsters in this cell.").small().color(MUTED));
                    return;
                }
                ScrollArea::vertical()
                    .id_salt("turu_cockpit_monsters")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for monster in &view.combat.monsters {
                            let clicked = ui
                                .push_id(("monster", monster.map_id), |ui| {
                                    draw_monster_row(ui, monster).clicked()
                                })
                                .inner;
                            if clicked && monster.alive {
                                actions.push(QueuedAction::plain(HeadlessCockpitAct::AttackMonster {
                                    id: monster.map_id,
                                }));
                            }
                        }
                    });
            });

            if let Some(outcome) = &view.outcome
                && outcome.area == CockpitOutcomeArea::Combat
            {
                draw_outcome_line(ui, outcome);
            }
        });
}

fn draw_combat_action_row(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    vitals: &CockpitVitals,
    actions: &mut Vec<QueuedAction>,
) {
    let btn_h = widgets::target(28.0, 38.0);
    #[derive(Clone, Copy)]
    enum CombatBtn {
        AutoStop,
        AutoAttack,
        AutoHunt,
        AttackAny,
        CancelTarget,
        LeaveCombat,
    }
    let mut buttons: Vec<WrapBtn<'_, CombatBtn>> = Vec::new();
    if view.auto.running {
        buttons.push(WrapBtn::new(
            "Stop Auto",
            Kind::Danger,
            view.auto.stop.enabled,
            &view.auto.stop.reason,
            CombatBtn::AutoStop,
        ));
    } else {
        let reason = view.auto.start.reason.as_str();
        buttons.push(WrapBtn::new(
            "Auto Attack",
            Kind::Normal,
            view.auto.start.enabled,
            reason,
            CombatBtn::AutoAttack,
        ));
        buttons.push(WrapBtn::new(
            "Auto Hunt",
            Kind::Normal,
            view.auto.start.enabled,
            reason,
            CombatBtn::AutoHunt,
        ));
    }
    buttons.push(WrapBtn::new("Attack", Kind::Primary, true, "", CombatBtn::AttackAny));
    buttons.push(WrapBtn::new(
        "Cancel",
        Kind::Outline,
        vitals.target.is_some(),
        "No target",
        CombatBtn::CancelTarget,
    ));
    buttons.push(WrapBtn::new(
        "Leave",
        Kind::Outline,
        vitals.in_combat,
        "Not in combat",
        CombatBtn::LeaveCombat,
    ));

    if let Some(clicked) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &buttons) {
        let act = match clicked {
            CombatBtn::AutoStop => HeadlessCockpitAct::AutoStop,
            CombatBtn::AutoAttack => HeadlessCockpitAct::AutoAttack,
            CombatBtn::AutoHunt => HeadlessCockpitAct::AutoHunt,
            CombatBtn::AttackAny => HeadlessCockpitAct::AttackAny,
            CombatBtn::CancelTarget => HeadlessCockpitAct::CancelTarget,
            CombatBtn::LeaveCombat => HeadlessCockpitAct::LeaveCombat,
        };
        actions.push(QueuedAction::plain(act));
    }
}

fn draw_skill_bar(ui: &mut Ui, skills: &[CockpitSkill], actions: &mut Vec<QueuedAction>) {
    let gap = 5.0;
    let avail = ui.available_width();
    let slot_w = ((avail - gap * 4.0) / 5.0).max(36.0);
    let slot_h = widgets::target(56.0, 62.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for slot_idx in 1..=5_i64 {
            ui.push_id(("skill", slot_idx), |ui| {
                let skill = skills.iter().find(|s| s.slot == slot_idx);
                let (name, mana, usable, empty) = match skill {
                    Some(s) => (s.name.as_str(), s.mana, s.usable, s.empty),
                    None => ("—", 0, false, true),
                };
                let enabled = !empty;
                let (rect, mut resp) = ui.allocate_exact_size(
                    vec2(slot_w, slot_h),
                    if enabled { Sense::click() } else { Sense::hover() },
                );
                if ui.is_rect_visible(rect) {
                    let fill = if !enabled {
                        INSET
                    } else if resp.is_pointer_button_down_on() {
                        TRACK
                    } else if resp.hovered() {
                        HOVER
                    } else {
                        INSET
                    };
                    let stroke_color = if enabled && resp.hovered() {
                        ACCENT
                    } else if usable {
                        EDGE
                    } else {
                        Color32::from_rgb(42, 45, 58)
                    };
                    let p = ui.painter().with_clip_rect(rect);
                    p.rect(
                        rect,
                        CornerRadius::same(SMALL_RADIUS),
                        fill,
                        Stroke::new(1.0, stroke_color),
                        StrokeKind::Inside,
                    );
                    let top_color = if !enabled || !usable { MUTED } else { ACCENT_HOVER };
                    p.text(
                        pos2(rect.left() + 6.0, rect.top() + 4.0),
                        egui::Align2::LEFT_TOP,
                        format!("{slot_idx}"),
                        FontId::monospace(10.5),
                        top_color,
                    );
                    if enabled && mana > 0 && slot_w >= 44.0 {
                        p.text(
                            pos2(rect.right() - 6.0, rect.top() + 4.0),
                            egui::Align2::RIGHT_TOP,
                            format!("{mana}m"),
                            FontId::monospace(10.0),
                            MANA,
                        );
                    }
                    let text_color = if !enabled || !usable { MUTED } else { TEXT };
                    let mut job = egui::text::LayoutJob::simple(
                        name.to_owned(),
                        FontId::proportional(10.5),
                        text_color,
                        (rect.width() - 10.0).max(12.0),
                    );
                    job.wrap.max_rows = 2;
                    job.wrap.break_anywhere = false;
                    let galley = p.layout_job(job);
                    let text_rect = Rect::from_min_max(
                        pos2(rect.left() + 5.0, rect.top() + 19.0),
                        pos2(rect.right() - 5.0, rect.bottom() - 4.0),
                    );
                    ui.painter()
                        .with_clip_rect(text_rect)
                        .galley(text_rect.min, galley, text_color);
                }
                if enabled {
                    let tip = if usable {
                        format!("[{slot_idx}] {name} ({mana} MP)")
                    } else {
                        format!("[{slot_idx}] {name} ({mana} MP — cooling down or not ready)")
                    };
                    resp = resp.on_hover_text(tip);
                    if resp.clicked() {
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::UseSkill { slot: slot_idx }));
                    }
                }
            });
        }
    });
}

fn draw_monster_row(ui: &mut Ui, monster: &CockpitMonster) -> Response {
    let row_h = widgets::target(30.0, 38.0);
    let sense = if monster.alive { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), sense);
    let label = if monster.level > 0 {
        format!("{} (Lv {})", monster.name, monster.level)
    } else {
        monster.name.clone()
    };
    let hp_text = if !monster.alive || (monster.hp_max > 0 && monster.hp <= 0) {
        "Dead".to_owned()
    } else {
        format_hp_pair(monster.hp, monster.hp_max)
    };
    if ui.is_rect_visible(rect) {
        let fill = if monster.targeted {
            TRACK
        } else if monster.alive && resp.hovered() {
            HOVER
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if monster.targeted {
            Stroke::new(1.0, ACCENT)
        } else {
            Stroke::NONE
        };
        let p = ui.painter().with_clip_rect(rect);
        p.rect(rect, CornerRadius::same(6), fill, stroke, StrokeKind::Inside);

        let left = rect.left() + 8.0;
        let cy = rect.center().y;
        let dot_color = if !monster.alive {
            MUTED
        } else if monster.targeted {
            DANGER
        } else {
            WARNING
        };
        p.circle_filled(pos2(left + 3.0, cy), 3.0, dot_color);

        let hp_galley = p.layout_no_wrap(
            hp_text.clone(),
            FontId::monospace(11.0),
            if monster.alive { TEXT } else { MUTED },
        );
        let hp_x = (rect.right() - 8.0 - hp_galley.size().x).max(left + 12.0);
        p.galley(pos2(hp_x, cy - hp_galley.size().y * 0.5), hp_galley, TEXT);

        let bar_w = 56.0_f32.min((rect.width() * 0.22).max(32.0));
        let bar_x = hp_x - 8.0 - bar_w;
        let show_bar = bar_x > left + 64.0;
        if show_bar {
            let bar_rect = Rect::from_min_size(pos2(bar_x, cy - 3.0), vec2(bar_w, 6.0));
            p.rect_filled(bar_rect, CornerRadius::same(3), PANEL);
            let frac = ratio(monster.hp, monster.hp_max);
            if frac > 0.0 && monster.alive {
                let fill_rect = Rect::from_min_size(bar_rect.min, vec2(bar_w * frac, 6.0));
                p.rect_filled(fill_rect, CornerRadius::same(3), DANGER);
            }
        }

        let name_right = if show_bar { bar_x - 8.0 } else { hp_x - 8.0 };
        let name_w = name_right - (left + 12.0);
        if name_w >= 16.0 {
            let name_galley = egui::WidgetText::from(RichText::new(&label).size(12.0).color(if monster.alive {
                TEXT
            } else {
                MUTED
            }))
            .into_galley(ui, Some(TextWrapMode::Truncate), name_w, egui::TextStyle::Body);
            let elided = name_galley.elided;
            p.galley(pos2(left + 12.0, cy - name_galley.size().y * 0.5), name_galley, TEXT);
            if elided {
                resp = resp.on_hover_text(format!("{label} · {hp_text}"));
            }
        } else {
            resp = resp.on_hover_text(format!("{label} · {hp_text}"));
        }
    }
    resp
}

// -----------------------------------------------------------------------------------------------
// Right Column (Wide): Switched Pane Card (Log | Chat | Drops & Quests | Options)
// -----------------------------------------------------------------------------------------------

fn draw_wide_right_card(
    ui: &mut Ui,
    width: f32,
    height: f32,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let inner_w = (width - 26.0).max(160.0);
            ui.set_width(inner_w);
            ui.set_min_height((height - 22.0).max(100.0));
            ui.spacing_mut().item_spacing = vec2(6.0, 8.0);

            // Match `widgets::chip` height (`target(24.0, 40.0)`) so touch chips are never clipped.
            let link_h = widgets::target(24.0, 40.0);
            let current = draft.active_pane(true);
            let draw_chips = |ui: &mut Ui, draft: &mut CockpitDraft, actions: &mut Vec<QueuedAction>| {
                if widgets::chip(ui, "Log", current == CockpitPane::Log) {
                    draft.wide_pane = CockpitPane::Log;
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                        pane: CockpitPane::Log,
                        layout: CockpitLayout::Wide,
                    })));
                }
                let chat_label = if view.chat.unread > 0 {
                    format!("Chat ({})", view.chat.unread)
                } else {
                    "Chat".to_owned()
                };
                if widgets::chip(ui, &chat_label, current == CockpitPane::Chat) {
                    draft.wide_pane = CockpitPane::Chat;
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                        pane: CockpitPane::Chat,
                        layout: CockpitLayout::Wide,
                    })));
                }
                let vault_count = view.vault.drops.len() + view.vault.quests.iter().filter(|q| q.completable).count();
                let vault_label = if vault_count > 0 {
                    format!("Vault ({vault_count})")
                } else {
                    "Vault".to_owned()
                };
                if widgets::chip(ui, &vault_label, current == CockpitPane::Vault) {
                    draft.wide_pane = CockpitPane::Vault;
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                        pane: CockpitPane::Vault,
                        layout: CockpitLayout::Wide,
                    })));
                }
                if widgets::chip(ui, "Options", current == CockpitPane::Options) {
                    draft.wide_pane = CockpitPane::Options;
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                        pane: CockpitPane::Options,
                        layout: CockpitLayout::Wide,
                    })));
                }
            };

            let active_vault_tab = draft.active_vault_tab(true);
            let draw_links_rtl =
                |ui: &mut Ui,
                 pane: CockpitPane,
                 vault_tab: CockpitVaultTab,
                 open_window: &mut Option<(&'static str, &'static str)>| match pane {
                    CockpitPane::Log => {
                        if widgets::button(ui, "Full logs", Kind::Outline, true, vec2(0.0, link_h), "").clicked() {
                            *open_window = Some(("logs", "Logs"));
                        }
                    }
                    CockpitPane::Vault => match vault_tab {
                        CockpitVaultTab::DropsQuests | CockpitVaultTab::Options => {
                            if widgets::button(ui, "Current Drops", Kind::Outline, true, vec2(0.0, link_h), "")
                                .clicked()
                            {
                                *open_window = Some(("current_drops", "Current Drops"));
                            }
                        }
                        CockpitVaultTab::Bag | CockpitVaultTab::Bank => {
                            if widgets::button(ui, "Loadouts…", Kind::Outline, true, vec2(0.0, link_h), "").clicked()
                            {
                                *open_window = Some(("loadouts", "Loadouts Manager"));
                            }
                        }
                    },
                    CockpitPane::Options => {
                        if widgets::button(ui, "Loadouts…", Kind::Outline, true, vec2(0.0, link_h), "").clicked() {
                            *open_window = Some(("loadouts", "Loadouts Manager"));
                        }
                        if widgets::button(ui, "All options…", Kind::Outline, true, vec2(0.0, link_h), "").clicked() {
                            *open_window = Some(("game_options", "Game Options"));
                        }
                    }
                    _ => {}
                };

            if inner_w >= 540.0 {
                draw_row_right_first(
                    ui,
                    link_h,
                    |ui| draw_links_rtl(ui, current, active_vault_tab, open_window),
                    |ui| draw_chips(ui, draft, actions),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    draw_chips(ui, draft, actions);
                });
                let after = draft.active_pane(true);
                let after_vtab = draft.active_vault_tab(true);
                let mut links: Vec<WrapBtn<'_, (&'static str, &'static str)>> = Vec::new();
                match after {
                    CockpitPane::Log => {
                        links.push(WrapBtn::new("Full logs", Kind::Outline, true, "", ("logs", "Logs")));
                    }
                    CockpitPane::Vault => match after_vtab {
                        CockpitVaultTab::DropsQuests | CockpitVaultTab::Options => {
                            links.push(WrapBtn::new(
                                "Current Drops",
                                Kind::Outline,
                                true,
                                "",
                                ("current_drops", "Current Drops"),
                            ));
                        }
                        CockpitVaultTab::Bag | CockpitVaultTab::Bank => {
                            links.push(WrapBtn::new(
                                "Loadouts…",
                                Kind::Outline,
                                true,
                                "",
                                ("loadouts", "Loadouts Manager"),
                            ));
                        }
                    },
                    CockpitPane::Options => {
                        links.push(WrapBtn::new(
                            "All options…",
                            Kind::Outline,
                            true,
                            "",
                            ("game_options", "Game Options"),
                        ));
                        links.push(WrapBtn::new(
                            "Loadouts…",
                            Kind::Outline,
                            true,
                            "",
                            ("loadouts", "Loadouts Manager"),
                        ));
                    }
                    _ => {}
                }
                if !links.is_empty()
                    && let Some(target) = draw_wrapped_buttons(ui, ui.available_width(), link_h, 6.0, false, &links)
                {
                    *open_window = Some(target);
                }
            }

            // Re-read after chip clicks so the switched pane draws on the exact same frame.
            let active = draft.active_pane(true);
            let pane_h = ui.available_height().max(64.0);
            match active {
                CockpitPane::Log => draw_log_pane(ui, view, pane_h),
                CockpitPane::Chat => draw_chat_pane(ui, view, draft, actions, pane_h),
                CockpitPane::Vault => draw_vault_pane(ui, view, draft, actions, pane_h),
                CockpitPane::Options => draw_options_pane(ui, view, draft, actions, pane_h),
                _ => draw_log_pane(ui, view, pane_h),
            }
        });
}

// -----------------------------------------------------------------------------------------------
// Mode 4: Narrow Desktop In-Game Cockpit (< 860 wide or < 420 tall, >= 280 x 220)
// -----------------------------------------------------------------------------------------------

fn draw_narrow_cockpit(
    ui: &mut Ui,
    rect: Rect,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    open_window: &mut Option<(&'static str, &'static str)>,
) {
    let Some(vitals) = &view.vitals else { return };
    let ultra_short = rect.height() < 340.0;
    let pad = if ultra_short { 4.0 } else { 8.0 };
    let gap = if ultra_short { 4.0 } else { 6.0 };
    let content = rect.shrink(pad);
    if content.width() <= 0.0 || content.height() <= 0.0 {
        return;
    }

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_clip_rect(rect);
            ui.spacing_mut().item_spacing = vec2(6.0, gap);

            // Compact pinned vitals strip. On ultra-short viewports (< 340 px tall, e.g. 280x220)
            // keep only identity + HP/MP bars pinned so the switched pane and Chat composer stay
            // visible inside the viewport; session/script actions remain reachable in Overview.
            let mut header_showed_actions = false;
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, EDGE))
                .corner_radius(CornerRadius::same(RADIUS))
                .inner_margin(Margin::symmetric(10, if ultra_short { 6 } else { 8 }))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

                    let btn_h = widgets::target(26.0, 36.0);
                    if ui.available_width() >= 580.0 {
                        header_showed_actions = true;
                        draw_row_right_first(
                            ui,
                            btn_h,
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if view.can_show_game {
                                    draw_show_game_button(ui, actions, btn_h);
                                }
                                draw_refresh_button(ui, view, actions, btn_h);
                                draw_script_run_buttons_rtl(ui, view, draft, actions, btn_h);
                            },
                            |ui| draw_identity_status_strip(ui, view, 14.0, 0.58, true),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            draw_identity_status_strip(ui, view, 14.0, 0.58, true);
                        });
                        if !ultra_short {
                            header_showed_actions = true;
                            draw_wrapped_header_actions(
                                ui,
                                view,
                                draft,
                                actions,
                                open_window,
                                btn_h,
                                HeaderActions {
                                    primary: true,
                                    session: false,
                                    scripts_loader: false,
                                },
                            );
                        }
                    }

                    draw_header_confirm_and_banners(ui, view, draft, actions, open_window, false);

                    // Compact HP / MP / Target micro-bars.
                    let w = ui.available_width();
                    let has_target = vitals.target.is_some();
                    let bar_cols = if has_target && w >= 460.0 { 3.0 } else { 2.0 };
                    let bar_w = ((w - 8.0 * (bar_cols - 1.0)) / bar_cols).max(80.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let hp_color = hp_bar_color(view.stage, vitals.hp, vitals.hp_max);
                        let hp_val = if view.stage == CockpitStage::Dead || (vitals.hp_max > 0 && vitals.hp <= 0) {
                            "DEAD".to_owned()
                        } else {
                            format_hp_pair(vitals.hp, vitals.hp_max)
                        };
                        draw_vital_bar(ui, bar_w, "HP", vitals.hp, vitals.hp_max, hp_color, &hp_val);

                        let mp_val = format_hp_pair(vitals.mp, vitals.mp_max);
                        draw_vital_bar(ui, bar_w, "MP", vitals.mp, vitals.mp_max, MANA, &mp_val);

                        if has_target
                            && w >= 460.0
                            && let Some(target) = &vitals.target
                        {
                            let tval = format_hp_pair(target.hp, target.hp_max);
                            draw_vital_bar(ui, bar_w, &target.name, target.hp, target.hp_max, DANGER, &tval);
                        }
                    });
                    if !ultra_short
                        && has_target
                        && w < 460.0
                        && let Some(target) = &vitals.target
                    {
                        let tval = format_hp_pair(target.hp, target.hp_max);
                        draw_vital_bar(ui, w, &target.name, target.hp, target.hp_max, DANGER, &tval);
                    }
                });

            // 5-segment switcher: Overview | Combat | Log | Chat | Vault & Opts.
            // Keep on a single horizontally-scrollable row when narrow so it never consumes two
            // rows of a short viewport.
            let current = draft.active_pane(false);
            let chat_label = if view.chat.unread > 0 {
                format!("Chat ({})", view.chat.unread)
            } else {
                "Chat".to_owned()
            };
            let vault_count = view.vault.drops.len() + view.vault.quests.iter().filter(|q| q.completable).count();
            let vault_label = if vault_count > 0 {
                format!("Vault & Opts ({vault_count})")
            } else {
                "Vault & Opts".to_owned()
            };
            let tabs = [
                (CockpitPane::Overview, "Overview".to_owned()),
                (CockpitPane::Combat, "Combat".to_owned()),
                (CockpitPane::Log, "Log".to_owned()),
                (CockpitPane::Chat, chat_label),
                (CockpitPane::Vault, vault_label),
            ];
            ScrollArea::horizontal()
                .id_salt("turu_cockpit_narrow_tabs")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (pane, label) in tabs {
                            if widgets::chip(ui, &label, current == pane) {
                                draft.narrow_pane = pane;
                                actions.push(QueuedAction::plain(HeadlessCockpitAct::SetPane(CockpitPaneReq {
                                    pane,
                                    layout: CockpitLayout::Narrow,
                                })));
                            }
                        }
                    });
                });

            // Re-read after chip clicks so the switched segment draws immediately.
            let active = draft.active_pane(false);
            let body_h = ui.available_height().max(48.0);
            let (body_mx, body_my): (i8, i8) = if ultra_short { (8, 5) } else { (10, 8) };
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, EDGE))
                .corner_radius(CornerRadius::same(RADIUS))
                .inner_margin(Margin::symmetric(body_mx, body_my))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let inner_h = (body_h - 2.0 * f32::from(body_my) - 2.0).max(36.0);
                    ui.set_min_height(inner_h);
                    match active {
                        CockpitPane::Overview => {
                            ScrollArea::vertical()
                                .id_salt("turu_cockpit_narrow_overview")
                                .max_height(inner_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 8.0;
                                    ui.label(RichText::new(format_location(vitals)).size(12.5).color(TEXT));
                                    ui.label(
                                        RichText::new(format_class_and_economy(vitals, view.streamer))
                                            .font(FontId::monospace(11.5))
                                            .color(MUTED),
                                    );
                                    let btn_h = widgets::target(28.0, 38.0);
                                    draw_wrapped_header_actions(
                                        ui,
                                        view,
                                        draft,
                                        actions,
                                        open_window,
                                        btn_h,
                                        HeaderActions {
                                            primary: !header_showed_actions,
                                            session: true,
                                            scripts_loader: true,
                                        },
                                    );
                                    ui.separator();
                                    draw_telemetry_section(ui, view, open_window);
                                    ui.separator();
                                    draw_move_section(ui, view, draft, actions);
                                });
                        }
                        CockpitPane::Combat => {
                            ScrollArea::vertical()
                                .id_salt("turu_cockpit_narrow_combat")
                                .max_height(inner_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    draw_combat_contents_flat(ui, view, actions);
                                });
                        }
                        CockpitPane::Log => {
                            // Match `widgets::chip` height (`target(24.0, 40.0)`) so touch chips are never clipped.
                            let link_h = widgets::target(24.0, 40.0);
                            draw_row_right_first(
                                ui,
                                link_h,
                                |ui| {
                                    if widgets::button(ui, "Full logs", Kind::Outline, true, vec2(0.0, link_h), "")
                                        .clicked()
                                    {
                                        *open_window = Some(("logs", "Logs"));
                                    }
                                },
                                |ui| {
                                    ui.label(RichText::new("Script Log").size(13.0).strong().color(TEXT));
                                },
                            );
                            draw_log_pane(ui, view, (inner_h - link_h - 8.0).max(32.0));
                        }
                        CockpitPane::Chat => draw_chat_pane(ui, view, draft, actions, inner_h),
                        CockpitPane::Vault | CockpitPane::Options => {
                            // 4-way sub-switch inside Narrow Vault & Opts so Bag, Bank, Drops &
                            // Quests, and daily Opts stay 1 tap away without scrolling past long
                            // item lists.
                            draw_vault_sub_switch(ui, view, draft, actions, true);
                            let sub_h = (inner_h - widgets::target(28.0, 44.0) - 8.0)
                                .min(ui.available_height())
                                .max(32.0);
                            let active_sub = draft.active_vault_tab(false);
                            ScrollArea::vertical()
                                .id_salt(("turu_cockpit_narrow_vault_sub", active_sub as u8))
                                .max_height(sub_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width((ui.available_width() - 4.0).max(160.0));
                                    ui.spacing_mut().item_spacing.y = 8.0;
                                    let h = widgets::target(24.0, 34.0);
                                    match active_sub {
                                        CockpitVaultTab::DropsQuests => {
                                            let quick = [WrapBtn::new(
                                                "Current Drops",
                                                Kind::Outline,
                                                true,
                                                "",
                                                ("current_drops", "Current Drops"),
                                            )];
                                            if let Some(target) =
                                                draw_wrapped_buttons(ui, ui.available_width(), h, 6.0, false, &quick)
                                            {
                                                *open_window = Some(target);
                                            }
                                            draw_vault_contents(ui, view, draft, actions);
                                        }
                                        CockpitVaultTab::Bag => {
                                            draw_vault_bag(ui, view, draft, actions);
                                        }
                                        CockpitVaultTab::Bank => {
                                            draw_vault_bank(ui, view, draft, actions);
                                        }
                                        CockpitVaultTab::Options => {
                                            let quick = [
                                                WrapBtn::new(
                                                    "All options…",
                                                    Kind::Outline,
                                                    true,
                                                    "",
                                                    ("game_options", "Game Options"),
                                                ),
                                                WrapBtn::new(
                                                    "Loadouts…",
                                                    Kind::Outline,
                                                    true,
                                                    "",
                                                    ("loadouts", "Loadouts Manager"),
                                                ),
                                            ];
                                            if let Some(target) =
                                                draw_wrapped_buttons(ui, ui.available_width(), h, 6.0, false, &quick)
                                            {
                                                *open_window = Some(target);
                                            }
                                            draw_options_contents(ui, view, draft, actions);
                                        }
                                    }
                                });
                        }
                    }
                });
        },
    );
}

fn draw_combat_contents_flat(ui: &mut Ui, view: &HeadlessCockpitView, actions: &mut Vec<QueuedAction>) {
    let Some(vitals) = &view.vitals else { return };
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    draw_combat_action_row(ui, view, vitals, actions);
    draw_skill_bar(ui, &view.combat.skills, actions);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Cell monsters").size(12.0).strong().color(MUTED));
        widgets::count_badge(ui, view.combat.monsters.len());
    });
    if !view.combat.loaded {
        ui.label(RichText::new("Loading cell monsters…").small().color(MUTED));
    } else if view.combat.monsters.is_empty() {
        ui.label(RichText::new("No monsters in this cell.").small().color(MUTED));
    } else {
        Frame::new()
            .fill(INSET)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.0;
                for monster in &view.combat.monsters {
                    let clicked = ui
                        .push_id(("monster", monster.map_id), |ui| {
                            draw_monster_row(ui, monster).clicked()
                        })
                        .inner;
                    if clicked && monster.alive {
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::AttackMonster {
                            id: monster.map_id,
                        }));
                    }
                }
            });
    }

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Combat
    {
        draw_outcome_line(ui, outcome);
    }
}

// -----------------------------------------------------------------------------------------------
// Shared Panes: Log, Chat, Drops & Quests (Vault), Options & Loadouts
// -----------------------------------------------------------------------------------------------

fn draw_log_pane(ui: &mut Ui, view: &HeadlessCockpitView, height: f32) {
    let margin: i8 = if widgets::grandpa_mode() { 9 } else { 7 };
    let inside = (height - 2.0 * f32::from(margin) - 2.0).max(24.0);
    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut font = egui::TextStyle::Monospace.resolve(ui.style());
            font.size = widgets::log_text_size(font.size);
            if view.logs.is_empty() {
                ui.set_min_height(inside);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "No script log lines yet. Start a script or open Full logs to inspect past runs.",
                        )
                        .color(MUTED),
                    )
                    .wrap(),
                );
                return;
            }
            ScrollArea::vertical()
                .id_salt("turu_cockpit_log_tail")
                .max_height(inside)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for line in &view.logs {
                        let color = if line.is_error { DANGER } else { TEXT };
                        let text = if line.time.is_empty() {
                            line.text.clone()
                        } else {
                            format!("[{}] {}", line.time, line.text)
                        };
                        ui.add(
                            egui::Label::new(RichText::new(text).font(font.clone()).color(color))
                                .wrap()
                                .selectable(true),
                        );
                    }
                });
        });
}

fn draw_chat_pane(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    height: f32,
) {
    if !view.chat.available {
        Frame::new()
            .fill(INSET)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height((height - 26.0).max(32.0));
                ui.add(
                    egui::Label::new(
                        RichText::new("In-game chat is unavailable on this connection until packets are flowing.")
                            .color(MUTED),
                    )
                    .wrap(),
                );
            });
        return;
    }

    let btn_h = widgets::target(if height < 76.0 { 24.0 } else { 28.0 }, 38.0);
    let avail = ui.available_width();
    let is_whisper = draft.chat_channel == "whisper";
    let two_row_composer = is_whisper && avail < 420.0;
    let outcome_h = if view
        .outcome
        .as_ref()
        .is_some_and(|o| o.area == CockpitOutcomeArea::Chat)
    {
        22.0
    } else {
        0.0
    };
    let composer_h = if two_row_composer {
        btn_h * 2.0 + 14.0 + outcome_h
    } else {
        btn_h + 8.0 + outcome_h
    };
    let feed_h = (height - composer_h).max(24.0);
    let feed_margin: i8 = if feed_h < 48.0 { 4 } else { 8 };

    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::same(feed_margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let inside = (feed_h - 2.0 * f32::from(feed_margin) - 2.0).max(14.0);
            if view.chat.lines.is_empty() {
                ui.set_min_height(inside);
                ui.label(RichText::new("No chat messages yet in this session.").color(MUTED));
                return;
            }
            ScrollArea::vertical()
                .id_salt("turu_cockpit_chat_feed")
                .max_height(inside)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for line in &view.chat.lines {
                        draw_chat_line(ui, line);
                    }
                });
        });

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Chat
    {
        draw_outcome_line(ui, outcome);
    }

    // Stable IDs prevent focus / Undo buffer transfer when toggling Whisper on/off.
    let to_id = ui.make_persistent_id("cockpit_chat_to");
    let text_id = ui.make_persistent_id("cockpit_chat_text");
    let chan_w = if avail < 300.0 { 68.0 } else { 82.0 };
    let send_w = if avail < 300.0 { 50.0 } else { 60.0 };

    let draw_channel_dropdown = |ui: &mut Ui, draft: &mut CockpitDraft| {
        let chan_label = channel_display(&draft.chat_channel);
        widgets::dropdown(
            ui,
            "cockpit_chat_channel",
            chan_label,
            vec2(chan_w, btn_h),
            100.0,
            160.0,
            |ui| {
                ui.spacing_mut().interact_size.y = widgets::target(24.0, 40.0);
                for (key, label) in [
                    ("zone", "Zone"),
                    ("party", "Party"),
                    ("guild", "Guild"),
                    ("whisper", "Whisper"),
                ] {
                    if ui.selectable_label(draft.chat_channel == key, label).clicked() {
                        draft.chat_channel = key.to_owned();
                    }
                }
            },
        );
    };

    if two_row_composer {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            draw_channel_dropdown(ui, draft);
            let to_w = (avail - chan_w - 22.0).max(72.0);
            text_box_with_id_sized(ui, to_id, &mut draft.chat_to, "To player", vec2(to_w, btn_h));
        });
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let to_w = if is_whisper && !two_row_composer { 104.0 } else { 0.0 };
        let used_left = if two_row_composer {
            0.0
        } else if is_whisper {
            chan_w + to_w + 28.0
        } else {
            chan_w + 6.0
        };
        if !two_row_composer {
            draw_channel_dropdown(ui, draft);
            if is_whisper {
                text_box_with_id_sized(ui, to_id, &mut draft.chat_to, "To player", vec2(to_w, btn_h));
            }
        }
        let msg_w = (avail - used_left - send_w - 22.0).max(56.0);
        let input_resp = text_box_with_id_sized(
            ui,
            text_id,
            &mut draft.chat_text,
            "Message (/p, /g, /w name…)",
            vec2(msg_w, btn_h),
        );
        let enter_send = input_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let can_send = !draft.chat_text.trim().is_empty() && (!is_whisper || !draft.chat_to.trim().is_empty());
        let send_clicked = widgets::button(
            ui,
            "Send",
            Kind::Primary,
            can_send,
            vec2(send_w, btn_h),
            if is_whisper && draft.chat_to.trim().is_empty() {
                "Enter a whisper recipient"
            } else {
                "Type a message"
            },
        )
        .clicked();
        if send_clicked || (enter_send && can_send) {
            // Send empty channel when Zone is selected so `chat::saying` parses `/p`, `/g`,
            // `/w <name>`, `/z` safely (including invisible leading characters) and defaults plain
            // text to Zone.
            let channel = if draft.chat_channel == "zone" {
                String::new()
            } else {
                draft.chat_channel.clone()
            };
            let to = is_whisper.then(|| draft.chat_to.trim().to_owned());
            actions.push(QueuedAction {
                act: HeadlessCockpitAct::SendChat(CockpitChatReq {
                    channel,
                    to,
                    text: draft.chat_text.clone(),
                }),
                on_ok: OnActOk::ClearChatText,
            });
            input_resp.request_focus();
        }
    });
}

fn draw_chat_line(ui: &mut Ui, line: &CockpitChatLine) {
    let region_color = match line.region.as_str() {
        "party" => MANA,
        "guild" => SUCCESS,
        "whisper" => ACCENT_HOVER,
        _ => MUTED,
    };
    let region_tag = match line.region.as_str() {
        "party" => "Party",
        "guild" => "Guild",
        "whisper" => "Whisper",
        _ => "Zone",
    };
    let sender_label = match &line.to {
        Some(to) if !to.is_empty() => format!("{} -> {to}", line.sender),
        _ => line.sender.clone(),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if !line.time.is_empty() {
            ui.label(RichText::new(&line.time).font(FontId::monospace(11.0)).color(MUTED));
        }
        ui.label(RichText::new(format!("[{region_tag}]")).size(11.0).color(region_color));
        ui.label(
            RichText::new(format!("{sender_label}:"))
                .size(12.0)
                .strong()
                .color(if line.mine { ACCENT_HOVER } else { TEXT }),
        );
        ui.add(egui::Label::new(RichText::new(&line.text).size(12.5).color(TEXT)).selectable(true));
    });
}

fn draw_vault_sub_switch(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    include_options: bool,
) {
    let active = draft.active_vault_tab(!include_options);
    let bag_label = if view.vault.bag_slots > 0 {
        format!("Bag ({}/{})", view.vault.bag_used, view.vault.bag_slots)
    } else {
        "Bag".to_owned()
    };
    let bank_label = if view.vault.bank_loaded && view.vault.bank_slots > 0 {
        format!("Bank ({}/{})", view.vault.bank_used, view.vault.bank_slots)
    } else if !view.vault.bank_loaded {
        "Bank (Not loaded)".to_owned()
    } else {
        "Bank".to_owned()
    };
    let mut tabs = vec![
        (CockpitVaultTab::DropsQuests, "Drops & Quests".to_owned()),
        (CockpitVaultTab::Bag, bag_label),
        (CockpitVaultTab::Bank, bank_label),
    ];
    if include_options {
        tabs.push((CockpitVaultTab::Options, "Opts".to_owned()));
    }
    ScrollArea::horizontal()
        .id_salt(("turu_cockpit_vault_sub", include_options))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (tab, label) in tabs {
                    if widgets::chip(ui, &label, active == tab) {
                        draft.vault_tab = tab;
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::SetVaultTab { tab }));
                    }
                }
            });
        });
}

fn draw_vault_pane(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    height: f32,
) {
    draw_vault_sub_switch(ui, view, draft, actions, false);
    let active = draft.active_vault_tab(true);
    let sub_h = (height - widgets::target(28.0, 44.0) - 8.0)
        .min(ui.available_height())
        .max(48.0);
    ScrollArea::vertical()
        .id_salt(("turu_cockpit_vault", active as u8))
        .max_height(sub_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0).max(160.0));
            ui.spacing_mut().item_spacing.y = 8.0;
            match active {
                CockpitVaultTab::DropsQuests | CockpitVaultTab::Options => {
                    draw_vault_contents(ui, view, draft, actions);
                }
                CockpitVaultTab::Bag => draw_vault_bag(ui, view, draft, actions),
                CockpitVaultTab::Bank => draw_vault_bank(ui, view, draft, actions),
            }
        });
}

fn draw_vault_bag(ui: &mut Ui, view: &HeadlessCockpitView, draft: &mut CockpitDraft, actions: &mut Vec<QueuedAction>) {
    let btn_h = widgets::target(26.0, 36.0);
    #[derive(Clone, Copy)]
    enum BagUtilAct {
        ToggleSave,
        BankAcMisc,
        Refresh,
    }
    let util_btns = [
        WrapBtn::new(
            if draft.save_loadout_open {
                "Close save"
            } else {
                "Save loadout…"
            },
            if draft.save_loadout_open {
                Kind::Normal
            } else {
                Kind::Outline
            },
            true,
            "",
            BagUtilAct::ToggleSave,
        ),
        WrapBtn::new(
            "Bank AC misc",
            Kind::Outline,
            !view.vault.busy,
            "Wait for the current gear action to finish",
            BagUtilAct::BankAcMisc,
        ),
        WrapBtn::new(
            if view.vault.bag_loading {
                "Reading…"
            } else {
                "Refresh"
            },
            Kind::Outline,
            !view.vault.bag_loading,
            "Reading bag…",
            BagUtilAct::Refresh,
        ),
    ];
    if let Some(act) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &util_btns) {
        match act {
            BagUtilAct::ToggleSave => {
                draft.save_loadout_open = !draft.save_loadout_open;
                if draft.save_loadout_open {
                    draft.seen_loadout_save_seq = view.vault.loadout_save_seq;
                    if draft.save_loadout_name.trim().is_empty()
                        && let Some(cls) = &view.options.equipped_class
                    {
                        draft.save_loadout_name = cls.clone();
                    }
                } else {
                    draft.confirm = None;
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::DismissLoadoutOverwrite));
                }
            }
            BagUtilAct::BankAcMisc => {
                if view.options.script_running_name.is_some() {
                    draft.confirm = Some(InlineConfirm::DepositAcMisc { asked: Instant::now() });
                } else {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::DepositAcMisc { stop: false }));
                }
            }
            BagUtilAct::Refresh => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::RefreshVault {
                    container: CockpitVaultContainer::Bag,
                }));
            }
        }
    }

    if let Some(ref c @ InlineConfirm::DepositAcMisc { .. }) = draft.confirm.clone() {
        let script = view
            .options
            .script_running_name
            .as_deref()
            .unwrap_or("the running script");
        match draw_confirm_strip(
            ui,
            DANGER,
            &format!("Stop {script} & bank AC misc items?"),
            "Stop & bank",
            "Cancel",
            c.ready(),
        ) {
            Some(ConfirmChoice::Confirm) => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::DepositAcMisc { stop: true }));
                draft.confirm = None;
            }
            Some(ConfirmChoice::Cancel) => draft.confirm = None,
            None => {}
        }
    }

    if !view.vault.equipped.is_empty() {
        draw_equipped_strip(ui, &view.vault.equipped);
    }

    if draft.save_loadout_open || view.vault.pending_loadout_overwrite.is_some() {
        draw_save_loadout_form(ui, view, draft, actions);
    }

    if let Some(outcome) = &view.outcome
        && matches!(outcome.area, CockpitOutcomeArea::Bag | CockpitOutcomeArea::Loadouts)
    {
        draw_outcome_line(ui, outcome);
    }

    if let Some(err) = &view.vault.bag_error {
        draw_inline_banner(ui, DANGER, err, Some("Retry"), || {
            actions.push(QueuedAction::plain(HeadlessCockpitAct::RefreshVault {
                container: CockpitVaultContainer::Bag,
            }));
        });
    }

    if !view.vault.bag_loaded && view.vault.bag_items.is_empty() {
        let msg = if view.vault.bag_loading {
            "Reading bag…"
        } else {
            "Press Refresh to load bag items."
        };
        ui.label(RichText::new(msg).size(12.0).color(MUTED));
        return;
    }

    draw_vault_item_list(ui, CockpitVaultContainer::Bag, view, draft, actions);
}

fn draw_vault_bank(ui: &mut Ui, view: &HeadlessCockpitView, draft: &mut CockpitDraft, actions: &mut Vec<QueuedAction>) {
    let btn_h = widgets::target(26.0, 36.0);
    let load_label = if view.vault.bank_loading {
        "Loading bank…"
    } else if view.vault.bank_loaded {
        "Reload bank"
    } else {
        "Load bank"
    };
    #[derive(Clone, Copy)]
    enum BankUtilAct {
        LoadBank,
        BankAcMisc,
        Refresh,
    }
    let mut util_btns = vec![
        WrapBtn::new(
            load_label,
            if view.vault.bank_loaded {
                Kind::Outline
            } else {
                Kind::Primary
            },
            !view.vault.busy && !view.vault.bank_loading,
            "Wait for the current bank or gear action to finish",
            BankUtilAct::LoadBank,
        ),
        WrapBtn::new(
            "Bank AC misc",
            Kind::Outline,
            !view.vault.busy,
            "Wait for the current gear action to finish",
            BankUtilAct::BankAcMisc,
        ),
    ];
    if view.vault.bank_loaded {
        util_btns.push(WrapBtn::new(
            "Refresh",
            Kind::Outline,
            !view.vault.bank_loading,
            "Reading bank…",
            BankUtilAct::Refresh,
        ));
    }
    if let Some(act) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &util_btns) {
        match act {
            BankUtilAct::LoadBank => {
                if view.options.script_running_name.is_some() {
                    draft.confirm = Some(InlineConfirm::LoadBank { asked: Instant::now() });
                } else {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::LoadBank { stop: false }));
                }
            }
            BankUtilAct::BankAcMisc => {
                if view.options.script_running_name.is_some() {
                    draft.confirm = Some(InlineConfirm::DepositAcMisc { asked: Instant::now() });
                } else {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::DepositAcMisc { stop: false }));
                }
            }
            BankUtilAct::Refresh => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::RefreshVault {
                    container: CockpitVaultContainer::Bank,
                }));
            }
        }
    }

    if let Some(ref c @ InlineConfirm::LoadBank { .. }) = draft.confirm.clone() {
        let script = view
            .options
            .script_running_name
            .as_deref()
            .unwrap_or("the running script");
        match draw_confirm_strip(
            ui,
            DANGER,
            &format!("Stop {script} & load the bank?"),
            "Stop & load",
            "Cancel",
            c.ready(),
        ) {
            Some(ConfirmChoice::Confirm) => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::LoadBank { stop: true }));
                draft.confirm = None;
            }
            Some(ConfirmChoice::Cancel) => draft.confirm = None,
            None => {}
        }
    }

    if let Some(ref c @ InlineConfirm::DepositAcMisc { .. }) = draft.confirm.clone() {
        let script = view
            .options
            .script_running_name
            .as_deref()
            .unwrap_or("the running script");
        match draw_confirm_strip(
            ui,
            DANGER,
            &format!("Stop {script} & bank AC misc items?"),
            "Stop & bank",
            "Cancel",
            c.ready(),
        ) {
            Some(ConfirmChoice::Confirm) => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::DepositAcMisc { stop: true }));
                draft.confirm = None;
            }
            Some(ConfirmChoice::Cancel) => draft.confirm = None,
            None => {}
        }
    }

    let status_note = if view.vault.bank_loaded {
        let age = view
            .vault
            .bank_as_of_text
            .as_deref()
            .map_or_else(String::new, |t| format!(" · loaded {t}"));
        if view.vault.bank_slots > 0 {
            format!(
                "{}/{} bank slots used{age}",
                format_int(view.vault.bank_used),
                format_int(view.vault.bank_slots)
            )
        } else {
            format!("Bank loaded{age}")
        }
    } else if !view.vault.bank_items.is_empty() || !view.vault.bank_search.is_empty() {
        let age = view
            .vault
            .bank_as_of_text
            .as_deref()
            .map_or_else(String::new, |t| format!(" ({t})"));
        format!(
            "Bank not loaded · showing {} cached wearables{age}. Press Load bank to read everything.",
            view.vault.bank_total
        )
    } else {
        "Bank not loaded. Press Load bank to open and read your bank on demand.".to_owned()
    };
    ui.add(egui::Label::new(RichText::new(status_note).size(11.5).color(MUTED)).wrap());

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Bank
    {
        draw_outcome_line(ui, outcome);
    }

    if let Some(err) = &view.vault.bank_error {
        draw_inline_banner(ui, DANGER, err, Some("Retry"), || {
            actions.push(QueuedAction::plain(HeadlessCockpitAct::RefreshVault {
                container: CockpitVaultContainer::Bank,
            }));
        });
    }

    if !view.vault.bank_loaded && view.vault.bank_items.is_empty() && view.vault.bank_search.is_empty() {
        return;
    }

    draw_vault_item_list(ui, CockpitVaultContainer::Bank, view, draft, actions);
}

fn draw_equipped_strip(ui: &mut Ui, equipped: &[CockpitEquippedSlot]) {
    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            ui.label(RichText::new("Equipped").size(11.0).strong().color(MUTED));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for slot in equipped {
                    let full = if slot.enhancement_label.is_empty() {
                        format!("{}: {}", slot.slot, slot.name)
                    } else {
                        format!("{}: {} · {}", slot.slot, slot.name, slot.enhancement_label)
                    };
                    let compact = if full.chars().count() > 36 {
                        let head: String = full.chars().take(35).collect();
                        format!("{head}…")
                    } else {
                        full.clone()
                    };
                    let text_color = if slot.slot == "Class" { TEXT } else { MUTED };
                    let galley = ui
                        .painter()
                        .layout_no_wrap(compact, FontId::proportional(10.5), text_color);
                    let pill_size = galley.size() + vec2(12.0, 5.0);
                    let (rect, resp) = ui.allocate_exact_size(pill_size, Sense::hover());
                    if ui.is_rect_visible(rect) {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(6),
                            CARD,
                            Stroke::new(1.0, EDGE),
                            StrokeKind::Inside,
                        );
                        ui.painter()
                            .galley(rect.center() - galley.size() * 0.5, galley, text_color);
                    }
                    resp.on_hover_text(full);
                }
            });
        });
}

fn draw_save_loadout_form(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    let btn_h = widgets::target(26.0, 36.0);
    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, ACCENT))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            ui.label(
                RichText::new("Save currently equipped gear as loadout")
                    .size(12.0)
                    .strong()
                    .color(TEXT),
            );

            let name_id = ui.make_persistent_id("cockpit_save_loadout_name");
            let input_w = (ui.available_width() - 16.0).max(120.0);
            let input = text_box_with_id_sized(
                ui,
                name_id,
                &mut draft.save_loadout_name,
                "Loadout name (e.g. Solo, Farm)",
                vec2(input_w, btn_h),
            );
            if draft.save_loadout_name.chars().count() > 64 {
                draft.save_loadout_name = draft.save_loadout_name.chars().take(64).collect();
            }
            let mut form_edited = input.changed();

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                if widgets::chip(
                    ui,
                    "This account",
                    draft.save_loadout_scope == CockpitLoadoutScope::Account,
                ) && draft.save_loadout_scope != CockpitLoadoutScope::Account
                {
                    draft.save_loadout_scope = CockpitLoadoutScope::Account;
                    form_edited = true;
                }
                if widgets::chip(ui, "Army", draft.save_loadout_scope == CockpitLoadoutScope::Army)
                    && draft.save_loadout_scope != CockpitLoadoutScope::Army
                {
                    draft.save_loadout_scope = CockpitLoadoutScope::Army;
                    form_edited = true;
                }
            });

            if form_edited {
                if matches!(draft.confirm, Some(InlineConfirm::OverwriteLoadout { .. })) {
                    draft.confirm = None;
                }
                if view.vault.pending_loadout_overwrite.is_some() {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::DismissLoadoutOverwrite));
                }
            }

            let trimmed = draft.save_loadout_name.trim().to_owned();
            let can_save = !trimmed.is_empty() && !view.vault.saving_loadout;
            let enter_save = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && can_save;

            #[derive(Clone, Copy)]
            enum SaveAct {
                Save,
                Cancel,
            }
            let btns = [
                WrapBtn::new(
                    if view.vault.saving_loadout { "Saving…" } else { "Save" },
                    Kind::Primary,
                    can_save,
                    "Enter a loadout name",
                    SaveAct::Save,
                ),
                WrapBtn::new("Cancel", Kind::Outline, true, "", SaveAct::Cancel),
            ];
            let clicked = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &btns);
            if matches!(clicked, Some(SaveAct::Save)) || enter_save {
                let target_source = match draft.save_loadout_scope {
                    CockpitLoadoutScope::Account => "account",
                    CockpitLoadoutScope::Army => "army",
                };
                let exists_locally = view.options.loadouts_loaded
                    && view.options.loadouts.iter().any(|l| {
                        l.source.eq_ignore_ascii_case(target_source) && l.name.trim().eq_ignore_ascii_case(&trimmed)
                    });
                if exists_locally {
                    draft.confirm = Some(InlineConfirm::OverwriteLoadout {
                        name: trimmed.clone(),
                        scope: draft.save_loadout_scope,
                        asked: Instant::now(),
                    });
                } else {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::SaveLoadout(
                        CockpitSaveLoadoutReq {
                            name: trimmed.clone(),
                            scope: draft.save_loadout_scope,
                            replace: false,
                        },
                    )));
                }
            } else if matches!(clicked, Some(SaveAct::Cancel)) {
                draft.save_loadout_open = false;
                draft.confirm = None;
                actions.push(QueuedAction::plain(HeadlessCockpitAct::DismissLoadoutOverwrite));
            }

            // Inline overwrite confirmation (either proactive local check or authoritative server
            // response, shown only when it still matches the current draft name and scope).
            let matching_server_ow = view.vault.pending_loadout_overwrite.as_ref().filter(|ow| {
                !draft.save_loadout_open
                    || (ow.name.trim().eq_ignore_ascii_case(&trimmed) && ow.scope == draft.save_loadout_scope)
            });
            if let Some(ow) = matching_server_ow {
                let scope_text = if ow.scope == CockpitLoadoutScope::Army {
                    "Army"
                } else {
                    "this account"
                };
                let ready = draft
                    .pending_overwrite_seen
                    .as_ref()
                    .is_some_and(|(_, _, asked)| asked.elapsed() >= CONFIRM_GUARD);
                if !ready {
                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                }
                match draw_confirm_strip(
                    ui,
                    WARNING,
                    &format!("Replace existing \"{}\" in {scope_text}?", ow.name),
                    "Replace",
                    "Cancel",
                    ready,
                ) {
                    Some(ConfirmChoice::Confirm) => {
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::SaveLoadout(
                            CockpitSaveLoadoutReq {
                                name: ow.name.clone(),
                                scope: ow.scope,
                                replace: true,
                            },
                        )));
                        draft.confirm = None;
                    }
                    Some(ConfirmChoice::Cancel) => {
                        draft.confirm = None;
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::DismissLoadoutOverwrite));
                    }
                    None => {}
                }
            } else if let Some(InlineConfirm::OverwriteLoadout { name, scope, asked }) = draft.confirm.clone() {
                let scope_text = if scope == CockpitLoadoutScope::Army {
                    "Army"
                } else {
                    "this account"
                };
                match draw_confirm_strip(
                    ui,
                    WARNING,
                    &format!("Replace existing \"{name}\" in {scope_text}?"),
                    "Replace",
                    "Cancel",
                    asked.elapsed() >= CONFIRM_GUARD,
                ) {
                    Some(ConfirmChoice::Confirm) => {
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::SaveLoadout(
                            CockpitSaveLoadoutReq {
                                name,
                                scope,
                                replace: true,
                            },
                        )));
                        draft.confirm = None;
                    }
                    Some(ConfirmChoice::Cancel) => draft.confirm = None,
                    None => {}
                }
            }
        });
}

fn vault_item_matches_search(item: &CockpitVaultItem, q_lower: &str) -> bool {
    if q_lower.is_empty() {
        return true;
    }
    if item.name.to_lowercase().contains(q_lower)
        || item.category.to_lowercase().contains(q_lower)
        || item.enhancement.to_lowercase().contains(q_lower)
        || item.enhancement_label.to_lowercase().contains(q_lower)
    {
        return true;
    }
    q_lower.parse::<i64>().is_ok_and(|id| id == item.id)
}

fn draw_vault_item_list(
    ui: &mut Ui,
    container: CockpitVaultContainer,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    let btn_h = widgets::target(26.0, 36.0);
    let (items, total, server_search, categories) = match container {
        CockpitVaultContainer::Bag => (
            view.vault.bag_items.as_slice(),
            view.vault.bag_total as usize,
            view.vault.bag_search.as_str(),
            VaultCategory::BAG_ALL.as_slice(),
        ),
        CockpitVaultContainer::Bank => (
            view.vault.bank_items.as_slice(),
            view.vault.bank_total as usize,
            view.vault.bank_search.as_str(),
            if view.vault.bank_loaded {
                VaultCategory::BANK_ALL.as_slice()
            } else {
                VaultCategory::BANK_PREVIEW.as_slice()
            },
        ),
    };
    let server_fallback = total > items.len() || !server_search.is_empty();

    let (search_buf, cat_sel) = match container {
        CockpitVaultContainer::Bag => (&mut draft.bag_search, &mut draft.bag_category),
        CockpitVaultContainer::Bank => (&mut draft.bank_search, &mut draft.bank_category),
    };

    let search_id = ui.make_persistent_id(("cockpit_vault_search", container as u8));
    let avail = ui.available_width();
    let show_clear = !search_buf.is_empty() || !server_search.is_empty();
    let wrap_actions = (server_fallback || show_clear) && (avail < 360.0 || btn_h > 30.0);

    let mut trigger_server_search = false;
    if wrap_actions {
        let box_w = (avail - 8.0).max(120.0);
        let resp = text_box_with_id_sized(
            ui,
            search_id,
            search_buf,
            "Search name, ID, or enhancement…",
            vec2(box_w, btn_h),
        );
        if search_buf.chars().count() > 128 {
            *search_buf = search_buf.chars().take(128).collect();
        }
        if server_fallback && resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            trigger_server_search = true;
        }
        #[derive(Clone, Copy)]
        enum SearchAct {
            Search,
            Clear,
        }
        let mut btns: Vec<WrapBtn<'static, SearchAct>> = Vec::new();
        if server_fallback {
            btns.push(WrapBtn::new("Search", Kind::Outline, true, "", SearchAct::Search));
        }
        if show_clear {
            btns.push(WrapBtn::new("Clear", Kind::Outline, true, "", SearchAct::Clear));
        }
        match draw_wrapped_buttons(ui, avail, btn_h, 6.0, false, &btns) {
            Some(SearchAct::Search) => trigger_server_search = true,
            Some(SearchAct::Clear) => {
                search_buf.clear();
                if !server_search.is_empty() {
                    trigger_server_search = true;
                }
            }
            None => {}
        }
    } else {
        let approx_actions = if server_fallback { 72.0 } else { 0.0 } + if show_clear { 62.0 } else { 0.0 };
        let box_w = (avail - approx_actions - 16.0).max(120.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let resp = text_box_with_id_sized(
                ui,
                search_id,
                search_buf,
                "Search name, ID, or enhancement…",
                vec2(box_w, btn_h),
            );
            if search_buf.chars().count() > 128 {
                *search_buf = search_buf.chars().take(128).collect();
            }
            if server_fallback && resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                trigger_server_search = true;
            }
            if server_fallback && widgets::button(ui, "Search", Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                trigger_server_search = true;
            }
            if show_clear && widgets::button(ui, "Clear", Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                search_buf.clear();
                if !server_search.is_empty() {
                    trigger_server_search = true;
                }
            }
        });
    }
    if trigger_server_search {
        actions.push(QueuedAction::plain(HeadlessCockpitAct::SetVaultSearch(
            CockpitVaultSearchReq {
                container,
                query: search_buf.trim().to_owned(),
            },
        )));
    }

    // Category filter chips.
    ScrollArea::horizontal()
        .id_salt(("cockpit_vault_cats", container as u8))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for &cat in categories {
                    if widgets::chip(ui, cat.label(), *cat_sel == cat) {
                        *cat_sel = cat;
                    }
                }
            });
        });

    let q_lower = search_buf.trim().to_lowercase();
    let cat_active = *cat_sel;
    let filtered: Vec<&CockpitVaultItem> = items
        .iter()
        .filter(|item| cat_active.matches(item) && vault_item_matches_search(item, &q_lower))
        .collect();

    if total > items.len() {
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "Showing {} of {} items · press Search to query full {}",
                    items.len(),
                    format_int(total as i64),
                    if container == CockpitVaultContainer::Bank {
                        "bank"
                    } else {
                        "bag"
                    }
                ))
                .size(11.0)
                .color(WARNING),
            )
            .wrap(),
        );
    } else if !server_search.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{} matches for \"{}\" on server",
                    format_int(total as i64),
                    server_search
                ))
                .size(11.0)
                .color(MUTED),
            )
            .wrap(),
        );
    }

    if filtered.is_empty() {
        let msg = if items.is_empty() {
            if !server_search.is_empty() {
                format!("No items matched \"{server_search}\".")
            } else if container == CockpitVaultContainer::Bank {
                "Your bank is empty.".to_owned()
            } else {
                "Your bag is empty.".to_owned()
            }
        } else {
            "No items match the current search or category filter.".to_owned()
        };
        ui.label(RichText::new(msg).size(12.0).color(MUTED));
        return;
    }

    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            for (idx, item) in filtered.into_iter().enumerate() {
                ui.push_id(("vault_item", container as u8, item.id, idx), |ui| {
                    draw_vault_item_row(ui, container, item, view, draft, actions, btn_h);
                });
            }
        });
}

fn draw_vault_item_row(
    ui: &mut Ui,
    container: CockpitVaultContainer,
    item: &CockpitVaultItem,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    btn_h: f32,
) {
    let busy = view.vault.busy;
    let is_bag = container == CockpitVaultContainer::Bag;
    let can_equip = !item.slot.is_empty() && !item.equipped;
    let move_label = if is_bag { "To Bank" } else { "To Bag" };
    let move_enabled = !busy && (!is_bag || item.bankable);
    let move_reason = if busy {
        "Wait for the current gear action to finish"
    } else if is_bag && !item.bankable {
        item.bank_disabled_reason.as_str()
    } else {
        ""
    };
    let stack_text = if item.max_stack > 1 {
        format!("{}/{}", format_int(item.quantity), format_int(item.max_stack))
    } else if item.quantity > 1 {
        format!("×{}", format_int(item.quantity))
    } else {
        String::new()
    };

    let draw_meta = |ui: &mut Ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 2.0);
            if !item.category.is_empty() {
                ui.label(RichText::new(&item.category).size(11.0).color(MUTED));
            }
            if !item.enhancement_label.is_empty() {
                draw_pill(ui, &item.enhancement_label, CARD, ACCENT, ACCENT_HOVER, 10.0);
            }
            if !stack_text.is_empty() {
                ui.label(RichText::new(&stack_text).font(FontId::monospace(10.5)).color(MUTED));
            }
            if item.ac {
                draw_pill(ui, "AC", CARD, WARNING, WARNING, 10.0);
            }
            if item.member {
                draw_pill(ui, "Member", CARD, EDGE, MUTED, 10.0);
            }
            if item.equipped {
                draw_pill(ui, "Equipped", CARD, SUCCESS, SUCCESS, 10.0);
            }
        });
    };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let stack_buttons = ui.available_width() < 340.0;
        if stack_buttons {
            ui.add(
                egui::Label::new(RichText::new(&item.name).size(12.5).color(TEXT)).wrap_mode(TextWrapMode::Truncate),
            )
            .on_hover_text(&item.name);
            draw_meta(ui);
            #[derive(Clone, Copy, PartialEq, Eq)]
            enum RowAct {
                Equip,
                Move,
            }
            let mut row_btns = Vec::new();
            if can_equip {
                row_btns.push(WrapBtn::new(
                    "Equip",
                    Kind::Normal,
                    !busy,
                    "Wait for the current gear action to finish",
                    RowAct::Equip,
                ));
            }
            row_btns.push(WrapBtn::new(
                move_label,
                Kind::Outline,
                move_enabled,
                move_reason,
                RowAct::Move,
            ));
            if let Some(act) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &row_btns) {
                trigger_vault_row_action(act == RowAct::Equip, container, item, view, draft, actions);
            }
        } else {
            draw_row_right_first(
                ui,
                btn_h,
                |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if widgets::button(
                        ui,
                        move_label,
                        Kind::Outline,
                        move_enabled,
                        vec2(0.0, btn_h),
                        move_reason,
                    )
                    .clicked()
                    {
                        trigger_vault_row_action(false, container, item, view, draft, actions);
                    }
                    if can_equip
                        && widgets::button(
                            ui,
                            "Equip",
                            Kind::Normal,
                            !busy,
                            vec2(0.0, btn_h),
                            "Wait for the current gear action to finish",
                        )
                        .clicked()
                    {
                        trigger_vault_row_action(true, container, item, view, draft, actions);
                    }
                },
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&item.name).size(12.5).color(TEXT))
                            .wrap_mode(TextWrapMode::Truncate),
                    )
                    .on_hover_text(&item.name);
                },
            );
            draw_meta(ui);
        }

        // Inline running-script danger confirmation strips for this item row.
        if let Some(InlineConfirm::EquipItem {
            container: c_container,
            id,
            name,
            asked,
        }) = draft.confirm.clone()
            && c_container == container
            && id == item.id
        {
            let script = view
                .options
                .script_running_name
                .as_deref()
                .unwrap_or("the running script");
            match draw_confirm_strip(
                ui,
                DANGER,
                &format!("Stop {script} & equip \"{name}\"?"),
                "Stop & equip",
                "Cancel",
                asked.elapsed() >= CONFIRM_GUARD,
            ) {
                Some(ConfirmChoice::Confirm) => {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::EquipItem(
                        CockpitVaultItemReq {
                            container,
                            id,
                            name,
                            stop: true,
                        },
                    )));
                    draft.confirm = None;
                }
                Some(ConfirmChoice::Cancel) => draft.confirm = None,
                None => {}
            }
        }

        if let Some(InlineConfirm::MoveItem {
            to_bank,
            id,
            name,
            asked,
        }) = draft.confirm.clone()
            && to_bank == is_bag
            && id == item.id
        {
            let script = view
                .options
                .script_running_name
                .as_deref()
                .unwrap_or("the running script");
            let (verb, btn) = if to_bank {
                ("bank", "Stop & bank")
            } else {
                ("withdraw", "Stop & withdraw")
            };
            match draw_confirm_strip(
                ui,
                DANGER,
                &format!("Stop {script} & {verb} \"{name}\"?"),
                btn,
                "Cancel",
                asked.elapsed() >= CONFIRM_GUARD,
            ) {
                Some(ConfirmChoice::Confirm) => {
                    let req = CockpitVaultItemReq {
                        container,
                        id,
                        name,
                        stop: true,
                    };
                    actions.push(QueuedAction::plain(if to_bank {
                        HeadlessCockpitAct::MoveItemToBank(req)
                    } else {
                        HeadlessCockpitAct::MoveItemToBag(req)
                    }));
                    draft.confirm = None;
                }
                Some(ConfirmChoice::Cancel) => draft.confirm = None,
                None => {}
            }
        }
    });
}

fn trigger_vault_row_action(
    is_equip: bool,
    container: CockpitVaultContainer,
    item: &CockpitVaultItem,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    if view.options.script_running_name.is_some() {
        draft.confirm = Some(if is_equip {
            InlineConfirm::EquipItem {
                container,
                id: item.id,
                name: item.name.clone(),
                asked: Instant::now(),
            }
        } else {
            InlineConfirm::MoveItem {
                to_bank: container == CockpitVaultContainer::Bag,
                id: item.id,
                name: item.name.clone(),
                asked: Instant::now(),
            }
        });
        return;
    }
    let req = CockpitVaultItemReq {
        container,
        id: item.id,
        name: item.name.clone(),
        stop: false,
    };
    actions.push(QueuedAction::plain(if is_equip {
        HeadlessCockpitAct::EquipItem(req)
    } else if container == CockpitVaultContainer::Bag {
        HeadlessCockpitAct::MoveItemToBank(req)
    } else {
        HeadlessCockpitAct::MoveItemToBag(req)
    }));
}

fn draw_vault_contents(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    let btn_h = widgets::target(26.0, 36.0);
    let has_drops = !view.vault.drops.is_empty();
    if ui.available_width() >= 310.0 {
        draw_row_right_first(
            ui,
            btn_h,
            |ui| {
                if widgets::button(
                    ui,
                    "Reject all",
                    Kind::Outline,
                    has_drops,
                    vec2(0.0, btn_h),
                    "No pending drops",
                )
                .clicked()
                {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::RejectAllDrops));
                }
                if widgets::button(
                    ui,
                    "Pick up all",
                    Kind::Primary,
                    has_drops,
                    vec2(0.0, btn_h),
                    "No pending drops",
                )
                .clicked()
                {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::PickupAllDrops));
                }
            },
            |ui| {
                ui.label(RichText::new("Pending Drops").size(13.0).strong().color(TEXT));
                widgets::count_badge(ui, view.vault.drops.len());
            },
        );
    } else {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Pending Drops").size(13.0).strong().color(TEXT));
            widgets::count_badge(ui, view.vault.drops.len());
        });
        #[derive(Clone, Copy)]
        enum DropBulkAct {
            PickupAll,
            RejectAll,
        }
        let drop_btns = [
            WrapBtn::new(
                "Pick up all",
                Kind::Primary,
                has_drops,
                "No pending drops",
                DropBulkAct::PickupAll,
            ),
            WrapBtn::new(
                "Reject all",
                Kind::Outline,
                has_drops,
                "No pending drops",
                DropBulkAct::RejectAll,
            ),
        ];
        if let Some(act) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &drop_btns) {
            actions.push(QueuedAction::plain(match act {
                DropBulkAct::PickupAll => HeadlessCockpitAct::PickupAllDrops,
                DropBulkAct::RejectAll => HeadlessCockpitAct::RejectAllDrops,
            }));
        }
    }

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Drops
    {
        draw_outcome_line(ui, outcome);
    }

    if view.vault.drops.is_empty() {
        ui.label(RichText::new("No pending drops.").size(12.0).color(MUTED));
    } else {
        Frame::new()
            .fill(INSET)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                for drop in &view.vault.drops {
                    ui.push_id(("drop", drop.id), |ui| {
                        draw_row_right_first(
                            ui,
                            btn_h,
                            |ui| {
                                if widgets::button(ui, "Pick up", Kind::Normal, true, vec2(0.0, btn_h), "").clicked() {
                                    actions.push(QueuedAction::plain(HeadlessCockpitAct::PickupDrop { id: drop.id }));
                                }
                            },
                            |ui| {
                                if drop.coins {
                                    draw_pill(ui, "AC", CARD, WARNING, WARNING, 10.0);
                                }
                                if drop.refused {
                                    draw_pill(ui, "Refused", CARD, EDGE, MUTED, 10.0);
                                }
                                let name = if drop.quantity > 1 {
                                    format!("{} ×{}", drop.name, drop.quantity)
                                } else {
                                    drop.name.clone()
                                };
                                ui.add(
                                    egui::Label::new(RichText::new(&name).size(12.5).color(TEXT))
                                        .wrap_mode(TextWrapMode::Truncate),
                                )
                                .on_hover_text(&name);
                            },
                        );
                    });
                }
            });
    }

    ui.separator();

    ui.horizontal(|ui| {
        ui.label(RichText::new("Active Quests").size(13.0).strong().color(TEXT));
        widgets::count_badge(ui, view.vault.quests.len());
    });

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Quests
    {
        draw_outcome_line(ui, outcome);
    }

    if !view.vault.quests_loaded {
        ui.label(RichText::new("Loading active quests…").size(12.0).color(MUTED));
    } else if view.vault.quests.is_empty() {
        ui.label(RichText::new("No active quests.").size(12.0).color(MUTED));
    } else {
        Frame::new()
            .fill(INSET)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                for quest in &view.vault.quests {
                    ui.push_id(("quest", quest.id), |ui| {
                        draw_quest_row(ui, quest, draft, actions, btn_h);
                    });
                }
            });
    }
}

fn draw_quest_row(
    ui: &mut Ui,
    quest: &CockpitQuest,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    btn_h: f32,
) {
    let title = format!("{} (#{})", quest.name, quest.id);
    let chosen = if quest.completable && quest.rewards.len() > 1 {
        let entry = draft
            .quest_rewards
            .entry(quest.id)
            .or_insert_with(|| quest.rewards[0].id);
        if !quest.rewards.iter().any(|r| r.id == *entry) {
            *entry = quest.rewards[0].id;
        }
        Some(*entry)
    } else {
        None
    };

    let draw_title = |ui: &mut Ui| {
        ui.add(egui::Label::new(RichText::new(&title).size(12.5).color(TEXT)).wrap_mode(TextWrapMode::Truncate))
            .on_hover_text(&title);
    };

    let draw_progress_subline = |ui: &mut Ui| {
        if !quest.progress.is_empty() {
            let color = if quest.completable { SUCCESS } else { MUTED };
            ui.add(
                egui::Label::new(
                    RichText::new(&quest.progress)
                        .font(FontId::monospace(11.0))
                        .color(color),
                )
                .wrap(),
            );
        }
    };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if !quest.completable {
            ui.horizontal(draw_title);
            draw_progress_subline(ui);
            return;
        }

        let needs_stack = quest.rewards.len() > 1 && ui.available_width() < 360.0;
        if needs_stack {
            ui.horizontal(draw_title);
            draw_progress_subline(ui);
            ui.horizontal(|ui| {
                if let Some(picked_id) = chosen {
                    draw_quest_reward_dropdown(ui, quest, picked_id, draft, btn_h);
                }
                if widgets::button(ui, "Turn in", Kind::Primary, true, vec2(0.0, btn_h), "").clicked() {
                    actions.push(QueuedAction::plain(HeadlessCockpitAct::CompleteQuest(
                        CockpitQuestCompleteReq {
                            id: quest.id,
                            reward: chosen,
                        },
                    )));
                }
            });
        } else {
            draw_row_right_first(
                ui,
                btn_h,
                |ui| {
                    if widgets::button(ui, "Turn in", Kind::Primary, true, vec2(0.0, btn_h), "").clicked() {
                        actions.push(QueuedAction::plain(HeadlessCockpitAct::CompleteQuest(
                            CockpitQuestCompleteReq {
                                id: quest.id,
                                reward: chosen,
                            },
                        )));
                    }
                    if let Some(picked_id) = chosen {
                        draw_quest_reward_dropdown(ui, quest, picked_id, draft, btn_h);
                    }
                },
                draw_title,
            );
            draw_progress_subline(ui);
        }
    });
}

fn draw_quest_reward_dropdown(ui: &mut Ui, quest: &CockpitQuest, picked_id: i64, draft: &mut CockpitDraft, btn_h: f32) {
    let picked_name = quest
        .rewards
        .iter()
        .find(|r| r.id == picked_id)
        .map_or("Reward", |r| r.name.as_str());
    widgets::dropdown(
        ui,
        &format!("cockpit_quest_reward_{}", quest.id),
        picked_name,
        vec2(124.0, btn_h),
        160.0,
        180.0,
        |ui| {
            ui.spacing_mut().interact_size.y = widgets::target(24.0, 40.0);
            for reward in &quest.rewards {
                ui.push_id(("reward", reward.id), |ui| {
                    if ui.selectable_label(picked_id == reward.id, &reward.name).clicked() {
                        draft.quest_rewards.insert(quest.id, reward.id);
                    }
                });
            }
        },
    );
}

fn draw_options_pane(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
    height: f32,
) {
    ScrollArea::vertical()
        .id_salt("turu_cockpit_options")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0).max(160.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            draw_options_contents(ui, view, draft, actions);
        });
}

fn draw_options_contents(
    ui: &mut Ui,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    ui.label(RichText::new("Daily Game Options").size(13.0).strong().color(TEXT));

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Options
    {
        draw_outcome_line(ui, outcome);
    }

    Frame::new()
        .fill(INSET)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            for toggle in &view.options.toggles {
                ui.push_id(("opt", toggle.key.as_str()), |ui| {
                    draw_option_toggle_row(ui, toggle, view, draft, actions);
                });
            }
        });

    ui.separator();

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Class & Loadouts").size(13.0).strong().color(TEXT));
        if let Some(class) = &view.options.equipped_class {
            draw_pill(ui, class, INSET, EDGE, TEXT, 11.0);
        }
        let save_h = widgets::target(22.0, 34.0);
        if widgets::button(
            ui,
            if draft.save_loadout_open {
                "Close save"
            } else {
                "Save loadout…"
            },
            Kind::Outline,
            true,
            vec2(0.0, save_h),
            "",
        )
        .clicked()
        {
            draft.save_loadout_open = !draft.save_loadout_open;
            if draft.save_loadout_open {
                draft.seen_loadout_save_seq = view.vault.loadout_save_seq;
                if draft.save_loadout_name.trim().is_empty()
                    && let Some(cls) = &view.options.equipped_class
                {
                    draft.save_loadout_name = cls.clone();
                }
            } else {
                draft.confirm = None;
                actions.push(QueuedAction::plain(HeadlessCockpitAct::DismissLoadoutOverwrite));
            }
        }
    });

    if draft.save_loadout_open || view.vault.pending_loadout_overwrite.is_some() {
        draw_save_loadout_form(ui, view, draft, actions);
    }

    if let Some(outcome) = &view.outcome
        && outcome.area == CockpitOutcomeArea::Loadouts
    {
        draw_outcome_line(ui, outcome);
    }

    if !view.options.loadouts_loaded {
        ui.label(RichText::new("Loading saved loadouts…").size(12.0).color(MUTED));
    } else if view.options.loadouts.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "No saved loadouts for this character. Use Save loadout… or open Loadouts Manager to save your current gear.",
                )
                .size(12.0)
                .color(MUTED),
            )
            .wrap(),
        );
    } else {
        let btn_h = widgets::target(26.0, 36.0);
        Frame::new()
            .fill(INSET)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                let gear_busy = view.options.equipping || view.vault.busy;
                for loadout in &view.options.loadouts {
                    ui.push_id(("loadout", loadout.id.as_str()), |ui| {
                        draw_row_right_first(
                            ui,
                            btn_h,
                            |ui| {
                                let label = if view.options.equipping {
                                    "Equipping…"
                                } else {
                                    "Equip"
                                };
                                if widgets::button(
                                    ui,
                                    label,
                                    Kind::Normal,
                                    !gear_busy,
                                    vec2(0.0, btn_h),
                                    "Wait for the current gear action to finish",
                                )
                                .clicked()
                                {
                                    if view.options.script_running_name.is_some() {
                                        draft.confirm = Some(InlineConfirm::EquipLoadout {
                                            id: loadout.id.clone(),
                                            name: loadout.name.clone(),
                                            asked: Instant::now(),
                                        });
                                    } else {
                                        actions.push(QueuedAction::plain(HeadlessCockpitAct::EquipLoadout(
                                            CockpitEquipReq {
                                                id: loadout.id.clone(),
                                                stop: false,
                                            },
                                        )));
                                    }
                                }
                            },
                            |ui| {
                                if !loadout.source.is_empty() {
                                    draw_pill(ui, &loadout.source, CARD, EDGE, MUTED, 10.0);
                                }
                                if loadout.worn {
                                    draw_pill(ui, "Worn", CARD, SUCCESS, SUCCESS, 10.0);
                                }
                                if loadout.missing_count > 0 {
                                    draw_pill(
                                        ui,
                                        &format!("{} missing", loadout.missing_count),
                                        CARD,
                                        WARNING,
                                        WARNING,
                                        10.0,
                                    );
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(&loadout.name).size(12.5).color(TEXT))
                                        .wrap_mode(TextWrapMode::Truncate),
                                )
                                .on_hover_text(&loadout.name);
                            },
                        );

                        if let Some(InlineConfirm::EquipLoadout { id, name, asked }) = draft.confirm.clone()
                            && id == loadout.id
                        {
                            let script = view
                                .options
                                .script_running_name
                                .as_deref()
                                .unwrap_or("the running script");
                            match draw_confirm_strip(
                                ui,
                                WARNING,
                                &format!("Stop {script} & equip \"{name}\"?"),
                                "Stop & equip",
                                "Cancel",
                                asked.elapsed() >= CONFIRM_GUARD,
                            ) {
                                Some(ConfirmChoice::Confirm) => {
                                    actions.push(QueuedAction::plain(HeadlessCockpitAct::EquipLoadout(
                                        CockpitEquipReq {
                                            id: id.clone(),
                                            stop: true,
                                        },
                                    )));
                                    draft.confirm = None;
                                }
                                Some(ConfirmChoice::Cancel) => draft.confirm = None,
                                None => {}
                            }
                        }
                    });
                }
            });
    }
}

fn draw_option_toggle_row(
    ui: &mut Ui,
    toggle: &CockpitOption,
    view: &HeadlessCockpitView,
    draft: &mut CockpitDraft,
    actions: &mut Vec<QueuedAction>,
) {
    let mut on = toggle.on;
    let mut toggled = false;
    widgets::setting_row(
        ui,
        |ui| {
            ui.label(RichText::new(&toggle.label).size(12.5).color(TEXT));
        },
        &toggle.description,
        48.0,
        |ui| {
            if widgets::switch(ui, &mut on).changed() {
                toggled = true;
            }
        },
    );
    if toggled {
        if toggle.warn_off && !on {
            draft.confirm = Some(InlineConfirm::PublicRoomsOff { asked: Instant::now() });
        } else {
            if toggle.warn_off && on {
                draft.confirm = None;
            }
            actions.push(QueuedAction::plain(HeadlessCockpitAct::SetOption(CockpitOptionReq {
                key: toggle.key.clone(),
                on,
                confirmed: false,
            })));
        }
    }

    if toggle.warn_off
        && let Some(ref c @ InlineConfirm::PublicRoomsOff { .. }) = draft.confirm.clone()
    {
        let w = &view.options.public_rooms_warning;
        match draw_confirm_strip(
            ui,
            DANGER,
            &format!("{}: {}", w.title, w.text),
            &w.confirm,
            &w.cancel,
            c.ready(),
        ) {
            Some(ConfirmChoice::Confirm) => {
                actions.push(QueuedAction::plain(HeadlessCockpitAct::SetOption(CockpitOptionReq {
                    key: toggle.key.clone(),
                    on: false,
                    confirmed: true,
                })));
                draft.confirm = None;
            }
            Some(ConfirmChoice::Cancel) => draft.confirm = None,
            None => {}
        }
    }
}

// -----------------------------------------------------------------------------------------------
// Visual Primitives & Helpers
// -----------------------------------------------------------------------------------------------

/// Descriptor for one button in [`draw_wrapped_buttons`].
struct WrapBtn<'a, T: Copy> {
    label: &'a str,
    kind: Kind,
    enabled: bool,
    disabled_tooltip: &'a str,
    hover_text: Option<String>,
    min_width: f32,
    #[cfg(test)]
    record_show_game: bool,
    value: T,
}

impl<'a, T: Copy> WrapBtn<'a, T> {
    fn new(label: &'a str, kind: Kind, enabled: bool, disabled_tooltip: &'a str, value: T) -> Self {
        Self {
            label,
            kind,
            enabled,
            disabled_tooltip,
            hover_text: None,
            min_width: 0.0,
            #[cfg(test)]
            record_show_game: false,
            value,
        }
    }

    fn hover(mut self, text: impl Into<String>) -> Self {
        self.hover_text = Some(text.into());
        self
    }

    fn min_w(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }

    fn show_game(mut self) -> Self {
        #[cfg(test)]
        {
            self.record_show_game = true;
        }
        let _ = &mut self;
        self
    }
}

/// Measures `widgets::button` widths up front and splits them into explicit `ui.horizontal` rows
/// strictly inside `max_w`. Needed because `widgets::button` uses an internal `ui.scope`, which
/// egui's `horizontal_wrapped` does not pre-measure before placing.
fn draw_wrapped_buttons<T: Copy>(
    ui: &mut Ui,
    max_w: f32,
    btn_h: f32,
    gap: f32,
    centered: bool,
    buttons: &[WrapBtn<'_, T>],
) -> Option<T> {
    if buttons.is_empty() {
        return None;
    }
    let avail = max_w.max(40.0);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let pad_x = ui.spacing().button_padding.x * 2.0 + 4.0;
    let widths: Vec<f32> = buttons
        .iter()
        .map(|b| {
            let tw = ui.fonts_mut(|f| f.layout_no_wrap(b.label.to_owned(), font.clone(), TEXT).size().x);
            (tw + pad_x).max(b.min_width).min(avail)
        })
        .collect();

    let mut clicked = None;
    let mut idx = 0;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = gap;
        while idx < buttons.len() {
            let mut end = idx + 1;
            let mut row_w = widths[idx];
            while end < buttons.len() && row_w + gap + widths[end] <= avail {
                row_w += gap + widths[end];
                end += 1;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if centered {
                    let lead = ((ui.available_width() - row_w) * 0.5 - gap).max(0.0);
                    if lead > 0.0 {
                        ui.add_space(lead);
                    }
                }
                for i in idx..end {
                    let b = &buttons[i];
                    let resp = widgets::button(
                        ui,
                        b.label,
                        b.kind,
                        b.enabled,
                        vec2(widths[i], btn_h),
                        b.disabled_tooltip,
                    );
                    #[cfg(test)]
                    if b.record_show_game {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(Id::new(SHOW_GAME_RECT_KEY), resp.rect));
                    }
                    let resp = if let Some(tip) = &b.hover_text {
                        resp.on_hover_text(tip)
                    } else {
                        resp
                    };
                    if resp.clicked() {
                        clicked = Some(b.value);
                    }
                }
            });
            idx = end;
        }
    });
    clicked
}

/// Lays out a single-line row with right-aligned controls drawn *first*, reserving their exact
/// width so left content truncates cleanly into the remaining room and never overlaps the controls.
fn draw_row_right_first(
    ui: &mut Ui,
    row_height: f32,
    draw_right_rtl: impl FnOnce(&mut Ui),
    draw_left_ltr: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width().max(0.0);
    ui.allocate_ui_with_layout(vec2(width, row_height), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        draw_right_rtl(ui);
        let remaining = ui.available_width().max(0.0);
        ui.allocate_ui_with_layout(
            vec2(remaining, row_height),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_max_width(remaining);
                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                draw_left_ltr(ui);
            },
        );
    });
}

/// Lays out multi-line wrapped `text` on the left and a fixed-width right control area (matching
/// `widgets::setting_row`), advancing the cursor past whichever is taller so wrapped banners never
/// clip or overlap their buttons.
fn draw_wrapped_row_with_right(
    ui: &mut Ui,
    control_width: f32,
    min_control_height: f32,
    draw_left: impl FnOnce(&mut Ui),
    draw_right_rtl: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width().max(0.0);
    let origin = ui.cursor().min;
    let gap = 10.0;
    let text_width = (width - control_width - gap).max(40.0);
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(origin, vec2(text_width, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
    );
    draw_left(&mut text);
    let text_rect = text.min_rect();
    let ctrl_h = text_rect.height().max(min_control_height);
    let control_rect = Rect::from_min_size(
        pos2(origin.x + width - control_width, origin.y),
        vec2(control_width, ctrl_h),
    );
    let mut controls = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(control_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    draw_right_rtl(&mut controls);
    ui.advance_cursor_after_rect(
        text_rect
            .union(controls.min_rect())
            .union(Rect::from_min_size(origin, vec2(width, ctrl_h))),
    );
}

/// One-line text box with a fixed `Id` AND explicit size, so toggling sibling widgets never
/// transfers focus or undo buffers between fields.
fn text_box_with_id_sized(ui: &mut Ui, id: Id, text: &mut String, hint: &str, size: egui::Vec2) -> Response {
    let mut resp = ui.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(hint)
            .desired_width(size.x)
            .min_size(vec2(0.0, size.y))
            .vertical_align(Align::Center)
            .margin(Margin::symmetric(8, 5))
            .background_color(INSET),
    );
    super::native_field::follow(ui, &mut resp, text, hint, super::native_field::Kind::Line);
    resp
}

fn draw_headless_icon(painter: &Painter, center: Pos2, scale: f32, protocol: bool) {
    let stroke = Stroke::new((1.8 * scale).max(1.2), MUTED);
    let screen = Rect::from_center_size(center - vec2(0.0, 2.0 * scale), vec2(28.0 * scale, 19.0 * scale));
    painter.rect_stroke(screen, 3.0 * scale, stroke, StrokeKind::Middle);
    if protocol {
        // Terminal/wire prompt (`>_`): distinct from Ruffle's slashed monitor.
        let p0 = screen.center() + vec2(-7.0, -3.5) * scale;
        let p1 = screen.center() + vec2(-2.5, 0.0) * scale;
        let p2 = screen.center() + vec2(-7.0, 3.5) * scale;
        painter.line_segment([p0, p1], stroke);
        painter.line_segment([p1, p2], stroke);
        painter.line_segment(
            [
                screen.center() + vec2(0.5, 3.5) * scale,
                screen.center() + vec2(7.0, 3.5) * scale,
            ],
            stroke,
        );
    } else {
        // Monitor with stand and diagonal slash (viewport suspended).
        let foot = screen.bottom() + 4.5 * scale;
        painter.line_segment([pos2(center.x, screen.bottom()), pos2(center.x, foot)], stroke);
        painter.line_segment(
            [pos2(center.x - 6.5 * scale, foot), pos2(center.x + 6.5 * scale, foot)],
            stroke,
        );
        painter.line_segment(
            [center - vec2(15.5, 13.5) * scale, center + vec2(15.5, 13.5) * scale],
            stroke,
        );
    }
}

fn draw_centered_status_line(ui: &mut Ui, max_w: f32, text: &str, color: Color32, font_size: f32) {
    ui.horizontal_wrapped(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let text_w = ui
            .fonts_mut(|f| {
                f.layout_no_wrap(text.to_owned(), FontId::proportional(font_size), TEXT)
                    .size()
                    .x
            })
            .min((max_w - 8.0 - gap).max(0.0));
        let row_w = 8.0 + gap + text_w;
        let pad = (ui.available_width() - row_w) * 0.5 - gap;
        if pad > 0.0 {
            ui.add_space(pad);
        }
        let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
        ui.painter().circle_filled(dot_rect.center(), 3.5, color);
        let text_color = if color == DANGER || color == WARNING || color == SUCCESS {
            color
        } else {
            MUTED
        };
        ui.add(egui::Label::new(RichText::new(text).size(font_size).color(text_color)).wrap());
    });
}

fn draw_pill(ui: &mut Ui, text: &str, fill: Color32, stroke: Color32, color: Color32, size: f32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let pad = vec2(16.0, 6.0);
    let pill_size = galley.size() + pad;
    let (rect, _) = ui.allocate_exact_size(pill_size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same(255),
            fill,
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        );
        p.galley(rect.center() - galley.size() * 0.5, galley, color);
    }
}

fn draw_vital_bar(ui: &mut Ui, width: f32, label: &str, current: i64, max: i64, fill_color: Color32, value_text: &str) {
    let height = 20.0;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect);
        p.rect(
            rect,
            CornerRadius::same(6),
            INSET,
            Stroke::new(1.0, EDGE),
            StrokeKind::Inside,
        );
        let frac = ratio(current, max);
        if frac > 0.0 {
            let inner = rect.shrink(1.0);
            let fill_rect = Rect::from_min_size(inner.min, vec2((inner.width() * frac).max(3.0), inner.height()));
            // Tinted bar fill so high-contrast foreground text remains >= 4.5:1 across full range.
            let tinted = Color32::from_rgba_unmultiplied(fill_color.r(), fill_color.g(), fill_color.b(), 88);
            p.rect_filled(fill_rect, CornerRadius::same(5), tinted);
        }

        let val_galley = p.layout_no_wrap(value_text.to_owned(), FontId::monospace(11.0), TEXT);
        let val_x = (rect.right() - 7.0 - val_galley.size().x).max(rect.left() + 7.0);
        p.galley(
            pos2(val_x, rect.center().y - val_galley.size().y * 0.5),
            val_galley,
            TEXT,
        );

        let label_w = val_x - (rect.left() + 7.0) - 6.0;
        if label_w >= 16.0 {
            let lbl_galley = egui::WidgetText::from(RichText::new(label).size(11.0).strong().color(TEXT)).into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                label_w,
                egui::TextStyle::Body,
            );
            let elided = lbl_galley.elided;
            p.galley(
                pos2(rect.left() + 7.0, rect.center().y - lbl_galley.size().y * 0.5),
                lbl_galley,
                TEXT,
            );
            if elided {
                resp = resp.on_hover_text(format!("{label}: {value_text}"));
            }
        } else {
            resp = resp.on_hover_text(format!("{label}: {value_text}"));
        }
    }
    let _ = resp;
}

fn draw_empty_target_bar(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect);
        p.rect(
            rect,
            CornerRadius::same(6),
            INSET,
            Stroke::new(1.0, EDGE),
            StrokeKind::Inside,
        );
        p.text(
            pos2(rect.left() + 7.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "No target",
            FontId::proportional(11.0),
            MUTED,
        );
    }
}

fn draw_inline_banner(ui: &mut Ui, tint: Color32, text: &str, action_label: Option<&str>, on_action: impl FnOnce()) {
    let bg = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 24);
    let btn_h = widgets::target(24.0, 34.0);
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, tint))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(label) = action_label else {
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT)).wrap());
                return;
            };
            if ui.available_width() >= 360.0 {
                let ctrl_w = (label.chars().count() as f32 * 7.5 + 28.0).clamp(72.0, 180.0);
                draw_wrapped_row_with_right(
                    ui,
                    ctrl_w,
                    btn_h,
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT)).wrap());
                    },
                    |ui| {
                        if widgets::button(ui, label, Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                            on_action();
                        }
                    },
                );
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(TEXT)).wrap());
                    if widgets::button(ui, label, Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                        on_action();
                    }
                });
            }
        });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfirmChoice {
    Confirm,
    Cancel,
}

fn draw_confirm_strip(
    ui: &mut Ui,
    tint: Color32,
    prompt: &str,
    confirm_label: &str,
    cancel_label: &str,
    ready: bool,
) -> Option<ConfirmChoice> {
    let bg = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 28);
    let btn_h = widgets::target(26.0, 36.0);
    let confirm_kind = if tint == DANGER { Kind::Danger } else { Kind::Primary };
    let mut choice = None;
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, tint))
        .corner_radius(CornerRadius::same(SMALL_RADIUS))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if ui.available_width() >= 420.0 {
                let ctrl_w = ((confirm_label.chars().count() + cancel_label.chars().count()) as f32 * 7.5 + 64.0)
                    .clamp(150.0, 260.0);
                draw_wrapped_row_with_right(
                    ui,
                    ctrl_w,
                    btn_h,
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(prompt).size(12.0).color(TEXT)).wrap());
                    },
                    |ui| {
                        if widgets::button(ui, cancel_label, Kind::Outline, true, vec2(0.0, btn_h), "").clicked() {
                            choice = Some(ConfirmChoice::Cancel);
                        }
                        if widgets::button(ui, confirm_label, confirm_kind, ready, vec2(0.0, btn_h), "").clicked() {
                            choice = Some(ConfirmChoice::Confirm);
                        }
                    },
                );
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add(egui::Label::new(RichText::new(prompt).size(12.0).color(TEXT)).wrap());
                    let btns = [
                        WrapBtn::new(confirm_label, confirm_kind, ready, "", ConfirmChoice::Confirm),
                        WrapBtn::new(cancel_label, Kind::Outline, true, "", ConfirmChoice::Cancel),
                    ];
                    if let Some(picked) = draw_wrapped_buttons(ui, ui.available_width(), btn_h, 6.0, false, &btns) {
                        choice = Some(picked);
                    }
                });
            }
        });
    choice
}

fn draw_outcome_line(ui: &mut Ui, outcome: &CockpitOutcome) {
    let color = tone_color(outcome.tint);
    let (dot_rect, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    if ui.is_rect_visible(dot_rect) {
        let p = ui.painter().with_clip_rect(dot_rect);
        p.circle_filled(pos2(dot_rect.left() + 4.0, dot_rect.center().y), 3.0, color);
        let galley = egui::WidgetText::from(RichText::new(&outcome.text).size(11.5).color(color)).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            (dot_rect.width() - 14.0).max(20.0),
            egui::TextStyle::Body,
        );
        let elided = galley.elided;
        p.galley(
            pos2(dot_rect.left() + 12.0, dot_rect.center().y - galley.size().y * 0.5),
            galley,
            color,
        );
        if elided {
            resp = resp.on_hover_text(&outcome.text);
        }
    }
    let _ = resp;
}

fn tone_color(tone: CockpitTone) -> Color32 {
    match tone {
        CockpitTone::Muted => MUTED,
        CockpitTone::Success => SUCCESS,
        CockpitTone::Warning => WARNING,
        CockpitTone::Danger => DANGER,
    }
}

fn hp_bar_color(stage: CockpitStage, hp: i64, hp_max: i64) -> Color32 {
    if stage == CockpitStage::Dead || (hp_max > 0 && hp <= 0) {
        DANGER
    } else if ratio(hp, hp_max) < 0.35 {
        WARNING
    } else {
        SUCCESS
    }
}

fn format_hp_pair(current: i64, max: i64) -> String {
    if max > 0 {
        format!("{}/{}", format_int(current), format_int(max))
    } else {
        "—".to_owned()
    }
}

fn ratio(current: i64, max: i64) -> f32 {
    if max <= 0 || current <= 0 {
        0.0
    } else {
        (current as f32 / max as f32).clamp(0.0, 1.0)
    }
}

fn channel_display(channel: &str) -> &'static str {
    match channel {
        "party" => "Party",
        "guild" => "Guild",
        "whisper" => "Whisper",
        _ => "Zone",
    }
}

fn format_location(vitals: &CockpitVitals) -> String {
    let mut parts = Vec::new();
    if !vitals.map.is_empty() {
        parts.push(vitals.map.clone());
    }
    if !vitals.cell.is_empty() {
        if !vitals.pad.is_empty() {
            parts.push(format!("{} ({})", vitals.cell, vitals.pad));
        } else {
            parts.push(vitals.cell.clone());
        }
    }
    if !vitals.server.is_empty() {
        parts.push(vitals.server.clone());
    }
    if parts.is_empty() {
        "Location loading…".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn format_class_and_economy(vitals: &CockpitVitals, streamer: bool) -> String {
    let mut parts = Vec::new();
    if let Some(class) = &vitals.class_name {
        if vitals.class_rank > 0 {
            parts.push(format!("{class} R{}", vitals.class_rank));
        } else {
            parts.push(class.clone());
        }
    }
    if vitals.level > 0 {
        parts.push(format!("Lv {}", vitals.level));
    }
    if !streamer {
        if let Some(gold) = vitals.gold {
            parts.push(format!("{} G", format_int(gold)));
        }
        if let Some(coins) = vitals.coins {
            parts.push(format!("{} AC", format_int(coins)));
        }
    }
    if parts.is_empty() {
        "—".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn format_int(n: i64) -> String {
    if n < 0 {
        format!("-{}", format_u64(n.unsigned_abs()))
    } else {
        format_u64(n as u64)
    }
}

fn format_u64(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::theme;
    use super::*;
    use crate::models::Control;
    use crate::models::headless_cockpit::{
        CockpitAuto, CockpitChat, CockpitCombat, CockpitDrop, CockpitLoadout, CockpitLogLine, CockpitOptions,
        CockpitQuestReward, CockpitScript, CockpitTarget, CockpitTelemetry, CockpitVault, CockpitWarning,
    };
    use crate::models::scripts::Status as ScriptState;

    fn sample_in_game_view(backend: CockpitBackend, streamer: bool) -> HeadlessCockpitView {
        HeadlessCockpitView {
            backend,
            backend_label: match backend {
                CockpitBackend::Standard => "Headless · Standard".into(),
                CockpitBackend::Lite => "Headless · Lite".into(),
            },
            backend_short: match backend {
                CockpitBackend::Standard => "Headless".into(),
                CockpitBackend::Lite => "Lite".into(),
            },
            title: if streamer { "Tab 1".into() } else { "Questwalker".into() },
            streamer,
            stage: CockpitStage::InGame,
            status_text: "Running VoidHighlord · battleon".into(),
            status_tint: CockpitTone::Success,
            waits: None,
            error_banner: None,
            last_log_line: Some("Defeated Frogzard".into()),
            can_show_game: backend == CockpitBackend::Standard,
            can_log_in: false,
            can_relog: true,
            can_log_out: true,
            logging_in: false,
            relogin_server: "Twig".into(),
            pane: CockpitPane::Log,
            layout: CockpitLayout::Wide,
            refreshing: false,
            outcome: None,
            vitals: Some(CockpitVitals {
                hp: 3420,
                hp_max: 4000,
                mp: 85,
                mp_max: 100,
                in_combat: true,
                level: 100,
                gold: (!streamer).then_some(12_345_678),
                coins: (!streamer).then_some(4_500),
                xp: 0,
                class_name: Some("Legion Revenant".into()),
                class_rank: 10,
                server: "Twig".into(),
                map: if streamer {
                    "battleon".into()
                } else {
                    "battleon-12345".into()
                },
                cell: "r2".into(),
                pad: "Left".into(),
                target: Some(CockpitTarget {
                    name: "Frogzard".into(),
                    hp: 540,
                    hp_max: 1200,
                }),
                pending_drops_count: 2,
                active_quests_count: 1,
                unread_chat_count: 1,
            }),
            script: CockpitScript {
                name: Some("VoidHighlord".into()),
                path: (!streamer).then_some("/scripts/VoidHighlord.ts".into()),
                status: ScriptState::Running,
                state_text: "Running".into(),
                elapsed_secs: Some(425),
                last_run_text: None,
                last_log_stale: false,
                start: None,
                stop: Some(Control::on()),
                pause: Some(Control::on()),
                paused: false,
                force_stop: None,
                scheduler_running: false,
            },
            auto: CockpitAuto {
                running: false,
                mode: None,
                start: Control::off("Stop the running script first"),
                stop: Control::off("Auto isn't running"),
            },
            telemetry: CockpitTelemetry {
                run_clock: "00:07:05".into(),
                kills: 42,
                deaths: 0,
                drops: 15,
                quests_accepted: 3,
                quests_completed: 2,
                relogins: 0,
                kills_per_hour: Some("356.2/hr".into()),
                gold_per_hour: (!streamer).then_some("1.2M/hr".into()),
                xp_per_hour: Some("840k/hr".into()),
            },
            combat: CockpitCombat {
                loaded: true,
                monsters: vec![
                    CockpitMonster {
                        map_id: 1,
                        name: "Frogzard".into(),
                        hp: 540,
                        hp_max: 1200,
                        level: 5,
                        alive: true,
                        targeted: true,
                    },
                    CockpitMonster {
                        map_id: 2,
                        name: "Slime".into(),
                        hp: 900,
                        hp_max: 900,
                        level: 3,
                        alive: true,
                        targeted: false,
                    },
                ],
                skills: vec![
                    CockpitSkill {
                        slot: 1,
                        name: "Malevolent Burst".into(),
                        mana: 0,
                        usable: true,
                        empty: false,
                    },
                    CockpitSkill {
                        slot: 2,
                        name: "Atramentous Shade".into(),
                        mana: 15,
                        usable: true,
                        empty: false,
                    },
                    CockpitSkill {
                        slot: 3,
                        name: "Wicked Purgatory".into(),
                        mana: 20,
                        usable: true,
                        empty: false,
                    },
                    CockpitSkill {
                        slot: 4,
                        name: "Depraved Empowerment".into(),
                        mana: 25,
                        usable: false,
                        empty: false,
                    },
                    CockpitSkill {
                        slot: 5,
                        name: "Anathema".into(),
                        mana: 30,
                        usable: true,
                        empty: false,
                    },
                ],
                cells: vec!["Enter".into(), "r2".into(), "r3".into()],
                pads: vec!["Spawn".into(), "Left".into(), "Right".into()],
            },
            logs: vec![
                CockpitLogLine {
                    seq: 1,
                    time: "12:01:02".into(),
                    text: "Joined battleon".into(),
                    is_error: false,
                },
                CockpitLogLine {
                    seq: 2,
                    time: "12:01:10".into(),
                    text: "Defeated Frogzard".into(),
                    is_error: false,
                },
            ],
            chat: CockpitChat {
                available: true,
                unread: 1,
                lines: vec![CockpitChatLine {
                    seq: 1,
                    time: "12:01:08".into(),
                    region: "zone".into(),
                    sender: if streamer {
                        "Player 1".into()
                    } else {
                        "Moonfarer".into()
                    },
                    to: None,
                    text: "ready for boss?".into(),
                    mine: false,
                }],
            },
            vault: CockpitVault {
                drops: vec![
                    CockpitDrop {
                        id: 10,
                        name: "AC Token".into(),
                        quantity: 1,
                        coins: true,
                        refused: false,
                    },
                    CockpitDrop {
                        id: 20,
                        name: "Zard Scale".into(),
                        quantity: 3,
                        coins: false,
                        refused: false,
                    },
                ],
                quests: vec![CockpitQuest {
                    id: 9001,
                    name: "Clear the Swamps".into(),
                    completable: true,
                    progress: "Ready".into(),
                    rewards: vec![
                        CockpitQuestReward {
                            id: 101,
                            name: "Swamp Blade".into(),
                        },
                        CockpitQuestReward {
                            id: 102,
                            name: "Swamp Helm".into(),
                        },
                    ],
                }],
                quests_loaded: true,
                tab: CockpitVaultTab::DropsQuests,
                busy: false,
                bag_loaded: true,
                bag_loading: false,
                bag_used: 12,
                bag_slots: 80,
                bag_total: 2,
                bag_search: String::new(),
                bag_items: vec![
                    CockpitVaultItem {
                        id: 10,
                        name: "Legion Revenant".into(),
                        category: "Class".into(),
                        slot: "Class".into(),
                        quantity: 1,
                        max_stack: 1,
                        enhancement_level: 100,
                        enhancement: "Wizard".into(),
                        enhancement_label: "Lv 100 Wizard".into(),
                        equipped: true,
                        ac: true,
                        member: false,
                        bankable: false,
                        bank_disabled_reason: "Equipped: put something else on first".into(),
                    },
                    CockpitVaultItem {
                        id: 11,
                        name: "Necrotic Sword of Doom".into(),
                        category: "Sword".into(),
                        slot: "Weapon".into(),
                        quantity: 1,
                        max_stack: 1,
                        enhancement_level: 100,
                        enhancement: "Dauntless".into(),
                        enhancement_label: "Lv 100 Dauntless".into(),
                        equipped: false,
                        ac: true,
                        member: false,
                        bankable: true,
                        bank_disabled_reason: String::new(),
                    },
                ],
                bag_error: None,
                bank_loaded: false,
                bank_loading: false,
                bank_used: 0,
                bank_slots: 0,
                bank_total: 1,
                bank_as_of: Some(1_000),
                bank_as_of_text: Some("5 min ago".into()),
                bank_search: String::new(),
                bank_items: vec![CockpitVaultItem {
                    id: 21,
                    name: "Vainglory Cape".into(),
                    category: "Cape".into(),
                    slot: "Cape".into(),
                    quantity: 1,
                    max_stack: 1,
                    enhancement_level: 100,
                    enhancement: "Vainglory".into(),
                    enhancement_label: "Lv 100 Vainglory".into(),
                    equipped: false,
                    ac: false,
                    member: false,
                    bankable: true,
                    bank_disabled_reason: String::new(),
                }],
                bank_error: None,
                equipped: vec![CockpitEquippedSlot {
                    slot: "Class".into(),
                    item_id: 10,
                    name: "Legion Revenant".into(),
                    enhancement_label: "Lv 100 Wizard".into(),
                }],
                saving_loadout: false,
                loadout_save_seq: 0,
                pending_loadout_overwrite: None,
            },
            options: CockpitOptions {
                toggles: vec![
                    CockpitOption {
                        key: "infinite_range".into(),
                        label: "Infinite Attack Range".into(),
                        description: "Attack monsters from anywhere in the cell.".into(),
                        on: true,
                        warn_off: false,
                    },
                    CockpitOption {
                        key: "private_rooms".into(),
                        label: "Private Rooms".into(),
                        description: "Join private rooms when scripts don't set a number.".into(),
                        on: true,
                        warn_off: true,
                    },
                ],
                public_rooms_warning: CockpitWarning {
                    title: "Join public rooms?".into(),
                    text: "Public rooms make botting visible to other players.".into(),
                    confirm: "Turn off".into(),
                    cancel: "Keep on".into(),
                },
                equipped_class: Some("Legion Revenant".into()),
                loadouts: vec![CockpitLoadout {
                    id: "account:Farm".into(),
                    name: "Farm".into(),
                    source: "Account".into(),
                    worn: true,
                    missing_count: 0,
                }],
                loadouts_loaded: true,
                equipping: false,
                script_running_name: Some("VoidHighlord".into()),
            },
        }
    }

    fn collect_texts(output: &egui::FullOutput) -> Vec<String> {
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect_shape_texts(&clipped.shape, &mut out);
        }
        out
    }

    fn collect_shape_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_shape_texts(s, out);
                }
            }
            _ => {}
        }
    }

    fn run_frame(
        ctx: &Context,
        size: egui::Vec2,
        interactive: bool,
        bot: &Arc<Bot>,
        view: &HeadlessCockpitView,
    ) -> egui::FullOutput {
        let rect = Rect::from_min_size(Pos2::ZERO, size);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| paint_headless_view(ui.ctx(), rect, interactive, bot, view, false),
        );
        out.textures_delta.clear();
        // Run a second pass so auto-measured heights settle.
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| paint_headless_view(ui.ctx(), rect, interactive, bot, view, false),
        );
        out.textures_delta.clear();
        out
    }

    fn find_text_rect(output: &egui::FullOutput, needle: &str) -> Option<Rect> {
        for clipped in &output.shapes {
            if let Some(r) = find_shape_text_rect(&clipped.shape, needle) {
                return Some(r);
            }
        }
        None
    }

    fn find_shape_text_rect(shape: &egui::Shape, needle: &str) -> Option<Rect> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == needle => Some(t.visual_bounding_rect()),
            egui::Shape::Vec(v) => v.iter().find_map(|s| find_shape_text_rect(s, needle)),
            _ => None,
        }
    }

    fn click_pos(
        ctx: &Context,
        size: egui::Vec2,
        bot: &Arc<Bot>,
        view: &HeadlessCockpitView,
        pos: Pos2,
    ) -> egui::FullOutput {
        let rect = Rect::from_min_size(Pos2::ZERO, size);
        let mut last = None;
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| paint_headless_view(ui.ctx(), rect, true, bot, view, false),
            );
            out.textures_delta.clear();
            last = Some(out);
        }
        last.unwrap()
    }

    #[test]
    fn wide_cockpit_renders_vitals_combat_single_rate_units_and_show_game_on_standard_only() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);

        let std_view = sample_in_game_view(CockpitBackend::Standard, false);
        let out = run_frame(&ctx, vec2(1280.0, 760.0), true, &bot, &std_view);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Questwalker"));
        assert!(texts.contains("3,420/4,000"));
        assert!(texts.contains("Frogzard"));
        assert!(texts.contains("Legion Revenant"));
        assert!(texts.contains("Change script…"));
        assert!(texts.contains("Show game"));
        assert!(texts.contains("356.2/hr kills"));
        assert!(!texts.contains("/hr/hr"), "rates must not duplicate /hr suffix");
        assert!(
            ctx.data(|d| d.get_temp::<Rect>(Id::new(SHOW_GAME_RECT_KEY))).is_some(),
            "Standard backend must show Show game button"
        );

        let lite_view = sample_in_game_view(CockpitBackend::Lite, false);
        let out_lite = run_frame(&ctx, vec2(1280.0, 760.0), true, &bot, &lite_view);
        let lite_texts = collect_texts(&out_lite).join("\n");
        assert!(lite_texts.contains("Headless · Lite"));
        assert!(!lite_texts.contains("Show game"), "Lite backend must omit Show game");
        assert!(
            ctx.data(|d| d.get_temp::<Rect>(Id::new(SHOW_GAME_RECT_KEY))).is_none(),
            "Lite backend must not record a Show game button rect"
        );
    }

    #[test]
    fn narrow_cockpit_renders_five_segment_switcher_and_fits_minimum_bounds() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let view = sample_in_game_view(CockpitBackend::Standard, false);
        let out = run_frame(&ctx, vec2(720.0, 520.0), true, &bot, &view);
        let texts = collect_texts(&out).join("\n");
        for seg in ["Overview", "Combat", "Log", "Chat", "Vault & Opts"] {
            assert!(texts.contains(seg), "missing narrow segment {seg}");
        }

        // Minimum narrow viewport (280x220): switching to Chat must keep Send inside rect.
        let min_size = vec2(280.0, 220.0);
        let min_out = run_frame(&ctx, min_size, true, &bot, &view);
        let chat_chip = find_text_rect(&min_out, "Chat (1)").expect("Chat chip rendered at 280x220");
        let after_chat = click_pos(&ctx, min_size, &bot, &view, chat_chip.center());
        let send_rect = find_text_rect(&after_chat, "Send").expect("Chat Send rendered immediately on click frame");
        assert!(
            send_rect.right() <= min_size.x + 1.0 && send_rect.bottom() <= min_size.y + 1.0,
            "Chat Send ({send_rect:?}) must stay inside 280x220 viewport"
        );
    }

    #[test]
    fn compact_grid_tile_stays_non_interactive_with_summary() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let view = sample_in_game_view(CockpitBackend::Lite, false);
        let out = run_frame(&ctx, vec2(340.0, 240.0), false, &bot, &view);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Questwalker"));
        assert!(texts.contains("Lite"));
        assert!(texts.contains("battleon-12345 · HP 3,420/4,000"));
        assert!(!texts.contains("Show game"));
        assert!(!texts.contains("Relogin"));
    }

    #[test]
    fn streamer_mode_renders_masked_identity_and_scrubs_existing_drafts() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let plain = sample_in_game_view(CockpitBackend::Standard, false);
        let _ = run_frame(&ctx, vec2(1280.0, 760.0), true, &bot, &plain);

        // Seed sensitive drafts before enabling Streamer Mode mid-session.
        ctx.data_mut(|d| {
            let mut draft = d.get_temp::<CockpitDraft>(draft_id(&bot)).unwrap_or_default();
            draft.move_map = "battleon-99999".into();
            draft.chat_to = "Moonfarer".into();
            draft.chat_text = "secret room 99999".into();
            d.insert_temp(draft_id(&bot), draft);
        });

        let masked = sample_in_game_view(CockpitBackend::Standard, true);
        let out = run_frame(&ctx, vec2(1280.0, 760.0), true, &bot, &masked);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Tab 1"));
        assert!(!texts.contains("Questwalker"));
        assert!(!texts.contains("12345"));
        assert!(!texts.contains("99999"), "move_map draft leaked room number");
        assert!(!texts.contains("12,345,678"));
        assert!(!texts.contains("4,500 AC"));

        let scrubbed = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert!(scrubbed.move_map.is_empty());
        assert!(scrubbed.chat_to.is_empty());
        assert!(scrubbed.chat_text.is_empty());
    }

    #[test]
    fn disconnect_from_loading_stage_clears_drafts_and_confirmations() {
        let mut draft = CockpitDraft {
            move_map: "battleon-99999".into(),
            chat_to: "Moonfarer".into(),
            chat_text: "hello".into(),
            confirm: Some(InlineConfirm::LogOut { asked: Instant::now() }),
            was_in_game: false,
            ..CockpitDraft::default()
        };
        let mut loading = sample_in_game_view(CockpitBackend::Standard, false);
        loading.stage = CockpitStage::Loading;
        draft.sync_with_view(&loading, true);
        assert!(draft.was_in_game);

        let mut dc = loading;
        dc.stage = CockpitStage::Disconnected;
        dc.vitals = None;
        dc.can_log_out = false;
        draft.sync_with_view(&dc, true);
        assert!(!draft.was_in_game);
        assert!(draft.confirm.is_none());
        assert!(draft.move_map.is_empty());
        assert!(draft.chat_to.is_empty());
        assert!(draft.chat_text.is_empty());
    }

    #[test]
    fn logged_out_recovery_card_omits_in_game_panes_and_shows_login() {
        let bot = Bot::new();
        bot.state.lock().game_loaded = true;
        turu_bot::api::servers::set_login_info(&bot, "Questwalker", "secret");
        let view = model::view_passive(&bot);
        let ctx = Context::default();
        theme::install(&ctx);
        let out = run_frame(&ctx, vec2(1024.0, 640.0), true, &bot, &view);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Log in"));
        assert!(texts.contains("Change script…"));
        assert!(texts.contains("Show game"));
        assert!(!texts.contains("Combat & Skills"));
        assert!(!texts.contains("Pending Drops"));
    }

    #[test]
    fn format_helpers_add_thousands_commas_and_dash_non_positive_max() {
        assert_eq!(format_int(0), "0");
        assert_eq!(format_int(999), "999");
        assert_eq!(format_int(1_234_567), "1,234,567");
        assert_eq!(format_int(-42_000), "-42,000");
        assert_eq!(format_hp_pair(0, 0), "—");
        assert_eq!(format_hp_pair(540, 1200), "540/1,200");
    }

    #[test]
    fn change_script_opens_search_scripts_and_stop_asks_inline_confirm() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1280.0, 760.0);
        let view = sample_in_game_view(CockpitBackend::Standard, false);
        let out = run_frame(&ctx, size, true, &bot, &view);

        // Clicking "Change script…" queues Search Scripts (`script_repo`).
        let change_rect = find_text_rect(&out, "Change script…").expect("Change script… button rendered");
        let _ = click_pos(&ctx, size, &bot, &view, change_rect.center());
        assert_eq!(
            take_window_request(&ctx),
            Some(("script_repo", "Search Scripts")),
            "Change script… must open Search Scripts"
        );

        // Clicking "Stop" shows the inline confirmation banner immediately on the next frame
        // (with repaint requested) rather than stopping immediately.
        let stop_rect = find_text_rect(&out, "Stop").expect("Stop button rendered");
        let _ = click_pos(&ctx, size, &bot, &view, stop_rect.center());
        let after_stop = run_frame(&ctx, size, true, &bot, &view);
        let texts = collect_texts(&after_stop).join("\n");
        assert!(
            texts.contains("Stop running script \"VoidHighlord\"?"),
            "Stop must prompt inline confirmation, got:\n{texts}"
        );
    }

    #[test]
    fn options_pane_switches_immediately_and_guards_running_script_equip() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1280.0, 760.0);
        let view = sample_in_game_view(CockpitBackend::Standard, false);
        let out = run_frame(&ctx, size, true, &bot, &view);

        // Clicking "Options" switches on the click frame itself (zero 500 ms lag).
        let opts_rect = find_text_rect(&out, "Options").expect("Options chip rendered");
        let opts_out = click_pos(&ctx, size, &bot, &view, opts_rect.center());
        let opts_texts = collect_texts(&opts_out).join("\n");
        assert!(opts_texts.contains("Daily Game Options"));
        assert!(opts_texts.contains("Private Rooms"));
        assert!(opts_texts.contains("Farm"));

        // Clicking "Equip" while a script is running opens the inline "Stop & equip" prompt.
        let equip_rect = find_text_rect(&opts_out, "Equip").expect("Equip button rendered");
        let _ = click_pos(&ctx, size, &bot, &view, equip_rect.center());
        let after_equip = run_frame(&ctx, size, true, &bot, &view);
        let after_texts = collect_texts(&after_equip).join("\n");
        assert!(
            after_texts.contains("Stop VoidHighlord & equip \"Farm\"?"),
            "Equip during script run must prompt inline confirmation, got:\n{after_texts}"
        );
    }

    #[test]
    fn invalid_chat_message_preserves_draft_and_surfaces_outcome() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1280.0, 760.0);
        let view = sample_in_game_view(CockpitBackend::Standard, false);
        let out = run_frame(&ctx, size, true, &bot, &view);
        let chat_chip = find_text_rect(&out, "Chat (1)").expect("Chat chip rendered");
        let _ = click_pos(&ctx, size, &bot, &view, chat_chip.center());

        ctx.data_mut(|d| {
            let mut draft = d.get_temp::<CockpitDraft>(draft_id(&bot)).unwrap_or_default();
            draft.chat_text = "/invalidcmd".into();
            d.insert_temp(draft_id(&bot), draft);
        });
        let chat_out = run_frame(&ctx, size, true, &bot, &view);
        let send_rect = find_text_rect(&chat_out, "Send").expect("Send button rendered");
        let _ = click_pos(&ctx, size, &bot, &view, send_rect.center());

        let draft = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert_eq!(
            draft.chat_text, "/invalidcmd",
            "invalid chat command must not silently clear the user's draft"
        );
        let outcome = model::view_passive(&bot).outcome.expect("chat error recorded");
        assert_eq!(outcome.area, CockpitOutcomeArea::Chat);
        assert_eq!(outcome.tint, CockpitTone::Warning);
    }

    #[test]
    fn long_title_keeps_backend_pill_and_status_visible_and_small_recovery_fits() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);

        let mut view = sample_in_game_view(CockpitBackend::Standard, false);
        view.title = "QuestwalkerOfTheEternalShadowbladeOrder1234567890ABCDEF".into();
        let size = vec2(280.0, 220.0);
        let out = run_frame(&ctx, size, true, &bot, &view);
        let pill = find_text_rect(&out, "Headless").expect("compact backend pill stays visible beside long title");
        assert!(
            pill.right() <= size.x,
            "backend pill ({pill:?}) must stay inside 280 px viewport"
        );

        // Recovery card at 280x220 (logged out) keeps Show game inside bounds via tight scroll layout.
        let dc_bot = Bot::new();
        dc_bot.state.lock().game_loaded = true;
        turu_bot::api::servers::set_login_info(&dc_bot, "Questwalker", "secret");
        let dc_view = model::view_passive(&dc_bot);
        let dc_ctx = Context::default();
        theme::install(&dc_ctx);
        let _ = run_frame(&dc_ctx, size, true, &dc_bot, &dc_view);
        let show_rect = dc_ctx
            .data(|d| d.get_temp::<Rect>(Id::new(SHOW_GAME_RECT_KEY)))
            .expect("Show game rendered on 280x220 recovery card");
        assert!(
            show_rect.right() <= size.x + 1.0 && show_rect.bottom() <= size.y + 1.0,
            "Show game ({show_rect:?}) must stay inside 280x220 recovery card"
        );
    }

    #[test]
    fn quest_progress_subline_never_starves_quest_title() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let mut view = sample_in_game_view(CockpitBackend::Standard, false);
        view.vault.quests.push(CockpitQuest {
            id: 9002,
            name: "Nulgath Larvae".into(),
            completable: false,
            progress: "Dark Crystal Shard 12/50 · Tainted Gem 40/100".into(),
            rewards: Vec::new(),
        });
        let size = vec2(860.0, 620.0);
        let out = run_frame(&ctx, size, true, &bot, &view);
        let vault_chip = find_text_rect(&out, "Vault (3)").expect("Vault chip rendered");
        let vault_out = click_pos(&ctx, size, &bot, &view, vault_chip.center());
        let texts = collect_texts(&vault_out).join("\n");
        assert!(
            texts.contains("Nulgath Larvae (#9002)"),
            "quest title must stay visible, got:\n{texts}"
        );
        assert!(
            texts.contains("Dark Crystal Shard 12/50"),
            "quest progress subline rendered"
        );
    }

    #[test]
    fn wrapped_button_rows_and_metric_tiles_stay_inside_narrow_and_860px_wide_bounds() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let view = sample_in_game_view(CockpitBackend::Standard, false);

        // Wide minimum width (860x760 so both Session and Combat cards are in view without
        // scrolling): Combat "Leave" and Session "Relogins" must stay strictly inside the left
        // column (~372 px).
        let wide_min = vec2(860.0, 760.0);
        let wide_out = run_frame(&ctx, wide_min, true, &bot, &view);
        let leave_rect = find_text_rect(&wide_out, "Leave").expect("Leave rendered at 860x760");
        assert!(
            leave_rect.right() <= 380.0,
            "Combat Leave ({leave_rect:?}) must not overflow the 860 px Wide left column"
        );
        let relogins_rect = find_text_rect(&wide_out, "Relogins").expect("Relogins rendered at 860x760");
        assert!(
            relogins_rect.right() <= 380.0,
            "Session Relogins ({relogins_rect:?}) must not overflow the 860 px Wide left column"
        );

        // Narrow 280x400 Combat: "Leave" wraps inside 280 px.
        let n_ctx = Context::default();
        theme::install(&n_ctx);
        let narrow_tall = vec2(280.0, 400.0);
        let n_out = run_frame(&n_ctx, narrow_tall, true, &bot, &view);
        let combat_chip = find_text_rect(&n_out, "Combat").expect("Combat chip rendered");
        let combat_out = click_pos(&n_ctx, narrow_tall, &bot, &view, combat_chip.center());
        let n_leave = find_text_rect(&combat_out, "Leave").expect("Leave rendered at 280x400 Combat");
        assert!(
            n_leave.right() <= narrow_tall.x,
            "Narrow Combat Leave ({n_leave:?}) must wrap inside 280 px"
        );

        // Narrow 280x220 Overview (ultra_short): "Show game" and "Log out" wrap inside 280 px.
        let ov_ctx = Context::default();
        theme::install(&ov_ctx);
        let narrow_min = vec2(280.0, 220.0);
        let ov_out = run_frame(&ov_ctx, narrow_min, true, &bot, &view);
        let show_rect = ov_ctx
            .data(|d| d.get_temp::<Rect>(Id::new(SHOW_GAME_RECT_KEY)))
            .expect("Show game rendered in 280x220 Overview");
        assert!(
            show_rect.right() <= narrow_min.x + 1.0,
            "Overview Show game ({show_rect:?}) must wrap inside 280 px"
        );
        let logout_rect = find_text_rect(&ov_out, "Log out").expect("Log out rendered in 280x220 Overview");
        assert!(
            logout_rect.right() <= narrow_min.x + 1.0,
            "Overview Log out ({logout_rect:?}) must wrap inside 280 px"
        );

        // Narrow 280x400 Vault & Opts -> Opts: "Loadouts…" wraps inside 280 px.
        let v_ctx = Context::default();
        theme::install(&v_ctx);
        v_ctx.data_mut(|d| {
            d.insert_temp(
                draft_id(&bot),
                CockpitDraft {
                    narrow_pane: CockpitPane::Vault,
                    vault_tab: CockpitVaultTab::Options,
                    ..CockpitDraft::default()
                },
            );
        });
        let v_out = run_frame(&v_ctx, narrow_tall, true, &bot, &view);
        let loadouts_rect = find_text_rect(&v_out, "Loadouts…").expect("Loadouts… rendered in 280x400 Vault & Opts");
        assert!(
            loadouts_rect.right() <= narrow_tall.x,
            "Vault & Opts Loadouts… ({loadouts_rect:?}) must wrap inside 280 px"
        );
    }

    #[test]
    fn script_error_banner_jumps_to_log_pane_in_wide_and_narrow() {
        let bot = Bot::new();
        let mut view = sample_in_game_view(CockpitBackend::Lite, false);
        view.error_banner = Some("ReferenceError: monster not found".into());

        // Wide: start on Chat, click "View Log", verify wide_pane switches to Log.
        let wide_ctx = Context::default();
        theme::install(&wide_ctx);
        wide_ctx.data_mut(|d| {
            d.insert_temp(
                draft_id(&bot),
                CockpitDraft {
                    wide_pane: CockpitPane::Chat,
                    ..CockpitDraft::default()
                },
            );
        });
        let wide_size = vec2(1020.0, 640.0);
        let wide_out = run_frame(&wide_ctx, wide_size, true, &bot, &view);
        let btn = find_text_rect(&wide_out, "View Log").expect("View Log button in wide error banner");
        let _ = click_pos(&wide_ctx, wide_size, &bot, &view, btn.center());
        let draft = wide_ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert_eq!(draft.wide_pane, CockpitPane::Log);

        // Narrow: start on Overview, click "View Log", verify narrow_pane switches to Log.
        let narrow_ctx = Context::default();
        theme::install(&narrow_ctx);
        let narrow_size = vec2(520.0, 420.0);
        let narrow_out = run_frame(&narrow_ctx, narrow_size, true, &bot, &view);
        let btn = find_text_rect(&narrow_out, "View Log").expect("View Log button in narrow error banner");
        let _ = click_pos(&narrow_ctx, narrow_size, &bot, &view, btn.center());
        let draft = narrow_ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert_eq!(draft.narrow_pane, CockpitPane::Log);
    }

    #[test]
    fn waiting_prompt_banner_opens_script_options_and_omits_button_for_message_box() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1000.0, 620.0);

        let mut view = sample_in_game_view(CockpitBackend::Standard, false);
        view.waits = Some("Script Options".into());
        let out = run_frame(&ctx, size, true, &bot, &view);
        let open_btn = find_text_rect(&out, "Open Script Options").expect("Open Script Options button shown");
        let _ = click_pos(&ctx, size, &bot, &view, open_btn.center());
        assert_eq!(
            take_window_request(&ctx),
            Some(("script_options", "Script Options")),
            "clicking Open Script Options must request the script_options window"
        );

        view.waits = Some("a message box".into());
        let out = run_frame(&ctx, size, true, &bot, &view);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Waiting for you: a message box"));
        assert!(
            find_text_rect(&out, "Open Script Options").is_none(),
            "message box banner must not show Open Script Options"
        );
    }

    #[test]
    fn disconnect_resets_chat_channel_and_rapid_tab_switching_isolates_drafts() {
        let bot_a = Bot::new();
        let bot_b = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1000.0, 620.0);

        ctx.data_mut(|d| {
            d.insert_temp(
                draft_id(&bot_a),
                CockpitDraft {
                    wide_pane: CockpitPane::Chat,
                    chat_channel: "whisper".into(),
                    chat_to: "Moonfarer".into(),
                    chat_text: "hello".into(),
                    move_map: "battleon-123".into(),
                    was_in_game: true,
                    ..CockpitDraft::default()
                },
            );
        });

        // Switch to bot_b: its draft is isolated and starts cleanly on Log / zone.
        let view_b = sample_in_game_view(CockpitBackend::Lite, false);
        let _ = run_frame(&ctx, size, true, &bot_b, &view_b);
        let draft_b = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot_b))).unwrap();
        assert_eq!(draft_b.wide_pane, CockpitPane::Log);
        assert_eq!(draft_b.chat_channel, "zone");
        assert!(draft_b.move_map.is_empty());

        // Disconnect bot_a: drafts and chat_channel reset cleanly.
        let mut dc_a = sample_in_game_view(CockpitBackend::Standard, false);
        dc_a.stage = CockpitStage::Disconnected;
        dc_a.vitals = None;
        let _ = run_frame(&ctx, size, true, &bot_a, &dc_a);
        let draft_a = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot_a))).unwrap();
        assert_eq!(draft_a.chat_channel, "zone");
        assert!(draft_a.chat_to.is_empty());
        assert!(draft_a.chat_text.is_empty());
        assert!(draft_a.move_map.is_empty());
    }

    #[test]
    fn headless_lite_retrying_relogin_recovery_omits_show_game() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(900.0, 560.0);

        let mut view = sample_in_game_view(CockpitBackend::Lite, false);
        view.stage = CockpitStage::Disconnected;
        view.status_text = "Disconnected · retrying relogin…".into();
        view.status_tint = CockpitTone::Warning;
        view.vitals = None;
        view.can_show_game = false;
        view.can_log_in = true;
        view.can_relog = false;
        view.can_log_out = false;

        let out = run_frame(&ctx, size, true, &bot, &view);
        let texts = collect_texts(&out).join("\n");
        assert!(texts.contains("Disconnected · retrying relogin…"));
        assert!(texts.contains("Log in again"));
        assert!(!texts.contains("Show game"), "Headless Lite must omit Show game");
    }

    #[test]
    fn wide_and_narrow_vault_sub_views_render_bag_bank_enhancements_and_save_loadout_overwrite() {
        let bot = Bot::new();
        let ctx = Context::default();
        theme::install(&ctx);
        let size = vec2(1280.0, 760.0);
        let view = sample_in_game_view(CockpitBackend::Standard, false);

        // Wide: click Vault -> verify 3-way sub-switch (Drops & Quests | Bag | Bank).
        let out = run_frame(&ctx, size, true, &bot, &view);
        let vault_chip = find_text_rect(&out, "Vault (3)").expect("Vault chip rendered");
        let vault_out = click_pos(&ctx, size, &bot, &view, vault_chip.center());
        let vault_texts = collect_texts(&vault_out).join("\n");
        assert!(vault_texts.contains("Drops & Quests"));
        assert!(vault_texts.contains("Bag (12/80)"));
        assert!(vault_texts.contains("Bank (Not loaded)"));

        // Switch to Bag: shows Equipped strip, enhancement badge, Equip & To Bank, Save loadout….
        let bag_chip = find_text_rect(&vault_out, "Bag (12/80)").expect("Bag chip rendered");
        let bag_out = click_pos(&ctx, size, &bot, &view, bag_chip.center());
        let bag_texts = collect_texts(&bag_out).join("\n");
        assert!(bag_texts.contains("Equipped"));
        assert!(bag_texts.contains("Necrotic Sword of Doom"));
        assert!(bag_texts.contains("Lv 100 Dauntless"));
        assert!(bag_texts.contains("Save loadout…"));
        assert!(bag_texts.contains("Bank AC misc"));

        // Clicking Equip while a script runs prompts the inline danger confirmation strip.
        let equip_rect = find_text_rect(&bag_out, "Equip").expect("Equip button in Bag");
        let _ = click_pos(&ctx, size, &bot, &view, equip_rect.center());
        let after_equip = run_frame(&ctx, size, true, &bot, &view);
        assert!(
            collect_texts(&after_equip)
                .join("\n")
                .contains("Stop VoidHighlord & equip \"Necrotic Sword of Doom\"?")
        );

        // Open Save loadout… form and type an existing loadout name ("Farm") -> prompts inline overwrite.
        let save_toggle = find_text_rect(&bag_out, "Save loadout…").expect("Save loadout… button");
        let _ = click_pos(&ctx, size, &bot, &view, save_toggle.center());
        ctx.data_mut(|d| {
            let mut draft = d.get_temp::<CockpitDraft>(draft_id(&bot)).unwrap_or_default();
            draft.save_loadout_open = true;
            draft.save_loadout_name = "Farm".into();
            draft.save_loadout_scope = CockpitLoadoutScope::Account;
            d.insert_temp(draft_id(&bot), draft);
        });
        let form_out = run_frame(&ctx, size, true, &bot, &view);
        let save_btn = find_text_rect(&form_out, "Save").expect("Save button in inline form");
        let _ = click_pos(&ctx, size, &bot, &view, save_btn.center());
        let ow_out = run_frame(&ctx, size, true, &bot, &view);
        assert!(
            collect_texts(&ow_out)
                .join("\n")
                .contains("Replace existing \"Farm\" in this account?"),
            "saving an existing loadout name must prompt inline overwrite"
        );

        // Reopening Save loadout… while a prior save's success outcome is still visible must NOT
        // immediately close the form; only a newer `loadout_save_seq` closes it.
        let mut after_save_view = view.clone();
        after_save_view.vault.loadout_save_seq = 1;
        after_save_view.outcome = Some(CockpitOutcome {
            area: CockpitOutcomeArea::Loadouts,
            text: "Saved loadout \"Farm\"".into(),
            tint: CockpitTone::Success,
        });
        ctx.data_mut(|d| {
            let mut draft = d.get_temp::<CockpitDraft>(draft_id(&bot)).unwrap_or_default();
            draft.save_loadout_open = true;
            draft.seen_loadout_save_seq = 1;
            draft.save_loadout_name = "Boss".into();
            d.insert_temp(draft_id(&bot), draft);
        });
        let _ = run_frame(&ctx, size, true, &bot, &after_save_view);
        let reopened = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert!(
            reopened.save_loadout_open,
            "reopening Save loadout… within OUTCOME_TTL must stay open"
        );
        after_save_view.vault.loadout_save_seq = 2;
        let _ = run_frame(&ctx, size, true, &bot, &after_save_view);
        let closed = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert!(
            !closed.save_loadout_open,
            "advancing loadout_save_seq must close the Save loadout form"
        );

        // Enabling Streamer Mode scrubs unsaved loadout-name draft and closes the form.
        ctx.data_mut(|d| {
            let mut draft = d.get_temp::<CockpitDraft>(draft_id(&bot)).unwrap_or_default();
            draft.save_loadout_open = true;
            draft.save_loadout_name = "Secret".into();
            d.insert_temp(draft_id(&bot), draft);
        });
        let masked = sample_in_game_view(CockpitBackend::Standard, true);
        let _ = run_frame(&ctx, size, true, &bot, &masked);
        let scrubbed = ctx.data(|d| d.get_temp::<CockpitDraft>(draft_id(&bot))).unwrap();
        assert!(!scrubbed.save_loadout_open);
        assert!(scrubbed.save_loadout_name.is_empty());

        // Switch to Bank: shows cached wearables preview + Load bank prompt with enhancement name,
        // and omits the AC category chip until Bank is loaded.
        let bank_chip = find_text_rect(&vault_out, "Bank (Not loaded)").expect("Bank chip rendered");
        let bank_out = click_pos(&ctx, size, &bot, &view, bank_chip.center());
        let bank_texts = collect_texts(&bank_out).join("\n");
        assert!(bank_texts.contains("Load bank"));
        assert!(bank_texts.contains("Vainglory Cape"));
        assert!(bank_texts.contains("Lv 100 Vainglory"));
        assert!(
            !collect_texts(&bank_out).iter().any(|t| t == "AC"),
            "AC category chip must be omitted on unloaded Bank preview"
        );

        // Zero-match server search on an unloaded Bank preview must keep the search box, Clear
        // button, and "No items matched" message visible so the user can clear the filter.
        let mut zero_bank_view = view.clone();
        zero_bank_view.vault.bank_loaded = false;
        zero_bank_view.vault.bank_items.clear();
        zero_bank_view.vault.bank_total = 0;
        zero_bank_view.vault.bank_search = "nonexistent".into();
        let zero_bank_out = run_frame(&ctx, size, true, &bot, &zero_bank_view);
        let zero_bank_texts = collect_texts(&zero_bank_out).join("\n");
        assert!(
            zero_bank_texts.contains("Clear"),
            "Clear button must remain visible on zero-match unloaded Bank search"
        );
        assert!(
            zero_bank_texts.contains("No items matched \"nonexistent\"."),
            "zero-match message must remain visible on unloaded Bank search"
        );

        // Narrow Vault & Opts: 4-way sub-switch includes Opts.
        let n_ctx = Context::default();
        theme::install(&n_ctx);
        n_ctx.data_mut(|d| {
            d.insert_temp(
                draft_id(&bot),
                CockpitDraft {
                    narrow_pane: CockpitPane::Vault,
                    ..CockpitDraft::default()
                },
            );
        });
        let n_out = run_frame(&n_ctx, vec2(720.0, 520.0), true, &bot, &view);
        let n_texts = collect_texts(&n_out).join("\n");
        for sub in ["Drops & Quests", "Bag (12/80)", "Bank (Not loaded)", "Opts"] {
            assert!(n_texts.contains(sub), "missing Narrow Vault sub-tab {sub}");
        }
    }
}
