mod common;

use std::fs;

use common::*;
use friebrogz_ext::dnr::ResourceType::{self, *};
use friebrogz_ext::{ExtensionManager, NetAction, NetRequest, RpcContext};
use serde_json::{Value, json};
use tempfile::tempdir;
use url::Url;

fn add_ext(m: &mut ExtensionManager, root: &std::path::Path, name: &str, rules: Value) -> String {
    let manifest = json!({
        "manifest_version": 3, "name": name, "version": "1",
        "declarative_net_request": {"rule_resources": [
            {"id": "main", "enabled": true, "path": "rules.json"},
            {"id": "disabled", "enabled": false, "path": "disabled.json"}
        ]}
    })
    .to_string();
    let disabled =
        json!([{"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "disabled-set"}}])
            .to_string();
    install_unpacked(
        m,
        root,
        name,
        &[
            ("manifest.json", &manifest),
            ("rules.json", &rules.to_string()),
            ("disabled.json", &disabled),
        ],
    )
}

fn check(
    m: &ExtensionManager,
    url: &str,
    kind: ResourceType,
    initiator: Option<&str>,
    method: &str,
) -> NetAction {
    let url = Url::parse(url).unwrap();
    let init = initiator.map(|i| Url::parse(i).unwrap());
    m.check_request(&NetRequest {
        url: &url,
        initiator: init.as_ref(),
        kind,
        method,
    })
}

fn get(m: &ExtensionManager, url: &str, kind: ResourceType) -> NetAction {
    check(m, url, kind, None, "GET")
}

fn single(rules: Value) -> (tempfile::TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = add_ext(&mut m, t.path(), "one", rules);
    (t, m, id)
}

fn u(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn block_and_default_resource_types() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||ads.test^"}}
    ]));
    assert_eq!(
        get(&m, "https://ads.test/banner.js", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://sub.ads.test:8443/x", Image),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://ads.test/", Xmlhttprequest),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://notads.test/banner.js", Script),
        NetAction::None
    );
    assert_eq!(
        get(&m, "https://good.test/?u=ads.test", Script),
        NetAction::None
    );
    // Without resourceTypes a rule never applies to main_frame.
    assert_eq!(get(&m, "https://ads.test/", MainFrame), NetAction::None);
    assert_eq!(get(&m, "https://ads.test/", SubFrame), NetAction::Block);
    // The disabled ruleset is not loaded.
    assert_eq!(
        get(&m, "https://x.test/disabled-set", Script),
        NetAction::None
    );
}

#[test]
fn resource_type_conditions() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "only-script", "resourceTypes": ["script"]}},
        {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "main-too", "resourceTypes": ["main_frame", "sub_frame"]}},
        {"id": 3, "action": {"type": "block"}, "condition": {"urlFilter": "not-image", "excludedResourceTypes": ["image"]}},
        {"id": 4, "action": {"type": "block"}, "condition": {"urlFilter": "empty-types", "resourceTypes": []}},
    ]));
    assert_eq!(
        get(&m, "https://a.test/only-script", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://a.test/only-script", Image),
        NetAction::None
    );
    assert_eq!(
        get(&m, "https://a.test/main-too", MainFrame),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://a.test/main-too", SubFrame),
        NetAction::Block
    );
    assert_eq!(get(&m, "https://a.test/main-too", Script), NetAction::None);
    assert_eq!(get(&m, "https://a.test/not-image", Image), NetAction::None);
    assert_eq!(get(&m, "https://a.test/not-image", Font), NetAction::Block);
    assert_eq!(
        get(&m, "https://a.test/not-image", MainFrame),
        NetAction::Block,
        "excluded-only includes main_frame"
    );
    assert_eq!(
        get(&m, "https://a.test/empty-types", Script),
        NetAction::None
    );
    for k in [Stylesheet, Object, Ping, Media, Websocket, Other] {
        assert_eq!(get(&m, "https://a.test/only-script", k), NetAction::None);
    }
}

#[test]
fn same_priority_allow_beats_block_and_priority_decides() {
    let (_t, m, _) = single(json!([
        {"id": 1, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "tie"}},
        {"id": 2, "priority": 1, "action": {"type": "allow"}, "condition": {"urlFilter": "tie"}},

        {"id": 3, "priority": 1, "action": {"type": "allow"}, "condition": {"urlFilter": "low-allow"}},
        {"id": 4, "priority": 2, "action": {"type": "block"}, "condition": {"urlFilter": "low-allow"}},

        {"id": 5, "priority": 5, "action": {"type": "allow"}, "condition": {"urlFilter": "high-allow"}},
        {"id": 6, "priority": 2, "action": {"type": "block"}, "condition": {"urlFilter": "high-allow"}},

        {"id": 7, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "t2"}},
        {"id": 8, "priority": 1, "action": {"type": "allowAllRequests"}, "condition": {"urlFilter": "t2", "resourceTypes": ["sub_frame"]}},
        {"id": 9, "priority": 1, "action": {"type": "allow"}, "condition": {"urlFilter": "t2", "resourceTypes": ["script"]}},
    ]));
    assert_eq!(get(&m, "https://a.test/tie", Script), NetAction::None);
    assert_eq!(
        get(&m, "https://a.test/low-allow", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://a.test/high-allow", Script),
        NetAction::None
    );
    assert_eq!(get(&m, "https://a.test/t2", Script), NetAction::None);
    assert_eq!(get(&m, "https://a.test/t2", SubFrame), NetAction::None);
    assert_eq!(get(&m, "https://a.test/t2", Image), NetAction::Block);
}

#[test]
fn action_precedence_within_one_priority() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "redirect", "redirect": {"url": "https://r.test/"}}, "condition": {"urlFilter": "p1"}},
        {"id": 2, "action": {"type": "upgradeScheme"}, "condition": {"urlFilter": "p1"}},
        {"id": 3, "action": {"type": "block"}, "condition": {"urlFilter": "p2"}},
        {"id": 4, "action": {"type": "upgradeScheme"}, "condition": {"urlFilter": "p2"}},
        {"id": 5, "action": {"type": "redirect", "redirect": {"url": "https://r.test/"}}, "condition": {"urlFilter": "p3"}},
        {"id": 6, "priority": 2, "action": {"type": "redirect", "redirect": {"url": "https://hi.test/"}}, "condition": {"urlFilter": "p3"}},
        {"id": 7, "priority": 3, "action": {"type": "block"}, "condition": {"urlFilter": "p3"}},
    ]));
    assert_eq!(
        get(&m, "http://a.test/p1", Script),
        NetAction::Upgrade(u("https://a.test/p1"))
    );
    assert_eq!(get(&m, "http://a.test/p2", Script), NetAction::Block);
    assert_eq!(get(&m, "http://a.test/p3", Script), NetAction::Block);
    // An https request cannot be upgraded, so the redirect applies.
    assert_eq!(
        get(&m, "https://a.test/p1", Script),
        NetAction::Redirect(u("https://r.test/"))
    );
}

#[test]
fn cross_extension_block_beats_allow_and_redirect() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    add_ext(
        &mut m,
        t.path(),
        "allower",
        json!([
            {"id": 1, "priority": 10, "action": {"type": "allow"}, "condition": {"urlFilter": "||shared.test^"}}
        ]),
    );
    add_ext(
        &mut m,
        t.path(),
        "blocker",
        json!([
            {"id": 1, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||shared.test^"}},
            {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "||only-block.test^"}}
        ]),
    );
    add_ext(
        &mut m,
        t.path(),
        "redirector",
        json!([
            {"id": 1, "action": {"type": "redirect", "redirect": {"url": "https://r.test/"}}, "condition": {"urlFilter": "||shared.test^"}},
            {"id": 2, "action": {"type": "redirect", "redirect": {"url": "https://r2.test/"}}, "condition": {"urlFilter": "||only-redirect.test^"}}
        ]),
    );
    assert_eq!(
        get(&m, "https://shared.test/x", Script),
        NetAction::Block,
        "allow in one extension does not override another's block"
    );
    assert_eq!(
        get(&m, "https://only-block.test/x", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://only-redirect.test/x", Script),
        NetAction::Redirect(u("https://r2.test/"))
    );
    assert_eq!(get(&m, "https://nothing.test/x", Script), NetAction::None);

    // Disabling the blocker lets the allow silence only its own rules; the redirect stays.
    let blocker = m
        .list()
        .iter()
        .find(|e| e.name == "blocker")
        .unwrap()
        .id
        .clone();
    m.set_enabled(&blocker, false).unwrap();
    assert_eq!(
        get(&m, "https://shared.test/x", Script),
        NetAction::Redirect(u("https://r.test/"))
    );
    assert_eq!(
        get(&m, "https://only-block.test/x", Script),
        NetAction::None
    );
}

#[test]
fn upgrade_scheme() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "upgradeScheme"}, "condition": {"urlFilter": "||up.test^", "resourceTypes": ["main_frame", "script", "websocket"]}}
    ]));
    assert_eq!(
        get(&m, "http://up.test/a?b=1#f", MainFrame),
        NetAction::Upgrade(u("https://up.test/a?b=1#f"))
    );
    assert_eq!(
        get(&m, "http://up.test:8080/a", Script),
        NetAction::Upgrade(u("https://up.test:8080/a"))
    );
    assert_eq!(
        get(&m, "ws://up.test/sock", Websocket),
        NetAction::Upgrade(u("wss://up.test/sock"))
    );
    assert_eq!(get(&m, "https://up.test/a", MainFrame), NetAction::None);
    assert_eq!(
        get(&m, "http://up.test/a", Image),
        NetAction::None,
        "resource type not listed"
    );
}

#[test]
fn redirects_url_extension_path_and_regex_substitution() {
    let (_t, m, id) = single(json!([
        {"id": 1, "action": {"type": "redirect", "redirect": {"url": "https://example.org/replacement.js"}},
         "condition": {"urlFilter": "||old.test/lib.js", "resourceTypes": ["script"]}},
        {"id": 2, "action": {"type": "redirect", "redirect": {"extensionPath": "/stubs/empty.js"}},
         "condition": {"urlFilter": "||tracker.test^", "resourceTypes": ["script"]}},
        {"id": 3, "action": {"type": "redirect", "redirect": {"extensionPath": "no-slash.png"}},
         "condition": {"urlFilter": "||pixel.test^", "resourceTypes": ["image"]}},
        {"id": 4, "action": {"type": "redirect", "redirect": {"regexSubstitution": "https://mirror.test/\\2/\\1?orig=\\0"}},
         "condition": {"regexFilter": "^https://cdn\\.test/([a-z]+)/([a-z]+)\\.js$", "resourceTypes": ["script"]}},
        {"id": 5, "action": {"type": "redirect", "redirect": {"url": "https://self.test/same"}},
         "condition": {"urlFilter": "||self.test/same", "resourceTypes": ["script"]}},
        {"id": 6, "action": {"type": "redirect", "redirect": {"regexSubstitution": "not a url \\1"}},
         "condition": {"regexFilter": "^https://broken\\.test/(.*)$", "resourceTypes": ["script"]}},
    ]));
    assert_eq!(
        get(&m, "https://old.test/lib.js", Script),
        NetAction::Redirect(u("https://example.org/replacement.js"))
    );
    assert_eq!(
        get(&m, "https://tracker.test/t.js", Script),
        NetAction::Redirect(u(&format!("chrome-extension://{id}/stubs/empty.js")))
    );
    assert_eq!(
        get(&m, "https://pixel.test/p.gif", Image),
        NetAction::Redirect(u(&format!("chrome-extension://{id}/no-slash.png")))
    );
    assert_eq!(
        get(&m, "https://cdn.test/lib/jquery.js", Script),
        NetAction::Redirect(u(
            "https://mirror.test/jquery/lib?orig=https://cdn.test/lib/jquery.js"
        ))
    );
    assert_eq!(
        get(&m, "https://cdn.test/lib/jquery.css", Script),
        NetAction::None
    );
    assert_eq!(
        get(&m, "https://self.test/same", Script),
        NetAction::None,
        "redirect to the same URL is dropped"
    );
    assert_eq!(
        get(&m, "https://broken.test/x", Script),
        NetAction::None,
        "unparsable substitution result is dropped"
    );
}

#[test]
fn domain_conditions() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "dom-req", "requestDomains": ["Cdn.test", "other.test"]}},
        {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "dom-ex", "excludedRequestDomains": ["safe.test"]}},
        {"id": 3, "action": {"type": "block"}, "condition": {"urlFilter": "dom-incl", "initiatorDomains": ["site.test"]}},
        {"id": 4, "action": {"type": "block"}, "condition": {"urlFilter": "dom-init-ex", "excludedInitiatorDomains": ["site.test"]}},
        {"id": 5, "action": {"type": "block"}, "condition": {"urlFilter": "third", "domainType": "thirdParty"}},
        {"id": 6, "action": {"type": "block"}, "condition": {"urlFilter": "first", "domainType": "firstParty"}},
    ]));
    let g = |url: &str, init: Option<&str>| check(&m, url, Script, init, "GET");

    assert_eq!(g("https://cdn.test/dom-req", None), NetAction::Block);
    assert_eq!(
        g("https://a.b.cdn.test/dom-req", None),
        NetAction::Block,
        "subdomains match"
    );
    assert_eq!(g("https://other.test/dom-req", None), NetAction::Block);
    assert_eq!(
        g("https://xcdn.test/dom-req", None),
        NetAction::None,
        "label boundary respected"
    );
    assert_eq!(g("https://x.test/dom-req?cdn.test", None), NetAction::None);

    assert_eq!(g("https://x.test/dom-ex", None), NetAction::Block);
    assert_eq!(g("https://safe.test/dom-ex", None), NetAction::None);
    assert_eq!(g("https://a.safe.test/dom-ex", None), NetAction::None);

    assert_eq!(
        g("https://x.test/dom-incl", Some("https://www.site.test/p")),
        NetAction::Block
    );
    assert_eq!(
        g("https://x.test/dom-incl", Some("https://elsewhere.test/p")),
        NetAction::None
    );
    assert_eq!(
        g("https://x.test/dom-incl", None),
        NetAction::None,
        "no initiator cannot match initiatorDomains"
    );

    assert_eq!(
        g("https://x.test/dom-init-ex", Some("https://site.test/")),
        NetAction::None
    );
    assert_eq!(
        g("https://x.test/dom-init-ex", Some("https://other.test/")),
        NetAction::Block
    );
    assert_eq!(g("https://x.test/dom-init-ex", None), NetAction::Block);

    assert_eq!(
        g("https://cdn.x.test/third", Some("https://site.test/")),
        NetAction::Block
    );
    assert_eq!(
        g(
            "https://img.site.test/third",
            Some("https://www.site.test/")
        ),
        NetAction::None
    );
    assert_eq!(
        g(
            "https://cdn.example.co.uk/third",
            Some("https://www.example.co.uk/")
        ),
        NetAction::None
    );
    assert_eq!(
        g(
            "https://a.example.co.uk/third",
            Some("https://b.other.co.uk/")
        ),
        NetAction::Block
    );
    assert_eq!(g("https://x.test/third", None), NetAction::None);
    assert_eq!(
        g(
            "https://img.site.test/first",
            Some("https://www.site.test/")
        ),
        NetAction::Block
    );
    assert_eq!(
        g("https://cdn.x.test/first", Some("https://site.test/")),
        NetAction::None
    );
}

#[test]
fn request_methods() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "m-post", "requestMethods": ["post", "put"]}},
        {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "m-ex", "excludedRequestMethods": ["get"]}},
    ]));
    let r = |url: &str, method: &str| check(&m, url, Xmlhttprequest, None, method);
    assert_eq!(r("https://a.test/m-post", "POST"), NetAction::Block);
    assert_eq!(r("https://a.test/m-post", "put"), NetAction::Block);
    assert_eq!(r("https://a.test/m-post", "GET"), NetAction::None);
    assert_eq!(r("https://a.test/m-ex", "GET"), NetAction::None);
    assert_eq!(r("https://a.test/m-ex", "DELETE"), NetAction::Block);
}

#[test]
fn url_filter_and_regex_filter_matching() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "|https://start.test/", "resourceTypes": ["script"]}},
        {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "/end.js|", "resourceTypes": ["script"]}},
        {"id": 3, "action": {"type": "block"}, "condition": {"urlFilter": "a*z", "resourceTypes": ["script"]}},
        {"id": 4, "action": {"type": "block"}, "condition": {"urlFilter": "CaseSens", "isUrlFilterCaseSensitive": true, "resourceTypes": ["script"]}},
        {"id": 5, "action": {"type": "block"}, "condition": {"urlFilter": "caseinsens", "resourceTypes": ["script"]}},
        {"id": 6, "action": {"type": "block"}, "condition": {"regexFilter": "^https://re\\.test/\\d+$", "resourceTypes": ["script"]}},
        {"id": 7, "action": {"type": "block"}, "condition": {"resourceTypes": ["font"]}},
    ]));
    assert_eq!(get(&m, "https://start.test/x", Script), NetAction::Block);
    assert_eq!(get(&m, "http://start.test/x", Script), NetAction::None);
    assert_eq!(get(&m, "https://q.test/end.js", Script), NetAction::Block);
    assert_eq!(get(&m, "https://q.test/end.js?x", Script), NetAction::None);
    assert_eq!(
        get(&m, "https://q.test/a-middle-z", Script),
        NetAction::Block
    );
    assert_eq!(get(&m, "https://q.test/CaseSens", Script), NetAction::Block);
    assert_eq!(get(&m, "https://q.test/casesens", Script), NetAction::None);
    assert_eq!(
        get(&m, "https://q.test/CASEINSENS", Script),
        NetAction::Block
    );
    assert_eq!(get(&m, "https://re.test/123", Script), NetAction::Block);
    assert_eq!(get(&m, "https://re.test/12a", Script), NetAction::None);
    assert_eq!(
        get(&m, "https://anything.test/", Font),
        NetAction::Block,
        "rule without a filter matches every URL"
    );
    assert_eq!(
        get(&m, "https://start.test/#a*z-in-fragment", Image),
        NetAction::None,
        "fragment is not matched"
    );
}

#[test]
fn unsupported_and_invalid_static_rules_are_skipped() {
    let (_t, m, _) = single(json!([
        {"id": 1, "action": {"type": "modifyHeaders", "requestHeaders": [{"header": "x", "operation": "set", "value": "1"}]},
         "condition": {"urlFilter": "headers"}},
        {"id": 2, "action": {"type": "redirect", "redirect": {"transform": {"scheme": "https"}}}, "condition": {"urlFilter": "transform"}},
        {"id": 3, "action": {"type": "nonsense"}, "condition": {"urlFilter": "nonsense"}},
        {"id": 4, "action": {"type": "block"}, "condition": {"regexFilter": "(", "urlFilter": "both"}},
        {"id": 5, "action": {"type": "block"}, "condition": {"urlFilter": "good"}},
    ]));
    for url in ["headers", "transform", "nonsense", "both"] {
        assert_eq!(
            get(&m, &format!("https://a.test/{url}"), Script),
            NetAction::None,
            "{url}"
        );
    }
    assert_eq!(get(&m, "https://a.test/good", Script), NetAction::Block);
}

#[test]
fn disabled_extensions_are_ignored() {
    let (_t, mut m, id) = single(json!([
        {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||x.test^"}}
    ]));
    assert_eq!(get(&m, "https://x.test/", Script), NetAction::Block);
    m.set_enabled(&id, false).unwrap();
    assert_eq!(get(&m, "https://x.test/", Script), NetAction::None);
    m.set_enabled(&id, true).unwrap();
    assert_eq!(get(&m, "https://x.test/", Script), NetAction::Block);
}

fn dyn_rpc(
    m: &mut ExtensionManager,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let r = m.handle_rpc(
        id,
        &RpcContext::default(),
        &format!("declarativeNetRequest.{method}"),
        params,
    );
    assert!(r.effects.is_empty());
    r.value
}

#[test]
fn dynamic_rules_apply_and_persist() {
    let (t, mut m, id) = single(json!([]));
    assert_eq!(get(&m, "https://dyn.test/x", Script), NetAction::None);
    assert_eq!(
        dyn_rpc(&mut m, &id, "getDynamicRules", json!({})).unwrap(),
        json!([])
    );
    assert_eq!(
        dyn_rpc(&mut m, &id, "getEnabledRulesets", json!({})).unwrap(),
        json!(["main"])
    );

    let rule = json!({"id": 10, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||dyn.test^"}});
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"addRules": [rule.clone()]}),
    )
    .unwrap();
    assert_eq!(get(&m, "https://dyn.test/x", Script), NetAction::Block);
    assert_eq!(
        dyn_rpc(&mut m, &id, "getDynamicRules", json!({})).unwrap(),
        json!([rule])
    );

    // Written immediately, no flush needed.
    let file = t.path().join("storage").join(format!("{id}.dnr.json"));
    assert!(file.is_file());
    let m2 = manager(t.path());
    assert_eq!(
        get(&m2, "https://dyn.test/x", Script),
        NetAction::Block,
        "dynamic rules survive a reload"
    );
    drop(m2);

    // Remove and add in one call: removals happen first, so the id can be reused.
    let replacement =
        json!({"id": 10, "action": {"type": "allow"}, "condition": {"urlFilter": "||dyn.test^"}});
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"removeRuleIds": [10], "addRules": [replacement]}),
    )
    .unwrap();
    assert_eq!(get(&m, "https://dyn.test/x", Script), NetAction::None);
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"removeRuleIds": [10, 12345]}),
    )
    .unwrap();
    assert_eq!(
        dyn_rpc(&mut m, &id, "getDynamicRules", json!({})).unwrap(),
        json!([])
    );
    assert_eq!(
        get(&manager(t.path()), "https://dyn.test/x", Script),
        NetAction::None,
        "removal is persisted too"
    );
}

#[test]
fn dynamic_updates_are_all_or_nothing() {
    let (t, mut m, id) = single(json!([]));
    let good =
        json!({"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||keep.test^"}});
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"addRules": [good.clone()]}),
    )
    .unwrap();

    let dup = dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"addRules": [
            {"id": 2, "action": {"type": "block"}, "condition": {"urlFilter": "||new.test^"}},
            {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||dup.test^"}}
        ]}),
    );
    assert!(dup.unwrap_err().contains("unique"));
    let invalid = dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({
            "removeRuleIds": [1],
            "addRules": [{"id": 3, "action": {"type": "bogus"}, "condition": {}}]
        }),
    );
    assert!(invalid.is_err());
    assert!(
        dyn_rpc(
            &mut m,
            &id,
            "updateDynamicRules",
            json!({"addRules": "nope"})
        )
        .is_err()
    );
    assert!(
        dyn_rpc(
            &mut m,
            &id,
            "updateDynamicRules",
            json!({"removeRuleIds": ["x"]})
        )
        .is_err()
    );
    assert!(
        dyn_rpc(
            &mut m,
            &id,
            "updateDynamicRules",
            json!({"addRules": [{"id": 0, "action": {"type": "block"}}]})
        )
        .is_err()
    );

    assert_eq!(
        dyn_rpc(&mut m, &id, "getDynamicRules", json!({})).unwrap(),
        json!([good])
    );
    assert_eq!(get(&m, "https://keep.test/", Script), NetAction::Block);
    assert_eq!(get(&m, "https://new.test/", Script), NetAction::None);
    assert_eq!(
        get(&manager(t.path()), "https://keep.test/", Script),
        NetAction::Block
    );
}

#[test]
fn dynamic_modify_headers_is_stored_but_not_enforced() {
    let (t, mut m, id) = single(json!([]));
    let rule = json!({"id": 1, "action": {"type": "modifyHeaders", "requestHeaders": [{"header": "x", "operation": "remove"}]},
                      "condition": {"urlFilter": "||h.test^"}});
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"addRules": [rule.clone()]}),
    )
    .unwrap();
    assert_eq!(
        dyn_rpc(&mut m, &id, "getDynamicRules", json!({})).unwrap(),
        json!([rule])
    );
    assert_eq!(get(&m, "https://h.test/", Script), NetAction::None);
    assert_eq!(
        get(&manager(t.path()), "https://h.test/", Script),
        NetAction::None
    );
}

#[test]
fn dynamic_and_static_rules_compete_by_priority() {
    let (_t, mut m, id) = single(json!([
        {"id": 1, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||mix.test^"}}
    ]));
    dyn_rpc(&mut m, &id, "updateDynamicRules", json!({"addRules": [
        {"id": 1, "priority": 1, "action": {"type": "allow"}, "condition": {"urlFilter": "||mix.test/ok"}}
    ]}))
    .unwrap();
    assert_eq!(
        get(&m, "https://mix.test/ok", Script),
        NetAction::None,
        "dynamic allow ties with static block"
    );
    assert_eq!(get(&m, "https://mix.test/other", Script), NetAction::Block);
    dyn_rpc(&mut m, &id, "updateDynamicRules", json!({"removeRuleIds": [1], "addRules": [
        {"id": 2, "priority": 9, "action": {"type": "block"}, "condition": {"urlFilter": "||mix.test/ok"}},
        {"id": 3, "priority": 5, "action": {"type": "allow"}, "condition": {"urlFilter": "||mix.test/ok"}}
    ]}))
    .unwrap();
    assert_eq!(get(&m, "https://mix.test/ok", Script), NetAction::Block);
}

#[test]
fn uninstall_removes_dynamic_rules_file() {
    let (t, mut m, id) = single(json!([]));
    dyn_rpc(
        &mut m,
        &id,
        "updateDynamicRules",
        json!({"addRules": [
            {"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||gone.test^"}}
        ]}),
    )
    .unwrap();
    let file = t.path().join("storage").join(format!("{id}.dnr.json"));
    assert!(file.is_file());
    m.uninstall(&id).unwrap();
    assert!(!file.exists());
    assert_eq!(get(&m, "https://gone.test/", Script), NetAction::None);
    let _ = fs::remove_file(file);
}

#[test]
fn many_rules_with_domain_index_stay_correct() {
    let rules: Vec<Value> = (1..=2000)
        .map(|i| {
            json!({"id": i, "action": {"type": "block"},
                   "condition": {"urlFilter": format!("/p{i}"), "requestDomains": [format!("host{i}.test")]}})
        })
        .collect();
    let (_t, m, _) = single(Value::Array(rules));
    assert_eq!(
        get(&m, "https://host1500.test/p1500", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://sub.host1500.test/p1500", Script),
        NetAction::Block
    );
    assert_eq!(
        get(&m, "https://host1500.test/p1501", Script),
        NetAction::None
    );
    assert_eq!(
        get(&m, "https://host1501.test/p1500", Script),
        NetAction::None
    );
    assert_eq!(get(&m, "https://other.test/p1500", Script), NetAction::None);
}
