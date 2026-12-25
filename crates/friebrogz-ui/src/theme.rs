//! Neon air-fryer look: deep black-violet (or pearl) body, glass panels, orange/violet/cyan
//! neon, sparkles. The public part (`Palette`, `palette`, `paint_glow`, `panel_frame`,
//! `fryer_button`) is the contract other crates compile against; the rest is `pub(crate)`.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::{Arc, LazyLock};

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::text::LayoutJob;
use egui::{
    Align2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Painter, Pos2,
    Rect, Response, Sense, Shadow, Shape, Stroke, StrokeKind, TextFormat, TextStyle, Theme, Ui, Vec2, Visuals,
    WidgetText, pos2, vec2,
};

pub const INSET: f32 = 8.0;
pub const PAGE_RADIUS: f32 = 12.0;

/// Colors shared with the dialogs and the shell. `body_raised` is the glass fill (translucent);
/// `recess` is the dark display screen; `ember`/`flame`/`hot` are the three flame oranges.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub body: Color32,
    pub body_raised: Color32,
    pub recess: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub ember: Color32,
    pub flame: Color32,
    pub hot: Color32,
    pub neon_violet: Color32,
    pub neon_cyan: Color32,
    pub danger: Color32,
}

pub fn palette(dark: bool) -> Palette {
    let s = skin(dark);
    Palette {
        body: s.body,
        body_raised: s.glass,
        recess: s.screen,
        text: s.text,
        text_dim: s.text_dim,
        ember: s.flame,
        flame: s.flame_hi,
        hot: s.hot,
        neon_violet: s.violet,
        neon_cyan: s.cyan,
        danger: s.danger,
    }
}

/// Soft outer glow around a rounded rect: two stacked falloff bands. `intensity` 0..=1.5.
pub fn paint_glow(painter: &Painter, rect: Rect, radius: f32, color: Color32, intensity: f32) {
    let k = intensity.clamp(0.0, 1.5);
    if k <= 0.0 {
        return;
    }
    ring(painter, rect, radius, 0.0, 14.0, |_, _, t| with_alpha(color, 0.26 * k * (1.0 - t).powi(2)));
    ring(painter, rect, radius, 0.0, 5.0, |_, _, t| with_alpha(color, 0.50 * k * (1.0 - t).powi(2)));
}

/// Frosted-glass frame for menus, dialogs and popovers.
pub fn panel_frame(p: &Palette) -> Frame {
    Frame::new()
        .fill(p.body_raised)
        .stroke(stroke(1.0, with_alpha(p.neon_violet, 0.7)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(12))
        .shadow(Shadow { offset: [0, 6], blur: 26, spread: 0, color: with_alpha(p.neon_violet, 0.30) })
}

/// Capsule button with a violet-to-cyan inner glow; scales slightly on hover and press.
pub fn fryer_button(ui: &mut Ui, text: impl Into<WidgetText>) -> Response {
    let s = skin(ui.visuals().dark_mode);
    let galley = text.into().into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, TextStyle::Button);
    let size = vec2(galley.size().x + 32.0, (galley.size().y + 14.0).max(32.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    paint_capsule_button(ui, &resp, rect, s, false);
    ui.painter().galley(Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min, galley, s.text);
    resp
}

/// Shared capsule painting for `fryer_button` and the crate's own buttons.
pub(crate) fn paint_capsule_button(ui: &Ui, resp: &Response, rect: Rect, s: &Skin, primary: bool) {
    let ctx = ui.ctx();
    let hover = ctx.animate_bool_with_time(resp.id, resp.hovered() || resp.has_focus(), 0.12);
    let press = ctx.animate_bool_with_time(resp.id.with("press"), resp.is_pointer_button_down_on(), 0.07);
    let rect = rect.expand(1.6 * hover - 1.4 * press);
    let r = rect.height() / 2.0;
    let painter = ui.painter();
    if hover > 0.01 {
        paint_glow(painter, rect, r, if primary { s.flame_hi } else { s.violet_hi }, 0.55 + 0.45 * hover);
    }
    painter.rect_filled(rect, radius(r), s.glass_solid);
    let (a, b) = if primary { (s.flame, s.magenta) } else { (s.violet, s.cyan) };
    let boost = 0.30 + 0.30 * hover;
    fill_gradient(painter, rect, r, |p| {
        with_alpha(lerp_color(a, b, (p.x - rect.left()) / rect.width().max(1.0)), boost)
    });
    ring(painter, rect, r, 0.0, -1.5, |p, _, _| {
        with_alpha(lerp_color(a, b, (p.x - rect.left()) / rect.width().max(1.0)), 0.95)
    });
    painter.line_segment(
        [pos2(rect.left() + r, rect.top() + 1.5), pos2(rect.right() - r, rect.top() + 1.5)],
        stroke(1.0, s.highlight),
    );
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.5), radius(r + 2.5), stroke(1.5, s.cyan_hi), StrokeKind::Outside);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Skin {
    pub dark: bool,
    pub body_top: Color32,
    pub body_bottom: Color32,
    pub body: Color32,
    /// Translucent glass fill for panels over the body.
    pub glass: Color32,
    /// Opaque glass for small buttons (no see-through, stays crisp over the page).
    pub glass_solid: Color32,
    pub glass_hover: Color32,
    pub glass_press: Color32,
    pub rim: Color32,
    pub highlight: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub flame: Color32,
    pub flame_hi: Color32,
    pub hot: Color32,
    pub violet: Color32,
    pub violet_hi: Color32,
    pub cyan: Color32,
    pub cyan_hi: Color32,
    pub magenta: Color32,
    /// Accent colors that read as text on glass (>= 4.5:1).
    pub violet_text: Color32,
    pub cyan_text: Color32,
    pub danger: Color32,
    pub amber: Color32,
    pub screen: Color32,
    pub screen_text: Color32,
    pub screen_dim: Color32,
    pub screen_orange: Color32,
    pub screen_red: Color32,
    pub shadow: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(r, g, b, a)
}

pub(crate) static DARK: Skin = Skin {
    dark: true,
    body_top: rgb(0x14, 0x0C, 0x26),
    body_bottom: rgb(0x06, 0x04, 0x0E),
    body: rgb(0x0C, 0x08, 0x18),
    glass: rgba(24, 15, 46, 218),
    glass_solid: rgb(0x1B, 0x12, 0x34),
    glass_hover: rgba(52, 34, 96, 232),
    glass_press: rgba(74, 44, 120, 240),
    rim: rgba(139, 92, 246, 150),
    highlight: rgba(255, 255, 255, 80),
    text: rgb(0xF6, 0xF2, 0xFF),
    text_dim: rgb(0xBD, 0xB3, 0xD6),
    flame: rgb(0xE7, 0x62, 0x0C),
    flame_hi: rgb(0xFB, 0x90, 0x15),
    hot: rgb(0xFA, 0xD0, 0x2B),
    violet: rgb(0x8B, 0x5C, 0xF6),
    violet_hi: rgb(0xC0, 0x84, 0xFC),
    cyan: rgb(0x22, 0xD3, 0xEE),
    cyan_hi: rgb(0x7D, 0xD3, 0xFC),
    magenta: rgb(0xD9, 0x46, 0xEF),
    violet_text: rgb(0xC9, 0x9B, 0xFF),
    cyan_text: rgb(0x7D, 0xE3, 0xF6),
    danger: rgb(0xFF, 0x7A, 0x8A),
    amber: rgb(0xFA, 0xD0, 0x2B),
    screen: rgb(0x06, 0x05, 0x12),
    screen_text: rgb(0x67, 0xE8, 0xF9),
    screen_dim: rgb(0x93, 0xBC, 0xCB),
    screen_orange: rgb(0xFB, 0x90, 0x15),
    screen_red: rgb(0xFF, 0x6B, 0x7A),
    shadow: rgba(0, 0, 0, 170),
};

pub(crate) static LIGHT: Skin = Skin {
    dark: false,
    body_top: rgb(0xFD, 0xFB, 0xFF),
    body_bottom: rgb(0xE6, 0xDF, 0xF3),
    body: rgb(0xF2, 0xEE, 0xFA),
    glass: rgba(255, 255, 255, 208),
    glass_solid: rgb(0xFA, 0xF7, 0xFF),
    glass_hover: rgba(238, 229, 255, 240),
    glass_press: rgba(222, 208, 252, 246),
    rim: rgba(139, 92, 246, 170),
    highlight: rgba(255, 255, 255, 255),
    text: rgb(0x1B, 0x12, 0x30),
    text_dim: rgb(0x4E, 0x44, 0x68),
    flame: rgb(0xE7, 0x62, 0x0C),
    flame_hi: rgb(0xFB, 0x90, 0x15),
    hot: rgb(0xFA, 0xD0, 0x2B),
    violet: rgb(0x8B, 0x5C, 0xF6),
    violet_hi: rgb(0xA8, 0x7B, 0xFA),
    cyan: rgb(0x22, 0xD3, 0xEE),
    cyan_hi: rgb(0x0E, 0xA5, 0xC4),
    magenta: rgb(0xD9, 0x46, 0xEF),
    violet_text: rgb(0x6D, 0x28, 0xD9),
    cyan_text: rgb(0x0B, 0x6B, 0x85),
    danger: rgb(0xB4, 0x23, 0x3A),
    amber: rgb(0x8A, 0x5A, 0x00),
    screen: rgb(0x06, 0x05, 0x12),
    screen_text: rgb(0x67, 0xE8, 0xF9),
    screen_dim: rgb(0x93, 0xBC, 0xCB),
    screen_orange: rgb(0xFB, 0x90, 0x15),
    screen_red: rgb(0xFF, 0x6B, 0x7A),
    shadow: rgba(80, 50, 140, 90),
};

pub(crate) fn skin(dark: bool) -> &'static Skin {
    if dark { &DARK } else { &LIGHT }
}

/// Eight workspace accent presets (RGB).
pub const ACCENT_PRESETS: [[u8; 3]; 8] = [
    [0xFB, 0x90, 0x15],
    [0xFA, 0xD0, 0x2B],
    [0x4A, 0xDE, 0x80],
    [0x22, 0xD3, 0xEE],
    [0x60, 0xA5, 0xFA],
    [0x8B, 0x5C, 0xF6],
    [0xD9, 0x46, 0xEF],
    [0xFB, 0x71, 0x85],
];

static SEMIBOLD: LazyLock<FontFamily> = LazyLock::new(|| FontFamily::Name("semibold".into()));

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, SEMIBOLD.clone())
}

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn icon(size: f32) -> FontId {
    regular(size)
}

/// Inter (Regular, SemiBold) with Phosphor as the fallback for icon glyphs.
fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let inter: Arc<FontData> = Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")));
    let inter_semibold: Arc<FontData> =
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")));
    fonts.font_data.insert("inter".into(), inter);
    fonts.font_data.insert("inter-semibold".into(), inter_semibold);
    fonts.font_data.insert("phosphor".into(), egui_phosphor::Variant::Regular.font_data().into());
    fonts.families.insert(FontFamily::Proportional, vec!["inter".into(), "phosphor".into()]);
    fonts.families.insert(FontFamily::Monospace, vec!["inter".into(), "phosphor".into()]);
    fonts.families.insert(SEMIBOLD.clone(), vec!["inter-semibold".into(), "phosphor".into()]);
    ctx.set_fonts(fonts);
}

fn visuals_for(s: &Skin) -> Visuals {
    let mut v = if s.dark { Visuals::dark() } else { Visuals::light() };
    let r = CornerRadius::same(9);
    v.override_text_color = None;
    v.weak_text_color = Some(s.text_dim);
    v.hyperlink_color = s.cyan_text;
    v.faint_bg_color = s.glass;
    v.extreme_bg_color = s.screen;
    v.text_edit_bg_color = Some(s.screen);
    v.code_bg_color = s.glass;
    v.warn_fg_color = s.amber;
    v.error_fg_color = s.danger;
    v.panel_fill = s.body;
    v.window_fill = s.glass;
    v.window_stroke = stroke(1.0, s.rim);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(12);
    v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: with_alpha(s.violet, 0.34) };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 24, spread: 0, color: with_alpha(s.violet, 0.34) };
    v.selection.bg_fill = with_alpha(s.violet, 0.55);
    v.selection.stroke = stroke(1.5, if s.dark { s.cyan_hi } else { s.violet_text });
    v.text_cursor.stroke = stroke(2.0, if s.dark { s.cyan } else { s.violet_text });
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.striped = false;
    v.slider_trailing_fill = true;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = s.glass;
    w.noninteractive.weak_bg_fill = s.glass;
    w.noninteractive.bg_stroke = stroke(1.0, s.rim);
    w.noninteractive.fg_stroke = stroke(1.0, s.text);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = s.glass_solid;
    w.inactive.weak_bg_fill = s.glass_solid;
    w.inactive.bg_stroke = stroke(1.0, s.rim);
    w.inactive.fg_stroke = stroke(1.0, s.text);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = s.glass_hover;
    w.hovered.weak_bg_fill = s.glass_hover;
    w.hovered.bg_stroke = stroke(1.0, s.violet_hi);
    w.hovered.fg_stroke = stroke(1.0, s.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = s.glass_press;
    w.active.weak_bg_fill = s.glass_press;
    w.active.bg_stroke = stroke(1.0, s.cyan);
    w.active.fg_stroke = stroke(1.0, s.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = s.glass_hover;
    w.open.weak_bg_fill = s.glass_hover;
    w.open.bg_stroke = stroke(1.0, s.violet_hi);
    w.open.fg_stroke = stroke(1.0, s.text);
    w.open.corner_radius = r;
    v
}

/// Fonts, text sizes, spacing and both themes' visuals. Called once.
pub(crate) fn install(ctx: &Context) {
    install_fonts(ctx);
    ctx.set_visuals_of(Theme::Dark, visuals_for(&DARK));
    ctx.set_visuals_of(Theme::Light, visuals_for(&LIGHT));
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, regular(13.5));
        style.text_styles.insert(TextStyle::Button, semibold(13.0));
        style.text_styles.insert(TextStyle::Small, regular(11.5));
        style.text_styles.insert(TextStyle::Monospace, regular(13.0));
        style.text_styles.insert(TextStyle::Heading, semibold(20.0));
        style.spacing.item_spacing = vec2(6.0, 4.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.interact_size = vec2(28.0, 28.0);
        style.spacing.scroll.foreground_color = true;
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating_width = 4.0;
        style.spacing.scroll.floating_allocated_width = 4.0;
        style.spacing.scroll.dormant_handle_opacity = 0.5;
        style.interaction.tooltip_delay = 0.4;
        style.animation_time = 0.12;
    });
}

/// Switches the active theme; a no-op when it already matches.
pub(crate) fn set_dark(ctx: &Context, dark: bool) {
    let wanted = if dark { Theme::Dark } else { Theme::Light };
    if ctx.theme() != wanted {
        ctx.set_theme(wanted);
    }
}

pub(crate) fn radius(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

/// `Stroke::new` with a concrete `f32` width, so float literals do not fall back.
pub(crate) fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

pub(crate) fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub(crate) fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// Multi-stop horizontal gradient, `t` in 0..=1.
pub(crate) fn gradient(stops: &[Color32], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (t.floor() as usize).min(stops.len() - 2);
    lerp_color(stops[i], stops[i + 1], t - i as f32)
}

/// Neon title gradient: silver, violet, orange (darker stops on the light body).
pub(crate) fn title_stops(s: &Skin) -> [Color32; 4] {
    if s.dark {
        [rgb(0xE8, 0xEC, 0xF4), rgb(0xA7, 0x8B, 0xFA), rgb(0xE8, 0x79, 0xF9), rgb(0xFB, 0x90, 0x15)]
    } else {
        [rgb(0x3B, 0x45, 0x5A), rgb(0x6D, 0x28, 0xD9), rgb(0xA2, 0x1C, 0xAF), rgb(0xB4, 0x4A, 0x00)]
    }
}

/// Band between the rounded outline of `rect` offset by `off_a` and by `off_b` (positive =
/// outward). `color(pos, perimeter_fraction, across)` where `across` is 0 at `off_a`, 1 at `off_b`.
pub(crate) fn ring(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    off_a: f32,
    off_b: f32,
    color: impl Fn(Pos2, f32, f32) -> Color32,
) {
    const STEPS: usize = 6;
    let r = radius.clamp(0.0, rect.width().min(rect.height()) / 2.0);
    let perim = (2.0 * (rect.width() - 2.0 * r) + 2.0 * (rect.height() - 2.0 * r) + TAU * r).max(1.0);
    let corners = [
        (pos2(rect.left() + r, rect.top() + r), PI),
        (pos2(rect.right() - r, rect.top() + r), PI * 1.5),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), FRAC_PI_2),
    ];
    let ra = (r + off_a).max(0.0);
    let rb = (r + off_b).max(0.0);
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(8 * (STEPS + 1));
    mesh.indices.reserve(24 * (STEPS + 1));
    let mut s = 0.0;
    let mut last: Option<Pos2> = None;
    for (center, start) in corners {
        for k in 0..=STEPS {
            let a = start + FRAC_PI_2 * k as f32 / STEPS as f32;
            let dir = vec2(a.cos(), a.sin());
            let base = center + dir * r;
            if let Some(l) = last {
                s += (base - l).length();
            }
            last = Some(base);
            let pa = center + dir * ra;
            let pb = center + dir * rb;
            mesh.vertices.push(Vertex { pos: pa, uv: WHITE_UV, color: color(pa, s / perim, 0.0) });
            mesh.vertices.push(Vertex { pos: pb, uv: WHITE_UV, color: color(pb, s / perim, 1.0) });
        }
    }
    let n = (mesh.vertices.len() / 2) as u32;
    for i in 0..n {
        let j = (i + 1) % n;
        mesh.indices.extend([2 * i, 2 * i + 1, 2 * j, 2 * i + 1, 2 * j + 1, 2 * j]);
    }
    painter.add(Shape::mesh(mesh));
}

/// Fills a rounded rect with a color field that is linear in position (gradient).
pub(crate) fn fill_gradient(painter: &Painter, rect: Rect, radius: f32, color: impl Fn(Pos2) -> Color32) {
    const STEPS: usize = 6;
    let r = radius.clamp(0.0, rect.width().min(rect.height()) / 2.0);
    let corners = [
        (pos2(rect.left() + r, rect.top() + r), PI),
        (pos2(rect.right() - r, rect.top() + r), PI * 1.5),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), FRAC_PI_2),
    ];
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(4 * (STEPS + 1) + 1);
    mesh.vertices.push(Vertex { pos: rect.center(), uv: WHITE_UV, color: color(rect.center()) });
    for (center, start) in corners {
        for k in 0..=STEPS {
            let a = start + FRAC_PI_2 * k as f32 / STEPS as f32;
            let pos = center + vec2(a.cos(), a.sin()) * r;
            mesh.vertices.push(Vertex { pos, uv: WHITE_UV, color: color(pos) });
        }
    }
    let n = (mesh.vertices.len() - 1) as u32;
    for i in 0..n {
        mesh.indices.extend([0, 1 + i, 1 + (i + 1) % n]);
    }
    painter.add(Shape::mesh(mesh));
}

/// Soft radial blob: alpha falls from `color` at the center to zero at `r`.
fn blob(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    const SEG: usize = 28;
    let uv = WHITE_UV;
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex { pos: center, uv, color });
    let mid = Color32::from_rgba_premultiplied(
        (color.r() as f32 * 0.38) as u8,
        (color.g() as f32 * 0.38) as u8,
        (color.b() as f32 * 0.38) as u8,
        (color.a() as f32 * 0.38) as u8,
    );
    for (radius, c) in [(0.5, mid), (1.0, Color32::TRANSPARENT)] {
        for i in 0..SEG {
            let a = TAU * i as f32 / SEG as f32;
            mesh.vertices.push(Vertex { pos: center + vec2(a.cos(), a.sin()) * r * radius, uv, color: c });
        }
    }
    let seg = SEG as u32;
    for i in 0..seg {
        let j = (i + 1) % seg;
        mesh.indices.extend([0, 1 + i, 1 + j]);
        mesh.indices.extend([1 + i, 1 + seg + i, 1 + seg + j, 1 + i, 1 + seg + j, 1 + j]);
    }
    painter.add(Shape::mesh(mesh));
}

/// Four-point star. `a` is 0..=1 brightness (twinkle).
pub(crate) fn paint_sparkle(painter: &Painter, center: Pos2, r: f32, color: Color32, a: f32) {
    let a = a.clamp(0.0, 1.0);
    if a <= 0.02 {
        return;
    }
    let mut mesh = Mesh::default();
    let tip = with_alpha(color, a);
    let waist = with_alpha(color, a * 0.45);
    mesh.vertices.push(Vertex { pos: center, uv: WHITE_UV, color: with_alpha(Color32::WHITE, a) });
    for i in 0..8 {
        let ang = FRAC_PI_2 * i as f32 / 2.0;
        let (rad, c) = if i % 2 == 0 { (r, tip) } else { (r * 0.2, waist) };
        mesh.vertices.push(Vertex { pos: center + vec2(ang.cos(), ang.sin()) * rad, uv: WHITE_UV, color: c });
    }
    for i in 0..8u32 {
        mesh.indices.extend([0, 1 + i, 1 + (i + 1) % 8]);
    }
    painter.add(Shape::mesh(mesh));
}

/// Twinkle brightness 0.25..=1 for a star with `phase`; constant 1 when `t` is `None` (effects off).
pub(crate) fn twinkle(t: Option<f64>, phase: f32) -> f32 {
    match t {
        Some(t) => 0.62 + 0.38 * (t as f32 * 2.4 + phase).sin(),
        None => 1.0,
    }
}

/// The body over the whole window. With `hole` set (the page window) the page rect is left
/// untouched, so the app's page callback in the same layer is never painted over. `drift` is the
/// animation clock for the nebula (`None` = still).
pub(crate) fn paint_body(painter: &Painter, window: Rect, hole: Option<Rect>, s: &Skin, drift: Option<f64>) {
    let sheen = |rect: Rect| {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let at = |y: f32| lerp_color(s.body_top, s.body_bottom, (y - window.top()) / window.height().max(1.0));
        let (top, bottom) = (at(rect.top()), at(rect.bottom()));
        let mut mesh = Mesh::default();
        let v = |pos: Pos2, color: Color32| Vertex { pos, uv: WHITE_UV, color };
        mesh.vertices.extend([
            v(rect.left_top(), top),
            v(rect.right_top(), top),
            v(rect.right_bottom(), bottom),
            v(rect.left_bottom(), bottom),
        ]);
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        painter.add(Shape::mesh(mesh));
    };
    let neb_clip = match hole {
        None => {
            sheen(window);
            window
        }
        Some(h) => {
            sheen(Rect::from_min_max(window.min, pos2(window.right(), h.top())));
            sheen(Rect::from_min_max(pos2(window.left(), h.bottom()), window.max));
            sheen(Rect::from_min_max(pos2(window.left(), h.top()), pos2(h.left(), h.bottom())));
            sheen(Rect::from_min_max(pos2(h.right(), h.top()), pos2(window.right(), h.bottom())));
            Rect::from_min_max(window.min, pos2(h.left(), window.bottom()))
        }
    };
    // Nebula: three soft blobs behind the sidebar; they drift slowly when effects are on.
    let t = drift.unwrap_or(0.0) as f32;
    let neb = painter.with_clip_rect(neb_clip);
    let (va, ca, oa) = if s.dark { (0.34, 0.20, 0.13) } else { (0.20, 0.17, 0.12) };
    let w = window.width().min(420.0);
    blob(
        &neb,
        window.left_top() + vec2(w * 0.35 + (t * 0.21).sin() * 22.0, 150.0 + (t * 0.17).cos() * 18.0),
        w * 1.15,
        with_alpha(s.violet, va),
    );
    blob(
        &neb,
        pos2(window.left() + w * 0.55 + (t * 0.13).cos() * 20.0, window.bottom() - 190.0 + (t * 0.19).sin() * 16.0),
        w * 1.05,
        with_alpha(s.cyan, ca),
    );
    blob(
        &neb,
        pos2(window.left() + w * 0.2, window.center().y + 40.0 + (t * 0.15).sin() * 14.0),
        w * 0.7,
        with_alpha(s.flame_hi, oa),
    );
}

/// Fills the four corners outside the rounded page window with the body color at each
/// corner's height. The fillet arc is pulled in by 0.75 px so the rim covers the seam.
pub(crate) fn paint_fillets(painter: &Painter, rect: Rect, radius: f32, window: Rect, s: &Skin) {
    const STEPS: usize = 10;
    let r = radius - 0.75;
    let uv = WHITE_UV;
    let corners = [
        (rect.left_top(), pos2(rect.left() + radius, rect.top() + radius), PI),
        (rect.right_top(), pos2(rect.right() - radius, rect.top() + radius), PI * 1.5),
        (rect.right_bottom(), pos2(rect.right() - radius, rect.bottom() - radius), 0.0),
        (rect.left_bottom(), pos2(rect.left() + radius, rect.bottom() - radius), FRAC_PI_2),
    ];
    let mut mesh = Mesh::default();
    for (corner, center, start) in corners {
        let color = lerp_color(s.body_top, s.body_bottom, (corner.y - window.top()) / window.height().max(1.0));
        let base = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex { pos: corner, uv, color });
        for i in 0..=STEPS {
            let a = start + FRAC_PI_2 * i as f32 / STEPS as f32;
            mesh.vertices.push(Vertex { pos: center + vec2(a.cos(), a.sin()) * r, uv, color });
        }
        for i in 0..STEPS as u32 {
            mesh.indices.extend([base, base + 1 + i, base + 2 + i]);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// The window rim around the page: an orange-to-violet neon border with bloom. `heat` 0..=1
/// raises the bloom and sends a light sweep around the rim; `t` is the animation clock.
pub(crate) fn paint_page_rim(painter: &Painter, rect: Rect, r: f32, heat: f32, t: f64, s: &Skin) {
    let pulse = if heat > 0.0 { 0.82 + 0.18 * (t as f32 * 2.8).sin() } else { 1.0 };
    let k = heat * pulse;
    let left = rect.left();
    let width = rect.width().max(1.0);
    let hue = move |p: Pos2| {
        let x = ((p.x - left) / width).clamp(0.0, 1.0);
        let base = gradient(&[s.flame_hi, s.magenta, s.violet_hi], x);
        lerp_color(base, s.hot, 0.55 * k)
    };
    // Outer bloom lives in the 8 px gap around the page.
    ring(painter, rect, r, 0.0, 8.0, |p, _, tt| with_alpha(hue(p), (0.30 + 0.55 * k) * (1.0 - tt).powi(2)));
    // Core neon line.
    ring(painter, rect, r, 0.6, -1.8, |p, _, _| with_alpha(hue(p), 0.95));
    // Inner glow.
    ring(painter, rect, r, -1.8, -11.0, |p, _, tt| with_alpha(hue(p), (0.10 + 0.40 * k) * (1.0 - tt).powi(2)));
    if heat > 0.02 {
        // Light sweep: a comet head running around the rim.
        let head = (t as f32 * 0.42).fract();
        ring(painter, rect, r, 5.0, -5.0, |_, sn, across| {
            let behind = (head - sn).rem_euclid(1.0);
            let profile = if behind < 0.20 { (1.0 - behind / 0.20).powi(2) } else { 0.0 };
            let band = 1.0 - (2.0 * across - 1.0).abs();
            lerp_color(s.hot, Color32::WHITE, profile * 0.6).gamma_multiply(profile * band * heat * 0.95)
        });
    }
}

/// Translucent glass panel: fill, a soft violet/cyan inner gradient, a gradient rim and a
/// 1 px highlight along the top edge. `backed` puts an opaque base under the glass, for panels
/// over the page where text must stay readable on any content.
pub(crate) fn paint_glass(painter: &Painter, rect: Rect, r: f32, s: &Skin, backed: bool) {
    if backed {
        painter.rect_filled(rect, radius(r), s.glass_solid);
    }
    painter.rect_filled(rect, radius(r), s.glass);
    let (c0, c1) = (with_alpha(s.violet, if s.dark { 0.20 } else { 0.10 }), with_alpha(s.cyan, if s.dark { 0.06 } else { 0.05 }));
    let (top, height) = (rect.top(), rect.height().max(1.0));
    fill_gradient(painter, rect, r, move |p| lerp_color(c0, c1, (p.y - top) / height));
    paint_glass_rim(painter, rect, r, s, 0.8);
}

/// Gradient rim (violet to cyan across) plus the top highlight.
pub(crate) fn paint_glass_rim(painter: &Painter, rect: Rect, r: f32, s: &Skin, strength: f32) {
    let (left, width) = (rect.left(), rect.width().max(1.0));
    ring(painter, rect, r, 0.0, -1.3, move |p, _, _| {
        with_alpha(lerp_color(s.violet, s.cyan, (p.x - left) / width), strength)
    });
    painter.line_segment(
        [pos2(rect.left() + r, rect.top() + 1.4), pos2(rect.right() - r, rect.top() + 1.4)],
        stroke(1.0, s.highlight),
    );
}

/// Text with a silver-to-violet-to-orange gradient (one color section per char) and a soft
/// glow behind it. Returns the text size.
pub(crate) fn gradient_text(
    painter: &Painter,
    pos: Pos2,
    text: &str,
    font: FontId,
    stops: &[Color32],
    glow: Option<Color32>,
) -> Vec2 {
    let count = text.chars().count().max(1);
    let mut job = LayoutJob::default();
    for (i, ch) in text.chars().enumerate() {
        let mut buf = [0u8; 4];
        let color = gradient(stops, i as f32 / (count.max(2) - 1) as f32);
        job.append(ch.encode_utf8(&mut buf), 0.0, TextFormat::simple(font.clone(), color));
    }
    let galley = painter.layout_job(job);
    let size = galley.size();
    if let Some(g) = glow {
        let core = Rect::from_min_size(pos, size).shrink2(vec2(size.y * 0.3, size.y * 0.25));
        let blur = (size.y * 0.55).clamp(6.0, 60.0) as u8;
        painter.add(Shadow { offset: [0, 0], blur, spread: 0, color: g }.as_shape(core, CornerRadius::same(4)));
    }
    painter.galley(pos, galley, Color32::WHITE);
    size
}
