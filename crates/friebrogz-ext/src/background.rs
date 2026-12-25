//! `background` manifest entry and the generated page that hosts it.
//!
//! Servo 0.9.0 cannot run service workers on the `chrome-extension://` scheme, so a service
//! worker script runs as a page script in a hidden WebView, the way Firefox runs event pages.
//! The page shim (see `js.rs`) gives it `self`, `importScripts` and the worker lifecycle events.

use std::fmt::Write as _;

use serde_json::Value;

use crate::manifest::manifest_version;
use crate::util::clean_rel;

/// Path of the generated page (Chrome's name for it).
pub const GENERATED_PAGE: &str = "_generated_background_page.html";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundKind {
    /// `background.service_worker`; `module` for `"type": "module"`.
    ServiceWorker { file: String, module: bool },
    /// `background.scripts`, run in order on a generated page.
    Scripts(Vec<String>),
    /// `background.page` (MV2): the extension's own HTML file.
    Page(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Background {
    pub kind: BackgroundKind,
    /// MV2 only: the context is kept alive for as long as the extension is enabled.
    pub persistent: bool,
}

impl Background {
    /// True for a service worker, which gets `install`/`activate` events and the worker globals.
    pub fn is_worker(&self) -> bool {
        matches!(self.kind, BackgroundKind::ServiceWorker { .. })
    }

    /// Path of the page to load, relative to the extension root.
    pub fn page_path(&self) -> &str {
        match &self.kind {
            BackgroundKind::Page(p) => p,
            _ => GENERATED_PAGE,
        }
    }
}

/// A manifest-relative file name as a clean path without the leading slash.
fn clean_path(raw: &str) -> Option<String> {
    let comps = clean_rel(raw.trim(), true)?;
    (!comps.is_empty()).then(|| comps.join("/"))
}

/// Parses `background`. Entries with unusable paths are dropped; returns `None` when nothing
/// runnable is left.
///
/// MV3: `service_worker` wins over `scripts` (Firefox MV3 event pages). `persistent` is ignored
/// there and is `false`. MV2: `page` wins over `scripts`; `persistent` defaults to `true`.
pub fn parse(manifest: &Value) -> Option<Background> {
    let bg = manifest.get("background")?.as_object()?;
    let mv3 = manifest_version(manifest) == 3;
    let scripts = || -> Vec<String> {
        bg.get("scripts")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter_map(clean_path)
                    .collect()
            })
            .unwrap_or_default()
    };
    let kind = if mv3 {
        let worker = bg
            .get("service_worker")
            .and_then(Value::as_str)
            .and_then(clean_path);
        match worker {
            Some(file) => BackgroundKind::ServiceWorker {
                file,
                module: bg.get("type").and_then(Value::as_str) == Some("module"),
            },
            None => {
                let s = scripts();
                if s.is_empty() {
                    return None;
                }
                BackgroundKind::Scripts(s)
            }
        }
    } else if let Some(page) = bg.get("page").and_then(Value::as_str).and_then(clean_path) {
        BackgroundKind::Page(page)
    } else {
        let s = scripts();
        if s.is_empty() {
            return None;
        }
        BackgroundKind::Scripts(s)
    };
    let persistent = !mv3 && bg.get("persistent").and_then(Value::as_bool).unwrap_or(true);
    Some(Background { kind, persistent })
}

pub(crate) fn url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 1);
    out.push('/');
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The generated page for a service worker or a `scripts` list; `None` for `Page`, which is a
/// real file. Script paths are percent-encoded, so nothing from the manifest can break out of
/// the attribute.
pub fn generated_page(bg: &Background) -> Option<String> {
    let mut html = String::from("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>\n");
    match &bg.kind {
        BackgroundKind::ServiceWorker { file, module } => {
            let kind = if *module { " type=\"module\"" } else { "" };
            let _ = writeln!(html, "<script{kind} src=\"{}\"></script>", url_path(file));
        }
        BackgroundKind::Scripts(files) => {
            for f in files {
                let _ = writeln!(html, "<script src=\"{}\"></script>", url_path(f));
            }
        }
        BackgroundKind::Page(_) => return None,
    }
    html.push_str("</body></html>\n");
    Some(html)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn mv3_service_worker_with_and_without_module() {
        let m = json!({"manifest_version": 3, "background": {"service_worker": "/sw.js", "type": "module"}});
        assert_eq!(
            parse(&m),
            Some(Background {
                kind: BackgroundKind::ServiceWorker { file: "sw.js".into(), module: true },
                persistent: false
            })
        );
        let m = json!({"manifest_version": 3, "background": {"service_worker": "a/b.js", "persistent": true}});
        let bg = parse(&m).unwrap();
        assert_eq!(bg.kind, BackgroundKind::ServiceWorker { file: "a/b.js".into(), module: false });
        assert!(!bg.persistent, "persistent does not exist in MV3");
        assert!(bg.is_worker());
    }

    #[test]
    fn mv3_scripts_are_an_event_page_and_the_worker_wins_when_both_exist() {
        let m = json!({"manifest_version": 3, "background": {"scripts": ["a.js", "b.js"]}});
        assert_eq!(parse(&m).unwrap().kind, BackgroundKind::Scripts(vec!["a.js".into(), "b.js".into()]));
        let m = json!({"manifest_version": 3, "background": {"service_worker": "sw.js", "scripts": ["a.js"]}});
        assert!(parse(&m).unwrap().is_worker());
    }

    #[test]
    fn mv2_page_scripts_and_persistence() {
        let m = json!({"manifest_version": 2, "background": {"page": "bg.html", "scripts": ["a.js"]}});
        let bg = parse(&m).unwrap();
        assert_eq!(bg.kind, BackgroundKind::Page("bg.html".into()));
        assert!(bg.persistent, "MV2 defaults to persistent");
        assert_eq!(bg.page_path(), "bg.html");

        let m = json!({"manifest_version": 2, "background": {"scripts": ["a.js"], "persistent": false}});
        let bg = parse(&m).unwrap();
        assert_eq!(bg.kind, BackgroundKind::Scripts(vec!["a.js".into()]));
        assert!(!bg.persistent);
        assert_eq!(bg.page_path(), GENERATED_PAGE);
    }

    #[test]
    fn unusable_entries_yield_no_background() {
        for m in [
            json!({"manifest_version": 3}),
            json!({"manifest_version": 3, "background": {}}),
            json!({"manifest_version": 3, "background": "sw.js"}),
            json!({"manifest_version": 3, "background": {"service_worker": "../sw.js"}}),
            json!({"manifest_version": 3, "background": {"service_worker": ""}}),
            json!({"manifest_version": 2, "background": {"scripts": []}}),
            json!({"manifest_version": 2, "background": {"scripts": ["C:\\x.js", "..\\y.js"]}}),
        ] {
            assert_eq!(parse(&m), None, "{m}");
        }
        let m = json!({"manifest_version": 2, "background": {"scripts": ["../bad.js", "ok.js"]}});
        assert_eq!(parse(&m).unwrap().kind, BackgroundKind::Scripts(vec!["ok.js".into()]));
    }

    #[test]
    fn generated_page_loads_the_worker_as_a_module_or_a_classic_script() {
        let module = Background {
            kind: BackgroundKind::ServiceWorker { file: "src/sw.js".into(), module: true },
            persistent: false,
        };
        let html = generated_page(&module).unwrap();
        assert!(html.contains("<script type=\"module\" src=\"/src/sw.js\"></script>"), "{html}");
        let classic = Background {
            kind: BackgroundKind::ServiceWorker { file: "sw.js".into(), module: false },
            persistent: false,
        };
        let html = generated_page(&classic).unwrap();
        assert!(html.contains("<script src=\"/sw.js\"></script>"), "{html}");
        assert!(!html.contains("module"));
    }

    #[test]
    fn generated_page_keeps_script_order_and_escapes_paths() {
        let bg = Background {
            kind: BackgroundKind::Scripts(vec!["b.js".into(), "my \"x\"<y>&.js".into(), "ü.js".into()]),
            persistent: true,
        };
        let html = generated_page(&bg).unwrap();
        let first = html.find("src=\"/b.js\"").unwrap();
        let second = html.find("src=\"/my%20%22x%22%3Cy%3E%26.js\"").unwrap();
        let third = html.find("src=\"/%C3%BC.js\"").unwrap();
        assert!(first < second && second < third, "{html}");
        assert!(!html.contains("<y>"));
        assert_eq!(html.matches("<script").count(), 3);
    }

    #[test]
    fn a_page_entry_is_a_real_file() {
        let bg = Background { kind: BackgroundKind::Page("bg.html".into()), persistent: true };
        assert_eq!(generated_page(&bg), None);
    }
}
