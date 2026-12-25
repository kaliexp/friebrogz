//! The interface between the app and the UI: a read-only snapshot the app builds every frame
//! (`Frame`), and the user intents the UI hands back (`Action`). The UI never talks to the
//! engine; the app never draws chrome.

use egui::{Rect, TextureId};
pub use friebrogz_core::history::Suggestion;
pub use friebrogz_core::settings::Settings;
pub use friebrogz_core::sysmem::Pressure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Ru,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabView {
    pub id: u64,
    /// May be empty: show the URL host, or "New tab" when the URL is empty too.
    pub title: String,
    /// Empty for a blank new tab.
    pub url: String,
    pub favicon: Option<TextureId>,
    pub pinned: bool,
    pub essential: bool,
    /// Has a live engine instance. `false` = unloaded to save memory (shown dimmed).
    pub loaded: bool,
    pub loading: bool,
    pub audible: bool,
    pub crashed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceView {
    pub id: u64,
    pub name: String,
    /// Empty = show the first letter of `name`.
    pub icon: String,
    pub accent: [u8; 3],
    pub tab_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageView {
    /// Shown in the URL bar while the user is not editing it. Empty on a blank tab.
    pub url: String,
    /// https, or an internal/extension page.
    pub secure: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub loading: bool,
    /// A web page is composited into `Output::content_rect`. `false` = the UI draws the
    /// start page (search box) in the content area instead.
    pub has_content: bool,
    /// The page's content process crashed; the UI draws a notice with a Reload button over
    /// the content area.
    pub crashed: Option<String>,
    /// Link-hover target, shown in a small pill at the bottom-left of the content area.
    pub status_text: Option<String>,
    /// 1.0 = 100%.
    pub zoom: f32,
    /// Requests blocked on the current page.
    pub blocked: u32,
    /// Blocking is active for this site (false = global off or a site exception).
    pub adblock_on_site: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryView {
    /// Whole browser (all processes), bytes.
    pub footprint: Option<u64>,
    pub live_tabs: usize,
    pub total_tabs: usize,
    pub pressure: Pressure,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AdblockView {
    pub rule_count: usize,
    pub updating: bool,
    /// Seconds since the last successful filter list update.
    pub last_update_secs: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilterListView {
    pub id: String,
    pub name: String,
    /// Enabled unless listed in `settings.adblock.disabled_lists`; a list that is off by default
    /// is enabled by `settings.adblock.enabled_lists`.
    pub default_enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon: Option<TextureId>,
    pub enabled: bool,
    pub has_popup: bool,
    /// Badge text set by the extension (empty = none).
    pub badge: String,
}

pub struct Frame<'a> {
    pub lang: Lang,
    /// Resolved theme (System already mapped to light/dark by the app).
    pub dark: bool,
    pub settings: &'a Settings,
    pub workspaces: &'a [WorkspaceView],
    pub active_workspace: usize,
    /// Shared across workspaces, shown as a favicon grid at the top of the sidebar.
    pub essentials: &'a [TabView],
    /// Active workspace's tabs in display order: pinned first, then the rest.
    pub tabs: &'a [TabView],
    /// May be an essential's id or a tab id.
    pub active_tab: Option<u64>,
    pub page: &'a PageView,
    /// Suggestions for the text of the last `Action::QueryChanged`.
    pub suggestions: &'a [Suggestion],
    pub memory: &'a MemoryView,
    pub adblock: &'a AdblockView,
    pub filter_lists: &'a [FilterListView],
    pub extensions: &'a [ExtensionView],
    /// The page requested fullscreen: hide all chrome; `content_rect` is the whole window.
    pub fullscreen: bool,
    /// Height (points) at the top of the sidebar kept free of controls because native window
    /// buttons are drawn there (macOS traffic lights with a transparent titlebar). 0 elsewhere.
    /// That strip is still a window-drag area.
    pub top_inset: f32,
    pub version: &'a str,
    pub engine: &'a str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Raw URL bar / start page input; the app turns it into a URL or a search.
    Navigate(String),
    /// A ready URL (e.g. a clicked suggestion).
    OpenUrl(String),
    Back,
    Forward,
    Reload,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// The URL bar text changed while editing; the app refreshes `Frame::suggestions`.
    QueryChanged(String),

    NewTab,
    ActivateTab(u64),
    CloseTab(u64),
    DuplicateTab(u64),
    /// Free the tab's memory; it reloads when activated.
    UnloadTab(u64),
    SetPinned(u64, bool),
    SetEssential(u64, bool),
    /// Reorder within the active workspace; `index` is the target position in `Frame::tabs`.
    MoveTab { tab: u64, index: usize },
    MoveTabToWorkspace { tab: u64, workspace: usize },

    SwitchWorkspace(usize),
    NewWorkspace,
    RenameWorkspace(usize, String),
    SetWorkspaceIcon(usize, String),
    SetWorkspaceAccent(usize, [u8; 3]),
    DeleteWorkspace(usize),

    ToggleCompactMode,
    /// The user finished dragging the sidebar edge.
    SidebarResized(f32),
    /// Give keyboard focus back to the page (click into content, Escape in the URL bar).
    FocusContent,
    /// Primary-button press on empty chrome (sidebar background, top strip): the app starts
    /// a native window move.
    StartWindowDrag,
    /// Double-click on empty chrome at the top: maximize/restore.
    ToggleMaximize,

    /// Unload every background tab now.
    FreeMemory,
    ToggleSiteAdblock,
    UpdateFilterLists,

    /// `anchor` is the clicked button's rect (points); the app opens the popup below it.
    OpenExtensionPopup { id: String, anchor: Rect },
    InstallExtensionFile,
    InstallUnpackedExtension,
    SetExtensionEnabled(String, bool),
    RemoveExtension(String),

    /// The complete settings value after an edit in the settings panel.
    UpdateSettings(Settings),
    ClearHistory,
}

pub struct Output {
    pub actions: Vec<Action>,
    /// Where the app composites the active page, in points. Valid every frame (also when
    /// `has_content` is false, so the app can size the engine surface ahead of time).
    pub content_rect: Rect,
    /// The pointer is inside `content_rect` and no UI (overlay sidebar, menu, popup,
    /// settings, crash notice) covers it there: mouse input belongs to the page.
    pub content_hovered: bool,
    /// A UI text field has keyboard focus: keyboard input belongs to the UI, not the page.
    pub ui_wants_keyboard: bool,
    /// The app composites the page into `content_rect` this frame. `false` while the start page
    /// or the settings page occupies the content area (the app then skips painting the page).
    pub show_content: bool,
}