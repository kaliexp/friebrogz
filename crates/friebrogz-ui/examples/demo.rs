//! Visual demo and screenshot harness for the chrome.
//!
//! `demo` runs interactively. `demo <scenario> [out_dir]` runs a scripted scenario (pointer and
//! key events injected through the real egui input path), saves a PNG with
//! `ViewportCommand::Screenshot` and exits. `demo --list` prints the scenarios.
//! A `light-` prefix runs any scenario on the light body.

use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{
    self, Color32, Context, Event, Id, Key, LayerId, Modifiers, PointerButton, Pos2, Rect, TextureHandle, TextureOptions,
    UserData, ViewportCommand, pos2, vec2,
};
use friebrogz_core::history::Suggestion;
use friebrogz_core::settings::Settings;
use friebrogz_core::sysmem::Pressure;
use friebrogz_ui::{
    Action, AdblockView, Chrome, ExtensionView, FilterListView, Frame, Lang, MemoryView, PageView, TabView,
    WorkspaceView,
};

const SCENARIOS: &[&str] = &[
    "dark",
    "light",
    "loading",
    "urlbar",
    "adblock",
    "tabmenu",
    "wsmenu",
    "compact",
    "start",
    "start-suggest",
    "settings-general",
    "settings-memory",
    "settings-adblock",
    "settings-extensions",
    "settings-privacy",
    "settings-about",
    "crash",
    "ru",
    "narrow",
    "noeffects",
];

/// What the script does at a given frame.
#[derive(Clone)]
enum Step {
    FocusUrl,
    OpenSettings,
    MoveTo(Pos2),
    /// Move onto the widget, then press and release on the next two frames.
    Click(Id, PointerButton),
    Press(Pos2, PointerButton),
    Release(Pos2, PointerButton),
    Text(&'static str),
    Key(Key),
}

struct Plan {
    size: [f32; 2],
    steps: Vec<(u32, Step)>,
    shot_frame: u32,
    min_secs: f32,
}

struct Mock {
    lang: Lang,
    dark: bool,
    settings: Settings,
    workspaces: Vec<WorkspaceView>,
    active_workspace: usize,
    essentials: Vec<TabView>,
    tabs: Vec<TabView>,
    active_tab: Option<u64>,
    page: PageView,
    suggestions: Vec<Suggestion>,
    memory: MemoryView,
    adblock: AdblockView,
    lists: Vec<FilterListView>,
    extensions: Vec<ExtensionView>,
    _textures: Vec<TextureHandle>,
}

fn favicon(ctx: &Context, name: &str, color: Color32) -> TextureHandle {
    let n = 16usize;
    let mut pixels = vec![Color32::TRANSPARENT; n * n];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - 7.5, y as f32 - 7.5);
            let d = (dx * dx + dy * dy).sqrt();
            if d < 7.5 {
                let k = 1.0 - (y as f32 / n as f32) * 0.45;
                pixels[y * n + x] = Color32::from_rgb(
                    (color.r() as f32 * k) as u8,
                    (color.g() as f32 * k) as u8,
                    (color.b() as f32 * k) as u8,
                );
            }
        }
    }
    ctx.load_texture(name, egui::ColorImage { size: [n, n], source_size: vec2(n as f32, n as f32), pixels }, TextureOptions::LINEAR)
}

fn tab(id: u64, title: &str, url: &str) -> TabView {
    TabView {
        id,
        title: title.to_owned(),
        url: url.to_owned(),
        favicon: None,
        pinned: false,
        essential: false,
        loaded: true,
        loading: false,
        audible: false,
        crashed: false,
    }
}

impl Mock {
    fn new(ctx: &Context) -> Mock {
        let tex: Vec<TextureHandle> = [
            ("fav-red", Color32::from_rgb(0xE5, 0x4B, 0x3C)),
            ("fav-blue", Color32::from_rgb(0x3B, 0x82, 0xF6)),
            ("fav-green", Color32::from_rgb(0x22, 0xC5, 0x5E)),
            ("fav-amber", Color32::from_rgb(0xF5, 0x9E, 0x0B)),
            ("fav-violet", Color32::from_rgb(0x8B, 0x5C, 0xF6)),
        ]
        .into_iter()
        .map(|(n, c)| favicon(ctx, n, c))
        .collect();
        let fav = |i: usize| Some(tex[i].id());

        let mut essentials = vec![
            tab(101, "Mail", "https://mail.example.com/"),
            tab(102, "Calendar", "https://calendar.example.com/"),
            tab(103, "Notes", "https://notes.example.com/"),
        ];
        essentials[0].favicon = fav(0);
        essentials[1].favicon = fav(1);
        for t in &mut essentials {
            t.essential = true;
        }

        let mut tabs = vec![
            tab(1, "Friebrogz: memory notes", "https://friebrogz.dev/notes"),
            tab(2, "GitHub", "https://github.com/"),
            tab(3, "The Rust Programming Language", "https://www.rust-lang.org/"),
            tab(4, "", "https://docs.rs/egui/latest/egui/"),
            tab(5, "lofi hip hop radio - beats to relax/study to", "https://www.youtube.com/watch?v=jfKfPfyJRdk"),
            tab(6, "Loading a slow page", "https://slow.example.com/"),
            tab(7, "This tab crashed", "https://crash.example.com/"),
            tab(8, "Unloaded tab to save memory", "https://news.example.org/story"),
            tab(9, "", ""),
            tab(10, "A very long tab title that has to be truncated with an ellipsis at the end of the row", "https://long.example.com/"),
        ];
        tabs[0].pinned = true;
        tabs[0].favicon = fav(4);
        tabs[1].pinned = true;
        tabs[1].favicon = fav(1);
        tabs[2].favicon = fav(0);
        tabs[3].favicon = fav(2);
        tabs[4].audible = true;
        tabs[4].favicon = fav(3);
        tabs[5].loading = true;
        tabs[6].crashed = true;
        tabs[7].loaded = false;
        tabs[7].favicon = fav(2);

        let settings = Settings::default();
        let page = PageView {
            url: "https://www.rust-lang.org/learn/get-started?utm=demo".to_owned(),
            secure: true,
            can_go_back: true,
            can_go_forward: false,
            loading: false,
            has_content: true,
            crashed: None,
            status_text: Some("https://github.com/rust-lang/rust/releases/tag/1.99.1".to_owned()),
            zoom: 1.25,
            blocked: 37,
            adblock_on_site: true,
        };
        Mock {
            lang: Lang::En,
            dark: true,
            settings,
            workspaces: vec![
                WorkspaceView { id: 1, name: "Work".into(), icon: String::new(), accent: [0xFB, 0x90, 0x15], tab_count: 10 },
                WorkspaceView { id: 2, name: "Home".into(), icon: egui_phosphor::regular::HOUSE.into(), accent: [0x22, 0xD3, 0xEE], tab_count: 3 },
                WorkspaceView { id: 3, name: "Research".into(), icon: String::new(), accent: [0x8B, 0x5C, 0xF6], tab_count: 5 },
            ],
            active_workspace: 0,
            essentials,
            tabs,
            active_tab: Some(3),
            page,
            suggestions: vec![
                Suggestion { url: "https://www.rust-lang.org/".into(), title: "The Rust Programming Language".into() },
                Suggestion { url: "https://rustup.rs/".into(), title: "rustup".into() },
                Suggestion { url: "https://docs.rs/egui/latest/egui/".into(), title: String::new() },
                Suggestion { url: "https://crates.io/crates/russh".into(), title: "russh - crates.io".into() },
                Suggestion { url: "https://github.com/rust-lang/rust".into(), title: "rust-lang/rust: Empowering everyone".into() },
            ],
            memory: MemoryView { footprint: Some(312 * 1024 * 1024), live_tabs: 4, total_tabs: 10, pressure: Pressure::Normal },
            adblock: AdblockView { rule_count: 84_213, updating: false, last_update_secs: Some(7_300), last_error: None },
            lists: vec![
                FilterListView { id: "easylist".into(), name: "EasyList".into(), default_enabled: true },
                FilterListView { id: "easyprivacy".into(), name: "EasyPrivacy".into(), default_enabled: true },
                FilterListView { id: "annoyances".into(), name: "Annoyances".into(), default_enabled: false },
                FilterListView { id: "ru-adlist".into(), name: "RU AdList".into(), default_enabled: false },
            ],
            extensions: vec![
                ExtensionView {
                    id: "dark-reader".into(),
                    name: "Dark Reader".into(),
                    version: "4.9.80".into(),
                    description: "Dark mode for every website. Take care of your eyes.".into(),
                    icon: fav(4),
                    enabled: true,
                    has_popup: true,
                    badge: "3".into(),
                },
                ExtensionView {
                    id: "tab-counter".into(),
                    name: "Tab Counter".into(),
                    version: "1.2.0".into(),
                    description: "Shows how many tabs are open.".into(),
                    icon: None,
                    enabled: false,
                    has_popup: false,
                    badge: String::new(),
                },
                ExtensionView {
                    id: "vault".into(),
                    name: "Vault".into(),
                    version: "2024.6.1".into(),
                    description: "A password manager that lives in the toolbar.".into(),
                    icon: fav(0),
                    enabled: true,
                    has_popup: true,
                    badge: String::new(),
                },
            ],
            _textures: tex,
        }
    }
}

/// Mutates the mock for one scenario.
type Setup = Box<dyn Fn(&mut Mock)>;

fn plan(name: &str) -> Option<(Plan, Setup)> {
    let (light, base) = match name.strip_prefix("light-") {
        Some(rest) => (true, rest),
        None => (name == "light", name),
    };
    let mut p = Plan { size: [1440.0, 900.0], steps: Vec::new(), shot_frame: 24, min_secs: 0.8 };
    let tab_id = |id: u64| Id::new(("friebrogz_tab", id));
    let section_click = |i: usize| (14, Step::Click(Id::new(("friebrogz_section", i)), PointerButton::Primary));
    let setup: Box<dyn Fn(&mut Mock)> = match base {
        "dark" | "light" => Box::new(|_| {}),
        "loading" => {
            p.shot_frame = 70;
            p.min_secs = 2.0;
            Box::new(|m| {
                m.page.loading = true;
                m.tabs[2].loading = true;
            })
        }
        "urlbar" => {
            p.steps = vec![(3, Step::FocusUrl), (8, Step::Text("rus")), (12, Step::Key(Key::ArrowDown))];
            p.shot_frame = 24;
            Box::new(|_| {})
        }
        "adblock" => {
            p.steps = vec![(4, Step::Click(Id::new("friebrogz_shield"), PointerButton::Primary))];
            Box::new(|_| {})
        }
        "tabmenu" => {
            p.steps = vec![(4, Step::Click(tab_id(4), PointerButton::Secondary))];
            Box::new(|_| {})
        }
        "wsmenu" => {
            p.steps = vec![(4, Step::Click(Id::new(("friebrogz_ws", 2u64)), PointerButton::Secondary))];
            Box::new(|_| {})
        }
        "compact" => {
            p.steps = vec![(4, Step::MoveTo(pos2(2.0, 320.0)))];
            p.shot_frame = 30;
            p.min_secs = 1.2;
            Box::new(|m| m.settings.ui.compact_mode = true)
        }
        "start" => Box::new(|m| {
            m.page.has_content = false;
            m.page.url.clear();
            m.page.status_text = None;
            m.page.blocked = 0;
            m.page.zoom = 1.0;
            m.tabs[2].url.clear();
            m.tabs[2].title.clear();
        }),
        "start-suggest" => {
            p.steps = vec![(6, Step::Text("rus"))];
            Box::new(|m| {
                m.page.has_content = false;
                m.page.url.clear();
                m.page.status_text = None;
                m.page.zoom = 1.0;
            })
        }
        s if s.starts_with("settings-") => {
            let index = ["general", "memory", "adblock", "extensions", "privacy", "about"]
                .iter()
                .position(|n| *n == &s["settings-".len()..])?;
            p.steps = vec![(3, Step::OpenSettings)];
            if index > 0 {
                p.steps.push(section_click(index));
            }
            p.shot_frame = 34;
            Box::new(|_| {})
        }
        "crash" => Box::new(|m| {
            m.page.crashed = Some("The content process exited unexpectedly (signal 11).".to_owned());
            m.page.status_text = None;
        }),
        "ru" => Box::new(|m| m.lang = Lang::Ru),
        "narrow" => {
            p.size = [900.0, 600.0];
            Box::new(|_| {})
        }
        "noeffects" => Box::new(|m| m.settings.ui.effects = false),
        _ => return None,
    };
    let wrapped: Box<dyn Fn(&mut Mock)> = Box::new(move |m| {
        m.dark = !light;
        setup(m);
    });
    Some((p, wrapped))
}

struct Demo {
    chrome: Chrome,
    mock: Mock,
    plan: Option<Plan>,
    name: String,
    out_dir: PathBuf,
    frame_no: u32,
    started: Instant,
    shot_requested: bool,
    pending: Vec<(u32, Step)>,
    held: Option<Pos2>,
}

impl eframe::App for Demo {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        self.frame_no += 1;
        raw.focused = true;
        // Save the screenshot when the event arrives.
        for ev in &raw.events {
            if let Event::Screenshot { image, .. } = ev {
                let mut bytes = Vec::with_capacity(image.pixels.len() * 4);
                for px in &image.pixels {
                    bytes.extend_from_slice(&px.to_array());
                }
                std::fs::create_dir_all(&self.out_dir).expect("create output dir");
                let path = self.out_dir.join(format!("{}.png", self.name));
                let img = image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes)
                    .expect("screenshot size matches its pixels");
                img.save(&path).expect("write screenshot");
                eprintln!("saved {}", path.display());
                ctx.send_viewport_cmd(ViewportCommand::Close);
                std::process::exit(0);
            }
        }
        if self.plan.is_none() {
            return;
        }
        // Scripted runs own the pointer: drop the real X11 pointer events, hold the scripted position.
        raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::MouseMoved(_)));
        if let Some(pos) = self.held {
            raw.events.push(Event::PointerMoved(pos));
        }
        let now = self.frame_no;
        let mut due: Vec<Step> = Vec::new();
        self.pending.retain(|(f, s)| {
            if *f <= now {
                due.push(s.clone());
                false
            } else {
                true
            }
        });
        for step in due {
            match step {
                Step::FocusUrl => self.chrome.focus_url_bar(),
                Step::OpenSettings => self.chrome.open_settings(),
                Step::MoveTo(pos) => {
                    self.held = Some(pos);
                    raw.events.push(Event::PointerMoved(pos));
                }
                Step::Click(id, button) => match ctx.read_response(id) {
                    Some(resp) => {
                        // Hover first; press and release follow on the next two frames.
                        let pos = resp.rect.center();
                        self.held = Some(pos);
                        raw.events.push(Event::PointerMoved(pos));
                        self.pending.push((now + 1, Step::Press(pos, button)));
                        self.pending.push((now + 2, Step::Release(pos, button)));
                    }
                    None => self.pending.push((now + 1, Step::Click(id, button))),
                },
                Step::Press(pos, button) => {
                    raw.events.push(Event::PointerButton { pos, button, pressed: true, modifiers: Modifiers::NONE });
                }
                Step::Release(pos, button) => {
                    raw.events.push(Event::PointerButton { pos, button, pressed: false, modifiers: Modifiers::NONE });
                }
                Step::Text(t) => raw.events.push(Event::Text(t.to_owned())),
                Step::Key(key) => raw.events.push(Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }),
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint();
        let m = &self.mock;
        let frame = Frame {
            lang: m.lang,
            dark: m.dark,
            settings: &m.settings,
            workspaces: &m.workspaces,
            active_workspace: m.active_workspace,
            essentials: &m.essentials,
            tabs: &m.tabs,
            active_tab: m.active_tab,
            page: &m.page,
            suggestions: &m.suggestions,
            memory: &m.memory,
            adblock: &m.adblock,
            filter_lists: &m.lists,
            extensions: &m.extensions,
            fullscreen: false,
            top_inset: 0.0,
            version: "0.1.0",
            engine: "Servo 0.9.0",
        };
        let out = self.chrome.show(ui, &frame);
        if out.show_content {
            let painter = ctx.layer_painter(LayerId::background());
            fake_page(&painter, out.content_rect);
        }
        for action in out.actions {
            self.apply(action);
        }
        if let Some(plan) = &self.plan {
            if self.frame_no >= plan.shot_frame
                && self.started.elapsed().as_secs_f32() >= plan.min_secs
                && !self.shot_requested
                && self.pending.is_empty()
            {
                self.shot_requested = true;
                if std::env::var_os("DEMO_DUMP").is_some() {
                    dump_rects(&ctx, &self.mock);
                }
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
            }
            if self.started.elapsed().as_secs() > 40 {
                eprintln!("timeout waiting for screenshot of {}", self.name);
                std::process::exit(2);
            }
        }
    }
}

impl Demo {
    fn apply(&mut self, action: Action) {
        let m = &mut self.mock;
        match action {
            Action::UpdateSettings(s) => m.settings = s,
            Action::ActivateTab(id) => m.active_tab = Some(id),
            Action::SwitchWorkspace(i) => m.active_workspace = i,
            Action::ToggleCompactMode => m.settings.ui.compact_mode = !m.settings.ui.compact_mode,
            Action::SidebarResized(w) => m.settings.ui.sidebar_width = w,
            Action::CloseTab(id) => m.tabs.retain(|t| t.id != id),
            other => eprintln!("action: {other:?}"),
        }
    }
}

/// Prints the rects of known widgets (previous frame's layout) for scripted layout checks.
fn dump_rects(ctx: &Context, m: &Mock) {
    let mut ids: Vec<(String, Id)> = vec![
        ("shield".into(), Id::new("friebrogz_shield")),
        ("mem".into(), Id::new("friebrogz_mem")),
        ("gear".into(), Id::new("friebrogz_settings_btn")),
        ("compact".into(), Id::new("friebrogz_compact_toggle")),
        ("url".into(), Id::new("friebrogz_url").with("area")),
    ];
    for t in m.tabs.iter().chain(m.essentials.iter()) {
        let key = if t.essential { "friebrogz_essential" } else { "friebrogz_tab" };
        ids.push((format!("tab{}", t.id), Id::new((key, t.id))));
    }
    for w in &m.workspaces {
        ids.push((format!("ws{}", w.id), Id::new(("friebrogz_ws", w.id))));
    }
    for i in 0..6usize {
        ids.push((format!("section{i}"), Id::new(("friebrogz_section", i))));
    }
    for (name, id) in ids {
        if let Some(r) = ctx.read_response(id) {
            eprintln!("RECT {name} {:.1} {:.1} {:.1} {:.1}", r.rect.min.x, r.rect.min.y, r.rect.max.x, r.rect.max.y);
        }
    }
}

/// A stand-in for the composited web page.
fn fake_page(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, Color32::from_rgb(0xFA, 0xFA, 0xFB));
    let hero = Rect::from_min_size(rect.min, vec2(rect.width(), 190.0));
    painter.rect_filled(hero, 0.0, Color32::from_rgb(0x1E, 0x3A, 0x8A));
    painter.text(
        hero.left_center() + vec2(40.0, -22.0),
        egui::Align2::LEFT_CENTER,
        "Get started with Rust",
        egui::FontId::proportional(40.0),
        Color32::WHITE,
    );
    painter.text(
        hero.left_center() + vec2(40.0, 28.0),
        egui::Align2::LEFT_CENTER,
        "Install the toolchain, write a program, ship it.",
        egui::FontId::proportional(18.0),
        Color32::from_rgb(0xBF, 0xDB, 0xFE),
    );
    let mut y = hero.bottom() + 36.0;
    for i in 0..9 {
        let w = rect.width() * (0.55 + 0.35 * ((i * 37 % 10) as f32 / 10.0)) - 80.0;
        painter.rect_filled(
            Rect::from_min_size(pos2(rect.left() + 40.0, y), vec2(w.max(60.0), 12.0)),
            4.0,
            Color32::from_gray(0xC9),
        );
        y += 24.0;
    }
    painter.rect_filled(
        Rect::from_min_size(pos2(rect.left() + 40.0, y + 12.0), vec2(160.0, 44.0)),
        8.0,
        Color32::from_rgb(0xDE, 0x5B, 0x0B),
    );
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--list") {
        for s in SCENARIOS {
            println!("{s}");
        }
        return Ok(());
    }
    let out_dir = args.next().map_or_else(|| PathBuf::from("target/ui-shots"), PathBuf::from);
    let scenario = first.filter(|s| s != "interactive");
    let planned = scenario.as_deref().map(|name| plan(name).unwrap_or_else(|| panic!("unknown scenario {name}; try --list")));
    let size = planned.as_ref().map_or([1280.0, 800.0], |(p, _)| p.size);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size(size).with_title("Friebrogz UI demo"),
        ..Default::default()
    };
    let name = scenario.clone().unwrap_or_default();
    eframe::run_native(
        "friebrogz-ui-demo",
        options,
        Box::new(move |cc| {
            let mut mock = Mock::new(&cc.egui_ctx);
            let chrome = Chrome::new(&cc.egui_ctx);
            let plan = planned.map(|(p, setup)| {
                setup(&mut mock);
                p
            });
            let pending = plan.as_ref().map(|p| p.steps.clone()).unwrap_or_default();
            Ok(Box::new(Demo {
                chrome,
                mock,
                plan,
                name,
                out_dir,
                frame_no: 0,
                started: Instant::now(),
                shot_requested: false,
                pending,
                held: None,
            }))
        }),
    )
}
