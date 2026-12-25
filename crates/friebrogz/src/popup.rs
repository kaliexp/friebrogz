//! The extension popup: a WebView in its own offscreen rendering context, drawn in an egui area
//! below the toolbar button that opened it.

use std::cell::Cell;
use std::rc::Rc;

use egui::{Area, Id, Margin, Order, Pos2, Rect, Sense, Vec2, pos2, vec2};
use friebrogz_ui::theme;
use servo::{OffscreenRenderingContext, WebView, WebViewBuilder};
use url::Url;

use crate::facts::px_size;
use crate::gfx::composite_callback;
use crate::shell::Shell;

const MAX_SIZE: Vec2 = vec2(360.0, 480.0);
const MIN_HEIGHT: f32 = 160.0;
const EDGE: f32 = 8.0;

pub struct Popup {
    pub webview: WebView,
    /// The extension this popup belongs to.
    pub ext_id: String,
    context: Rc<OffscreenRenderingContext>,
    anchor: Rect,
    /// Popup size in points.
    size: Vec2,
    pub needs_paint: Cell<bool>,
}

/// Size of a popup opened from `anchor` inside a window of `screen` points.
fn popup_size(screen: Vec2, anchor: Rect) -> Vec2 {
    let width = MAX_SIZE.x.min(screen.x - 2.0 * EDGE).max(1.0);
    let below = screen.y - anchor.bottom() - 2.0 * EDGE;
    vec2(width, MAX_SIZE.y.min(below.max(MIN_HEIGHT.min(screen.y - 2.0 * EDGE))).max(1.0))
}

/// Top-left corner: under the anchor, shifted left when it would leave the window.
fn popup_pos(screen: Vec2, anchor: Rect, size: Vec2) -> Pos2 {
    let x = anchor.left().min(screen.x - size.x - EDGE).max(EDGE);
    let y = (anchor.bottom() + 6.0).min(screen.y - size.y - EDGE).max(EDGE);
    pos2(x, y)
}

impl Popup {
    pub fn open(shell: &Shell, ext_id: String, url: Url, anchor: Rect) -> Popup {
        let screen = shell.egui_ctx.content_rect().size();
        let size = popup_size(screen, anchor);
        let pixels = px_size(Rect::from_min_size(Pos2::ZERO, size), shell.egui_ctx.pixels_per_point());
        let context = Rc::new(shell.window_context.offscreen_context(pixels));
        let webview = WebViewBuilder::new(&shell.servo, context.clone())
            .url(url)
            .hidpi_scale_factor(shell.hidpi())
            .delegate(shell.delegate.clone())
            .user_content_manager(shell.net.popup_content(&shell.servo, &ext_id))
            .build();
        webview.notify_theme_change(shell.servo_theme());
        webview.show();
        webview.set_focused(true);
        Popup { webview, ext_id, context, anchor, size, needs_paint: Cell::new(true) }
    }

    /// Draws the popup frame and its page; returns the rectangle it occupies, in points.
    pub fn show(&self, ctx: &egui::Context, dark: bool) -> Rect {
        let screen = ctx.content_rect().size();
        let pos = popup_pos(screen, self.anchor, self.size);
        let palette = theme::palette(dark);
        Area::new(Id::new("friebrogz-extension-popup"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                theme::panel_frame(&palette)
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        let (rect, _) = ui.allocate_exact_size(self.size, Sense::hover());
                        if let Some(callback) = composite_callback(&self.context, rect) {
                            ui.painter().add(callback);
                        }
                        rect
                    })
                    .inner
            })
            .inner
    }

    /// Paints a new engine frame into the popup's own context.
    pub fn paint_page(&self) {
        if self.needs_paint.replace(false) {
            self.webview.paint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_capped_and_fits_small_windows() {
        let anchor = Rect::from_min_size(pos2(10.0, 10.0), vec2(30.0, 30.0));
        assert_eq!(popup_size(vec2(1280.0, 800.0), anchor), MAX_SIZE);
        let small = popup_size(vec2(300.0, 300.0), anchor);
        assert_eq!(small.x, 300.0 - 2.0 * EDGE);
        assert!(small.y <= 300.0 - 2.0 * EDGE);
    }

    #[test]
    fn popup_stays_inside_the_window() {
        let screen = vec2(1000.0, 700.0);
        let anchor = Rect::from_min_size(pos2(960.0, 20.0), vec2(30.0, 30.0));
        let size = popup_size(screen, anchor);
        let pos = popup_pos(screen, anchor, size);
        assert!(pos.x + size.x <= screen.x - EDGE + 0.01);
        assert!(pos.y + size.y <= screen.y - EDGE + 0.01);
        assert!(pos.x >= EDGE && pos.y >= EDGE);
        assert!(pos.y >= anchor.bottom());
    }
}
