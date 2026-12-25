//! Friebrogz tabs, workspaces and essentials (see CONTRACT-APP.md).
//!
//! A tab's `WebView` is the only strong handle to its page: dropping it unloads the page.
//! The pure data model lives in `store`; this file adds the WebView lifecycle on top.

mod favicon;
mod store;

use std::time::Instant;

use friebrogz_core::session::Session;
use friebrogz_core::sysmem::Pressure;
use friebrogz_core::tab_policy::{Policy, TabSnapshot, tabs_to_unload};
use friebrogz_ui::{Action, PageView, TabView, WorkspaceView};
use servo::{LoadStatus, WebView, WebViewId};
use url::Url;

use store::{Model, Tab};
pub use store::{ACCENTS, ZOOM_MAX, ZOOM_MIN, ZOOM_STEP, zoom_step};

/// Implemented by the shell. Creating a WebView attaches the delegate, the tab's rendering
/// context, the HiDPI scale and the tab's UserContentManager (from friebrogz-net).
pub trait WebViewHost {
    fn create_webview(&self, tab_id: u64, url: Url) -> WebView;
    /// The tab's WebView was dropped (unloaded or closed). The host frees per-tab state.
    fn webview_released(&self, tab_id: u64);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Views {
    pub workspaces: Vec<WorkspaceView>,
    pub active_workspace: usize,
    pub essentials: Vec<TabView>,
    /// Pinned first.
    pub tabs: Vec<TabView>,
    pub active_tab: Option<u64>,
    /// `blocked` = 0 and `adblock_on_site` = true; the shell fills those two.
    pub page: PageView,
    pub live_tabs: usize,
    pub total_tabs: usize,
}

/// One tab as extensions see it (`chrome.tabs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabEntry {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub active: bool,
    pub pinned: bool,
    pub audible: bool,
    /// The tab has a WebView. Unloaded tabs have none and cannot receive messages.
    pub loaded: bool,
    pub loading: bool,
}

pub struct Tabs {
    m: Model,
    /// The tab whose WebView is currently `show()`n.
    shown: Option<u64>,
    window_focused: bool,
    /// Tabs whose WebView was dropped where no host was at hand (`on_crashed`); reported to the
    /// host by the next call that has one.
    released: Vec<u64>,
}

impl Tabs {
    /// Nothing is loaded; new ids continue after `max_tab_id`. The shell calls
    /// `activate(active_tab())` once the window exists.
    pub fn from_session(session: Session) -> Tabs {
        Tabs { m: Model::from_session(session), shown: None, window_focused: true, released: Vec::new() }
    }

    pub fn to_session(&self) -> Session {
        self.m.to_session()
    }

    /// True once after any change worth saving.
    pub fn take_dirty(&mut self) -> bool {
        self.m.take_dirty()
    }

    pub fn active_tab(&self) -> Option<u64> {
        self.m.active
    }

    pub fn active_webview(&self) -> Option<WebView> {
        self.webview(self.m.active?)
    }

    pub fn webview(&self, tab: u64) -> Option<WebView> {
        self.m.tabs.get(&tab)?.webview.clone()
    }

    pub fn tab_of(&self, id: WebViewId) -> Option<u64> {
        self.m.tabs.values().find(|t| t.webview.as_ref().is_some_and(|w| w.id() == id)).map(|t| t.id)
    }

    pub fn tab_url(&self, tab: u64) -> Option<String> {
        self.m.tabs.get(&tab).map(|t| t.url.clone())
    }

    pub fn tab_title(&self, tab: u64) -> Option<String> {
        self.m.tabs.get(&tab).map(|t| t.title.clone())
    }

    pub fn live_webviews(&self) -> Vec<WebView> {
        self.m.ordered_ids().into_iter().filter_map(|id| self.webview(id)).collect()
    }

    /// Every tab in display order (essentials, then each workspace's tabs).
    pub fn entries(&self) -> Vec<TabEntry> {
        self.m
            .ordered_ids()
            .into_iter()
            .filter_map(|id| self.m.tabs.get(&id))
            .map(|t| TabEntry {
                id: t.id,
                url: t.url.clone(),
                title: t.title.clone(),
                active: self.m.active == Some(t.id),
                pinned: t.pinned || t.essential,
                audible: t.audible,
                loaded: t.webview.is_some(),
                loading: t.loading,
            })
            .collect()
    }

    /// Reports WebViews dropped without a host (crashes) to `host`. Every method that takes a
    /// host does this first; the shell may also call it directly.
    pub fn flush_released(&mut self, host: &dyn WebViewHost) {
        for id in std::mem::take(&mut self.released) {
            host.webview_released(id);
        }
    }

    /// Load `url` in the active tab (creating its WebView if needed); opens a tab if there is none.
    pub fn navigate(&mut self, host: &dyn WebViewHost, url: Url) {
        let Some(id) = self.m.active else {
            self.open(host, Some(url), true);
            return;
        };
        self.flush_released(host);
        let Some(tab) = self.m.tabs.get_mut(&id) else { return };
        tab.url = url.to_string();
        tab.crashed = None;
        tab.loading = true;
        self.m.mark_dirty();
        if let Some(wv) = self.webview(id) {
            wv.load(url);
        } else {
            self.activate_inner(Some(host), id);
        }
    }

    /// New tab after the active one. `url = None` = blank start page, no WebView.
    pub fn open(&mut self, host: &dyn WebViewHost, url: Option<Url>, activate: bool) -> u64 {
        self.open_after(host, self.m.active, url, activate)
    }

    /// Take ownership of a WebView Servo created for `window.open`; inserted after `opener`, activated.
    pub fn adopt(&mut self, webview: WebView, opener: Option<u64>) -> u64 {
        let id = self.m.alloc_id();
        let mut tab = Tab::new(id, webview.url().map(|u| u.to_string()).unwrap_or_default(), Instant::now());
        tab.title = webview.page_title().unwrap_or_default();
        tab.loading = true;
        tab.webview = Some(webview);
        self.m.insert_after(opener.or(self.m.active), tab);
        self.activate_inner(None, id);
        id
    }

    /// Shows the tab's WebView and hides the others; reloads an unloaded tab from its URL.
    pub fn activate(&mut self, host: &dyn WebViewHost, tab: u64) {
        self.activate_inner(Some(host), tab);
    }

    pub fn close(&mut self, host: &dyn WebViewHost, tab: u64) {
        self.flush_released(host);
        let Some((mut removed, neighbour)) = self.m.remove(tab) else { return };
        if removed.webview.take().is_some() {
            host.webview_released(tab);
        }
        if self.shown == Some(tab) {
            self.shown = None;
        }
        match neighbour {
            Some(n) => self.activate_inner(Some(host), n),
            None if self.m.active.is_none() => self.deactivate(),
            None => {},
        }
    }

    /// Every tab/workspace/essentials-independent `Action`. Returns false for actions it does not own.
    pub fn handle(&mut self, host: &dyn WebViewHost, action: &Action) -> bool {
        self.flush_released(host);
        match action {
            Action::NewTab => {
                self.open(host, None, true);
            },
            Action::ActivateTab(id) => self.activate(host, *id),
            Action::CloseTab(id) => self.close(host, *id),
            Action::DuplicateTab(id) => {
                if let Some(t) = self.m.tabs.get(id) {
                    let url = Url::parse(&t.url).ok();
                    self.open_after(host, Some(*id), url, true);
                }
            },
            Action::UnloadTab(id) => {
                self.unload_tab(host, *id);
            },
            Action::SetPinned(id, pinned) => {
                self.m.set_pinned(*id, *pinned);
            },
            Action::SetEssential(id, essential) => {
                self.m.set_essential(*id, *essential);
            },
            Action::MoveTab { tab, index } => {
                self.m.move_tab(*tab, *index);
            },
            Action::MoveTabToWorkspace { tab, workspace } => {
                if let Some(out) = self.m.move_to_workspace(*tab, *workspace)
                    && out.was_active
                {
                    match out.neighbour {
                        Some(n) => self.activate_inner(Some(host), n),
                        None => self.deactivate(),
                    }
                }
            },
            Action::SwitchWorkspace(idx) => self.switch_workspace(host, *idx),
            Action::NewWorkspace => {
                let idx = self.m.new_workspace();
                self.switch_workspace(host, idx);
            },
            Action::RenameWorkspace(idx, name) => self.m.rename_workspace(*idx, name.clone()),
            Action::SetWorkspaceIcon(idx, icon) => self.m.set_workspace_icon(*idx, icon.clone()),
            Action::SetWorkspaceAccent(idx, accent) => self.m.set_workspace_accent(*idx, *accent),
            Action::DeleteWorkspace(idx) => {
                if self.m.delete_workspace(*idx) && self.m.active.is_none() {
                    match self.m.workspace_last_active(self.m.active_workspace) {
                        Some(t) => self.activate_inner(Some(host), t),
                        None => self.deactivate(),
                    }
                }
            },
            Action::Back => {
                if let Some(wv) = self.active_webview()
                    && wv.can_go_back()
                {
                    wv.go_back(1);
                }
            },
            Action::Forward => {
                if let Some(wv) = self.active_webview()
                    && wv.can_go_forward()
                {
                    wv.go_forward(1);
                }
            },
            Action::Reload => self.reload(host),
            Action::ZoomIn => self.zoom(|z| zoom_step(z, 1)),
            Action::ZoomOut => self.zoom(|z| zoom_step(z, -1)),
            Action::ZoomReset => self.zoom(|_| 1.0),
            Action::FreeMemory => {
                let ids: Vec<u64> = self.m.tabs.values().filter(|t| !t.audible).map(|t| t.id).collect();
                for id in ids {
                    self.unload_tab(host, id);
                }
            },
            _ => return false,
        }
        true
    }

    /// Forwards system focus to the active WebView.
    pub fn set_window_focused(&mut self, focused: bool) {
        self.window_focused = focused;
        if let Some(wv) = self.active_webview() {
            wv.set_focused(focused);
        }
    }

    pub fn on_url_changed(&mut self, tab: u64, url: &Url) {
        let Some(t) = self.m.tabs.get_mut(&tab) else { return };
        if t.url != url.as_str() {
            t.url = url.to_string();
            self.m.mark_dirty();
        }
    }

    pub fn on_title_changed(&mut self, tab: u64, title: Option<String>) {
        let Some(t) = self.m.tabs.get_mut(&tab) else { return };
        let title = title.unwrap_or_default();
        if t.title != title {
            t.title = title;
            self.m.mark_dirty();
        }
    }

    pub fn on_load_status(&mut self, tab: u64, status: LoadStatus) {
        if let Some(t) = self.m.tabs.get_mut(&tab) {
            t.loading = !matches!(status, LoadStatus::Complete | LoadStatus::Stopped);
        }
    }

    pub fn on_history_changed(&mut self, tab: u64, entries: &[Url], current: usize) {
        let Some(t) = self.m.tabs.get_mut(&tab) else { return };
        let history: Vec<String> = entries.iter().map(Url::to_string).collect();
        let index = current.min(history.len().saturating_sub(1));
        if t.history != history || t.history_index != index {
            t.history = history;
            t.history_index = index;
            self.m.mark_dirty();
        }
    }

    pub fn on_status_text(&mut self, tab: u64, text: Option<String>) {
        if let Some(t) = self.m.tabs.get_mut(&tab) {
            t.status_text = text.filter(|s| !s.is_empty());
        }
    }

    pub fn on_favicon(&mut self, tab: u64, ctx: &egui::Context, image: &servo::Image) {
        let Some(t) = self.m.tabs.get_mut(&tab) else { return };
        let Some(color) = favicon::color_image(image.format, image.width, image.height, image.data()) else {
            return;
        };
        t.favicon = Some(ctx.load_texture(format!("favicon-{tab}"), color, Default::default()));
    }

    pub fn on_audible(&mut self, tab: u64, audible: bool) {
        if let Some(t) = self.m.tabs.get_mut(&tab) {
            t.audible = audible;
        }
    }

    /// Drops the WebView and marks the tab crashed. The host is told on the next call that has
    /// one (see `flush_released`). Activating or reloading the tab recreates it.
    pub fn on_crashed(&mut self, tab: u64, reason: String) {
        let Some(t) = self.m.tabs.get_mut(&tab) else { return };
        let had_webview = t.webview.take().is_some();
        t.crashed = Some(reason);
        t.loading = false;
        t.audible = false;
        t.status_text = None;
        if had_webview {
            self.released.push(tab);
        }
        if self.shown == Some(tab) {
            self.shown = None;
        }
    }

    /// The page called `window.close()`.
    pub fn on_closed(&mut self, host: &dyn WebViewHost, tab: u64) {
        self.close(host, tab);
    }

    /// Unloads per `friebrogz_core::tab_policy`; returns the unloaded tab ids.
    pub fn enforce_policy(
        &mut self,
        host: &dyn WebViewHost,
        policy: &Policy,
        pressure: Pressure,
        now: Instant,
    ) -> Vec<u64> {
        self.flush_released(host);
        let snapshots: Vec<TabSnapshot> = self
            .m
            .ordered_ids()
            .into_iter()
            .filter_map(|id| self.m.tabs.get(&id))
            .map(|t| TabSnapshot {
                id: t.id,
                loaded: t.webview.is_some(),
                active: self.m.active == Some(t.id),
                pinned: t.pinned || t.essential,
                audible: t.audible,
                last_active: t.last_active,
            })
            .collect();
        tabs_to_unload(&snapshots, policy, pressure, now)
            .into_iter()
            .filter(|id| self.unload_tab(host, *id))
            .collect()
    }

    pub fn views(&self) -> Views {
        let view = |id: &u64| {
            self.m.tabs.get(id).map(|t| TabView {
                id: t.id,
                title: t.title.clone(),
                url: t.url.clone(),
                favicon: t.favicon.as_ref().map(|h| h.id()),
                pinned: t.pinned,
                essential: t.essential,
                loaded: t.webview.is_some(),
                loading: t.loading,
                audible: t.audible,
                crashed: t.crashed.is_some(),
            })
        };
        let workspace = &self.m.workspaces[self.m.active_workspace];
        let page = match self.m.active.and_then(|id| self.m.tabs.get(&id)) {
            Some(t) => PageView {
                url: t.url.clone(),
                secure: Url::parse(&t.url).is_ok_and(|u| matches!(u.scheme(), "https" | "chrome-extension")),
                can_go_back: t.history_index > 0,
                can_go_forward: t.history_index + 1 < t.history.len(),
                loading: t.loading,
                has_content: t.webview.is_some(),
                crashed: t.crashed.clone(),
                status_text: t.status_text.clone(),
                zoom: t.zoom,
                blocked: 0,
                adblock_on_site: true,
            },
            None => PageView {
                url: String::new(),
                secure: false,
                can_go_back: false,
                can_go_forward: false,
                loading: false,
                has_content: false,
                crashed: None,
                status_text: None,
                zoom: 1.0,
                blocked: 0,
                adblock_on_site: true,
            },
        };
        Views {
            workspaces: self
                .m
                .workspaces
                .iter()
                .map(|w| WorkspaceView {
                    id: w.id,
                    name: w.name.clone(),
                    icon: w.icon.clone(),
                    accent: w.accent,
                    tab_count: w.tabs.len(),
                })
                .collect(),
            active_workspace: self.m.active_workspace,
            essentials: self.m.essentials.iter().filter_map(view).collect(),
            tabs: workspace.tabs.iter().filter_map(view).collect(),
            active_tab: self.m.active,
            page,
            live_tabs: self.m.tabs.values().filter(|t| t.webview.is_some()).count(),
            total_tabs: self.m.tabs.len(),
        }
    }

    /// The id the next `open` or `adopt` will assign, without consuming it.
    pub fn next_tab_id(&self) -> u64 {
        self.m.peek_id()
    }

    // ---- internals ----

    fn open_after(&mut self, host: &dyn WebViewHost, after: Option<u64>, url: Option<Url>, activate: bool) -> u64 {
        self.flush_released(host);
        let id = self.m.alloc_id();
        let tab = Tab::new(id, url.map(|u| u.to_string()).unwrap_or_default(), Instant::now());
        self.m.insert_after(after, tab);
        if activate {
            self.activate_inner(Some(host), id);
        } else if self.create(host, id)
            && let Some(wv) = self.webview(id)
        {
            wv.hide();
        }
        id
    }

    /// Creates the tab's WebView from its URL if it has none. False when the tab is blank,
    /// unknown, or its URL does not parse.
    fn create(&mut self, host: &dyn WebViewHost, id: u64) -> bool {
        self.flush_released(host);
        let Some(tab) = self.m.tabs.get(&id) else { return false };
        if tab.webview.is_some() {
            return true;
        }
        let Ok(url) = Url::parse(&tab.url) else { return false };
        let zoom = tab.zoom;
        let wv = host.create_webview(id, url);
        if (zoom - 1.0).abs() > f32::EPSILON {
            wv.set_page_zoom(zoom);
        }
        if let Some(tab) = self.m.tabs.get_mut(&id) {
            tab.webview = Some(wv);
            tab.crashed = None;
            tab.loading = true;
        }
        true
    }

    /// `host = None` is for `adopt`, whose tab already has a WebView.
    fn activate_inner(&mut self, host: Option<&dyn WebViewHost>, tab: u64) {
        if !self.m.tabs.contains_key(&tab) {
            return;
        }
        if let Some(h) = host {
            self.flush_released(h);
        }
        self.m.set_active(tab, Instant::now());
        if let Some(prev) = self.shown.filter(|s| *s != tab) {
            if let Some(wv) = self.m.tabs.get(&prev).and_then(|t| t.webview.as_ref()) {
                wv.set_focused(false);
                wv.hide();
            }
            self.shown = None;
        }
        if let Some(h) = host {
            self.create(h, tab);
        }
        match self.m.tabs.get(&tab).and_then(|t| t.webview.as_ref()) {
            Some(wv) => {
                wv.show();
                wv.set_focused(self.window_focused);
                self.shown = Some(tab);
            },
            None => self.shown = None,
        }
    }

    /// No active tab: hide the shown WebView, the UI draws the start page.
    fn deactivate(&mut self) {
        if let Some(s) = self.shown.take()
            && let Some(wv) = self.m.tabs.get(&s).and_then(|t| t.webview.as_ref())
        {
            wv.set_focused(false);
            wv.hide();
        }
        self.m.active = None;
        self.m.mark_dirty();
    }

    fn switch_workspace(&mut self, host: &dyn WebViewHost, idx: usize) {
        if !self.m.set_active_workspace(idx) {
            return;
        }
        match self.m.workspace_last_active(idx) {
            Some(t) => self.activate_inner(Some(host), t),
            None => self.deactivate(),
        }
    }

    fn reload(&mut self, host: &dyn WebViewHost) {
        let Some(id) = self.m.active else { return };
        match self.webview(id) {
            Some(wv) => wv.reload(),
            None => self.activate_inner(Some(host), id),
        }
    }

    fn zoom(&mut self, f: impl FnOnce(f32) -> f32) {
        let Some(id) = self.m.active else { return };
        let Some(t) = self.m.tabs.get_mut(&id) else { return };
        t.zoom = f(t.zoom).clamp(ZOOM_MIN, ZOOM_MAX);
        if let Some(wv) = &t.webview {
            wv.set_page_zoom(t.zoom);
        }
    }

    /// Drops the tab's WebView and tells the host. Never touches the active tab.
    fn unload_tab(&mut self, host: &dyn WebViewHost, id: u64) -> bool {
        if self.m.active == Some(id) {
            return false;
        }
        let Some(t) = self.m.tabs.get_mut(&id) else { return false };
        let Some(wv) = t.webview.take() else { return false };
        t.loading = false;
        t.audible = false;
        t.status_text = None;
        drop(wv);
        if self.shown == Some(id) {
            self.shown = None;
        }
        host.webview_released(id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use friebrogz_core::session::{TabRecord, Workspace};
    use std::cell::RefCell;

    /// Tests never create WebViews: every tab is blank or unloaded and never activated through
    /// a path that would load it.
    #[derive(Default)]
    struct NoHost {
        released: RefCell<Vec<u64>>,
    }

    impl WebViewHost for NoHost {
        fn create_webview(&self, tab_id: u64, _url: Url) -> WebView {
            panic!("tests must not create a WebView (tab {tab_id})");
        }

        fn webview_released(&self, tab_id: u64) {
            self.released.borrow_mut().push(tab_id);
        }
    }

    fn rec(id: u64, url: &str, pinned: bool) -> TabRecord {
        TabRecord { id, url: url.into(), title: format!("T{id}"), pinned, history: Vec::new(), history_index: 0 }
    }

    fn tabs() -> Tabs {
        Tabs::from_session(Session {
            workspaces: vec![
                Workspace {
                    id: 1,
                    name: "Main".into(),
                    tabs: vec![rec(1, "https://a.test/", true), rec(2, "https://b.test/", false), rec(3, "", false)],
                    active_tab: None,
                    ..Workspace::default()
                },
                Workspace { id: 2, name: "Two".into(), tabs: vec![], ..Workspace::default() },
            ],
            essentials: vec![rec(8, "https://e.test/", false)],
            ..Session::default()
        })
    }

    fn ids(v: &[TabView]) -> Vec<u64> {
        v.iter().map(|t| t.id).collect()
    }

    #[test]
    fn views_order_and_flags() {
        let mut t = tabs();
        t.m.tabs.get_mut(&2).unwrap().audible = true;
        let v = t.views();
        assert_eq!(ids(&v.tabs), vec![1, 2, 3], "pinned first");
        assert_eq!(ids(&v.essentials), vec![8]);
        assert!(v.tabs[0].pinned && !v.tabs[1].pinned);
        assert!(v.essentials[0].essential);
        assert!(v.tabs.iter().all(|x| !x.loaded));
        assert!(v.tabs[1].audible);
        assert_eq!((v.live_tabs, v.total_tabs), (0, 4));
        assert_eq!(v.workspaces.iter().map(|w| w.tab_count).collect::<Vec<_>>(), vec![3, 0]);
        assert_eq!(v.active_tab, None);
        assert!(!v.page.has_content);
        assert_eq!(v.page.zoom, 1.0);
    }

    #[test]
    fn page_view_security_and_history() {
        let mut t = tabs();
        t.m.set_active(2, Instant::now());
        assert!(t.views().page.secure);
        assert!(!t.views().page.can_go_back);

        let entries: Vec<Url> = ["https://b.test/1", "https://b.test/2", "https://b.test/3"]
            .iter()
            .map(|u| Url::parse(u).unwrap())
            .collect();
        t.on_history_changed(2, &entries, 1);
        let p = t.views().page;
        assert!(p.can_go_back && p.can_go_forward);
        t.on_history_changed(2, &entries, 99);
        let p = t.views().page;
        assert!(p.can_go_back && !p.can_go_forward, "index clamps to the last entry");

        t.on_url_changed(2, &Url::parse("http://plain.test/").unwrap());
        assert!(!t.views().page.secure);
        t.on_url_changed(2, &Url::parse("chrome-extension://abc/popup.html").unwrap());
        assert!(t.views().page.secure);
    }

    #[test]
    fn crash_state_shows_in_page_view_and_reports_release_lazily() {
        let host = NoHost::default();
        let mut t = tabs();
        t.m.set_active(2, Instant::now());
        t.on_crashed(2, "gpu".into());
        let v = t.views();
        assert_eq!(v.page.crashed.as_deref(), Some("gpu"));
        assert!(v.tabs[1].crashed);
        assert!(host.released.borrow().is_empty(), "no WebView existed, nothing to release");
        t.flush_released(&host);
        assert!(host.released.borrow().is_empty());
    }

    #[test]
    fn tab_actions_on_blank_tabs() {
        let host = NoHost::default();
        let mut t = tabs();
        assert!(t.handle(&host, &Action::NewTab));
        let new = t.active_tab().unwrap();
        assert_eq!(new, 9, "ids continue after the max");
        assert!(t.take_dirty());
        assert!(!t.take_dirty());

        // Closing the active blank tab activates its neighbour only when there is one.
        assert!(t.handle(&host, &Action::CloseTab(new)));
        assert_eq!(t.active_tab(), Some(3), "last tab closed: the previous one is activated");
        assert!(host.released.borrow().is_empty());

        assert!(t.handle(&host, &Action::SetPinned(2, true)));
        assert!(t.handle(&host, &Action::MoveTab { tab: 3, index: 0 }));
        assert_eq!(ids(&t.views().tabs), vec![3, 1, 2]);
        assert!(t.views().tabs[0].pinned, "moved into the pinned section");

        assert!(!t.handle(&host, &Action::ToggleCompactMode));
        assert!(!t.handle(&host, &Action::Navigate("x".into())));
    }

    #[test]
    fn workspace_actions() {
        let host = NoHost::default();
        let mut t = tabs();
        assert!(t.handle(&host, &Action::NewWorkspace));
        let v = t.views();
        assert_eq!(v.workspaces.len(), 3);
        assert_eq!(v.workspaces[2].name, "Workspace 3");
        assert_eq!(v.active_workspace, 2);
        assert!(v.tabs.is_empty());

        t.handle(&host, &Action::RenameWorkspace(2, "Play".into()));
        t.handle(&host, &Action::SetWorkspaceIcon(2, "P".into()));
        t.handle(&host, &Action::SetWorkspaceAccent(2, [1, 2, 3]));
        let w = &t.views().workspaces[2];
        assert_eq!((w.name.as_str(), w.icon.as_str(), w.accent), ("Play", "P", [1, 2, 3]));

        t.handle(&host, &Action::DeleteWorkspace(2));
        assert_eq!(t.views().workspaces.len(), 2);
        assert_eq!(t.views().active_workspace, 1);

        t.handle(&host, &Action::MoveTabToWorkspace { tab: 2, workspace: 1 });
        assert_eq!(ids(&t.views().tabs), vec![2]);
        t.handle(&host, &Action::DeleteWorkspace(1));
        assert_eq!(ids(&t.views().tabs), vec![1, 3, 2]);
        t.handle(&host, &Action::DeleteWorkspace(0));
        assert_eq!(t.views().workspaces.len(), 1, "the last workspace is kept");
    }

    #[test]
    fn essential_actions_and_session() {
        let host = NoHost::default();
        let mut t = tabs();
        t.handle(&host, &Action::SetEssential(2, true));
        assert_eq!(ids(&t.views().essentials), vec![8, 2]);
        let s = t.to_session();
        assert_eq!(s.essentials.iter().map(|r| r.id).collect::<Vec<_>>(), vec![8, 2]);
        let back = Tabs::from_session(s.clone());
        assert_eq!(back.to_session(), s);
        assert_eq!(ids(&back.views().tabs), vec![1, 3]);
    }

    #[test]
    fn zoom_acts_on_active_tab_only() {
        let host = NoHost::default();
        let mut t = tabs();
        t.handle(&host, &Action::ZoomIn);
        assert_eq!(t.views().page.zoom, 1.0, "no active tab, nothing changes");
        t.m.set_active(3, Instant::now());
        t.handle(&host, &Action::ZoomIn);
        t.handle(&host, &Action::ZoomIn);
        assert_eq!(t.views().page.zoom, 1.5);
        t.handle(&host, &Action::ZoomOut);
        assert_eq!(t.views().page.zoom, 1.25);
        t.handle(&host, &Action::ZoomReset);
        assert_eq!(t.views().page.zoom, 1.0);
        for _ in 0..10 {
            t.handle(&host, &Action::ZoomOut);
        }
        assert_eq!(t.views().page.zoom, ZOOM_MIN);
    }

    #[test]
    fn entries_list_every_tab_in_display_order_with_their_state() {
        let mut t = tabs();
        t.m.set_active(2, Instant::now());
        t.m.tabs.get_mut(&2).unwrap().audible = true;
        let e = t.entries();
        assert_eq!(e.iter().map(|x| x.id).collect::<Vec<_>>(), vec![8, 1, 2, 3]);
        assert_eq!(e.iter().filter(|x| x.active).map(|x| x.id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(e.iter().filter(|x| x.pinned).map(|x| x.id).collect::<Vec<_>>(), vec![8, 1]);
        assert!(e[2].audible && !e[1].audible);
        assert!(e.iter().all(|x| !x.loaded), "no WebView exists in these tests");
        assert_eq!(e[1].url, "https://a.test/");
        assert_eq!(e[1].title, "T1");
    }

    #[test]
    fn enforce_policy_never_unloads_unloaded_tabs() {
        let host = NoHost::default();
        let mut t = tabs();
        let policy = Policy { max_live_tabs: 1, unload_after: std::time::Duration::from_secs(1) };
        let out = t.enforce_policy(&host, &policy, Pressure::Critical, Instant::now());
        assert!(out.is_empty());
        assert!(host.released.borrow().is_empty());
    }

    #[test]
    fn dirty_follows_url_and_title_changes() {
        let mut t = tabs();
        assert!(!t.take_dirty());
        t.on_title_changed(2, Some("T2".into()));
        assert!(!t.take_dirty(), "same title");
        t.on_title_changed(2, Some("New".into()));
        assert!(t.take_dirty());
        t.on_url_changed(2, &Url::parse("https://b.test/").unwrap());
        assert!(!t.take_dirty(), "same url");
        t.on_url_changed(2, &Url::parse("https://b.test/next").unwrap());
        assert!(t.take_dirty());
        assert_eq!(t.tab_url(2).as_deref(), Some("https://b.test/next"));
        assert_eq!(t.tab_title(2).as_deref(), Some("New"));
        t.on_status_text(2, Some(String::new()));
        t.on_load_status(2, LoadStatus::Started);
        assert!(t.m.tabs[&2].loading);
        t.on_load_status(2, LoadStatus::Complete);
        assert!(!t.m.tabs[&2].loading);
    }
}
