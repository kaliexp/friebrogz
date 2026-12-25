//! The control-panel display at the top of the sidebar: navigation, address field, ad-block
//! shield with its popover, zoom readout. Also the suggestion dropdown shared with the start page.

use egui::{
    Align, Align2, Area, Color32, Context, Id, Key, Layout, Modifiers, Order, Painter, Rect, Sense, Ui, UiBuilder, pos2,
    vec2,
};
use egui_phosphor::regular as ph;

use crate::model::Action;
use crate::state::{Cx, State};
use crate::theme::{self, Skin, radius, stroke, with_alpha};
use crate::util::split_url;
use crate::widgets;

const MAX_SUGGESTIONS: usize = 8;

pub fn show_panel(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let s = cx.sk;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 80.0), Sense::hover());
    paint_screen(ui.painter(), rect, s, cx.fx);

    let page = cx.f.page;
    let tr = cx.tr;
    let row1 = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(rect.width() - 12.0, 28.0));
    let mut x = row1.left();
    let nav = [
        (ph::ARROW_LEFT, tr.back, page.can_go_back, Action::Back),
        (ph::ARROW_RIGHT, tr.forward, page.can_go_forward, Action::Forward),
        (ph::ARROW_CLOCKWISE, tr.reload, true, Action::Reload),
    ];
    for (glyph, tip, enabled, action) in nav {
        let r = Rect::from_min_size(pos2(x, row1.top()), vec2(28.0, 28.0));
        let resp = ui.interact(r, Id::new(("friebrogz_nav", glyph)), Sense::click()).on_hover_text(tip);
        widgets::paint_icon(ui, s, glyph, r, &resp, enabled, true, 16.0);
        if enabled && resp.clicked() {
            cx.emit(action);
        }
        x += 30.0;
    }

    shield(ui, cx, row1);

    let field = Rect::from_min_size(pos2(rect.left() + 6.0, rect.top() + 40.0), vec2(rect.width() - 12.0, 32.0));
    address_field(ui, cx, st, field);
}

/// Dark display: recess shadow, scanlines, a moving light sweep (effects), gradient rim, sparkles.
fn paint_screen(painter: &Painter, rect: Rect, s: &Skin, fx: Option<f64>) {
    let r = 14.0;
    theme::paint_glow(painter, rect, r, s.cyan, 0.32);
    painter.rect_filled(rect, radius(r), s.screen);
    let (top, h) = (rect.top(), rect.height());
    let violet = s.violet;
    theme::fill_gradient(painter, rect, r, move |p| with_alpha(violet, 0.24 * ((p.y - top) / h).clamp(0.0, 1.0)));
    // Recessed: dark falloff under the top edge.
    let shade = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 14.0));
    theme::fill_gradient(painter, shade, r - 1.0, move |p| {
        Color32::from_black_alpha((150.0 * (1.0 - ((p.y - top) / 15.0).clamp(0.0, 1.0))) as u8)
    });
    let line = stroke(1.0, with_alpha(s.cyan, 0.055));
    let mut y = rect.top() + 4.0;
    while y < rect.bottom() - 3.0 {
        painter.line_segment([pos2(rect.left() + 5.0, y), pos2(rect.right() - 5.0, y)], line);
        y += 3.0;
    }
    if let Some(t) = fx {
        let phase = ((t * 0.11).fract() as f32) * (rect.width() + 120.0) - 60.0;
        let clip = painter.with_clip_rect(rect.shrink(2.0));
        let (x0, x1, x2) = (rect.left() + phase - 34.0, rect.left() + phase, rect.left() + phase + 34.0);
        let skew = 14.0;
        let mut mesh = egui::Mesh::default();
        let v = |pos: egui::Pos2, color: Color32| egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color };
        let (clear, glint) = (Color32::TRANSPARENT, with_alpha(s.cyan_hi, 0.14));
        mesh.vertices.extend([
            v(pos2(x0 + skew, rect.top()), clear),
            v(pos2(x1 + skew, rect.top()), glint),
            v(pos2(x2 + skew, rect.top()), clear),
            v(pos2(x0 - skew, rect.bottom()), clear),
            v(pos2(x1 - skew, rect.bottom()), glint),
            v(pos2(x2 - skew, rect.bottom()), clear),
        ]);
        mesh.indices.extend([0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4]);
        clip.add(egui::Shape::mesh(mesh));
    }
    theme::paint_glass_rim(painter, rect, r, s, 0.85);
    theme::paint_sparkle(painter, pos2(rect.right() - 9.0, rect.top() + 9.0), 5.5, s.cyan_hi, theme::twinkle(fx, 0.0));
    theme::paint_sparkle(painter, pos2(rect.left() + 9.0, rect.bottom() - 9.0), 4.5, s.magenta, theme::twinkle(fx, 2.1));
}

/// Shield with the blocked count at the right end of row 1; click opens the popover.
fn shield(ui: &mut Ui, cx: &mut Cx, row: Rect) {
    let s = cx.sk;
    let page = cx.f.page;
    let on = page.adblock_on_site;
    let count = (on && page.blocked > 0).then(|| page.blocked.to_string());
    let font = theme::semibold(12.5);
    let count_w = count.as_deref().map_or(0.0, |c| widgets::tabular_width(ui.painter(), c, &font) + 4.0);
    let w = 28.0 + count_w;
    let rect = Rect::from_min_size(pos2(row.right() - w, row.top()), vec2(w, 28.0));
    let resp = ui.interact(rect, Id::new("friebrogz_shield"), Sense::click());
    let resp = resp.on_hover_text(cx.tr.adblock_title);
    let icon_rect = Rect::from_min_size(rect.min, vec2(28.0, 28.0));
    let glyph = if on { ph::SHIELD_CHECK } else { ph::SHIELD_SLASH };
    widgets::paint_icon(ui, s, glyph, icon_rect, &resp, true, true, 17.0);
    if let Some(c) = &count {
        let end = widgets::tabular(ui.painter(), pos2(icon_rect.right() - 1.0, rect.center().y), c, font, s.screen_text, w);
        theme::paint_sparkle(
            ui.painter(),
            pos2(icon_rect.right() + end + 1.0, rect.top() + 3.0),
            4.0,
            s.hot,
            theme::twinkle(cx.fx, 1.3),
        );
    }

    let palette = theme::palette(s.dark);
    let frame = theme::panel_frame(&palette).fill(with_alpha(s.glass_solid, 0.97));
    let mut toggle = false;
    egui::Popup::from_toggle_button_response(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::BOTTOM_END)
        .frame(frame)
        .show(|ui| {
            ui.set_min_width(250.0);
            widgets::gradient_heading(ui, s, cx.tr.adblock_title, 15.0);
            ui.add_space(6.0);
            let (plate, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(plate, radius(10.0), s.screen);
            painter.rect_stroke(plate, radius(10.0), stroke(1.0, with_alpha(s.cyan, 0.7)), egui::StrokeKind::Inside);
            let n = page.blocked.to_string();
            widgets::led_text(
                painter,
                pos2(plate.left() + 14.0, plate.center().y),
                &n,
                26.0,
                s.screen_text,
                with_alpha(s.screen_text, 0.08),
            );
            ui.label(egui::RichText::new(cx.tr.blocked_on_page).color(s.text_dim).font(theme::regular(12.0)));
            ui.add_space(4.0);
            widgets::separator(ui, s);
            ui.add_space(4.0);
            let global = cx.f.settings.adblock.enabled;
            let mut site_on = on;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(cx.tr.block_on_site).color(s.text).font(theme::regular(13.5)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(global, |ui| {
                        if widgets::switch(ui, s, &mut site_on).changed() {
                            toggle = true;
                        }
                    });
                });
            });
            if !global {
                ui.label(egui::RichText::new(cx.tr.adblock_off_global).color(s.text_dim).font(theme::regular(12.0)));
            }
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(cx.tr.rule_count(cx.f.lang, cx.f.adblock.rule_count))
                    .color(s.text_dim)
                    .font(theme::regular(12.0)),
            );
        });
    if toggle {
        cx.emit(Action::ToggleSiteAdblock);
    }
}

fn address_field(ui: &mut Ui, cx: &mut Cx, st: &mut State, rect: Rect) {
    let s = cx.sk;
    let ctx = ui.ctx().clone();
    let id = Id::new("friebrogz_url");
    let page = cx.f.page;
    let suggestions = cx.f.suggestions;

    let area = ui.interact(rect, id.with("area"), Sense::click());
    // The first frame of an overlay Area is an invisible sizing pass that cannot take focus:
    // keep the request pending until the field is really shown.
    let mut begin = !ui.is_sizing_pass() && std::mem::take(&mut st.focus_url);
    if !st.url_editing && area.clicked() {
        begin = true;
    }
    if begin {
        st.url_editing = true;
        st.url_text.clear();
        st.url_text.push_str(&page.url);
        st.url_select_all = true;
        st.url_sel = None;
        ctx.memory_mut(|m| m.request_focus(id));
    }
    let editing = st.url_editing;

    // Field plate.
    let hover = ctx.animate_bool_with_time(id.with("hover"), area.hovered() || editing, 0.12);
    let painter = ui.painter();
    let r = 11.0;
    if editing {
        theme::paint_glow(painter, rect, r, s.cyan, 0.9);
    } else if hover > 0.01 {
        theme::paint_glow(painter, rect, r, s.violet_hi, 0.5 * hover);
    }
    painter.rect_filled(rect, radius(r), Color32::from_rgb(0x10, 0x0A, 0x20));
    let (left, width) = (rect.left(), rect.width().max(1.0));
    let (c0, c1, edit) = (s.violet, s.cyan, editing);
    theme::ring(painter, rect, r, 0.0, if editing { -1.8 } else { -1.2 }, move |p, _, _| {
        let k = (p.x - left) / width;
        let base = theme::lerp_color(c0, c1, k);
        with_alpha(base, if edit { 1.0 } else { 0.55 })
    });

    let cy = rect.center().y;
    let mut text_left = rect.left() + 12.0;
    if page.secure && !page.url.is_empty() {
        painter.text(pos2(rect.left() + 18.0, cy), Align2::CENTER_CENTER, ph::LOCK_SIMPLE, theme::icon(14.0), s.screen_text);
        let lock = Rect::from_center_size(pos2(rect.left() + 18.0, cy), vec2(18.0, 18.0));
        ui.interact(lock, id.with("lock"), Sense::hover()).on_hover_text(cx.tr.secure);
        text_left = rect.left() + 32.0;
    }
    let mut text_right = rect.right() - 10.0;
    if (page.zoom - 1.0).abs() > 0.005 {
        let label = format!("{}%", (page.zoom * 100.0).round() as i32);
        let font = theme::semibold(11.5);
        let w = widgets::tabular_width(painter, &label, &font) + 14.0;
        let pill = Rect::from_min_size(pos2(rect.right() - 6.0 - w, cy - 10.0), vec2(w, 20.0));
        let zr = ui.interact(pill, id.with("zoom"), Sense::click()).on_hover_text(cx.tr.reload.to_owned() + " 100%");
        let painter = ui.painter();
        painter.rect_filled(pill, radius(10.0), with_alpha(s.hot, if zr.hovered() { 0.30 } else { 0.18 }));
        painter.rect_stroke(pill, radius(10.0), stroke(1.0, with_alpha(s.hot, 0.8)), egui::StrokeKind::Inside);
        widgets::tabular(painter, pos2(pill.left() + 7.0, cy), &label, font, s.hot, w);
        if zr.clicked() {
            cx.emit(Action::ZoomReset);
        }
        text_right = pill.left() - 6.0;
    }
    let avail = (text_right - text_left).max(10.0);

    if !editing {
        let painter = ui.painter();
        if page.url.is_empty() {
            widgets::text_left(painter, pos2(text_left, cy), cx.tr.search_or_address, theme::regular(13.5), s.screen_dim, avail);
        } else {
            let (host, rest) = split_url(&page.url);
            let used = widgets::tabular(painter, pos2(text_left, cy), host, theme::semibold(13.5), s.screen_text, avail);
            if !rest.is_empty() && avail - used > 14.0 {
                widgets::tabular(painter, pos2(text_left + used, cy), rest, theme::regular(13.5), s.screen_dim, avail - used);
            }
        }
        return;
    }

    // Editing: key handling that must run before the TextEdit sees the keys.
    let n = suggestions.len().min(MAX_SUGGESTIONS);
    if n > 0 {
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
            st.url_sel = Some(st.url_sel.map_or(0, |i| (i + 1).min(n - 1)));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            st.url_sel = match st.url_sel {
                Some(0) | None => None,
                Some(i) => Some(i - 1),
            };
        }
    }
    if st.url_select_all {
        let mut state = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
        let end = st.url_text.chars().count();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(end),
        )));
        state.store(&ctx, id);
        st.url_select_all = false;
    }
    let inner = Rect::from_min_max(pos2(text_left, rect.top() + 3.0), pos2(text_right, rect.bottom() - 3.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    let resp = egui::TextEdit::singleline(&mut st.url_text)
        .id(id)
        .frame(egui::Frame::NONE)
        .font(theme::regular(13.5))
        .text_color(s.screen_text)
        .desired_width(inner.width())
        .margin(egui::Margin::ZERO)
        .vertical_align(Align::Center)
        .show(&mut child)
        .response;
    if resp.has_focus() {
        cx.kb_focus = true;
    }
    if resp.changed() {
        st.url_sel = None;
        cx.emit(Action::QueryChanged(st.url_text.clone()));
    }

    // Dropdown.
    let mut picked: Option<String> = None;
    if n > 0 {
        picked = suggestion_list(&ctx, cx, Id::new("friebrogz_url_dd"), rect, 330.0, st.url_sel, &mut st.dropdown_rect);
    } else {
        st.dropdown_rect = None;
    }

    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    let esc = ctx.input(|i| i.key_pressed(Key::Escape));
    if let Some(url) = picked {
        cx.emit(Action::OpenUrl(url));
        st.url_editing = false;
    } else if resp.lost_focus() && enter {
        match st.url_sel.and_then(|i| suggestions.get(i)) {
            Some(sg) => cx.emit(Action::OpenUrl(sg.url.clone())),
            None => {
                let text = st.url_text.trim();
                if !text.is_empty() {
                    cx.emit(Action::Navigate(text.to_owned()));
                }
            }
        }
        st.url_editing = false;
    } else if esc {
        st.url_editing = false;
        resp.surrender_focus();
        cx.emit(Action::FocusContent);
    } else if !resp.has_focus() {
        let pointer_in_dropdown = st.dropdown_rect.is_some_and(|r| {
            ctx.pointer_hover_pos().is_some_and(|p| r.contains(p))
                && ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
        });
        if !pointer_in_dropdown {
            st.url_editing = false;
        }
    }
    if !st.url_editing {
        st.dropdown_rect = None;
        st.url_sel = None;
    }
}

/// Suggestion dropdown under `anchor` (Foreground layer, above the page). Returns the URL of a
/// clicked row. `rect_out` receives the dropdown's rect.
pub fn suggestion_list(
    ctx: &Context,
    cx: &Cx,
    id: Id,
    anchor: Rect,
    min_width: f32,
    selected: Option<usize>,
    rect_out: &mut Option<Rect>,
) -> Option<String> {
    let s = cx.sk;
    let screen = ctx.content_rect();
    let width = anchor.width().max(min_width).min(screen.right() - anchor.left() - 8.0);
    let mut picked = None;
    let out = Area::new(id).order(Order::Foreground).fixed_pos(pos2(anchor.left(), anchor.bottom() + 8.0)).show(ctx, |ui| {
        let palette = theme::palette(s.dark);
        let frame = theme::panel_frame(&palette).fill(with_alpha(s.glass_solid, 0.97)).inner_margin(egui::Margin::same(6));
        frame.show(ui, |ui| {
            ui.set_width(width - 12.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, sg) in cx.f.suggestions.iter().take(MAX_SUGGESTIONS).enumerate() {
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                let painter = ui.painter();
                let hot = resp.hovered() || selected == Some(i);
                if hot {
                    theme::paint_glow(painter, row, 9.0, s.violet_hi, 0.45);
                    painter.rect_filled(row, radius(9.0), s.glass_hover);
                    let col = if selected == Some(i) { s.cyan } else { s.violet_hi };
                    painter.rect_stroke(row, radius(9.0), stroke(1.0, with_alpha(col, 0.9)), egui::StrokeKind::Inside);
                }
                painter.text(pos2(row.left() + 18.0, row.center().y), Align2::CENTER_CENTER, ph::GLOBE_SIMPLE, theme::icon(15.0), s.cyan_text);
                let (host, rest) = split_url(&sg.url);
                let title = if sg.title.trim().is_empty() { host } else { sg.title.trim() };
                let text_w = row.width() - 44.0;
                widgets::text_left(painter, pos2(row.left() + 36.0, row.top() + 15.0), title, theme::semibold(13.5), s.text, text_w);
                let mut addr = String::with_capacity(host.len() + rest.len());
                addr.push_str(host);
                addr.push_str(rest);
                widgets::text_left(painter, pos2(row.left() + 36.0, row.top() + 32.0), &addr, theme::regular(12.0), s.cyan_text, text_w);
                if resp.clicked() {
                    picked = Some(sg.url.clone());
                }
            }
        });
    });
    *rect_out = Some(out.response.rect);
    picked
}
