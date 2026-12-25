//! UI-local state that survives between frames, and the per-frame context passed to every part.

use egui::{Rect, TextureHandle, Vec2};

use crate::i18n::Strings;
use crate::model::{Action, Frame};
use crate::theme::Skin;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    General,
    Memory,
    Adblock,
    Extensions,
    Privacy,
    About,
}

pub struct Rename {
    pub workspace: usize,
    pub text: String,
    pub focus: bool,
}

pub struct State {
    pub wordmark: TextureHandle,
    pub wordmark_size: Vec2,

    // Address bar.
    pub url_text: String,
    pub url_editing: bool,
    pub url_select_all: bool,
    pub focus_url: bool,
    pub url_sel: Option<usize>,
    pub dropdown_rect: Option<Rect>,

    // Start page.
    pub start_text: String,
    pub start_sel: Option<usize>,
    pub start_tab: Option<u64>,
    pub start_focus: bool,

    // Pages and overlays.
    pub settings_open: bool,
    pub section: Section,
    pub overlay_open: bool,
    pub overlay_suppressed: bool,
    pub overlay_rect: Option<Rect>,
    pub rename: Option<Rename>,
    pub confirm_remove_ext: Option<String>,
    pub confirm_clear: bool,

    // Sidebar.
    pub width_override: Option<(f32, u8)>,
    pub drag_width: Option<f32>,
    pub row_rects: Vec<(Rect, u64)>,

    // Ambient effects clock: advances only while animating, so a frozen frame resumes smoothly.
    pub fx_clock: f64,
    /// `egui` time of the last user input; `None` until the first frame.
    pub fx_last_input: Option<f64>,
}

/// Ambient effects (twinkle, shimmer, sweep, nebula, fan) run this long after the last input,
/// then freeze until the next one, so an idle window requests no repaints.
pub const AMBIENT_SECS: f64 = 6.0;

impl State {
    pub fn new(wordmark: TextureHandle, wordmark_size: Vec2) -> Self {
        State {
            wordmark,
            wordmark_size,
            url_text: String::new(),
            url_editing: false,
            url_select_all: false,
            focus_url: false,
            url_sel: None,
            dropdown_rect: None,
            start_text: String::new(),
            start_sel: None,
            start_tab: None,
            start_focus: false,
            settings_open: false,
            section: Section::General,
            overlay_open: false,
            overlay_suppressed: false,
            overlay_rect: None,
            rename: None,
            confirm_remove_ext: None,
            confirm_clear: false,
            width_override: None,
            drag_width: None,
            row_rects: Vec::new(),
            fx_clock: 0.0,
            fx_last_input: None,
        }
    }

    /// Animation clock for ambient effects (`None` when they are off) and whether this frame
    /// should keep animating (window focused and input within `AMBIENT_SECS`).
    pub fn ambient(&mut self, ctx: &egui::Context, effects: bool) -> (Option<f64>, bool) {
        if !effects {
            return (None, false);
        }
        let (now, input, focused, dt) =
            ctx.input(|i| (i.time, !i.events.is_empty() || i.pointer.is_moving(), i.focused, i.unstable_dt.min(0.1)));
        if input || self.fx_last_input.is_none() {
            self.fx_last_input = Some(now);
        }
        let animating = focused && self.fx_last_input.is_some_and(|t| now - t < AMBIENT_SECS);
        if animating {
            self.fx_clock += f64::from(dt);
        }
        (Some(self.fx_clock), animating)
    }
}

/// Everything a UI part needs besides its own `Ui` and the mutable `State`.
pub struct Cx<'a, 'f> {
    pub f: &'a Frame<'f>,
    pub sk: &'static Skin,
    pub tr: &'static Strings,
    pub actions: &'a mut Vec<Action>,
    /// Animation clock when ambient effects are on; `None` = everything still.
    pub fx: Option<f64>,
    /// A text field has keyboard focus this frame.
    pub kb_focus: bool,
}

impl Cx<'_, '_> {
    pub fn emit(&mut self, action: Action) {
        self.actions.push(action);
    }
}
