//! Visited-page history with frecency ranking, used for address bar suggestions.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::fsutil;

/// Entries beyond this count are evicted, lowest frecency first.
pub const MAX_ENTRIES: usize = 10_000;

const DAY: u64 = 86_400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Entry {
    url: String,
    #[serde(default)]
    title: String,
    visit_count: u32,
    last_visit: u64,
}

/// `visit_count` times a weight that decays with the age of the last visit.
pub fn frecency(visit_count: u32, last_visit: u64, now_unix: u64) -> u64 {
    let days = now_unix.saturating_sub(last_visit) / DAY;
    let weight = match days {
        0..=3 => 100,
        4..=13 => 70,
        14..=30 => 50,
        31..=89 => 30,
        _ => 10,
    };
    u64::from(visit_count) * weight
}

#[derive(Debug, Default)]
pub struct History {
    entries: HashMap<String, Entry>,
}

/// URL without scheme and a leading `www.`, lowercased.
fn display_form(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.strip_prefix("www.").unwrap_or(rest).to_lowercase()
}

fn host_of(display: &str) -> &str {
    display.split(['/', '?', '#']).next().unwrap_or(display)
}

impl History {
    /// Missing or unreadable file gives an empty history.
    pub fn load(path: &Path) -> History {
        let list: Vec<Entry> = fsutil::read_json(path).unwrap_or_default();
        let mut entries = HashMap::with_capacity(list.len());
        for e in list {
            entries.insert(e.url.clone(), e);
        }
        History { entries }
    }

    /// Atomic: writes `<path>.tmp`, fsyncs, renames.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut list: Vec<&Entry> = self.entries.values().collect();
        list.sort_by(|a, b| a.url.cmp(&b.url));
        fsutil::write_json(path, &list)
    }

    /// Counts a visit. Only http and https URLs are recorded; the fragment is dropped.
    pub fn record_visit(&mut self, url: &str, title: &str, now_unix: u64) {
        let Some(key) = normalize(url) else { return };
        let entry = self.entries.entry(key.clone()).or_insert_with(|| Entry {
            url: key.clone(),
            title: String::new(),
            visit_count: 0,
            last_visit: now_unix,
        });
        entry.visit_count = entry.visit_count.saturating_add(1);
        entry.last_visit = now_unix;
        if !title.is_empty() {
            entry.title = title.to_string();
        }
        if self.entries.len() > MAX_ENTRIES {
            self.evict(&key, now_unix);
        }
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(entry) = normalize(url).and_then(|k| self.entries.get_mut(&k)) {
            entry.title = title.to_string();
        }
    }

    /// Case-insensitive match against the URL (scheme and `www.` stripped) or title.
    /// Host-prefix matches first, then by frecency. An empty query gives no suggestions.
    pub fn suggest(&self, query: &str, limit: usize, now_unix: u64) -> Vec<Suggestion> {
        let q = query.trim().to_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut hits: Vec<(bool, u64, u64, &Entry)> = self
            .entries
            .values()
            .filter_map(|e| {
                let display = display_form(&e.url);
                let host_prefix = host_of(&display).starts_with(&q);
                if host_prefix || display.contains(&q) || e.title.to_lowercase().contains(&q) {
                    Some((host_prefix, frecency(e.visit_count, e.last_visit, now_unix), e.last_visit, e))
                } else {
                    None
                }
            })
            .collect();
        hits.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.cmp(&a.2))
                .then_with(|| a.3.url.cmp(&b.3.url))
        });
        hits.into_iter()
            .take(limit)
            .map(|(_, _, _, e)| Suggestion { url: e.url.clone(), title: e.title.clone() })
            .collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Evicts down to `MAX_ENTRIES`, never the entry for `keep` (the one just recorded).
    fn evict(&mut self, keep: &str, now_unix: u64) {
        while self.entries.len() > MAX_ENTRIES {
            let worst = self
                .entries
                .values()
                .filter(|e| e.url != keep)
                .min_by(|a, b| {
                    let fa = frecency(a.visit_count, a.last_visit, now_unix);
                    let fb = frecency(b.visit_count, b.last_visit, now_unix);
                    fa.cmp(&fb).then(a.last_visit.cmp(&b.last_visit)).then_with(|| a.url.cmp(&b.url))
                })
                .map(|e| e.url.clone());
            match worst {
                Some(url) => {
                    self.entries.remove(&url);
                }
                None => break,
            }
        }
    }
}

fn normalize(url: &str) -> Option<String> {
    let mut parsed = Url::parse(url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    parsed.set_fragment(None);
    Some(parsed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn frecency_buckets() {
        let f = |days: u64| frecency(2, NOW - days * DAY, NOW);
        assert_eq!(f(0), 200);
        assert_eq!(f(3), 200);
        assert_eq!(f(4), 140);
        assert_eq!(f(13), 140);
        assert_eq!(f(14), 100);
        assert_eq!(f(30), 100);
        assert_eq!(f(31), 60);
        assert_eq!(f(89), 60);
        assert_eq!(f(90), 20);
        assert_eq!(f(1000), 20);
        // a visit stamped in the future counts as fresh
        assert_eq!(frecency(1, NOW + 50, NOW), 100);
    }

    #[test]
    fn ignores_non_http_urls() {
        let mut h = History::default();
        for u in ["about:blank", "file:///tmp/x", "data:text/plain,hi", "chrome-extension://abc/p.html", "not a url", ""] {
            h.record_visit(u, "t", NOW);
        }
        assert_eq!(h.len(), 0);
        h.record_visit("https://example.com/a#frag", "A", NOW);
        h.record_visit("https://example.com/a#other", "", NOW + 1);
        assert_eq!(h.len(), 1);
        assert_eq!(h.entries["https://example.com/a"].visit_count, 2);
        assert_eq!(h.entries["https://example.com/a"].title, "A");
    }

    #[test]
    fn set_title_updates_existing_only() {
        let mut h = History::default();
        h.record_visit("https://a.com/", "", NOW);
        h.set_title("https://a.com/", "Site A");
        h.set_title("https://b.com/", "Ghost");
        assert_eq!(h.len(), 1);
        assert_eq!(h.suggest("a.com", 5, NOW)[0].title, "Site A");
    }

    #[test]
    fn suggest_matches_url_and_title_case_insensitively() {
        let mut h = History::default();
        h.record_visit("https://www.Rust-lang.org/learn", "Learn Rust", NOW);
        h.record_visit("https://example.com/", "Rusty Things", NOW);
        h.record_visit("https://other.net/", "Other", NOW);
        let urls: Vec<_> = h.suggest("RUST", 10, NOW).into_iter().map(|s| s.url).collect();
        assert_eq!(urls.len(), 2);
        assert!(urls.contains(&"https://www.rust-lang.org/learn".to_string()));
        assert!(urls.contains(&"https://example.com/".to_string()));
        // scheme is stripped from matching
        assert!(h.suggest("https", 10, NOW).is_empty());
        assert!(h.suggest("", 10, NOW).is_empty());
        assert!(h.suggest("rust", 0, NOW).is_empty());
    }

    #[test]
    fn host_prefix_ranks_first_then_frecency() {
        let mut h = History::default();
        for _ in 0..20 {
            h.record_visit("https://blog.example.org/post/git-intro", "Git intro", NOW);
        }
        h.record_visit("https://github.com/", "GitHub", NOW);
        h.record_visit("https://www.gitlab.com/", "GitLab", NOW);
        h.record_visit("https://www.gitlab.com/", "GitLab", NOW);
        let urls: Vec<_> = h.suggest("git", 10, NOW).into_iter().map(|s| s.url).collect();
        assert_eq!(
            urls,
            vec!["https://www.gitlab.com/", "https://github.com/", "https://blog.example.org/post/git-intro"]
        );
        assert_eq!(h.suggest("git", 2, NOW).len(), 2);
    }

    #[test]
    fn recent_visit_outranks_stale_with_same_count() {
        let mut h = History::default();
        h.record_visit("https://old.com/x", "x", NOW - 200 * DAY);
        h.record_visit("https://new.com/x", "x", NOW);
        let urls: Vec<_> = h.suggest("x", 10, NOW).into_iter().map(|s| s.url).collect();
        assert_eq!(urls, vec!["https://new.com/x", "https://old.com/x"]);
    }

    #[test]
    fn eviction_drops_lowest_frecency() {
        let mut h = History::default();
        // one popular stale entry, then stale single-visit entries up to the cap
        for _ in 0..5 {
            h.record_visit("https://popular.com/", "", NOW - 100 * DAY);
        }
        for i in 0..MAX_ENTRIES - 1 {
            h.record_visit(&format!("https://site{i}.com/"), "", NOW - 100 * DAY);
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        h.record_visit("https://fresh.com/", "", NOW);
        assert_eq!(h.len(), MAX_ENTRIES);
        assert!(h.entries.contains_key("https://fresh.com/"));
        assert!(h.entries.contains_key("https://popular.com/"));
    }

    #[test]
    fn save_load_roundtrip_and_corrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.json");
        assert_eq!(History::load(&path).len(), 0);
        let mut h = History::default();
        h.record_visit("https://a.com/", "A", NOW);
        h.record_visit("https://a.com/", "A", NOW + 5);
        h.record_visit("http://b.com/x?y=1", "B", NOW);
        h.save(&path).unwrap();
        assert!(!tmp.path().join("history.json.tmp").exists());
        let l = History::load(&path);
        assert_eq!(l.entries, h.entries);
        assert_eq!(l.entries["https://a.com/"].visit_count, 2);

        std::fs::write(&path, b"[[[").unwrap();
        assert_eq!(History::load(&path).len(), 0);
        let mut c = l;
        c.clear();
        assert!(c.is_empty());
    }
}
