/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The winit application: creates the window and Servo, draws a frame on demand, feeds input
//! to the right place, and runs the timers.

use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::{Id, Label, LayerId, Order};
use friebrogz_core::paths::Paths;
use friebrogz_core::session::WindowGeometry;
use friebrogz_core::settings::Settings;
use friebrogz_net::Net;
use friebrogz_platform::config::{servo_opts, servo_preferences};
use friebrogz_platform::memory::{self, Monitor};
use friebrogz_tabs::Tabs;
use friebrogz_ui::{Action, Frame, MemoryView};
use servo::{RenderingContext, ServoBuilder};
use url::Url;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::WindowId;

use crate::events::{UserEvent, Waker};
use crate::facts::{FrameFacts, px_size};
use crate::gfx::{Gfx, composite_callback};
use crate::input::{Input, KeyOutcome};
use crate::shell::{ENGINE, Shell, ShellInit};
use crate::shortcuts::Command;
use crate::window;

/// egui asks for a repaint "never" with a huge delay; anything beyond this is ignored.
const MAX_REPAINT_DELAY: Duration = Duration::from_secs(3600);

/// Everything built before the window exists.
pub struct Startup {
    pub settings: Settings,
    pub paths: Paths,
    pub history: friebrogz_core::history::History,
    pub tabs: Tabs,
    pub net: Net,
    pub monitor: Monitor,
    pub saved_window: Option<WindowGeometry>,
    pub open: Option<Url>,
}

pub struct App {
    startup: Option<Startup>,
    running: Option<Running>,
    waker: Waker,
    /// Why the browser could not start.
    pub failure: Option<String>,
}

struct Running {
    shell: Rc<Shell>,
    gfx: Gfx,
    input: Input,
    /// When egui wants its next frame (animations).
    repaint_at: Option<Instant>,
}

impl App {
    pub fn new(startup: Startup, waker: Waker) -> App {
        App { startup: Some(startup), running: None, waker, failure: None }
    }

    fn start(&mut self, event_loop: &ActiveEventLoop, startup: Startup) -> Result<Running, String> {
        let native = window::create(event_loop, startup.saved_window.as_ref())?;
        let servo = ServoBuilder::default()
            .opts(servo_opts(&startup.settings, &startup.paths))
            .preferences(servo_preferences(&startup.settings, &startup.paths))
            .protocol_registry(startup.net.protocol_registry())
            .event_loop_waker(Box::new(self.waker.clone()))
            .build();

        let gfx = Gfx::new(event_loop, &native.window_context);
        let egui_ctx = gfx.egui.egui_ctx.clone();
        let repaint_waker = self.waker.clone();
        egui_ctx.set_request_repaint_callback(move |info| repaint_waker.send(UserEvent::Repaint(info.delay)));
        native.window.set_visible(true);

        let shell = Shell::new(
            ShellInit {
                settings: startup.settings,
                paths: startup.paths,
                history: startup.history,
                tabs: startup.tabs,
                net: startup.net,
                monitor: startup.monitor,
                saved_window: startup.saved_window,
            },
            native,
            servo,
            egui_ctx,
            self.waker.clone(),
        );

        // Load the restored active tab, then the URL given on the command line.
        let restored = shell.tabs.borrow().active_tab();
        if let Some(tab) = restored {
            shell.tabs.borrow_mut().activate(&*shell, tab);
        }
        if let Some(url) = startup.open {
            shell.open_tab(Some(url), true);
        }
        shell.after_tab_change();
        Ok(Running { shell, gfx, input: Input::default(), repaint_at: None })
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some(startup) = self.startup.take() else { return };
        match self.start(event_loop, startup) {
            Ok(running) => {
                self.running = Some(running);
                if let Some(running) = self.running.as_mut() {
                    running.tick(event_loop);
                }
            },
            Err(err) => {
                log::error!("{err}");
                self.failure = Some(err);
                event_loop.exit();
            },
        }
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) &&
            let Some(running) = self.running.as_mut()
        {
            running.tick(event_loop);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(running) = self.running.as_mut() else { return };
        if running.shell.window.id() != id {
            return;
        }
        running.window_event(event);
        running.tick(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(running) = self.running.as_mut() else { return };
        running.user_event(event);
        running.tick(event_loop);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(running) = self.running.take() {
            running.teardown();
        }
    }
}

impl Running {
    fn user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Waker => {},
            UserEvent::Repaint(delay) => {
                log::trace!(target: "friebrogz::frame", "egui repaint requested after {delay:?}");
                if delay.is_zero() {
                    self.shell.request_redraw();
                } else if delay < MAX_REPAINT_DELAY {
                    let at = Instant::now() + delay;
                    self.repaint_at = Some(self.repaint_at.map_or(at, |current| current.min(at)));
                }
            },
            UserEvent::MemoryTick => {
                self.shell.enforce_memory_policy();
                self.shell.request_redraw();
            },
            UserEvent::FilterUpdate => {
                if self.shell.net.poll() {
                    self.shell.mark_views_stale();
                    self.shell.request_redraw();
                }
            },
        }
    }

    /// Spins the engine, applies queued work and timers, and sets when to wake next.
    fn tick(&mut self, event_loop: &ActiveEventLoop) {
        let shell = self.shell.clone();
        // No RefCell borrow of the shell is held here: delegate callbacks run inside the spin.
        shell.servo.spin_event_loop();
        shell.apply_pending();
        shell.drive_extensions();

        let now = Instant::now();
        let due = shell.timers.borrow_mut().poll(now);
        if due.session {
            shell.note_geometry();
            shell.save_session();
        }
        if due.history {
            shell.save_history();
        }
        if due.net_flush {
            shell.net.flush();
        }
        if due.policy {
            shell.enforce_memory_policy();
        }
        if due.trim {
            memory::trim();
        }

        if shell.exit_requested.get() {
            event_loop.exit();
            return;
        }

        if self.repaint_at.is_some_and(|at| at <= now) {
            self.repaint_at = None;
            shell.request_redraw();
        }
        let mut next = shell.timers.borrow().next_deadline();
        for at in [self.repaint_at, shell.tooltip_deadline(), shell.net.next_wake(now)].into_iter().flatten() {
            next = next.min(at);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
    }

    fn window_event(&mut self, event: WindowEvent) {
        let shell = self.shell.clone();
        match &event {
            WindowEvent::RedrawRequested => {
                self.redraw();
                return;
            },
            WindowEvent::CloseRequested => {
                shell.exit_requested.set(true);
                return;
            },
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    shell.window_context.resize(*size);
                    shell.note_geometry();
                    // Draw at the new size right away so the window never shows a stale buffer.
                    self.feed_egui(&event);
                    self.redraw();
                }
                return;
            },
            WindowEvent::Moved(_) => shell.note_geometry(),
            WindowEvent::ScaleFactorChanged { .. } => shell.hidpi_changed(),
            WindowEvent::ThemeChanged(_) => shell.refresh_theme(),
            WindowEvent::Focused(focused) => shell.set_window_focused(*focused),
            WindowEvent::ModifiersChanged(modifiers) => self.input.set_modifiers(modifiers.state()),
            WindowEvent::DroppedFile(path) => {
                if let Ok(url) = Url::from_file_path(path) {
                    shell.navigate(url);
                }
                return;
            },
            _ => {},
        }

        match &event {
            WindowEvent::KeyboardInput { event: key, .. } => self.keyboard(key, &event),
            WindowEvent::CursorMoved { position, .. } => {
                self.feed_egui(&event);
                self.input.cursor_moved(&shell, *position);
            },
            WindowEvent::CursorLeft { .. } => {
                self.feed_egui(&event);
                self.input.cursor_left(&shell);
            },
            WindowEvent::MouseInput { state, button, .. } => {
                let (state, button) = (*state, *button);
                // The press must be judged against where the pointer is now, not where the last
                // frame saw it.
                if state == ElementState::Pressed && self.input.moved_since_frame {
                    self.redraw();
                }
                self.feed_egui(&event);
                self.input.mouse_button(&shell, button, state);
            },
            WindowEvent::MouseWheel { delta, .. } => {
                self.feed_egui(&event);
                self.input.wheel(&shell, *delta);
            },
            WindowEvent::Touch(touch) => {
                self.feed_egui(&event);
                self.input.touch(&shell, *touch);
            },
            WindowEvent::PinchGesture { delta, .. } => {
                self.feed_egui(&event);
                self.input.pinch(&shell, *delta);
            },
            WindowEvent::Ime(ime) => {
                self.feed_egui(&event);
                self.input.ime(&shell, ime.clone());
            },
            _ => self.feed_egui(&event),
        }
    }

    fn feed_egui(&mut self, event: &WindowEvent) {
        let response = self.gfx.egui.on_window_event(&self.shell.window, event);
        if response.repaint {
            self.shell.request_redraw();
        }
    }

    fn keyboard(&mut self, key: &winit::event::KeyEvent, source: &WindowEvent) {
        let shell = self.shell.clone();
        match self.input.key(key) {
            KeyOutcome::Dropped => {},
            KeyOutcome::Command { command, physical, event, repeat } => {
                self.input.swallow(physical);
                if command == Command::Escape {
                    if !self.escape() {
                        self.input.forget(physical);
                        self.plain_key(source, event);
                    }
                } else if !repeat || matches!(command, Command::ZoomIn | Command::ZoomOut) {
                    self.run_command(command);
                }
            },
            KeyOutcome::Plain(event) => self.plain_key(source, event),
        }
        shell.request_redraw();
    }

    /// A key that is not a shortcut: egui first, then the page unless a UI field has the keyboard.
    fn plain_key(&mut self, source: &WindowEvent, event: servo::KeyboardEvent) {
        let shell = self.shell.clone();
        self.feed_egui(source);
        self.input.forward_key(&shell, event);
    }

    /// Escape: leaves page fullscreen, then closes the popup, then any chrome overlay.
    /// Returns false when none of those was open.
    fn escape(&mut self) -> bool {
        let shell = self.shell.clone();
        if shell.page_fullscreen.get() {
            shell.exit_page_fullscreen();
            return true;
        }
        if shell.popup.borrow().is_some() {
            shell.close_popup();
            return true;
        }
        self.gfx.chrome.close_overlays()
    }

    /// Display order of the tabs: essentials, then the active workspace's tabs.
    fn tab_order(&self) -> Vec<u64> {
        let views = self.shell.tabs.borrow().views();
        views.essentials.iter().chain(views.tabs.iter()).map(|tab| tab.id).collect()
    }

    fn run_command(&mut self, command: Command) {
        let shell = self.shell.clone();
        let active = shell.tabs.borrow().active_tab();
        match command {
            Command::NewTab => self.apply_action(Action::NewTab),
            Command::CloseTab => {
                if let Some(tab) = active {
                    self.apply_action(Action::CloseTab(tab));
                }
            },
            Command::FocusUrl => {
                self.gfx.chrome.focus_url_bar();
                // Draw now so the next typed key already sees the focused field.
                self.redraw();
            },
            Command::Reload => self.apply_action(Action::Reload),
            Command::NextTab | Command::PrevTab => {
                let order = self.tab_order();
                if let Some(at) = order.iter().position(|id| Some(*id) == active) {
                    let step = if command == Command::NextTab { 1 } else { order.len() - 1 };
                    self.apply_action(Action::ActivateTab(order[(at + step) % order.len()]));
                }
            },
            Command::TabNumber(n) => {
                if let Some(tab) = self.tab_order().get(n) {
                    self.apply_action(Action::ActivateTab(*tab));
                }
            },
            Command::LastTab => {
                if let Some(tab) = self.tab_order().last() {
                    self.apply_action(Action::ActivateTab(*tab));
                }
            },
            Command::Back => self.apply_action(Action::Back),
            Command::Forward => self.apply_action(Action::Forward),
            Command::ZoomIn => self.apply_action(Action::ZoomIn),
            Command::ZoomOut => self.apply_action(Action::ZoomOut),
            Command::ZoomReset => self.apply_action(Action::ZoomReset),
            Command::Settings => self.gfx.chrome.open_settings(),
            Command::CompactMode => self.apply_action(Action::ToggleCompactMode),
            Command::WindowFullscreen => shell.toggle_window_fullscreen(),
            Command::Escape => {},
        }
    }

    fn apply_action(&mut self, action: Action) {
        let shell = self.shell.clone();
        match action {
            Action::StartWindowDrag => {
                if let Err(err) = shell.window.drag_window() {
                    log::debug!("window drag: {err}");
                }
            },
            Action::ToggleMaximize => shell.window.set_maximized(!shell.window.is_maximized()),
            Action::NewTab => {
                shell.handle_action(action);
                self.gfx.chrome.focus_url_bar();
            },
            other => shell.handle_action(other),
        }
    }

    /// Builds the frame snapshot, draws the chrome and the page, paints, and applies the actions.
    fn redraw(&mut self) {
        log::trace!(target: "friebrogz::frame", "redraw");
        let shell = self.shell.clone();
        let size = shell.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        if let Err(err) = shell.tab_context.make_current() {
            log::error!("cannot make the GL context current: {err:?}");
            return;
        }
        self.input.moved_since_frame = false;

        let views = shell.tabs.borrow().views();
        let friebrogz_tabs::Views {
            workspaces, active_workspace, essentials, tabs, active_tab, mut page, live_tabs, total_tabs,
        } = views;
        if let Some(tab) = active_tab {
            page.blocked = shell.net.blocked_count(tab);
        }
        page.adblock_on_site = shell.net.adblock_on(&page.url);
        let sample = shell.monitor.latest();
        let memory = MemoryView { footprint: sample.footprint, live_tabs, total_tabs, pressure: sample.pressure };
        let lang = shell.lang();
        let dark = shell.dark.get();

        let mut facts = FrameFacts::default();
        let mut actions: Vec<Action> = Vec::new();
        {
            let settings = shell.settings.borrow();
            let suggestions = shell.suggestions.borrow();
            let statics = shell.static_views(active_tab);
            let frame = Frame {
                lang,
                dark,
                settings: &settings,
                workspaces: &workspaces,
                active_workspace,
                essentials: &essentials,
                tabs: &tabs,
                active_tab,
                page: &page,
                suggestions: &suggestions,
                memory: &memory,
                adblock: &statics.adblock,
                filter_lists: &statics.lists,
                extensions: &statics.extensions,
                fullscreen: shell.page_fullscreen.get(),
                top_inset: window::TOP_INSET,
                version: env!("CARGO_PKG_VERSION"),
                engine: ENGINE,
            };

            let Gfx { egui, chrome, egui_ime } = &mut self.gfx;
            egui.run(&shell.window, |ui| {
                let output = chrome.show(ui, &frame);
                let ctx = ui.ctx().clone();
                let ppp = ctx.pixels_per_point();
                let content = output.content_rect;
                actions = output.actions;
                facts = FrameFacts {
                    ppp,
                    content,
                    content_hovered: output.content_hovered,
                    ui_wants_keyboard: output.ui_wants_keyboard,
                    show_content: output.show_content,
                    popup: None,
                    dialog_open: false,
                };

                let active = shell.active_webview();
                if let Some(webview) = &active {
                    facts.dialog_open = shell.dialogs.borrow().has_dialog(webview.id());
                }

                // The page: size the shared surface to the content area, paint a new engine
                // frame into it, and composite it under the chrome.
                if output.show_content &&
                    let Some(webview) = &active
                {
                    let wanted = px_size(content, ppp);
                    let current = webview.size();
                    if (current.width as u32, current.height as u32) != (wanted.width, wanted.height) {
                        webview.resize(wanted);
                        shell.needs_paint.set(true);
                    }
                    if shell.needs_paint.replace(false) {
                        webview.paint();
                    }
                    if let Some(callback) = composite_callback(&shell.tab_context, content) {
                        ctx.layer_painter(LayerId::background()).add(callback);
                    }
                }

                // The extension popup, then embedder dialogs over whichever page has one.
                let popup_id = {
                    let popup = shell.popup.borrow();
                    popup.as_ref().map(|popup| {
                        popup.paint_page();
                        facts.popup = Some(popup.show(&ctx, dark));
                        popup.webview.id()
                    })
                };
                let dialog_target = popup_id
                    .filter(|id| shell.dialogs.borrow().has_dialog(*id))
                    .or_else(|| active.as_ref().map(servo::WebView::id));
                shell.dialogs.borrow_mut().show(&ctx, lang, dialog_target, content);

                if let Some(text) = shell.visible_tooltip() &&
                    output.content_hovered
                {
                    egui::Tooltip::always_open(
                        ctx.clone(),
                        LayerId::new(Order::Tooltip, Id::new("friebrogz-page-tooltip")),
                        Id::new("friebrogz-page-tooltip-parent"),
                        content.right_bottom(),
                    )
                    .at_pointer()
                    .show(|ui| ui.add(Label::new(text).extend()));
                }

                if output.content_hovered && output.show_content && !facts.dialog_open && facts.popup.is_none() {
                    ctx.set_cursor_icon(shell.page_cursor.get());
                }
            });

            // egui turns IME off when no UI field is focused; keep the page's IME on.
            let egui_allows = egui.egui_winit.allow_ime();
            if *egui_ime && !egui_allows && shell.ime.get().is_some() {
                shell.window.set_ime_allowed(true);
            }
            *egui_ime = egui_allows;
        }

        shell.facts.set(facts);
        self.gfx.paint(&shell);
        shell.update_title();
        if !actions.is_empty() {
            shell.request_redraw();
        }
        for action in actions {
            self.apply_action(action);
        }
    }

    fn teardown(self) {
        let Running { shell, mut gfx, .. } = self;
        shell.shutdown();
        gfx.destroy(&shell);
        drop(gfx);
        if Rc::strong_count(&shell) > 1 {
            log::warn!("the shell is still referenced at exit; Servo may not shut down cleanly");
        }
        drop(shell);
    }
}
