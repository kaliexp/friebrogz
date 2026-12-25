# Friebrogz app-layer contract

> **Status.** This file is the design contract from the first parallel build. Its API listings, the
> RPC bridge and the content injection design are still the reference for how the code behaves.
> Its ownership rules ("Owner" columns, "edit only your own crate", the shared target directory
> `/root/browser/target`) belong to that first build and no longer apply. Current rules are in
> `AGENTS.md`; the runtime picture is in `docs/architecture.md`.

This splits the Servo-facing app into four crates so they can be built in parallel. It extends
CONTRACT.md (the bridge, injection and library APIs stay as defined there; read its "Bridge" and
"Content injection" sections). The integration owner resolves mismatches at the join.

| Crate | Owner | Contents |
|---|---|---|
| `crates/friebrogz` (bin) | ShellApp | `main.rs`, window, GL/egui, compositing, input routing, shortcuts, `WebViewDelegate`/`ServoDelegate` impls, extension popup host |
| `crates/friebrogz-tabs` | TabsCrate | tabs, workspaces, essentials, WebView lifecycle, unloading, session |
| `crates/friebrogz-net` | NetCrate | `load_web_resource` gate: RPC bridge, adblock, DNR, per-tab content injection, `chrome-extension://`, filter updates, extensions host data |
| `crates/friebrogz-platform` | PlatformCrate | Servo `Preferences`/`Opts`, allocator config + memory monitor, dialogs (servoshell port, restyled), winit to Servo key mapping |
| `crates/friebrogz-ui` | UiCrate | egui chrome (`Chrome`, `model.rs`, `theme`) |

## Build (all agents)

- Shared target dir: the default `/root/browser/target`. Cargo serializes concurrent builds with a lock; waiting is normal. Do not use a private target dir: Servo's dependency graph would be rebuilt (minutes, ~7 GB).
- Never change the servo feature set. Every servo-using crate has the identical servo-affecting block shown in its Cargo.toml, including `surfman = { workspace = true }` in the Linux block (workspace enables `sm-x11`, the X11 backend servoshell uses; without it `WindowRenderingContext::new` fails on X11/Xvfb).
- **API first:** within your first steps, make your crate compile with the complete public API below. Function bodies may be `todo!()` only until you implement them, and none may remain at the end. Dependent crates compile against this API in parallel.
- Edit only your own crate. If you need something from another crate, message its owner with `write agent://<Owner>` and keep going. Add fields at the end of structs only; never rename.

## friebrogz-tabs

```rust
use friebrogz_core::{session::Session, sysmem::Pressure, tab_policy::Policy};
use friebrogz_ui::{Action, PageView, TabView, WorkspaceView};
use servo::{LoadStatus, WebView, WebViewId};
use url::Url;

/// Implemented by the shell. Creating a WebView attaches the delegate, the tab's rendering
/// context, the HiDPI scale and the tab's UserContentManager (from friebrogz-net).
pub trait WebViewHost {
    fn create_webview(&self, tab_id: u64, url: Url) -> WebView;
    /// The tab's WebView was dropped (unloaded or closed). The host frees per-tab state.
    fn webview_released(&self, tab_id: u64);
}

pub struct Views {
    pub workspaces: Vec<WorkspaceView>,
    pub active_workspace: usize,
    pub essentials: Vec<TabView>,
    pub tabs: Vec<TabView>,            // pinned first
    pub active_tab: Option<u64>,
    pub page: PageView,                // blocked = 0, adblock_on_site = true; the shell fills those two
    pub live_tabs: usize,
    pub total_tabs: usize,
}

pub struct Tabs { /* private */ }
impl Tabs {
    pub fn from_session(session: Session) -> Tabs; // nothing loaded; new ids continue after max_tab_id
    pub fn to_session(&self) -> Session;            // current url/title/history of every tab
    pub fn take_dirty(&mut self) -> bool;          // true once after any change worth saving

    pub fn active_tab(&self) -> Option<u64>;
    pub fn active_webview(&self) -> Option<WebView>;
    pub fn webview(&self, tab: u64) -> Option<WebView>;
    pub fn tab_of(&self, id: WebViewId) -> Option<u64>;
    pub fn tab_url(&self, tab: u64) -> Option<String>;
    pub fn tab_title(&self, tab: u64) -> Option<String>;
    pub fn live_webviews(&self) -> Vec<WebView>;

    /// Load `url` in the active tab (creating its WebView if needed); opens a tab if there is none.
    pub fn navigate(&mut self, host: &dyn WebViewHost, url: Url);
    /// New tab after the active one. `url = None` = blank start page, no WebView.
    pub fn open(&mut self, host: &dyn WebViewHost, url: Option<Url>, activate: bool) -> u64;
    /// Take ownership of a WebView Servo created for `window.open`; inserted after `opener`, activated.
    pub fn adopt(&mut self, webview: WebView, opener: Option<u64>) -> u64;
    /// Shows the tab's WebView and hides the others; reloads an unloaded tab from its URL.
    pub fn activate(&mut self, host: &dyn WebViewHost, tab: u64);
    pub fn close(&mut self, host: &dyn WebViewHost, tab: u64);
    /// Every tab/workspace/essentials/compact-independent `Action` (NewTab, ActivateTab, CloseTab,
    /// DuplicateTab, UnloadTab, SetPinned, SetEssential, MoveTab, MoveTabToWorkspace,
    /// SwitchWorkspace, NewWorkspace, Rename/SetIcon/SetAccent/DeleteWorkspace, Back, Forward,
    /// Reload, ZoomIn/Out/Reset, FreeMemory). Returns false for actions it does not own.
    pub fn handle(&mut self, host: &dyn WebViewHost, action: &Action) -> bool;
    pub fn set_window_focused(&mut self, focused: bool); // forwards system focus to the active WebView

    // Engine events (the shell maps WebViewId -> tab with `tab_of`).
    pub fn on_url_changed(&mut self, tab: u64, url: &Url);
    pub fn on_title_changed(&mut self, tab: u64, title: Option<String>);
    pub fn on_load_status(&mut self, tab: u64, status: LoadStatus);
    pub fn on_history_changed(&mut self, tab: u64, entries: &[Url], current: usize);
    pub fn on_status_text(&mut self, tab: u64, text: Option<String>);
    pub fn on_favicon(&mut self, tab: u64, ctx: &egui::Context, image: &servo::Image);
    pub fn on_audible(&mut self, tab: u64, audible: bool);
    pub fn on_crashed(&mut self, tab: u64, reason: String);   // drops the WebView, marks crashed
    pub fn on_closed(&mut self, host: &dyn WebViewHost, tab: u64); // page called window.close()

    /// Unloads per friebrogz_core::tab_policy; returns the unloaded tab ids.
    pub fn enforce_policy(&mut self, host: &dyn WebViewHost, policy: &Policy, pressure: Pressure, now: std::time::Instant) -> Vec<u64>;
    pub fn views(&self) -> Views;
}
```

Rules: a tab's WebView is the only strong handle (the shell never stores WebView clones), so
dropping it unloads the page. Unloaded tabs keep url/title/favicon texture. Restored back/forward
history is kept in the session record but cannot be pushed into Servo (only the current URL loads).
Essentials are shared across workspaces. Switching workspace activates that workspace's last
active tab (or shows the start page).

## friebrogz-net

```rust
use friebrogz_core::{paths::Paths, settings::Settings};
use friebrogz_ui::{AdblockView, ExtensionView, FilterListView};
use servo::{Servo, UserContentManager, WebResourceLoad, protocol_handler::ProtocolRegistry};
use std::rc::Rc;
use url::Url;

pub struct TabCtx { pub id: u64, pub url: String, pub title: String }
/// Decided by the app from the WebView that sent the request, never from page data.
pub enum View { Tab, Popup(String /*ext id*/), Background(String /*ext id*/) }
pub struct LoadCtx { pub tab: Option<TabCtx>, pub active_tab: Option<TabCtx>, pub view: View }
pub enum NetEffect { OpenTab { url: Url, active: bool }, UpdateActiveTab { url: Url }, ClosePopup, RefreshUi, CloseTab(u64), EvalInTab { tab: u64, script: String } }

pub struct Net { /* private; main thread only */ }
impl Net {
    /// Loads the blocker cache (empty blocker if none) and the extension manager. Starts a filter
    /// update on a worker thread when the cache is missing or older than the update interval.
    /// `wake` is called from that thread when a new engine is ready.
    pub fn new(paths: &Paths, settings: &Settings, wake: Box<dyn Fn() + Send + Sync>) -> Net;
    /// Registers `chrome-extension` (secure, fetchable) backed by the extension manager.
    pub fn protocol_registry(&self) -> ProtocolRegistry;

    pub fn tab_content(&self, servo: &Servo, tab: u64) -> Rc<UserContentManager>;  // created on first use, kept per tab
    pub fn popup_content(&self, servo: &Servo, ext_id: &str) -> Rc<UserContentManager>; // page_shim for the popup
    pub fn release_tab(&self, tab: u64);

    /// WebViewDelegate::load_web_resource. Answers https://friebrogz.internal/* (RPC per CONTRACT.md),
    /// applies extension DNR then the blocker (never blocks main-frame documents; respects global
    /// toggle and site exceptions), counts blocked requests per tab, and on a main-frame http(s)
    /// load recomputes that tab's UserContentManager (cosmetic CSS, scriptlets, generic-hide script,
    /// extension content scripts/CSS). Drops `load` untouched when nothing applies.
    pub fn handle_load(&self, ctx: &LoadCtx, load: WebResourceLoad) -> Vec<NetEffect>;
    /// ServoDelegate::load_web_resource (no WebView, e.g. workers): blocker + DNR only.
    pub fn handle_detached_load(&self, load: WebResourceLoad);

    pub fn poll(&self) -> bool; // swap in a finished filter update; true if the UI should refresh
    pub fn blocked_count(&self, tab: u64) -> u32;
    pub fn adblock_on(&self, page_url: &str) -> bool;
    pub fn apply_settings(&self, settings: &Settings); // toggles, lists, exceptions, ui language
    pub fn update_filter_lists(&self, settings: &Settings);
    pub fn adblock_view(&self) -> AdblockView;
    pub fn filter_lists(&self) -> Vec<FilterListView>;

    pub fn extensions_view(&self, ctx: &egui::Context, active_tab: Option<u64>) -> Vec<ExtensionView>; // icon textures cached
    pub fn popup_url(&self, ext_id: &str) -> Option<Url>;

    // Background contexts (CONTRACT.md "Background contexts and messaging"); `Net::new` runs `startup()`.
    pub fn background_content(&self, servo: &Servo, ext_id: &str) -> Rc<UserContentManager>; // page shim + worker globals
    pub fn background_url(&self, ext_id: &str) -> Option<Url>;
    pub fn background_commands(&self, now: Instant) -> Vec<BgCommand>; // Start { ext_id, url } | Stop { ext_id }; call every tick
    pub fn background_stopped(&self, ext_id: &str, crashed: bool);     // the WebView died on its own
    pub fn active_backgrounds(&self) -> Vec<String>;
    pub fn sync_tabs(&self, tabs: Vec<TabEntry>);                      // `Tabs::entries()` mapped; diffs become tabs.on* events
    pub fn popup_opened(&self, ext_id: &str); pub fn popup_closed(&self, ext_id: &str);
    pub fn action_clicked(&self, ext_id: &str, tab: Option<u64>) -> bool; // toolbar button without popup
    pub fn fire_alarms(&self) -> bool;
    pub fn pump(&self);                                                // answer held `runtime.poll` requests
    pub fn next_wake(&self, now: Instant) -> Option<Instant>;          // earliest of idle stop, alarm, poll keep-alive
    pub fn install_file(&self, path: &std::path::Path) -> Result<String, String>;
    pub fn install_unpacked(&self, dir: &std::path::Path) -> Result<String, String>;
    pub fn set_extension_enabled(&self, id: &str, enabled: bool) -> Result<(), String>;
    pub fn remove_extension(&self, id: &str) -> Result<(), String>;
    pub fn flush(&self); // extension storage; call on a timer and at exit
}
```

The RPC host is `friebrogz.internal` (CONTRACT.md says `ferrum.internal`: same contract, renamed).
Blocking = `load.intercept(WebResourceResponse::new(url)).cancel()`. Data-URL redirects =
intercepted 200 with the decoded body and content-type. URL redirects/upgrades (DNR) = intercepted
302 with `Location` (verify at integration that Servo follows it).

## friebrogz-platform

```rust
pub mod config {
    /// Servo prefs tuned for memory: session_history_max_length 5, disk HTTP cache in
    /// paths.http_cache_dir() (in-memory cache weight lowered), layout_threads/thread pools sized to
    /// min(cores, 4), JIT per settings.javascript_jit, embedder_name "Friebrogz", user agent with
    /// "Friebrogz/<version>" appended, language from settings.
    pub fn servo_preferences(settings: &Settings, paths: &Paths) -> servo::Preferences;
    /// multiprocess per settings.process_mode; sandbox per FRIEBROGZ_SANDBOX (`1` on, `0` off,
    /// unset = platform default: Linux x86_64 on when `sandbox::probe()` passes, else off with a
    /// warning; macOS x86_64 off (unverified); macOS arm64 and Windows none; multiprocess only);
    /// config_dir = paths.servo_dir(); hard_fail false.
    pub fn servo_opts(settings: &Settings, paths: &Paths) -> servo::Opts;
}
pub mod sandbox {
    /// Linux x86_64: forks a child that enters Servo's gaol sandbox (vendor/gaol) and runs the
    /// first syscalls of a content process. Cached; call in the browser process only. Err = reason.
    pub fn probe() -> Result<(), String>;
}
pub mod memory {
    /// First call in main() (browser and content processes): jemalloc background_thread on,
    /// dirty/muzzy decay short, via mallctl. No-op on Windows.
    pub fn configure_allocator();
    /// Return freed pages to the OS now (jemalloc arena purge; Windows: HeapCompact on the process heap).
    pub fn trim();
    pub struct MemorySample { pub footprint: Option<u64>, pub system: Option<friebrogz_core::sysmem::SystemMemory>, pub pressure: friebrogz_core::sysmem::Pressure }
    /// Samples every `interval` on a thread (process_tree_footprint of this pid + system memory);
    /// calls `wake` when pressure changes or footprint moves by > 5 %.
    pub struct Monitor { /* private */ }
    impl Monitor {
        pub fn start(interval: std::time::Duration, wake: Box<dyn Fn() + Send>) -> Monitor;
        pub fn latest(&self) -> MemorySample;
    }
}
pub mod keys {
    pub const CMD_OR_CONTROL: keyboard_types::Modifiers;
    pub const CMD_OR_ALT: keyboard_types::Modifiers;
    pub fn keyboard_event_from_winit(event: &winit::event::KeyEvent, mods: winit::keyboard::ModifiersState) -> servo::KeyboardEvent;
    pub fn modifiers_from_winit(mods: winit::keyboard::ModifiersState) -> keyboard_types::Modifiers;
}
pub mod dialogs {
    /// Port of servoshell desktop/dialog.rs (MPL-2.0, keep the header), restyled with
    /// friebrogz_ui::theme and translated (friebrogz_ui::Lang).
    pub struct Dialogs { /* per-WebView stacks */ }
    impl Dialogs {
        pub fn new() -> Dialogs;
        pub fn show_control(&mut self, webview: servo::WebViewId, control: servo::EmbedderControl, window: &winit::window::Window, wake: Box<dyn Fn() + Send + Sync>);
        pub fn hide_control(&mut self, webview: servo::WebViewId, id: servo::EmbedderControlId);
        pub fn permission(&mut self, webview: servo::WebViewId, request: servo::PermissionRequest);
        pub fn authentication(&mut self, webview: servo::WebViewId, request: servo::AuthenticationRequest);
        pub fn remove_webview(&mut self, webview: servo::WebViewId);
        pub fn has_dialog(&self, webview: servo::WebViewId) -> bool; // blocks page mouse input
        /// Draws the active WebView's dialogs over `content_rect`; returns true while any is open.
        pub fn show(&mut self, ctx: &egui::Context, lang: friebrogz_ui::Lang, active: Option<servo::WebViewId>, content_rect: egui::Rect) -> bool;
        /// Context-menu actions that need the browser (open link in new tab).
        pub fn take_requests(&mut self) -> Vec<DialogRequest>;
    }
    pub enum DialogRequest { OpenInNewTab(url::Url) }
}
```

`EmbedderControl::InputMethod` and `Tooltip` are not dialogs: the shell handles IME and tooltips itself.

## friebrogz-ui theme (published by UiCrate for dialogs and the shell)

```rust
pub mod theme {
    #[derive(Clone, Copy, Debug)]
    pub struct Palette { pub body: Color32, pub body_raised: Color32, pub recess: Color32, pub text: Color32,
        pub text_dim: Color32, pub ember: Color32, pub flame: Color32, pub hot: Color32,
        pub neon_violet: Color32, pub neon_cyan: Color32, pub danger: Color32 }
    pub fn palette(dark: bool) -> Palette;
    pub fn paint_glow(painter: &egui::Painter, rect: Rect, radius: f32, color: Color32, intensity: f32);
    pub fn panel_frame(p: &Palette) -> egui::Frame;      // menus, dialogs, popovers
    pub fn fryer_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response;
}
```

## Verify at integration

1. Intercepted 302 redirects followed by Servo (DNR redirect/upgrade).
2. Popup WebView in a second `OffscreenRenderingContext` from the same `WindowRenderingContext`.
3. UserContentManager update in `load_web_resource` applies to the document being fetched.
4. Content processes start from our binary (`--content-process <token>`); the sandbox default is decided in `servo_opts` (probe on Linux x86_64, see `FRIEBROGZ_SANDBOX`).
5. jemalloc mallctl settings take effect (stats readout).
