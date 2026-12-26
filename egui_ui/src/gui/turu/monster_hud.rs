//! Combat > Monster HUD (Turu's): the HP of the monsters in your cell, in a small panel over the
//! game (`turu_bot::monster_hud` follows them from the packets), so a fight where monsters must go
//! down together can be read at a glance: Ultra Gramiel's two Grace Crystals (400 HP each) explode
//! five seconds after the first one breaks, so the party keeps their HP even. Monsters of one name
//! sit next to each other, called Left and Right by where they stand, with a bracket giving the
//! gap between them (yellow past 5 % of their HP), or, once one broke, the seconds since (red for
//! 10 s, then a quiet "broke"). The rows keep the map's order, so a monster keeps its line; a click
//! on a living one makes it your target. Small HP is shown whole ("280 / 400"), big HP short with
//! its percent. A monster someone taunted has a second line in its row: "Focus" with a bar draining
//! over the seconds it has left (yellow in the last two), then "Focus off" and the seconds since
//! (red for 10 s, then a quiet "Focus off"), so a crystal nobody covers stands out. The line stays
//! until the fight ends, so the rows don't move under a click. The panel starts on the right, below
//! where Target Auras start; dragged elsewhere it stays there (`AppSettings::monster_hud_pos`), and
//! a double-click on its header puts it back. Its size is the Player HUD's (`AppSettings::hud_size`):
//! every length below is at 100 %, scaled by [`Hud`].

use super::player_hud::{Hud, LINE, PAD, movable_panel, scale, short};
use super::target_auras::drain_color;
use super::theme::{ACCENT, DANGER, EDGE, HOVER, MUTED, PANEL, SMALL_RADIUS, TEXT, WARNING};
use egui::{
    Align, Color32, Context, CornerRadius, FontId, Id, LayerId, Order, Pos2, Rect, Stroke, StrokeKind, pos2, vec2,
};
use std::time::{Duration, Instant};
use turu_bot::monster_hud::{CellView, FocusTime, FocusView, GroupState, GroupView, MonsterView};

/// The panel without a group, and the column a group's bracket and gap add.
const WIDTH: f32 = 258.0;
const GROUP_COLUMN: f32 = 56.0;
const HEADER: f32 = 18.0;
const NAME_WIDTH: f32 = 108.0;
/// Room for "4500 / 5000" or "12.5m 100%" in the fixed-width face.
const VALUE_WIDTH: f32 = 74.0;
const GAP: f32 = 6.0;
const BAR: f32 = 5.0;
/// The bar of a Focus's time left, thinner than the HP's above it.
const FOCUS_BAR: f32 = 3.0;
/// "Focus off" while it is loud: [`DANGER`] made lighter, which on your target's tint is too dark
/// for text this small (3.6:1; this is 4.9:1).
const FOCUS_OFF: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);
/// Between two monsters, and between two of one group (close, so their bars compare).
const ROW_GAP: f32 = 6.0;
const GROUP_ROW_GAP: f32 = 2.0;
/// A row's height on a touch screen, in points whatever the HUD's size: a finger's.
const TOUCH_ROW: f32 = 48.0;
/// Under this max HP the figure is whole: a Grace Crystal's 400 rounded would hide the gap.
const WHOLE_UNDER: i64 = 10_000;
/// Rows shown before "+N more" (fewer on a short screen).
const MAX_ROWS: usize = 8;
const MAX_ROWS_SHORT: usize = 5;
/// How long "broke" and "Focus off" stay red and counting.
const LOUD: Duration = Duration::from_secs(10);
/// Where it starts: on the right, under the first place of Target Auras.
const DEFAULT_SPOT: [f32; 2] = [1.0, 0.68];

pub fn show(ctx: &Context) {
    let bot = crate::turu::bot();
    // Not in Turu Mas, Grid View or Headless Mode, as the Player HUD.
    if cfg!(feature = "air")
        || !bot.settings.read().show_monster_hud
        || crate::grid::on()
        || !crate::grid::shell_tiles().is_empty()
        || crate::turu::headless_mode()
    {
        return;
    }
    let Some(view) = bot.monster_hud.snapshot(Instant::now()) else {
        // A room or a cell can come between frames the UI would otherwise skip.
        ctx.request_repaint_after(Duration::from_millis(250));
        return;
    };
    // The "broke" seconds count between packets, and a Focus's bar drains.
    let counting = view
        .groups
        .iter()
        .any(|g| matches!(g.state, GroupState::Broke { ago: Some(ago) } if ago < LOUD))
        || view
            .rows
            .iter()
            .any(|r| matches!(r.focus, Some(FocusView::On { time: Some(_) })));
    ctx.request_repaint_after(Duration::from_millis(if counting { 100 } else { 250 }));
    let area = super::window_area(ctx);
    let k = scale();
    let layout = Layout::new(&view, k, area.height(), super::widgets::touch());
    if area.width() < layout.width + 2.0 * PAD || area.height() < 80.0 {
        return;
    }
    let saved = bot.settings.read().monster_hud_pos;
    let hover = ctx.pointer_hover_pos();
    let mut drawn = Drawn::default();
    let header = layout.px(PAD + HEADER);
    let events = movable_panel(
        ctx,
        Id::new("turu_monster_hud"),
        area,
        vec2(layout.width, layout.height),
        saved,
        DEFAULT_SPOT,
        |painter, rect| {
            drawn = draw(&Hud { painter, k }, rect, &view, &layout, hover);
        },
    );
    // A double-click on the header puts it back; on a row it is two clicks, two targets.
    let reset = events
        .double_click
        .is_some_and(|(at, panel)| at.y < panel.top() + header);
    let moved = if reset { Some(None) } else { events.dropped.map(Some) };
    if let Some(spot) = moved {
        bot.settings.write().monster_hud_pos = spot;
        bot.save_settings();
    }
    // A click on a living monster's row makes it your target (never from the UI thread: it calls
    // Flash).
    if let Some(at) = events.click
        && let Some(row) = drawn
            .rows
            .iter()
            .find(|(rect, _)| rect.contains(at))
            .and_then(|(_, i)| view.rows.get(*i))
            .filter(|r| !r.dead)
    {
        let map_id = row.map_id;
        crate::turu::spawn_action("Monster HUD target", move |bot| {
            // False while attacks are stopped (the target is cancelled then): nothing to mark.
            if turu_bot::api::combat::attack(bot, turu_bot::api::NameOrId::Id(map_id))? {
                bot.monster_hud.set_target(map_id);
            }
            Ok(())
        });
    }
    // A name cut short shows whole under the pointer.
    if let Some(pointer) = hover
        && let Some((_, name)) = drawn.cut.iter().find(|(rect, _)| rect.contains(pointer))
    {
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("turu_monster_hud_name")));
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

/// Where a row goes, in points at the HUD's size, below the panel's top.
struct RowPlace {
    top: f32,
    height: f32,
    /// The top of its HP line; its Focus line is the next one.
    line: f32,
}

/// Where the rows go, and the panel's size.
struct Layout {
    k: f32,
    width: f32,
    height: f32,
    /// The shown rows.
    rows: Vec<RowPlace>,
    more: usize,
}

impl Layout {
    fn new(view: &CellView, k: f32, area_height: f32, touch: bool) -> Self {
        let max_rows = if area_height < 420.0 { MAX_ROWS_SHORT } else { MAX_ROWS };
        let shown = view.rows.len().min(max_rows);
        let grouped = |i: usize| view.groups.iter().any(|g| i > g.first && i < g.first + g.len);
        let line = k * LINE;
        // A row's height: its HP line and its Focus line if it was taunted, at least a finger's
        // on a touch screen.
        let mut rows = Vec::with_capacity(shown);
        let mut y = k * (PAD + HEADER);
        for i in 0..shown {
            if i > 0 {
                // A Focus line above needs the wider gap, or it reads as the next monster's.
                let close = grouped(i) && view.rows[i - 1].focus.is_none();
                y += k * if close { GROUP_ROW_GAP } else { ROW_GAP };
            }
            let lines = if view.rows[i].focus.is_some() { 2.0 * line } else { line };
            let height = if touch { lines.max(TOUCH_ROW) } else { lines };
            rows.push(RowPlace {
                top: y,
                height,
                line: y + (height - lines) / 2.0,
            });
            y += height;
        }
        let more = view.rows.len() - shown;
        if more > 0 {
            y += k * ROW_GAP + line;
        }
        let groups = view.groups.iter().any(|g| whole(g, shown));
        Self {
            k,
            width: k * (WIDTH + if groups { GROUP_COLUMN } else { 0.0 }),
            height: y + k * PAD,
            rows,
            more,
        }
    }

    fn px(&self, length: f32) -> f32 {
        self.k * length
    }
}

/// What a drawing left for the frame's clicks and tooltips.
#[derive(Default)]
struct Drawn {
    /// Each shown row's rect, with its index in the view.
    rows: Vec<(Rect, usize)>,
    /// The names cut short, with where they are.
    cut: Vec<(Rect, String)>,
}

/// A group whose rows are all shown gets a bracket (and the column for it).
fn whole(group: &GroupView, shown: usize) -> bool {
    group.first + group.len <= shown
}

/// Draws the panel in `rect`.
fn draw(hud: &Hud, rect: Rect, view: &CellView, layout: &Layout, hover: Option<Pos2>) -> Drawn {
    let painter = hud.painter;
    let radius = CornerRadius::same(SMALL_RADIUS);
    painter.rect_filled(rect, radius, PANEL.gamma_multiply(0.88));
    painter.rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);

    let inner = rect.shrink(hud.px(PAD));
    let has_groups = layout.width > hud.px(WIDTH) + 0.5;
    let rows_right = if has_groups {
        inner.right() - hud.px(GROUP_COLUMN)
    } else {
        inner.right()
    };

    // The header: the cell, and how many of its monsters live.
    let count = format!("{}/{} alive", view.alive, view.rows.len());
    let count_width = hud.px(64.0);
    hud.text(
        inner.left_top(),
        &view.cell,
        12.0,
        TEXT,
        inner.width() - count_width,
        Align::Min,
    );
    hud.text(
        pos2(inner.right(), inner.top()),
        &count,
        11.0,
        MUTED,
        count_width,
        Align::Max,
    );

    let mut cut = Vec::new();
    let mut rects = Vec::with_capacity(layout.rows.len());
    let higher: Vec<i64> = view
        .groups
        .iter()
        .filter_map(|g| match g.state {
            GroupState::Gap { higher, .. } => higher,
            _ => None,
        })
        .collect();
    for (i, place) in layout.rows.iter().enumerate() {
        let monster = &view.rows[i];
        let band = Rect::from_min_max(
            pos2(inner.left() - hud.px(4.0), rect.top() + place.top),
            pos2(rows_right + hud.px(4.0), rect.top() + place.top + place.height),
        );
        rects.push((band, i));
        // Your target: a tint and a strong name; the pointer over a row: a lighter one.
        let band_radius = CornerRadius::same(4);
        if monster.target {
            painter.rect_filled(band, band_radius, ACCENT.gamma_multiply(0.18));
        } else if hover.is_some_and(|p| band.contains(p)) {
            painter.rect_filled(band, band_radius, HOVER);
        }
        let line_top = rect.top() + place.line;
        let strong = higher.contains(&monster.map_id);
        if let Some(name) = row(hud, inner.left(), rows_right, line_top, monster, strong) {
            cut.push(name);
        }
        if let Some(focus) = &monster.focus {
            focus_line(hud, inner.left(), rows_right, line_top + hud.line(), focus);
        }
    }
    if has_groups {
        for group in view.groups.iter().filter(|g| whole(g, layout.rows.len())) {
            bracket(hud, rect, rows_right, group, layout);
        }
    }
    if layout.more > 0 {
        let label = format!("+{} more", layout.more);
        let y = rect.bottom() - hud.px(PAD) - hud.line();
        hud.text(pos2(inner.left(), y), &label, 11.0, MUTED, inner.width(), Align::Min);
    }
    Drawn { rows: rects, cut }
}

/// One monster: its name (and its place in a group), its HP bar and figure. The name's rect and
/// whole text when it was cut short.
fn row(hud: &Hud, left: f32, right: f32, top: f32, monster: &MonsterView, strong: bool) -> Option<(Rect, String)> {
    let name_color = if monster.dead { MUTED } else { TEXT };
    let name_width = hud.px(NAME_WIDTH);
    // The tag first, so the name is the one cut short.
    let tag_width = match &monster.tag {
        Some(tag) => {
            let galley = hud.layout(tag.clone(), hud.font(11.0), MUTED);
            let width = galley.size().x;
            hud.text(pos2(left + name_width, top), tag, 11.0, MUTED, width + 1.0, Align::Max);
            width + hud.px(4.0)
        }
        None => 0.0,
    };
    let room = name_width - tag_width;
    let galley = hud.text(pos2(left, top), &monster.name, 12.0, name_color, room, Align::Min);
    if monster.target {
        hud.strong(pos2(left, top), galley, name_color);
    }
    let whole = hud.layout(monster.name.clone(), hud.font(12.0), name_color);
    let cut = (whole.size().x > room).then(|| {
        let rect = Rect::from_min_size(pos2(left, top), vec2(room, hud.line()));
        (rect, monster.name.clone())
    });

    let value_left = right - hud.px(VALUE_WIDTH);
    let bar_left = left + name_width + hud.px(GAP);
    let bar_right = value_left - hud.px(GAP);
    let fraction = match monster.hp {
        Some(hp) if monster.max_hp > 0 && !monster.dead => Some((hp as f32 / monster.max_hp as f32).clamp(0.0, 1.0)),
        _ => None,
    };
    // One colour for every monster's HP: low isn't danger here, it's a monster nearly down.
    hud.bar(
        bar_left,
        bar_right,
        top + hud.line() / 2.0,
        BAR,
        fraction,
        TEXT.gamma_multiply(0.72),
    );

    let (figure, color) = figure(monster);
    figure_at(hud, right, top, &figure, color, strong);
    cut
}

/// A taunted monster's second line: its Focus with a bar and the seconds left, or how long it has
/// been off. In words too, so the colour isn't the only sign.
fn focus_line(hud: &Hud, left: f32, right: f32, top: f32, focus: &FocusView) {
    let Some(FocusLine {
        label,
        figure,
        color,
        strong,
    }) = focus_words(focus)
    else {
        return;
    };
    let value_left = right - hud.px(VALUE_WIDTH);
    let galley = hud.text(pos2(left, top), label, 11.0, color, value_left - left, Align::Min);
    if strong {
        hud.strong(pos2(left, top), galley.clone(), color);
    }
    figure_at(hud, right, top, &figure, color, strong);
    if let FocusView::On {
        time: Some(FocusTime { left: time, of }),
    } = focus
    {
        let share = time.as_secs_f32() / of.as_secs_f32().max(f32::EPSILON);
        hud.bar(
            left + galley.size().x + hud.px(GAP),
            value_left - hud.px(GAP),
            top + hud.line() / 2.0,
            FOCUS_BAR,
            Some(share.clamp(0.0, 1.0)),
            drain_color(time.as_secs_f32()),
        );
    }
}

#[derive(Debug, PartialEq)]
struct FocusLine {
    label: &'static str,
    figure: String,
    color: Color32,
    strong: bool,
}

/// What a [`focus_line`] says; `None` for a dead monster's, left empty.
fn focus_words(focus: &FocusView) -> Option<FocusLine> {
    let (label, figure, color, strong) = match focus {
        FocusView::On { time: Some(time) } => {
            let left = time.left.as_secs_f32().ceil() as i64;
            ("Focus", format!("{left}s"), TEXT, false)
        }
        FocusView::On { time: None } => ("Focus", "on".to_owned(), TEXT, false),
        FocusView::Off { ago } if *ago < LOUD => ("Focus off", format!("{}s", ago.as_secs()), FOCUS_OFF, true),
        FocusView::Off { .. } => ("Focus off", String::new(), MUTED, false),
        FocusView::Dead => return None,
    };
    Some(FocusLine {
        label,
        figure,
        color,
        strong,
    })
}

/// "Dead"; "280 / 400" under [`WHOLE_UNDER`]; "6.8m 91%" over it; the HP alone without a max.
fn figure(monster: &MonsterView) -> (String, Color32) {
    if monster.dead {
        return ("Dead".into(), MUTED);
    }
    let Some(hp) = monster.hp else {
        return ("?".into(), MUTED);
    };
    let text = match monster.max_hp {
        max if max <= 0 => short(hp),
        max if max < WHOLE_UNDER => format!("{hp} / {max}"),
        max => format!("{} {}%", short(hp), (hp * 100 / max).clamp(0, 100)),
    };
    (text, TEXT)
}

/// A figure right-aligned at `right` in the fixed-width face; `strong` drawn twice, a fraction of
/// a point apart.
fn figure_at(hud: &Hud, right: f32, top: f32, value: &str, color: Color32, strong: bool) {
    let galley = hud.layout(value.to_owned(), hud.mono(11.0), color);
    let y = top + (hud.line() - galley.size().y) / 2.0;
    let at = pos2(right - galley.size().x, y);
    if strong {
        hud.painter
            .galley(pos2(at.x - hud.px(0.6), at.y), galley.clone(), color);
    }
    hud.painter.galley(at, galley, color);
}

/// A group's bracket right of its rows, and beside it the gap (yellow when wide), the seconds
/// since the first broke (red), or nothing once all are down.
fn bracket(hud: &Hud, panel: Rect, rows_right: f32, group: &GroupView, layout: &Layout) {
    let last = group.first + group.len - 1;
    // It compares HP: its ends are at the HP lines, whatever is under them.
    let mid = |i: usize| panel.top() + layout.rows[i].line + hud.line() / 2.0;
    let (top, bottom) = (mid(group.first), mid(last));
    let (lines, words): (Color32, Vec<(String, Color32)>) = match &group.state {
        GroupState::Gap { gap, wide, .. } => {
            let color = if *wide { WARNING } else { MUTED };
            let text = match *gap {
                0 => "even".to_owned(),
                gap if gap < WHOLE_UNDER => format!("\u{394} {gap}"),
                gap => format!("\u{394} {}", short(gap)),
            };
            (color, vec![(text, color)])
        }
        // Red while it matters (Gramiel's crystal explodes 5 s after the first breaks), then
        // quiet: two monsters of one name in a farming cell die apart all the time.
        GroupState::Broke { ago: Some(ago) } if *ago < LOUD => {
            let when = format!("{:.1} s", ago.as_secs_f32());
            (DANGER, vec![("broke".into(), DANGER), (when, DANGER)])
        }
        GroupState::Broke { .. } => (MUTED, vec![("broke".into(), MUTED)]),
        GroupState::Down => (EDGE, Vec::new()),
    };
    let x = rows_right + hud.px(GAP + 4.0);
    let tick = hud.px(4.0);
    let stroke = Stroke::new(hud.px(1.2), lines);
    hud.painter.line_segment([pos2(x - tick, top), pos2(x, top)], stroke);
    hud.painter.line_segment([pos2(x, top), pos2(x, bottom)], stroke);
    hud.painter
        .line_segment([pos2(x - tick, bottom), pos2(x, bottom)], stroke);

    let words: Vec<_> = words.into_iter().filter(|(w, _)| !w.is_empty()).collect();
    let text_left = x + hud.px(5.0);
    let width = panel.right() - hud.px(PAD) - text_left;
    let height = words.len() as f32 * hud.line();
    let mut y = (top + bottom) / 2.0 - height / 2.0;
    for (word, color) in words {
        let galley = hud.text(pos2(text_left, y), &word, 11.0, color, width, Align::Min);
        if color != MUTED {
            // A colour is never the only sign: the strong face says it too.
            hud.strong(pos2(text_left, y), galley, color);
        }
        y += hud.line();
    }
}

#[cfg(test)]
mod tests {
    use super::{CellView, FOCUS_OFF, FocusTime, FocusView, Layout, MonsterView, figure, focus_words};
    use crate::gui::turu::theme::{MUTED, TEXT};
    use std::time::Duration;

    fn monster(hp: Option<i64>, max_hp: i64, dead: bool) -> MonsterView {
        MonsterView {
            map_id: 2,
            name: "Grace Crystal".into(),
            tag: Some("Left".into()),
            hp,
            max_hp,
            dead,
            target: false,
            focus: None,
        }
    }

    #[test]
    fn a_focus_counts_down_then_says_how_long_it_is_off_and_goes_quiet() {
        let on = |left: u64| FocusView::On {
            time: Some(FocusTime {
                left: Duration::from_millis(left),
                of: Duration::from_secs(6),
            }),
        };
        let words = |focus: FocusView| {
            let line = focus_words(&focus).unwrap();
            (line.label, line.figure, line.color)
        };
        assert_eq!(words(on(3200)), ("Focus", "4s".into(), TEXT));
        assert_eq!(words(FocusView::On { time: None }), ("Focus", "on".into(), TEXT));
        let off = |secs| FocusView::Off {
            ago: Duration::from_secs(secs),
        };
        assert_eq!(words(off(3)), ("Focus off", "3s".into(), FOCUS_OFF));
        assert_eq!(words(off(10)), ("Focus off", String::new(), MUTED));
        assert_eq!(focus_words(&FocusView::Dead), None);
    }

    #[test]
    fn a_taunted_row_grows_by_a_line_but_not_a_fingers_row() {
        let view = |focus| CellView {
            cell: "Boss".into(),
            alive: 1,
            rows: vec![MonsterView {
                focus,
                ..monster(Some(280), 400, false)
            }],
            groups: Vec::new(),
        };
        let height = |focus, touch| Layout::new(&view(focus), 1.0, 800.0, touch).height;
        let off = Some(FocusView::Off { ago: Duration::ZERO });
        assert_eq!(height(off, false) - height(None, false), super::LINE);
        // A dead monster's line keeps its place.
        assert_eq!(height(Some(FocusView::Dead), false), height(off, false));
        assert_eq!(height(off, true), height(None, true));
    }

    #[test]
    fn small_hp_is_whole_and_big_hp_short_with_its_percent() {
        assert_eq!(figure(&monster(Some(280), 400, false)).0, "280 / 400");
        assert_eq!(figure(&monster(Some(6_825_000), 7_500_000, false)).0, "6.8m 91%");
        assert_eq!(figure(&monster(Some(12), 0, false)).0, "12");
        assert_eq!(figure(&monster(None, 400, false)).0, "?");
        assert_eq!(figure(&monster(Some(0), 400, true)).0, "Dead");
    }
}
