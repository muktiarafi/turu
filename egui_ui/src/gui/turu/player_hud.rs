//! Combat > Player HUD (Turu's): the class, HP and MP of the players in your cell, in a small panel over
//! the game (`turu_bot::vitals` follows the numbers). It starts on the left under the game's portrait of you; dragged
//! elsewhere it stays there (`AppSettings::player_hud_pos`), and a double-click puts it back. Its
//! size, shared with Target Auras, is `AppSettings::hud_size` (Options > Application > HUD Size):
//! every length of the panel below is at 100 %, scaled by [`Hud`]; the tooltip of a name or class cut
//! short stays at the UI's size, as egui's own tooltips.

use super::theme::{DANGER, EDGE, MANA, MUTED, PANEL, SMALL_RADIUS, SUCCESS, TEXT, TRACK, WARNING};
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, Context, CornerRadius, CursorIcon, FontId, Id, LayerId, Order, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextFormat, Vec2, pos2, vec2,
};
use std::time::Duration;
use turu_bot::vitals::{RoomVitals, Vital};

const WIDTH: f32 = 256.0;
pub(super) const PAD: f32 = 8.0;
/// The name column, wide enough for "ShadowWeaver of Time" (the few longer classes are cut); the
/// bars take what's left of the row but the figures.
const NAME_WIDTH: f32 = 122.0;
/// Room for "12.3k" or "Dead".
const VALUE_WIDTH: f32 = 34.0;
const GAP: f32 = 6.0;
const HP_BAR: f32 = 5.0;
const MP_BAR: f32 = 3.0;
/// A player's two lines: the name with HP, then the class with MP.
pub(super) const LINE: f32 = 14.0;
const ROW_GAP: f32 = 5.0;
const HEADER: f32 = 18.0;
/// Rows shown before "+N more" (fewer on a short screen, a phone held sideways).
const MAX_ROWS: usize = 8;
const MAX_ROWS_SHORT: usize = 5;
/// Where the game's portrait of you ends, down its height (AQW draws it in the top-left
/// corner, about 100 of the stage's 550 pixels high).
pub(super) const UNDER_PORTRAIT: f32 = 0.2;

pub fn show(ctx: &Context) {
    let bot = crate::turu::bot();
    // Not in Grid View (a shell's client draws it with `shell_tiles`) or Headless Mode.
    if !bot.settings.read().show_player_hud
        || crate::grid::on()
        || !crate::grid::shell_tiles().is_empty()
        || crate::turu::headless_mode()
    {
        return;
    }
    // The numbers change between frames the UI would otherwise skip.
    ctx.request_repaint_after(Duration::from_millis(250));
    let Some(room) = bot.vitals.snapshot() else {
        return;
    };
    let area = super::window_area(ctx);
    let k = scale();
    if area.width() < k * WIDTH + 2.0 * PAD || area.height() < 80.0 {
        return;
    }
    let max_rows = if area.height() < 420.0 {
        MAX_ROWS_SHORT
    } else {
        MAX_ROWS
    };
    let size = vec2(k * WIDTH, k * height(room.players.len(), max_rows));
    let saved = bot.settings.read().player_hud_pos;
    let mut cut = Vec::new();
    let moved = movable(
        ctx,
        Id::new("turu_player_hud"),
        area,
        size,
        saved,
        [0.0, UNDER_PORTRAIT],
        |painter, rect| {
            cut = draw(&Hud { painter, k }, rect, &room, max_rows);
        },
    );
    if let Some(spot) = moved {
        bot.settings.write().player_hud_pos = spot;
        bot.save_settings();
    }
    // A name or class cut short shows whole under the pointer.
    if let Some(pointer) = ctx.pointer_hover_pos()
        && let Some((_, name)) = cut.iter().find(|(rect, _)| rect.contains(pointer))
    {
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("turu_player_hud_name")));
        let galley = painter.layout_no_wrap(name.clone(), FontId::proportional(12.0), TEXT);
        let size = galley.size() + vec2(12.0, 8.0);
        let at = pos2((pointer.x - size.x - 8.0).max(area.left()), pointer.y + 12.0);
        let rect = Rect::from_min_size(at, size);
        let radius = CornerRadius::same(6);
        painter.rect_filled(rect, radius, PANEL);
        painter.rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);
        painter.galley(rect.min + vec2(6.0, 4.0), galley, TEXT);
    }
}

/// The size the HUDs are drawn at, 1 for 100 % (`AppSettings::hud_size`).
pub(super) fn scale() -> f32 {
    let size = crate::turu::bot().settings.read().hud_size;
    size.clamp(turu_bot::settings::HUD_SIZE_MIN, turu_bot::settings::HUD_SIZE_MAX) as f32 / 100.0
}

/// A painter that draws a HUD at its size: font sizes and thicknesses given to it are at 100 %
/// and scaled here, positions and widths are where they land (the callers scale them with
/// [`Hud::px`]).
pub(super) struct Hud<'a> {
    pub painter: &'a Painter,
    /// 1 at 100 %.
    pub k: f32,
}

impl Hud<'_> {
    /// `length` at 100 %, at the HUD's size.
    pub fn px(&self, length: f32) -> f32 {
        self.k * length
    }

    /// The height of a line of text.
    pub fn line(&self) -> f32 {
        self.px(LINE)
    }

    /// A proportional font of `size` (at 100 %).
    pub fn font(&self, size: f32) -> FontId {
        FontId::proportional(self.px(size))
    }

    /// A fixed-width font of `size` (at 100 %).
    pub fn mono(&self, size: f32) -> FontId {
        FontId::monospace(self.px(size))
    }

    /// `value`'s galley on one line.
    pub fn layout(&self, value: String, font: FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
        self.painter.layout_no_wrap(value, font, color)
    }

    /// A galley drawn again a fraction of a point to the right: a strong line without a bold face.
    pub fn strong(&self, at: Pos2, galley: std::sync::Arc<egui::Galley>, color: Color32) {
        let y = at.y + (self.line() - galley.size().y) / 2.0;
        self.painter.galley(pos2(at.x + self.px(0.6), y), galley, color);
    }

    /// A bar `thickness` (at 100 %) high centred on `mid`; without a fraction (no max known) only
    /// its track.
    pub fn bar(&self, left: f32, right: f32, mid: f32, thickness: f32, fraction: Option<f32>, color: Color32) {
        if right <= left {
            return;
        }
        let thickness = self.px(thickness);
        let track = Rect::from_min_max(pos2(left, mid - thickness / 2.0), pos2(right, mid + thickness / 2.0));
        let radius = CornerRadius::same((thickness / 2.0) as u8);
        self.painter.rect_filled(track, radius, TRACK);
        if let Some(f) = fraction.filter(|f| *f > 0.0) {
            let fill = Rect::from_min_max(track.min, pos2(left + (right - left) * f, track.max.y));
            self.painter.rect_filled(fill, radius, color);
        }
    }

    /// A figure right-aligned at `right`, in a fixed-width face so it doesn't shift as it changes.
    pub fn figure(&self, right: f32, top: f32, value: &str, color: Color32) {
        let galley = self.layout(value.to_owned(), self.mono(11.0), color);
        let y = top + (self.line() - galley.size().y) / 2.0;
        self.painter.galley(pos2(right - galley.size().x, y), galley, color);
    }

    /// One line of text of `size` (at 100 %) cut with "…" at `width`, its left edge (or right,
    /// with `Align::Max`) at `at`; the galley, to draw again.
    pub fn text(
        &self,
        at: Pos2,
        value: &str,
        size: f32,
        color: Color32,
        width: f32,
        align: Align,
    ) -> std::sync::Arc<egui::Galley> {
        let mut job = LayoutJob::single_section(
            value.to_owned(),
            TextFormat {
                font_id: self.font(size),
                color,
                ..Default::default()
            },
        );
        job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
        let galley = self.painter.layout_job(job);
        let x = match align {
            Align::Max => at.x - galley.size().x,
            _ => at.x,
        };
        let y = at.y + (self.line() - galley.size().y) / 2.0;
        self.painter.galley(pos2(x, y), galley.clone(), color);
        galley
    }
}

/// The panel's height for `players` rows, `max_rows` of them shown, at 100 %.
fn height(players: usize, max_rows: usize) -> f32 {
    let shown = players.min(max_rows);
    let rows_height = shown as f32 * (2.0 * LINE + ROW_GAP) - ROW_GAP;
    let more_height = if players > shown { LINE + ROW_GAP } else { 0.0 };
    PAD + HEADER + rows_height + more_height + PAD
}

/// A panel `size` big over the game (`area`) that can be dragged anywhere (a window raises over it
/// as over another window), drawn by `draw`. It starts at `saved`, else at `default` (see
/// [`place`]). A drag's end gives `Some(Some(spot))` to save, a double-click `Some(None)` (back to
/// `default`).
pub(super) fn movable(
    ctx: &Context,
    id: Id,
    area: Rect,
    size: Vec2,
    saved: Option<[f32; 2]>,
    default: [f32; 2],
    draw: impl FnOnce(&Painter, Rect),
) -> Option<Option<[f32; 2]>> {
    let events = movable_panel(ctx, id, area, size, saved, default, draw);
    match events.double_click {
        Some(_) => Some(None),
        None => events.dropped.map(Some),
    }
}

/// What happened to a [`movable_panel`] this frame.
pub(super) struct PanelEvents {
    /// A drag ended: the spot to save.
    pub dropped: Option<[f32; 2]>,
    /// A click (not a drag) landed here.
    pub click: Option<Pos2>,
    /// A double-click landed here, and where the panel is: the caller decides whether it puts the
    /// panel back.
    pub double_click: Option<(Pos2, Rect)>,
}

/// [`movable`] for a panel whose parts do something: where a click landed, and a double-click
/// left to the caller.
pub(super) fn movable_panel(
    ctx: &Context,
    id: Id,
    area: Rect,
    size: Vec2,
    saved: Option<[f32; 2]>,
    default: [f32; 2],
    draw: impl FnOnce(&Painter, Rect),
) -> PanelEvents {
    let mut panel = egui::Area::new(id)
        .order(Order::Middle)
        .movable(true)
        .sense(Sense::click_and_drag())
        .constrain_to(area);
    // Where a drag has the panel, until it is saved: egui moves it while the button is down, but
    // on the frame it comes up the drag is over and the saved spot would put it back.
    let held_id = id.with("held");
    let held: Option<Pos2> = ctx.data(|d| d.get_temp(held_id));
    panel = panel.current_pos(held.unwrap_or_else(|| place(saved.unwrap_or(default), area, size)));
    let shown = panel.show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        draw(ui.painter(), rect);
    });
    let response = shown.response;
    let clicked = response.clicked().then(|| response.interact_pointer_pos()).flatten();
    if response.dragged() {
        ctx.data_mut(|d| d.insert_temp(held_id, response.rect.min));
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    } else if response.hovered() {
        ctx.set_cursor_icon(CursorIcon::Grab);
    }
    let double_click = response.double_clicked().then(|| {
        ctx.data_mut(|d| d.remove::<Pos2>(held_id));
        let at = response.interact_pointer_pos().unwrap_or(response.rect.min);
        (at, response.rect)
    });
    let dropped = if double_click.is_some() {
        None
    } else if response.drag_stopped() {
        let at = held.unwrap_or(response.rect.min);
        ctx.data_mut(|d| d.remove::<Pos2>(held_id));
        Some(spot(Rect::from_min_size(at, size), area))
    } else if let Some(at) = held.filter(|_| !response.dragged()) {
        // The drag ended while the panel was hidden (the Target Auras HUD's monster died
        // mid-drag): no `drag_stopped` came, so the spot is saved now.
        ctx.data_mut(|d| d.remove::<Pos2>(held_id));
        Some(spot(Rect::from_min_size(at, size), area))
    } else {
        None
    };
    PanelEvents {
        dropped,
        click: clicked,
        double_click,
    }
}

/// Where a panel goes for a spot (see `AppSettings::player_hud_pos`): across the room left beside
/// it (0 left, 1 right) and down the game's height (0 top).
fn place([across, down]: [f32; 2], area: Rect, size: Vec2) -> Pos2 {
    let room = (area.width() - size.x - 2.0 * PAD).max(0.0);
    let x = area.left() + PAD + room * across.clamp(0.0, 1.0);
    let y = area.top() + area.height() * down.clamp(0.0, 1.0);
    pos2(x, y.min(area.bottom() - size.y).max(area.top()))
}

/// The spot to save for a panel at `rect`.
fn spot(rect: Rect, area: Rect) -> [f32; 2] {
    let room = (area.width() - rect.width() - 2.0 * PAD).max(1.0);
    let across = ((rect.left() - area.left() - PAD) / room).clamp(0.0, 1.0);
    let down = ((rect.top() - area.top()) / area.height().max(1.0)).clamp(0.0, 1.0);
    [across, down]
}

/// Draws the panel in `rect`; the names and classes cut short, with where they are.
fn draw(hud: &Hud, rect: Rect, room: &RoomVitals, max_rows: usize) -> Vec<(Rect, String)> {
    let painter = hud.painter;
    let shown = room.players.len().min(max_rows);
    let more = room.players.len() - shown;
    let radius = CornerRadius::same(SMALL_RADIUS);
    painter.rect_filled(rect, radius, PANEL.gamma_multiply(0.88));
    painter.rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);

    let inner = rect.shrink(hud.px(PAD));
    // The header: the cell, and how many are in it.
    let cell = if room.cell.is_empty() {
        "Cell"
    } else {
        room.cell.as_str()
    };
    let count_width = hud.px(40.0);
    hud.text(
        inner.left_top(),
        cell,
        12.0,
        TEXT,
        inner.width() - count_width,
        Align::Min,
    );
    let count = room.players.len().to_string();
    hud.text(
        pos2(inner.right(), inner.top()),
        &count,
        12.0,
        MUTED,
        count_width,
        Align::Max,
    );

    let mut y = inner.top() + hud.px(HEADER);
    let mut cut = Vec::new();
    for player in &room.players[..shown] {
        row(hud, inner.left(), inner.right(), y, player, &mut cut);
        y += hud.px(2.0 * LINE + ROW_GAP);
    }
    if more > 0 {
        let label = format!("+{more} more");
        hud.text(pos2(inner.left(), y), &label, 11.0, MUTED, inner.width(), Align::Min);
    }
    cut
}

/// One player: the name, the HP bar and its figure; under them "Low HP" (under a quarter) or the
/// class (nothing until it is known), the MP bar and its figure. A name or class cut short goes to
/// `cut`, with where it is.
fn row(hud: &Hud, left: f32, right: f32, top: f32, player: &Vital, cut: &mut Vec<(Rect, String)>) {
    let name_color = if player.dead { MUTED } else { TEXT };
    let name_width = hud.px(NAME_WIDTH);
    let mut label = |top: f32, value: &str, size: f32, color: Color32| {
        let at = pos2(left, top);
        let galley = hud.text(at, value, size, color, name_width, Align::Min);
        if galley.elided {
            let rect = Rect::from_min_size(at, vec2(name_width, hud.line()));
            cut.push((rect, value.to_owned()));
        }
        galley
    };
    let galley = label(top, &player.name, 12.0, name_color);
    if player.me {
        // You: a strong name, not a colour.
        hud.strong(pos2(left, top), galley, name_color);
    }
    let bar_left = left + name_width + hud.px(GAP);
    let bar_right = right - hud.px(VALUE_WIDTH + GAP);
    let hp_fraction = fraction(player.hp, player.max_hp);
    let hp_color = if player.dead {
        MUTED
    } else {
        match hp_fraction {
            Some(f) if f < 0.25 => DANGER,
            Some(f) if f < 0.5 => WARNING,
            _ => SUCCESS,
        }
    };
    let line = hud.line();
    hud.bar(bar_left, bar_right, top + line / 2.0, HP_BAR, hp_fraction, hp_color);
    let hp_text = if player.dead {
        "Dead".to_owned()
    } else {
        short(player.hp)
    };
    let value_color = if player.dead || hp_color == SUCCESS {
        TEXT
    } else {
        hp_color
    };
    hud.figure(right, top, &hp_text, value_color);

    let mp_top = top + line;
    if hp_color == DANGER {
        // In words too, so the colour isn't the only sign; the class is back once they heal.
        label(mp_top, "Low HP", 11.0, DANGER);
    } else if let Some(class) = &player.class {
        label(mp_top, class, 11.0, MUTED);
    }
    let mp_fraction = fraction(player.mp, player.max_mp);
    hud.bar(bar_left, bar_right, mp_top + line / 2.0, MP_BAR, mp_fraction, MANA);
    hud.figure(right, mp_top, &short(player.mp), MUTED);
}

/// How full a bar is, `None` when the max isn't known.
fn fraction(value: i64, max: i64) -> Option<f32> {
    (max > 0).then(|| (value as f32 / max as f32).clamp(0.0, 1.0))
}

/// A figure in at most five characters: 950, 2.4k, 12k, 1.2m (rounded down, so a bar that isn't
/// full never reads as its max).
pub(super) fn short(value: i64) -> String {
    let value = value.max(0);
    match value {
        0..=999 => value.to_string(),
        1_000..=9_999 => format!("{}.{}k", value / 1000, value % 1000 / 100),
        10_000..=999_999 => format!("{}k", value / 1000),
        _ => format!("{}.{}m", value / 1_000_000, value % 1_000_000 / 100_000),
    }
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn figures_stay_short() {
        assert_eq!(short(950), "950");
        assert_eq!(short(2_400), "2.4k");
        assert_eq!(short(9_999), "9.9k");
        assert_eq!(short(24_000), "24k");
        assert_eq!(short(250_000), "250k");
        assert_eq!(short(1_250_000), "1.2m");
        assert_eq!(short(-5), "0");
    }
}
