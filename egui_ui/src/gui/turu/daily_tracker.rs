//! Plugins > Daily Tracker: tracks daily, weekly, and ultra boss quest completion for this tab,
//! lets users pin, hide, override scripts via Search Scripts, add custom quests, and run one
//! script or queue remaining scripts into Scheduler.

use super::theme::{ACCENT, CARD, DANGER, EDGE, INSET, MUTED, ON_ACCENT, SMALL_RADIUS, SUCCESS, TEXT, WARNING};
use super::widgets::{self, Kind};
use crate::models::daily_tracker::{
    self as model, CadenceView, CategoryView, DailyTrackerAct, DailyTrackerView, QuestNameAnswer, QuestStatusView,
    TrackedQuestView,
};
use crate::models::scheduler::Tint;
use egui::{
    Align, Atom, Color32, ComboBox, Context, CornerRadius, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea,
    Shape, Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use turu_bot::Bot;

/// The smallest the window resizes to, VibeSkua's: quest names keep room beside their buttons.
const MIN_SIZE: Vec2 = vec2(440.0, 500.0);
/// Queue remaining, Refresh and Add in a row; the summary goes above them when it has no room left.
const HEADER_BUTTONS_WIDTH: f32 = 280.0;
/// A message's ×.
const DISMISS_WIDTH: f32 = 28.0;
const ROW_HEIGHT: f32 = 26.0;
/// A row narrower than this (an app window smaller than [`MIN_SIZE`]) leaves its quest ID to ⋯.
const ROW_ID_MIN_WIDTH: f32 = 360.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum CadenceFilter {
    #[default]
    All,
    Daily,
    Weekly,
    Ultra,
}

impl CadenceFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::Ultra => "Ultra",
        }
    }

    fn matches(self, q: &TrackedQuestView) -> bool {
        match self {
            Self::All => true,
            Self::Daily => q.cadence == CadenceView::Daily && !matches!(q.category, CategoryView::UltraDaily),
            Self::Weekly => q.cadence == CadenceView::Weekly && !matches!(q.category, CategoryView::UltraWeekly),
            Self::Ultra => matches!(q.category, CategoryView::UltraDaily | CategoryView::UltraWeekly),
        }
    }
}

/// Destination for a script picked from Search Scripts.
#[derive(Clone)]
enum PickTarget {
    QuestOverride(i64),
    CustomForm,
}

#[derive(Default)]
struct CustomForm {
    open: bool,
    id_text: String,
    name: String,
    cadence: Option<CadenceView>,
    script: String,
    member_only: bool,
    looking_up: bool,
    error: Option<String>,
}

impl CustomForm {
    fn cadence(&self) -> CadenceView {
        self.cadence.unwrap_or(CadenceView::Daily)
    }

    fn reset(&mut self) {
        self.id_text.clear();
        self.name.clear();
        self.cadence = Some(CadenceView::Daily);
        self.script.clear();
        self.member_only = false;
        self.looking_up = false;
        self.error = None;
    }
}

pub struct DailyTrackerWindow {
    was_open: bool,
    filter: CadenceFilter,
    search: String,
    hide_done: bool,
    show_hidden: bool,
    collapsed: BTreeSet<CategoryView>,
    loo_expanded_override: Option<bool>,
    form: CustomForm,
    ui_error: Option<String>,
    pending_pick: Option<crate::host::Answer>,
    picked_slot: Arc<Mutex<Option<(PickTarget, String)>>>,
    lookup_slot: Arc<Mutex<Option<QuestNameAnswer>>>,
}

impl Default for DailyTrackerWindow {
    fn default() -> Self {
        Self {
            was_open: false,
            filter: CadenceFilter::All,
            search: String::new(),
            hide_done: false,
            show_hidden: false,
            collapsed: BTreeSet::new(),
            loo_expanded_override: None,
            form: CustomForm::default(),
            ui_error: None,
            pending_pick: None,
            picked_slot: Arc::new(Mutex::new(None)),
            lookup_slot: Arc::new(Mutex::new(None)),
        }
    }
}

impl DailyTrackerWindow {
    /// Returns a Search Scripts pick request when the user clicked `Search scripts…`.
    pub fn take_script_search(&mut self) -> Option<crate::host::Answer> {
        self.pending_pick.take()
    }

    fn start_script_pick(&mut self, target: PickTarget) {
        let slot = self.picked_slot.clone();
        self.pending_pick = Some(Box::new(move |picked| {
            if let Some(path) = picked
                && let Ok(mut guard) = slot.lock()
            {
                *guard = Some((target, path.to_string_lossy().into_owned()));
            }
        }));
    }

    fn dispatch(&mut self, bot: &Arc<Bot>, act: DailyTrackerAct) {
        self.ui_error = None;
        if let Err(e) = model::act(bot, act) {
            self.ui_error = Some(e);
        }
    }

    fn apply_picked_script(&mut self, bot: &Arc<Bot>) {
        let picked = self.picked_slot.lock().ok().and_then(|mut g| g.take());
        let Some((target, path)) = picked else {
            return;
        };
        let normalized = model::normalize_script_path(bot, &path);
        match target {
            PickTarget::QuestOverride(id) => {
                let _ = model::act(
                    bot,
                    DailyTrackerAct::SetScriptOverride {
                        id,
                        script: Some(normalized),
                    },
                );
            }
            PickTarget::CustomForm => {
                self.form.script = normalized;
                self.form.open = true;
            }
        }
    }

    fn apply_lookup_result(&mut self) {
        let answer = self.lookup_slot.lock().ok().and_then(|mut g| g.take());
        let Some(answer) = answer else {
            return;
        };
        self.form.looking_up = false;
        if let Some(name) = answer.name {
            self.form.name = name;
            self.form.error = None;
        } else {
            self.form.error = Some(format!(
                "Quest #{} not found in QuestData.json (enter a name manually).",
                answer.id
            ));
        }
    }

    fn spawn_lookup(&mut self, bot: &Arc<Bot>, id: i64) {
        self.form.looking_up = true;
        self.form.error = None;
        let slot = self.lookup_slot.clone();
        crate::turu::spawn_action_for(bot.clone(), "Daily Tracker lookup", move |bot| {
            let answer = model::act(bot, DailyTrackerAct::LookupQuestName { id })
                .ok()
                .and_then(|v| serde_json::from_value::<QuestNameAnswer>(v).ok())
                .unwrap_or(QuestNameAnswer { id, name: None });
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(answer);
            }
            Ok(())
        });
    }

    pub fn show(&mut self, ctx: &Context, open: &mut bool) {
        let opened = *open && !self.was_open;
        let closed = !*open && self.was_open;
        self.was_open = *open;

        if closed {
            let bot = crate::turu::bot();
            let _ = model::act(&bot, DailyTrackerAct::Close);
            return;
        }
        if !*open {
            return;
        }

        let bot = crate::turu::bot();
        if opened {
            let _ = model::act(&bot, DailyTrackerAct::Open);
        } else {
            model::tick_auto_refresh(&bot);
        }
        self.apply_picked_script(&bot);
        self.apply_lookup_result();

        let view = model::view(&bot);
        let mut window = super::window(ctx, "Daily Tracker", [580.0, 620.0], 4)
            .min_size(ctx, MIN_SIZE)
            .open(open);
        let area = super::window_area(ctx);
        if widgets::touch() && (area.width() < 620.0 || area.height() < 520.0) {
            window = window.sheet(ctx);
        }
        window.show(ctx, |ui| self.ui(ui, &bot, &view));

        if view.refreshing || view.downloading.is_some() || self.form.looking_up {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn ui(&mut self, ui: &mut Ui, bot: &Arc<Bot>, view: &DailyTrackerView) {
        self.header_bar(ui, bot, view);
        ui.add_space(6.0);

        if let Some(err) = self.ui_error.clone() {
            self.note_banner(ui, bot, &err, DANGER);
            ui.add_space(6.0);
        } else if let Some(note) = &view.note {
            self.note_banner(ui, bot, &note.text, tint_color(note.tint));
            ui.add_space(6.0);
        }

        if !view.logged_in {
            self.logged_out_banner(ui);
            ui.add_space(6.0);
        }

        self.filter_bar(ui, bot, view);
        ui.add_space(6.0);

        if self.form.open {
            self.custom_form_card(ui, bot);
            ui.add_space(6.0);
        }

        ScrollArea::vertical()
            .id_salt("daily_tracker_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.quest_list(ui, bot, view);
            });
    }

    /// What's left, and the buttons on its right, or under it in a narrow window. Returns where
    /// both are.
    fn header_bar(&mut self, ui: &mut Ui, bot: &Arc<Bot>, view: &DailyTrackerView) -> (Rect, Rect) {
        let summary = if !view.logged_in {
            "Logged out".to_owned()
        } else if view.refreshing && !view.checked {
            "Checking quests…".to_owned()
        } else if view.remaining_count == 0 && view.checked {
            format!("All done · {} completed", view.completed_count)
        } else {
            format!("{} left · {} done", view.remaining_count, view.completed_count)
        };
        let summary = RichText::new(summary).strong().size(14.0).color(TEXT);
        let summary = egui::WidgetText::from(summary).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let room = ui.available_width() - HEADER_BUTTONS_WIDTH - ui.spacing().item_spacing.x;
        let narrow = summary.size().x > room;
        let buttons = |this: &mut Self, ui: &mut Ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                this.header_buttons(ui, bot, view);
                ui.min_rect()
            })
            .inner
        };
        // In a row either way, or right-to-left would take all the height the window offers.
        if narrow {
            let text = ui.label(summary).rect;
            (text, ui.horizontal(|ui| buttons(self, ui)).inner)
        } else {
            ui.horizontal(|ui| (ui.label(summary).rect, buttons(self, ui))).inner
        }
    }

    fn header_buttons(&mut self, ui: &mut Ui, bot: &Arc<Bot>, view: &DailyTrackerView) {
        let add_label = if self.form.open { "Close" } else { "+ Add" };
        if widgets::button(ui, add_label, Kind::Outline, true, vec2(62.0, 26.0), "").clicked() {
            self.form.open = !self.form.open;
            self.form.error = None;
        }

        let refresh_label = if view.refreshing { "Checking…" } else { "Refresh" };
        let refresh_enabled = view.logged_in && !view.refreshing;
        let refresh_tip = if !view.logged_in {
            "Log in first"
        } else {
            "Refresh in progress"
        };
        if widgets::button(
            ui,
            refresh_label,
            Kind::Normal,
            refresh_enabled,
            vec2(76.0, 26.0),
            refresh_tip,
        )
        .clicked()
        {
            let _ = model::act(bot, DailyTrackerAct::Refresh);
        }

        if widgets::button(
            ui,
            "Queue remaining",
            Kind::Primary,
            view.queue_remaining.enabled,
            vec2(118.0, 26.0),
            &view.queue_remaining.reason,
        )
        .clicked()
        {
            self.dispatch(bot, DailyTrackerAct::QueueRemaining { category: None });
        }
    }

    fn note_banner(&mut self, ui: &mut Ui, bot: &Arc<Bot>, text: &str, color: Color32) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                // As tall as its text: right-to-left would take all the height the window offers.
                ui.horizontal_top(|ui| {
                    let width = (ui.available_width() - DISMISS_WIDTH - ui.spacing().item_spacing.x).max(0.0);
                    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(width);
                        ui.add(egui::Label::new(RichText::new(text).color(color).size(12.0)).wrap());
                    });
                    if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                        self.ui_error = None;
                        let _ = model::act(bot, DailyTrackerAct::Dismiss);
                    }
                });
            });
    }

    fn logged_out_banner(&self, ui: &mut Ui) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Log in to check daily, weekly, and ultra progress. You can still customize your list below.",
                        )
                        .color(MUTED)
                        .size(12.0),
                    )
                    .wrap(),
                );
            });
    }

    fn filter_bar(&mut self, ui: &mut Ui, bot: &Arc<Bot>, view: &DailyTrackerView) {
        ui.horizontal_wrapped(|ui| {
            for tab in [
                CadenceFilter::All,
                CadenceFilter::Daily,
                CadenceFilter::Weekly,
                CadenceFilter::Ultra,
            ] {
                let selected = self.filter == tab;
                let fill = if selected { ACCENT } else { CARD };
                let text_color = if selected { ON_ACCENT } else { TEXT };
                let btn = egui::Button::new(RichText::new(tab.label()).color(text_color).size(12.0))
                    .fill(fill)
                    .stroke(Stroke::new(1.0, if selected { ACCENT } else { EDGE }))
                    .corner_radius(CornerRadius::same(SMALL_RADIUS))
                    .min_size(vec2(50.0, 24.0));
                if ui.add(btn).clicked() {
                    self.filter = tab;
                }
            }
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // The search gives way to the checkboxes beside it; what still doesn't fit wraps.
            let others = if view.hidden_count == 0 {
                100.0
            } else if self.show_hidden {
                270.0
            } else {
                190.0
            };
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .desired_width((ui.available_width() - others).clamp(120.0, 180.0))
                    .hint_text("Search quests…"),
            );
            ui.checkbox(&mut self.hide_done, "Hide done");
            if view.hidden_count > 0 {
                ui.checkbox(&mut self.show_hidden, format!("Hidden ({})", view.hidden_count));
                if self.show_hidden && ui.small_button("Unhide all").clicked() {
                    self.show_hidden = false;
                    let _ = model::act(bot, DailyTrackerAct::UnhideAll);
                }
            } else {
                self.show_hidden = false;
            }
        });
    }

    fn custom_form_card(&mut self, ui: &mut Ui, bot: &Arc<Bot>) {
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(RichText::new("Add custom quest").strong().size(13.0));
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label("Quest ID");
                    ui.add(
                        TextEdit::singleline(&mut self.form.id_text)
                            .desired_width(72.0)
                            .hint_text("e.g. 8653"),
                    );
                    let lookup_label = if self.form.looking_up {
                        "Looking up…"
                    } else {
                        "Lookup"
                    };
                    if widgets::button(
                        ui,
                        lookup_label,
                        Kind::Normal,
                        !self.form.looking_up,
                        vec2(66.0, 24.0),
                        "Looking up quest name",
                    )
                    .clicked()
                    {
                        match self.form.id_text.trim().parse::<i64>() {
                            Ok(id) if id > 0 => self.spawn_lookup(bot, id),
                            _ => {
                                self.form.error = Some("Enter a positive quest ID first.".into());
                            }
                        }
                    }

                    ui.label("Name");
                    ui.add(
                        TextEdit::singleline(&mut self.form.name)
                            .desired_width(180.0)
                            .hint_text("Quest name"),
                    );
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let mut cadence = self.form.cadence();
                    ComboBox::from_id_salt("daily_tracker_custom_cadence")
                        .selected_text(match cadence {
                            CadenceView::Daily => "Daily",
                            CadenceView::Weekly => "Weekly",
                            CadenceView::OneTimeChain => "Chain",
                        })
                        .width(84.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut cadence, CadenceView::Daily, "Daily");
                            ui.selectable_value(&mut cadence, CadenceView::Weekly, "Weekly");
                        });
                    self.form.cadence = Some(cadence);

                    ui.checkbox(&mut self.form.member_only, "Member only");

                    ui.label("Script");
                    ui.add(
                        TextEdit::singleline(&mut self.form.script)
                            .desired_width(170.0)
                            .hint_text("optional (e.g. dailies/...)"),
                    );
                    if widgets::button(ui, "Search scripts…", Kind::Outline, true, vec2(104.0, 24.0), "").clicked() {
                        self.start_script_pick(PickTarget::CustomForm);
                    }
                });

                if let Some(err) = &self.form.error {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(err).color(DANGER).size(12.0)).wrap());
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if widgets::button(ui, "Add quest", Kind::Primary, true, vec2(84.0, 26.0), "").clicked() {
                        match self.form.id_text.trim().parse::<i64>() {
                            Ok(id) => {
                                let script = (!self.form.script.trim().is_empty()).then(|| self.form.script.clone());
                                match model::act(
                                    bot,
                                    DailyTrackerAct::AddCustom {
                                        id,
                                        name: self.form.name.clone(),
                                        cadence: self.form.cadence(),
                                        script,
                                        member_only: self.form.member_only,
                                    },
                                ) {
                                    Ok(_) => {
                                        self.form.reset();
                                        self.form.open = false;
                                    }
                                    Err(e) => self.form.error = Some(e),
                                }
                            }
                            Err(_) => self.form.error = Some("Enter a valid numeric quest ID.".into()),
                        }
                    }
                    if widgets::button(ui, "Cancel", Kind::Outline, true, vec2(66.0, 26.0), "").clicked() {
                        self.form.reset();
                        self.form.open = false;
                    }
                });
            });
    }

    fn quest_list(&mut self, ui: &mut Ui, bot: &Arc<Bot>, view: &DailyTrackerView) {
        let query = self.search.trim().to_ascii_lowercase();
        let categories = [
            CategoryView::Resources,
            CategoryView::Classes,
            CategoryView::LordOfOrder,
            CategoryView::UltraDaily,
            CategoryView::UltraWeekly,
            CategoryView::Custom,
        ];

        let mut shown_any = false;
        for category in categories {
            let items: Vec<&TrackedQuestView> = view
                .quests
                .iter()
                .filter(|q| q.category == category)
                .filter(|q| self.show_hidden || !q.hidden)
                .filter(|q| self.filter.matches(q))
                .filter(|q| {
                    query.is_empty()
                        || q.name.to_ascii_lowercase().contains(&query)
                        || q.id.to_string().contains(&query)
                })
                .filter(|q| !(self.hide_done && view.logged_in && q.status == QuestStatusView::Completed))
                .collect();

            if items.is_empty() {
                continue;
            }

            shown_any = true;
            if category == CategoryView::LordOfOrder {
                self.lord_of_order_section(ui, bot, view, &items);
            } else {
                self.category_section(ui, bot, view, category, &items);
            }
            ui.add_space(6.0);
        }

        if !shown_any {
            Frame::NONE
                .fill(CARD)
                .stroke(Stroke::new(1.0, EDGE))
                .corner_radius(CornerRadius::same(SMALL_RADIUS))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let msg = if self.hide_done && view.logged_in && view.remaining_count == 0 {
                        "All tracked quests are complete."
                    } else {
                        "No quests match the current filter."
                    };
                    ui.label(RichText::new(msg).color(MUTED));
                });
        }
    }

    fn lord_of_order_section(
        &mut self,
        ui: &mut Ui,
        bot: &Arc<Bot>,
        view: &DailyTrackerView,
        items: &[&TrackedQuestView],
    ) {
        let expanded = self.loo_expanded_override.unwrap_or(!view.loo_done);
        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let color = if view.loo_done { MUTED } else { ACCENT };
                    if section_heading(ui, expanded, "Lord of Order", color) {
                        self.loo_expanded_override = Some(!expanded);
                    }

                    if view.logged_in {
                        let color = if view.loo_done { SUCCESS } else { MUTED };
                        let label = if view.loo_done {
                            format!("{}/{} Done", view.loo_completed, view.loo_total)
                        } else {
                            format!("{}/{}", view.loo_completed, view.loo_total)
                        };
                        ui.label(RichText::new(label).color(color).size(12.0));
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !view.loo_done
                            && widgets::button(
                                ui,
                                "Run",
                                Kind::Primary,
                                view.run_control.enabled,
                                vec2(54.0, 24.0),
                                &view.run_control.reason,
                            )
                            .clicked()
                        {
                            self.dispatch(bot, DailyTrackerAct::RunLordOfOrder);
                        }
                    });
                });

                if expanded {
                    ui.add_space(4.0);
                    for q in items {
                        self.quest_row(ui, bot, view, q, false);
                    }
                }
            });
    }

    fn category_section(
        &mut self,
        ui: &mut Ui,
        bot: &Arc<Bot>,
        view: &DailyTrackerView,
        category: CategoryView,
        items: &[&TrackedQuestView],
    ) {
        let collapsed = self.collapsed.contains(&category);
        let runnable_in_cat = items
            .iter()
            .filter(|q| !q.hidden && !q.member_locked && q.status == QuestStatusView::Incomplete && q.script.is_some())
            .count();
        let done_in_cat = items
            .iter()
            .filter(|q| !q.hidden && !q.member_locked && q.status == QuestStatusView::Completed)
            .count();
        let active_total = items.iter().filter(|q| !q.hidden && !q.member_locked).count();

        Frame::NONE
            .fill(CARD)
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(CornerRadius::same(SMALL_RADIUS))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if section_heading(ui, !collapsed, category.label(), ACCENT) {
                        if collapsed {
                            self.collapsed.remove(&category);
                        } else {
                            self.collapsed.insert(category);
                        }
                    }

                    if view.logged_in && active_total > 0 {
                        let color = if done_in_cat == active_total { SUCCESS } else { MUTED };
                        ui.label(
                            RichText::new(format!("{done_in_cat}/{active_total}"))
                                .color(color)
                                .size(12.0),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if runnable_in_cat >= 2 {
                            let can_queue = view.queue_remaining.enabled;
                            if widgets::button(
                                ui,
                                "Queue",
                                Kind::Outline,
                                can_queue,
                                vec2(58.0, 22.0),
                                &view.queue_remaining.reason,
                            )
                            .clicked()
                            {
                                self.dispatch(
                                    bot,
                                    DailyTrackerAct::QueueRemaining {
                                        category: Some(category),
                                    },
                                );
                            }
                        }
                    });
                });

                if !collapsed {
                    ui.add_space(4.0);
                    for q in items {
                        self.quest_row(ui, bot, view, q, true);
                    }
                }
            });
    }

    fn quest_row(
        &mut self,
        ui: &mut Ui,
        bot: &Arc<Bot>,
        view: &DailyTrackerView,
        q: &TrackedQuestView,
        show_run_btn: bool,
    ) {
        let dimmed = q.hidden
            || q.member_locked
            || (view.logged_in && matches!(q.status, QuestStatusView::Completed | QuestStatusView::Locked));
        let name_color = if dimmed { MUTED } else { TEXT };

        // Lay out fixed right-side controls first so long quest names truncate cleanly without
        // clipping the status badge, Run button, or overflow menu off the right edge.
        // At a height of its own: right-to-left takes all the height it is offered, which made the
        // first row as tall as the list.
        let size = vec2(ui.available_width(), ROW_HEIGHT);
        let show_id = size.x >= ROW_ID_MIN_WIDTH;
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_height(ROW_HEIGHT);
            ui.menu_button("⋯", |ui| {
                if !show_id {
                    ui.label(RichText::new(format!("#{}", q.id)).color(MUTED).size(11.0));
                }
                if let Some(script) = &q.script {
                    ui.label(RichText::new(script).color(MUTED).size(11.0));
                    ui.separator();
                }
                if q.script.is_some()
                    && ui
                        .add_enabled(view.queue_control.enabled, egui::Button::new("Queue in Scheduler"))
                        .on_disabled_hover_text(&view.queue_control.reason)
                        .clicked()
                {
                    self.dispatch(bot, DailyTrackerAct::QueueQuest { id: q.id });
                    ui.close();
                }
                if ui.button("Search scripts…").clicked() {
                    self.start_script_pick(PickTarget::QuestOverride(q.id));
                    ui.close();
                }
                if q.script_overridden && ui.button("Reset script").clicked() {
                    let _ = model::act(bot, DailyTrackerAct::SetScriptOverride { id: q.id, script: None });
                    ui.close();
                }
                ui.separator();
                if ui.button(if q.pinned { "Unpin" } else { "Pin to top" }).clicked() {
                    let _ = model::act(bot, DailyTrackerAct::TogglePin { id: q.id });
                    ui.close();
                }
                if ui.button(if q.hidden { "Unhide" } else { "Hide" }).clicked() {
                    let _ = model::act(
                        bot,
                        DailyTrackerAct::SetHidden {
                            id: q.id,
                            hidden: !q.hidden,
                        },
                    );
                    ui.close();
                }
                if q.custom && ui.button("Remove custom quest").clicked() {
                    let _ = model::act(bot, DailyTrackerAct::RemoveCustom { id: q.id });
                    ui.close();
                }
            });

            if show_run_btn
                && view.logged_in
                && !q.member_locked
                && !q.hidden
                && q.status == QuestStatusView::Incomplete
                && q.script.is_some()
                && widgets::button(
                    ui,
                    "Run",
                    Kind::Normal,
                    view.run_control.enabled,
                    vec2(48.0, 22.0),
                    &view.run_control.reason,
                )
                .clicked()
            {
                self.dispatch(bot, DailyTrackerAct::RunQuest { id: q.id });
            }

            if view.logged_in {
                if q.member_locked {
                    status_pill(ui, "Member", MUTED);
                } else {
                    let (label, color) = match q.status {
                        QuestStatusView::Completed => ("Done", SUCCESS),
                        QuestStatusView::Incomplete => ("Left", WARNING),
                        QuestStatusView::Checking => ("Checking", MUTED),
                        QuestStatusView::Locked => ("Locked", MUTED),
                        QuestStatusView::Unknown => ("Unknown", WARNING),
                    };
                    status_pill(ui, label, color);
                }
            }

            if q.hidden {
                status_pill(ui, "Hidden", MUTED);
            }
            if q.member_only {
                status_pill(ui, "Mem", if q.member_locked { MUTED } else { ACCENT });
            }
            if show_id {
                ui.label(RichText::new(format!("#{}", q.id)).color(MUTED).size(11.0));
            }

            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if q.pinned {
                    ui.label(RichText::new("•").color(ACCENT).strong());
                }
                ui.add(egui::Label::new(RichText::new(&q.name).color(name_color)).truncate());
            });
        });
    }
}

/// A category's name with its arrow, drawn (no font Turu ships has ▸). Whether it was clicked.
fn section_heading(ui: &mut Ui, expanded: bool, label: &str, color: Color32) -> bool {
    let arrow = Id::new("daily_tracker_arrow");
    let text = RichText::new(label).strong().color(color);
    let shown = egui::Button::new((Atom::custom(arrow, vec2(10.0, 10.0)), text))
        .frame(false)
        .atom_ui(ui);
    if let Some(rect) = shown.rect(arrow) {
        let c = rect.center();
        let points = if expanded {
            [(-4.0, -2.5), (4.0, -2.5), (0.0, 3.0)]
        } else {
            [(-2.5, -4.0), (3.0, 0.0), (-2.5, 4.0)]
        };
        let points = points.iter().map(|(x, y)| pos2(c.x + x, c.y + y)).collect();
        ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
    }
    shown.response.clicked()
}

fn status_pill(ui: &mut Ui, label: &str, color: Color32) {
    Frame::NONE
        .fill(INSET)
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).color(color).size(11.0));
        });
}

fn tint_color(tint: Tint) -> Color32 {
    match tint {
        Tint::Plain => TEXT,
        Tint::Muted => MUTED,
        Tint::Success => SUCCESS,
        Tint::Warning => WARNING,
        Tint::Danger => DANGER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lays `add` out in a room `width` wide and 600 tall, as the window offers.
    fn lay_out<R>(width: f32, mut add: impl FnMut(&mut Ui) -> R) -> R {
        let ctx = Context::default();
        super::super::theme::install(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 1000.0))),
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(input, |ui| {
            ui.allocate_ui(vec2(width, 600.0), |ui| result = Some(add(ui)));
        });
        output.textures_delta.clear();
        result.expect("laid out")
    }

    /// The tracker of a character logged in, with quests left.
    fn logged_in() -> (Arc<Bot>, DailyTrackerView) {
        let bot = crate::turu::bot();
        let mut view = model::view(&bot);
        view.logged_in = true;
        view.checked = true;
        view.remaining_count = 21;
        view.completed_count = 11;
        for q in &mut view.quests {
            q.status = QuestStatusView::Incomplete;
        }
        (bot, view)
    }

    /// Right-to-left rows take all the height they are offered unless told not to.
    #[test]
    fn rows_and_messages_are_as_tall_as_their_content() {
        let (bot, view) = logged_in();
        let mut window = DailyTrackerWindow::default();
        for width in [276.0, 416.0, 556.0, 1076.0] {
            let row = lay_out(width, |ui| {
                window.quest_row(ui, &bot, &view, &view.quests[0], true);
                ui.min_rect().height()
            });
            assert!(row <= ROW_HEIGHT + 4.0, "at {width}: a row {row} tall");
            let message = "Couldn't download dailies/MineCrafting.ts: connection refused. Try again.";
            let banner = lay_out(width, |ui| {
                window.note_banner(ui, &bot, message, DANGER);
                ui.min_rect()
            });
            assert!(
                banner.height() <= 80.0,
                "at {width}: a message {} tall",
                banner.height()
            );
            assert!(
                banner.width() <= width + 1.0,
                "at {width}: a message {} wide",
                banner.width()
            );
        }
    }

    /// The buttons never cover what's left, and the filters never widen the window.
    #[test]
    fn controls_fit_narrow_windows() {
        let (bot, mut view) = logged_in();
        view.hidden_count = 3;
        let mut window = DailyTrackerWindow {
            show_hidden: true,
            ..Default::default()
        };
        for width in [280.0, 356.0, 416.0, 556.0] {
            let (text, buttons) = lay_out(width, |ui| window.header_bar(ui, &bot, &view));
            assert!(!text.intersects(buttons), "at {width}: {text:?} under {buttons:?}");
            assert!(buttons.width() <= width + 1.0, "at {width}: buttons {buttons:?}");
            let filters = lay_out(width, |ui| {
                window.filter_bar(ui, &bot, &view);
                ui.min_rect().width()
            });
            assert!(filters <= width + 1.0, "at {width}: filters {filters} wide");
        }
    }
}
