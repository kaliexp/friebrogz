//! Background contexts, messaging, alarms and tab events through the public manager API, the
//! way the app drives them: bridge calls in, deliveries out, commands for the host.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{install_unpacked, manager};
use friebrogz_ext::messaging::Ctx;
use friebrogz_ext::{BgCommand, Caller, Effect, ExtensionManager, RpcContext, TabEntry, TabInfo, unix_ms};
use serde_json::{Value, json};
use tempfile::tempdir;

const NO_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
const PAGE: &str = "https://example.com/article";

const MV3: &str = r#"{"manifest_version":3,"name":"Bg","version":"1.0",
    "permissions":["alarms","tabs","scripting","storage"],"host_permissions":["<all_urls>"],
    "background":{"service_worker":"sw.js","type":"module"},
    "action":{"default_popup":"popup.html"},
    "content_scripts":[{"matches":["<all_urls>"],"js":["c.js"]}]}"#;

fn files(manifest: &str) -> Vec<(&str, &str)> {
    vec![
        ("manifest.json", manifest),
        ("sw.js", "// worker"),
        ("c.js", "// content"),
        ("popup.html", "<html></html>"),
    ]
}

fn setup() -> (tempfile::TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(&mut m, t.path(), "bg", &files(MV3));
    (t, m, id)
}

fn bg() -> RpcContext {
    RpcContext { caller: Caller::Background, ..RpcContext::default() }
}

fn popup() -> RpcContext {
    RpcContext { caller: Caller::Popup, ..RpcContext::default() }
}

fn tab_info(id: u64, url: &str) -> TabInfo {
    TabInfo { id, url: url.into(), title: format!("Tab {id}") }
}

fn content(tab: u64, key: &str, url: &str) -> RpcContext {
    RpcContext {
        caller: Caller::Content,
        tab: Some(tab_info(tab, url)),
        ctx_key: format!("t{key}"),
        ..RpcContext::default()
    }
}

fn subframe(tab: u64, key: &str, tab_url: &str, frame_url: &str) -> RpcContext {
    RpcContext { ctx_key: format!("s{key}"), sender_url: frame_url.into(), ..content(tab, key, tab_url) }
}

fn call(m: &mut ExtensionManager, id: &str, ctx: &RpcContext, method: &str, params: Value) -> Result<Value, String> {
    m.handle_rpc(id, ctx, method, params).value
}

fn ok(m: &mut ExtensionManager, id: &str, ctx: &RpcContext, method: &str, params: Value) -> Value {
    call(m, id, ctx, method, params).unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn poll(m: &mut ExtensionManager, id: &str, ctx: &RpcContext, events: &[&str]) -> Vec<Value> {
    // An empty slice leaves the reported listeners alone; a real poll always sends the full set.
    let params = if events.is_empty() { json!({}) } else { json!({ "events": events }) };
    let v = ok(m, id, ctx, "runtime.poll", params);
    v.as_array().unwrap().clone()
}

fn entry(id: u64, active: bool, loaded: bool) -> TabEntry {
    TabEntry {
        id,
        url: format!("https://t{id}.test/"),
        title: format!("Tab {id}"),
        active,
        pinned: false,
        audible: false,
        loaded,
        loading: false,
    }
}

/// Starts the background and lets it report: drains the install event and registers `events`.
fn run_background(m: &mut ExtensionManager, id: &str, events: &[&str]) -> Vec<Value> {
    let cmds = m.background_commands(Instant::now());
    assert!(
        cmds.iter().any(|c| matches!(c, BgCommand::Start { ext_id, .. } if ext_id == id)),
        "{cmds:?}"
    );
    poll(m, id, &bg(), events)
}

fn kinds(items: &[Value]) -> Vec<&str> {
    items.iter().map(|i| i["k"].as_str().unwrap()).collect()
}

#[test]
fn background_manifest_page_and_url() {
    let (_t, m, id) = setup();
    let ext = m.get(&id).unwrap();
    let bg = ext.background.as_ref().expect("background parsed");
    assert!(bg.is_worker() && !bg.persistent);
    assert_eq!(
        m.background_url(&id).unwrap().as_str(),
        format!("chrome-extension://{id}/_generated_background_page.html")
    );
    let (html, mime) = m.resource(&id, "/_generated_background_page.html", None).unwrap();
    let html = String::from_utf8(html).unwrap();
    assert_eq!(mime, "text/html");
    assert!(html.contains("<script type=\"module\" src=\"/sw.js\"></script>"), "{html}");
    let own = url::Url::parse(&format!("chrome-extension://{id}/")).unwrap();
    assert!(m.resource(&id, "/_generated_background_page.html", Some(&own)).is_some());
    let web = url::Url::parse("https://evil.test/").unwrap();
    assert!(m.resource(&id, "/_generated_background_page.html", Some(&web)).is_none());
    assert!(m.resource(&id, "/sw.js", Some(&web)).is_none());

    // The shim for the page defines worker globals; an extension without a background has none.
    let shim = m.background_shim(&id, "https://friebrogz.internal", "tok");
    assert!(shim.contains("importScripts") && shim.contains("\"background\""));
    assert!(m.page_shim(&id, "https://friebrogz.internal", "tok").contains("\"popup\""));
    assert!(!m.page_shim(&id, "https://friebrogz.internal", "tok").contains("importScripts"));
}

#[test]
fn background_runs_on_install_with_on_installed_and_stops_when_idle() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    // Nothing runs before an event: a freshly loaded manager has nothing to start until the
    // install armed it, which install_unpacked did.
    let cmds = m.background_commands(t0);
    assert_eq!(cmds.len(), 1);
    let BgCommand::Start { ext_id, url } = &cmds[0] else { panic!("{cmds:?}") };
    assert_eq!(ext_id, &id);
    assert!(url.as_str().ends_with("/_generated_background_page.html"));
    assert!(m.background_active(&id));
    assert!(m.background_commands(t0).is_empty(), "one start per wake");

    // The page's first poll reports it is running and hands over onInstalled.
    let items = poll(&mut m, &id, &bg(), &["runtime.onInstalled", "runtime.onMessage"]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0], json!({"k": "evt", "name": "runtime.onInstalled", "args": [{"reason": "install"}]}));

    assert!(m.background_commands(t0 + Duration::from_secs(29)).is_empty());
    let stop = m.background_commands(t0 + Duration::from_secs(31));
    assert_eq!(stop, vec![BgCommand::Stop { ext_id: id.clone() }]);
    assert!(!m.background_active(&id));
    assert!(m.active_backgrounds().is_empty());

    // The next message restarts it: the content script's message is queued for the new run.
    let c = content(7, "doc1", PAGE);
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": []}));
    ok(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": "again"}));
    let t1 = t0 + Duration::from_secs(40);
    let cmds = m.background_commands(t1);
    assert!(matches!(&cmds[..], [BgCommand::Start { .. }]), "{cmds:?}");
    let items = poll(&mut m, &id, &bg(), &["runtime.onMessage"]);
    assert_eq!(kinds(&items), ["msg"]);
    assert_eq!(items[0]["msg"], "again");
}

#[test]
fn a_pending_answer_or_an_open_port_keeps_the_background_alive() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["runtime.onMessage", "runtime.onConnect"]);
    let c = content(7, "d", PAGE);
    ok(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": 1}));
    let items = poll(&mut m, &id, &bg(), &[]);
    let rid = items.iter().find(|i| i["k"] == "msg").unwrap()["rid"].clone();
    assert!(m.background_commands(t0 + Duration::from_secs(120)).is_empty(), "still owes an answer");
    ok(&mut m, &id, &bg(), "runtime.respond", json!({"rid": rid, "v": 2}));
    assert_eq!(
        m.background_commands(t0 + Duration::from_secs(121)),
        vec![BgCommand::Stop { ext_id: id.clone() }]
    );

    // A port keeps it alive too.
    let t1 = t0 + Duration::from_secs(200);
    ok(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 2, "message": 1}));
    assert!(matches!(&m.background_commands(t1)[..], [BgCommand::Start { .. }]));
    poll(&mut m, &id, &bg(), &[]);
    let pid = ok(&mut m, &id, &c, "runtime.connect", json!({"lid": 1, "name": "keep"}))["pid"].clone();
    assert!(m.background_commands(t1 + Duration::from_secs(300)).is_empty());
    ok(&mut m, &id, &c, "port.disconnect", json!({"pid": pid}));
    assert_eq!(m.background_commands(t1 + Duration::from_secs(301)).len(), 1);
}

#[test]
fn persistent_mv2_background_starts_at_browser_start_and_never_idles() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "mv2",
        &[
            ("manifest.json", r#"{"manifest_version":2,"name":"P","version":"1","background":{"scripts":["a.js","b.js"]}}"#),
            ("a.js", ""),
            ("b.js", ""),
        ],
    );
    assert!(m.get(&id).unwrap().background.as_ref().unwrap().persistent);
    let t0 = Instant::now();
    assert!(matches!(&m.background_commands(t0)[..], [BgCommand::Start { .. }]));
    poll(&mut m, &id, &bg(), &[]);
    assert!(m.background_commands(t0 + Duration::from_secs(86_400)).is_empty());
    assert!(m.background_active(&id));
    let (html, _) = m.resource(&id, "/_generated_background_page.html", None).unwrap();
    let html = String::from_utf8(html).unwrap();
    assert!(html.find("/a.js").unwrap() < html.find("/b.js").unwrap());

    // On the next browser start it runs again without any event.
    drop(m);
    let mut m = manager(t.path());
    m.startup();
    assert!(matches!(&m.background_commands(Instant::now())[..], [BgCommand::Start { .. }]));
}

fn reload(root: &Path) -> ExtensionManager {
    manager(root)
}

#[test]
fn startup_and_install_events_follow_what_the_background_registered() {
    let (t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    drop(m);

    // Restart: the background does not listen for onStartup, so nothing is started.
    let mut m = reload(t.path());
    m.startup();
    assert!(m.background_commands(Instant::now()).is_empty());
    let c = content(1, "d", PAGE);
    assert_eq!(
        call(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": 1})).unwrap(),
        Value::Null,
        "it still listens for messages and starts for them"
    );
    assert_eq!(m.background_commands(Instant::now()).len(), 1);
    drop(m);

    // Now it registers for onStartup and gets the event at the next browser start.
    let mut m = reload(t.path());
    m.startup();
    m.background_commands(Instant::now());
    poll(&mut m, &id, &bg(), &["runtime.onMessage", "runtime.onStartup"]);
    drop(m);
    let mut m = reload(t.path());
    m.startup();
    assert_eq!(m.background_commands(Instant::now()).len(), 1);
    let items = poll(&mut m, &id, &bg(), &["runtime.onStartup"]);
    assert_eq!(items, vec![json!({"k": "evt", "name": "runtime.onStartup", "args": []})]);
    drop(m);

    // A new version of the extension: onInstalled with the reason "update".
    let updated = MV3.replace("\"1.0\"", "\"2.0\"");
    std::fs::write(t.path().join("src/bg/manifest.json"), updated).unwrap();
    let mut m = reload(t.path());
    m.startup();
    assert_eq!(m.background_commands(Instant::now()).len(), 1);
    let items = poll(&mut m, &id, &bg(), &["runtime.onInstalled"]);
    assert_eq!(
        items[0]["args"],
        json!([{"reason": "update", "previousVersion": "1.0"}])
    );
}

#[test]
fn content_script_round_trip_uses_browser_side_sender_facts() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    m.set_tabs(vec![entry(7, true, true)]);
    let c = content(7, "doc", PAGE);
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": []}));

    // The page tries to dress up the sender; the browser ignores all of it.
    let forged = json!({
        "cid": 41, "message": {"hello": "world"},
        "sender": {"url": "https://bank.test/", "id": "other", "tab": {"id": 999}},
        "tab": {"id": 999}, "url": "https://bank.test/", "tabId": 999, "frameId": 5
    });
    assert_eq!(ok(&mut m, &id, &c, "runtime.sendMessage", forged), Value::Null);

    let items = poll(&mut m, &id, &bg(), &["runtime.onMessage"]);
    let msg = items.iter().find(|i| i["k"] == "msg").expect("delivered");
    assert_eq!(msg["msg"], json!({"hello": "world"}));
    assert_eq!(msg["sender"]["tab"]["id"], 7);
    assert_eq!(msg["sender"]["tab"]["url"], "https://t7.test/", "from the browser's tab list");
    assert_eq!(msg["sender"]["url"], "https://t7.test/");
    assert_eq!(msg["sender"]["id"], id.as_str());
    assert_eq!(msg["sender"]["frameId"], 0);

    // Asynchronous answer: the content script polls, nothing yet, then the answer arrives.
    assert!(poll(&mut m, &id, &c, &[]).is_empty());
    let rid = msg["rid"].clone();
    ok(&mut m, &id, &bg(), "runtime.respond", json!({"rid": rid, "v": {"pong": true}}));
    let back = poll(&mut m, &id, &c, &[]);
    assert_eq!(back, vec![json!({"k": "resp", "cid": 41, "ok": true, "v": {"pong": true}})]);
}

#[test]
fn a_subframe_reports_its_own_url_and_frame_id() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    m.set_tabs(vec![entry(3, true, true)]);
    let top = content(3, "top", PAGE);
    let frame = subframe(3, "sub", PAGE, "https://ads.example/frame.html");
    ok(&mut m, &id, &top, "runtime.sendMessage", json!({"cid": 1, "message": "t"}));
    ok(&mut m, &id, &frame, "runtime.sendMessage", json!({"cid": 1, "message": "f"}));
    let items = poll(&mut m, &id, &bg(), &[]);
    let by = |m: &str| items.iter().find(|i| i["msg"] == m).unwrap().clone();
    assert_eq!((by("t")["sender"]["frameId"].clone(), by("t")["sender"]["url"].clone()), (json!(0), json!("https://t3.test/")));
    assert_eq!(by("f")["sender"]["frameId"], 1);
    assert_eq!(by("f")["sender"]["url"], "https://ads.example/frame.html");
    assert_eq!(by("f")["sender"]["tab"]["id"], 3);
}

#[test]
fn messages_to_nobody_fail_with_chromes_error() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["alarms.onAlarm"]);
    let c = content(7, "d", PAGE);
    // The background is known not to listen for messages.
    assert_eq!(
        call(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": 1})).unwrap_err(),
        NO_RECEIVER
    );
    assert_eq!(
        call(&mut m, &id, &c, "runtime.connect", json!({"lid": 1, "name": "x"})).unwrap_err(),
        NO_RECEIVER
    );
    // The popup is not open either.
    assert_eq!(
        call(&mut m, &id, &bg(), "runtime.sendMessage", json!({"cid": 2, "message": 1})).unwrap_err(),
        NO_RECEIVER
    );
}

#[test]
fn popup_and_background_talk_both_ways() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    ok(&mut m, &id, &popup(), "runtime.listeners", json!({"events": ["runtime.onMessage"]}));
    ok(&mut m, &id, &popup(), "runtime.sendMessage", json!({"cid": 1, "message": "from popup"}));
    let msg = poll(&mut m, &id, &bg(), &["runtime.onMessage"]).remove(0);
    assert_eq!(msg["sender"]["url"], format!("chrome-extension://{id}/popup.html"));
    assert!(msg["sender"].get("tab").is_none());
    ok(&mut m, &id, &bg(), "runtime.respond", json!({"rid": msg["rid"], "v": "ack"}));
    assert_eq!(poll(&mut m, &id, &popup(), &[])[0]["v"], "ack");

    ok(&mut m, &id, &bg(), "runtime.sendMessage", json!({"cid": 2, "message": "from bg"}));
    let msg = poll(&mut m, &id, &popup(), &["runtime.onMessage"]).remove(0);
    assert_eq!(msg["msg"], "from bg");
    ok(&mut m, &id, &popup(), "runtime.respond", json!({"rid": msg["rid"], "none": true}));
    let resp = poll(&mut m, &id, &bg(), &[]).remove(0);
    assert_eq!(resp["err"], "The message port closed before a response was received.");
}

#[test]
fn tabs_send_message_reaches_the_content_script_and_unloaded_tabs_fail() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    m.set_tabs(vec![entry(1, true, true), entry(2, false, false), entry(3, false, true)]);
    let c = content(1, "doc", "https://t1.test/");
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": ["runtime.onMessage"]}));

    ok(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 5, "tabId": 1, "message": {"to": "tab"}}));
    let items = poll(&mut m, &id, &c, &["runtime.onMessage"]);
    assert_eq!(items[0]["msg"], json!({"to": "tab"}));
    assert_eq!(items[0]["sender"]["url"], format!("chrome-extension://{id}/_generated_background_page.html"));
    ok(&mut m, &id, &c, "runtime.respond", json!({"rid": items[0]["rid"], "v": "got it"}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0], json!({"k": "resp", "cid": 5, "ok": true, "v": "got it"}));

    // An unloaded tab has no WebView.
    assert_eq!(
        call(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 6, "tabId": 2, "message": 1})).unwrap_err(),
        NO_RECEIVER
    );
    // A loaded tab without the content script listening, and a frame that does not exist.
    assert_eq!(
        call(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 7, "tabId": 3, "message": 1})).unwrap_err(),
        NO_RECEIVER
    );
    assert_eq!(
        call(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 8, "tabId": 1, "message": 1, "frameId": 4})).unwrap_err(),
        NO_RECEIVER
    );
    assert_eq!(
        call(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 9, "tabId": 99, "message": 1})).unwrap_err(),
        "No tab with id: 99."
    );
    // The tab navigates: its content scripts are gone.
    m.tab_gone(1);
    assert_eq!(
        call(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 10, "tabId": 1, "message": 1})).unwrap_err(),
        NO_RECEIVER
    );
    // The replaced page may still send one last poll; it cannot come back as a ghost. The
    // new document of the same tab (a new key) registers normally.
    assert!(call(&mut m, &id, &c, "runtime.poll", json!({"events": ["runtime.onMessage"]})).is_err());
    assert!(call(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": 1})).is_err());
    let fresh = content(1, "doc2", "https://t1.test/");
    ok(&mut m, &id, &fresh, "runtime.listeners", json!({"events": ["runtime.onMessage"]}));
    ok(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 11, "tabId": 1, "message": "hi"}));
    assert_eq!(poll(&mut m, &id, &fresh, &[])[0]["msg"], "hi");
}

#[test]
fn ports_connect_and_carry_messages_in_both_directions() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onConnect"]);
    m.set_tabs(vec![entry(1, true, true)]);
    let c = content(1, "doc", "https://t1.test/");
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": ["runtime.onConnect"]}));

    // content -> background
    let pid = ok(&mut m, &id, &c, "runtime.connect", json!({"lid": 7, "name": "chan"}))["pid"].clone();
    let conn = poll(&mut m, &id, &bg(), &[]).remove(0);
    assert_eq!((conn["k"].clone(), conn["name"].clone(), conn["pid"].clone()), (json!("conn"), json!("chan"), pid.clone()));
    assert_eq!(conn["sender"]["tab"]["id"], 1);
    ok(&mut m, &id, &c, "port.post", json!({"pid": pid, "msg": {"n": 1}}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0], json!({"k": "port", "pid": pid, "msg": {"n": 1}}));
    ok(&mut m, &id, &bg(), "port.post", json!({"pid": pid, "msg": {"n": 2}}));
    assert_eq!(poll(&mut m, &id, &c, &[])[0], json!({"k": "port", "pid": pid, "lid": 7, "msg": {"n": 2}}));
    ok(&mut m, &id, &bg(), "port.disconnect", json!({"pid": pid}));
    assert_eq!(poll(&mut m, &id, &c, &[])[0], json!({"k": "disc", "pid": pid, "lid": 7}));
    assert!(call(&mut m, &id, &c, "port.post", json!({"pid": pid, "msg": 1})).is_err());

    // background -> content (tabs.connect)
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": ["runtime.onConnect"]}));
    let pid = ok(&mut m, &id, &bg(), "tabs.connect", json!({"lid": 1, "tabId": 1, "name": "down"}))["pid"].clone();
    let conn = poll(&mut m, &id, &c, &[]).remove(0);
    assert_eq!(conn["name"], "down");
    ok(&mut m, &id, &c, "port.post", json!({"pid": pid, "msg": "up"}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0]["msg"], "up");

    // The page navigates away: the other end hears the disconnect.
    m.tab_gone(1);
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0], json!({"k": "disc", "pid": pid, "lid": 1}));
}

#[test]
fn a_stranger_cannot_use_someone_elses_port_or_answer() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onConnect", "runtime.onMessage"]);
    let owner = content(1, "owner", PAGE);
    let evil = content(2, "evil", "https://evil.test/");
    ok(&mut m, &id, &owner, "runtime.listeners", json!({"events": []}));
    ok(&mut m, &id, &evil, "runtime.listeners", json!({"events": []}));
    let pid = ok(&mut m, &id, &owner, "runtime.connect", json!({"lid": 1, "name": "x"}))["pid"].clone();
    assert!(call(&mut m, &id, &evil, "port.post", json!({"pid": pid, "msg": "inject"})).is_err());
    ok(&mut m, &id, &evil, "port.disconnect", json!({"pid": pid}));
    ok(&mut m, &id, &owner, "port.post", json!({"pid": pid, "msg": "still open"}));
    let items = poll(&mut m, &id, &bg(), &[]);
    assert_eq!(kinds(&items), ["conn", "port"]);

    ok(&mut m, &id, &owner, "runtime.sendMessage", json!({"cid": 1, "message": "q"}));
    let rid = poll(&mut m, &id, &bg(), &[]).remove(0)["rid"].clone();
    ok(&mut m, &id, &evil, "runtime.respond", json!({"rid": rid, "v": "forged"}));
    assert!(poll(&mut m, &id, &owner, &[]).is_empty());
}

#[test]
fn content_scripts_cannot_call_privileged_apis() {
    let (_t, mut m, id) = setup();
    m.set_tabs(vec![entry(1, true, true)]);
    let c = content(1, "doc", PAGE);
    for (method, params) in [
        ("tabs.query", json!({})),
        ("tabs.get", json!({"tabId": 1})),
        ("tabs.remove", json!({"tabIds": [1]})),
        ("tabs.create", json!({"url": "https://x.test/"})),
        ("tabs.sendMessage", json!({"cid": 1, "tabId": 1, "message": 1})),
        ("alarms.create", json!({"name": "x", "info": {"delayInMinutes": 1}})),
        ("scripting.executeScript", json!({"cid": 1, "injection": {"target": {"tabId": 1}, "func": "()=>1"}})),
        ("action.setBadgeText", json!({"text": "x"})),
        ("declarativeNetRequest.updateDynamicRules", json!({"addRules": []})),
        ("window.close", Value::Null),
    ] {
        assert_eq!(
            call(&mut m, &id, &c, method, params).unwrap_err(),
            "Not allowed in content scripts",
            "{method}"
        );
    }
    // What a content script may do.
    assert!(call(&mut m, &id, &c, "storage.local.get", Value::Null).is_ok());
    assert!(call(&mut m, &id, &c, "runtime.getManifest", Value::Null).is_ok());
    // The same calls from the extension's own pages work.
    assert!(call(&mut m, &id, &bg(), "tabs.query", json!({})).is_ok());
    assert!(call(&mut m, &id, &popup(), "alarms.getAll", json!({})).is_ok());
    // A content call must name a valid document key.
    let bad = RpcContext { ctx_key: String::new(), ..c.clone() };
    assert!(call(&mut m, &id, &bad, "runtime.poll", json!({})).is_err());
    let no_tab = RpcContext { tab: None, ..c };
    assert!(call(&mut m, &id, &no_tab, "storage.local.get", Value::Null).is_ok());
}

#[test]
fn storage_changes_reach_the_other_contexts_only() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["storage.onChanged"]);
    let c = content(1, "doc", PAGE);
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": ["storage.onChanged"]}));
    ok(&mut m, &id, &popup(), "runtime.listeners", json!({"events": ["storage.onChanged"]}));

    ok(&mut m, &id, &popup(), "storage.local.set", json!({"k": 1}));
    let evt = json!({"k": "evt", "name": "storage.onChanged", "args": [{"k": {"newValue": 1}}, "local"]});
    assert_eq!(poll(&mut m, &id, &bg(), &[]), vec![evt.clone()]);
    assert_eq!(poll(&mut m, &id, &c, &[]), vec![evt]);
    assert!(poll(&mut m, &id, &popup(), &[]).is_empty(), "the writer fires its own listeners");

    // No change, no event; sync reports its own area name.
    ok(&mut m, &id, &popup(), "storage.local.set", json!({"k": 1}));
    ok(&mut m, &id, &c, "storage.sync.set", json!({"s": "x"}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0]["args"][1], "local".replace("local", "sync"));
    assert_eq!(poll(&mut m, &id, &popup(), &[])[0]["args"][1], "sync");
}

#[test]
fn a_storage_change_wakes_a_stopped_background_that_listens() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["storage.onChanged"]);
    assert_eq!(m.background_commands(t0 + Duration::from_secs(31)).len(), 1);
    ok(&mut m, &id, &popup(), "storage.local.set", json!({"k": 1}));
    assert!(matches!(&m.background_commands(t0 + Duration::from_secs(32))[..], [BgCommand::Start { .. }]));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0]["name"], "storage.onChanged");
}

#[test]
fn alarms_are_created_listed_cleared_and_fire_into_the_background() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["alarms.onAlarm"]);
    ok(&mut m, &id, &bg(), "alarms.create", json!({"name": "soon", "info": {"delayInMinutes": 0.05}}));
    ok(&mut m, &id, &bg(), "alarms.create", json!({"name": "later", "info": {"delayInMinutes": 60}}));
    let all = ok(&mut m, &id, &bg(), "alarms.getAll", json!({}));
    assert_eq!(all.as_array().unwrap().len(), 2);
    let soon = ok(&mut m, &id, &bg(), "alarms.get", json!({"name": "soon"}));
    assert_eq!(soon["name"], "soon");
    let at = soon["scheduledTime"].as_u64().unwrap();
    assert!(at > unix_ms() && at <= unix_ms() + 3_100, "unpacked minimum is one second, 0.05 min = 3 s");
    assert_eq!(m.next_alarm_ms(), Some(at));
    assert_eq!(ok(&mut m, &id, &bg(), "alarms.get", json!({"name": "nope"})), Value::Null);

    assert!(!m.fire_due_alarms(at - 1));
    assert!(m.fire_due_alarms(at));
    let items = poll(&mut m, &id, &bg(), &[]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "alarms.onAlarm");
    assert_eq!(items[0]["args"][0]["name"], "soon");
    assert_eq!(ok(&mut m, &id, &bg(), "alarms.clear", json!({"name": "later"})), json!(true));
    assert_eq!(ok(&mut m, &id, &bg(), "alarms.clear", json!({"name": "later"})), json!(false));
    assert_eq!(ok(&mut m, &id, &bg(), "alarms.getAll", json!({})), json!([]));
    assert_eq!(ok(&mut m, &id, &bg(), "alarms.clearAll", json!({})), json!(false));
    assert!(call(&mut m, &id, &bg(), "alarms.create", json!({"name": "x", "info": {}})).is_err());
}

#[test]
fn alarms_survive_a_browser_restart_and_wake_the_background() {
    let (t, mut m, id) = setup();
    run_background(&mut m, &id, &["alarms.onAlarm"]);
    ok(&mut m, &id, &bg(), "alarms.create", json!({"name": "tick", "info": {"periodInMinutes": 1}}));
    ok(&mut m, &id, &bg(), "alarms.create", json!({"name": "once", "info": {"when": unix_ms() + 500}}));
    // No flush: alarms are written as they change.
    drop(m);

    let mut m = reload(t.path());
    m.startup();
    assert!(m.background_commands(Instant::now()).is_empty(), "nothing is due yet, nothing runs");
    assert!(m.next_alarm_ms().is_some());
    let later = unix_ms() + 10 * 60_000;
    assert!(m.fire_due_alarms(later));
    let cmds = m.background_commands(Instant::now());
    assert!(matches!(&cmds[..], [BgCommand::Start { .. }]), "{cmds:?}");
    let names: Vec<String> = poll(&mut m, &id, &bg(), &["alarms.onAlarm"])
        .iter()
        .map(|i| i["args"][0]["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"once".to_owned()) && names.contains(&"tick".to_owned()));
    let left = ok(&mut m, &id, &bg(), "alarms.getAll", json!({}));
    assert_eq!(left.as_array().unwrap().len(), 1, "the periodic alarm stays: {left}");
    assert_eq!(left[0]["periodInMinutes"], 1.0);
}

#[test]
fn tab_events_follow_the_tab_list_and_wake_a_listening_background() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["tabs.onCreated", "tabs.onUpdated", "tabs.onActivated", "tabs.onRemoved"]);
    m.set_tabs(vec![entry(1, true, true)]);
    assert!(poll(&mut m, &id, &bg(), &[]).is_empty(), "the first list is not news");

    let mut second = entry(2, true, true);
    second.url = "https://new.test/".into();
    let mut first = entry(1, false, true);
    first.title = "renamed".into();
    m.set_tabs(vec![first.clone(), second.clone()]);
    let items = poll(&mut m, &id, &bg(), &[]);
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["tabs.onCreated", "tabs.onUpdated", "tabs.onActivated"]);
    assert_eq!(items[0]["args"][0]["id"], 2);
    assert_eq!(items[1]["args"][0], 1);
    assert_eq!(items[1]["args"][1], json!({"title": "renamed"}));
    assert_eq!(items[2]["args"][0], json!({"tabId": 2, "windowId": 1, "previousTabId": 1}));

    // Stopped, it is started for a tab it listens to.
    assert_eq!(m.background_commands(t0 + Duration::from_secs(31)).len(), 1);
    m.set_tabs(vec![second]);
    assert!(matches!(&m.background_commands(t0 + Duration::from_secs(32))[..], [BgCommand::Start { .. }]));
    let items = poll(&mut m, &id, &bg(), &[]);
    assert_eq!(items[0], json!({"k": "evt", "name": "tabs.onRemoved", "args": [1, {"windowId": 1, "isWindowClosing": false}]}));
}

#[test]
fn tabs_query_get_and_remove_use_the_real_tab_list() {
    let (_t, mut m, id) = setup();
    let mut pinned = entry(1, false, true);
    pinned.pinned = true;
    m.set_tabs(vec![pinned, entry(2, true, true), entry(3, false, false)]);
    let ids = |v: Value| -> Vec<u64> { v.as_array().unwrap().iter().map(|t| t["id"].as_u64().unwrap()).collect() };

    assert_eq!(ids(ok(&mut m, &id, &bg(), "tabs.query", json!({}))), [1, 2, 3]);
    assert_eq!(ids(ok(&mut m, &id, &bg(), "tabs.query", json!({"active": true, "currentWindow": true}))), [2]);
    assert_eq!(ids(ok(&mut m, &id, &bg(), "tabs.query", json!({"url": "https://t3.test/*"}))), [3]);
    assert_eq!(ids(ok(&mut m, &id, &bg(), "tabs.query", json!({"pinned": true}))), [1]);
    assert_eq!(ids(ok(&mut m, &id, &popup(), "tabs.query", json!({"discarded": true}))), [3]);
    assert!(call(&mut m, &id, &bg(), "tabs.query", json!({"url": "nonsense"})).is_err());

    let tab = ok(&mut m, &id, &bg(), "tabs.get", json!({"tabId": 2}));
    assert_eq!((tab["id"].clone(), tab["index"].clone(), tab["active"].clone()), (json!(2), json!(1), json!(true)));
    assert_eq!(call(&mut m, &id, &bg(), "tabs.get", json!({"tabId": 9})).unwrap_err(), "No tab with id: 9.");

    let r = m.handle_rpc(&id, &bg(), "tabs.remove", json!({"tabIds": [1, 3]}));
    assert!(r.value.is_ok());
    assert_eq!(r.effects, vec![Effect::CloseTab { tab: 1 }, Effect::CloseTab { tab: 3 }]);
    let r = m.handle_rpc(&id, &bg(), "tabs.remove", json!({"tabIds": 2}));
    assert_eq!(r.effects, vec![Effect::CloseTab { tab: 2 }]);
    let r = m.handle_rpc(&id, &bg(), "tabs.remove", json!({"tabIds": [2, 77]}));
    assert_eq!(r.value.unwrap_err(), "No tab with id: 77.");
    assert!(r.effects.is_empty());
}

#[test]
fn scripting_runs_functions_and_files_in_the_tab_and_reports_back() {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let mut f = files(MV3);
    f.push(("inject.js", "window.__injected = 1;"));
    f.push(("style.css", "body{color:red}"));
    let id = install_unpacked(&mut m, t.path(), "bg", &f);
    run_background(&mut m, &id, &[]);
    m.set_tabs(vec![entry(1, true, true), entry(2, false, false)]);

    let r = m.handle_rpc(
        &id,
        &bg(),
        "scripting.executeScript",
        json!({"cid": 3, "injection": {"target": {"tabId": 1}, "func": "(a, b) => a + b", "args": [40, 2]}}),
    );
    assert!(r.value.is_ok(), "{:?}", r.value);
    let [Effect::EvalInTab { tab, eid, script }] = &r.effects[..] else { panic!("{:?}", r.effects) };
    assert_eq!(*tab, 1);
    assert!(script.contains("((a, b) => a + b).apply(null, [40,2])"));
    assert!(script.contains(friebrogz_ext::EXEC_URL_PLACEHOLDER));
    assert!(m.exec_result(&id, *eid, &json!({"ok": 42})));
    assert_eq!(
        poll(&mut m, &id, &bg(), &[])[0],
        json!({"k": "resp", "cid": 3, "ok": true, "v": [{"frameId": 0, "documentId": "", "result": 42}]})
    );
    assert!(!m.exec_result(&id, *eid, &json!({"ok": 1})), "one answer per script");

    // An undefined result and a thrown error.
    let r = m.handle_rpc(&id, &bg(), "scripting.executeScript", json!({"cid": 4, "injection": {"target": {"tabId": 1}, "files": ["inject.js"]}}));
    let [Effect::EvalInTab { eid, script, .. }] = &r.effects[..] else { panic!() };
    assert!(script.contains("window.__injected = 1;"));
    m.exec_result(&id, *eid, &json!({"u": true}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0]["v"], json!([{"frameId": 0, "documentId": ""}]));
    let r = m.handle_rpc(&id, &bg(), "scripting.executeScript", json!({"cid": 5, "injection": {"target": {"tabId": 1}, "func": "() => { throw new Error('boom') }"}}));
    let [Effect::EvalInTab { eid, .. }] = &r.effects[..] else { panic!() };
    m.exec_result(&id, *eid, &json!({"err": "boom"}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0], json!({"k": "resp", "cid": 5, "err": "boom"}));

    // CSS resolves to undefined.
    let r = m.handle_rpc(&id, &bg(), "scripting.insertCSS", json!({"cid": 6, "injection": {"target": {"tabId": 1}, "files": ["style.css"]}}));
    let [Effect::EvalInTab { eid, script, .. }] = &r.effects[..] else { panic!() };
    assert!(script.contains("body{color:red}"));
    m.exec_result(&id, *eid, &json!({"u": true}));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0], json!({"k": "resp", "cid": 6, "ok": true}));

    // Refused: unloaded tab, other frames, both func and files, a file outside the extension.
    for (inj, msg) in [
        (json!({"target": {"tabId": 2}, "func": "()=>1"}), "No tab with id: 2."),
        (json!({"target": {"tabId": 77}, "func": "()=>1"}), "No tab with id: 77."),
        (json!({"target": {"tabId": 1, "frameIds": [3]}, "func": "()=>1"}), "Not supported in Friebrogz: only the top frame (frameId 0) can be targeted"),
        (json!({"target": {"tabId": 1}, "func": "()=>1", "files": ["inject.js"]}), "Exactly one of 'func' and 'files' must be specified."),
        (json!({"target": {"tabId": 1}, "files": ["../../../etc/passwd"]}), "Could not load file: '../../../etc/passwd'."),
    ] {
        let r = m.handle_rpc(&id, &bg(), "scripting.executeScript", json!({"cid": 9, "injection": inj}));
        assert_eq!(r.value.unwrap_err(), msg);
        assert!(r.effects.is_empty());
    }
}

#[test]
fn action_click_reaches_the_background_when_it_listens() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["action.onClicked"]);
    m.set_tabs(vec![entry(4, true, true)]);
    assert_eq!(m.background_commands(t0 + Duration::from_secs(31)).len(), 1);
    assert!(m.action_clicked(&id, Some(4)));
    assert!(matches!(&m.background_commands(t0 + Duration::from_secs(32))[..], [BgCommand::Start { .. }]));
    let evt = poll(&mut m, &id, &bg(), &[]).remove(0);
    assert_eq!(evt["name"], "action.onClicked");
    assert_eq!(evt["args"][0]["id"], 4);
    assert!(!m.action_clicked("nosuchextensionxxxxxxxxxxxxxxxxx", None));
}

#[test]
fn disabling_or_removing_stops_the_background_and_refuses_its_calls() {
    let (_t, mut m, id) = setup();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    m.set_enabled(&id, false).unwrap();
    assert_eq!(m.background_commands(Instant::now()), vec![BgCommand::Stop { ext_id: id.clone() }]);
    assert!(!m.background_active(&id));
    assert!(call(&mut m, &id, &bg(), "runtime.poll", json!({})).is_err());
    assert!(m.background_commands(Instant::now() + Duration::from_secs(600)).is_empty());

    m.set_enabled(&id, true).unwrap();
    assert!(matches!(&m.background_commands(Instant::now())[..], [BgCommand::Start { .. }]));
    poll(&mut m, &id, &bg(), &[]);
    m.uninstall(&id).unwrap();
    assert_eq!(m.background_commands(Instant::now()), vec![BgCommand::Stop { ext_id: id.clone() }]);
    assert!(!m.background_active(&id));
}

#[test]
fn crash_restarts_only_after_the_cooldown_and_drops_pending_requests() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    let c = content(1, "d", PAGE);
    ok(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 1, "message": 1}));
    poll(&mut m, &id, &bg(), &[]);
    m.background_stopped(&id, t0, true);
    // The sender hears that the receiver went away.
    assert_eq!(poll(&mut m, &id, &c, &[])[0]["err"], "The message port closed before a response was received.");
    ok(&mut m, &id, &c, "runtime.sendMessage", json!({"cid": 2, "message": 1}));
    assert!(m.background_commands(t0 + Duration::from_secs(1)).is_empty(), "cooldown");
    assert!(matches!(&m.background_commands(t0 + Duration::from_secs(6))[..], [BgCommand::Start { .. }]));
    assert_eq!(poll(&mut m, &id, &bg(), &[])[0]["msg"], 1, "the request made during the cooldown survives");
}

#[test]
fn ready_contexts_and_deadlines_drive_the_host() {
    let (_t, mut m, id) = setup();
    let t0 = Instant::now();
    run_background(&mut m, &id, &["runtime.onMessage"]);
    m.take_ready();
    let c = content(1, "d", PAGE);
    ok(&mut m, &id, &c, "runtime.listeners", json!({"events": ["runtime.onMessage"]}));
    m.set_tabs(vec![entry(1, true, true)]);
    ok(&mut m, &id, &bg(), "tabs.sendMessage", json!({"cid": 1, "tabId": 1, "message": "x"}));
    let ready = m.take_ready();
    assert_eq!(ready, vec![(id.clone(), Ctx::Frame { tab: 1, key: "d".into() })]);
    assert!(m.has_output(&id, &ready[0].1));
    assert_eq!(m.drain(&id, &ready[0].1).len(), 1);
    assert!(!m.has_output(&id, &ready[0].1));
    assert!(m.take_ready().is_empty());

    // The host sleeps until the idle deadline.
    let next = m.next_deadline(t0).unwrap();
    assert!(next > t0 + Duration::from_secs(25) && next <= t0 + Duration::from_secs(31), "{:?}", next - t0);
}
