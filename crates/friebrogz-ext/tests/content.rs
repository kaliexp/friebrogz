mod common;

use std::fs;

use common::*;
use friebrogz_ext::{ExtensionManager, Injection};
use tempfile::{TempDir, tempdir};
use url::Url;

const BASE: &str = "https://friebrogz.internal";

fn inject(m: &ExtensionManager, url: &str) -> Vec<Injection> {
    m.content_injections(&Url::parse(url).unwrap(), BASE, &|id| format!("tok-{id}"))
}

fn ext(manifest_tail: &str, files: &[(&str, &str)]) -> (TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let manifest = format!(r#"{{"manifest_version":3,"name":"CS","version":"1",{manifest_tail}}}"#);
    let mut all = vec![("manifest.json", manifest.as_str())];
    all.extend_from_slice(files);
    let id = install_unpacked(&mut m, t.path(), "cs", &all);
    (t, m, id)
}

#[test]
fn match_patterns_decide_who_gets_injected() {
    let (_t, m, id) = ext(
        r#""content_scripts":[{"matches":["*://*.example.com/*"],"js":["a.js"]}]"#,
        &[("a.js", "/*USER_A*/")],
    );
    for url in [
        "https://example.com/",
        "http://sub.example.com/x?y=1",
        "https://a.b.example.com:8443/p#f",
    ] {
        let r = inject(&m, url);
        assert_eq!(r.len(), 1, "{url}");
        assert_eq!(r[0].ext_id, id);
        assert!(r[0].js.contains("/*USER_A*/"));
    }
    for url in [
        "https://example.org/",
        "ftp://example.com/",
        "https://notexample.com/",
        "https://example.com.evil.test/",
    ] {
        assert!(inject(&m, url).is_empty(), "{url}");
    }
}

#[test]
fn exclude_matches_and_globs() {
    let (_t, m, _) = ext(
        r#""content_scripts":[{
            "matches":["https://*.example.com/*"],
            "exclude_matches":["https://private.example.com/*"],
            "include_globs":["*://*/*docs*","https://www.example.com/*"],
            "exclude_globs":["*secret*"],
            "js":["a.js"]}]"#,
        &[("a.js", "/*A*/")],
    );
    assert_eq!(inject(&m, "https://www.example.com/anything").len(), 1);
    assert_eq!(inject(&m, "https://wiki.example.com/docs/intro").len(), 1);
    assert!(
        inject(&m, "https://wiki.example.com/blog").is_empty(),
        "include_globs required"
    );
    assert!(
        inject(&m, "https://private.example.com/docs").is_empty(),
        "exclude_matches"
    );
    assert!(
        inject(&m, "https://wiki.example.com/docs/secret").is_empty(),
        "exclude_globs"
    );
    assert!(
        inject(&m, "https://other.test/docs").is_empty(),
        "matches still required"
    );
}

#[test]
fn css_only_from_entries_matching_the_page() {
    let (_t, m, _) = ext(
        r#""content_scripts":[
            {"matches":["https://a.test/*"],"css":["a.css"],"js":["a.js"]},
            {"matches":["https://b.test/*"],"css":["b.css"],"js":["b.js"]},
            {"matches":["https://a.test/*"],"css":["only.css"]}
        ]"#,
        &[
            ("a.css", ".a{color:red}"),
            ("b.css", ".b{color:blue}"),
            ("only.css", ".only{}"),
            ("a.js", "/*JS_A*/"),
            ("b.js", "/*JS_B*/"),
        ],
    );
    let r = inject(&m, "https://a.test/");
    assert_eq!(r.len(), 1);
    assert!(r[0].css.contains(".a{color:red}") && r[0].css.contains(".only{}"));
    assert!(!r[0].css.contains(".b{"));
    assert!(r[0].js.contains("/*JS_A*/") && !r[0].js.contains("/*JS_B*/"));
    assert!(
        !r[0].js.contains(".a{color:red}"),
        "css is delivered as a stylesheet, not through the script"
    );
    let r = inject(&m, "https://b.test/");
    assert!(r[0].css.contains(".b{color:blue}") && !r[0].css.contains(".a{"));
}

#[test]
fn css_only_entry_has_no_script() {
    let (_t, m, _) = ext(
        r#""content_scripts":[{"matches":["https://a.test/*"],"css":["a.css"]}]"#,
        &[("a.css", ".x{}")],
    );
    let r = inject(&m, "https://a.test/");
    assert_eq!(r.len(), 1);
    assert!(r[0].js.is_empty());
    assert!(r[0].css.contains(".x{}"));
}

#[test]
fn all_frames_entries_are_always_included_with_runtime_checks() {
    let (_t, m, id) = ext(
        r#""content_scripts":[
            {"matches":["https://frame.test/*"],"all_frames":true,"js":["f.js"],"css":["f.css"]},
            {"matches":["https://top.test/*"],"js":["t.js"]}
        ]"#,
        &[
            ("f.js", "/*FRAME*/"),
            ("f.css", ".frame-css{}"),
            ("t.js", "/*TOP*/"),
        ],
    );
    // The top page matches neither entry's patterns for `frame.test`, but the iframe might.
    let r = inject(&m, "https://other.test/");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].ext_id, id);
    assert!(r[0].js.contains("/*FRAME*/"));
    assert!(
        !r[0].js.contains("/*TOP*/"),
        "top-only entry that cannot match is left out"
    );
    assert!(
        r[0].css.is_empty(),
        "stylesheets are only for entries matching the page"
    );
    assert!(
        r[0].js.contains(".frame-css{}"),
        "css of an all_frames entry is injected by the script after its URL check"
    );
    assert!(
        r[0].js.contains("https://frame\\\\.test"),
        "pattern source is embedded for the runtime check"
    );

    // The same entry matching the page uses the stylesheet.
    let r = inject(&m, "https://frame.test/");
    assert!(r[0].css.contains(".frame-css{}"));
    assert!(!r[0].js.contains(".frame-css{}"));
    assert!(!r[0].js.contains("/*TOP*/"));

    // Non-all_frames entries get a top-frame check; all_frames entries do not.
    let r = inject(&m, "https://top.test/");
    assert!(r[0].js.contains("/*TOP*/"));
    assert_eq!(r[0].js.matches("if (!$top()) { return; }").count(), 1);
}

#[test]
fn run_at_wrappers() {
    let (_t, m, _) = ext(
        r#""content_scripts":[
            {"matches":["<all_urls>"],"run_at":"document_start","js":["s.js"]},
            {"matches":["<all_urls>"],"run_at":"document_end","js":["e.js"]},
            {"matches":["<all_urls>"],"js":["i.js"]},
            {"matches":["<all_urls>"],"run_at":"document_idle","js":["i2.js"]}
        ]"#,
        &[
            ("s.js", "/*S*/"),
            ("e.js", "/*E*/"),
            ("i.js", "/*I*/"),
            ("i2.js", "/*I2*/"),
        ],
    );
    let js = &inject(&m, "https://a.test/")[0].js;
    assert_eq!(js.matches("$when('start', run)").count(), 1);
    assert_eq!(js.matches("$when('end', run)").count(), 1);
    assert_eq!(
        js.matches("$when('idle', run)").count(),
        2,
        "document_idle is the default"
    );
    // The helper implements DOMContentLoaded, load and the 200 ms fallback.
    for needle in ["DOMContentLoaded", "'load'", "$setTimeout(go, 200)"] {
        assert!(js.contains(needle), "{needle}");
    }
    // Entries keep manifest order and each is wrapped with the chrome/browser parameters.
    let pos = |s: &str| js.find(s).unwrap();
    assert!(
        pos("/*S*/") < pos("/*E*/") && pos("/*E*/") < pos("/*I*/") && pos("/*I*/") < pos("/*I2*/")
    );
    assert_eq!(js.matches("(function (chrome, browser, SVGStyleElement) {").count(), 4);
    assert_eq!(js.matches("})($ext, $ext, $w.SVGStyleElement || function SVGStyleElement() {});").count(), 4);
}

#[test]
fn natives_are_captured_before_any_extension_code_and_api_is_not_global() {
    let (_t, m, id) = ext(
        r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]}]"#,
        &[("a.js", "/*USER_CODE*/")],
    );
    let js = &inject(&m, "https://a.test/")[0].js;
    let user = js.find("/*USER_CODE*/").unwrap();
    for capture in [
        "$fetch = $w.fetch",
        "$JSON = JSON",
        "$btoa = $w.btoa",
        "$TE = $w.TextEncoder",
        "$Promise = $w.Promise",
        "$enc = $w.encodeURIComponent",
    ] {
        let at = js
            .find(capture)
            .unwrap_or_else(|| panic!("{capture} missing"));
        assert!(at < user, "{capture} must come before extension code");
    }
    assert!(
        !js.contains("defineProperty($w"),
        "content scripts never define window properties"
    );
    assert!(
        !js.contains("$w.chrome")
            && !js.contains("window.chrome")
            && !js.contains("window.browser")
    );
    // The token is embedded once, inside the closure.
    let token = format!("tok-{id}");
    assert_eq!(js.matches(token.as_str()).count(), 1);
    assert!(js.starts_with("(function () {"));
    assert!(js.trim_end().ends_with("})();"));
}

#[test]
fn rpc_base_forms_are_equivalent() {
    let (_t, m, id) = ext(
        r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]}]"#,
        &[("a.js", "1")],
    );
    let url = Url::parse("https://a.test/").unwrap();
    let want = "\"https://friebrogz.internal/rpc\"";
    for base in [
        "https://friebrogz.internal",
        "https://friebrogz.internal/",
        "https://friebrogz.internal/rpc",
        "https://friebrogz.internal/rpc/",
    ] {
        let r = m.content_injections(&url, base, &|_| "t".into());
        assert!(r[0].js.contains(&format!("$RPC = {want}")), "{base}");
        let shim = m.page_shim(&id, base, "t");
        assert!(shim.contains(&format!("$RPC = {want}")), "{base}");
    }
}

#[test]
fn page_shim_defines_chrome_browser_and_window_close() {
    let (_t, mut m, id) = ext(
        r#""action":{"default_popup":"p.html"}"#,
        &[("p.html", "<p>")],
    );
    let shim = m.page_shim(&id, BASE, "page-token");
    assert!(shim.contains("$def('chrome', $ext, false)"));
    assert!(shim.contains("$def('browser', $ext, false)"));
    assert!(shim.contains("$def('close'") && shim.contains("$rpc('window.close', null)"));
    assert!(shim.contains("$fetch = $w.fetch") && shim.contains("$Promise = $w.Promise"));
    assert_eq!(shim.matches("page-token").count(), 1);
    assert_eq!(
        m.page_shim("p".repeat(32).as_str(), BASE, "t"),
        "",
        "unknown extension"
    );
    m.set_enabled(&id, false).unwrap();
    assert_eq!(m.page_shim(&id, BASE, "t"), "", "disabled extension");
}

#[test]
fn disabled_extensions_are_not_injected() {
    let (_t, mut m, id) = ext(
        r#""content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]}]"#,
        &[("a.js", "1")],
    );
    assert_eq!(inject(&m, "https://a.test/").len(), 1);
    m.set_enabled(&id, false).unwrap();
    assert!(inject(&m, "https://a.test/").is_empty());
}

#[test]
fn missing_and_unsafe_files_are_skipped() {
    let t = tempdir().unwrap();
    fs::write(t.path().join("outside.js"), "/*OUTSIDE*/").unwrap();
    let mut m = manager(t.path());
    install_unpacked(
        &mut m,
        t.path(),
        "cs",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"CS","version":"1","content_scripts":[
                    {"matches":["<all_urls>"],"js":["missing.js","../../outside.js","ok.js","..\\..\\outside.js"]}]}"#,
            ),
            ("ok.js", "/*OK*/"),
        ],
    );
    let js = &inject(&m, "https://a.test/")[0].js;
    assert!(js.contains("/*OK*/"));
    assert!(!js.contains("/*OUTSIDE*/"));
}

#[test]
fn scripts_from_the_same_extension_are_one_injection() {
    let (_t, m, _) = ext(
        r#""content_scripts":[
            {"matches":["https://a.test/*"],"js":["1.js"]},
            {"matches":["https://a.test/*"],"js":["2.js","3.js"]}]"#,
        &[
            ("1.js", "/*ONE*/"),
            ("2.js", "/*TWO*/"),
            ("3.js", "/*THREE*/"),
        ],
    );
    let r = inject(&m, "https://a.test/");
    assert_eq!(r.len(), 1);
    assert!(
        r[0].js.contains("/*ONE*/") && r[0].js.contains("/*TWO*/") && r[0].js.contains("/*THREE*/")
    );
    // Files of one entry share a function scope and are separated by a statement terminator.
    let two = r[0].js.find("/*TWO*/").unwrap();
    let three = r[0].js.find("/*THREE*/").unwrap();
    assert!(r[0].js[two..three].contains("\n;\n"));
}

#[test]
fn messages_and_manifest_are_embedded_and_follow_the_ui_language() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "i18n",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"__MSG_n__","version":"1","default_locale":"en",
                    "action":{"default_popup":"p.html"},
                    "content_scripts":[{"matches":["<all_urls>"],"js":["a.js"]}]}"#,
            ),
            ("a.js", "1"),
            (
                "_locales/en/messages.json",
                r#"{"n":{"message":"Name EN"},"tricky":{"message":"line\u2028sep __FRIEBROGZ_TOKEN__ \"q\" </script>"}}"#,
            ),
            ("_locales/ru/messages.json", r#"{"n":{"message":"Имя RU"}}"#),
        ],
    );
    let shim = m.page_shim(&id, BASE, "TOKEN123");
    assert!(shim.contains("Name EN") && shim.contains("$LANG = \"en\""));
    assert!(
        !shim.contains('\u{2028}'),
        "U+2028 is escaped in generated JS"
    );
    assert_eq!(
        shim.matches("TOKEN123").count(),
        1,
        "text inserted into the template is not scanned for placeholders"
    );
    assert!(shim.contains("sep __FRIEBROGZ_TOKEN__"));

    m.set_ui_language("ru");
    let shim = m.page_shim(&id, BASE, "TOKEN123");
    assert!(shim.contains("Имя RU") && shim.contains("$LANG = \"ru\""));
    let js = &inject(&m, "https://a.test/")[0].js;
    assert!(js.contains("Имя RU") && js.contains("$LANG = \"ru\""));
}
