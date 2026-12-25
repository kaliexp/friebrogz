//! The tab/workspace data model and every operation on it that needs no engine call.
//!
//! `Tabs` (lib.rs) wraps a [`Model`] and adds the WebView lifecycle on top. Everything here is
//! deterministic and testable without a running engine: tests build a [`Model`] from a
//! `Session` and never create WebViews.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use egui::TextureHandle;
use friebrogz_core::session::{Session, TabRecord, WindowGeometry, Workspace as WorkspaceRecord};
use servo::WebView;

/// Accent colors handed to new workspaces, in order, wrapping around.
pub const ACCENTS: [[u8; 3]; 8] = [
    [0xFB, 0x90, 0x15], // orange
    [0xA7, 0x8B, 0xFA], // violet
    [0x22, 0xD3, 0xEE], // cyan
    [0xF4, 0x72, 0xB6], // magenta
    [0xA3, 0xE6, 0x35], // lime
    [0xFA, 0xD0, 0x2B], // amber
    [0xFB, 0x71, 0x85], // rose
    [0x60, 0xA5, 0xFA], // sky
];

pub const ZOOM_MIN: f32 = 0.3;
pub const ZOOM_MAX: f32 = 3.0;
pub const ZOOM_STEP: f32 = 0.25;

/// The next zoom level one 25 % step in direction `dir` (+1 / -1), clamped to 0.3..=3.0.
/// Levels snap to multiples of 25 %, so repeated steps never drift.
pub fn zoom_step(zoom: f32, dir: i32) -> f32 {
    let units = (zoom / ZOOM_STEP).round() + dir as f32;
    (units * ZOOM_STEP).clamp(ZOOM_MIN, ZOOM_MAX)
}

pub struct Tab {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub essential: bool,
    pub history: Vec<String>,
    pub history_index: usize,
    /// Kept while the tab is unloaded.
    pub favicon: Option<TextureHandle>,
    pub loading: bool,
    pub audible: bool,
    pub crashed: Option<String>,
    pub status_text: Option<String>,
    pub last_active: Instant,
    pub zoom: f32,
    /// The only strong handle; dropping it unloads the page.
    pub webview: Option<WebView>,
}

impl Tab {
    pub fn new(id: u64, url: String, now: Instant) -> Tab {
        let history = if url.is_empty() { Vec::new() } else { vec![url.clone()] };
        Tab {
            id,
            url,
            title: String::new(),
            pinned: false,
            essential: false,
            history,
            history_index: 0,
            favicon: None,
            loading: false,
            audible: false,
            crashed: None,
            status_text: None,
            last_active: now,
            zoom: 1.0,
            webview: None,
        }
    }

    fn restore(rec: &TabRecord, essential: bool, now: Instant) -> Tab {
        let mut tab = Tab::new(rec.id, rec.url.clone(), now);
        tab.title = rec.title.clone();
        tab.pinned = rec.pinned && !essential;
        tab.essential = essential;
        if !rec.history.is_empty() {
            tab.history = rec.history.clone();
            tab.history_index = rec.history_index.min(rec.history.len() - 1);
        }
        tab
    }

    fn record(&self) -> TabRecord {
        TabRecord {
            id: self.id,
            url: self.url.clone(),
            title: self.title.clone(),
            pinned: self.pinned,
            history: self.history.clone(),
            history_index: self.history_index,
        }
    }
}

pub struct Workspace {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub accent: [u8; 3],
    /// Ordered, pinned tabs first.
    pub tabs: Vec<u64>,
    /// The tab to show when switching to this workspace.
    pub last_active: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Essentials,
    Workspace(usize),
}

/// Result of moving a tab to another workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveOutcome {
    pub was_active: bool,
    /// Tab to activate next when `was_active` (None = show the start page).
    pub neighbour: Option<u64>,
}

pub struct Model {
    pub tabs: HashMap<u64, Tab>,
    pub workspaces: Vec<Workspace>,
    pub essentials: Vec<u64>,
    pub active_workspace: usize,
    pub active: Option<u64>,
    window: Option<WindowGeometry>,
    next_tab_id: u64,
    next_workspace_id: u64,
    dirty: bool,
}

/// Tab and workspace ids at or above this are renumbered when a session loads. Tab ids reach
/// extensions as JSON numbers, and JavaScript represents integers exactly only up to 2^53 - 1.
pub const MAX_ID: u64 = (1 << 53) - 1;

/// Renumbers tab ids from 1 in load order (essentials, then workspaces) when any reaches
/// `MAX_ID`, and likewise workspace ids; only a damaged or hand-edited file has such ids.
/// Otherwise `max + 1` would sit at the top of the range and every new id would repeat it.
/// A repeated id maps to one new id, so `from_session` still drops the repeats.
fn renumber_out_of_range(session: &mut Session) {
    if session.max_tab_id() >= MAX_ID {
        let mut ids = HashMap::new();
        let records = session.essentials.iter_mut().chain(session.workspaces.iter_mut().flat_map(|w| w.tabs.iter_mut()));
        for rec in records {
            let next = ids.len() as u64 + 1;
            rec.id = *ids.entry(rec.id).or_insert(next);
        }
    }
    if session.workspaces.iter().any(|w| w.id >= MAX_ID) {
        for (i, w) in session.workspaces.iter_mut().enumerate() {
            w.id = i as u64 + 1;
        }
    }
}

impl Model {
    pub fn from_session(mut session: Session) -> Model {
        renumber_out_of_range(&mut session);
        let now = Instant::now();
        let next_tab_id = session.max_tab_id().saturating_add(1);
        let mut tabs: HashMap<u64, Tab> = HashMap::new();

        let mut essentials = Vec::new();
        for rec in &session.essentials {
            if tabs.contains_key(&rec.id) {
                continue;
            }
            tabs.insert(rec.id, Tab::restore(rec, true, now));
            essentials.push(rec.id);
        }

        let records = if session.workspaces.is_empty() {
            vec![WorkspaceRecord::default()]
        } else {
            session.workspaces
        };
        let mut workspaces = Vec::with_capacity(records.len());
        for w in records {
            let mut ids = Vec::new();
            let mut last_active = None;
            for (i, rec) in w.tabs.iter().enumerate() {
                if tabs.contains_key(&rec.id) {
                    continue;
                }
                if w.active_tab == Some(i) {
                    last_active = Some(rec.id);
                }
                tabs.insert(rec.id, Tab::restore(rec, false, now));
                ids.push(rec.id);
            }
            ids.sort_by_key(|id| !tabs[id].pinned);
            workspaces.push(Workspace { id: w.id, name: w.name, icon: w.icon, accent: w.accent, tabs: ids, last_active });
        }

        let active_workspace = session.active_workspace.min(workspaces.len() - 1);
        let active = workspaces[active_workspace].last_active;
        let next_workspace_id = workspaces.iter().map(|w| w.id).max().unwrap_or(0).saturating_add(1);
        Model {
            tabs,
            workspaces,
            essentials,
            active_workspace,
            active,
            window: session.window,
            next_tab_id,
            next_workspace_id,
            dirty: false,
        }
    }

    pub fn to_session(&self) -> Session {
        let record = |id: &u64| self.tabs.get(id).map(Tab::record);
        let workspaces = self
            .workspaces
            .iter()
            .map(|w| WorkspaceRecord {
                id: w.id,
                name: w.name.clone(),
                icon: w.icon.clone(),
                accent: w.accent,
                tabs: w.tabs.iter().filter_map(record).collect(),
                active_tab: w.last_active.and_then(|a| w.tabs.iter().position(|id| *id == a)),
            })
            .collect();
        Session {
            workspaces,
            active_workspace: self.active_workspace,
            essentials: self.essentials.iter().filter_map(record).collect(),
            window: self.window,
        }
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// The id `alloc_id` will return next.
    pub fn peek_id(&self) -> u64 {
        self.next_tab_id
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id = id.saturating_add(1);
        id
    }

    pub fn locate(&self, id: u64) -> Option<(Section, usize)> {
        if let Some(i) = self.essentials.iter().position(|x| *x == id) {
            return Some((Section::Essentials, i));
        }
        self.workspaces
            .iter()
            .enumerate()
            .find_map(|(w, ws)| ws.tabs.iter().position(|x| *x == id).map(|i| (Section::Workspace(w), i)))
    }

    fn list(&self, s: Section) -> &[u64] {
        match s {
            Section::Essentials => &self.essentials,
            Section::Workspace(w) => &self.workspaces[w].tabs,
        }
    }

    fn list_mut(&mut self, s: Section) -> &mut Vec<u64> {
        match s {
            Section::Essentials => &mut self.essentials,
            Section::Workspace(w) => &mut self.workspaces[w].tabs,
        }
    }

    /// Number of pinned tabs at the front of workspace `w`.
    pub fn pinned_len(&self, w: usize) -> usize {
        self.workspaces[w].tabs.iter().take_while(|id| self.tabs.get(id).is_some_and(|t| t.pinned)).count()
    }

    /// The remembered tab of workspace `w`, if it still belongs to it.
    pub fn workspace_last_active(&self, w: usize) -> Option<u64> {
        let ws = self.workspaces.get(w)?;
        ws.last_active.filter(|id| ws.tabs.contains(id))
    }

    fn forget_last_active(&mut self, id: u64) {
        for ws in &mut self.workspaces {
            if ws.last_active == Some(id) {
                ws.last_active = None;
            }
        }
    }

    /// Next tab in the section, else the previous one. An empty essentials list falls back to
    /// the active workspace's remembered (or first) tab.
    fn neighbour_after_removal(&self, s: Section, idx: usize) -> Option<u64> {
        let list = self.list(s);
        let n = list.get(idx).or_else(|| idx.checked_sub(1).and_then(|i| list.get(i))).copied();
        if n.is_none() && s == Section::Essentials {
            return self
                .workspace_last_active(self.active_workspace)
                .or_else(|| self.workspaces[self.active_workspace].tabs.first().copied());
        }
        n
    }

    /// Makes `id` the active tab (switching to its workspace when needed) and stamps it.
    pub fn set_active(&mut self, id: u64, now: Instant) -> bool {
        let Some((sec, _)) = self.locate(id) else { return false };
        if let Section::Workspace(w) = sec {
            self.active_workspace = w;
            self.workspaces[w].last_active = Some(id);
        }
        if let Some(t) = self.tabs.get_mut(&id) {
            t.last_active = now;
        }
        self.active = Some(id);
        self.dirty = true;
        true
    }

    /// Inserts a new unpinned tab into the active workspace right after `after` (never before
    /// the pinned section); at the end when `after` is not in that workspace.
    pub fn insert_after(&mut self, after: Option<u64>, tab: Tab) {
        let w = self.active_workspace;
        let id = tab.id;
        self.tabs.insert(id, tab);
        let pinned = self.pinned_len(w);
        let list = &mut self.workspaces[w].tabs;
        let at = match after.and_then(|a| list.iter().position(|x| *x == a)) {
            Some(p) => (p + 1).max(pinned),
            None => list.len(),
        };
        list.insert(at, id);
        self.dirty = true;
    }

    /// Removes a tab. When it was active, `active` becomes `None` and the neighbour to activate
    /// (next, else previous) is returned.
    pub fn remove(&mut self, id: u64) -> Option<(Tab, Option<u64>)> {
        let (sec, idx) = self.locate(id)?;
        let was_active = self.active == Some(id);
        self.list_mut(sec).remove(idx);
        let neighbour = if was_active { self.neighbour_after_removal(sec, idx) } else { None };
        self.forget_last_active(id);
        if was_active {
            self.active = None;
        }
        self.dirty = true;
        Some((self.tabs.remove(&id)?, neighbour))
    }

    /// Reorders within the tab's section. `index` is the final position in the workspace's tab
    /// list (pinned first). Crossing the pinned boundary changes `pinned`.
    pub fn move_tab(&mut self, id: u64, index: usize) -> bool {
        let Some((sec, idx)) = self.locate(id) else { return false };
        self.list_mut(sec).remove(idx);
        let at = index.min(self.list(sec).len());
        if let Section::Workspace(w) = sec {
            let pinned = self.pinned_len(w);
            let was_pinned = self.tabs[&id].pinned;
            let now_pinned = if was_pinned { at <= pinned } else { at < pinned };
            self.tabs.get_mut(&id).expect("located tab exists").pinned = now_pinned;
        }
        self.list_mut(sec).insert(at, id);
        self.dirty = true;
        true
    }

    /// Pins or unpins a workspace tab: it moves to the end of the pinned section, or to the
    /// start of the unpinned one. Essentials are unaffected.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        let Some((Section::Workspace(w), idx)) = self.locate(id) else { return false };
        if self.tabs[&id].pinned == pinned {
            return false;
        }
        self.workspaces[w].tabs.remove(idx);
        self.tabs.get_mut(&id).expect("located tab exists").pinned = pinned;
        let at = self.pinned_len(w);
        self.workspaces[w].tabs.insert(at, id);
        self.dirty = true;
        true
    }

    /// Moves a tab into the shared essentials (appended), or back to the top of the active
    /// workspace's unpinned tabs.
    pub fn set_essential(&mut self, id: u64, essential: bool) -> bool {
        let Some((sec, idx)) = self.locate(id) else { return false };
        match (sec, essential) {
            (Section::Workspace(w), true) => {
                self.workspaces[w].tabs.remove(idx);
                self.forget_last_active(id);
                self.essentials.push(id);
            },
            (Section::Essentials, false) => {
                self.essentials.remove(idx);
                let w = self.active_workspace;
                let at = self.pinned_len(w);
                self.workspaces[w].tabs.insert(at, id);
            },
            _ => return false,
        }
        let tab = self.tabs.get_mut(&id).expect("located tab exists");
        tab.essential = essential;
        tab.pinned = false;
        self.dirty = true;
        true
    }

    /// Moves a workspace tab to the end of workspace `target` (end of its pinned section when
    /// pinned). `active` becomes `None` when the moved tab was active.
    pub fn move_to_workspace(&mut self, id: u64, target: usize) -> Option<MoveOutcome> {
        let (Section::Workspace(w), idx) = self.locate(id)? else { return None };
        if target >= self.workspaces.len() || target == w {
            return None;
        }
        let was_active = self.active == Some(id);
        self.workspaces[w].tabs.remove(idx);
        let neighbour = if was_active { self.neighbour_after_removal(Section::Workspace(w), idx) } else { None };
        if self.workspaces[w].last_active == Some(id) {
            self.workspaces[w].last_active = None;
        }
        let at = if self.tabs[&id].pinned { self.pinned_len(target) } else { self.workspaces[target].tabs.len() };
        self.workspaces[target].tabs.insert(at, id);
        if was_active {
            self.active = None;
        }
        self.dirty = true;
        Some(MoveOutcome { was_active, neighbour })
    }

    /// Appends a workspace named "Workspace N" with the next palette accent; returns its index.
    pub fn new_workspace(&mut self) -> usize {
        let n = self.workspaces.len();
        let id = self.next_workspace_id;
        self.next_workspace_id = id.saturating_add(1);
        self.workspaces.push(Workspace {
            id,
            name: format!("Workspace {}", n + 1),
            icon: String::new(),
            accent: ACCENTS[n % ACCENTS.len()],
            tabs: Vec::new(),
            last_active: None,
        });
        self.dirty = true;
        n
    }

    /// Deletes workspace `idx`, moving its tabs to the previous one (the next one for index 0).
    /// Refuses to delete the last workspace. The active tab stays active.
    pub fn delete_workspace(&mut self, idx: usize) -> bool {
        if self.workspaces.len() <= 1 || idx >= self.workspaces.len() {
            return false;
        }
        let removed = self.workspaces.remove(idx);
        let target = idx.saturating_sub(1);
        if self.active_workspace == idx {
            self.active_workspace = target;
        } else if self.active_workspace > idx {
            self.active_workspace -= 1;
        }
        for id in removed.tabs {
            let pinned = self.tabs.get(&id).is_some_and(|t| t.pinned);
            let at = if pinned { self.pinned_len(target) } else { self.workspaces[target].tabs.len() };
            self.workspaces[target].tabs.insert(at, id);
        }
        self.dirty = true;
        true
    }

    /// Returns false when `idx` is out of range or already current.
    pub fn set_active_workspace(&mut self, idx: usize) -> bool {
        if idx >= self.workspaces.len() || idx == self.active_workspace {
            return false;
        }
        self.active_workspace = idx;
        self.dirty = true;
        true
    }

    pub fn rename_workspace(&mut self, idx: usize, name: String) {
        if let Some(w) = self.workspaces.get_mut(idx)
            && w.name != name
        {
            w.name = name;
            self.dirty = true;
        }
    }

    pub fn set_workspace_icon(&mut self, idx: usize, icon: String) {
        if let Some(w) = self.workspaces.get_mut(idx)
            && w.icon != icon
        {
            w.icon = icon;
            self.dirty = true;
        }
    }

    pub fn set_workspace_accent(&mut self, idx: usize, accent: [u8; 3]) {
        if let Some(w) = self.workspaces.get_mut(idx)
            && w.accent != accent
        {
            w.accent = accent;
            self.dirty = true;
        }
    }

    /// Every tab id in display order: essentials, then each workspace's tabs.
    pub fn ordered_ids(&self) -> Vec<u64> {
        let mut seen = HashSet::new();
        self.essentials
            .iter()
            .chain(self.workspaces.iter().flat_map(|w| w.tabs.iter()))
            .copied()
            .filter(|id| seen.insert(*id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u64, pinned: bool) -> TabRecord {
        TabRecord {
            id,
            url: format!("https://site{id}.test/"),
            title: format!("T{id}"),
            pinned,
            history: vec![format!("https://a{id}.test/"), format!("https://site{id}.test/")],
            history_index: 1,
        }
    }

    fn ws(id: u64, tabs: Vec<TabRecord>, active: Option<usize>) -> WorkspaceRecord {
        WorkspaceRecord { id, name: format!("W{id}"), icon: String::new(), accent: [1, 2, 3], tabs, active_tab: active }
    }

    /// ws0: pinned 1,2 + 3,4,5 (active 4); ws1: 6; essentials: 9.
    fn model() -> Model {
        Model::from_session(Session {
            workspaces: vec![
                ws(10, vec![rec(1, true), rec(2, true), rec(3, false), rec(4, false), rec(5, false)], Some(3)),
                ws(11, vec![rec(6, false)], None),
            ],
            active_workspace: 0,
            essentials: vec![rec(9, false)],
            window: None,
        })
    }

    fn order(m: &Model, w: usize) -> Vec<u64> {
        m.workspaces[w].tabs.clone()
    }

    #[test]
    fn restore_keeps_active_and_continues_ids() {
        let mut m = model();
        assert_eq!(m.active, Some(4));
        assert!(m.tabs.values().all(|t| t.webview.is_none()));
        assert!(!m.take_dirty());
        assert_eq!(m.alloc_id(), 10);
        assert_eq!(m.alloc_id(), 11);
    }

    #[test]
    fn session_roundtrip() {
        let session = Session {
            workspaces: vec![
                ws(10, vec![rec(1, true), rec(2, false), rec(3, false)], Some(2)),
                ws(11, vec![rec(6, false)], None),
            ],
            active_workspace: 1,
            essentials: vec![rec(9, false)],
            window: None,
        };
        let m = Model::from_session(session.clone());
        assert_eq!(m.to_session(), session);
    }

    #[test]
    fn restore_repairs_bad_input() {
        let m = Model::from_session(Session {
            workspaces: vec![ws(1, vec![rec(1, false), rec(2, true), rec(1, false)], Some(9))],
            active_workspace: 7,
            essentials: vec![rec(1, false)],
            window: None,
        });
        // Duplicate id 1 is kept once (as the essential); pinned stays first; indices clamp.
        assert_eq!(m.essentials, vec![1]);
        assert_eq!(order(&m, 0), vec![2]);
        assert_eq!(m.active_workspace, 0);
        assert_eq!(m.active, None);

        let empty = Model::from_session(Session { workspaces: vec![], ..Session::default() });
        assert_eq!(empty.workspaces.len(), 1);
    }

    #[test]
    fn restored_history_is_clamped_and_synthesized() {
        let mut r = rec(1, false);
        r.history_index = 99;
        let mut bare = rec(2, false);
        bare.history.clear();
        let m = Model::from_session(Session { workspaces: vec![ws(1, vec![r, bare], None)], ..Session::default() });
        assert_eq!(m.tabs[&1].history_index, 1);
        assert_eq!(m.tabs[&2].history, vec!["https://site2.test/".to_string()]);
        assert_eq!(m.tabs[&2].history_index, 0);
    }

    #[test]
    fn close_activates_next_then_previous() {
        let mut m = model();
        let (_, n) = m.remove(4).unwrap();
        assert_eq!(n, Some(5));
        assert_eq!(m.active, None);
        m.set_active(5, Instant::now());
        let (_, n) = m.remove(5).unwrap();
        assert_eq!(n, Some(3));
        m.set_active(3, Instant::now());
        m.remove(2);
        m.remove(1);
        let (_, n) = m.remove(3).unwrap();
        assert_eq!(n, None, "last tab leaves the workspace empty");
        assert!(order(&m, 0).is_empty());
    }

    #[test]
    fn closing_inactive_tab_gives_no_neighbour() {
        let mut m = model();
        let (_, n) = m.remove(3).unwrap();
        assert_eq!(n, None);
        assert_eq!(m.active, Some(4));
    }

    #[test]
    fn closing_last_essential_falls_back_to_workspace() {
        let mut m = model();
        m.set_active(9, Instant::now());
        let (_, n) = m.remove(9).unwrap();
        assert_eq!(n, Some(4), "the workspace's remembered tab");
    }

    #[test]
    fn insert_after_respects_pinned_section() {
        let mut m = model();
        let id = m.alloc_id();
        m.insert_after(Some(4), Tab::new(id, String::new(), Instant::now()));
        assert_eq!(order(&m, 0), vec![1, 2, 3, 4, id, 5]);
        let id2 = m.alloc_id();
        m.insert_after(Some(1), Tab::new(id2, String::new(), Instant::now()));
        assert_eq!(order(&m, 0), vec![1, 2, id2, 3, 4, id, 5], "after a pinned tab = first unpinned slot");
        let id3 = m.alloc_id();
        m.insert_after(Some(9), Tab::new(id3, String::new(), Instant::now()));
        assert_eq!(*m.workspaces[0].tabs.last().unwrap(), id3, "essential/none appends");
    }

    #[test]
    fn move_within_sections_and_across_boundary() {
        let mut m = model();
        // Unpinned 5 to the front of the unpinned section: stays unpinned.
        m.move_tab(5, 2);
        assert_eq!(order(&m, 0), vec![1, 2, 5, 3, 4]);
        assert!(!m.tabs[&5].pinned);
        // Unpinned 4 dropped inside the pinned section becomes pinned.
        m.move_tab(4, 1);
        assert_eq!(order(&m, 0), vec![1, 4, 2, 5, 3]);
        assert!(m.tabs[&4].pinned);
        // Pinned 1 moved past the boundary becomes unpinned.
        m.move_tab(1, 4);
        assert_eq!(order(&m, 0), vec![4, 2, 5, 3, 1]);
        assert!(!m.tabs[&1].pinned);
        // Pinned tab moved to the end of the pinned section stays pinned.
        m.move_tab(4, 1);
        assert_eq!(order(&m, 0), vec![2, 4, 5, 3, 1]);
        assert!(m.tabs[&4].pinned);
        // Out-of-range index clamps.
        m.move_tab(2, 99);
        assert_eq!(*m.workspaces[0].tabs.last().unwrap(), 2);
        assert!(!m.tabs[&2].pinned);
        let pinned = m.pinned_len(0);
        assert!(m.workspaces[0].tabs[..pinned].iter().all(|id| m.tabs[id].pinned));
        assert!(m.workspaces[0].tabs[pinned..].iter().all(|id| !m.tabs[id].pinned));
    }

    #[test]
    fn set_pinned_places_at_boundary() {
        let mut m = model();
        assert!(m.set_pinned(4, true));
        assert_eq!(order(&m, 0), vec![1, 2, 4, 3, 5]);
        assert!(m.set_pinned(1, false));
        assert_eq!(order(&m, 0), vec![2, 4, 1, 3, 5]);
        assert!(!m.set_pinned(3, false), "no change");
        assert!(!m.set_pinned(9, true), "essentials are not pinned");
    }

    #[test]
    fn essentials_roundtrip() {
        let mut m = model();
        assert!(m.set_essential(2, true));
        assert_eq!(m.essentials, vec![9, 2]);
        assert_eq!(order(&m, 0), vec![1, 3, 4, 5]);
        assert!(m.tabs[&2].essential && !m.tabs[&2].pinned);
        assert!(m.set_essential(9, false));
        assert_eq!(order(&m, 0), vec![1, 9, 3, 4, 5], "top of the unpinned tabs");
        assert!(!m.tabs[&9].essential);
        assert!(!m.set_essential(9, false));
    }

    #[test]
    fn essential_reorders_within_essentials() {
        let mut m = model();
        m.set_essential(3, true);
        m.move_tab(3, 0);
        assert_eq!(m.essentials, vec![3, 9]);
    }

    #[test]
    fn move_to_workspace() {
        let mut m = model();
        let out = m.move_to_workspace(4, 1).unwrap();
        assert_eq!(out, MoveOutcome { was_active: true, neighbour: Some(5) });
        assert_eq!(m.active, None);
        assert_eq!(order(&m, 0), vec![1, 2, 3, 5]);
        assert_eq!(order(&m, 1), vec![6, 4]);

        // A pinned tab lands at the end of the target's pinned section.
        m.set_pinned(6, true);
        let out = m.move_to_workspace(1, 1).unwrap();
        assert!(!out.was_active);
        assert_eq!(order(&m, 1), vec![6, 1, 4]);
        assert!(m.tabs[&1].pinned);

        assert_eq!(m.move_to_workspace(1, 1), None, "same workspace");
        assert_eq!(m.move_to_workspace(1, 7), None, "bad workspace");
        assert_eq!(m.move_to_workspace(9, 0), None, "essentials do not move");
    }

    #[test]
    fn new_workspace_names_and_accents() {
        let mut m = model();
        assert_eq!(m.new_workspace(), 2);
        assert_eq!(m.workspaces[2].name, "Workspace 3");
        assert_eq!(m.workspaces[2].accent, [0x22, 0xD3, 0xEE]);
        assert_eq!(m.workspaces[2].id, 12);
        for _ in 0..6 {
            m.new_workspace();
        }
        assert_eq!(m.workspaces[8].name, "Workspace 9");
        assert_eq!(m.workspaces[8].accent, ACCENTS[0], "palette wraps after 8");
        assert!(m.take_dirty());
    }

    #[test]
    fn delete_workspace_moves_tabs_to_previous() {
        let mut m = model();
        m.set_pinned(6, true);
        assert!(m.delete_workspace(1));
        assert_eq!(m.workspaces.len(), 1);
        assert_eq!(order(&m, 0), vec![1, 2, 6, 3, 4, 5], "pinned tab joins the pinned section");
        assert!(!m.delete_workspace(0), "the last workspace stays");
    }

    #[test]
    fn delete_first_workspace_uses_next_and_keeps_active_tab() {
        let mut m = model();
        assert!(m.delete_workspace(0));
        assert_eq!(m.active_workspace, 0);
        assert_eq!(m.workspaces[0].id, 11);
        assert_eq!(order(&m, 0), vec![1, 2, 6, 3, 4, 5]);
        assert_eq!(m.active, Some(4), "the active tab moved along");
    }

    #[test]
    fn delete_non_active_workspace_shifts_active_index() {
        let mut m = model();
        m.new_workspace();
        m.set_active_workspace(2);
        assert!(m.delete_workspace(0));
        assert_eq!(m.active_workspace, 1);
        assert_eq!(m.workspaces[1].id, 12);
    }

    #[test]
    fn workspace_edits_mark_dirty_only_on_change() {
        let mut m = model();
        assert!(!m.take_dirty(), "a restored model is clean");
        m.rename_workspace(0, "W10".into());
        assert!(!m.take_dirty(), "same name: nothing to save");
        m.rename_workspace(0, "Work".into());
        assert!(m.take_dirty());
        m.set_workspace_icon(1, "W".into());
        assert!(m.take_dirty());
        m.set_workspace_accent(1, [9, 9, 9]);
        assert!(m.take_dirty());
        m.rename_workspace(7, "x".into());
        assert!(!m.take_dirty());
    }

    #[test]
    fn set_active_tracks_workspace_and_last_active() {
        let mut m = model();
        assert!(m.set_active(6, Instant::now()));
        assert_eq!(m.active_workspace, 1);
        assert_eq!(m.workspace_last_active(1), Some(6));
        assert!(!m.set_active(404, Instant::now()));
        let s = m.to_session();
        assert_eq!(s.workspaces[1].active_tab, Some(0));
        assert_eq!(s.active_workspace, 1);
    }

    #[test]
    fn ordered_ids_lists_essentials_first() {
        assert_eq!(model().ordered_ids(), vec![9, 1, 2, 3, 4, 5, 6]);
    }

    /// A hand-edited or damaged session file can repeat a tab id. The first record wins, the
    /// repeats are dropped, and every listed id exists exactly once.
    #[test]
    fn duplicate_tab_ids_in_a_session_are_dropped() {
        let m = Model::from_session(Session {
            essentials: vec![rec(1, false), rec(1, false)],
            workspaces: vec![
                ws(10, vec![rec(1, false), rec(2, true), rec(2, false)], Some(0)),
                ws(11, vec![rec(2, false), rec(3, false)], Some(1)),
            ],
            ..Session::default()
        });
        assert_eq!(m.essentials, vec![1]);
        assert_eq!(order(&m, 0), vec![2]);
        assert_eq!(order(&m, 1), vec![3]);
        assert_eq!(m.tabs.len(), 3);
        let mut listed = m.essentials.clone();
        for w in &m.workspaces {
            listed.extend(&w.tabs);
        }
        listed.sort_unstable();
        assert_eq!(listed, vec![1, 2, 3]);
    }

    /// Ids at the top of the range (a damaged or hand-edited file) are renumbered from 1 at load,
    /// so new tabs and workspaces get ids that are not in use.
    #[test]
    fn out_of_range_ids_are_renumbered() {
        let mut m = Model::from_session(Session {
            essentials: vec![rec(u64::MAX, false)],
            workspaces: vec![
                ws(u64::MAX, vec![rec(5, false), rec(u64::MAX, false), rec(u64::MAX - 1, true)], Some(2)),
                ws(u64::MAX, vec![], None),
            ],
            ..Session::default()
        });
        assert_eq!(m.essentials, vec![1]);
        assert_eq!(order(&m, 0), vec![3, 2], "the repeat of the essential is dropped; pinned first");
        assert_eq!(m.tabs[&2].url, "https://site5.test/");
        assert_eq!(m.active, Some(3), "the active tab follows its record");
        assert_eq!((m.workspaces[0].id, m.workspaces[1].id), (1, 2));
        assert_eq!((m.alloc_id(), m.alloc_id()), (4, 5));
        m.new_workspace();
        assert_eq!(m.workspaces[2].id, 3);
    }

    #[test]
    fn ids_below_the_limit_are_kept() {
        let m = Model::from_session(Session {
            workspaces: vec![ws(MAX_ID - 1, vec![rec(MAX_ID - 1, false)], None)],
            ..Session::default()
        });
        assert_eq!(m.peek_id(), MAX_ID);
        assert_eq!(m.workspaces[0].id, MAX_ID - 1);
    }

    #[test]
    fn zoom_steps_and_clamp() {
        assert_eq!(zoom_step(1.0, 1), 1.25);
        assert_eq!(zoom_step(1.0, -1), 0.75);
        assert_eq!(zoom_step(0.5, -1), 0.3, "0.25 clamps to the minimum");
        assert_eq!(zoom_step(0.3, -1), 0.3);
        assert_eq!(zoom_step(0.3, 1), 0.5, "snaps back onto the 25 % grid");
        assert_eq!(zoom_step(2.75, 1), 3.0);
        assert_eq!(zoom_step(3.0, 1), 3.0);
        let mut z = 1.0;
        for _ in 0..8 {
            z = zoom_step(z, 1);
        }
        assert_eq!(z, 3.0);
    }
}
