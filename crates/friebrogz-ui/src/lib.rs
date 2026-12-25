//! Friebrogz browser chrome drawn with egui. Engine-independent: the app passes a `Frame`
//! snapshot every frame and applies the returned `Action`s.

mod i18n;
pub mod model;
mod page;
mod settings;
mod sidebar;
mod start;
mod state;
pub mod theme;
mod urlbar;
mod util;
mod widgets;

use std::time::Duration;

use egui::{Align, ColorImage, Context, Layout, Rect, Sense, TextureOptions, Ui, UiBuilder, pos2, vec2};

pub use model::*;

use state::{Cx, State};
use theme::INSET;

/// The browser chrome. Create once with the egui context, call [`Chrome::show`] every frame.
pub struct Chrome {
    ctx: Context,
    st: State,
}

impl Chrome {
    /// Installs fonts and styles and uploads the wordmark texture (once).
    pub fn new(ctx: &Context) -> Chrome {
        theme::install(ctx);
        let (texture, size) = load_wordmark(ctx);
        Chrome { ctx: ctx.clone(), st: State::new(texture, size) }
    }

    /// Ctrl/Cmd+L: leaves settings, reveals the compact sidebar, focuses and selects the address bar.
    pub fn focus_url_bar(&mut self) {
        self.st.focus_url = true;
        self.ctx.request_repaint();
    }

    /// Ctrl/Cmd+, : shows the settings page.
    pub fn open_settings(&mut self) {
        self.st.settings_open = true;
        self.ctx.request_repaint();
    }

    /// Escape from the app: closes menus, popovers, the rename box, confirm steps and the compact
    /// overlay. Returns true if anything was open.
    pub fn close_overlays(&mut self) -> bool {
        let st = &mut self.st;
        let mut closed = false;
        if egui::Popup::is_any_open(&self.ctx) {
            egui::Popup::close_all(&self.ctx);
            closed = true;
        }
        if st.overlay_open {
            st.overlay_open = false;
            st.overlay_suppressed = true;
            closed = true;
        }
        closed |= st.rename.take().is_some();
        closed |= st.confirm_remove_ext.take().is_some();
        closed |= std::mem::take(&mut st.confirm_clear);
        if closed {
            self.ctx.request_repaint();
        }
        closed
    }

    /// Draws the whole chrome and returns what the app needs: actions, the page rect, input routing.
    pub fn show(&mut self, ui: &mut Ui, frame: &Frame) -> Output {
        let ctx = ui.ctx().clone();
        theme::set_dark(&ctx, frame.dark);
        let sk = theme::skin(frame.dark);
        let tr = i18n::strings(frame.lang);
        let screen = ctx.content_rect();
        let (fx, animating) = self.st.ambient(&ctx, frame.settings.ui.effects);
        let mut actions = Vec::new();
        let mut cx = Cx { f: frame, sk, tr, actions: &mut actions, fx, kb_focus: false };
        let st = &mut self.st;

        if st.focus_url {
            st.settings_open = false;
            if frame.settings.ui.compact_mode {
                st.overlay_open = true;
            }
        }

        if frame.fullscreen {
            let rect = screen;
            page::crash_notice(&ctx, &mut cx, rect);
            let hovered = page::content_hovered(&ctx, rect, frame.page.crashed.is_none());
            return Output {
                actions,
                content_rect: rect,
                content_hovered: hovered,
                ui_wants_keyboard: false,
                show_content: frame.page.has_content,
            };
        }

        let compact = frame.settings.ui.compact_mode;
        let width = page::sidebar_width(st, frame);
        let show_content = frame.page.has_content && !st.settings_open;
        let left = if compact { INSET } else { width + INSET };
        let content_rect = Rect::from_min_max(
            pos2(screen.left() + left, screen.top() + INSET),
            pos2(screen.right() - INSET, screen.bottom() - INSET),
        );

        theme::paint_body(ui.painter(), screen, show_content.then_some(content_rect), sk, fx);

        if compact {
            page::compact_top_drag(ui, &mut cx, screen);
        } else {
            egui::Panel::left("friebrogz_sidebar")
                .exact_size(width)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new())
                .show_inside(ui, |ui| sidebar::show(ui, &mut cx, st, ui.max_rect()));
            page::resize_handle(ui, &mut cx, st, width, screen);
        }

        if !show_content {
            let mut child = ui.new_child(
                UiBuilder::new().max_rect(content_rect).layout(Layout::top_down(Align::Min)).sense(Sense::hover()),
            );
            child.set_clip_rect(content_rect);
            page::paint_window_fill(&child, content_rect, sk);
            if st.settings_open {
                settings::show(&mut child, &mut cx, st, content_rect);
            } else {
                start::show(&mut child, &mut cx, st, content_rect);
            }
        }

        if compact {
            page::compact_overlay(&ctx, &mut cx, st, width, screen);
        }

        let heat = page::heat(&ctx, frame.page.loading);
        page::paint_chrome_over_page(&ctx, &cx, content_rect, show_content, heat, screen);
        page::crash_notice(&ctx, &mut cx, content_rect);

        let hovered = show_content && page::content_hovered(&ctx, content_rect, frame.page.crashed.is_none());
        let wants_keyboard = cx.kb_focus;

        // Leaving settings: anything that shows another page.
        if actions.iter().any(|a| {
            matches!(
                a,
                Action::ActivateTab(_)
                    | Action::NewTab
                    | Action::Navigate(_)
                    | Action::OpenUrl(_)
                    | Action::SwitchWorkspace(_)
                    | Action::CloseTab(_)
            )
        }) {
            st.settings_open = false;
        }
        if animating {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        Output {
            actions,
            content_rect,
            content_hovered: hovered,
            ui_wants_keyboard: wants_keyboard,
            show_content,
        }
    }
}

/// Decodes the embedded wordmark. Its black background is keyed to alpha (alpha = brightest
/// channel, color un-multiplied), so it sits on any body without a black box.
fn load_wordmark(ctx: &Context) -> (egui::TextureHandle, egui::Vec2) {
    let img = image::load_from_memory_with_format(include_bytes!("../assets/wordmark-512.png"), image::ImageFormat::Png)
        .expect("embedded wordmark-512.png decodes")
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let mut rgba = img.into_raw();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[0].max(px[1]).max(px[2]);
        if a > 0 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255) / a as u32).min(255) as u8;
            }
        }
        px[3] = a;
    }
    let image = ColorImage::from_rgba_unmultiplied(size, &rgba);
    let texture = ctx.load_texture("friebrogz-wordmark", image, TextureOptions::LINEAR);
    (texture, vec2(size[0] as f32, size[1] as f32))
}
