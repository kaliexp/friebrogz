//! The browser's tab list as extensions see it: the Chrome `Tab` object, `tabs.query` filters
//! and the `tabs.on*` events derived from two snapshots.

use serde_json::{Map, Value, json};

use crate::pattern::{UrlSet, compile_match_pattern, strip_fragment};
use crate::rpc::string_list;

/// There is one browser window.
pub const WINDOW_ID: i64 = 1;
pub const WINDOW_ID_CURRENT: i64 = -2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabEntry {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub active: bool,
    pub pinned: bool,
    pub audible: bool,
    /// The tab has a WebView. An unloaded (discarded) tab has none.
    pub loaded: bool,
    pub loading: bool,
}

fn status(t: &TabEntry) -> &'static str {
    if !t.loaded {
        "unloaded"
    } else if t.loading {
        "loading"
    } else {
        "complete"
    }
}

impl TabEntry {
    /// Chrome's `Tab` object. `index` is the position in the tab strip.
    pub fn to_json(&self, index: usize) -> Value {
        json!({
            "id": self.id,
            "index": index,
            "windowId": WINDOW_ID,
            "groupId": -1,
            "active": self.active,
            "highlighted": self.active,
            "pinned": self.pinned,
            "audible": self.audible,
            "discarded": !self.loaded,
            "autoDiscardable": true,
            "mutedInfo": { "muted": false },
            "incognito": false,
            "status": status(self),
            "url": self.url,
            "title": self.title,
            "favIconUrl": "",
        })
    }
}

/// Position-aware `Tab` objects of a whole snapshot.
pub fn tab_jsons(tabs: &[TabEntry]) -> Vec<Value> {
    tabs.iter().enumerate().map(|(i, t)| t.to_json(i)).collect()
}

fn opt_bool(q: &Value, key: &str) -> Result<Option<bool>, String> {
    match q.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("Invalid value for {key}")),
    }
}

/// `tabs.query(queryInfo)`: matching `Tab` objects in strip order. Unknown properties are
/// ignored; invalid URL patterns are an error, as in Chrome.
pub fn query(tabs: &[TabEntry], q: &Value) -> Result<Vec<Value>, String> {
    let active = opt_bool(q, "active")?;
    let pinned = opt_bool(q, "pinned")?;
    let audible = opt_bool(q, "audible")?;
    let muted = opt_bool(q, "muted")?;
    let highlighted = opt_bool(q, "highlighted")?;
    let discarded = opt_bool(q, "discarded")?;
    let current = opt_bool(q, "currentWindow")?;
    let last_focused = opt_bool(q, "lastFocusedWindow")?;
    let wanted_status = q.get("status").and_then(Value::as_str);
    let index = q.get("index").and_then(Value::as_u64);
    let window_id = q.get("windowId").and_then(Value::as_i64);
    let window_type = q.get("windowType").and_then(Value::as_str);

    // The only window is the current and last focused one.
    if current == Some(false) || last_focused == Some(false) {
        return Ok(Vec::new());
    }
    if window_id.is_some_and(|w| w != WINDOW_ID && w != WINDOW_ID_CURRENT) {
        return Ok(Vec::new());
    }
    if window_type.is_some_and(|w| w != "normal") {
        return Ok(Vec::new());
    }
    if muted == Some(true) {
        return Ok(Vec::new());
    }

    let urls = string_list(q.get("url"))?;
    for u in &urls {
        compile_match_pattern(u).map_err(|e| format!("Invalid url pattern '{u}': {e}"))?;
    }
    let url_set = (!urls.is_empty()).then(|| UrlSet::from_patterns(&urls));
    let titles = string_list(q.get("title"))?;
    let title_set = (!titles.is_empty()).then(|| UrlSet::from_globs(&titles));

    Ok(tabs
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            active.is_none_or(|a| a == t.active)
                && highlighted.is_none_or(|h| h == t.active)
                && pinned.is_none_or(|p| p == t.pinned)
                && audible.is_none_or(|a| a == t.audible)
                && discarded.is_none_or(|d| d == !t.loaded)
                && wanted_status.is_none_or(|s| s == status(t))
                && index.is_none_or(|n| n == *i as u64)
                && url_set.as_ref().is_none_or(|s| s.any(strip_fragment(&t.url)))
                && title_set.as_ref().is_none_or(|s| s.any(&t.title))
        })
        .map(|(i, t)| t.to_json(i))
        .collect())
}

#[derive(Clone, Debug, PartialEq)]
pub enum TabEvent {
    Created(Value),
    /// `tabs.onUpdated(tabId, changeInfo, tab)`.
    Updated { id: u64, change: Value, tab: Value },
    Activated { id: u64, previous: Option<u64> },
    Removed(u64),
}

impl TabEvent {
    /// Event name and arguments as delivered to extension listeners.
    pub fn to_event(&self) -> (&'static str, Value) {
        match self {
            TabEvent::Created(tab) => ("tabs.onCreated", json!([tab])),
            TabEvent::Updated { id, change, tab } => ("tabs.onUpdated", json!([id, change, tab])),
            TabEvent::Activated { id, previous } => {
                let mut info = json!({ "tabId": id, "windowId": WINDOW_ID });
                if let Some(p) = previous {
                    info["previousTabId"] = json!(p);
                }
                ("tabs.onActivated", json!([info]))
            }
            TabEvent::Removed(id) => (
                "tabs.onRemoved",
                json!([id, { "windowId": WINDOW_ID, "isWindowClosing": false }]),
            ),
        }
    }
}

/// Events that turn snapshot `old` into `new`: removals, creations, updates, then activation.
pub fn diff(old: &[TabEntry], new: &[TabEntry]) -> Vec<TabEvent> {
    let mut out = Vec::new();
    for t in old {
        if !new.iter().any(|n| n.id == t.id) {
            out.push(TabEvent::Removed(t.id));
        }
    }
    let (mut created, mut updated) = (Vec::new(), Vec::new());
    for (i, t) in new.iter().enumerate() {
        let Some(before) = old.iter().find(|o| o.id == t.id) else {
            created.push(TabEvent::Created(t.to_json(i)));
            continue;
        };
        let mut change = Map::new();
        if before.url != t.url {
            change.insert("url".into(), json!(t.url));
        }
        if before.title != t.title {
            change.insert("title".into(), json!(t.title));
        }
        if before.pinned != t.pinned {
            change.insert("pinned".into(), json!(t.pinned));
        }
        if before.audible != t.audible {
            change.insert("audible".into(), json!(t.audible));
        }
        if before.loaded != t.loaded {
            change.insert("discarded".into(), json!(!t.loaded));
        }
        if status(before) != status(t) {
            change.insert("status".into(), json!(status(t)));
        }
        if !change.is_empty() {
            updated.push(TabEvent::Updated { id: t.id, change: Value::Object(change), tab: t.to_json(i) });
        }
    }
    out.extend(created);
    out.extend(updated);
    let was = old.iter().find(|t| t.active).map(|t| t.id);
    if let Some(now) = new.iter().find(|t| t.active).map(|t| t.id)
        && was != Some(now)
    {
        out.push(TabEvent::Activated { id: now, previous: was.filter(|p| new.iter().any(|n| n.id == *p)) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, url: &str) -> TabEntry {
        TabEntry {
            id,
            url: url.into(),
            title: format!("Title {id}"),
            active: false,
            pinned: false,
            audible: false,
            loaded: true,
            loading: false,
        }
    }

    fn strip() -> Vec<TabEntry> {
        let mut a = tab(1, "https://a.test/page#frag");
        a.pinned = true;
        let mut b = tab(2, "https://b.test/x");
        b.active = true;
        b.audible = true;
        let mut c = tab(3, "http://c.test/");
        c.loaded = false;
        vec![a, b, c]
    }

    fn ids(v: &[Value]) -> Vec<u64> {
        v.iter().map(|t| t["id"].as_u64().unwrap()).collect()
    }

    #[test]
    fn tab_object_has_chromes_shape() {
        let t = strip()[1].to_json(1);
        assert_eq!(t["id"], 2);
        assert_eq!(t["index"], 1);
        assert_eq!(t["windowId"], 1);
        assert_eq!(t["active"], true);
        assert_eq!(t["status"], "complete");
        assert_eq!(t["url"], "https://b.test/x");
        assert_eq!(strip()[2].to_json(2)["status"], "unloaded");
        assert_eq!(strip()[2].to_json(2)["discarded"], true);
    }

    #[test]
    fn query_filters_by_state() {
        let tabs = strip();
        assert_eq!(ids(&query(&tabs, &json!({})).unwrap()), [1, 2, 3]);
        assert_eq!(ids(&query(&tabs, &json!({"active": true, "currentWindow": true})).unwrap()), [2]);
        assert_eq!(ids(&query(&tabs, &json!({"active": false})).unwrap()), [1, 3]);
        assert_eq!(ids(&query(&tabs, &json!({"pinned": true})).unwrap()), [1]);
        assert_eq!(ids(&query(&tabs, &json!({"audible": true})).unwrap()), [2]);
        assert_eq!(ids(&query(&tabs, &json!({"discarded": true})).unwrap()), [3]);
        assert_eq!(ids(&query(&tabs, &json!({"status": "unloaded"})).unwrap()), [3]);
        assert_eq!(ids(&query(&tabs, &json!({"index": 1})).unwrap()), [2]);
        assert_eq!(ids(&query(&tabs, &json!({"highlighted": true})).unwrap()), [2]);
        assert!(query(&tabs, &json!({"muted": true})).unwrap().is_empty());
    }

    #[test]
    fn query_has_exactly_one_window() {
        let tabs = strip();
        assert_eq!(query(&tabs, &json!({"windowId": 1})).unwrap().len(), 3);
        assert_eq!(query(&tabs, &json!({"windowId": -2})).unwrap().len(), 3);
        assert!(query(&tabs, &json!({"windowId": 2})).unwrap().is_empty());
        assert!(query(&tabs, &json!({"currentWindow": false})).unwrap().is_empty());
        assert!(query(&tabs, &json!({"lastFocusedWindow": false})).unwrap().is_empty());
        assert!(query(&tabs, &json!({"windowType": "popup"})).unwrap().is_empty());
        assert_eq!(query(&tabs, &json!({"windowType": "normal"})).unwrap().len(), 3);
    }

    #[test]
    fn query_matches_url_patterns_ignoring_fragments_and_title_globs() {
        let tabs = strip();
        assert_eq!(ids(&query(&tabs, &json!({"url": "https://a.test/*"})).unwrap()), [1]);
        assert_eq!(ids(&query(&tabs, &json!({"url": ["https://a.test/page", "http://c.test/"]})).unwrap()), [1, 3]);
        assert_eq!(ids(&query(&tabs, &json!({"url": "<all_urls>"})).unwrap()), [1, 2, 3]);
        assert_eq!(ids(&query(&tabs, &json!({"url": "*://*/x"})).unwrap()), [2]);
        assert_eq!(ids(&query(&tabs, &json!({"title": "Title 3"})).unwrap()), [3]);
        assert_eq!(ids(&query(&tabs, &json!({"title": "Title *", "active": true})).unwrap()), [2]);
        assert!(query(&tabs, &json!({"url": "https://nope.test/*"})).unwrap().is_empty());
    }

    #[test]
    fn query_rejects_bad_input() {
        let tabs = strip();
        assert!(query(&tabs, &json!({"url": "not a pattern"})).unwrap_err().starts_with("Invalid url pattern"));
        assert!(query(&tabs, &json!({"active": "yes"})).is_err());
        assert!(query(&tabs, &json!({"url": 5})).is_err());
    }

    #[test]
    fn diff_reports_creation_update_activation_and_removal() {
        let old = strip();
        let mut new = strip();
        new.remove(0);
        let mut d = tab(4, "https://d.test/");
        d.active = true;
        new[0].active = false;
        new.push(d);
        new[1].url = "https://c.test/".into();
        new[1].loaded = true;
        new[1].loading = true;

        let events = diff(&old, &new);
        assert_eq!(events[0], TabEvent::Removed(1));
        assert!(matches!(&events[1], TabEvent::Created(t) if t["id"] == 4 && t["index"] == 2));
        assert!(matches!(&events[2], TabEvent::Updated { id: 3, change, .. }
            if change["url"] == "https://c.test/" && change["discarded"] == false && change["status"] == "loading"));
        assert_eq!(events[3], TabEvent::Activated { id: 4, previous: Some(2) });
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn diff_is_quiet_when_nothing_changed_and_forgets_removed_previous_tab() {
        assert!(diff(&strip(), &strip()).is_empty());
        let old = strip();
        let mut new = vec![old[0].clone(), old[2].clone()];
        new[0].active = true;
        let events = diff(&old, &new);
        assert_eq!(events, vec![TabEvent::Removed(2), TabEvent::Activated { id: 1, previous: None }]);
    }

    #[test]
    fn events_have_chromes_argument_shapes() {
        let (name, args) = TabEvent::Removed(5).to_event();
        assert_eq!(name, "tabs.onRemoved");
        assert_eq!(args, json!([5, {"windowId": 1, "isWindowClosing": false}]));
        let (name, args) = TabEvent::Activated { id: 2, previous: Some(1) }.to_event();
        assert_eq!(name, "tabs.onActivated");
        assert_eq!(args, json!([{"tabId": 2, "windowId": 1, "previousTabId": 1}]));
        let (name, args) = TabEvent::Activated { id: 2, previous: None }.to_event();
        assert_eq!((name, &args[0]["previousTabId"]), ("tabs.onActivated", &Value::Null));
        let (name, args) = TabEvent::Created(json!({"id": 9})).to_event();
        assert_eq!((name, args), ("tabs.onCreated", json!([{"id": 9}])));
        let upd = TabEvent::Updated { id: 1, change: json!({"title": "x"}), tab: json!({"id": 1}) };
        assert_eq!(upd.to_event().1, json!([1, {"title": "x"}, {"id": 1}]));
    }
}
