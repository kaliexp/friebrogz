/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! egui on the window's GL context, and the compositing of WebView frames into it
//! (ported from servoshell's `Gui`).

use std::sync::Arc;

use egui::{PaintCallback, Rect};
use egui_glow::{CallbackFn, EguiGlow};
use euclid::{Point2D, Size2D};
use friebrogz_ui::Chrome;
use servo::{OffscreenRenderingContext, RenderingContext, WindowRenderingContext};
use winit::event_loop::ActiveEventLoop;

use crate::shell::Shell;

/// A paint callback that blits the WebViews' offscreen frame into `rect` when egui paints.
/// `None` until the context has a frame buffer.
pub fn composite_callback(context: &OffscreenRenderingContext, rect: Rect) -> Option<PaintCallback> {
    let render_to_parent = context.render_to_parent_callback()?;
    Some(PaintCallback {
        rect,
        callback: Arc::new(CallbackFn::new(move |info, painter| {
            let clip = info.viewport_in_pixels();
            let target = euclid::default::Rect::new(
                Point2D::new(clip.left_px, clip.from_bottom_px),
                Size2D::new(clip.width_px, clip.height_px),
            );
            render_to_parent(painter.gl(), target);
        })),
    })
}

pub struct Gfx {
    pub egui: EguiGlow,
    pub chrome: Chrome,
    /// What egui last told winit about IME, to restore the page's IME after egui turns it off.
    pub egui_ime: bool,
}

impl Gfx {
    pub fn new(event_loop: &ActiveEventLoop, window_context: &WindowRenderingContext) -> Gfx {
        let egui = EguiGlow::new(event_loop, window_context.glow_gl_api(), None, None, false);
        egui.egui_ctx.options_mut(|options| {
            // Zoom is the page's: Ctrl+=/-/0 are browser shortcuts.
            options.zoom_with_keyboard = false;
            options.fallback_theme = egui::Theme::Light;
        });
        let chrome = Chrome::new(&egui.egui_ctx);
        Gfx { egui, chrome, egui_ime: false }
    }

    /// Paints the last `run` onto the window and presents it.
    pub fn paint(&mut self, shell: &Shell) {
        if let Err(err) = shell.tab_context.make_current() {
            log::error!("cannot make the GL context current: {err:?}");
            return;
        }
        let window_context = shell.tab_context.parent_context();
        window_context.prepare_for_rendering();
        self.egui.paint(&shell.window);
        window_context.present();
    }

    pub fn destroy(&mut self, shell: &Shell) {
        if shell.tab_context.make_current().is_ok() {
            self.egui.destroy();
        }
    }
}
