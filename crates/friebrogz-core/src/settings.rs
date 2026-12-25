//! User settings, stored as JSON.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fsutil;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Ru,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProcessMode {
    #[default]
    Multi,
    Single,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MemorySettings {
    pub max_live_tabs: u32,
    pub unload_after_secs: u64,
    pub unload_on_pressure: bool,
}

impl Default for MemorySettings {
    fn default() -> Self {
        MemorySettings { max_live_tabs: 4, unload_after_secs: 600, unload_on_pressure: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AdblockSettings {
    pub enabled: bool,
    pub cosmetic: bool,
    pub disabled_lists: Vec<String>,
    pub enabled_lists: Vec<String>,
    pub custom_list_urls: Vec<String>,
    pub site_exceptions: Vec<String>,
    pub update_interval_hours: u64,
}

impl Default for AdblockSettings {
    fn default() -> Self {
        AdblockSettings {
            enabled: true,
            cosmetic: true,
            disabled_lists: Vec::new(),
            enabled_lists: Vec::new(),
            custom_list_urls: Vec::new(),
            site_exceptions: Vec::new(),
            update_interval_hours: 96,
        }
    }
}

pub const SIDEBAR_WIDTH_MIN: f32 = 180.0;
pub const SIDEBAR_WIDTH_MAX: f32 = 420.0;
const SIDEBAR_WIDTH_DEFAULT: f32 = 248.0;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct UiSettings {
    pub theme: Theme,
    pub compact_mode: bool,
    pub sidebar_width: f32,
    /// Ambient UI animations (sparkles, shimmer). Off = no repaints while idle.
    pub effects: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings { theme: Theme::System, compact_mode: false, sidebar_width: SIDEBAR_WIDTH_DEFAULT, effects: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub search_engine: String,
    pub process_mode: ProcessMode,
    pub restore_session: bool,
    pub javascript_jit: bool,
    pub memory: MemorySettings,
    pub adblock: AdblockSettings,
    pub ui: UiSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: Language::Auto,
            search_engine: DEFAULT_SEARCH_ENGINE.to_string(),
            process_mode: ProcessMode::Multi,
            restore_session: true,
            javascript_jit: true,
            memory: MemorySettings::default(),
            adblock: AdblockSettings::default(),
            ui: UiSettings::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchEngine {
    pub id: &'static str,
    pub name: &'static str,
    /// Contains a `{query}` placeholder.
    pub template: &'static str,
}

const DEFAULT_SEARCH_ENGINE: &str = "duckduckgo";

pub const SEARCH_ENGINES: &[SearchEngine] = &[
    SearchEngine { id: "duckduckgo", name: "DuckDuckGo", template: "https://duckduckgo.com/?q={query}" },
    SearchEngine { id: "google", name: "Google", template: "https://www.google.com/search?q={query}" },
    SearchEngine { id: "yandex", name: "Yandex", template: "https://yandex.ru/search/?text={query}" },
    SearchEngine { id: "bing", name: "Bing", template: "https://www.bing.com/search?q={query}" },
    SearchEngine { id: "startpage", name: "Startpage", template: "https://www.startpage.com/do/search?q={query}" },
];

impl Settings {
    /// Missing file gives defaults. A corrupt file is renamed to `<name>.bak` and defaults are returned.
    pub fn load(path: &Path) -> Settings {
        let mut settings: Settings = fsutil::read_json(path).unwrap_or_default();
        let w = settings.ui.sidebar_width;
        settings.ui.sidebar_width = if w.is_nan() {
            SIDEBAR_WIDTH_DEFAULT
        } else {
            w.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX)
        };
        settings
    }

    /// Atomic: writes `<path>.tmp`, fsyncs, renames.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fsutil::write_json(path, self)
    }

    /// Template for the selected engine; unknown ids use DuckDuckGo.
    pub fn search_template(&self) -> &'static str {
        SEARCH_ENGINES
            .iter()
            .find(|e| e.id == self.search_engine)
            .map_or(SEARCH_ENGINES[0].template, |e| e.template)
    }

    /// `Auto` follows the system locale: `ru*` gives `Ru`, anything else `En`.
    pub fn resolved_language(&self) -> Language {
        match self.language {
            Language::Auto => match sys_locale::get_locale() {
                Some(l) if l.to_ascii_lowercase().starts_with("ru") => Language::Ru,
                _ => Language::En,
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_file_gives_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Settings::load(&tmp.path().join("settings.json"));
        assert_eq!(s, Settings::default());
        assert_eq!(s.search_engine, "duckduckgo");
        assert_eq!(s.memory.max_live_tabs, 4);
        assert_eq!(s.adblock.update_interval_hours, 96);
        assert_eq!(s.ui.sidebar_width, 248.0);
    }

    #[test]
    fn roundtrip_leaves_no_tmp() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut s = Settings::default();
        s.language = Language::Ru;
        s.process_mode = ProcessMode::Single;
        s.ui.theme = Theme::Dark;
        s.adblock.site_exceptions.push("example.com".into());
        s.save(&path).unwrap();
        assert!(!tmp.path().join("settings.json.tmp").exists());
        assert_eq!(Settings::load(&path), s);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"ru\"") && raw.contains("\"single\"") && raw.contains("\"dark\""));
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(!path.exists());
        assert_eq!(fs::read(tmp.path().join("settings.json.bak")).unwrap(), b"{ not json");
    }

    #[test]
    fn file_with_a_utf8_bom_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"search_engine":"google","ui":{"compact_mode":true}}"#);
        fs::write(&path, bytes).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.search_engine, "google");
        assert!(s.ui.compact_mode);
        assert!(path.exists(), "the file is kept, not moved to .bak");
    }

    #[test]
    fn partial_file_fills_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        fs::write(&path, br#"{"memory":{"max_live_tabs":9},"ui":{"compact_mode":true}}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.memory.max_live_tabs, 9);
        assert_eq!(s.memory.unload_after_secs, 600);
        assert!(s.ui.compact_mode);
        assert_eq!(s.ui.sidebar_width, 248.0);
        assert!(s.restore_session);
    }

    #[test]
    fn sidebar_width_is_clamped() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        for (input, expected) in [(50.0, 180.0), (9000.0, 420.0), (300.0, 300.0)] {
            let mut s = Settings::default();
            s.ui.sidebar_width = input;
            s.save(&path).unwrap();
            assert_eq!(Settings::load(&path).ui.sidebar_width, expected);
        }
    }

    #[test]
    fn unknown_engine_kept_but_template_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        fs::write(&path, br#"{"search_engine":"nope"}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.search_engine, "nope");
        assert_eq!(s.search_template(), "https://duckduckgo.com/?q={query}");
    }

    #[test]
    fn engine_templates() {
        let expect = [
            ("duckduckgo", "https://duckduckgo.com/?q={query}"),
            ("google", "https://www.google.com/search?q={query}"),
            ("yandex", "https://yandex.ru/search/?text={query}"),
            ("bing", "https://www.bing.com/search?q={query}"),
            ("startpage", "https://www.startpage.com/do/search?q={query}"),
        ];
        assert_eq!(SEARCH_ENGINES.len(), expect.len());
        for (id, template) in expect {
            let s = Settings { search_engine: id.into(), ..Settings::default() };
            assert_eq!(s.search_template(), template);
        }
    }

    #[test]
    fn explicit_language_is_not_resolved() {
        let s = Settings { language: Language::Ru, ..Settings::default() };
        assert_eq!(s.resolved_language(), Language::Ru);
        let s = Settings { language: Language::En, ..Settings::default() };
        assert_eq!(s.resolved_language(), Language::En);
        let auto = Settings::default().resolved_language();
        assert!(auto == Language::En || auto == Language::Ru);
    }
}
