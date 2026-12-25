//! The settings page: section list on the left, a scrolling form of glass cards on the right.
//! Every edit emits `UpdateSettings` with the complete new value.

use egui::{Align, Color32, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense, Shadow, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as ph;
use friebrogz_core::settings::{Language, ProcessMode, SEARCH_ENGINES, Theme};

use crate::model::{Action, Settings};
use crate::sidebar::{paint_active, paint_shimmer};
use crate::state::{Cx, Section, State};
use crate::theme::{self, Skin, radius, stroke, with_alpha};
use crate::util::{age_parts, list_enabled, set_list_enabled};
use crate::widgets::{self, ButtonKind};

fn update(cx: &mut Cx, edit: impl FnOnce(&mut Settings)) {
    let mut next = cx.f.settings.clone();
    edit(&mut next);
    cx.emit(Action::UpdateSettings(next));
}

pub fn show(ui: &mut Ui, cx: &mut Cx, st: &mut State, rect: Rect) {
    let s = cx.sk;
    let inner = rect.shrink(22.0);
    let header_h = 40.0;
    let header = Rect::from_min_size(inner.min, vec2(inner.width(), header_h));
    ui.scope_builder(UiBuilder::new().max_rect(header).layout(Layout::left_to_right(Align::Center)), |ui| {
        let title = widgets::gradient_heading(ui, s, cx.tr.settings, 26.0);
        theme::paint_sparkle(ui.painter(), title.right_top() + vec2(14.0, 4.0), 7.0, s.cyan_hi, theme::twinkle(cx.fx, 0.7));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::text_button(ui, s, cx.tr.close_settings, ButtonKind::Normal, true).clicked() {
                st.settings_open = false;
            }
        });
    });

    let body = Rect::from_min_max(pos2(inner.left(), header.bottom() + 14.0), inner.max);
    let narrow = rect.width() < 720.0;
    let nav_w = if narrow { 52.0 } else { 220.0 };
    let nav = Rect::from_min_size(body.min, vec2(nav_w, body.height()));
    let form = Rect::from_min_max(pos2(nav.right() + 20.0, body.top()), body.max);

    ui.scope_builder(UiBuilder::new().max_rect(nav), |ui| nav_list(ui, cx, st, narrow));
    ui.scope_builder(UiBuilder::new().max_rect(form), |ui| {
        ScrollArea::vertical().id_salt("friebrogz_settings_form").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(form.width().min(720.0));
            ui.spacing_mut().item_spacing.y = 14.0;
            match st.section {
                Section::General => general(ui, cx),
                Section::Memory => memory(ui, cx),
                Section::Adblock => adblock(ui, cx),
                Section::Extensions => extensions(ui, cx, st),
                Section::Privacy => privacy(ui, cx, st),
                Section::About => about(ui, cx, st),
            }
            ui.add_space(20.0);
        });
    });
}

fn nav_list(ui: &mut Ui, cx: &mut Cx, st: &mut State, narrow: bool) {
    let s = cx.sk;
    let tr = cx.tr;
    let items = [
        (Section::General, ph::SLIDERS, tr.general),
        (Section::Memory, ph::MEMORY, tr.memory_section),
        (Section::Adblock, ph::SHIELD_CHECK, tr.adblock_section),
        (Section::Extensions, ph::PUZZLE_PIECE, tr.extensions_section),
        (Section::Privacy, ph::EYE, tr.privacy),
        (Section::About, ph::INFO, tr.about),
    ];
    ui.spacing_mut().item_spacing.y = 6.0;
    for (index, (section, glyph, label)) in items.into_iter().enumerate() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let resp = ui.interact(rect, Id::new(("friebrogz_section", index)), Sense::click());
        let resp = if narrow { resp.on_hover_text(label) } else { resp };
        let on = st.section == section;
        if on {
            paint_active(ui.painter(), rect, 12.0, s);
        } else if resp.hovered() {
            paint_shimmer(ui.painter(), rect, 12.0, s, cx.fx);
        }
        let icon_x = if narrow { rect.center().x } else { rect.left() + 22.0 };
        let color = if on { s.text } else { s.text_dim };
        ui.painter().text(pos2(icon_x, rect.center().y), egui::Align2::CENTER_CENTER, glyph, theme::icon(18.0), if on { s.cyan_hi } else { color });
        if !narrow {
            widgets::text_left(ui.painter(), pos2(rect.left() + 44.0, rect.center().y), label, theme::semibold(13.5), color, rect.width() - 52.0);
        }
        if resp.clicked() {
            st.section = section;
        }
    }
}

fn card(ui: &mut Ui, s: &Skin, add: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::new()
        .fill(s.glass)
        .corner_radius(radius(14.0))
        .inner_margin(Margin::same(16))
        .shadow(Shadow { offset: [0, 4], blur: 18, spread: 0, color: with_alpha(s.violet, 0.16) });
    let resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        add(ui);
    });
    theme::paint_glass_rim(ui.painter(), resp.response.rect, 14.0, s, 0.7);
}

fn title(ui: &mut Ui, s: &Skin, text: &str) {
    widgets::gradient_heading(ui, s, text, 20.0);
}

fn dim(ui: &mut Ui, s: &Skin, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(theme::regular(12.5)).color(s.text_dim)).wrap());
}

/// Label (and optional hint) on the left, the control on the right.
fn row(ui: &mut Ui, cx: &mut Cx, label: &str, hint: Option<&str>, control: impl FnOnce(&mut Ui, &mut Cx)) {
    let s = cx.sk;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 150.0).max(120.0));
            ui.label(RichText::new(label).font(theme::regular(13.5)).color(s.text));
            if let Some(h) = hint {
                dim(ui, s, h);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| control(ui, cx));
    });
}

fn toggle_row(ui: &mut Ui, cx: &mut Cx, label: &str, hint: Option<&str>, value: bool, apply: impl FnOnce(&mut Settings, bool)) {
    let s = cx.sk;
    let mut on = value;
    let mut changed = false;
    row(ui, cx, label, hint, |ui, _| {
        changed = widgets::switch(ui, s, &mut on).changed();
    });
    if changed {
        update(cx, |st| apply(st, on));
    }
}

/// Capsule options; the chosen one gets the neon pill. Returns a newly chosen value.
fn segmented<T: Copy + PartialEq>(ui: &mut Ui, cx: &Cx, current: T, options: &[(T, &str)]) -> Option<T> {
    let s = cx.sk;
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (value, label) in options {
            let galley = ui.painter().layout_no_wrap((*label).to_owned(), theme::semibold(12.5), Color32::WHITE);
            let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 26.0, 30.0), Sense::click());
            let on = *value == current;
            if on {
                paint_active(ui.painter(), rect, 15.0, s);
            } else if resp.hovered() {
                paint_shimmer(ui.painter(), rect, 15.0, s, cx.fx);
            } else {
                ui.painter().rect_filled(rect, radius(15.0), s.glass_solid);
                ui.painter().rect_stroke(rect, radius(15.0), stroke(1.0, s.rim), egui::StrokeKind::Inside);
            }
            let color = if on { s.text } else { s.text_dim };
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *label, theme::semibold(12.5), color);
            if resp.clicked() && !on {
                chosen = Some(*value);
            }
        }
    });
    chosen
}

/// [-] value [+]: returns -1, 0 or +1.
fn stepper(ui: &mut Ui, s: &Skin, text: &str, can_dec: bool, can_inc: bool) -> i32 {
    let mut delta = 0;
    // Laid out right to left: plus, value, minus.
    for (kind, enabled) in [(1, can_inc), (0, true), (-1, can_dec)] {
        if kind == 0 {
            let (plate, _) = ui.allocate_exact_size(vec2(84.0, 28.0), Sense::hover());
            ui.painter().rect_filled(plate, radius(9.0), s.screen);
            ui.painter().rect_stroke(plate, radius(9.0), stroke(1.0, with_alpha(s.cyan, 0.6)), egui::StrokeKind::Inside);
            let font = theme::semibold(13.0);
            let w = widgets::tabular_width(ui.painter(), text, &font);
            widgets::tabular(ui.painter(), pos2(plate.center().x - w / 2.0, plate.center().y), text, font, s.screen_text, 80.0);
        } else {
            let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
            let glyph = if kind > 0 { ph::PLUS } else { ph::MINUS };
            widgets::paint_icon(ui, s, glyph, rect, &resp, enabled, false, 16.0);
            if enabled && resp.clicked() {
                delta = kind;
            }
        }
    }
    delta
}

fn general(ui: &mut Ui, cx: &mut Cx) {
    let s = cx.sk;
    let tr = cx.tr;
    let set = cx.f.settings;
    card(ui, s, |ui| {
        title(ui, s, tr.general);
        ui.label(RichText::new(tr.language).font(theme::regular(13.5)).color(s.text));
        let langs = [(Language::Auto, tr.lang_auto), (Language::En, tr.lang_en), (Language::Ru, tr.lang_ru)];
        if let Some(v) = segmented(ui, cx, set.language, &langs) {
            update(cx, |st| st.language = v);
        }
        ui.add_space(4.0);
        ui.label(RichText::new(tr.search_engine).font(theme::regular(13.5)).color(s.text));
        let engines: Vec<(&str, &str)> = SEARCH_ENGINES.iter().map(|e| (e.id, e.name)).collect();
        if let Some(v) = segmented(ui, cx, set.search_engine.as_str(), &engines) {
            update(cx, |st| st.search_engine = v.to_owned());
        }
        ui.add_space(4.0);
        ui.label(RichText::new(tr.theme).font(theme::regular(13.5)).color(s.text));
        let themes = [(Theme::System, tr.theme_system), (Theme::Light, tr.theme_light), (Theme::Dark, tr.theme_dark)];
        if let Some(v) = segmented(ui, cx, set.ui.theme, &themes) {
            update(cx, |st| st.ui.theme = v);
        }
        ui.add_space(4.0);
        toggle_row(ui, cx, tr.restore_session, None, set.restore_session, |st, v| st.restore_session = v);
        toggle_row(ui, cx, tr.effects, Some(tr.effects_hint), set.ui.effects, |st, v| st.ui.effects = v);
    });
}

fn memory(ui: &mut Ui, cx: &mut Cx) {
    let s = cx.sk;
    let tr = cx.tr;
    let set = cx.f.settings;
    card(ui, s, |ui| {
        title(ui, s, tr.memory_section);
        let live = set.memory.max_live_tabs.clamp(1, 16);
        let mut delta = 0;
        row(ui, cx, tr.max_live_tabs, None, |ui, _| {
            delta = stepper(ui, s, &live.to_string(), live > 1, live < 16);
        });
        if delta != 0 {
            update(cx, |st| st.memory.max_live_tabs = (live as i32 + delta).clamp(1, 16) as u32);
        }
        let minutes = (set.memory.unload_after_secs / 60) as i64;
        let label = if minutes == 0 { tr.minutes_never.to_owned() } else { format!("{minutes} {}", tr.minutes_unit) };
        let mut delta = 0;
        row(ui, cx, tr.unload_after, None, |ui, _| {
            delta = stepper(ui, s, &label, minutes > 0, minutes < 1440);
        });
        if delta != 0 {
            let next = (minutes + 5 * delta as i64).clamp(0, 1440) as u64;
            update(cx, |st| st.memory.unload_after_secs = next * 60);
        }
        toggle_row(ui, cx, tr.unload_on_pressure, None, set.memory.unload_on_pressure, |st, v| {
            st.memory.unload_on_pressure = v;
        });
        ui.add_space(4.0);
        ui.label(RichText::new(tr.process_mode).font(theme::regular(13.5)).color(s.text));
        let modes = [(ProcessMode::Multi, tr.process_multi), (ProcessMode::Single, tr.process_single)];
        if let Some(v) = segmented(ui, cx, set.process_mode, &modes) {
            update(cx, |st| st.process_mode = v);
        }
        dim(ui, s, tr.applies_after_restart);
        ui.add_space(4.0);
        toggle_row(ui, cx, tr.jit, Some(tr.jit_hint), set.javascript_jit, |st, v| st.javascript_jit = v);
    });
}

fn adblock(ui: &mut Ui, cx: &mut Cx) {
    let s = cx.sk;
    let tr = cx.tr;
    let f = cx.f;
    let set = f.settings;
    card(ui, s, |ui| {
        title(ui, s, tr.adblock_section);
        toggle_row(ui, cx, tr.adblock_enabled, None, set.adblock.enabled, |st, v| st.adblock.enabled = v);
        toggle_row(ui, cx, tr.cosmetic, None, set.adblock.cosmetic, |st, v| st.adblock.cosmetic = v);
    });
    card(ui, s, |ui| {
        title(ui, s, tr.filter_lists);
        for list in f.filter_lists {
            let on = list_enabled(&set.adblock, &list.id, list.default_enabled);
            toggle_row(ui, cx, &list.name, None, on, |st, v| {
                set_list_enabled(&mut st.adblock, &list.id, list.default_enabled, v);
            });
        }
        widgets::separator(ui, s);
        let mut start = false;
        ui.horizontal(|ui| {
            if widgets::text_button(ui, s, tr.update_now, ButtonKind::Primary, !f.adblock.updating).clicked() {
                start = true;
            }
            if f.adblock.updating {
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                widgets::spinner(ui.ctx(), ui.painter(), r.center(), 8.0, s.cyan_hi);
                dim(ui, s, tr.updating);
            } else {
                let status = match f.adblock.last_update_secs {
                    Some(secs) => {
                        let (n, unit) = age_parts(secs);
                        tr.last_update(f.lang, n, unit)
                    }
                    None => tr.never_updated.to_owned(),
                };
                dim(ui, s, &status);
            }
        });
        dim(ui, s, &tr.rule_count(f.lang, f.adblock.rule_count));
        if let Some(err) = &f.adblock.last_error {
            ui.label(RichText::new(tr.update_failed(f.lang, err)).font(theme::regular(12.5)).color(s.danger));
        }
        if start {
            cx.emit(Action::UpdateFilterLists);
        }
    });
    card(ui, s, |ui| {
        title(ui, s, tr.site_exceptions);
        if set.adblock.site_exceptions.is_empty() {
            dim(ui, s, tr.no_exceptions);
        }
        for (i, site) in set.adblock.site_exceptions.iter().enumerate() {
            let mut remove = false;
            row(ui, cx, site, None, |ui, _| {
                if widgets::text_button(ui, s, tr.remove, ButtonKind::Normal, true).clicked() {
                    remove = true;
                }
            });
            if remove {
                update(cx, |st| {
                    st.adblock.site_exceptions.remove(i);
                });
                break;
            }
        }
    });
}

fn extensions(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let s = cx.sk;
    let tr = cx.tr;
    let f = cx.f;
    card(ui, s, |ui| {
        title(ui, s, tr.extensions_section);
        ui.horizontal(|ui| {
            if widgets::text_button(ui, s, tr.install_from_file, ButtonKind::Primary, true).clicked() {
                cx.emit(Action::InstallExtensionFile);
            }
            if widgets::text_button(ui, s, tr.load_unpacked, ButtonKind::Normal, true).clicked() {
                cx.emit(Action::InstallUnpackedExtension);
            }
        });
        if f.extensions.is_empty() {
            dim(ui, s, tr.no_extensions);
        }
        for ext in f.extensions {
            widgets::separator(ui, s);
            let mut enabled = ext.enabled;
            let mut toggled = false;
            let mut ask_remove = false;
            let mut confirm = false;
            let mut cancel = false;
            let confirming = st.confirm_remove_ext.as_deref() == Some(ext.id.as_str());
            ui.horizontal(|ui| {
                let (plate, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                ui.painter().rect_filled(plate, radius(11.0), s.glass_solid);
                ui.painter().rect_stroke(plate, radius(11.0), stroke(1.0, s.rim), egui::StrokeKind::Inside);
                match ext.icon {
                    Some(tex) => {
                        let img = Rect::from_center_size(plate.center(), vec2(26.0, 26.0));
                        ui.painter().image(tex, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    None => {
                        ui.painter().text(plate.center(), egui::Align2::CENTER_CENTER, ph::PUZZLE_PIECE, theme::icon(22.0), s.cyan_text);
                    }
                }
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 230.0).max(140.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&ext.name).font(theme::semibold(14.0)).color(s.text));
                        ui.label(RichText::new(&ext.version).font(theme::regular(12.0)).color(s.text_dim));
                    });
                    if !ext.description.is_empty() {
                        dim(ui, s, &ext.description);
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if confirming {
                        if widgets::text_button(ui, s, tr.confirm_remove, ButtonKind::Danger, true).clicked() {
                            confirm = true;
                        }
                        if widgets::text_button(ui, s, tr.cancel, ButtonKind::Normal, true).clicked() {
                            cancel = true;
                        }
                    } else {
                        if widgets::text_button(ui, s, tr.remove, ButtonKind::Normal, true).clicked() {
                            ask_remove = true;
                        }
                        if widgets::switch(ui, s, &mut enabled).changed() {
                            toggled = true;
                        }
                    }
                });
            });
            if toggled {
                cx.emit(Action::SetExtensionEnabled(ext.id.clone(), enabled));
            }
            if ask_remove {
                st.confirm_remove_ext = Some(ext.id.clone());
            }
            if cancel {
                st.confirm_remove_ext = None;
            }
            if confirm {
                st.confirm_remove_ext = None;
                cx.emit(Action::RemoveExtension(ext.id.clone()));
            }
        }
    });
}

fn privacy(ui: &mut Ui, cx: &mut Cx, st: &mut State) {
    let s = cx.sk;
    let tr = cx.tr;
    card(ui, s, |ui| {
        title(ui, s, tr.privacy);
        dim(ui, s, tr.clear_history_hint);
        ui.horizontal(|ui| {
            if st.confirm_clear {
                if widgets::text_button(ui, s, tr.confirm_clear, ButtonKind::Danger, true).clicked() {
                    st.confirm_clear = false;
                    cx.emit(Action::ClearHistory);
                }
                if widgets::text_button(ui, s, tr.cancel, ButtonKind::Normal, true).clicked() {
                    st.confirm_clear = false;
                }
            } else if widgets::text_button(ui, s, tr.clear_history, ButtonKind::Danger, true).clicked() {
                st.confirm_clear = true;
            }
        });
    });
}

fn about(ui: &mut Ui, cx: &mut Cx, st: &State) {
    let s = cx.sk;
    let tr = cx.tr;
    let f = cx.f;
    card(ui, s, |ui| {
        title(ui, s, tr.about);
        ui.horizontal(|ui| {
            let size = 150.0;
            let (plate, _) = ui.allocate_exact_size(vec2(size, size * st.wordmark_size.y / st.wordmark_size.x.max(1.0)), Sense::hover());
            let painter = ui.painter();
            theme::paint_glow(painter, plate, 24.0, s.violet, 0.8);
            painter.rect_filled(plate, radius(24.0), s.screen);
            theme::paint_glass_rim(painter, plate, 24.0, s, 0.9);
            painter.image(st.wordmark.id(), plate, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            theme::paint_sparkle(painter, plate.right_top() + vec2(4.0, 6.0), 9.0, s.cyan_hi, theme::twinkle(cx.fx, 0.4));
            theme::paint_sparkle(painter, plate.left_bottom() + vec2(-2.0, -10.0), 6.0, s.magenta, theme::twinkle(cx.fx, 2.5));
            ui.vertical(|ui| {
                let font = theme::semibold(15.0);
                let probe = ui.painter().layout_no_wrap(tr.tagline.to_owned(), font.clone(), Color32::WHITE);
                let (r, _) = ui.allocate_exact_size(probe.size(), Sense::hover());
                let glow = s.dark.then(|| with_alpha(s.violet, 0.3));
                theme::gradient_text(ui.painter(), r.min, tr.tagline, font, &theme::title_stops(s), glow);
                ui.add_space(8.0);
                ui.label(RichText::new(format!("{}: {}", tr.version, f.version)).font(theme::regular(13.5)).color(s.text));
                ui.label(RichText::new(format!("{}: {}", tr.engine, f.engine)).font(theme::regular(13.5)).color(s.text));
            });
        });
    });
}
