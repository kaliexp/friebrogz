//! The sidebar: drag strip, control panel, extension row, Essentials grid, tabs, "New tab",
//! workspace orbs, compact/settings buttons and the LED memory readout.

use egui::{
    Align, Align2, Color32, DragAndDrop, Id, LayerId, Layout, Order, Rect, Response, ScrollArea, Sense, Ui,
    UiBuilder, pos2, vec2,
};
use egui_phosphor::regular as ph;

use crate::model::{Action, ExtensionView, TabView, WorkspaceView};
use crate::state::{Cx, Rename, State};
use crate::theme::{self, ACCENT_PRESETS, Skin, radius, stroke, with_alpha};
use crate::urlbar;
use crate::util::{format_bytes, initial, tab_title};
use crate::widgets;
use friebrogz_core::sysmem::Pressure;

/// Payload of a tab being dragged within the list.
struct TabDrag {
    id: u64,
    from: usize,
}

const ROW_H: f32 = 36.0;
const WS_ICONS: [&str; 12] = [
    ph::HOUSE,
    ph::BRIEFCASE,
    ph::BOOK_OPEN,
    ph::CODE,
    ph::GAME_CONTROLLER,
    ph::MUSIC_NOTE,
    ph::SHOPPING_CART,
    ph::HEART,
    ph::ROCKET,
    ph::PALETTE,
    ph::LIGHTNING,
    ph::STAR,
];

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State, rect: Rect) {
    ui.allocate_rect(rect, Sense::hover());
    let bg = ui.interact(rect, Id::new("friebrogz_sidebar_bg"), Sense::click());
    let inner = Rect::from_min_max(pos2(rect.left() + 10.0, rect.top()), pos2(rect.right() - 10.0, rect.bottom() - 8.0));
    let mut ui = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
    ui.set_clip_rect(rect);
    let ui = &mut ui;
    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);

    // Drag strip (native buttons may live here).
    let top = if cx.f.top_inset > 0.0 { cx.f.top_inset } else { 10.0 };
    let strip = ui.allocate_response(vec2(inner.width(), top), Sense::click());
    if (strip.hovered() || bg.hovered()) && ui.input(|i| i.pointer.primary_pressed()) {
        cx.emit(Action::StartWindowDrag);
    }
    if strip.double_clicked() {
        cx.emit(Action::ToggleMaximize);
    }

    urlbar::show_panel(ui, cx, st);
    extension_row(ui, cx);
    essentials(ui, cx);

    let ws_rows = workspace_rows(cx, inner.width());
    let bottom_h = 74.0 + 34.0 * ws_rows as f32;
    let list_h = (inner.bottom() - ui.cursor().top() - bottom_h).max(60.0);
    ScrollArea::vertical()
        .id_salt("friebrogz_tabs")
        .max_height(list_h)
        .auto_shrink([false, false])
        .show(ui, |ui| tab_list(ui, cx, st));
    bottom_bar(ui, cx, st);
}

fn extension_row(ui: &mut Ui, cx: &mut Cx) {
    let s = cx.sk;
    let list: Vec<&ExtensionView> = cx.f.extensions.iter().filter(|e| e.enabled && e.has_popup).collect();
    if list.is_empty() {
        return;
    }
    let mut open: Option<(String, Rect)> = None;
    ui.horizontal_wrapped(|ui| {
        for ext in list {
            let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
            let resp = resp.on_hover_text(&ext.name);
            if resp.hovered() {
                theme::paint_glow(ui.painter(), rect, 9.0, s.violet_hi, 0.6);
            }
            ui.painter().rect_filled(rect, radius(9.0), s.glass_solid);
            ui.painter().rect_stroke(rect, radius(9.0), stroke(1.0, s.rim), egui::StrokeKind::Inside);
            match ext.icon {
                Some(tex) => {
                    let img = Rect::from_center_size(rect.center(), vec2(18.0, 18.0));
                    ui.painter().image(tex, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, ph::PUZZLE_PIECE, theme::icon(16.0), s.text);
                }
            }
            if !ext.badge.is_empty() {
                widgets::badge(ui.painter(), pos2(rect.right() + 3.0, rect.top() - 3.0), &ext.badge, s);
            }
            if resp.clicked() {
                open = Some((ext.id.clone(), resp.rect));
            }
        }
    });
    if let Some((id, anchor)) = open {
        cx.emit(Action::OpenExtensionPopup { id, anchor });
    }
}

/// Active tab: a neon gradient pill with a glow (the fill stays dark so text keeps its contrast).
pub(crate) fn paint_active(painter: &egui::Painter, rect: Rect, r: f32, s: &Skin) {
    theme::paint_glow(painter, rect, r, s.violet, 0.8);
    theme::paint_glow(painter, rect.shrink(1.0), r, s.flame_hi, 0.30);
    painter.rect_filled(rect, radius(r), s.glass_solid);
    let (left, width) = (rect.left(), rect.width().max(1.0));
    let tint = [s.flame, s.magenta, s.violet];
    theme::fill_gradient(painter, rect, r, move |p| with_alpha(theme::gradient(&tint, (p.x - left) / width), 0.34));
    let edge = [s.flame_hi, s.magenta, s.cyan];
    theme::ring(painter, rect, r, 0.0, -1.6, move |p, _, _| {
        with_alpha(theme::gradient(&edge, (p.x - left) / width), 0.95)
    });
    painter.line_segment(
        [pos2(rect.left() + r, rect.top() + 1.8), pos2(rect.right() - r, rect.top() + 1.8)],
        stroke(1.0, s.highlight),
    );
}

/// Hover: a holographic shimmer (hue slides along the row when effects are on).
pub(crate) fn paint_shimmer(painter: &egui::Painter, rect: Rect, r: f32, s: &Skin, fx: Option<f64>) {
    let (left, width) = (rect.left(), rect.width().max(1.0));
    let shift = fx.map_or(0.0, |t| (t * 0.35).fract() as f32);
    let hues = [s.cyan, s.violet, s.magenta, s.flame_hi, s.cyan];
    painter.rect_filled(rect, radius(r), s.glass_hover);
    theme::fill_gradient(painter, rect, r, move |p| {
        with_alpha(theme::gradient(&hues, ((p.x - left) / width + shift).fract()), 0.20)
    });
    theme::ring(painter, rect, r, 0.0, -1.0, move |p, _, _| {
        with_alpha(theme::gradient(&hues, ((p.x - left) / width + shift).fract()), 0.65)
    });
}

fn favicon(painter: &egui::Painter, tex: Option<egui::TextureId>, rect: Rect, dim: bool, s: &Skin) {
    match tex {
        Some(id) => {
            let tint = if dim { Color32::from_white_alpha(120) } else { Color32::WHITE };
            painter.image(id, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
        }
        None => {
            let c = if dim { with_alpha(s.text_dim, 0.7) } else { s.text_dim };
            painter.text(rect.center(), Align2::CENTER_CENTER, ph::GLOBE, theme::icon(rect.width()), c);
        }
    }
}

fn essentials(ui: &mut Ui, cx: &mut Cx) {
    if cx.f.essentials.is_empty() {
        return;
    }
    let s = cx.sk;
    let avail = ui.available_width();
    let cols = if avail >= 220.0 { 4 } else { 3 };
    let gap = 6.0;
    let tile = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor().min(64.0);
    let f = cx.f;
    for row in f.essentials.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for tab in row {
                let (rect, _) = ui.allocate_exact_size(vec2(tile, tile.min(52.0)), Sense::hover());
                let resp = ui.interact(rect, Id::new(("friebrogz_essential", tab.id)), Sense::click());
                let active = f.active_tab == Some(tab.id);
                let r = 12.0;
                if active {
                    paint_active(ui.painter(), rect, r, s);
                } else if resp.hovered() {
                    paint_shimmer(ui.painter(), rect, r, s, cx.fx);
                } else {
                    ui.painter().rect_filled(rect, radius(r), s.glass);
                    ui.painter().rect_stroke(rect, radius(r), stroke(1.0, s.rim), egui::StrokeKind::Inside);
                }
                let icon = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
                favicon(ui.painter(), tab.favicon, icon, !tab.loaded, s);
                if tab.loading {
                    widgets::spinner(ui.ctx(), ui.painter(), pos2(rect.right() - 9.0, rect.top() + 9.0), 4.5, s.cyan_hi);
                } else if tab.crashed {
                    ui.painter().text(
                        pos2(rect.right() - 9.0, rect.top() + 9.0),
                        Align2::CENTER_CENTER,
                        ph::WARNING,
                        theme::icon(12.0),
                        s.danger,
                    );
                } else if tab.audible {
                    ui.painter().text(
                        pos2(rect.right() - 9.0, rect.top() + 9.0),
                        Align2::CENTER_CENTER,
                        ph::SPEAKER_HIGH,
                        theme::icon(12.0),
                        s.cyan_text,
                    );
                }
                let title = tab_title(&tab.title, &tab.url).unwrap_or(cx.tr.new_tab);
                let resp = tab_tooltip(resp, cx, tab, title);
                if resp.clicked() {
                    cx.emit(Action::ActivateTab(tab.id));
                }
                tab_context_menu(&resp, cx, tab);
            }
        });
    }
    widgets::separator(ui, s);
}

fn tab_list(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let s = cx.sk;
    let f = cx.f;
    st.row_rects.clear();
    let list_top = ui.cursor().top();
    let mut last_pinned_sep = false;
    for (i, tab) in f.tabs.iter().enumerate() {
        if !tab.pinned && !last_pinned_sep && i > 0 && f.tabs[0].pinned {
            widgets::separator(ui, s);
            last_pinned_sep = true;
        }
        tab_row(ui, cx, st, tab, i);
    }

    // New tab row.
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    if resp.hovered() {
        paint_shimmer(ui.painter(), rect, 11.0, s, cx.fx);
    }
    ui.painter().text(
        pos2(rect.left() + 20.0, rect.center().y),
        Align2::CENTER_CENTER,
        ph::PLUS,
        theme::icon(15.0),
        s.cyan_text,
    );
    ui.painter().text(
        pos2(rect.left() + 38.0, rect.center().y),
        Align2::LEFT_CENTER,
        cx.tr.new_tab,
        theme::regular(13.5),
        s.text_dim,
    );
    if resp.clicked() {
        cx.emit(Action::NewTab);
    }

    // Drag and drop: insertion marker while dragging, MoveTab on release.
    let ctx = ui.ctx().clone();
    if let Some(payload) = DragAndDrop::payload::<TabDrag>(&ctx)
        && let Some(pos) = ctx.pointer_interact_pos()
    {
        let slot = st.row_rects.iter().position(|(r, _)| pos.y < r.center().y).unwrap_or(st.row_rects.len());
        if let Some((r, _)) = st.row_rects.get(slot).or(st.row_rects.last()) {
            let y = if slot < st.row_rects.len() { r.top() - 2.0 } else { r.bottom() + 2.0 };
            let x0 = r.left() + 6.0;
            let x1 = r.right() - 6.0;
            let line = Rect::from_min_max(pos2(x0, y - 1.5), pos2(x1, y + 1.5));
            theme::paint_glow(ui.painter(), line, 1.5, s.cyan, 0.9);
            ui.painter().rect_filled(line, radius(1.5), s.cyan_hi);
        }
        if ctx.input(|i| i.pointer.any_released()) && pos.y >= list_top - 4.0 {
            let to = if slot > payload.from { slot - 1 } else { slot };
            if to != payload.from && !st.row_rects.is_empty() {
                cx.emit(Action::MoveTab { tab: payload.id, index: to.min(f.tabs.len() - 1) });
            }
        }
    }
}

fn tab_row(ui: &mut Ui, cx: &mut Cx, st: &mut State, tab: &TabView, index: usize) {
    let s = cx.sk;
    let avail = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(avail, ROW_H), Sense::hover());
    let resp = ui.interact(rect, Id::new(("friebrogz_tab", tab.id)), Sense::click_and_drag());
    st.row_rects.push((rect, tab.id));
    let ctx = ui.ctx().clone();
    let close_rect = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(24.0, 24.0));
    let close = ui.interact(close_rect, resp.id.with("close"), Sense::click());
    let active = cx.f.active_tab == Some(tab.id);
    let hot = resp.hovered() || close.hovered();
    let being_dragged = ctx.is_being_dragged(resp.id);

    if resp.drag_started() {
        resp.dnd_set_drag_payload(TabDrag { id: tab.id, from: index });
    }
    if being_dragged {
        // Ghost under the pointer.
        if let Some(pos) = ctx.pointer_interact_pos() {
            let ghost = Rect::from_center_size(pos, rect.size());
            let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("friebrogz_tab_ghost")));
            paint_active(&painter, ghost, 11.0, s);
            let title = tab_title(&tab.title, &tab.url).unwrap_or(cx.tr.new_tab);
            widgets::text_left(&painter, pos2(ghost.left() + 38.0, ghost.center().y), title, theme::semibold(13.5), s.text, ghost.width() - 56.0);
        }
    }

    let painter = ui.painter();
    if active && !being_dragged {
        paint_active(painter, rect, 11.0, s);
    } else if hot && !being_dragged {
        paint_shimmer(painter, rect, 11.0, s, cx.fx);
    }
    let alpha_dim = !tab.loaded;
    favicon(painter, tab.favicon, Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(16.0, 16.0)), alpha_dim, s);
    let (title_font, title_color) = if active {
        (theme::semibold(13.5), s.text)
    } else if tab.loaded {
        (theme::regular(13.5), s.text)
    } else {
        (theme::regular(13.5), s.text_dim)
    };
    let title = tab_title(&tab.title, &tab.url).unwrap_or(cx.tr.new_tab);
    widgets::text_left(painter, pos2(rect.left() + 38.0, rect.center().y), title, title_font, title_color, rect.width() - 38.0 - 38.0);

    // Right-hand indicator: close on hover, else crashed, loading, audio, pin.
    let c = close_rect.center();
    if hot && !tab.essential {
        widgets::paint_icon(ui, s, ph::X, close_rect, &close, true, false, 14.0);
        if close.clicked() {
            cx.emit(Action::CloseTab(tab.id));
        }
    } else if tab.crashed {
        painter.text(c, Align2::CENTER_CENTER, ph::WARNING, theme::icon(15.0), s.danger);
    } else if tab.loading {
        widgets::spinner(&ctx, painter, c, 6.0, s.cyan_hi);
    } else if tab.audible {
        painter.text(c, Align2::CENTER_CENTER, ph::SPEAKER_HIGH, theme::icon(15.0), s.cyan_text);
    } else if tab.pinned {
        painter.text(c, Align2::CENTER_CENTER, ph::PUSH_PIN, theme::icon(13.0), s.text_dim);
    }

    if resp.clicked() && !close.hovered() {
        cx.emit(Action::ActivateTab(tab.id));
    }
    if resp.middle_clicked() {
        cx.emit(Action::CloseTab(tab.id));
    }
    let resp = tab_tooltip(resp, cx, tab, title);
    tab_context_menu(&resp, cx, tab);
}

/// Hover card: the title, plus one line for the tab's notable state.
fn tab_tooltip(resp: Response, cx: &Cx, tab: &TabView, title: &str) -> Response {
    let (s, tr) = (cx.sk, cx.tr);
    resp.on_hover_ui(|ui| {
        ui.label(egui::RichText::new(title).font(theme::semibold(13.0)).color(s.text));
        let status = if tab.crashed {
            Some(tr.tab_crashed)
        } else if tab.audible {
            Some(tr.playing_audio)
        } else if !tab.loaded {
            Some(tr.unloaded)
        } else if tab.pinned {
            Some(tr.pinned_tab)
        } else {
            None
        };
        if let Some(text) = status {
            ui.label(egui::RichText::new(text).font(theme::regular(12.0)).color(s.text_dim));
        }
    })
}

fn tab_context_menu(resp: &Response, cx: &mut Cx, tab: &TabView) {
    let tr = cx.tr;
    let f = cx.f;
    let mut out: Vec<Action> = Vec::new();
    egui::Popup::context_menu(resp).show(|ui| {
        ui.set_min_width(190.0);
        if !tab.essential && ui.button(if tab.pinned { tr.unpin } else { tr.pin }).clicked() {
            out.push(Action::SetPinned(tab.id, !tab.pinned));
            ui.close();
        }
        if ui.button(if tab.essential { tr.remove_essentials } else { tr.add_essentials }).clicked() {
            out.push(Action::SetEssential(tab.id, !tab.essential));
            ui.close();
        }
        if ui.button(tr.duplicate).clicked() {
            out.push(Action::DuplicateTab(tab.id));
            ui.close();
        }
        if ui.add_enabled(tab.loaded, egui::Button::new(tr.unload)).clicked() {
            out.push(Action::UnloadTab(tab.id));
            ui.close();
        }
        let others = f.workspaces.len() > 1;
        ui.add_enabled_ui(others, |ui| {
            ui.menu_button(tr.move_to_workspace, |ui| {
                for (i, ws) in f.workspaces.iter().enumerate() {
                    if i != f.active_workspace && ui.button(&ws.name).clicked() {
                        out.push(Action::MoveTabToWorkspace { tab: tab.id, workspace: i });
                        ui.close();
                    }
                }
            });
        });
        if !tab.essential {
            ui.separator();
            if ui.button(tr.close).clicked() {
                out.push(Action::CloseTab(tab.id));
                ui.close();
            }
        }
    });
    cx.actions.extend(out);
}

/// Rows the workspace orbs take at this width (orbs + the plus button).
fn workspace_rows(cx: &Cx, width: f32) -> usize {
    let per_row = ((width + 6.0) / 36.0).floor().max(1.0) as usize;
    (cx.f.workspaces.len() + 1).div_ceil(per_row).clamp(1, 3) - 1
}

fn bottom_bar(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let s = cx.sk;
    let f = cx.f;
    // Orbs.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, ws) in f.workspaces.iter().enumerate() {
            let resp = workspace_orb(ui, cx, ws, i == f.active_workspace);
            if resp.clicked() {
                cx.emit(Action::SwitchWorkspace(i));
            }
            workspace_menu(&resp, cx, st, i, ws);
            rename_box(ui, cx, st, i, resp.rect);
        }
        let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
        let resp = resp.on_hover_text(cx.tr.new_workspace);
        if resp.hovered() {
            theme::paint_glow(ui.painter(), rect, 15.0, s.cyan, 0.7);
        }
        ui.painter().circle_filled(rect.center(), 15.0, s.glass_solid);
        ui.painter().circle_stroke(rect.center(), 14.5, stroke(1.0, with_alpha(s.cyan, 0.7)));
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, ph::PLUS, theme::icon(15.0), s.cyan_text);
        if resp.clicked() {
            cx.emit(Action::NewWorkspace);
        }
    });

    // Memory readout, compact toggle, settings.
    let avail = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(avail, 32.0), Sense::hover());
    let mem = Rect::from_min_max(row.min, pos2(row.right() - 2.0 * 30.0 - 8.0, row.bottom()));
    memory_readout(ui, cx, mem);
    let compact = Rect::from_min_size(pos2(row.right() - 60.0 - 2.0, row.top() + 2.0), vec2(28.0, 28.0));
    let gear = Rect::from_min_size(pos2(row.right() - 28.0, row.top() + 2.0), vec2(28.0, 28.0));
    let resp = ui.interact(compact, Id::new("friebrogz_compact_toggle"), Sense::click()).on_hover_text(cx.tr.compact_mode);
    widgets::paint_icon(ui, s, ph::SIDEBAR_SIMPLE, compact, &resp, true, false, 16.0);
    if f.settings.ui.compact_mode {
        ui.painter().rect_stroke(compact, radius(9.0), stroke(1.0, s.cyan_hi), egui::StrokeKind::Inside);
    }
    if resp.clicked() {
        cx.emit(Action::ToggleCompactMode);
    }
    let resp = ui.interact(gear, Id::new("friebrogz_settings_btn"), Sense::click()).on_hover_text(cx.tr.settings);
    widgets::paint_icon(ui, s, ph::GEAR, gear, &resp, true, false, 17.0);
    if st.settings_open {
        ui.painter().rect_stroke(gear, radius(9.0), stroke(1.0, s.cyan_hi), egui::StrokeKind::Inside);
    }
    if resp.clicked() {
        st.settings_open = !st.settings_open;
    }
}

fn workspace_orb(ui: &mut Ui, cx: &Cx, ws: &WorkspaceView, active: bool) -> Response {
    let s = cx.sk;
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    let resp = ui.interact(rect, Id::new(("friebrogz_ws", ws.id)), Sense::click());
    let resp = resp.on_hover_text(&ws.name);
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let rect = rect.expand(1.5 * hover);
    let accent = Color32::from_rgb(ws.accent[0], ws.accent[1], ws.accent[2]);
    let painter = ui.painter();
    let c = rect.center();
    let r = rect.width() / 2.0;
    theme::paint_glow(painter, rect, r, accent, if active { 1.0 } else { 0.35 + 0.5 * hover });
    let label = if ws.icon.is_empty() { initial(&ws.name) } else { ws.icon.clone() };
    if active {
        painter.circle_filled(c, r, accent);
        painter.circle_stroke(c, r - 0.5, stroke(1.0, Color32::from_white_alpha(120)));
        painter.circle_filled(c - vec2(r * 0.25, r * 0.3), r * 0.38, Color32::from_white_alpha(46));
        let lum = 0.2126 * accent.r() as f32 + 0.7152 * accent.g() as f32 + 0.0722 * accent.b() as f32;
        let ink = if lum > 120.0 { Color32::from_rgb(0x14, 0x0A, 0x24) } else { Color32::WHITE };
        painter.text(c, Align2::CENTER_CENTER, label, theme::semibold(14.0), ink);
    } else {
        painter.circle_filled(c, r, s.glass_solid);
        painter.circle_filled(c, r, with_alpha(accent, 0.20));
        painter.circle_stroke(c, r - 0.8, stroke(1.5, with_alpha(accent, 0.95)));
        painter.text(c, Align2::CENTER_CENTER, label, theme::semibold(14.0), s.text);
    }
    resp
}

fn workspace_menu(resp: &Response, cx: &mut Cx, st: &mut State, index: usize, ws: &WorkspaceView) {
    let tr = cx.tr;
    let can_delete = cx.f.workspaces.len() > 1;
    let mut out: Vec<Action> = Vec::new();
    let mut start_rename = false;
    egui::Popup::context_menu(resp).show(|ui| {
        ui.set_min_width(170.0);
        if ui.button(tr.rename).clicked() {
            start_rename = true;
            ui.close();
        }
        ui.menu_button(tr.workspace_icon, |ui| {
            ui.set_max_width(210.0);
            ui.horizontal_wrapped(|ui| {
                for glyph in WS_ICONS {
                    let b = ui.add_sized(
                        vec2(30.0, 30.0),
                        egui::Button::new(egui::RichText::new(glyph).font(theme::icon(16.0))),
                    );
                    if b.clicked() {
                        out.push(Action::SetWorkspaceIcon(index, glyph.to_owned()));
                        ui.close();
                    }
                }
            });
            if ui.button(tr.letter).clicked() {
                out.push(Action::SetWorkspaceIcon(index, String::new()));
                ui.close();
            }
        });
        ui.menu_button(tr.workspace_accent, |ui| {
            ui.set_max_width(200.0);
            ui.horizontal_wrapped(|ui| {
                for rgb in ACCENT_PRESETS {
                    let (rect, sw) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
                    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    if sw.hovered() || ws.accent == rgb {
                        theme::paint_glow(ui.painter(), rect, 13.0, color, 0.8);
                    }
                    ui.painter().circle_filled(rect.center(), 11.0, color);
                    if ws.accent == rgb {
                        ui.painter().circle_stroke(rect.center(), 12.5, stroke(1.5, Color32::WHITE));
                    }
                    if sw.clicked() {
                        out.push(Action::SetWorkspaceAccent(index, rgb));
                        ui.close();
                    }
                }
            });
        });
        ui.separator();
        if ui.add_enabled(can_delete, egui::Button::new(tr.delete)).clicked() {
            out.push(Action::DeleteWorkspace(index));
            ui.close();
        }
    });
    if start_rename {
        st.rename = Some(Rename { workspace: index, text: ws.name.clone(), focus: true });
    }
    cx.actions.extend(out);
}

/// Inline rename: a small glass field above the orb. Enter or click-away commits, Escape cancels.
fn rename_box(ui: &mut Ui, cx: &mut Cx, st: &mut State, index: usize, anchor: Rect) {
    let Some(rename) = st.rename.as_mut() else { return };
    if rename.workspace != index {
        return;
    }
    let s = cx.sk;
    let ctx = ui.ctx().clone();
    let id = Id::new(("friebrogz_rename", index));
    let mut finish: Option<bool> = None;
    egui::Area::new(Id::new("friebrogz_rename_area"))
        .order(Order::Foreground)
        .fixed_pos(pos2(anchor.left(), anchor.top() - 44.0))
        .show(&ctx, |ui| {
            let palette = theme::palette(s.dark);
            theme::panel_frame(&palette).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                let resp = egui::TextEdit::singleline(&mut rename.text)
                    .id(id)
                    .desired_width(170.0)
                    .font(theme::regular(13.5))
                    .show(ui)
                    .response;
                if rename.focus {
                    resp.request_focus();
                    rename.focus = false;
                }
                cx.kb_focus = true;
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if esc {
                    finish = Some(false);
                } else if enter || resp.lost_focus() {
                    finish = Some(true);
                }
            });
        });
    if let Some(commit) = finish
        && let Some(r) = st.rename.take()
    {
        let name = r.text.trim();
        if commit && !name.is_empty() {
            cx.emit(Action::RenameWorkspace(index, name.to_owned()));
        }
    }
}

fn memory_readout(ui: &mut Ui, cx: &mut Cx, rect: Rect) {
    let s = cx.sk;
    let mem = cx.f.memory;
    let (color, glow) = match mem.pressure {
        Pressure::Normal => (s.screen_orange, 0.45),
        Pressure::Moderate => (s.hot, 0.7),
        Pressure::Critical => (s.screen_red, 1.0),
    };
    let resp = ui.interact(rect, Id::new("friebrogz_mem"), Sense::click());
    let tip = format!("{}\n{}", cx.tr.memory, cx.tr.live_tabs(cx.f.lang, mem.live_tabs, mem.total_tabs));
    let resp = resp.on_hover_text(tip);
    let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    let painter = ui.painter();
    theme::paint_glow(painter, rect, 10.0, color, glow * (0.6 + 0.4 * hover));
    painter.rect_filled(rect, radius(10.0), s.screen);
    painter.rect_stroke(rect, radius(10.0), stroke(1.0, with_alpha(color, 0.65)), egui::StrokeKind::Inside);
    // Recessed top shadow.
    let top = rect.top();
    theme::fill_gradient(painter, Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 9.0)), 8.0, move |p| {
        Color32::from_black_alpha((120.0 * (1.0 - ((p.y - top) / 10.0).clamp(0.0, 1.0))) as u8)
    });
    // Fan: turns slowly while effects are on.
    let fan_c = pos2(rect.left() + 17.0, rect.center().y);
    let galley = painter.layout_no_wrap(ph::FAN.to_owned(), theme::icon(17.0), color);
    let angle = cx.fx.map_or(0.0, |t| (t * 0.9) as f32);
    let origin = fan_c - galley.size() / 2.0;
    painter.add(egui::epaint::TextShape::new(origin, galley, color).with_angle_and_anchor(angle, Align2::CENTER_CENTER));
    // LED digits.
    let text = match mem.footprint {
        Some(b) => format_bytes(b),
        None => "-- MB".to_owned(),
    };
    let (number, unit) = text.split_once(' ').unwrap_or((&text, ""));
    let height = 15.0;
    let ghost = with_alpha(color, 0.10);
    let x = rect.left() + 34.0;
    let w = widgets::led_text(painter, pos2(x, rect.center().y), number, height, color, ghost);
    widgets::text_left(painter, pos2(x + w + 4.0, rect.center().y + 2.0), unit, theme::semibold(10.5), color, 40.0);
    egui::Popup::menu(&resp).show(|ui| {
        if ui.button(cx.tr.free_memory).clicked() {
            cx.actions.push(Action::FreeMemory);
            ui.close();
        }
    });
}
