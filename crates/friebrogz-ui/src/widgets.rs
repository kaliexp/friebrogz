//! Shared widgets: neon icon buttons, capsule buttons, switch, tabular and LED digits,
//! spinner, truncated text, gradient headings.

use std::sync::Arc;
use std::time::Duration;

use egui::text::LayoutJob;
use egui::{
    Align2, Color32, Context, FontId, Galley, Painter, Pos2, Rect, Response, Sense, Shape, TextFormat, Ui, pos2, vec2,
};

use crate::theme::{self, Skin, radius, stroke, with_alpha};

/// Scale/bounce factor for a hover/press pair: grows on hover, dips on press.
fn bounce(ctx: &Context, resp: &Response, enabled: bool) -> (f32, f32) {
    let hover = ctx.animate_bool_with_time(resp.id, enabled && (resp.hovered() || resp.has_focus()), 0.12);
    let press = ctx.animate_bool_with_time(resp.id.with("press"), enabled && resp.is_pointer_button_down_on(), 0.07);
    (hover, press)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_icon(
    ui: &Ui,
    s: &Skin,
    glyph: &str,
    rect: Rect,
    resp: &Response,
    enabled: bool,
    on_screen: bool,
    size: f32,
) {
    let painter = ui.painter();
    let (hover, press) = bounce(ui.ctx(), resp, enabled);
    let glow = if on_screen { s.cyan } else { s.violet_hi };
    if hover > 0.01 {
        let bg = rect.expand(1.2 * hover - 1.4 * press);
        theme::paint_glow(painter, bg, 9.0, glow, 0.55 * hover);
        painter.rect_filled(bg, radius(9.0), if on_screen { with_alpha(s.violet, 0.40) } else { s.glass_hover });
        painter.rect_stroke(bg, radius(9.0), stroke(1.0, with_alpha(glow, 0.9)), egui::StrokeKind::Inside);
    }
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(1.5), radius(10.0), stroke(1.5, s.cyan_hi), egui::StrokeKind::Outside);
    }
    let base = if on_screen { s.screen_text } else { s.text };
    let color = if enabled { base } else { with_alpha(base, 0.38) };
    painter.text(rect.center(), Align2::CENTER_CENTER, glyph, theme::icon(size), color);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Normal,
    Primary,
    Danger,
}

/// Capsule text button (violet/cyan, or orange/magenta for the primary action).
pub fn text_button(ui: &mut Ui, s: &Skin, label: &str, kind: ButtonKind, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::semibold(13.0), Color32::WHITE);
    let size = vec2(galley.size().x + 32.0, 32.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if enabled {
        theme::paint_capsule_button(ui, &resp, rect, s, kind == ButtonKind::Primary);
    } else {
        ui.painter().rect_filled(rect, radius(16.0), s.glass_solid);
        ui.painter().rect_stroke(rect, radius(16.0), stroke(1.0, s.rim), egui::StrokeKind::Inside);
    }
    let base = match kind {
        ButtonKind::Danger => s.danger,
        _ => s.text,
    };
    let color = if enabled { base } else { with_alpha(base, 0.4) };
    let g = ui.painter().layout_no_wrap(label.to_owned(), theme::semibold(13.0), color);
    ui.painter().galley(Align2::CENTER_CENTER.anchor_size(rect.center(), g.size()).min, g, color);
    resp
}

/// On/off switch: a glass capsule that fills violet-to-cyan with a glow when on.
pub fn switch(ui: &mut Ui, s: &Skin, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.14);
    let painter = ui.painter();
    if t > 0.01 {
        theme::paint_glow(painter, rect, 11.0, s.cyan, 0.55 * t);
    }
    painter.rect_filled(rect, radius(11.0), s.glass_solid);
    if t > 0.01 {
        let (left, width) = (rect.left(), rect.width());
        theme::fill_gradient(painter, rect, 11.0, move |p| {
            with_alpha(theme::lerp_color(s.violet, s.cyan, (p.x - left) / width), 0.9 * t)
        });
    }
    painter.rect_stroke(
        rect,
        radius(11.0),
        stroke(1.0, theme::lerp_color(with_alpha(s.violet_hi, 0.8), s.cyan_hi, t)),
        egui::StrokeKind::Inside,
    );
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    painter.circle_filled(pos2(x, rect.center().y), 8.0, Color32::from_rgb(0xFF, 0xFB, 0xFF));
    painter.circle_stroke(pos2(x, rect.center().y), 8.0, stroke(1.0, with_alpha(s.violet, 0.6)));
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), radius(13.0), stroke(1.5, s.cyan_hi), egui::StrokeKind::Outside);
    }
    resp
}

/// A thin full-width separator with a faint violet-to-cyan fade.
pub fn separator(ui: &mut Ui, s: &Skin) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let (from, to) = (with_alpha(s.violet, 0.55), with_alpha(s.cyan, 0.55));
    let mut mesh = egui::Mesh::default();
    let v = |pos: Pos2, color: Color32| egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color };
    mesh.vertices.extend([
        v(rect.left_top(), from),
        v(rect.right_top(), to),
        v(rect.right_bottom(), to),
        v(rect.left_bottom(), from),
    ]);
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    ui.painter().add(Shape::mesh(mesh));
}

/// Text on one line, cut with an ellipsis at `max_width`.
pub fn truncated(painter: &Painter, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('\u{2026}');
    painter.layout_job(job)
}

/// Paints `text` left-aligned and vertically centered at `left_center`, truncated. Returns its width.
pub fn text_left(painter: &Painter, left_center: Pos2, text: &str, font: FontId, color: Color32, max_width: f32) -> f32 {
    let galley = truncated(painter, text, font, color, max_width);
    let size = galley.size();
    painter.galley(pos2(left_center.x, left_center.y - size.y / 2.0), galley, color);
    size.x
}

fn digit_cell(painter: &Painter, font: &FontId) -> f32 {
    painter.layout_no_wrap("0".to_owned(), font.clone(), Color32::WHITE).size().x
}

/// Digits in fixed-width cells (tabular numerals); other characters keep their natural advance.
/// Text that does not fit `max_width` is cut with an ellipsis. Returns the width used.
pub fn tabular(painter: &Painter, left_center: Pos2, text: &str, font: FontId, color: Color32, max_width: f32) -> f32 {
    let cell = digit_cell(painter, &font);
    let mut buf = [0u8; 4];
    let advance = |ch: char, buf: &mut [u8; 4]| {
        if ch.is_ascii_digit() { cell } else { painter.layout_no_wrap(ch.encode_utf8(buf).to_owned(), font.clone(), color).size().x }
    };
    let total: f32 = text.chars().map(|c| advance(c, &mut buf)).sum();
    let ellipsis = advance('\u{2026}', &mut buf);
    let cut = total > max_width;
    let limit = if cut { max_width - ellipsis } else { f32::INFINITY };
    let mut x = left_center.x;
    for ch in text.chars() {
        let adv = advance(ch, &mut buf);
        if x - left_center.x + adv > limit {
            break;
        }
        let galley = painter.layout_no_wrap(ch.encode_utf8(&mut buf).to_owned(), font.clone(), color);
        let size = galley.size();
        let offset = if ch.is_ascii_digit() { (cell - size.x) / 2.0 } else { 0.0 };
        painter.galley(pos2(x + offset, left_center.y - size.y / 2.0), galley, color);
        x += adv;
    }
    if cut {
        let galley = painter.layout_no_wrap("\u{2026}".to_owned(), font, color);
        painter.galley(pos2(x, left_center.y - galley.size().y / 2.0), galley, color);
        x += ellipsis;
    }
    x - left_center.x
}

/// Width `tabular` uses without a limit.
pub fn tabular_width(painter: &Painter, text: &str, font: &FontId) -> f32 {
    let cell = digit_cell(painter, font);
    let mut buf = [0u8; 4];
    text.chars()
        .map(|ch| {
            if ch.is_ascii_digit() {
                cell
            } else {
                painter.layout_no_wrap(ch.encode_utf8(&mut buf).to_owned(), font.clone(), Color32::WHITE).size().x
            }
        })
        .sum()
}

// Segment bits: a top, b top-right, c bottom-right, d bottom, e bottom-left, f top-left, g middle.
const SEGMENTS: [u8; 10] = [
    0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111, 0b1111111, 0b1101111,
];

/// Seven-segment digits with a ghost "8" behind them and a glow, like an LED display.
/// Characters other than digits, '.', '-' and ' ' are skipped. Returns the width used.
pub fn led_text(painter: &Painter, left_center: Pos2, text: &str, height: f32, lit: Color32, ghost: Color32) -> f32 {
    let w = height * 0.62;
    let t = (height * 0.13).max(1.6);
    let top = left_center.y - height / 2.0;
    let mut x = left_center.x;
    let skew = height * 0.08;
    for ch in text.chars() {
        if ch == '.' {
            painter.circle_filled(pos2(x + height * 0.1, top + height - t * 0.6), t * 0.62, lit);
            x += height * 0.26;
            continue;
        }
        let bits = match ch {
            '0'..='9' => SEGMENTS[ch as usize - '0' as usize],
            '-' => 0b1000000,
            ' ' => 0,
            _ => continue,
        };
        let (x0, x1) = (x + t * 0.5, x + w - t * 0.5);
        let (y0, ym, y1) = (top + t * 0.5, top + height / 2.0, top + height - t * 0.5);
        // Slant: shift x by -skew * (relative height above center).
        let sk = |p: Pos2| pos2(p.x + skew * (ym - p.y) / (height / 2.0), p.y);
        let hseg = |ya: f32, xa: f32, xb: f32| -> Vec<Pos2> {
            [
                pos2(xa, ya),
                pos2(xa + t * 0.55, ya - t * 0.5),
                pos2(xb - t * 0.55, ya - t * 0.5),
                pos2(xb, ya),
                pos2(xb - t * 0.55, ya + t * 0.5),
                pos2(xa + t * 0.55, ya + t * 0.5),
            ]
            .map(sk)
            .to_vec()
        };
        let vseg = |xa: f32, ya: f32, yb: f32| -> Vec<Pos2> {
            [
                pos2(xa, ya),
                pos2(xa + t * 0.5, ya + t * 0.55),
                pos2(xa + t * 0.5, yb - t * 0.55),
                pos2(xa, yb),
                pos2(xa - t * 0.5, yb - t * 0.55),
                pos2(xa - t * 0.5, ya + t * 0.55),
            ]
            .map(sk)
            .to_vec()
        };
        let gap = t * 0.7;
        let segs = [
            hseg(y0, x0 + gap * 0.5, x1 - gap * 0.5),
            vseg(x1, y0 + gap, ym - gap * 0.5),
            vseg(x1, ym + gap * 0.5, y1 - gap),
            hseg(y1, x0 + gap * 0.5, x1 - gap * 0.5),
            vseg(x0, ym + gap * 0.5, y1 - gap),
            vseg(x0, y0 + gap, ym - gap * 0.5),
            hseg(ym, x0 + gap * 0.5, x1 - gap * 0.5),
        ];
        for (i, pts) in segs.into_iter().enumerate() {
            if bits & (1 << i) != 0 {
                painter.add(Shape::convex_polygon(pts.clone(), with_alpha(lit, 0.28), stroke(2.6, with_alpha(lit, 0.22))));
                painter.add(Shape::convex_polygon(pts, lit, egui::Stroke::NONE));
            } else {
                painter.add(Shape::convex_polygon(pts, ghost, egui::Stroke::NONE));
            }
        }
        x += w + height * 0.2;
    }
    x - left_center.x
}

/// Rotating arc. Asks for a repaint in 40 ms, so a spinner never runs a continuous loop.
pub fn spinner(ctx: &Context, painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let t = ctx.input(|i| i.time) as f32;
    let start = t * 5.0;
    let sweep = std::f32::consts::PI * 1.4;
    let n = 14;
    let points: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + sweep * i as f32 / n as f32;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    painter.add(Shape::line(points, stroke(1.8, color)));
    ctx.request_repaint_after(Duration::from_millis(40));
}

/// Small pill with text (extension badge).
pub fn badge(painter: &Painter, anchor_top_right: Pos2, text: &str, s: &Skin) {
    let ink = Color32::from_rgb(0x1A, 0x0C, 0x03);
    let galley = painter.layout_no_wrap(text.to_owned(), theme::semibold(9.5), ink);
    let size = galley.size() + vec2(8.0, 2.0);
    let size = vec2(size.x.max(14.0), size.y.max(14.0));
    let rect = Rect::from_min_size(pos2(anchor_top_right.x - size.x, anchor_top_right.y), size);
    theme::paint_glow(painter, rect, size.y / 2.0, s.flame_hi, 0.5);
    painter.rect_filled(rect, radius(size.y / 2.0), s.flame_hi);
    painter.galley(Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min, galley, ink);
}

/// Gradient heading (silver, violet, magenta, orange) with a glow behind it.
pub fn gradient_heading(ui: &mut Ui, s: &Skin, text: &str, size: f32) -> Rect {
    let font = theme::semibold(size);
    let probe = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
    let (rect, _) = ui.allocate_exact_size(probe.size(), Sense::hover());
    let glow = if s.dark { Some(with_alpha(s.violet, 0.35)) } else { None };
    theme::gradient_text(ui.painter(), rect.min, text, font, &theme::title_stops(s), glow);
    rect
}
