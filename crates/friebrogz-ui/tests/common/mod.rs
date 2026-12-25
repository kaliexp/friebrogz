//! Headless harness: runs the chrome through a real egui context, without a window.
#![allow(dead_code)]

use std::time::Duration;

use egui::{Context, Event, Key, Modifiers, Pos2, RawInput, Rect, ViewportId, vec2};
use friebrogz_ui::{
    AdblockView, Chrome, ExtensionView, FilterListView, Frame, Lang, MemoryView, Output, PageView, Pressure, Settings,
    Suggestion, TabView, WorkspaceView,
};

pub const SCREEN: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 1280.0, y: 800.0 } };

/// Everything a `Frame` borrows, owned in one place.
pub struct Data {
    pub lang: Lang,
    pub dark: bool,
    pub fullscreen: bool,
    pub settings: Settings,
    pub workspaces: Vec<WorkspaceView>,
    pub essentials: Vec<TabView>,
    pub tabs: Vec<TabView>,
    pub page: PageView,
    pub suggestions: Vec<Suggestion>,
    pub memory: MemoryView,
    pub adblock: AdblockView,
    pub lists: Vec<FilterListView>,
    pub extensions: Vec<ExtensionView>,
}

impl Data {
    pub fn new() -> Data {
        let tab = TabView {
            id: 1,
            title: "Example".into(),
            url: "https://example.com/".into(),
            favicon: None,
            pinned: false,
            essential: false,
            loaded: true,
            loading: false,
            audible: false,
            crashed: false,
        };
        Data {
            lang: Lang::En,
            dark: true,
            fullscreen: false,
            settings: Settings::default(),
            workspaces: vec![WorkspaceView {
                id: 1,
                name: "Work".into(),
                icon: String::new(),
                accent: [0xFB, 0x90, 0x15],
                tab_count: 1,
            }],
            essentials: Vec::new(),
            tabs: vec![tab],
            page: PageView {
                url: "https://example.com/".into(),
                secure: true,
                can_go_back: false,
                can_go_forward: false,
                loading: false,
                has_content: true,
                crashed: None,
                status_text: None,
                zoom: 1.0,
                blocked: 0,
                adblock_on_site: true,
            },
            suggestions: Vec::new(),
            memory: MemoryView { footprint: Some(300 << 20), live_tabs: 1, total_tabs: 1, pressure: Pressure::Normal },
            adblock: AdblockView { rule_count: 0, updating: false, last_update_secs: None, last_error: None },
            lists: Vec::new(),
            extensions: Vec::new(),
        }
    }

    pub fn frame(&self) -> Frame<'_> {
        Frame {
            lang: self.lang,
            dark: self.dark,
            settings: &self.settings,
            workspaces: &self.workspaces,
            active_workspace: 0,
            essentials: &self.essentials,
            tabs: &self.tabs,
            active_tab: Some(1),
            page: &self.page,
            suggestions: &self.suggestions,
            memory: &self.memory,
            adblock: &self.adblock,
            filter_lists: &self.lists,
            extensions: &self.extensions,
            fullscreen: self.fullscreen,
            top_inset: 0.0,
            version: "test",
            engine: "test",
        }
    }
}

pub struct Harness {
    pub ctx: Context,
    pub chrome: Chrome,
    pub data: Data,
    time: f64,
}

impl Harness {
    pub fn new(data: Data) -> Harness {
        let ctx = Context::default();
        let chrome = Chrome::new(&ctx);
        Harness { ctx, chrome, data, time: 0.0 }
    }

    /// Runs one frame with `events`; returns the output and the repaint delay egui ended up with.
    pub fn run(&mut self, events: Vec<Event>) -> (Output, Duration) {
        self.step(0.05, events)
    }

    /// One frame that lets `dt` seconds pass.
    pub fn step(&mut self, dt: f64, events: Vec<Event>) -> (Output, Duration) {
        self.time += dt;
        let raw = RawInput {
            screen_rect: Some(SCREEN),
            time: Some(self.time),
            focused: true,
            events,
            ..RawInput::default()
        };
        let frame = self.data.frame();
        let mut out = None;
        let full = self.ctx.run_ui(raw, |ui| {
            out = Some(self.chrome.show(ui, &frame));
        });
        let delay = full.viewport_output[&ViewportId::ROOT].repaint_delay;
        (out.expect("the ui closure ran"), delay)
    }

    /// `n` empty frames; returns the last one.
    pub fn settle(&mut self, n: usize) -> (Output, Duration) {
        let mut last = self.run(Vec::new());
        for _ in 1..n {
            last = self.run(Vec::new());
        }
        last
    }
}

pub fn key(key: Key) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: Modifiers::NONE }
}

pub fn text(s: &str) -> Event {
    Event::Text(s.to_owned())
}

pub fn pointer(x: f32, y: f32) -> Event {
    Event::PointerMoved(Pos2::new(x, y))
}

pub fn size() -> egui::Vec2 {
    vec2(SCREEN.width(), SCREEN.height())
}
