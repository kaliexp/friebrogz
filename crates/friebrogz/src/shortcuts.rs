//! Browser shortcuts, matched before a key reaches the page.

use friebrogz_platform::keys::CMD_OR_CONTROL;
use keyboard_types::{Key, KeyboardEvent, Modifiers, NamedKey, ShortcutMatcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    NewTab,
    CloseTab,
    FocusUrl,
    Reload,
    NextTab,
    PrevTab,
    /// Zero-based position among the tabs of the active workspace (Ctrl+1..8).
    TabNumber(usize),
    LastTab,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Settings,
    CompactMode,
    WindowFullscreen,
    /// Closes the page fullscreen, the open popup or overlay. Goes to the page when none is open.
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intercept {
    /// Not a browser shortcut.
    Pass,
    Run(Command),
}

fn run(command: Command) -> impl FnOnce() -> Intercept {
    move || Intercept::Run(command)
}

/// Classifies a key press. Call for key-down events only.
pub fn classify(event: &KeyboardEvent) -> Intercept {
    let ctrl = CMD_OR_CONTROL;
    let shift = Modifiers::SHIFT;
    let none = Modifiers::empty();
    let matcher = ShortcutMatcher::from_event(event.clone())
        .shortcut(ctrl, 'T', run(Command::NewTab))
        .shortcut(ctrl, 'W', run(Command::CloseTab))
        .shortcut(ctrl, 'L', run(Command::FocusUrl))
        .shortcut(ctrl, 'R', run(Command::Reload))
        .shortcut(ctrl | shift, 'R', run(Command::Reload))
        .shortcut(none, Key::Named(NamedKey::F5), run(Command::Reload))
        .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::Tab), run(Command::NextTab))
        .shortcut(Modifiers::CONTROL | shift, Key::Named(NamedKey::Tab), run(Command::PrevTab))
        .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::PageDown), run(Command::NextTab))
        .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::PageUp), run(Command::PrevTab))
        .shortcut(ctrl, '1', run(Command::TabNumber(0)))
        .shortcut(ctrl, '2', run(Command::TabNumber(1)))
        .shortcut(ctrl, '3', run(Command::TabNumber(2)))
        .shortcut(ctrl, '4', run(Command::TabNumber(3)))
        .shortcut(ctrl, '5', run(Command::TabNumber(4)))
        .shortcut(ctrl, '6', run(Command::TabNumber(5)))
        .shortcut(ctrl, '7', run(Command::TabNumber(6)))
        .shortcut(ctrl, '8', run(Command::TabNumber(7)))
        .shortcut(ctrl, '9', run(Command::LastTab))
        .optional_shortcut(cfg!(not(target_os = "macos")), Modifiers::ALT, Key::Named(NamedKey::ArrowLeft), run(Command::Back))
        .optional_shortcut(cfg!(not(target_os = "macos")), Modifiers::ALT, Key::Named(NamedKey::ArrowRight), run(Command::Forward))
        .optional_shortcut(cfg!(target_os = "macos"), Modifiers::META, '[', run(Command::Back))
        .optional_shortcut(cfg!(target_os = "macos"), Modifiers::META, ']', run(Command::Forward))
        .shortcut(ctrl, '=', run(Command::ZoomIn))
        .shortcut(ctrl, '+', run(Command::ZoomIn))
        .shortcut(ctrl | shift, '+', run(Command::ZoomIn))
        .shortcut(ctrl, '-', run(Command::ZoomOut))
        .shortcut(ctrl, '0', run(Command::ZoomReset))
        .shortcut(ctrl, ',', run(Command::Settings))
        .shortcut(ctrl | Modifiers::ALT, 'C', run(Command::CompactMode))
        .shortcut(none, Key::Named(NamedKey::F11), run(Command::WindowFullscreen))
        .shortcut(none, Key::Named(NamedKey::Escape), run(Command::Escape));
    matcher.otherwise(|| Intercept::Pass).unwrap_or(Intercept::Pass)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyboard_types::{Code, KeyState, Location};

    fn press(key: Key, modifiers: Modifiers) -> KeyboardEvent {
        KeyboardEvent {
            state: KeyState::Down,
            key,
            code: Code::Unidentified,
            location: Location::Standard,
            modifiers,
            repeat: false,
            is_composing: false,
        }
    }

    fn ch(c: &str) -> Key {
        Key::Character(c.into())
    }

    #[test]
    fn ctrl_letters_ignore_case() {
        assert_eq!(classify(&press(ch("t"), CMD_OR_CONTROL)), Intercept::Run(Command::NewTab));
        assert_eq!(classify(&press(ch("T"), CMD_OR_CONTROL)), Intercept::Run(Command::NewTab));
        assert_eq!(classify(&press(ch("R"), CMD_OR_CONTROL | Modifiers::SHIFT)), Intercept::Run(Command::Reload));
    }

    #[test]
    fn plain_and_extra_modifier_keys_pass_to_the_page() {
        assert_eq!(classify(&press(ch("t"), Modifiers::empty())), Intercept::Pass);
        assert_eq!(classify(&press(ch("t"), CMD_OR_CONTROL | Modifiers::ALT)), Intercept::Pass);
        assert_eq!(classify(&press(ch("c"), CMD_OR_CONTROL)), Intercept::Pass);
    }

    #[test]
    fn tab_switching() {
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(classify(&press(tab.clone(), Modifiers::CONTROL)), Intercept::Run(Command::NextTab));
        assert_eq!(classify(&press(tab, Modifiers::CONTROL | Modifiers::SHIFT)), Intercept::Run(Command::PrevTab));
        assert_eq!(classify(&press(ch("3"), CMD_OR_CONTROL)), Intercept::Run(Command::TabNumber(2)));
        assert_eq!(classify(&press(ch("9"), CMD_OR_CONTROL)), Intercept::Run(Command::LastTab));
    }

    #[test]
    fn zoom_keys_include_shifted_plus() {
        assert_eq!(classify(&press(ch("="), CMD_OR_CONTROL)), Intercept::Run(Command::ZoomIn));
        assert_eq!(classify(&press(ch("+"), CMD_OR_CONTROL | Modifiers::SHIFT)), Intercept::Run(Command::ZoomIn));
        assert_eq!(classify(&press(ch("-"), CMD_OR_CONTROL)), Intercept::Run(Command::ZoomOut));
        assert_eq!(classify(&press(ch("0"), CMD_OR_CONTROL)), Intercept::Run(Command::ZoomReset));
    }

    #[test]
    fn function_and_escape_keys() {
        assert_eq!(classify(&press(Key::Named(NamedKey::F5), Modifiers::empty())), Intercept::Run(Command::Reload));
        assert_eq!(classify(&press(Key::Named(NamedKey::F11), Modifiers::empty())), Intercept::Run(Command::WindowFullscreen));
        assert_eq!(classify(&press(Key::Named(NamedKey::Escape), Modifiers::empty())), Intercept::Run(Command::Escape));
        assert_eq!(classify(&press(Key::Named(NamedKey::Escape), Modifiers::SHIFT)), Intercept::Pass);
    }

    #[test]
    fn compact_mode_and_settings() {
        assert_eq!(classify(&press(ch("c"), CMD_OR_CONTROL | Modifiers::ALT)), Intercept::Run(Command::CompactMode));
        assert_eq!(classify(&press(ch(","), CMD_OR_CONTROL)), Intercept::Run(Command::Settings));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn alt_arrows_navigate_history() {
        assert_eq!(classify(&press(Key::Named(NamedKey::ArrowLeft), Modifiers::ALT)), Intercept::Run(Command::Back));
        assert_eq!(classify(&press(Key::Named(NamedKey::ArrowRight), Modifiers::ALT)), Intercept::Run(Command::Forward));
        assert_eq!(classify(&press(Key::Named(NamedKey::ArrowLeft), Modifiers::empty())), Intercept::Pass);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cmd_brackets_navigate_history() {
        assert_eq!(classify(&press(ch("["), Modifiers::META)), Intercept::Run(Command::Back));
        assert_eq!(classify(&press(ch("]"), Modifiers::META)), Intercept::Run(Command::Forward));
    }
}
