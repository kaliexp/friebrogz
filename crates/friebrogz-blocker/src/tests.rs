use std::time::Duration;
use std::cell::RefCell;
use std::collections::HashMap;

use super::*;

fn lists(text: &str) -> Vec<(String, String)> {
    vec![("t".to_owned(), text.to_owned())]
}

fn blocker(text: &str) -> Blocker {
    Blocker::build(&lists(text), None)
}

const NOOP_RESOURCES: &str = r#"[{"name":"noop.js","aliases":["noopjs"],"kind":{"mime":"application/javascript"},"content":"KGZ1bmN0aW9uKCl7fSkoKTs="}]"#;

#[test]
fn blocks_third_party_script() {
    let b = blocker("||ads.example.com^\n");
    assert_eq!(
        b.check("https://ads.example.com/a.js", "https://site.org/", RequestKind::Script),
        Verdict::Block
    );
    assert_eq!(
        b.check("https://cdn.example.com/a.js", "https://site.org/", RequestKind::Script),
        Verdict::Allow
    );
}

#[test]
fn exception_wins() {
    let b = blocker("||ads.example.com^\n@@||ads.example.com/ok.js\n");
    assert_eq!(
        b.check("https://ads.example.com/ok.js", "https://site.org/", RequestKind::Script),
        Verdict::Allow
    );
    assert_eq!(
        b.check("https://ads.example.com/bad.js", "https://site.org/", RequestKind::Script),
        Verdict::Block
    );
}

#[test]
fn third_party_option() {
    let b = blocker("||tracker.example.com^$third-party\n");
    let url = "https://tracker.example.com/t.js";
    assert_eq!(b.check(url, "https://other.org/", RequestKind::Script), Verdict::Block);
    assert_eq!(
        b.check(url, "https://www.example.com/", RequestKind::Script),
        Verdict::Allow
    );
}

#[test]
fn redirect_returns_data_url() {
    let b = Blocker::build(
        &lists("||ads.example.com/ad.js$redirect=noopjs\n"),
        Some(NOOP_RESOURCES),
    );
    match b.check("https://ads.example.com/ad.js", "https://site.org/", RequestKind::Script) {
        Verdict::Redirect(url) => assert!(url.starts_with("data:application/javascript;base64,"), "{url}"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn site_specific_hide_and_exception() {
    let b = blocker("example.com##.banner\nexample.com#@#.banner\nexample.org##.promo\n");
    assert_eq!(b.cosmetics("https://example.org/").hide_css, ".promo{display:none!important}");
    assert_eq!(b.cosmetics("https://other.net/").hide_css, "");
    let on_com = b.cosmetics("https://example.com/");
    assert_eq!(on_com.hide_css, "");
    assert!(on_com.exceptions.contains(&".banner".to_owned()));

    let b = blocker("example.com##.banner\n");
    assert_eq!(b.cosmetics("https://example.com/p").hide_css, ".banner{display:none!important}");
    assert_eq!(b.cosmetics("https://other.com/").hide_css, "");
}

#[test]
fn generichide_and_generic_css() {
    let b = blocker("##.ad-slot\n@@||example.com^$generichide\n");
    assert!(b.cosmetics("https://example.com/").generichide);
    assert!(!b.cosmetics("https://other.com/").generichide);
    assert_eq!(
        b.generic_hide_css(&["ad-slot".to_owned(), "x".to_owned()], &[], &[]),
        ".ad-slot{display:none!important}"
    );
    assert_eq!(b.generic_hide_css(&["ad-slot".to_owned()], &[], &[".ad-slot".to_owned()]), "");
}

#[test]
fn hide_rules_are_chunked() {
    let text: String = (0..2500).map(|i| format!("example.com##.c{i}\n")).collect();
    let css = blocker(&text).cosmetics("https://example.com/").hide_css;
    let rules: Vec<&str> = css.lines().collect();
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0].split(',').count(), 1000);
    assert_eq!(rules[2].split(',').count(), 500);
}

#[test]
fn procedural_style_only_filters_become_css() {
    let b = blocker(
        "example.com##.a:style(color: red)\nexample.com##.b:has-text(x)\nexample.com##.c:remove()\n",
    );
    let css = b.cosmetics("https://example.com/").hide_css;
    assert!(css.contains(".a{color: red}"), "{css}");
    assert!(!css.contains(".b"), "{css}");
    assert!(!css.contains(".c"), "{css}");
}

#[test]
fn scriptlets_wrapped_once_per_document() {
    let resources = r#"[{"name":"abort-on-property-read.js","aliases":["aopr.js"],"kind":"template","content":"d2luZG93Lng9MQ=="}]"#;
    let b = Blocker::build(&lists("example.com##+js(aopr, foo)\n"), Some(resources));
    let s = b.cosmetics("https://example.com/").scriptlets;
    assert!(s.contains("__friebrogzScriptlets"), "{s}");
    assert!(s.contains("window.x=1"), "{s}");
    assert_eq!(b.cosmetics("https://other.com/").scriptlets, "");
}

#[test]
fn garbage_urls_allow() {
    let b = blocker("||ads.example.com^\n");
    for url in ["", "not a url", "://", "http://", "https://[::1", "\u{0}\u{1}", "data:text/plain,hi"] {
        assert_eq!(b.check(url, "also garbage", RequestKind::Other), Verdict::Allow, "{url:?}");
        // The engine may accept a lenient source URL; it must not panic.
        let _ = b.check("https://ads.example.com/", url, RequestKind::Other);
        let _ = b.cosmetics(url);
    }
}

#[test]
fn cache_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let b = Blocker::build(
        &lists("||ads.example.com/ad.js$redirect=noopjs\n||x.test^\nexample.com##.banner\n##.ad-slot\n"),
        Some(NOOP_RESOURCES),
    );
    b.save_cache(dir.path()).unwrap();
    assert!(dir.path().join("engine.dat").is_file());
    assert!(dir.path().join("resources.json").is_file());
    let loaded = Blocker::load_cache(dir.path()).unwrap();
    assert_eq!(loaded.rule_count(), b.rule_count());
    assert_eq!(loaded.rule_count(), 4);
    assert_eq!(
        loaded.check("https://x.test/", "https://site.org/", RequestKind::Image),
        Verdict::Block
    );
    assert!(matches!(
        loaded.check("https://ads.example.com/ad.js", "https://site.org/", RequestKind::Script),
        Verdict::Redirect(_)
    ));
    assert_eq!(loaded.cosmetics("https://example.com/").hide_css, ".banner{display:none!important}");
    assert!(Blocker::load_cache(&dir.path().join("missing")).is_none());
    std::fs::write(dir.path().join("engine.dat"), b"garbage").unwrap();
    assert!(Blocker::load_cache(dir.path()).is_none());
}

struct FakeFetch {
    responses: RefCell<HashMap<String, Result<String, String>>>,
}

impl FakeFetch {
    fn new(entries: &[(&str, Result<&str, &str>)]) -> FakeFetch {
        FakeFetch {
            responses: RefCell::new(
                entries
                    .iter()
                    .map(|(u, r)| {
                        (u.to_string(), r.map(str::to_owned).map_err(str::to_owned))
                    })
                    .collect(),
            ),
        }
    }
    fn set(&self, url: &str, r: Result<&str, &str>) {
        self.responses
            .borrow_mut()
            .insert(url.to_owned(), r.map(str::to_owned).map_err(str::to_owned));
    }
}

impl Fetch for FakeFetch {
    fn get(&self, url: &str) -> Result<String, String> {
        self.responses
            .borrow()
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err("no route".to_owned()))
    }
}

fn urls() -> Vec<(String, String)> {
    vec![
        ("a".to_owned(), "https://l/a".to_owned()),
        ("b".to_owned(), "https://l/b".to_owned()),
    ]
}

fn blocks(b: &Blocker, host: &str) -> bool {
    b.check(&format!("https://{host}/x.js"), "https://site.org/", RequestKind::Script) == Verdict::Block
}

#[test]
fn update_all_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetch::new(&[
        ("https://l/a", Ok("||a.test^\n")),
        ("https://l/b", Ok("||b.test^\n")),
        (RESOURCES_URL, Ok(NOOP_RESOURCES)),
    ]);
    let b = update(dir.path(), &urls(), &f).unwrap();
    assert!(blocks(&b, "a.test") && blocks(&b, "b.test"));
    assert_eq!(std::fs::read_to_string(dir.path().join("lists/a.txt")).unwrap(), "||a.test^\n");
    assert_eq!(std::fs::read_to_string(dir.path().join("resources.json")).unwrap(), NOOP_RESOURCES);
    assert!(cache_age(dir.path()).unwrap() < Duration::from_secs(60));
    assert!(Blocker::load_cache(dir.path()).is_some());
}

#[test]
fn update_failed_list_uses_saved_copy() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetch::new(&[
        ("https://l/a", Ok("||a.test^\n")),
        ("https://l/b", Ok("||b.test^\n")),
        (RESOURCES_URL, Ok(NOOP_RESOURCES)),
    ]);
    update(dir.path(), &urls(), &f).unwrap();
    f.set("https://l/b", Err("boom"));
    let b = update(dir.path(), &urls(), &f).unwrap();
    assert!(blocks(&b, "a.test") && blocks(&b, "b.test"));
}

#[test]
fn update_failed_list_without_copy_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetch::new(&[
        ("https://l/a", Ok("||a.test^\n")),
        ("https://l/b", Err("boom")),
        (RESOURCES_URL, Ok(NOOP_RESOURCES)),
    ]);
    let b = update(dir.path(), &urls(), &f).unwrap();
    assert!(blocks(&b, "a.test"));
    assert!(!blocks(&b, "b.test"));
}

#[test]
fn update_all_fail_with_nothing_saved_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetch::new(&[]);
    assert!(update(dir.path(), &urls(), &f).is_err());
    assert!(cache_age(dir.path()).is_none());
}

#[test]
fn update_resources_failure_reuses_previous() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetch::new(&[
        ("https://l/a", Ok("||ads.example.com/ad.js$redirect=noopjs\n")),
        ("https://l/b", Ok("||b.test^\n")),
        (RESOURCES_URL, Ok(NOOP_RESOURCES)),
    ]);
    update(dir.path(), &urls(), &f).unwrap();
    f.set(RESOURCES_URL, Err("down"));
    let b = update(dir.path(), &urls(), &f).unwrap();
    assert!(matches!(
        b.check("https://ads.example.com/ad.js", "https://site.org/", RequestKind::Script),
        Verdict::Redirect(_)
    ));
    assert_eq!(std::fs::read_to_string(dir.path().join("resources.json")).unwrap(), NOOP_RESOURCES);
}

#[test]
fn hide_script_embeds_parameters_safely() {
    let js = generic_hide_script("https://friebrogz.internal/rpc", "abc\"123", &[".x\"y".to_owned()]);
    assert!(js.contains(r#"var TOKEN = "abc\"123";"#));
    assert!(js.contains(r#"var EXCEPTIONS = [".x\"y"];"#));
    assert!(js.contains("blocker.hide"));
    assert!(!js.contains("__RPC_BASE__") && !js.contains("__TOKEN__") && !js.contains("__EXCEPTIONS__"));
}

#[test]
fn http_fetch_refuses_non_https_urls_without_touching_the_network() {
    for url in ["http://example.com/list.txt", "ftp://example.com/list.txt", "file:///etc/passwd", "list.txt", ""] {
        let err = HttpFetch.get(url).unwrap_err();
        assert!(err.contains("non-HTTPS"), "{url:?}: {err}");
    }
}
