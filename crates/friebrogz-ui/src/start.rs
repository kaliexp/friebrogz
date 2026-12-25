//! Start page: wordmark on a dark glass plate with sparkles, gradient tagline, big search field.

use egui::{Align, Color32, Id, Key, Layout, Modifiers, Rect, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as ph;

use crate::model::Action;
use crate::state::{Cx, State};
use crate::theme::{self, radius, with_alpha};
use crate::urlbar;

const PLATE_W: f32 = 280.0;

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State, rect: Rect) {
    let s = cx.sk;
    let ctx = ui.ctx().clone();
    let f = cx.f;
    let id = Id::new("friebrogz_start_field");

    // A new blank tab starts with an empty, focused field.
    if st.start_tab != f.active_tab {
        st.start_tab = f.active_tab;
        st.start_text.clear();
        st.start_sel = None;
        st.start_focus = true;
    }

    let img_h = PLATE_W * st.wordmark_size.y / st.wordmark_size.x.max(1.0);
    let field_h = 52.0;
    let tagline_h = 24.0;
    let total = img_h + 12.0 + tagline_h + 22.0 + field_h;
    let want_list = !f.suggestions.is_empty() && !st.start_text.is_empty();
    let lift = ctx.animate_value_with_time(Id::new("friebrogz_start_lift"), if want_list { 1.0 } else { 0.0 }, 0.18);
    let top = (rect.center().y - total / 2.0 - 20.0 - 90.0 * lift).max(rect.top() + 14.0);
    let cx_mid = rect.center().x;

    // Plate with the wordmark.
    let plate = Rect::from_min_size(pos2(cx_mid - PLATE_W / 2.0, top), vec2(PLATE_W, img_h));
    let painter = ui.painter();
    theme::paint_glow(painter, plate, 38.0, s.violet, 1.0);
    theme::paint_glow(painter, plate.shrink(2.0), 36.0, s.flame_hi, 0.45);
    painter.rect_filled(plate, radius(38.0), s.screen);
    theme::paint_glass_rim(painter, plate, 38.0, s, 0.95);
    painter.image(
        st.wordmark.id(),
        plate,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    let sparkles = [
        (-20.0, 34.0, 11.0, s.cyan_hi, 0.0),
        (PLATE_W + 14.0, 70.0, 8.0, s.violet_hi, 1.7),
        (PLATE_W - 2.0, img_h - 38.0, 13.0, s.hot, 3.1),
        (-10.0, img_h * 0.72, 7.0, s.magenta, 4.4),
        (PLATE_W * 0.28, -16.0, 8.0, s.flame_hi, 5.2),
        (PLATE_W * 0.82, -12.0, 12.0, s.cyan_hi, 2.4),
    ];
    for (dx, dy, r, color, phase) in sparkles {
        theme::paint_sparkle(painter, plate.min + vec2(dx, dy), r, color, theme::twinkle(cx.fx, phase));
    }

    // Gradient tagline.
    let tag_font = theme::semibold(15.0);
    let probe = painter.layout_no_wrap(cx.tr.tagline.to_owned(), tag_font.clone(), Color32::WHITE);
    let tag_pos = pos2(cx_mid - probe.size().x / 2.0, plate.bottom() + 12.0);
    let glow = s.dark.then(|| with_alpha(s.violet, 0.30));
    theme::gradient_text(painter, tag_pos, cx.tr.tagline, tag_font, &theme::title_stops(s), glow);

    // Search field.
    let field_w = (rect.width() - 48.0).clamp(240.0, 600.0);
    let field = Rect::from_min_size(pos2(cx_mid - field_w / 2.0, plate.bottom() + 12.0 + tagline_h + 22.0), vec2(field_w, field_h));
    let r = field_h / 2.0;
    let focused = ctx.memory(|m| m.has_focus(id));
    let painter = ui.painter();
    theme::paint_glow(painter, field, r, if focused { s.cyan } else { s.violet }, if focused { 0.9 } else { 0.55 });
    painter.rect_filled(field, radius(r), Color32::from_rgb(0x10, 0x0A, 0x20));
    let (left, width) = (field.left(), field.width());
    let (c0, c1, hi) = (s.violet, s.cyan, focused);
    theme::ring(painter, field, r, 0.0, if focused { -2.0 } else { -1.4 }, move |p, _, _| {
        with_alpha(theme::lerp_color(c0, c1, (p.x - left) / width), if hi { 1.0 } else { 0.7 })
    });
    painter.text(pos2(field.left() + 26.0, field.center().y), egui::Align2::CENTER_CENTER, ph::MAGNIFYING_GLASS, theme::icon(20.0), s.screen_text);

    let n = f.suggestions.len().min(8);
    if n > 0 && !st.start_text.is_empty() {
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
            st.start_sel = Some(st.start_sel.map_or(0, |i| (i + 1).min(n - 1)));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            st.start_sel = match st.start_sel {
                Some(0) | None => None,
                Some(i) => Some(i - 1),
            };
        }
    }
    let inner = Rect::from_min_max(pos2(field.left() + 50.0, field.top() + 6.0), pos2(field.right() - 20.0, field.bottom() - 6.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    let resp = egui::TextEdit::singleline(&mut st.start_text)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(theme::regular(17.0))
        .text_color(s.screen_text)
        .hint_text(egui::RichText::new(cx.tr.search_start).color(s.screen_dim))
        .desired_width(inner.width())
        .margin(egui::Margin::ZERO)
        .vertical_align(Align::Center)
        .show(&mut child)
        .response;
    if st.start_focus && !st.url_editing {
        resp.request_focus();
        st.start_focus = false;
    }
    if resp.has_focus() {
        cx.kb_focus = true;
    }
    if resp.changed() {
        st.start_sel = None;
        cx.emit(Action::QueryChanged(st.start_text.clone()));
    }

    let mut picked = None;
    if n > 0 && !st.start_text.is_empty() {
        let mut dd = None;
        picked = urlbar::suggestion_list(&ctx, cx, Id::new("friebrogz_start_dd"), field, field_w, st.start_sel, &mut dd);
    }
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    if let Some(url) = picked {
        cx.emit(Action::OpenUrl(url));
        st.start_text.clear();
    } else if resp.lost_focus() && enter {
        match st.start_sel.and_then(|i| f.suggestions.get(i)) {
            Some(sg) => cx.emit(Action::OpenUrl(sg.url.clone())),
            None => {
                let text = st.start_text.trim();
                if !text.is_empty() {
                    cx.emit(Action::Navigate(text.to_owned()));
                }
            }
        }
        st.start_text.clear();
        st.start_sel = None;
    }
}
