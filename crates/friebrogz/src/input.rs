/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Routes window input to the chrome (egui), the extension popup or the active page
//! (ported from servoshell's `HeadedWindow` event handling).
//!
//! egui sees every event first. The page gets pointer events only where the last frame said the
//! page is under the pointer, and keys only while no UI text field has the keyboard.

use std::collections::HashSet;

use egui::CursorIcon;
use friebrogz_platform::keys;
use friebrogz_ui::Action;
use servo::{
    CompositionEvent, CompositionState, Cursor, DevicePoint, ImeEvent, InputEvent, KeyboardEvent, MouseButtonAction,
    MouseButtonEvent, MouseLeftViewportEvent, MouseMoveEvent, TouchEvent, TouchEventType, TouchId, TouchPointerType,
    WebView, WheelDelta, WheelEvent, WheelMode,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, Touch, TouchPhase};
use winit::keyboard::{ModifiersState, PhysicalKey};

use crate::facts::{FrameFacts, local_px};
use crate::shell::Shell;
use crate::shortcuts::{self, Command, Intercept};

/// Pixels per mouse wheel line, as in servoshell.
const LINE_HEIGHT: f32 = 76.0;
const LINE_WIDTH: f32 = 76.0;

pub enum KeyOutcome {
    /// The release of a key whose press was a browser shortcut.
    Dropped,
    Command { command: Command, physical: PhysicalKey, event: KeyboardEvent, repeat: bool },
    /// Not a shortcut: egui sees it, then the page unless a UI text field has the keyboard.
    Plain(KeyboardEvent),
}

enum Route {
    Popup(WebView),
    Page(WebView),
    None,
}

#[derive(Default)]
pub struct Input {
    modifiers: ModifiersState,
    pointer: Option<PhysicalPosition<f64>>,
    page_hover: bool,
    /// Buttons whose press went to the page / popup; their release goes there too.
    page_buttons: u32,
    popup_buttons: u32,
    /// Physical keys whose press was a browser shortcut.
    swallowed: HashSet<PhysicalKey>,
    /// The pointer moved since the last frame was drawn.
    pub moved_since_frame: bool,
}

fn button_bit(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 1 << 1,
        MouseButton::Middle => 1 << 2,
        MouseButton::Back => 1 << 3,
        MouseButton::Forward => 1 << 4,
        MouseButton::Other(n) => 1 << (5 + u32::from(n).min(20)),
    }
}

fn servo_button(button: MouseButton) -> servo::MouseButton {
    match button {
        MouseButton::Left => servo::MouseButton::Primary,
        MouseButton::Right => servo::MouseButton::Secondary,
        MouseButton::Middle => servo::MouseButton::Auxiliary,
        MouseButton::Back => servo::MouseButton::Back,
        MouseButton::Forward => servo::MouseButton::Forward,
        MouseButton::Other(n) => servo::MouseButton::Other(n),
    }
}

fn touch_type(phase: TouchPhase) -> TouchEventType {
    match phase {
        TouchPhase::Started => TouchEventType::Down,
        TouchPhase::Moved => TouchEventType::Move,
        TouchPhase::Ended => TouchEventType::Up,
        TouchPhase::Cancelled => TouchEventType::Cancel,
    }
}

pub fn egui_cursor(cursor: Cursor) -> CursorIcon {
    match cursor {
        Cursor::Default => CursorIcon::Default,
        Cursor::Pointer => CursorIcon::PointingHand,
        Cursor::ContextMenu => CursorIcon::ContextMenu,
        Cursor::Help => CursorIcon::Help,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Cell => CursorIcon::Cell,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Text => CursorIcon::Text,
        Cursor::VerticalText => CursorIcon::VerticalText,
        Cursor::Alias => CursorIcon::Alias,
        Cursor::Copy => CursorIcon::Copy,
        Cursor::Move => CursorIcon::Move,
        Cursor::NoDrop => CursorIcon::NoDrop,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::EResize => CursorIcon::ResizeEast,
        Cursor::NResize => CursorIcon::ResizeNorth,
        Cursor::NeResize => CursorIcon::ResizeNorthEast,
        Cursor::NwResize => CursorIcon::ResizeNorthWest,
        Cursor::SResize => CursorIcon::ResizeSouth,
        Cursor::SeResize => CursorIcon::ResizeSouthEast,
        Cursor::SwResize => CursorIcon::ResizeSouthWest,
        Cursor::WResize => CursorIcon::ResizeWest,
        Cursor::EwResize => CursorIcon::ResizeHorizontal,
        Cursor::NsResize => CursorIcon::ResizeVertical,
        Cursor::NeswResize => CursorIcon::ResizeNeSw,
        Cursor::NwseResize => CursorIcon::ResizeNwSe,
        Cursor::ColResize => CursorIcon::ResizeColumn,
        Cursor::RowResize => CursorIcon::ResizeRow,
        Cursor::AllScroll => CursorIcon::AllScroll,
        Cursor::ZoomIn => CursorIcon::ZoomIn,
        Cursor::ZoomOut => CursorIcon::ZoomOut,
        Cursor::None => CursorIcon::None,
    }
}

fn page_is_hovered(facts: &FrameFacts) -> bool {
    facts.content_hovered && facts.show_content && !facts.dialog_open
}

impl Input {
    pub fn set_modifiers(&mut self, modifiers: ModifiersState) {
        self.modifiers = modifiers;
    }

    fn route(&self, shell: &Shell, facts: &FrameFacts, position: PhysicalPosition<f64>) -> Route {
        if let Some(popup) = shell.popup_webview() &&
            (facts.over_popup(position) || self.popup_buttons != 0)
        {
            return Route::Popup(popup);
        }
        if (self.page_buttons != 0 || (page_is_hovered(facts) && !facts.over_popup(position))) &&
            let Some(webview) = shell.active_webview()
        {
            return Route::Page(webview);
        }
        Route::None
    }

    /// Pointer position relative to the popup or the page, in device pixels.
    fn point(facts: &FrameFacts, popup: bool, position: PhysicalPosition<f64>) -> DevicePoint {
        let (x, y) = match facts.popup.filter(|_| popup) {
            Some(rect) => local_px(rect, facts.ppp, position),
            None => facts.page_point(position),
        };
        DevicePoint::new(x, y)
    }

    fn leave_page(&mut self, shell: &Shell) {
        if std::mem::take(&mut self.page_hover) &&
            let Some(webview) = shell.active_webview()
        {
            webview.notify_input_event(InputEvent::MouseLeftViewport(MouseLeftViewportEvent::default()));
        }
    }

    pub fn cursor_moved(&mut self, shell: &Shell, position: PhysicalPosition<f64>) {
        self.pointer = Some(position);
        self.moved_since_frame = true;
        shell.restart_tooltip_delay();
        let facts = shell.facts.get();
        match self.route(shell, &facts, position) {
            Route::Popup(webview) => {
                self.leave_page(shell);
                let point = Self::point(&facts, true, position);
                webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
            },
            Route::Page(webview) => {
                self.page_hover = true;
                let point = Self::point(&facts, false, position);
                webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
            },
            Route::None => self.leave_page(shell),
        }
    }

    pub fn cursor_left(&mut self, shell: &Shell) {
        self.pointer = None;
        self.leave_page(shell);
    }

    pub fn mouse_button(&mut self, shell: &Shell, button: MouseButton, state: ElementState) {
        let pressed = state == ElementState::Pressed;
        if pressed && matches!(button, MouseButton::Back | MouseButton::Forward) {
            let action = if button == MouseButton::Back { Action::Back } else { Action::Forward };
            shell.handle_action(action);
            return;
        }
        let Some(position) = self.pointer else { return };
        let facts = shell.facts.get();
        let bit = button_bit(button);

        if let Some(popup) = shell.popup_webview() {
            if facts.over_popup(position) || (!pressed && self.popup_buttons & bit != 0) {
                if pressed {
                    self.popup_buttons |= bit;
                    popup.set_focused(true);
                } else {
                    self.popup_buttons &= !bit;
                }
                let point = Self::point(&facts, true, position);
                popup.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                    if pressed { MouseButtonAction::Down } else { MouseButtonAction::Up },
                    servo_button(button),
                    point.into(),
                )));
                return;
            }
            if pressed {
                // A click outside dismisses the popup and still reaches what is under it.
                shell.close_popup();
            }
        }

        let Some(webview) = shell.active_webview() else { return };
        if pressed {
            if !page_is_hovered(&facts) {
                return;
            }
            self.page_buttons |= bit;
            webview.set_focused(true);
        } else if self.page_buttons & bit != 0 {
            self.page_buttons &= !bit;
        } else {
            return;
        }
        let point = Self::point(&facts, false, position);
        webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
            if pressed { MouseButtonAction::Down } else { MouseButtonAction::Up },
            servo_button(button),
            point.into(),
        )));
    }

    pub fn wheel(&mut self, shell: &Shell, delta: MouseScrollDelta) {
        let Some(position) = self.pointer else { return };
        let facts = shell.facts.get();
        let (webview, popup) = match self.route(shell, &facts, position) {
            Route::Popup(webview) => (webview, true),
            Route::Page(webview) => (webview, false),
            Route::None => return,
        };
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (f64::from(x * LINE_WIDTH), f64::from(y * LINE_HEIGHT)),
            MouseScrollDelta::PixelDelta(pixels) => (pixels.x, pixels.y),
        };
        let delta = WheelDelta { x, y, z: 0.0, mode: WheelMode::DeltaPixel };
        let point = Self::point(&facts, popup, position);
        webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
            delta,
            point.into(),
            keys::modifiers_from_winit(self.modifiers),
        )));
    }

    pub fn touch(&mut self, shell: &Shell, touch: Touch) {
        let facts = shell.facts.get();
        let (webview, popup) = if let Some(popup) = shell.popup_webview().filter(|_| facts.over_popup(touch.location)) {
            (popup, true)
        } else if facts.show_content && !facts.dialog_open && facts.over_content(touch.location) {
            match shell.active_webview() {
                Some(webview) => (webview, false),
                None => return,
            }
        } else {
            return;
        };
        let point = Self::point(&facts, popup, touch.location);
        webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
            touch_type(touch.phase),
            TouchId(touch.id as i32),
            point.into(),
            TouchPointerType::Touch,
        )));
    }

    pub fn pinch(&mut self, shell: &Shell, delta: f64) {
        let Some(position) = self.pointer else { return };
        let facts = shell.facts.get();
        if let Route::Page(webview) = self.route(shell, &facts, position) {
            webview.adjust_pinch_zoom(delta as f32 + 1.0, Self::point(&facts, false, position));
        }
    }

    /// Classifies a key event. Shortcut presses are remembered so their release is dropped.
    pub fn key(&mut self, event: &KeyEvent) -> KeyOutcome {
        let keyboard = keys::keyboard_event_from_winit(event, self.modifiers);
        if event.state == ElementState::Released {
            return if self.swallowed.remove(&event.physical_key) {
                KeyOutcome::Dropped
            } else {
                KeyOutcome::Plain(keyboard)
            };
        }
        match shortcuts::classify(&keyboard.event) {
            Intercept::Run(command) => {
                KeyOutcome::Command { command, physical: event.physical_key, event: keyboard, repeat: event.repeat }
            },
            Intercept::Pass => KeyOutcome::Plain(keyboard),
        }
    }

    /// The press of `physical` was handled by the browser; its release must not reach anyone.
    pub fn swallow(&mut self, physical: PhysicalKey) {
        self.swallowed.insert(physical);
    }

    /// Undoes `swallow`: the key press went on to the page after all.
    pub fn forget(&mut self, physical: PhysicalKey) {
        self.swallowed.remove(&physical);
    }

    /// Sends a key to the popup (when one is open) or the active page, unless a UI text field or
    /// an embedder dialog has the keyboard.
    pub fn forward_key(&mut self, shell: &Shell, event: KeyboardEvent) -> bool {
        let facts = shell.facts.get();
        if facts.ui_wants_keyboard {
            return false;
        }
        let target = match shell.popup_webview() {
            Some(popup) => Some(popup),
            None if facts.show_content => shell.active_webview(),
            None => None,
        };
        let Some(webview) = target else { return false };
        if shell.dialogs.borrow().has_dialog(webview.id()) {
            return false;
        }
        webview.notify_input_event(InputEvent::Keyboard(event));
        true
    }

    /// IME composition for the focused page element (the page asked for it via an
    /// `InputMethod` control). egui handles it while a UI text field has focus.
    pub fn ime(&mut self, shell: &Shell, ime: Ime) {
        if shell.facts.get().ui_wants_keyboard {
            return;
        }
        let Some(webview) = shell.popup_webview().or_else(|| shell.active_webview()) else { return };
        let composition = |state: CompositionState, data: String| {
            InputEvent::Ime(ImeEvent::Composition(CompositionEvent { state, data }))
        };
        match ime {
            Ime::Enabled => {
                webview.notify_input_event(composition(CompositionState::Start, String::new()));
            },
            Ime::Preedit(text, _) => {
                webview.notify_input_event(composition(CompositionState::Update, text));
            },
            Ime::Commit(text) => {
                webview.notify_input_event(composition(CompositionState::Update, text.clone()));
                webview.notify_input_event(composition(CompositionState::End, text));
            },
            Ime::Disabled => {
                // Disabled also arrives when Servo itself dismissed the IME; only tell Servo
                // when the user did.
                if shell.ime.take().is_some() {
                    webview.notify_input_event(InputEvent::Ime(ImeEvent::Dismissed));
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mouse_button_has_its_own_bit() {
        let buttons = [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Back,
            MouseButton::Forward,
            MouseButton::Other(0),
            MouseButton::Other(3),
        ];
        let mut seen = 0u32;
        for button in buttons {
            let bit = button_bit(button);
            assert_eq!(bit.count_ones(), 1);
            assert_eq!(seen & bit, 0, "{button:?} shares a bit");
            seen |= bit;
        }
    }

    #[test]
    fn huge_other_button_numbers_do_not_overflow() {
        assert_eq!(button_bit(MouseButton::Other(u16::MAX)).count_ones(), 1);
    }

    #[test]
    fn resize_cursors_map_to_matching_egui_icons() {
        assert_eq!(egui_cursor(Cursor::Pointer), CursorIcon::PointingHand);
        assert_eq!(egui_cursor(Cursor::EwResize), CursorIcon::ResizeHorizontal);
        assert_eq!(egui_cursor(Cursor::NeswResize), CursorIcon::ResizeNeSw);
        assert_eq!(egui_cursor(Cursor::None), CursorIcon::None);
    }

    #[test]
    fn hover_needs_content_without_a_dialog() {
        let mut facts = FrameFacts { content_hovered: true, show_content: true, ..FrameFacts::default() };
        assert!(page_is_hovered(&facts));
        facts.dialog_open = true;
        assert!(!page_is_hovered(&facts));
        facts.dialog_open = false;
        facts.show_content = false;
        assert!(!page_is_hovered(&facts));
    }
}
