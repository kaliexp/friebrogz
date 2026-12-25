//! What the app relies on: the page rect in every mode, input routing, and the address-bar
//! keyboard flow. Runs through a real egui context with injected events.

mod common;

use common::{Data, Harness, SCREEN, key, pointer, text};
use egui::{Key, Rect, pos2};
use friebrogz_ui::{Action, Suggestion};

fn page_rect(left: f32) -> Rect {
    Rect::from_min_max(pos2(left, 8.0), pos2(SCREEN.right() - 8.0, SCREEN.bottom() - 8.0))
}

#[test]
fn page_rect_is_inset_8px_from_sidebar_and_window() {
    let mut h = Harness::new(Data::new());
    let width = h.data.settings.ui.sidebar_width;
    let (out, _) = h.settle(3);
    assert_eq!(out.content_rect, page_rect(width + 8.0));
    assert!(out.show_content);
}

#[test]
fn sidebar_width_is_clamped_to_the_settings_range() {
    let mut data = Data::new();
    data.settings.ui.sidebar_width = 9999.0;
    let mut h = Harness::new(data);
    assert_eq!(h.settle(2).0.content_rect, page_rect(420.0 + 8.0));
    h.data.settings.ui.sidebar_width = 10.0;
    assert_eq!(h.settle(2).0.content_rect, page_rect(180.0 + 8.0));
}

#[test]
fn compact_mode_has_no_sidebar_gutter() {
    let mut data = Data::new();
    data.settings.ui.compact_mode = true;
    let mut h = Harness::new(data);
    assert_eq!(h.settle(3).0.content_rect, page_rect(8.0));
}

#[test]
fn fullscreen_has_no_chrome_and_no_inset() {
    let mut data = Data::new();
    data.fullscreen = true;
    let mut h = Harness::new(data);
    let (out, _) = h.settle(3);
    assert_eq!(out.content_rect, SCREEN);
    assert!(out.show_content);
    h.data.page.has_content = false;
    assert!(!h.settle(2).0.show_content);
}

#[test]
fn start_page_and_settings_take_over_the_content_area() {
    let mut data = Data::new();
    data.page.has_content = false;
    let mut h = Harness::new(data);
    let width = h.data.settings.ui.sidebar_width;
    let (out, _) = h.settle(3);
    assert!(!out.show_content);
    assert_eq!(out.content_rect, page_rect(width + 8.0), "rect stays valid without a page");

    h.data.page.has_content = true;
    assert!(h.settle(2).0.show_content);
    h.chrome.open_settings();
    let (out, _) = h.settle(2);
    assert!(!out.show_content, "settings cover the page");
    assert_eq!(out.content_rect, page_rect(width + 8.0));
}

#[test]
fn page_gets_the_pointer_only_where_no_chrome_is() {
    let mut h = Harness::new(Data::new());
    h.settle(3);
    h.run(vec![pointer(700.0, 400.0)]);
    assert!(h.settle(2).0.content_hovered, "over the page");
    h.run(vec![pointer(100.0, 400.0)]);
    assert!(!h.settle(2).0.content_hovered, "over the sidebar");

    h.data.page.crashed = Some("boom".into());
    h.run(vec![pointer(700.0, 400.0)]);
    assert!(!h.settle(2).0.content_hovered, "the crash notice covers the page");
}

fn editing_harness() -> Harness {
    let mut data = Data::new();
    data.suggestions = vec![
        Suggestion { url: "https://www.rust-lang.org/".into(), title: "Rust".into() },
        Suggestion { url: "https://rustup.rs/".into(), title: "rustup".into() },
    ];
    let mut h = Harness::new(data);
    h.settle(3);
    h.chrome.focus_url_bar();
    h.settle(2);
    h
}

#[test]
fn focusing_the_url_bar_selects_all_so_typing_replaces_the_url() {
    let mut h = editing_harness();
    let (out, _) = h.run(vec![text("rust")]);
    assert_eq!(out.actions, [Action::QueryChanged("rust".into())]);
    assert!(out.ui_wants_keyboard);
}

#[test]
fn enter_navigates_with_the_typed_text() {
    let mut h = editing_harness();
    h.run(vec![text("rust book")]);
    let (out, _) = h.run(vec![key(Key::Enter)]);
    assert!(out.actions.contains(&Action::Navigate("rust book".into())), "{:?}", out.actions);
    assert!(!h.settle(2).0.ui_wants_keyboard, "editing ended");
}

#[test]
fn arrow_down_then_enter_opens_the_selected_suggestion() {
    let mut h = editing_harness();
    h.run(vec![text("rus")]);
    h.run(vec![key(Key::ArrowDown)]);
    h.run(vec![key(Key::ArrowDown)]);
    h.run(vec![key(Key::ArrowUp)]);
    let (out, _) = h.run(vec![key(Key::Enter)]);
    assert!(out.actions.contains(&Action::OpenUrl("https://www.rust-lang.org/".into())), "{:?}", out.actions);
}

#[test]
fn escape_gives_the_keyboard_back_to_the_page() {
    let mut h = editing_harness();
    h.run(vec![text("abc")]);
    let (out, _) = h.run(vec![key(Key::Escape)]);
    assert!(out.actions.contains(&Action::FocusContent), "{:?}", out.actions);
    assert!(!h.settle(2).0.ui_wants_keyboard);
}

#[test]
fn focus_url_bar_works_in_compact_mode() {
    let mut data = Data::new();
    data.settings.ui.compact_mode = true;
    let mut h = Harness::new(data);
    h.settle(3);
    h.chrome.focus_url_bar();
    for _ in 0..12 {
        h.step(0.05, Vec::new());
    }
    let (out, _) = h.run(vec![text("x")]);
    assert_eq!(out.actions, [Action::QueryChanged("x".into())]);
    assert!(out.ui_wants_keyboard);
    assert!(h.chrome.close_overlays(), "the overlay was open");
}

#[test]
fn start_page_search_field_is_focused_and_enter_navigates() {
    let mut data = Data::new();
    data.page.has_content = false;
    data.page.url.clear();
    let mut h = Harness::new(data);
    h.settle(4);
    let (out, _) = h.run(vec![text("hello")]);
    assert_eq!(out.actions, [Action::QueryChanged("hello".into())]);
    let (out, _) = h.run(vec![key(Key::Enter)]);
    assert!(out.actions.contains(&Action::Navigate("hello".into())), "{:?}", out.actions);
}
