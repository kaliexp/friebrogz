//! What the last drawn frame told the app about where the page is and who owns the pointer.
//! Input routing reads this between frames.

use egui::{Pos2, Rect};
use winit::dpi::{PhysicalPosition, PhysicalSize};

/// Rounds a rectangle given in points to whole device pixels the way egui's PaintCallback
/// viewport does: each edge is rounded, the size is the difference.
pub fn px_edges(rect: Rect, ppp: f32) -> (i32, i32, i32, i32) {
    (
        (rect.min.x * ppp).round() as i32,
        (rect.min.y * ppp).round() as i32,
        (rect.max.x * ppp).round() as i32,
        (rect.max.y * ppp).round() as i32,
    )
}

pub fn px_size(rect: Rect, ppp: f32) -> PhysicalSize<u32> {
    let (left, top, right, bottom) = px_edges(rect, ppp);
    PhysicalSize::new((right - left).max(1) as u32, (bottom - top).max(1) as u32)
}

/// A pointer position in window pixels relative to the top-left corner of `rect`, in pixels.
pub fn local_px(rect: Rect, ppp: f32, position: PhysicalPosition<f64>) -> (f32, f32) {
    let (left, top, _, _) = px_edges(rect, ppp);
    (position.x as f32 - left as f32, position.y as f32 - top as f32)
}

pub fn contains_px(rect: Rect, ppp: f32, position: PhysicalPosition<f64>) -> bool {
    let (left, top, right, bottom) = px_edges(rect, ppp);
    let (x, y) = (position.x as f32, position.y as f32);
    x >= left as f32 && y >= top as f32 && x < right as f32 && y < bottom as f32
}

#[derive(Clone, Copy, Debug)]
pub struct FrameFacts {
    pub ppp: f32,
    /// Where the active page is composited, in points.
    pub content: Rect,
    /// The pointer is over the page and no UI covers it.
    pub content_hovered: bool,
    /// A UI text field has the keyboard.
    pub ui_wants_keyboard: bool,
    /// The page (not the start page or settings) occupies the content area.
    pub show_content: bool,
    /// Where the extension popup is drawn, in points.
    pub popup: Option<Rect>,
    /// The active WebView has an embedder dialog open.
    pub dialog_open: bool,
}

impl Default for FrameFacts {
    fn default() -> Self {
        FrameFacts {
            ppp: 1.0,
            content: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            content_hovered: false,
            ui_wants_keyboard: false,
            show_content: false,
            popup: None,
            dialog_open: false,
        }
    }
}

impl FrameFacts {
    pub fn content_origin_px(&self) -> (f32, f32) {
        let (left, top, _, _) = px_edges(self.content, self.ppp);
        (left as f32, top as f32)
    }

    pub fn page_point(&self, position: PhysicalPosition<f64>) -> (f32, f32) {
        local_px(self.content, self.ppp, position)
    }

    pub fn over_content(&self, position: PhysicalPosition<f64>) -> bool {
        contains_px(self.content, self.ppp, position)
    }

    pub fn over_popup(&self, position: PhysicalPosition<f64>) -> bool {
        self.popup.is_some_and(|rect| contains_px(rect, self.ppp, position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    #[test]
    fn size_is_the_difference_of_rounded_edges() {
        // 100.4 -> 100, 300.6 -> 301: width 201, not round(200.2) = 200.
        let size = px_size(rect(100.4, 10.0, 300.6, 110.0), 1.0);
        assert_eq!((size.width, size.height), (201, 100));
    }

    #[test]
    fn size_scales_with_the_pixel_ratio_and_is_never_zero() {
        let size = px_size(rect(10.0, 10.0, 110.0, 60.0), 2.0);
        assert_eq!((size.width, size.height), (200, 100));
        let empty = px_size(rect(5.0, 5.0, 5.0, 5.0), 1.0);
        assert_eq!((empty.width, empty.height), (1, 1));
    }

    #[test]
    fn page_point_is_relative_to_the_rounded_origin() {
        let facts = FrameFacts { content: rect(248.4, 0.0, 1000.0, 800.0), ..FrameFacts::default() };
        let (x, y) = facts.page_point(PhysicalPosition::new(300.0, 40.0));
        assert_eq!((x, y), (52.0, 40.0));
    }

    #[test]
    fn containment_uses_half_open_pixel_edges() {
        let facts = FrameFacts { content: rect(100.0, 50.0, 200.0, 150.0), ..FrameFacts::default() };
        assert!(facts.over_content(PhysicalPosition::new(100.0, 50.0)));
        assert!(!facts.over_content(PhysicalPosition::new(200.0, 100.0)));
        assert!(!facts.over_content(PhysicalPosition::new(99.0, 100.0)));
    }

    #[test]
    fn popup_hit_test_needs_a_popup() {
        let mut facts = FrameFacts::default();
        assert!(!facts.over_popup(PhysicalPosition::new(0.0, 0.0)));
        facts.popup = Some(rect(10.0, 10.0, 50.0, 50.0));
        assert!(facts.over_popup(PhysicalPosition::new(20.0, 20.0)));
        assert!(!facts.over_popup(PhysicalPosition::new(60.0, 20.0)));
    }
}
