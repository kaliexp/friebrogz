//! Workspaces, tabs and window geometry that survive a restart.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fsutil;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TabRecord {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub history: Vec<String>,
    pub history_index: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Workspace {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub accent: [u8; 3],
    pub tabs: Vec<TabRecord>,
    pub active_tab: Option<usize>,
}

impl Default for Workspace {
    fn default() -> Self {
        Workspace {
            id: 1,
            name: "Main".to_string(),
            icon: String::new(),
            accent: [94, 129, 244],
            tabs: Vec::new(),
            active_tab: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Session {
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    pub essentials: Vec<TabRecord>,
    pub window: Option<WindowGeometry>,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            workspaces: vec![Workspace::default()],
            active_workspace: 0,
            essentials: Vec::new(),
            window: None,
        }
    }
}

fn clamp_tab(tab: &mut TabRecord) {
    tab.history_index = tab.history_index.min(tab.history.len().saturating_sub(1));
}

impl Session {
    /// Missing or corrupt (renamed to `<name>.bak`) gives the default session. Indices are clamped.
    pub fn load(path: &Path) -> Session {
        let mut s: Session = fsutil::read_json(path).unwrap_or_default();
        if s.workspaces.is_empty() {
            s.workspaces.push(Workspace::default());
        }
        s.active_workspace = s.active_workspace.min(s.workspaces.len() - 1);
        for ws in &mut s.workspaces {
            ws.tabs.iter_mut().for_each(clamp_tab);
            ws.active_tab = match ws.active_tab {
                Some(_) if ws.tabs.is_empty() => None,
                Some(i) => Some(i.min(ws.tabs.len() - 1)),
                None => None,
            };
        }
        s.essentials.iter_mut().for_each(clamp_tab);
        s
    }

    /// Atomic: writes `<path>.tmp`, fsyncs, renames.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fsutil::write_json(path, self)
    }

    /// Highest tab id over all workspaces and essentials, 0 if there are no tabs.
    pub fn max_tab_id(&self) -> u64 {
        self.workspaces
            .iter()
            .flat_map(|w| w.tabs.iter())
            .chain(self.essentials.iter())
            .map(|t| t.id)
            .max()
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tab(id: u64) -> TabRecord {
        TabRecord { id, url: format!("https://e{id}.com/"), ..TabRecord::default() }
    }

    #[test]
    fn default_has_main_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Session::load(&tmp.path().join("session.json"));
        assert_eq!(s.workspaces.len(), 1);
        let w = &s.workspaces[0];
        assert_eq!((w.id, w.name.as_str(), w.icon.as_str(), w.accent), (1, "Main", "", [94, 129, 244]));
        assert!(w.tabs.is_empty() && w.active_tab.is_none());
        assert_eq!(s.max_tab_id(), 0);
    }

    #[test]
    fn roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let mut s = Session::default();
        s.workspaces[0].tabs = vec![tab(3), tab(7)];
        s.workspaces[0].active_tab = Some(1);
        s.essentials = vec![tab(12)];
        s.window = Some(WindowGeometry { x: -5, y: 10, width: 1280, height: 800, maximized: true });
        s.save(&path).unwrap();
        assert!(!tmp.path().join("session.json.tmp").exists());
        assert_eq!(Session::load(&path), s);
        assert_eq!(s.max_tab_id(), 12);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        fs::write(&path, b"\x00garbage").unwrap();
        assert_eq!(Session::load(&path), Session::default());
        assert!(!path.exists());
        assert!(tmp.path().join("session.json.bak").exists());
    }

    #[test]
    fn indices_are_clamped() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let mut s = Session::default();
        s.active_workspace = 9;
        let mut t = tab(1);
        t.history = vec!["a".into(), "b".into()];
        t.history_index = 40;
        s.workspaces[0].tabs = vec![t];
        s.workspaces[0].active_tab = Some(5);
        s.save(&path).unwrap();
        let l = Session::load(&path);
        assert_eq!(l.active_workspace, 0);
        assert_eq!(l.workspaces[0].active_tab, Some(0));
        assert_eq!(l.workspaces[0].tabs[0].history_index, 1);
    }

    #[test]
    fn empty_workspaces_and_stale_active_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        fs::write(&path, br#"{"workspaces":[]}"#).unwrap();
        assert_eq!(Session::load(&path).workspaces.len(), 1);
        fs::write(&path, br#"{"workspaces":[{"id":4,"active_tab":2}]}"#).unwrap();
        let s = Session::load(&path);
        assert_eq!(s.workspaces[0].id, 4);
        assert_eq!(s.workspaces[0].active_tab, None);
    }

    #[test]
    fn max_tab_id_spans_workspaces_and_essentials() {
        let mut s = Session::default();
        s.workspaces.push(Workspace { id: 2, tabs: vec![tab(40)], ..Workspace::default() });
        s.workspaces[0].tabs = vec![tab(5)];
        s.essentials = vec![tab(9)];
        assert_eq!(s.max_tab_id(), 40);
    }
}
