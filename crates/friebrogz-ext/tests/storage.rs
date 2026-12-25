mod common;

use std::fs;

use common::*;
use friebrogz_ext::{Effect, ExtensionManager, RpcContext, RpcResult, TabInfo};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn setup() -> (TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(&mut m, t.path(), "s", &[("manifest.json", MV3)]);
    (t, m, id)
}

fn ctx() -> RpcContext {
    RpcContext::default()
}

fn ok(r: RpcResult) -> Value {
    assert!(r.effects.is_empty(), "{:?}", r.effects);
    r.value.unwrap()
}

fn call(m: &mut ExtensionManager, id: &str, method: &str, params: Value) -> Value {
    ok(m.handle_rpc(id, &ctx(), method, params))
}

fn err(m: &mut ExtensionManager, id: &str, method: &str, params: Value) -> String {
    m.handle_rpc(id, &ctx(), method, params).value.unwrap_err()
}

#[test]
fn get_with_every_key_shape() {
    let (_t, mut m, id) = setup();
    call(
        &mut m,
        &id,
        "storage.local.set",
        json!({"a": 1, "b": {"x": [1, 2]}, "c": "str", "n": null}),
    );
    let get = |m: &mut ExtensionManager, p: Value| call(m, &id, "storage.local.get", p);

    assert_eq!(
        get(&mut m, Value::Null),
        json!({"a": 1, "b": {"x": [1, 2]}, "c": "str", "n": null})
    );
    assert_eq!(get(&mut m, json!("a")), json!({"a": 1}));
    assert_eq!(get(&mut m, json!("missing")), json!({}));
    assert_eq!(
        get(&mut m, json!(["a", "c", "missing"])),
        json!({"a": 1, "c": "str"})
    );
    assert_eq!(get(&mut m, json!([])), json!({}));
    assert_eq!(
        get(&mut m, json!({"a": 99, "d": "default"})),
        json!({"a": 1, "d": "default"})
    );
    assert_eq!(get(&mut m, json!({})), json!({}));
    assert_eq!(
        get(&mut m, json!("n")),
        json!({"n": null}),
        "stored null is a value"
    );

    for bad in [json!(5), json!(true), json!([1]), json!([["a"]])] {
        assert!(
            !err(&mut m, &id, "storage.local.get", bad.clone()).is_empty(),
            "{bad}"
        );
    }
}

#[test]
fn set_remove_clear() {
    let (_t, mut m, id) = setup();
    let changes = call(&mut m, &id, "storage.local.set", json!({"a": 1, "b": 2}));
    assert_eq!(changes, json!({"a": {"newValue": 1}, "b": {"newValue": 2}}));
    let changes = call(&mut m, &id, "storage.local.set", json!({"a": 1, "b": 3}));
    assert_eq!(
        changes,
        json!({"b": {"oldValue": 2, "newValue": 3}}),
        "unchanged values are not reported"
    );

    assert_eq!(
        call(&mut m, &id, "storage.local.remove", json!("a")),
        json!({"a": {"oldValue": 1}})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.remove", json!(["a", "zzz"])),
        json!({})
    );
    call(
        &mut m,
        &id,
        "storage.local.set",
        json!({"c": [1], "d": {"k": "v"}}),
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.remove", json!(["b", "c"])),
        json!({"b": {"oldValue": 3}, "c": {"oldValue": [1]}})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.get", Value::Null),
        json!({"d": {"k": "v"}})
    );

    assert_eq!(
        call(&mut m, &id, "storage.local.clear", Value::Null),
        json!({"d": {"oldValue": {"k": "v"}}})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.get", Value::Null),
        json!({})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.clear", Value::Null),
        json!({})
    );

    for (method, bad) in [
        ("storage.local.set", json!("string")),
        ("storage.local.set", json!([1])),
        ("storage.local.set", Value::Null),
        ("storage.local.remove", json!(1)),
        ("storage.local.remove", Value::Null),
        ("storage.local.remove", json!({"a": 1})),
    ] {
        assert!(
            !err(&mut m, &id, method, bad.clone()).is_empty(),
            "{method} {bad}"
        );
    }
}

#[test]
fn sync_aliases_local_and_session_is_separate() {
    let (_t, mut m, id) = setup();
    call(&mut m, &id, "storage.sync.set", json!({"k": "from-sync"}));
    assert_eq!(
        call(&mut m, &id, "storage.local.get", json!("k")),
        json!({"k": "from-sync"})
    );
    call(&mut m, &id, "storage.local.set", json!({"k2": 2}));
    assert_eq!(
        call(&mut m, &id, "storage.sync.get", Value::Null),
        json!({"k": "from-sync", "k2": 2})
    );

    call(&mut m, &id, "storage.session.set", json!({"s": 1}));
    assert_eq!(
        call(&mut m, &id, "storage.session.get", Value::Null),
        json!({"s": 1})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.get", json!("s")),
        json!({})
    );
    call(&mut m, &id, "storage.session.clear", Value::Null);
    assert_eq!(
        call(&mut m, &id, "storage.session.get", Value::Null),
        json!({})
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.get", json!("k")),
        json!({"k": "from-sync"})
    );
}

#[test]
fn get_bytes_in_use_is_json_length() {
    let (_t, mut m, id) = setup();
    assert_eq!(
        call(&mut m, &id, "storage.local.getBytesInUse", Value::Null),
        json!(0)
    );
    call(
        &mut m,
        &id,
        "storage.local.set",
        json!({"a": 1, "bb": "xyz"}),
    );
    // {"a":1,"bb":"xyz"}
    assert_eq!(
        call(&mut m, &id, "storage.local.getBytesInUse", Value::Null),
        json!(18)
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.getBytesInUse", json!("a")),
        json!(7)
    );
    assert_eq!(
        call(
            &mut m,
            &id,
            "storage.local.getBytesInUse",
            json!(["a", "bb"])
        ),
        json!(18)
    );
    assert_eq!(
        call(&mut m, &id, "storage.local.getBytesInUse", json!("none")),
        json!(0)
    );
    // Multi-byte text counts bytes.
    call(&mut m, &id, "storage.local.set", json!({"u": "é"}));
    assert_eq!(
        call(&mut m, &id, "storage.local.getBytesInUse", json!("u")),
        json!(r#"{"u":"é"}"#.len())
    );
}

#[test]
fn persistence_across_reloads_needs_flush() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(&mut m, t.path(), "s", &[("manifest.json", MV3)]);
    call(
        &mut m,
        &id,
        "storage.local.set",
        json!({"keep": {"deep": [1, "two", null]}, "gone": 1}),
    );
    call(&mut m, &id, "storage.session.set", json!({"temp": 1}));

    // Not flushed yet: a second manager sees nothing.
    assert_eq!(
        call(
            &mut manager(t.path()),
            &id,
            "storage.local.get",
            Value::Null
        ),
        json!({})
    );

    m.flush().unwrap();
    let file = t.path().join("storage").join(format!("{id}.json"));
    assert!(file.is_file());
    assert!(
        !t.path()
            .join("storage")
            .join(format!("{id}.json.tmp"))
            .exists(),
        "temp file is renamed away"
    );

    let mut m2 = manager(t.path());
    assert_eq!(
        call(&mut m2, &id, "storage.local.get", Value::Null),
        json!({"keep": {"deep": [1, "two", null]}, "gone": 1})
    );
    assert_eq!(
        call(&mut m2, &id, "storage.session.get", Value::Null),
        json!({}),
        "session is memory only"
    );

    call(&mut m2, &id, "storage.local.remove", json!("gone"));
    m2.flush().unwrap();
    assert_eq!(
        call(
            &mut manager(t.path()),
            &id,
            "storage.local.get",
            Value::Null
        ),
        json!({"keep": {"deep": [1, "two", null]}})
    );

    call(&mut m2, &id, "storage.local.clear", Value::Null);
    m2.flush().unwrap();
    assert_eq!(
        call(
            &mut manager(t.path()),
            &id,
            "storage.local.get",
            Value::Null
        ),
        json!({})
    );
}

#[test]
fn flush_is_idempotent_and_skips_clean_storage() {
    let (t, mut m, id) = setup();
    m.flush().unwrap();
    assert!(
        !t.path().join("storage").join(format!("{id}.json")).exists(),
        "nothing written for clean storage"
    );
    call(&mut m, &id, "storage.local.set", json!({"a": 1}));
    m.flush().unwrap();
    let file = t.path().join("storage").join(format!("{id}.json"));
    let first = fs::read_to_string(&file).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&first).unwrap(),
        json!({"a": 1})
    );
    m.flush().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), first);
}

#[test]
fn storage_of_different_extensions_is_separate() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let a = install_unpacked(&mut m, t.path(), "a", &[("manifest.json", MV3)]);
    let b = install_unpacked(
        &mut m,
        t.path(),
        "b",
        &[(
            "manifest.json",
            r#"{"manifest_version":3,"name":"B","version":"1"}"#,
        )],
    );
    assert_ne!(a, b);
    call(&mut m, &a, "storage.local.set", json!({"x": 1}));
    assert_eq!(
        call(&mut m, &b, "storage.local.get", Value::Null),
        json!({})
    );
}

#[test]
fn corrupt_storage_file_is_moved_aside() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(&mut m, t.path(), "s", &[("manifest.json", MV3)]);
    let file = t.path().join("storage").join(format!("{id}.json"));
    fs::write(&file, "{ not json").unwrap();
    let mut m2 = manager(t.path());
    assert_eq!(
        call(&mut m2, &id, "storage.local.get", Value::Null),
        json!({})
    );
    assert!(file.with_extension("json.bak").is_file());
    call(&mut m2, &id, "storage.local.set", json!({"a": 1}));
    m2.flush().unwrap();
    assert_eq!(
        call(
            &mut manager(t.path()),
            &id,
            "storage.local.get",
            Value::Null
        ),
        json!({"a": 1})
    );
}

#[test]
fn unsupported_unknown_and_disabled() {
    let (_t, mut m, id) = setup();
    for method in [
        "runtime.sendMessage",
        "tabs.sendMessage",
        "webRequest.onBeforeRequest",
        "alarms.create",
        "contextMenus.create",
        "notifications.create",
        "scripting.executeScript",
        "cookies.get",
        "permissions.request",
        "storage.managed.get",
        "storage.local.bogus",
        "storage",
        "",
        "tabs.remove",
    ] {
        assert_eq!(
            err(&mut m, &id, method, json!({})),
            "Not supported in Friebrogz",
            "{method}"
        );
    }
    let r = m.handle_rpc(
        "p".repeat(32).as_str(),
        &ctx(),
        "storage.local.get",
        Value::Null,
    );
    assert!(r.value.is_err());
    m.set_enabled(&id, false).unwrap();
    assert!(
        m.handle_rpc(&id, &ctx(), "storage.local.get", Value::Null)
            .value
            .is_err()
    );
    m.set_enabled(&id, true).unwrap();
    assert!(
        m.handle_rpc(&id, &ctx(), "storage.local.get", Value::Null)
            .value
            .is_ok()
    );
}

fn tab(id: u64, url: &str, title: &str) -> TabInfo {
    TabInfo {
        id,
        url: url.into(),
        title: title.into(),
    }
}

fn with_active(url: &str) -> RpcContext {
    RpcContext {
        tab: None,
        active_tab: Some(tab(7, url, "Title")),
        sender_url: String::new(),
    }
}

#[test]
fn tabs_query_returns_only_the_active_tab() {
    let (_t, mut m, id) = setup();
    let c = with_active("https://a.test/page#frag");
    let q =
        |m: &mut ExtensionManager, p: Value| m.handle_rpc(&id, &c, "tabs.query", p).value.unwrap();

    let r = q(&mut m, json!({"active": true, "currentWindow": true}));
    assert_eq!(r.as_array().unwrap().len(), 1);
    assert_eq!(r[0]["id"], 7);
    assert_eq!(r[0]["url"], "https://a.test/page#frag");
    assert_eq!(r[0]["title"], "Title");
    assert_eq!(r[0]["active"], true);
    assert_eq!(q(&mut m, json!({})).as_array().unwrap().len(), 1);
    assert_eq!(q(&mut m, Value::Null).as_array().unwrap().len(), 1);
    assert_eq!(q(&mut m, json!({"active": false})), json!([]));
    assert_eq!(
        q(&mut m, json!({"url": "https://a.test/*"}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        q(
            &mut m,
            json!({"url": ["https://b.test/*", "*://a.test/page"]})
        )
        .as_array()
        .unwrap()
        .len(),
        1
    );
    assert_eq!(q(&mut m, json!({"url": "https://b.test/*"})), json!([]));
    assert_eq!(
        q(&mut m, json!({"title": "Tit*"}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(q(&mut m, json!({"title": "Other"})), json!([]));
    assert!(
        m.handle_rpc(&id, &c, "tabs.query", json!({"url": "bogus"}))
            .value
            .is_err()
    );

    // Without an active tab there is nothing to return.
    assert_eq!(call(&mut m, &id, "tabs.query", json!({})), json!([]));
}

#[test]
fn tabs_create_update_and_window_close_return_effects() {
    let (_t, mut m, id) = setup();
    let c = with_active("https://a.test/");

    let r = m.handle_rpc(
        &id,
        &c,
        "tabs.create",
        json!({"url": "https://example.org/x"}),
    );
    assert_eq!(
        r.effects,
        [Effect::OpenTab {
            url: "https://example.org/x".into(),
            active: true
        }]
    );
    assert_eq!(r.value.unwrap()["url"], "https://example.org/x");

    let r = m.handle_rpc(
        &id,
        &c,
        "tabs.create",
        json!({"url": "options.html", "active": false}),
    );
    assert_eq!(
        r.effects,
        [Effect::OpenTab {
            url: format!("chrome-extension://{id}/options.html"),
            active: false
        }]
    );

    let r = m.handle_rpc(&id, &c, "tabs.create", json!({}));
    assert_eq!(
        r.effects,
        [Effect::OpenTab {
            url: "about:blank".into(),
            active: true
        }]
    );

    for bad in [
        "javascript:alert(1)",
        "data:text/html,hi",
        "file:///etc/passwd",
        "chrome-extension://zzzz/x.html",
        "http://",
    ] {
        let r = m.handle_rpc(&id, &c, "tabs.create", json!({"url": bad}));
        assert!(r.value.is_err(), "{bad}");
        assert!(r.effects.is_empty(), "{bad}");
    }

    let r = m.handle_rpc(
        &id,
        &c,
        "tabs.update",
        json!({"url": "https://example.org/next"}),
    );
    assert_eq!(
        r.effects,
        [Effect::UpdateActiveTab {
            url: "https://example.org/next".into()
        }]
    );
    assert_eq!(r.value.unwrap()["id"], 7);
    let r = m.handle_rpc(
        &id,
        &c,
        "tabs.update",
        json!({"tabId": 7, "url": "https://example.org/n2"}),
    );
    assert_eq!(r.effects.len(), 1);
    let r = m.handle_rpc(
        &id,
        &c,
        "tabs.update",
        json!({"tabId": 99, "url": "https://example.org/n3"}),
    );
    assert!(r.value.is_err() && r.effects.is_empty());
    let r = m.handle_rpc(&id, &c, "tabs.update", json!({"url": "javascript:1"}));
    assert!(r.value.is_err() && r.effects.is_empty());
    let r = m.handle_rpc(&id, &c, "tabs.update", json!({"pinned": true}));
    assert!(
        r.value.is_ok() && r.effects.is_empty(),
        "no url, no navigation"
    );
    let r = m.handle_rpc(
        &id,
        &ctx(),
        "tabs.update",
        json!({"url": "https://example.org/"}),
    );
    assert!(r.value.is_err(), "no active tab");

    let r = m.handle_rpc(&id, &ctx(), "window.close", Value::Null);
    assert_eq!(r.effects, [Effect::ClosePopup]);
    assert_eq!(r.value.unwrap(), Value::Null);
}

#[test]
fn badge_text_manifest_and_enabled_rulesets() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "b",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"__MSG_n__","version":"1","default_locale":"en",
                    "declarative_net_request":{"rule_resources":[
                        {"id":"on","enabled":true,"path":"on.json"},
                        {"id":"off","enabled":false,"path":"off.json"}]}}"#,
            ),
            (
                "_locales/en/messages.json",
                r#"{"n":{"message":"Localized"}}"#,
            ),
            ("on.json", "[]"),
            ("off.json", "[]"),
        ],
    );
    assert_eq!(
        call(&mut m, &id, "action.getBadgeText", json!({})),
        json!("")
    );
    call(&mut m, &id, "action.setBadgeText", json!({"text": "5"}));
    call(
        &mut m,
        &id,
        "action.setBadgeText",
        json!({"text": "T", "tabId": 3}),
    );
    assert_eq!(
        call(&mut m, &id, "action.getBadgeText", json!({})),
        json!("5")
    );
    assert_eq!(
        call(&mut m, &id, "action.getBadgeText", json!({"tabId": 3})),
        json!("T")
    );
    assert_eq!(
        call(&mut m, &id, "action.getBadgeText", json!({"tabId": 4})),
        json!("5")
    );
    assert_eq!(m.badge_text(&id, None), "5");
    assert_eq!(m.badge_text(&id, Some(3)), "T");
    call(&mut m, &id, "action.setBadgeText", json!({"text": ""}));
    assert_eq!(m.badge_text(&id, None), "");

    let manifest = call(&mut m, &id, "runtime.getManifest", Value::Null);
    assert_eq!(manifest["name"], "Localized");
    assert_eq!(manifest["manifest_version"], 3);
    assert_eq!(
        call(
            &mut m,
            &id,
            "declarativeNetRequest.getEnabledRulesets",
            json!({})
        ),
        json!(["on"])
    );
}
