//! Generated JavaScript: the `chrome`/`browser` shim, extension page shim and content scripts.
//!
//! Every script starts by capturing the natives it needs (`fetch`, `JSON`, `btoa`,
//! `TextEncoder`, `Promise`, ...) and keeps the RPC token in a closure. The API object is passed
//! to content scripts as IIFE parameters and is never assigned to `window` there.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::content::{ContentScript, RunAt};
use crate::i18n::{self, Messages};
use crate::util;

const SHIM: &str = include_str!("shim.js");

/// Everything the generated scripts embed for one extension.
pub struct ScriptCtx<'a> {
    pub id: &'a str,
    pub lang: &'a str,
    pub messages: &'a Messages,
    /// Localized manifest.
    pub manifest: &'a Value,
    pub rpc_base: &'a str,
    pub token: &'a str,
}

/// JSON as a JavaScript expression (U+2028/U+2029 escaped).
pub fn literal(v: &Value) -> String {
    serde_json::to_string(v)
        .unwrap_or_else(|_| "null".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn str_literal(s: &str) -> String {
    literal(&Value::String(s.to_string()))
}

/// Normalizes the app's RPC base to the full `.../rpc` URL. Both `https://friebrogz.internal` and
/// `https://friebrogz.internal/rpc` are accepted.
pub fn rpc_url(base: &str) -> String {
    let b = base.trim_end_matches('/');
    if b.ends_with("/rpc") {
        b.to_string()
    } else {
        format!("{b}/rpc")
    }
}

/// Replaces `__FRIEBROGZ_*__` tokens in one pass, so inserted text is never rescanned.
fn fill(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 1024);
    let mut rest = template;
    while let Some(pos) = rest.find("__FRIEBROGZ_") {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        match vars.iter().find(|(name, _)| tail.starts_with(name)) {
            Some((name, value)) => {
                out.push_str(value);
                rest = &tail[name.len()..];
            }
            None => {
                out.push_str("__FRIEBROGZ_");
                rest = &tail["__FRIEBROGZ_".len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn shim_source(ctx: &ScriptCtx, kind: &str) -> String {
    fill(
        SHIM,
        &[
            ("__FRIEBROGZ_RPC__", str_literal(&rpc_url(ctx.rpc_base))),
            ("__FRIEBROGZ_TOKEN__", str_literal(ctx.token)),
            ("__FRIEBROGZ_ID__", str_literal(ctx.id)),
            ("__FRIEBROGZ_LANG__", str_literal(ctx.lang)),
            ("__FRIEBROGZ_KIND__", str_literal(kind)),
            (
                "__FRIEBROGZ_MESSAGES__",
                literal(&i18n::to_js_value(ctx.messages)),
            ),
            (
                "__FRIEBROGZ_MANIFEST__",
                str_literal(&ctx.manifest.to_string()),
            ),
        ],
    )
}

/// Script for `chrome-extension://` pages: defines `window.chrome`, `window.browser` and maps
/// `window.close()` to the `window.close` RPC.
pub fn page_shim(ctx: &ScriptCtx) -> String {
    extension_page_shim(ctx, "popup", "")
}

/// Script for the hidden background page. A service worker also gets what worker scripts
/// expect from `self`: `importScripts`, `skipWaiting`, `clients`, `registration`, and the
/// `install` and `activate` events once the script has run.
pub fn background_shim(ctx: &ScriptCtx, worker: bool) -> String {
    extension_page_shim(ctx, "background", if worker { WORKER_GLOBALS } else { "" })
}

const WORKER_GLOBALS: &str = r#"
var $XHR = $w.XMLHttpRequest, $URL = $w.URL, $indirectEval = eval;
$def('importScripts', function () {
  var i, url, xhr;
  for (i = 0; i < arguments.length; i++) {
    url = new $URL(String(arguments[i]), $w.location.href).href;
    xhr = new $XHR();
    try { xhr.open('GET', url, false); xhr.send(); } catch (e) {
      throw new $Error("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '" + url + "' failed to load.");
    }
    if (xhr.status !== 200 && xhr.status !== 0) {
      throw new $Error("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '" + url + "' failed to load.");
    }
    (0, $indirectEval)(xhr.responseText + '\n//# sourceURL=' + url);
  }
}, false);
$def('skipWaiting', function () { return $Promise.resolve(); }, false);
$def('clients', {
  claim: function () { return $Promise.resolve(); },
  matchAll: function () { return $Promise.resolve([]); },
  get: function () { return $Promise.resolve(undefined); },
  openWindow: function () { return $Promise.reject(new $Error('Not supported in Friebrogz')); }
}, false);
$def('registration', { scope: 'chrome-extension://' + $ID + '/', active: { state: 'activated' } }, false);
$w.addEventListener('load', function () {
  var names = ['install', 'activate'], i, e;
  for (i = 0; i < names.length; i++) {
    e = new $w.Event(names[i]);
    e.waitUntil = function () {};
    try { $w.dispatchEvent(e); } catch (err) { $report(err); }
  }
});
"#;

fn extension_page_shim(ctx: &ScriptCtx, kind: &str, extra: &str) -> String {
    let mut s = String::from("(function () {\n");
    s.push_str(&shim_source(ctx, kind));
    s.push_str(
        r#"
var $def = function (name, value, enumerable) {
  try {
    Object.defineProperty($w, name, { value: value, configurable: true, writable: true, enumerable: enumerable });
  } catch (e) {}
};
$def('chrome', $ext, false);
$def('browser', $ext, false);
$def('close', function () { $rpc('window.close', null).then(null, function () {}); }, true);
"#,
    );
    s.push_str(extra);
    s.push_str("})();\n");
    s
}

const CONTENT_HELPERS: &str = r#"
function $re(a) { var r = [], i; for (i = 0; i < a.length; i++) { r.push(new $RegExp(a[i])); } return r; }
function $any(l, s) { var i; for (i = 0; i < l.length; i++) { if (l[i].test(s)) { return true; } } return false; }
function $top() { try { return $w.top === $w; } catch (e) { return false; } }
function $css(t) {
  function add() { var s = document.createElement('style'); s.textContent = t; (document.head || document.documentElement).appendChild(s); }
  if (document.head || document.documentElement) { add(); } else { document.addEventListener('DOMContentLoaded', add); }
}
function $when(at, fn) {
  var done = false, rs = document.readyState;
  function go() { if (done) { return; } done = true; fn(); }
  function afterDcl() { $setTimeout(go, 200); }
  if (at === 'start') { go(); return; }
  if (at === 'end') { if (rs === 'loading') { document.addEventListener('DOMContentLoaded', go); } else { go(); } return; }
  if (rs === 'complete') { go(); return; }
  $w.addEventListener('load', go);
  if (rs === 'loading') { document.addEventListener('DOMContentLoaded', afterDcl); } else { afterDcl(); }
}
"#;

fn read_files(dir: &Path, files: &[String], sep: &str) -> String {
    let mut out = String::new();
    for f in files {
        let text = util::resolve_in(dir, f)
            .ok_or_else(|| "not found in extension".to_string())
            .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()));
        match text {
            Ok(t) => {
                if !out.is_empty() {
                    out.push_str(sep);
                }
                out.push_str(t.strip_prefix('\u{feff}').unwrap_or(&t));
            }
            Err(e) => log::warn!("content script file {f:?}: {e}"),
        }
    }
    out
}

fn sources(set: &crate::pattern::UrlSet) -> String {
    literal(&Value::from(set.sources().to_vec()))
}

/// Generated pieces for one extension and one top-level page URL.
pub struct Built {
    pub js: String,
    pub css: String,
}

/// Builds the content script and stylesheet for `page_url`.
///
/// Entries matching `page_url` and `all_frames` entries are included. CSS of entries matching
/// the page goes to `css`. CSS of `all_frames` entries that do not match the page is injected by
/// the script after its runtime URL check, so it can apply inside matching iframes.
pub fn build_content(
    ctx: &ScriptCtx,
    dir: &Path,
    scripts: &[ContentScript],
    page_url: &str,
) -> Built {
    let mut css = String::new();
    let mut entries = String::new();
    for s in scripts {
        let matches_page = s.matcher.is_match(page_url);
        if !matches_page && !s.all_frames {
            continue;
        }
        let css_text = read_files(dir, &s.css, "\n");
        let js_text = read_files(dir, &s.js, "\n;\n");
        if matches_page {
            css.push_str(&css_text);
            css.push('\n');
        }
        let css_by_js = !matches_page && !css_text.is_empty();
        if js_text.is_empty() && !css_by_js {
            continue;
        }
        let at = match s.run_at {
            RunAt::Start => "start",
            RunAt::End => "end",
            RunAt::Idle => "idle",
        };
        let m = &s.matcher;
        let _ = write!(
            entries,
            "(function () {{\nvar M = $re({}), X = $re({}), IG = $re({}), XG = $re({});\n\
             function ok() {{ var u = $w.location.href, s = u.replace(/#[\\s\\S]*$/, ''); \
             return $any(M, s) && !$any(X, s) && (IG.length === 0 || $any(IG, u)) && !$any(XG, u); }}\n",
            sources(&m.matches),
            sources(&m.exclude),
            sources(&m.include_globs),
            sources(&m.exclude_globs),
        );
        if css_by_js {
            let _ = writeln!(entries, "if (ok()) {{ $css({}); }}", str_literal(&css_text));
        }
        if !js_text.is_empty() {
            let top = if s.all_frames {
                ""
            } else {
                " if (!$top()) { return; }"
            };
            // Servo has no SVGStyleElement. A binding local to the script keeps
            // `x instanceof SVGStyleElement` working (false) without adding a global to the page.
            let _ = write!(
                entries,
                "function run() {{ if (!ok()) {{ return; }}{top}\n\
                 try {{ (function (chrome, browser, SVGStyleElement) {{\n{js_text}\n}})($ext, $ext, $w.SVGStyleElement || function SVGStyleElement() {{}}); }} catch (e) {{ $report(e); }} }}\n\
                 $when('{at}', run);\n"
            );
        }
        entries.push_str("})();\n");
    }
    let js = if entries.is_empty() {
        String::new()
    } else {
        format!(
            "(function () {{\n{}{CONTENT_HELPERS}{entries}}})();\n",
            shim_source(ctx, "content")
        )
    };
    Built { js, css }
}
