//! Combat > Target Auras (Turu's): the auras on the monster you attack and who put each one there,
//! in a small panel over the game (`turu_bot::target_auras` follows them from the packets). The
//! game's own target portrait shows the auras; this says whose they are and what just came off.
//! Focus (from Scroll of Enrage) has a line of its own on top, with who cast it and the seconds it
//! has left, or how long since it came off: the gaps the party has to cover. Under it each caster's auras
//! (you first, the boss's own last) with their icons, stacks and a bar for the time left. It starts on
//! the right; dragged elsewhere it stays there (`AppSettings::target_auras_pos`), and a
//! double-click puts it back. Its size is the Player HUD's (`AppSettings::hud_size`): every length
//! below is at 100 %, scaled by [`Hud`].

use super::player_hud::{Hud, LINE, PAD, UNDER_PORTRAIT, movable, scale, short};
use super::theme::{CARD, DANGER, EDGE, INSET, MUTED, PANEL, SMALL_RADIUS, TEXT, TRACK, WARNING};
use egui::{Align, Color32, Context, CornerRadius, Id, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turu_bot::target_auras::{AuraIcon, AuraView, CasterAuras, CasterKind, PinState, PinView, TargetView};

const WIDTH: f32 = 236.0;
const HEADER: f32 = 20.0;
/// A pinned line: its label and caster, then its auras' bars.
const PIN_PAD: f32 = 6.0;
const PIN_HEIGHT: f32 = 2.0 * LINE + 2.0 * PIN_PAD;
const SECTION_GAP: f32 = 8.0;
/// An aura: its icon, name and stacks, then the bar of its time left.
const CHIP: f32 = LINE + 5.0;
/// The game's icon for an aura, drawn by the game ([`TargetAuras::icon`]) at twice this.
const ICON: f32 = 16.0;
const ICON_GAP: f32 = 4.0;
const CHIP_GAP: f32 = 10.0;
const DRAIN: f32 = 2.0;
/// The lines of auras shown before "+N more" (fewer on a short screen).
const MAX_LINES: usize = 9;
const MAX_LINES_SHORT: usize = 4;
/// Seconds left under which a bar turns yellow: time to put it back on.
const FADING: f32 = 2.0;

pub fn show(ctx: &Context) {
    let bot = crate::turu::bot();
    // Not in Turu Mas, Grid View or Headless Mode, as the Player HUD.
    if cfg!(feature = "air")
        || !bot.settings.read().show_target_auras
        || crate::grid::on()
        || !crate::grid::shell_tiles().is_empty()
        || crate::turu::headless_mode()
    {
        return;
    }
    drop_old_icons(ctx);
    let me = bot.state.lock().username.clone();
    let Some(view) = bot.target_auras.snapshot(me.as_deref(), Instant::now()) else {
        // A target can come between frames the UI would otherwise skip.
        ctx.request_repaint_after(Duration::from_millis(250));
        return;
    };
    // The bars drain between packets.
    ctx.request_repaint_after(Duration::from_millis(100));
    let area = super::window_area(ctx);
    let k = scale();
    if area.width() < k * WIDTH + 2.0 * PAD || area.height() < 120.0 {
        return;
    }
    let max_lines = if area.height() < 420.0 {
        MAX_LINES_SHORT
    } else {
        MAX_LINES
    };
    // Laid out once to know its height, then drawn where the panel lands.
    let measure = ctx.layer_painter(egui::LayerId::background());
    let height = lay(&Hud { painter: &measure, k }, None, &view, max_lines);
    let size = vec2(k * WIDTH, height);
    let saved = bot.settings.read().target_auras_pos;
    let moved = movable(
        ctx,
        Id::new("turu_target_auras"),
        area,
        size,
        saved,
        [1.0, UNDER_PORTRAIT],
        |painter, rect| {
            let radius = CornerRadius::same(SMALL_RADIUS);
            painter.rect_filled(rect, radius, PANEL.gamma_multiply(0.88));
            painter.rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);
            lay(&Hud { painter, k }, Some(rect.min), &view, max_lines);
        },
    );
    if let Some(spot) = moved {
        bot.settings.write().target_auras_pos = spot;
        bot.save_settings();
    }
}

/// Lays the panel out from `origin` (drawing it there; with `None` only measuring); its height.
fn lay(hud: &Hud, origin: Option<Pos2>, view: &TargetView, max_lines: usize) -> f32 {
    let at = origin.unwrap_or(Pos2::ZERO);
    let left = at.x + hud.px(PAD);
    let right = at.x + hud.px(WIDTH - PAD);
    let draw = origin.is_some();
    let line = hud.line();
    let mut y = at.y + hud.px(PAD);

    if draw {
        header(hud, left, right, y, view);
    }
    y += hud.px(HEADER);

    for pin in &view.pins {
        if draw {
            pinned(hud, left, right, y, pin);
        }
        y += hud.px(PIN_HEIGHT + SECTION_GAP);
    }

    // Each caster: their name, then their auras in lines, as many as fit in `max_lines`.
    let mut lines = 0;
    let mut hidden = 0;
    for caster in &view.casters {
        if lines >= max_lines {
            hidden += caster.auras.len();
            continue;
        }
        if draw {
            caster_name(hud, left, right, y, caster);
        }
        y += line + hud.px(2.0);
        let rows = flow(hud, left, right, &caster.auras);
        let fit = rows.len().min(max_lines - lines);
        for (i, row) in rows.iter().enumerate() {
            if i >= fit {
                hidden += row.len();
                continue;
            }
            if draw {
                for (x, width, aura) in row {
                    chip(hud, *x, *width, y, aura, caster.kind);
                }
            }
            y += hud.px(CHIP + 4.0);
        }
        lines += fit;
        y += hud.px(4.0);
    }
    if view.casters.is_empty() {
        if draw {
            hud.text(pos2(left, y), "No other auras", 11.0, MUTED, right - left, Align::Min);
        }
        y += line + hud.px(4.0);
    }
    if hidden > 0 {
        if draw {
            let label = format!("+{hidden} more");
            hud.text(pos2(left, y), &label, 11.0, MUTED, right - left, Align::Min);
        }
        y += line + hud.px(4.0);
    }
    y + hud.px(PAD - 4.0) - at.y
}

/// The monster's name, its HP as a share of its max (or the figure, without a max) and a thin bar.
fn header(hud: &Hud, left: f32, right: f32, top: f32, view: &TargetView) {
    let hp = view.hp.unwrap_or(0).max(0);
    let share = (view.max_hp > 0).then(|| (hp as f32 / view.max_hp as f32).clamp(0.0, 1.0));
    let value = match (view.hp, share) {
        (Some(_), Some(f)) => format!("{}%", (f * 100.0).ceil() as i64),
        (Some(_), None) => short(hp),
        (None, _) => String::new(),
    };
    let width = right - left - hud.px(44.0);
    let galley = hud.text(pos2(left, top), &view.monster, 12.0, TEXT, width, Align::Min);
    // A strong name, as the Player HUD marks you.
    hud.strong(pos2(left, top), galley, TEXT);
    hud.figure(right, top, &value, MUTED);
    hud.bar(left, right, top + hud.px(LINE + 2.5), 3.0, share, DANGER);
}

/// A pinned line ("Focus"): who last cast it, then each of its auras with a bar and the seconds
/// left; while none is on, how long since they came off.
fn pinned(hud: &Hud, left: f32, right: f32, top: f32, pin: &PinView) {
    let painter = hud.painter;
    let rect = Rect::from_min_max(pos2(left, top), pos2(right, top + hud.px(PIN_HEIGHT)));
    let radius = CornerRadius::same(6);
    painter.rect_filled(rect, radius, INSET);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, CARD), StrokeKind::Inside);
    let inner = rect.shrink(hud.px(PIN_PAD));
    let label = hud.text(inner.left_top(), pin.label, 12.0, TEXT, hud.px(60.0), Align::Min);
    hud.strong(inner.left_top(), label, TEXT);
    // In words too, so the colour isn't the only sign.
    let (status, color) = match pin.state {
        PinState::Up => (pin.caster.clone().unwrap_or_default(), TEXT),
        PinState::Down { ago } => (format!("Down {}s ago", ago.as_secs()), DANGER),
        PinState::Never => ("Not on yet".into(), MUTED),
    };
    let status_left = inner.left() + hud.px(64.0);
    let status_width = inner.right() - status_left;
    hud.text(
        pos2(inner.right(), inner.top()),
        &status,
        11.0,
        color,
        status_width,
        Align::Max,
    );

    // Its auras side by side: name, bar, seconds.
    let count = pin.auras.len().max(1) as f32;
    let gap = hud.px(10.0);
    let slot = (inner.width() - gap * (count - 1.0)) / count;
    let y = inner.top() + hud.line();
    for (i, (name, aura)) in pin.auras.iter().enumerate() {
        let x = inner.left() + i as f32 * (slot + gap);
        let on = aura.is_some();
        let name_color = if on { TEXT } else { MUTED };
        // An aura named as its line (Focus's) needs no name again: its bar takes the room.
        let name = if pin.auras.len() == 1 && name.eq_ignore_ascii_case(pin.label) {
            ""
        } else {
            name
        };
        let galley = hud.text(pos2(x, y), name, 11.0, name_color, slot * 0.5, Align::Min);
        let seconds = aura
            .as_ref()
            .and_then(|a| a.left)
            .map_or_else(|| "–".to_owned(), |left| format!("{}s", left.ceil() as i64));
        let bar_left = if name.is_empty() {
            x
        } else {
            x + galley.size().x + hud.px(6.0)
        };
        let bar_right = x + slot - hud.px(24.0);
        let (share, color) = drain(aura.as_ref());
        hud.bar(bar_left, bar_right, y + hud.line() / 2.0, 3.0, share, color);
        hud.figure(x + slot, y, &seconds, if on { TEXT } else { MUTED });
    }
}

/// A caster's name: you strong, a caster not known and the boss's own in grey.
fn caster_name(hud: &Hud, left: f32, right: f32, top: f32, caster: &CasterAuras) {
    let color = match caster.kind {
        CasterKind::Me | CasterKind::Player => TEXT,
        CasterKind::Unknown | CasterKind::Monster => MUTED,
    };
    let galley = hud.text(pos2(left, top), &caster.name, 12.0, color, right - left, Align::Min);
    if caster.kind == CasterKind::Me {
        hud.strong(pos2(left, top), galley, color);
    }
}

/// `auras` in lines across `left..right`: each one's left edge and width.
fn flow<'a>(hud: &Hud, left: f32, right: f32, auras: &'a [AuraView]) -> Vec<Vec<(f32, f32, &'a AuraView)>> {
    let mut rows: Vec<Vec<(f32, f32, &AuraView)>> = Vec::new();
    let mut x = left;
    for aura in auras {
        let width = chip_width(hud, aura).min(right - left);
        if rows.is_empty() || (x > left && x + width > right) {
            rows.push(Vec::new());
            x = left;
        }
        if let Some(row) = rows.last_mut() {
            row.push((x, width, aura));
        }
        x += width + hud.px(CHIP_GAP);
    }
    rows
}

fn chip_width(hud: &Hud, aura: &AuraView) -> f32 {
    let name = hud.layout(aura.name.clone(), hud.font(11.0), TEXT).size().x;
    let stacks = stacks(aura).map_or(0.0, |s| hud.px(3.0) + hud.layout(s, hud.mono(11.0), MUTED).size().x);
    let icon = if aura.icon.is_some() {
        hud.px(ICON + ICON_GAP)
    } else {
        0.0
    };
    (icon + name + stacks).max(hud.px(28.0))
}

/// "×10" for an aura of more than one stack.
fn stacks(aura: &AuraView) -> Option<String> {
    (aura.stacks > 1).then(|| format!("×{}", aura.stacks))
}

/// One aura: its name and stacks, a bar under it for the time it has left (none for one that
/// doesn't run out).
fn chip(hud: &Hud, left: f32, width: f32, top: f32, aura: &AuraView, kind: CasterKind) {
    let painter = hud.painter;
    let color = if kind == CasterKind::Monster { MUTED } else { TEXT };
    let line = hud.line();
    let mut x = left;
    // Its icon, where the game has one; until it is drawn, an empty square of its size, so
    // nothing moves when it comes.
    if let Some(link) = &aura.icon {
        let icon = hud.px(ICON);
        let rect = Rect::from_min_size(pos2(x, top + (line - icon) / 2.0), vec2(icon, icon));
        match icon_texture(painter.ctx(), link) {
            Some(texture) => {
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                let tint = if kind == CasterKind::Monster {
                    Color32::from_gray(170)
                } else {
                    Color32::WHITE
                };
                let _ = painter.image(texture.id(), rect, uv, tint);
            }
            None => {
                painter.rect_filled(rect, CornerRadius::same(3), TRACK);
            }
        }
        x += hud.px(ICON + ICON_GAP);
    }
    let width = width - (x - left);
    let stacks = stacks(aura).map(|s| hud.layout(s, hud.mono(11.0), MUTED));
    let stacks_width = stacks.as_ref().map_or(0.0, |g| hud.px(3.0) + g.size().x);
    let name = hud.text(pos2(x, top), &aura.name, 11.0, color, width - stacks_width, Align::Min);
    if let Some(galley) = stacks {
        let y = top + (line - galley.size().y) / 2.0;
        painter.galley(pos2(x + name.size().x + hud.px(3.0), y), galley, MUTED);
    }
    if aura.left.is_some() {
        let (share, color) = drain(Some(aura));
        let drain = hud.px(DRAIN);
        hud.bar(left, x + width, top + line + drain + hud.px(1.0), DRAIN, share, color);
    }
}

const ICON_TEXTURES: &str = "turu_target_auras_icons";

/// The egui texture of the icon `link` (or the game's stand-in for it), uploaded once per drawing.
/// Kept by the drawing, not the name: an icon drawn twice in a frame whose drawing changes between
/// the two (the stand-in replaced by the game's) must not free the texture the first one used.
fn icon_texture(ctx: &Context, link: &str) -> Option<egui::TextureHandle> {
    let icon = crate::turu::bot().target_auras.icon(link)?;
    let id = Id::new(ICON_TEXTURES);
    let key = Arc::as_ptr(&icon) as usize;
    // Borrowed in place: `get_temp` would clone the whole map, and its drawings with it.
    let known = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<IconTextures>(id)
            .0
            .get(&key)
            .map(|(_, t)| t.clone())
    });
    if known.is_some() {
        return known;
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([icon.size, icon.size], &icon.rgba);
    let texture = ctx.load_texture(format!("aura icon {link}"), image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<IconTextures>(id)
            .0
            .insert(key, (icon, texture.clone()));
    });
    Some(texture)
}

/// Frees the textures of drawings the bot no longer keeps (we hold the last reference), before the
/// frame draws: egui frees a texture at the end of the frame its last handle goes, which must not
/// be a frame that draws it.
fn drop_old_icons(ctx: &Context) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<IconTextures>(Id::new(ICON_TEXTURES))
            .0
            .retain(|_, (icon, _)| Arc::strong_count(icon) > 1);
    });
}

/// The icons uploaded, by the address of the drawing each was made from (kept with it).
#[derive(Clone, Default)]
struct IconTextures(HashMap<usize, (Arc<AuraIcon>, egui::TextureHandle)>);

/// How much of an aura's time is left and the bar's colour: yellow in its last seconds.
fn drain(aura: Option<&AuraView>) -> (Option<f32>, Color32) {
    let Some((left, duration)) = aura.and_then(|a| Some((a.left?, a.duration?))) else {
        return (None, TEXT);
    };
    let share = (duration > 0.0).then(|| (left / duration).clamp(0.0, 1.0));
    (share, drain_color(left))
}

/// The colour of a bar for an aura with `left` seconds to go.
pub(super) fn drain_color(left: f32) -> Color32 {
    if left <= FADING {
        WARNING
    } else {
        TEXT.gamma_multiply(0.7)
    }
}
