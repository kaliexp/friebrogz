//! `content_scripts` and `web_accessible_resources` parsing and matching.

use serde_json::Value;
use url::Url;

use crate::pattern::{UrlSet, strip_fragment};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunAt {
    Start,
    End,
    Idle,
}

/// URL filters of one content script entry.
#[derive(Clone, Debug, Default)]
pub struct ScriptMatcher {
    pub matches: UrlSet,
    pub exclude: UrlSet,
    pub include_globs: UrlSet,
    pub exclude_globs: UrlSet,
}

impl ScriptMatcher {
    /// `matches` (fragment stripped) and `include_globs` (full URL, only when present) must
    /// accept the URL; `exclude_matches` and `exclude_globs` must not.
    pub fn is_match(&self, url: &str) -> bool {
        let bare = strip_fragment(url);
        self.matches.any(bare)
            && !self.exclude.any(bare)
            && (self.include_globs.is_empty() || self.include_globs.any(url))
            && !self.exclude_globs.any(url)
    }
}

#[derive(Clone, Debug)]
pub struct ContentScript {
    pub matcher: ScriptMatcher,
    pub js: Vec<String>,
    pub css: Vec<String>,
    pub run_at: RunAt,
    pub all_frames: bool,
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Parses `content_scripts`; entries without any valid match pattern are dropped.
pub fn parse_content_scripts(manifest: &Value) -> Vec<ContentScript> {
    let Some(entries) = manifest.get("content_scripts").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries {
        let matches = UrlSet::from_patterns(&strings(e.get("matches")));
        if matches.is_empty() {
            log::warn!("content script entry without valid matches skipped");
            continue;
        }
        let run_at = match e.get("run_at").and_then(Value::as_str) {
            Some("document_start") => RunAt::Start,
            Some("document_end") => RunAt::End,
            _ => RunAt::Idle,
        };
        out.push(ContentScript {
            matcher: ScriptMatcher {
                matches,
                exclude: UrlSet::from_patterns(&strings(e.get("exclude_matches"))),
                include_globs: UrlSet::from_globs(&strings(e.get("include_globs"))),
                exclude_globs: UrlSet::from_globs(&strings(e.get("exclude_globs"))),
            },
            js: strings(e.get("js")),
            css: strings(e.get("css")),
            run_at,
            all_frames: e
                .get("all_frames")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }
    out
}

#[derive(Clone, Debug)]
struct WarEntry {
    paths: UrlSet,
    /// `None` = any web page (MV2).
    origins: Option<UrlSet>,
    extension_ids: Vec<String>,
}

/// `web_accessible_resources` of one extension.
#[derive(Clone, Debug, Default)]
pub struct WebAccessible {
    entries: Vec<WarEntry>,
}

impl WebAccessible {
    pub fn parse(manifest: &Value) -> WebAccessible {
        let mut entries = Vec::new();
        let Some(list) = manifest
            .get("web_accessible_resources")
            .and_then(Value::as_array)
        else {
            return WebAccessible::default();
        };
        let legacy: Vec<String> = list
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        if !legacy.is_empty() {
            entries.push(WarEntry {
                paths: UrlSet::from_path_globs(&legacy),
                origins: None,
                extension_ids: Vec::new(),
            });
        }
        for obj in list.iter().filter(|x| x.is_object()) {
            entries.push(WarEntry {
                paths: UrlSet::from_path_globs(&strings(obj.get("resources"))),
                origins: Some(UrlSet::from_patterns(&strings(obj.get("matches")))),
                extension_ids: strings(obj.get("extension_ids")),
            });
        }
        WebAccessible { entries }
    }

    /// True when `rel_path` (no leading slash) may be loaded by `initiator`.
    pub fn allows(&self, rel_path: &str, initiator: &Url) -> bool {
        let origin = initiator.origin();
        let origin_url = origin
            .is_tuple()
            .then(|| format!("{}/", origin.ascii_serialization()));
        let ext_initiator = (initiator.scheme() == "chrome-extension")
            .then(|| initiator.host_str())
            .flatten();
        self.entries.iter().any(|e| {
            if !e.paths.any(rel_path) {
                return false;
            }
            match &e.origins {
                None => true,
                Some(origins) => {
                    origin_url.as_deref().is_some_and(|o| origins.any(o))
                        || ext_initiator
                            .is_some_and(|id| e.extension_ids.iter().any(|x| x == "*" || x == id))
                }
            }
        })
    }
}
