//! The browser's state and the engine-facing half of the app: `Shell` owns Servo, the tabs, the
//! network gate and the settings, answers every WebView callback, and implements `WebViewHost`.
//!
//! Servo calls the delegate from inside `Servo::spin_event_loop`. The app never holds a
//! `RefCell` borrow of the shell's state while spinning, so each callback borrows what it needs
//! for a moment. Work that must not run inside a callback (opening tabs for network effects)
//! is queued and applied right after the spin.

use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{CursorIcon, Rect};
use euclid::Scale;
use friebrogz_core::history::{History, Suggestion};
use friebrogz_core::paths::Paths;
use friebrogz_core::session::{Session, WindowGeometry};
use friebrogz_core::settings::{Settings, Theme};
use friebrogz_core::sysmem::Pressure;
use friebrogz_core::tab_policy::Policy;
use friebrogz_net::{BgCommand, LoadCtx, Net, NetEffect, TabCtx, TabEntry as ExtTab, View};
use friebrogz_platform::dialogs::{DialogRequest, Dialogs};
use friebrogz_platform::memory::{self, Monitor};
use friebrogz_tabs::{Tabs, WebViewHost};
use friebrogz_ui::{AdblockView, ExtensionView, FilterListView, Lang};
use servo::{
    AuthenticationRequest, BluetoothDeviceSelectionRequest, CreateNewWebViewRequest,
    DeviceIndependentPixel, DevicePixel, EmbedderControl, EmbedderControlId, InputMethodControl, LoadStatus,
    MediaSessionEvent, MediaSessionPlaybackState, OffscreenRenderingContext, PermissionRequest, Servo, TooltipControl,
    WebResourceLoad, WebView, WebViewBuilder, WebViewId, WindowRenderingContext,
};
use url::Url;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Fullscreen, Window};

use crate::delegate::Delegate;
use crate::events::{UserEvent, Waker};
use crate::facts::FrameFacts;
use crate::popup::Popup;
use crate::timers::Timers;
use crate::window::{self, NativeWindow};

#[path = "background.rs"]
mod background;
use background::BackgroundHost;

pub const ENGINE: &str = "Servo 0.9.0";
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
const VIEWS_MAX_AGE: Duration = Duration::from_secs(2);

pub struct ActiveTooltip {
    id: EmbedderControlId,
    webview: WebViewId,
    pub text: String,
    shown_at: Instant,
}

/// Views of the network gate that change rarely; rebuilt when something marks them stale.
pub struct StaticViews {
    pub adblock: AdblockView,
    pub lists: Vec<FilterListView>,
    pub extensions: Vec<ExtensionView>,
    for_tab: Option<u64>,
    built: Option<Instant>,
}

pub struct ShellInit {
    pub settings: Settings,
    pub paths: Paths,
    pub history: History,
    pub tabs: Tabs,
    pub net: Net,
    pub monitor: Monitor,
    pub saved_window: Option<WindowGeometry>,
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub struct Shell {
    // Field order is drop order: pages and everything that references Servo go first, then
    // Servo itself (it waits for its processes to exit), then the GL contexts, then the window.
    pub tabs: RefCell<Tabs>,
    pub popup: RefCell<Option<Popup>>,
    pub background: BackgroundHost,
    pub dialogs: RefCell<Dialogs>,
    pub net: Net,
    pub delegate: Rc<Delegate>,

    pub settings: RefCell<Settings>,
    pub history: RefCell<History>,
    pub suggestions: RefCell<Vec<Suggestion>>,
    pub paths: Paths,
    pub monitor: Monitor,
    pub timers: RefCell<Timers>,
    pub waker: Waker,
    pub egui_ctx: egui::Context,

    pub facts: Cell<FrameFacts>,
    pub dark: Cell<bool>,
    /// The active page has a new frame (or a new size) that must be painted into the tab context.
    pub needs_paint: Cell<bool>,
    pub page_cursor: Cell<CursorIcon>,
    pub page_fullscreen: Cell<bool>,
    fullscreen_before_page: Cell<bool>,
    pub tooltip: RefCell<Option<ActiveTooltip>>,
    pub ime: Cell<Option<EmbedderControlId>>,
    webview_of_tab: RefCell<HashMap<u64, WebViewId>>,
    pending: RefCell<Vec<NetEffect>>,
    last_ext_tabs: RefCell<Vec<friebrogz_tabs::TabEntry>>,
    history_dirty: Cell<bool>,
    geometry: Cell<Option<WindowGeometry>>,
    last_title: RefCell<String>,
    views: RefCell<StaticViews>,
    views_stale: Cell<bool>,
    pub exit_requested: Cell<bool>,

    pub servo: Servo,
    pub tab_context: Rc<OffscreenRenderingContext>,
    pub window_context: Rc<WindowRenderingContext>,
    pub window: Rc<Window>,
}

impl Shell {
    pub fn new(init: ShellInit, native: NativeWindow, servo: Servo, egui_ctx: egui::Context, waker: Waker) -> Rc<Shell> {
        let now = Instant::now();
        let NativeWindow { window, window_context, tab_context } = native;
        let shell = Rc::new_cyclic(|weak| Shell {
            tabs: RefCell::new(init.tabs),
            background: BackgroundHost::default(),
            last_ext_tabs: RefCell::new(Vec::new()),
            popup: RefCell::new(None),
            dialogs: RefCell::new(Dialogs::new()),
            net: init.net,
            delegate: Rc::new(Delegate::new(weak.clone())),
            settings: RefCell::new(init.settings),
            history: RefCell::new(init.history),
            suggestions: RefCell::new(Vec::new()),
            paths: init.paths,
            monitor: init.monitor,
            timers: RefCell::new(Timers::new(now)),
            waker,
            egui_ctx,
            facts: Cell::new(FrameFacts::default()),
            dark: Cell::new(false),
            needs_paint: Cell::new(true),
            page_cursor: Cell::new(CursorIcon::Default),
            page_fullscreen: Cell::new(false),
            fullscreen_before_page: Cell::new(false),
            tooltip: RefCell::new(None),
            ime: Cell::new(None),
            webview_of_tab: RefCell::new(HashMap::new()),
            pending: RefCell::new(Vec::new()),
            history_dirty: Cell::new(false),
            geometry: Cell::new(init.saved_window),
            last_title: RefCell::new(String::new()),
            views: RefCell::new(StaticViews {
                adblock: AdblockView { rule_count: 0, updating: false, last_update_secs: None, last_error: None },
                lists: Vec::new(),
                extensions: Vec::new(),
                for_tab: None,
                built: None,
            }),
            views_stale: Cell::new(true),
            exit_requested: Cell::new(false),
            servo,
            tab_context,
            window_context,
            window,
        });
        shell.servo.set_delegate(shell.delegate.clone());
        shell.dark.set(shell.resolve_dark());
        shell
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn hidpi(&self) -> Scale<f32, DeviceIndependentPixel, DevicePixel> {
        Scale::new(self.window.scale_factor() as f32)
    }

    pub fn lang(&self) -> Lang {
        match self.settings.borrow().resolved_language() {
            friebrogz_core::settings::Language::Ru => Lang::Ru,
            _ => Lang::En,
        }
    }

    // ----- theme -----

    fn resolve_dark(&self) -> bool {
        match self.settings.borrow().ui.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => self.window.theme() == Some(winit::window::Theme::Dark),
        }
    }

    pub fn servo_theme(&self) -> servo::Theme {
        if self.dark.get() { servo::Theme::Dark } else { servo::Theme::Light }
    }

    /// Re-resolves light/dark and tells every live page when it changed.
    pub fn refresh_theme(&self) {
        let dark = self.resolve_dark();
        if dark == self.dark.replace(dark) {
            return;
        }
        let theme = self.servo_theme();
        for webview in self.tabs.borrow().live_webviews() {
            webview.notify_theme_change(theme);
        }
        if let Some(popup) = self.popup.borrow().as_ref() {
            popup.webview.notify_theme_change(theme);
        }
        self.request_redraw();
    }

    pub fn hidpi_changed(&self) {
        let scale = self.hidpi();
        for webview in self.tabs.borrow().live_webviews() {
            webview.set_hidpi_scale_factor(scale);
        }
        if let Some(popup) = self.popup.borrow().as_ref() {
            popup.webview.set_hidpi_scale_factor(scale);
        }
        self.needs_paint.set(true);
    }

    // ----- views -----

    pub fn mark_views_stale(&self) {
        self.views_stale.set(true);
    }

    /// Adblock status, filter lists and extensions, rebuilt when stale, when the active tab
    /// changed, or every couple of seconds (update age, badges).
    pub fn static_views(&self, active_tab: Option<u64>) -> Ref<'_, StaticViews> {
        let stale = {
            let views = self.views.borrow();
            self.views_stale.get() ||
                views.for_tab != active_tab ||
                views.built.is_none_or(|at| at.elapsed() > VIEWS_MAX_AGE)
        };
        if stale {
            let mut views = self.views.borrow_mut();
            views.adblock = self.net.adblock_view();
            views.lists = self.net.filter_lists();
            views.extensions = self.net.extensions_view(&self.egui_ctx, active_tab);
            views.for_tab = active_tab;
            views.built = Some(Instant::now());
            self.views_stale.set(false);
        }
        self.views.borrow()
    }

    // ----- window state -----

    pub fn note_geometry(&self) {
        let Some(mut now) = window::geometry_of(&self.window) else { return };
        if now.maximized &&
            let Some(previous) = self.geometry.get()
        {
            // Keep the restored size for when the user un-maximizes.
            now = WindowGeometry { maximized: true, ..previous };
        }
        if self.geometry.replace(Some(now)) != Some(now) {
            self.timers.borrow_mut().session_changed(Instant::now());
        }
    }

    pub fn update_title(&self) {
        let title = {
            let tabs = self.tabs.borrow();
            match tabs.active_tab().and_then(|id| tabs.tab_title(id)).filter(|t| !t.is_empty()) {
                Some(title) => format!("{title} - {}", window::TITLE),
                None => window::TITLE.to_owned(),
            }
        };
        let mut last = self.last_title.borrow_mut();
        if *last != title {
            self.window.set_title(&title);
            *last = title;
        }
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.tabs.borrow_mut().set_window_focused(focused);
    }

    pub fn toggle_window_fullscreen(&self) {
        let next = if self.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
        self.window.set_fullscreen(next);
    }

    pub fn exit_page_fullscreen(&self) {
        if let Some(webview) = self.tabs.borrow().active_webview() {
            webview.exit_fullscreen();
        }
    }

    // ----- tab operations -----

    /// Call after anything that can change the active tab.
    pub fn after_tab_change(&self) {
        self.needs_paint.set(true);
        self.page_cursor.set(CursorIcon::Default);
        *self.tooltip.borrow_mut() = None;
        self.set_window_focused(self.window.has_focus());
        self.update_title();
        self.request_redraw();
    }

    pub fn navigate(&self, url: Url) {
        self.close_popup();
        self.tabs.borrow_mut().navigate(self, url);
        self.after_tab_change();
    }

    pub fn open_tab(&self, url: Option<Url>, activate: bool) {
        self.tabs.borrow_mut().open(self, url, activate);
        self.after_tab_change();
    }

    pub fn active_webview(&self) -> Option<WebView> {
        self.tabs.borrow().active_webview()
    }

    pub fn focus_content(&self) {
        if let Some(webview) = self.active_webview() {
            webview.set_focused(true);
        }
    }

    fn is_popup(&self, id: WebViewId) -> bool {
        self.popup.borrow().as_ref().is_some_and(|p| p.webview.id() == id)
    }

    /// The open extension popup's WebView, if any.
    pub fn popup_webview(&self) -> Option<WebView> {
        self.popup.borrow().as_ref().map(|popup| popup.webview.clone())
    }

    // ----- extension popup -----

    pub fn open_popup(&self, ext_id: String, anchor: Rect) {
        self.close_popup();
        let Some(url) = self.net.popup_url(&ext_id) else {
            // A toolbar button without a popup: the click goes to the extension's background.
            let tab = self.tabs.borrow().active_tab();
            if !self.net.action_clicked(&ext_id, tab) {
                log::warn!("extension {ext_id} has no popup and does not listen for action clicks");
            }
            self.request_redraw();
            return;
        };
        self.net.popup_opened(&ext_id);
        let popup = Popup::open(self, ext_id, url, anchor);
        *self.popup.borrow_mut() = Some(popup);
        self.request_redraw();
    }

    pub fn close_popup(&self) {
        let popup = self.popup.borrow_mut().take();
        if let Some(popup) = popup {
            self.dialogs.borrow_mut().remove_webview(popup.webview.id());
            self.net.popup_closed(&popup.ext_id);
            self.request_redraw();
        }
    }

    // ----- queued work -----

    pub fn queue_effects(&self, effects: Vec<NetEffect>) {
        if !effects.is_empty() {
            self.pending.borrow_mut().extend(effects);
        }
    }

    /// Runs the work callbacks queued during the last spin. Call right after it.
    pub fn apply_pending(&self) {
        let effects = std::mem::take(&mut *self.pending.borrow_mut());
        for effect in effects {
            match effect {
                NetEffect::OpenTab { url, active } => self.open_tab(Some(url), active),
                NetEffect::UpdateActiveTab { url } => {
                    self.tabs.borrow_mut().navigate(self, url);
                    self.after_tab_change();
                },
                NetEffect::ClosePopup => self.close_popup(),
                NetEffect::RefreshUi => {
                    self.mark_views_stale();
                    self.request_redraw();
                },
                NetEffect::CloseTab(tab) => {
                    self.tabs.borrow_mut().close(self, tab);
                    self.after_tab_change();
                },
                NetEffect::EvalInTab { tab, script } => {
                    let webview = self.tabs.borrow().webview(tab);
                    match webview {
                        Some(webview) => webview.evaluate_javascript(script, |result| {
                            if let Err(err) = result {
                                log::debug!("injected script: {err:?}");
                            }
                        }),
                        None => log::debug!("tab {tab} has no page to inject into"),
                    }
                },
            }
        }
        let requests = self.dialogs.borrow_mut().take_requests();
        for request in requests {
            match request {
                DialogRequest::OpenInNewTab(url) => self.open_tab(Some(url), true),
            }
        }
        if self.tabs.borrow_mut().take_dirty() {
            self.timers.borrow_mut().session_changed(Instant::now());
        }
    }

    // ----- engine events -----

    fn tab_of(&self, webview: &WebView) -> Option<u64> {
        self.tabs.borrow().tab_of(webview.id())
    }

    pub fn on_url_changed(&self, webview: WebView, url: Url) {
        let Some(tab) = self.tab_of(&webview) else { return };
        self.tabs.borrow_mut().on_url_changed(tab, &url);
        self.dialogs.borrow_mut().set_page_url(webview.id(), &url);
        self.request_redraw();
    }

    pub fn on_title_changed(&self, webview: WebView, title: Option<String>) {
        let Some(tab) = self.tab_of(&webview) else { return };
        crate::smoke::on_title(self.tabs.borrow().active_tab() == Some(tab), title.as_deref());
        if let (Some(title), Some(url)) = (title.as_deref(), webview.url()) &&
            matches!(url.scheme(), "http" | "https")
        {
            self.history.borrow_mut().set_title(url.as_str(), title);
            self.history_dirty.set(true);
        }
        self.tabs.borrow_mut().on_title_changed(tab, title);
        self.update_title();
        self.request_redraw();
    }

    pub fn on_load_status(&self, webview: WebView, status: LoadStatus) {
        log::debug!("tab {:?} load status {status:?}", self.tab_of(&webview));
        let Some(tab) = self.tab_of(&webview) else { return };
        self.tabs.borrow_mut().on_load_status(tab, status);
        if status == LoadStatus::Complete &&
            let Some(url) = webview.url() &&
            matches!(url.scheme(), "http" | "https")
        {
            let title = webview.page_title().unwrap_or_default();
            self.history.borrow_mut().record_visit(url.as_str(), &title, now_unix());
            self.history_dirty.set(true);
        }
        self.request_redraw();
    }

    pub fn on_history_changed(&self, webview: WebView, entries: Vec<Url>, current: usize) {
        if let Some(tab) = self.tab_of(&webview) {
            self.tabs.borrow_mut().on_history_changed(tab, &entries, current);
            self.request_redraw();
        }
    }

    pub fn on_status_text(&self, webview: WebView, text: Option<String>) {
        if let Some(tab) = self.tab_of(&webview) {
            self.tabs.borrow_mut().on_status_text(tab, text);
            self.request_redraw();
        }
    }

    pub fn on_favicon(&self, webview: WebView) {
        let Some(tab) = self.tab_of(&webview) else { return };
        if let Some(image) = webview.favicon() {
            self.tabs.borrow_mut().on_favicon(tab, &self.egui_ctx, &image);
            self.request_redraw();
        }
    }

    pub fn on_media_event(&self, webview: WebView, event: MediaSessionEvent) {
        let MediaSessionEvent::PlaybackStateChange(state) = event else { return };
        if let Some(tab) = self.tab_of(&webview) {
            let audible = matches!(state, MediaSessionPlaybackState::Playing);
            self.tabs.borrow_mut().on_audible(tab, audible);
            self.request_redraw();
        }
    }

    pub fn on_crashed(&self, webview: WebView, reason: String) {
        if let Some(ext) = self.background.ext_of(webview.id()) {
            log::error!("background of {ext} crashed: {reason}");
            self.background.stop(&ext);
            self.net.background_stopped(&ext, true);
            return;
        }
        if self.is_popup(webview.id()) {
            self.close_popup();
            return;
        }
        let Some(tab) = self.tab_of(&webview) else { return };
        log::error!("tab {tab} crashed: {reason}");
        let mut tabs = self.tabs.borrow_mut();
        tabs.on_crashed(tab, reason);
        tabs.flush_released(self);
        drop(tabs);
        self.request_redraw();
    }

    pub fn on_closed(&self, webview: WebView) {
        if let Some(ext) = self.background.ext_of(webview.id()) {
            self.background.stop(&ext);
            self.net.background_stopped(&ext, false);
            return;
        }
        if self.is_popup(webview.id()) {
            self.close_popup();
            return;
        }
        if let Some(tab) = self.tab_of(&webview) {
            self.tabs.borrow_mut().on_closed(self, tab);
            self.after_tab_change();
        }
    }

    pub fn on_new_frame_ready(&self, webview: WebView) {
        if self.background.ext_of(webview.id()).is_some() {
            return;
        }
        if let Some(popup) = self.popup.borrow().as_ref() &&
            popup.webview.id() == webview.id()
        {
            popup.needs_paint.set(true);
        } else {
            self.needs_paint.set(true);
        }
        self.request_redraw();
    }

    pub fn on_cursor_changed(&self, webview: WebView, cursor: servo::Cursor) {
        if self.tabs.borrow().active_webview().is_some_and(|active| active.id() == webview.id()) {
            self.page_cursor.set(crate::input::egui_cursor(cursor));
            self.request_redraw();
        }
    }

    pub fn on_fullscreen_changed(&self, webview: WebView, fullscreen: bool) {
        if !self.tabs.borrow().active_webview().is_some_and(|active| active.id() == webview.id()) {
            return;
        }
        if fullscreen {
            if !self.page_fullscreen.get() {
                self.fullscreen_before_page.set(self.window.fullscreen().is_some());
            }
            self.window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else if !self.fullscreen_before_page.get() {
            self.window.set_fullscreen(None);
        }
        self.page_fullscreen.set(fullscreen);
        self.needs_paint.set(true);
        self.request_redraw();
    }

    pub fn on_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        let opener = self.tab_of(&parent);
        if self.is_popup(parent.id()) {
            self.close_popup();
        }
        let next_id = self.tabs.borrow().next_tab_id();
        let webview = request
            .builder(self.tab_context.clone())
            .hidpi_scale_factor(self.hidpi())
            .delegate(self.delegate.clone())
            .user_content_manager(self.net.tab_content(&self.servo, next_id))
            .build();
        webview.notify_theme_change(self.servo_theme());
        let webview_id = webview.id();
        let tab = self.tabs.borrow_mut().adopt(webview, opener);
        if tab != next_id {
            log::warn!("adopted tab got id {tab}, expected {next_id}: its content scripts are not attached");
        }
        self.webview_of_tab.borrow_mut().insert(tab, webview_id);
        self.after_tab_change();
    }

    pub fn on_permission(&self, webview: WebView, request: PermissionRequest) {
        self.dialogs.borrow_mut().permission(webview.id(), request);
        self.request_redraw();
    }

    pub fn on_authentication(&self, webview: WebView, request: AuthenticationRequest) {
        self.dialogs.borrow_mut().authentication(webview.id(), request);
        self.request_redraw();
    }

    pub fn on_bluetooth(&self, webview: WebView, request: BluetoothDeviceSelectionRequest) {
        self.dialogs.borrow_mut().bluetooth_device(webview.id(), request);
        self.request_redraw();
    }

    pub fn on_show_control(&self, webview: WebView, control: EmbedderControl) {
        let id = control.id();
        match control {
            EmbedderControl::InputMethod(method) => self.show_ime(id, method),
            EmbedderControl::Tooltip(tooltip) => self.show_tooltip(webview.id(), &tooltip),
            other => {
                let waker = self.waker.clone();
                let wake = Box::new(move || waker.send(UserEvent::Repaint(Duration::ZERO)));
                self.dialogs.borrow_mut().show_control(webview.id(), other, &self.window, wake);
            },
        }
        self.request_redraw();
    }

    pub fn on_hide_control(&self, webview: WebView, id: EmbedderControlId) {
        let tooltip_matches = self.tooltip.borrow().as_ref().is_some_and(|t| t.id == id);
        if tooltip_matches {
            *self.tooltip.borrow_mut() = None;
        }
        if self.ime.get() == Some(id) {
            self.ime.set(None);
            self.window.set_ime_allowed(false);
        }
        self.dialogs.borrow_mut().hide_control(webview.id(), id);
        self.request_redraw();
    }

    fn show_ime(&self, id: EmbedderControlId, method: InputMethodControl) {
        self.ime.set(Some(id));
        let area = method.position().to_f32();
        let (left, top) = self.facts.get().content_origin_px();
        self.window.set_ime_allowed(true);
        self.window.set_ime_cursor_area(
            PhysicalPosition::new(area.min.x + left, area.min.y + top),
            PhysicalSize::new(area.width(), area.height()),
        );
    }

    fn show_tooltip(&self, webview: WebViewId, control: &TooltipControl) {
        *self.tooltip.borrow_mut() =
            Some(ActiveTooltip { id: control.id, webview, text: control.text.clone(), shown_at: Instant::now() });
    }

    /// The tooltip text once its delay has passed.
    pub fn visible_tooltip(&self) -> Option<String> {
        let tooltip = self.tooltip.borrow();
        let tooltip = tooltip.as_ref()?;
        (tooltip.shown_at.elapsed() >= TOOLTIP_DELAY).then(|| tooltip.text.clone())
    }

    /// When a pending tooltip becomes visible.
    pub fn tooltip_deadline(&self) -> Option<Instant> {
        let tooltip = self.tooltip.borrow();
        let tooltip = tooltip.as_ref()?;
        let due = tooltip.shown_at + TOOLTIP_DELAY;
        (due > Instant::now()).then_some(due)
    }

    /// The pointer moved: a tooltip that has not shown yet starts its delay again.
    pub fn restart_tooltip_delay(&self) {
        if let Some(tooltip) = self.tooltip.borrow_mut().as_mut() &&
            tooltip.shown_at.elapsed() < TOOLTIP_DELAY
        {
            tooltip.shown_at = Instant::now();
        }
    }

    pub fn dismiss_tooltip_of(&self, webview: WebViewId) {
        let mut tooltip = self.tooltip.borrow_mut();
        if tooltip.as_ref().is_some_and(|t| t.webview == webview) {
            *tooltip = None;
        }
    }

    pub fn on_load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        let ctx = self.load_ctx(webview.id());
        let effects = self.net.handle_load(&ctx, load);
        self.queue_effects(effects);
    }

    fn load_ctx(&self, webview: WebViewId) -> LoadCtx {
        let tabs = self.tabs.borrow();
        let tab_ctx = |id: u64| TabCtx {
            id,
            url: tabs.tab_url(id).unwrap_or_default(),
            title: tabs.tab_title(id).unwrap_or_default(),
        };
        let view = if let Some(popup) = self.popup.borrow().as_ref().filter(|p| p.webview.id() == webview) {
            View::Popup(popup.ext_id.clone())
        } else if let Some(ext) = self.background.ext_of(webview) {
            View::Background(ext)
        } else {
            View::Tab
        };
        LoadCtx { tab: tabs.tab_of(webview).map(tab_ctx), active_tab: tabs.active_tab().map(tab_ctx), view }
    }

    /// Extension work that follows every engine spin: the tab list, due alarms, background
    /// starts and stops, and deliveries for the pages that wait for them.
    pub fn drive_extensions(&self) {
        let entries = self.tabs.borrow().entries();
        if *self.last_ext_tabs.borrow() != entries {
            let list = entries
                .iter()
                .map(|t| ExtTab {
                    id: t.id,
                    url: t.url.clone(),
                    title: t.title.clone(),
                    active: t.active,
                    pinned: t.pinned,
                    audible: t.audible,
                    loaded: t.loaded,
                    loading: t.loading,
                })
                .collect();
            self.net.sync_tabs(list);
            *self.last_ext_tabs.borrow_mut() = entries;
        }
        self.net.fire_alarms();
        for command in self.net.background_commands(Instant::now()) {
            match command {
                BgCommand::Start { ext_id, url } => self.background.start(self, &ext_id, url),
                BgCommand::Stop { ext_id } => {
                    self.background.stop(&ext_id);
                },
            }
        }
        self.net.pump();
    }

    // ----- periodic work -----

    pub fn enforce_memory_policy(&self) {
        let (policy, pressure) = {
            let settings = self.settings.borrow();
            let policy = Policy {
                max_live_tabs: settings.memory.max_live_tabs as usize,
                unload_after: Duration::from_secs(settings.memory.unload_after_secs),
            };
            let pressure =
                if settings.memory.unload_on_pressure { self.monitor.latest().pressure } else { Pressure::Normal };
            (policy, pressure)
        };
        let unloaded = self.tabs.borrow_mut().enforce_policy(self, &policy, pressure, Instant::now());
        if !unloaded.is_empty() {
            log::info!("unloaded {} tab(s) ({pressure:?})", unloaded.len());
            memory::trim();
            self.timers.borrow_mut().trim_later(Instant::now());
            self.request_redraw();
        }
        self.timers.borrow_mut().policy_ran(Instant::now());
    }

    pub fn save_session(&self) {
        let mut session: Session = self.tabs.borrow().to_session();
        session.window = self.geometry.get();
        if let Err(err) = session.save(&self.paths.session_file()) {
            log::warn!("cannot save the session: {err}");
        }
    }

    pub fn save_history(&self) {
        if self.history_dirty.replace(false) &&
            let Err(err) = self.history.borrow().save(&self.paths.history_file())
        {
            log::warn!("cannot save the history: {err}");
            self.history_dirty.set(true);
        }
    }

    pub fn save_settings(&self) {
        if let Err(err) = self.settings.borrow().save(&self.paths.settings_file()) {
            log::warn!("cannot save the settings: {err}");
        }
    }

    pub fn clear_history(&self) {
        self.history.borrow_mut().clear();
        self.history_dirty.set(true);
        self.suggestions.borrow_mut().clear();
        self.save_history();
    }

    /// Saves everything and releases every page, so dropping the shell can stop Servo.
    pub fn shutdown(&self) {
        self.close_popup();
        self.background.clear();
        self.note_geometry();
        self.save_session();
        self.history_dirty.set(true);
        self.save_history();
        self.save_settings();
        self.net.flush();
        self.servo.network_manager().store_http_cache_to_disk();
        *self.tabs.borrow_mut() = Tabs::from_session(Session::default());
        *self.dialogs.borrow_mut() = Dialogs::new();
        self.webview_of_tab.borrow_mut().clear();
    }
}

impl WebViewHost for Shell {
    fn create_webview(&self, tab_id: u64, url: Url) -> WebView {
        let webview = WebViewBuilder::new(&self.servo, self.tab_context.clone())
            .url(url)
            .hidpi_scale_factor(self.hidpi())
            .delegate(self.delegate.clone())
            .user_content_manager(self.net.tab_content(&self.servo, tab_id))
            .build();
        webview.notify_theme_change(self.servo_theme());
        self.webview_of_tab.borrow_mut().insert(tab_id, webview.id());
        self.needs_paint.set(true);
        webview
    }

    fn webview_released(&self, tab_id: u64) {
        if let Some(id) = self.webview_of_tab.borrow_mut().remove(&tab_id) {
            self.dialogs.borrow_mut().remove_webview(id);
            self.dismiss_tooltip_of(id);
        }
        self.net.release_tab(tab_id);
    }
}
