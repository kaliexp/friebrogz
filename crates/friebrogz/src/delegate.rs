//! The one object Servo talks to. It forwards every callback to the `Shell`; it holds only a weak
//! reference so Servo, the WebViews and the shell do not keep each other alive.

use std::rc::Weak;

use servo::{
    AuthenticationRequest, BluetoothDeviceSelectionRequest, ConsoleLogLevel, CreateNewWebViewRequest, Cursor,
    EmbedderControl, EmbedderControlId, LoadStatus, MediaSessionEvent, PermissionRequest, ServoDelegate, ServoError,
    WebResourceLoad, WebView, WebViewDelegate,
};
use url::Url;

use crate::shell::Shell;

pub struct Delegate {
    shell: Weak<Shell>,
}

impl Delegate {
    pub fn new(shell: Weak<Shell>) -> Delegate {
        Delegate { shell }
    }

    fn with(&self, f: impl FnOnce(&Shell)) {
        if let Some(shell) = self.shell.upgrade() {
            f(&shell);
        }
    }
}

impl WebViewDelegate for Delegate {
    fn notify_url_changed(&self, webview: WebView, url: Url) {
        self.with(|s| s.on_url_changed(webview, url));
    }

    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        self.with(|s| s.on_title_changed(webview, title));
    }

    fn notify_status_text_changed(&self, webview: WebView, status: Option<String>) {
        self.with(|s| s.on_status_text(webview, status));
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        self.with(|s| s.on_load_status(webview, status));
    }

    fn notify_cursor_changed(&self, webview: WebView, cursor: Cursor) {
        self.with(|s| s.on_cursor_changed(webview, cursor));
    }

    fn notify_favicon_changed(&self, webview: WebView) {
        self.with(|s| s.on_favicon(webview));
    }

    fn notify_new_frame_ready(&self, webview: WebView) {
        self.with(|s| s.on_new_frame_ready(webview));
    }

    fn notify_history_changed(&self, webview: WebView, entries: Vec<Url>, current: usize) {
        self.with(|s| s.on_history_changed(webview, entries, current));
    }

    fn notify_closed(&self, webview: WebView) {
        self.with(|s| s.on_closed(webview));
    }

    fn notify_crashed(&self, webview: WebView, reason: String, _backtrace: Option<String>) {
        self.with(|s| s.on_crashed(webview, reason));
    }

    fn notify_media_session_event(&self, webview: WebView, event: MediaSessionEvent) {
        self.with(|s| s.on_media_event(webview, event));
    }

    fn notify_fullscreen_state_changed(&self, webview: WebView, fullscreen: bool) {
        self.with(|s| s.on_fullscreen_changed(webview, fullscreen));
    }

    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        self.with(|s| s.on_create_new(parent, request));
    }

    fn request_permission(&self, webview: WebView, request: PermissionRequest) {
        self.with(|s| s.on_permission(webview, request));
    }

    fn request_authentication(&self, webview: WebView, request: AuthenticationRequest) {
        self.with(|s| s.on_authentication(webview, request));
    }

    fn show_bluetooth_device_dialog(&self, webview: WebView, request: BluetoothDeviceSelectionRequest) {
        self.with(|s| s.on_bluetooth(webview, request));
    }

    fn show_embedder_control(&self, webview: WebView, control: EmbedderControl) {
        self.with(|s| s.on_show_control(webview, control));
    }

    fn hide_embedder_control(&self, webview: WebView, id: EmbedderControlId) {
        self.with(|s| s.on_hide_control(webview, id));
    }

    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        self.with(|s| s.on_load_web_resource(webview, load));
    }

    fn show_console_message(&self, _webview: WebView, level: ConsoleLogLevel, message: String) {
        log::log!(target: "console", level.into(), "{message}");
    }
}

impl ServoDelegate for Delegate {
    fn notify_error(&self, error: ServoError) {
        log::error!("Servo error: {error:?}");
    }

    fn load_web_resource(&self, load: WebResourceLoad) {
        self.with(|s| s.net.handle_detached_load(load));
    }

    fn show_console_message(&self, level: ConsoleLogLevel, message: String) {
        log::log!(target: "console", level.into(), "{message}");
    }
}
