//! Friebrogz content blocker: adblock-rust engine, filter list updates, cosmetic filtering.

mod cache;
mod script;
mod update;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::io;
use std::path::Path;

use adblock::Engine;
use adblock::cosmetic_filter_cache::ProceduralOrActionFilter;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::Resource;

pub use script::generic_hide_script;
pub use update::{Fetch, HttpFetch, cache_age, update};

pub struct FilterList {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub default_enabled: bool,
}

pub const DEFAULT_LISTS: &[FilterList] = &[
    FilterList {
        id: "easylist",
        name: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        default_enabled: true,
    },
    FilterList {
        id: "easyprivacy",
        name: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        default_enabled: true,
    },
    FilterList {
        id: "ublock-filters",
        name: "uBlock filters",
        url: "https://ublockorigin.github.io/uAssets/filters/filters.txt",
        default_enabled: true,
    },
    FilterList {
        id: "ublock-privacy",
        name: "uBlock filters: Privacy",
        url: "https://ublockorigin.github.io/uAssets/filters/privacy.txt",
        default_enabled: true,
    },
    FilterList {
        id: "ublock-unbreak",
        name: "uBlock filters: Unbreak",
        url: "https://ublockorigin.github.io/uAssets/filters/unbreak.txt",
        default_enabled: true,
    },
    FilterList {
        id: "ublock-quick-fixes",
        name: "uBlock filters: Quick fixes",
        url: "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt",
        default_enabled: true,
    },
    FilterList {
        id: "peter-lowe",
        name: "Peter Lowe's ad server list",
        url: "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
        default_enabled: true,
    },
    FilterList {
        id: "ru-adlist",
        name: "RU AdList",
        url: "https://easylist-downloads.adblockplus.org/advblock+cssfixes.txt",
        default_enabled: false,
    },
];

pub const RESOURCES_URL: &str =
    "https://raw.githubusercontent.com/brave/adblock-resources/master/dist/resources.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    Document,
    Subdocument,
    Stylesheet,
    Script,
    Image,
    Font,
    Media,
    Object,
    Xhr,
    Ping,
    Websocket,
    Other,
}

impl RequestKind {
    fn as_adblock(self) -> &'static str {
        match self {
            RequestKind::Document => "document",
            RequestKind::Subdocument => "subdocument",
            RequestKind::Stylesheet => "stylesheet",
            RequestKind::Script => "script",
            RequestKind::Image => "image",
            RequestKind::Font => "font",
            RequestKind::Media => "media",
            RequestKind::Object => "object",
            RequestKind::Xhr => "xhr",
            RequestKind::Ping => "ping",
            RequestKind::Websocket => "websocket",
            RequestKind::Other => "other",
        }
    }
}

/// `Redirect` carries a `data:` URL built from the resources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
    Redirect(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cosmetics {
    pub hide_css: String,
    pub scriptlets: String,
    pub generichide: bool,
    pub exceptions: Vec<String>,
}

const MAX_SELECTORS_PER_RULE: usize = 1000;

/// Wraps the adblock engine. The engine is built without adblock's `single-thread` feature, so it
/// is `Send + Sync` as is.
pub struct Blocker {
    engine: Engine,
    resources_json: Option<String>,
    rules: usize,
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Blocker>();
};

impl Blocker {
    pub fn empty() -> Blocker {
        Blocker::build(&[], None)
    }

    /// `lists` is `(id, text)`; the id only matters to callers. Unparsable lines are skipped.
    /// Resources that fail to parse are ignored (redirects and scriptlets then do nothing).
    pub fn build(lists: &[(String, String)], resources_json: Option<&str>) -> Blocker {
        let mut set = FilterSet::new(false);
        for (_, text) in lists {
            set.add_filter_list(text.clone(), ParseOptions::default());
        }
        let engine = Engine::new_with_filter_set(set);
        Blocker::with_engine(engine, resources_json)
    }

    fn with_engine(mut engine: Engine, resources_json: Option<&str>) -> Blocker {
        let mut kept = None;
        if let Some(json) = resources_json {
            match serde_json::from_str::<Vec<Resource>>(json) {
                Ok(resources) => {
                    engine.use_resources(resources);
                    kept = Some(json.to_owned());
                }
                Err(err) => log::warn!("ignoring unparsable blocker resources: {err}"),
            }
        }
        let rules = engine
            .get_debug_info()
            .source_info
            .iter()
            .map(|s| (s.network_filter_count + s.cosmetic_filter_count) as usize)
            .sum();
        Blocker {
            engine,
            resources_json: kept,
            rules,
        }
    }

    /// Loads `engine.dat` (and `resources.json` when present). Any problem yields `None`.
    pub fn load_cache(dir: &Path) -> Option<Blocker> {
        let bytes = std::fs::read(dir.join(cache::ENGINE_FILE)).ok()?;
        let mut engine = Engine::default();
        engine.deserialize(&bytes).ok()?;
        let resources = std::fs::read_to_string(dir.join(cache::RESOURCES_FILE)).ok();
        Some(Blocker::with_engine(engine, resources.as_deref()))
    }

    pub fn save_cache(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        cache::write_atomic(&dir.join(cache::ENGINE_FILE), &self.engine.serialize())?;
        if let Some(json) = &self.resources_json {
            cache::write_atomic(&dir.join(cache::RESOURCES_FILE), json.as_bytes())?;
        }
        Ok(())
    }

    pub fn check(&self, url: &str, source_url: &str, kind: RequestKind) -> Verdict {
        let source = if source_url.is_empty() { url } else { source_url };
        let Ok(request) = Request::new(url, source, kind.as_adblock(), "GET") else {
            return Verdict::Allow;
        };
        let result = self.engine.check_network_request(&request);
        if !result.important && result.exception.is_some() {
            return Verdict::Allow;
        }
        if let Some(redirect) = result.redirect {
            return Verdict::Redirect(redirect);
        }
        if result.should_block() {
            Verdict::Block
        } else {
            Verdict::Allow
        }
    }

    pub fn cosmetics(&self, page_url: &str) -> Cosmetics {
        let res = self.engine.url_cosmetic_resources(page_url);

        let mut selectors: Vec<String> = res.hide_selectors.into_iter().collect();
        selectors.sort_unstable();
        let mut hide_css = hide_rules(&selectors);

        let mut styled: Vec<String> = res
            .procedural_actions
            .iter()
            .filter_map(|json| {
                let filter: ProceduralOrActionFilter = serde_json::from_str(json).ok()?;
                let (selector, style) = filter.as_css()?;
                Some(format!("{selector}{{{style}}}"))
            })
            .collect();
        styled.sort_unstable();
        for rule in styled {
            if !hide_css.is_empty() {
                hide_css.push('\n');
            }
            hide_css.push_str(&rule);
        }

        let scriptlets = if res.injected_script.trim().is_empty() {
            String::new()
        } else {
            format!(
                "(function(){{try{{if(window.__friebrogzScriptlets)return;\
                 Object.defineProperty(window,'__friebrogzScriptlets',{{value:true}});}}catch(e){{}}\n{}\n}})();",
                res.injected_script
            )
        };

        let mut exceptions: Vec<String> = res.exceptions.into_iter().collect();
        exceptions.sort_unstable();
        Cosmetics {
            hide_css,
            scriptlets,
            generichide: res.generichide,
            exceptions,
        }
    }

    pub fn generic_hide_css(
        &self,
        classes: &[String],
        ids: &[String],
        exceptions: &[String],
    ) -> String {
        let exceptions: HashSet<String> = exceptions.iter().cloned().collect();
        let mut selectors = self
            .engine
            .hidden_class_id_selectors(classes, ids, &exceptions);
        selectors.sort_unstable();
        selectors.dedup();
        hide_rules(&selectors)
    }

    pub fn rule_count(&self) -> usize {
        self.rules
    }
}

/// `sel,sel{display:none!important}` rules of at most `MAX_SELECTORS_PER_RULE` selectors each,
/// separated by newlines.
fn hide_rules(selectors: &[String]) -> String {
    let mut css = String::new();
    for chunk in selectors.chunks(MAX_SELECTORS_PER_RULE) {
        if !css.is_empty() {
            css.push('\n');
        }
        css.push_str(&chunk.join(","));
        css.push_str("{display:none!important}");
    }
    css
}
