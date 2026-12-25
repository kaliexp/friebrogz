//! Window-level pieces around the page: the steel pull handle, the compact overlay sidebar,
//! the rim and fillets over the page, the status pill and the crash notice.

use std::time::Duration;

use egui::{Align2, Area, Color32, Context, Id, LayerId, Order, Rect, Sense, Shadow, Ui, pos2, vec2};

use crate::model::{Action, Frame};
use crate::sidebar;
use crate::state::{Cx, State};
use crate::theme::{self, INSET, PAGE_RADIUS, Skin, radius, stroke, with_alpha};
use crate::util::clamp_sidebar;
use crate::widgets::{self, ButtonKind};

/// Sidebar width for this frame: the live drag value, the just-released value until the app has
/// applied it, else the setting.
pub fn sidebar_width(st: &mut State, frame: &Frame) -> f32 {
    let setting = clamp_sidebar(frame.settings.ui.sidebar_width);
    if let Some(w) = st.drag_width {
        return w.round();
    }
    if let Some((w, left)) = st.width_override {
        if (setting - w).abs() < 0.5 || left == 0 {
            st.width_override = None;
        } else {
            st.width_override = Some((w, left - 1));
            return w.round();
        }
    }
    setting.round()
}

/// The pointer is inside `rect` and no chrome layer (menu, overlay, dialog) lies over it there.
pub fn content_hovered(ctx: &Context, rect: Rect, allowed: bool) -> bool {
    allowed
        && ctx.pointer_hover_pos().is_some_and(|pos| {
            rect.contains(pos) && ctx.layer_id_at(pos).is_none_or(|layer| layer.order == Order::Background)
        })
}

/// Compact mode has no sidebar: the 8 px strip along the top still drags the window.
pub fn compact_top_drag(ui: &mut Ui, cx: &mut Cx, screen: Rect) {
    let strip = Rect::from_min_max(screen.min, pos2(screen.right(), screen.top() + INSET));
    let resp = ui.interact(strip, Id::new("friebrogz_top_drag"), Sense::click());
    if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
        cx.emit(Action::StartWindowDrag);
    }
    if resp.double_clicked() {
        cx.emit(Action::ToggleMaximize);
    }
}

/// The page window's fill when the UI (start page, settings) occupies it instead of the page.
pub fn paint_window_fill(ui: &Ui, rect: Rect, s: &Skin) {
    let (top, height) = (rect.top(), rect.height().max(1.0));
    let (a, b) = if s.dark {
        (Color32::from_rgb(0x16, 0x0E, 0x2C), Color32::from_rgb(0x08, 0x05, 0x14))
    } else {
        (Color32::from_rgb(0xFF, 0xFD, 0xFF), Color32::from_rgb(0xEE, 0xE8, 0xF8))
    };
    theme::fill_gradient(ui.painter(), rect, PAGE_RADIUS, move |p| theme::lerp_color(a, b, (p.y - top) / height));
}

/// Brushed-steel pull handle in the 8 px gap between sidebar and page.
pub fn resize_handle(ui: &mut Ui, cx: &mut Cx, st: &mut State, width: f32, screen: Rect) {
    let hit = Rect::from_min_max(pos2(width - 2.0, screen.top()), pos2(width + INSET, screen.bottom()));
    let resp = ui.interact(hit, Id::new("friebrogz_sidebar_resize"), Sense::drag());
    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if resp.drag_started() {
        st.drag_width = Some(width);
    }
    if resp.dragged()
        && let Some(pos) = ui.ctx().pointer_interact_pos()
    {
        st.drag_width = Some(clamp_sidebar(pos.x - INSET / 2.0));
    }
    if resp.drag_stopped()
        && let Some(w) = st.drag_width.take()
    {
        let w = clamp_sidebar(w).round();
        st.width_override = Some((w, 12));
        cx.emit(Action::SidebarResized(w));
    }
    let s = cx.sk;
    let active = resp.hovered() || resp.dragged();
    let k = ui.ctx().animate_bool_with_time(resp.id, active, 0.12);
    let pill = Rect::from_center_size(pos2(width + INSET / 2.0, screen.center().y), vec2(6.0, 76.0));
    let painter = ui.painter();
    if k > 0.01 {
        theme::paint_glow(painter, pill, 3.0, s.cyan, 0.9 * k);
    }
    let (top, height) = (pill.top(), pill.height());
    let steel = [
        Color32::from_rgb(0xF2, 0xF4, 0xF8),
        Color32::from_rgb(0xA9, 0xB0, 0xBD),
        Color32::from_rgb(0x69, 0x70, 0x7E),
    ];
    theme::fill_gradient(painter, pill, 3.0, move |p| theme::gradient(&steel, (p.y - top) / height));
    // Brushing: fine horizontal lines.
    let mut y = pill.top() + 2.0;
    while y < pill.bottom() - 1.0 {
        painter.line_segment([pos2(pill.left() + 0.5, y), pos2(pill.right() - 0.5, y)], stroke(1.0, Color32::from_black_alpha(34)));
        y += 3.0;
    }
    painter.rect_stroke(pill, radius(3.0), stroke(1.0, with_alpha(s.violet_hi, 0.55 + 0.4 * k)), egui::StrokeKind::Inside);
}

/// Compact mode: the sidebar floats over the page while the pointer touches the left edge.
pub fn compact_overlay(ctx: &Context, cx: &mut Cx, st: &mut State, width: f32, screen: Rect) {
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let in_trigger = pointer.is_some_and(|p| p.x <= 6.0 && screen.contains(p));
    let over = pointer.zip(st.overlay_rect).is_some_and(|(p, r)| r.expand2(vec2(12.0, 0.0)).contains(p));
    let busy = egui::Popup::is_any_open(ctx)
        || st.url_editing
        || st.rename.is_some()
        || egui::DragAndDrop::has_any_payload(ctx);
    if !in_trigger && !over {
        st.overlay_suppressed = false;
    }
    if st.focus_url {
        st.overlay_open = true;
        st.overlay_suppressed = false;
    } else if in_trigger && !st.overlay_suppressed {
        st.overlay_open = true;
    } else if st.overlay_open && !(over || busy) {
        st.overlay_open = false;
    }
    let t = ctx.animate_bool_with_time_and_easing(
        Id::new("friebrogz_compact_slide"),
        st.overlay_open,
        0.15,
        egui::emath::easing::cubic_out,
    );
    if t <= 0.0 {
        st.overlay_rect = None;
        return;
    }
    let s = cx.sk;
    let size = vec2(width, screen.height() - 2.0 * INSET);
    let x = INSET - (width + INSET + 40.0) * (1.0 - t);
    let rect = Rect::from_min_size(pos2(x, screen.top() + INSET), size);
    Area::new(Id::new("friebrogz_compact_overlay"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ctx, |ui| {
            let painter = ui.painter();
            painter.add(
                Shadow { offset: [8, 10], blur: 40, spread: 0, color: with_alpha(s.shadow, 0.9 * t) }
                    .as_shape(rect, radius(14.0)),
            );
            theme::paint_glow(painter, rect, 14.0, s.violet, 0.7 * t);
            theme::paint_glass(painter, rect, 14.0, s, true);
            sidebar::show(ui, cx, st, rect);
        });
    st.overlay_rect = Some(rect);
}

/// Heat of the rim, 0..=1: eases up while loading and cools after. Requests repaints at
/// <= 30 fps only while loading or cooling.
pub fn heat(ctx: &Context, loading: bool) -> f32 {
    let h = ctx.animate_value_with_time(Id::new("friebrogz_rim_heat"), if loading { 1.0 } else { 0.0 }, 0.5);
    if loading {
        ctx.request_repaint_after(Duration::from_millis(33));
    }
    h
}

/// Fillets, rim and status pill, in a layer above the page.
pub fn paint_chrome_over_page(ctx: &Context, cx: &Cx, rect: Rect, show_content: bool, heat: f32, screen: Rect) {
    let s = cx.sk;
    let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::new("friebrogz_rim")));
    if show_content {
        theme::paint_fillets(&painter, rect, PAGE_RADIUS, screen, s);
    }
    theme::paint_page_rim(&painter, rect, PAGE_RADIUS, heat, ctx.input(|i| i.time), s);
    if show_content && let Some(text) = &cx.f.page.status_text {
        let max = (rect.width() * 0.6).min(560.0);
        let galley = widgets::truncated(&painter, text, theme::regular(12.0), s.screen_text, max);
        let size = galley.size() + vec2(22.0, 10.0);
        let pill = Rect::from_min_size(pos2(rect.left() + 12.0, rect.bottom() - 12.0 - size.y), size);
        theme::paint_glow(&painter, pill, size.y / 2.0, s.cyan, 0.5);
        painter.rect_filled(pill, radius(size.y / 2.0), s.screen);
        painter.rect_stroke(pill, radius(size.y / 2.0), stroke(1.0, with_alpha(s.cyan, 0.8)), egui::StrokeKind::Inside);
        painter.galley(pill.min + vec2(11.0, 5.0), galley, s.screen_text);
    }
}

/// Crash notice over the content area: message plus a Reload button.
pub fn crash_notice(ctx: &Context, cx: &mut Cx, rect: Rect) {
    let Some(message) = cx.f.page.crashed.as_deref() else { return };
    let s = cx.sk;
    // An Area, not a bare `layer_painter`: in screenshots the painter layer drew over the card
    // (card text measured 1.3:1); the Area sits below the card Area created after it.
    let scrim_color = with_alpha(s.body_bottom, 0.88);
    Area::new(Id::new("friebrogz_crash_scrim")).order(Order::Middle).fixed_pos(rect.min).show(ctx, |ui| {
        let (r, _) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
        ui.painter().rect_filled(r, radius(PAGE_RADIUS), scrim_color);
    });
    let palette = theme::palette(s.dark);
    let mut reload = false;
    Area::new(Id::new("friebrogz_crash_notice"))
        .order(Order::Middle)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(rect.center())
        .show(ctx, |ui| {
            let frame = theme::panel_frame(&palette).fill(s.glass_solid).inner_margin(egui::Margin::same(22));
            frame.show(ui, |ui| {
                ui.set_max_width(380.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(egui_phosphor::regular::WARNING).font(theme::icon(34.0)).color(s.danger));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(cx.tr.crash_title).font(theme::semibold(17.0)).color(s.text));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(message).font(theme::regular(13.0)).color(s.text_dim));
                    ui.add_space(14.0);
                    if widgets::text_button(ui, s, cx.tr.reload_page, ButtonKind::Primary, true).clicked() {
                        reload = true;
                    }
                });
            });
        });
    if reload {
        cx.emit(Action::Reload);
    }
}
