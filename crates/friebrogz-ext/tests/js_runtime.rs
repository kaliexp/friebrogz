//! Runs the generated JavaScript in Node's `vm` with a fake page (see harness.js).
//! Skipped with a message when `node` is not installed.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use friebrogz_ext::ExtensionManager;
use serde_json::{Value, json};
use tempfile::tempdir;
use url::Url;

const BASE: &str = "https://friebrogz.internal";

fn node() -> Option<&'static str> {
    let ok = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        eprintln!("skipping: `node` not found, generated JS is not executed or syntax-checked");
    }
    ok.then_some("node")
}

fn harness() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness.js")
}

fn run_scenarios(dir: &Path, scenarios: &[Value]) -> Vec<Value> {
    let file = dir.join("scenarios.json");
    fs::write(&file, serde_json::to_vec(scenarios).unwrap()).unwrap();
    let out = Command::new("node")
        .arg(harness())
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "harness failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    for (i, r) in results.iter().enumerate() {
        assert!(r["error"].is_null(), "scenario {i}: {}", r["error"]);
    }
    results
}

fn syntax_check(dir: &Path, name: &str, js: &str) {
    let p = dir.join(format!("{name}.js"));
    fs::write(&p, js).unwrap();
    let out = Command::new("node")
        .arg("--check")
        .arg(&p)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name}: syntax error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn inject_js(m: &ExtensionManager, page: &str) -> String {
    let r = m.content_injections(&Url::parse(page).unwrap(), BASE, &|id| format!("tok-{id}"));
    assert_eq!(r.len(), 1);
    r[0].js.clone()
}

fn tagged<'a>(snap: &'a Value, tag: &str) -> Vec<&'a Value> {
    snap["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get(0).and_then(Value::as_str) == Some(tag))
        .collect()
}

fn logs(snap: &Value) -> Value {
    snap["log"].clone()
}

const PUSH: &str = "(window.__log = window.__log || []).push";

fn run_at_extension() -> (tempfile::TempDir, ExtensionManager, String) {
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let files: Vec<(String, String)> = [
        ("start", "start"),
        ("end", "end"),
        ("idle", "idle"),
        ("frames", "frames"),
        ("glob", "glob"),
    ]
    .iter()
    .map(|(f, tag)| (format!("{f}.js"), format!("{PUSH}('{tag}');")))
    .collect();
    let manifest = r#"{"manifest_version":3,"name":"RunAt","version":"1","content_scripts":[
        {"matches":["https://*.example.com/*"],"exclude_matches":["https://private.example.com/*"],"run_at":"document_start","js":["start.js"]},
        {"matches":["https://*.example.com/*"],"exclude_matches":["https://private.example.com/*"],"run_at":"document_end","js":["end.js"]},
        {"matches":["https://*.example.com/*"],"exclude_matches":["https://private.example.com/*"],"js":["idle.js"]},
        {"matches":["https://*.example.com/*"],"exclude_matches":["https://private.example.com/*"],"all_frames":true,"run_at":"document_start","js":["frames.js"]},
        {"matches":["https://*.example.com/*"],"include_globs":["*docs*"],"exclude_globs":["*secret*"],"run_at":"document_start","js":["glob.js"]},
        {"matches":["https://frame.test/*"],"all_frames":true,"css":["frame.css"]}
    ]}"#;
    let mut all: Vec<(&str, &str)> =
        vec![("manifest.json", manifest), ("frame.css", ".frame-css{}")];
    all.extend(files.iter().map(|(a, b)| (a.as_str(), b.as_str())));
    let id = install_unpacked(&mut m, t.path(), "runat", &all);
    (t, m, id)
}

fn sc(script: &str, href: &str, top: bool, ready: &str, steps: Value) -> Value {
    json!({"scripts": [script], "href": href, "top": top, "readyState": ready, "steps": steps})
}

#[test]
fn run_at_url_checks_and_frames_at_runtime() {
    if node().is_none() {
        return;
    }
    let (t, m, _) = run_at_extension();
    let top_js = inject_js(&m, "https://www.example.com/docs");
    syntax_check(t.path(), "runat", &top_js);
    let docs = "https://www.example.com/docs";

    let results = run_scenarios(
        t.path(),
        &[
            // 0: loading document, DOMContentLoaded, then the 200 ms timer.
            sc(
                &top_js,
                docs,
                true,
                "loading",
                json!([
                    {"run": 0}, {"snap": "a"}, {"doc": "DOMContentLoaded"}, {"flush": true}, {"snap": "b"},
                    {"timers": true}, {"snap": "c"}
                ]),
            ),
            // 1: `load` fires first, so document_idle must not run again later.
            sc(
                &top_js,
                docs,
                true,
                "loading",
                json!([
                    {"run": 0}, {"win": "load"}, {"snap": "a"}, {"doc": "DOMContentLoaded"}, {"timers": true}, {"snap": "b"}
                ]),
            ),
            // 2: already complete: everything runs immediately in manifest order.
            sc(
                &top_js,
                docs,
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            // 3: iframe of the same URL: only all_frames entries run.
            sc(
                &top_js,
                docs,
                false,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            // 4: exclude_matches is checked at runtime.
            sc(
                &top_js,
                "https://private.example.com/docs",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            // 5: include_globs and exclude_globs are checked at runtime; the fragment does not matter for matches.
            sc(
                &top_js,
                "https://www.example.com/blog",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            sc(
                &top_js,
                "https://www.example.com/docs/secret",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            sc(
                &top_js,
                "https://www.example.com/docs#frag",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            // 8: other host entirely.
            sc(
                &top_js,
                "https://example.org/docs",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
        ],
    );

    let s = |i: usize, name: &str| results[i]["snaps"][name].clone();
    assert_eq!(logs(&s(0, "a")), json!(["start", "frames", "glob"]));
    assert_eq!(s(0, "a")["timers"], json!([]));
    assert_eq!(logs(&s(0, "b")), json!(["start", "frames", "glob", "end"]));
    assert_eq!(
        s(0, "b")["timers"],
        json!([200]),
        "document_idle waits 200 ms after DOMContentLoaded"
    );
    assert_eq!(
        logs(&s(0, "c")),
        json!(["start", "frames", "glob", "end", "idle"])
    );

    assert_eq!(
        logs(&s(1, "a")),
        json!(["start", "frames", "glob", "idle"]),
        "load runs document_idle"
    );
    assert_eq!(
        logs(&s(1, "b")),
        json!(["start", "frames", "glob", "idle", "end"]),
        "idle runs only once"
    );

    assert_eq!(
        logs(&s(2, "a")),
        json!(["start", "end", "idle", "frames", "glob"])
    );
    assert_eq!(logs(&s(3, "a")), json!(["frames"]));
    assert_eq!(
        logs(&s(4, "a")),
        json!(["glob"]),
        "entries with exclude_matches are skipped; the glob entry has none"
    );
    assert_eq!(logs(&s(5, "a")), json!(["start", "end", "idle", "frames"]));
    assert_eq!(logs(&s(6, "a")), json!(["start", "end", "idle", "frames"]));
    assert_eq!(
        logs(&s(7, "a")),
        json!(["start", "end", "idle", "frames", "glob"])
    );
    assert_eq!(logs(&s(8, "a")), json!([]));
    for r in &results {
        for snap in r["snaps"].as_object().unwrap().values() {
            if snap.is_object() {
                assert_eq!(snap["thrown"], json!([]));
                assert_eq!(snap["keys"], json!([]), "no globals are leaked onto window");
            }
        }
    }

    // An iframe whose URL differs from the top page: the script was built for another page.
    let other_js = inject_js(&m, "https://other.test/");
    let frame = run_scenarios(
        t.path(),
        &[
            sc(
                &other_js,
                "https://frame.test/inner",
                false,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            sc(
                &other_js,
                "https://frame.test/inner",
                true,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
            sc(
                &other_js,
                "https://elsewhere.test/",
                false,
                "complete",
                json!([{"run": 0}, {"snap": "a"}]),
            ),
        ],
    );
    assert_eq!(
        frame[0]["snaps"]["a"]["styles"],
        json!([".frame-css{}"]),
        "all_frames css is injected after the URL check"
    );
    assert_eq!(frame[0]["snaps"]["a"]["log"], json!([]));
    assert_eq!(frame[1]["snaps"]["a"]["styles"], json!([".frame-css{}"]));
    assert_eq!(frame[2]["snaps"]["a"]["styles"], json!([]));
}

const PROBE: &str = r#"
var L = (window.__log = window.__log || []);
function log() { L.push([].slice.call(arguments)); }
log('ids', chrome === browser, typeof window.chrome, typeof window.browser, chrome.runtime.id);
log('url', chrome.runtime.getURL('/a/b.js'), chrome.runtime.getURL('c.png'));
var mf = chrome.runtime.getManifest(); mf.name = 'mutated';
log('manifest', chrome.runtime.getManifest().name, chrome.runtime.getManifest().manifest_version);
log('msg', chrome.i18n.getMessage('greet', ['Bob', 'x']), chrome.i18n.getMessage('missing'),
    chrome.i18n.getMessage('ph', 'Zed'), chrome.i18n.getMessage('ph'), chrome.i18n.getMessage('dollar'),
    chrome.i18n.getMessage('GREET', 'Al'));
log('msg-predefined', chrome.i18n.getMessage('@@ui_locale'), chrome.i18n.getMessage('@@extension_id') === chrome.runtime.id,
    chrome.i18n.getMessage('@@bidi_dir'), chrome.i18n.getUILanguage());
chrome.storage.local.onChanged.addListener(function (c) { log('area-onChanged', c); });
chrome.storage.onChanged.addListener(function (c, a) { log('onChanged', c, a); });
chrome.storage.local.set({ a: 1 }, function (r) { log('set-cb', arguments.length, chrome.runtime.lastError === undefined); });
chrome.storage.sync.set({ same: 1 }).then(function (r) { log('set-promise', r === undefined); });
chrome.storage.local.get(null, function (r) { log('get-cb', r === undefined, chrome.runtime.lastError && chrome.runtime.lastError.message); });
chrome.storage.local.get('k').then(null, function (e) { log('get-reject', e instanceof Error, e.message); });
chrome.storage.local.getBytesInUse(null, function (n) { log('bytes', n); });
chrome.storage.session.get({ d: 1 }).then(function (r) { log('session', r); });
chrome.runtime.sendMessage({ x: 1 }, function (r) { log('sendMessage-cb', r === undefined, chrome.runtime.lastError && chrome.runtime.lastError.message); });
Promise.resolve().then(function () { log('lastError-after', typeof chrome.runtime.lastError); });
chrome.tabs.sendMessage(1, {}).then(null, function (e) { log('tabs.sendMessage', e.message); });
[['runtime', 'getBackgroundPage'], ['tabs', 'executeScript'], ['cookies', 'get'],
 ['notifications', 'create'], ['contextMenus', 'create'], ['permissions', 'request'],
 ['webRequest', 'handlerBehaviorChanged'], ['windows', 'getCurrent'], ['runtime', 'openOptionsPage'],
 ['action', 'setTitle'], ['declarativeNetRequest', 'updateEnabledRulesets']].forEach(function (p) {
  chrome[p[0]][p[1]]().then(null, function (e) { log('unsupported', p[0] + '.' + p[1], e.message); });
});
var events = [['runtime', 'onMessage'], ['runtime', 'onInstalled'], ['tabs', 'onUpdated'], ['webRequest', 'onBeforeRequest'],
  ['alarms', 'onAlarm'], ['contextMenus', 'onClicked'], ['notifications', 'onClicked'], ['cookies', 'onChanged'],
  ['permissions', 'onAdded'], ['action', 'onClicked']];
var evok = events.map(function (p) {
  var e = chrome[p[0]][p[1]]; e.addListener(function () {});
  return e.hasListener(function () {}) === false && typeof e.removeListener === 'function';
});
log('events', evok.every(Boolean), evok.length);
chrome.tabs.update(5, { url: 'https://x.test/' });
chrome.tabs.update({ url: 'https://y.test/' });
chrome.tabs.query({ active: true });
chrome.tabs.create({ url: 'z' }, function (t) { log('create-cb', t); });
chrome.action.setBadgeText({ text: '7' });
chrome.browserAction.getBadgeText({}, function (t) { log('badge', t); });
chrome.declarativeNetRequest.updateDynamicRules({ addRules: [], removeRuleIds: [1] });
chrome.declarativeNetRequest.getEnabledRulesets().then(function (r) { log('rulesets', r); });
var port = chrome.runtime.connect({ name: 'p' }); port.postMessage({}); port.disconnect();
log('enums', chrome.declarativeNetRequest.RuleActionType.BLOCK, typeof chrome.pageAction.setBadgeText);
chrome.storage.sync.set({ unicode: '\u00e9\u2603\ud83d\ude00', big: new Array(60000).join('x') });
chrome.storage.local.remove(['a', 'b']);
chrome.storage.local.clear();
"#;

#[test]
fn api_behaviour_inside_a_content_script() {
    if node().is_none() {
        return;
    }
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "api",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"__MSG_n__","version":"1","default_locale":"en",
                    "content_scripts":[{"matches":["<all_urls>"],"run_at":"document_start","js":["probe.js"]}]}"#,
            ),
            ("probe.js", PROBE),
            (
                "_locales/en/messages.json",
                r#"{"n":{"message":"Name EN"},"greet":{"message":"Hello $1, $2"},
                    "ph":{"message":"Hi $NAME$!","placeholders":{"name":{"content":"$1"}}},
                    "dollar":{"message":"cost $$5 $unknown$"}}"#,
            ),
        ],
    );
    let js = inject_js(&m, "https://a.test/");
    syntax_check(t.path(), "probe", &js);

    let responses = json!({
        "storage.local.set": {"ok": {"a": {"newValue": 1}}},
        "storage.sync.set": {"ok": {}},
        "storage.local.get": {"err": "boom"},
        "storage.local.getBytesInUse": {"ok": 42},
        "storage.session.get": "echo",
        "tabs.create": {"ok": {"id": -1, "url": "chrome-extension://x/z"}},
        "action.getBadgeText": {"ok": "7"},
        "declarativeNetRequest.getEnabledRulesets": {"ok": ["main"]},
        "runtime.sendMessage": {"err": "Could not establish connection. Receiving end does not exist."},
        "tabs.sendMessage": {"err": "Could not establish connection. Receiving end does not exist."},
        "runtime.connect": {"ok": {"pid": 5}},
    });
    let results = run_scenarios(
        t.path(),
        &[
            json!({"scripts": [js], "href": "https://a.test/", "top": true, "readyState": "loading",
                 "responses": responses, "steps": [{"run": 0}, {"flush": true}, {"snap": "a"}]}),
        ],
    );
    let snap = &results[0]["snaps"]["a"];
    assert_eq!(snap["thrown"], json!([]));
    assert_eq!(
        snap["keys"],
        json!([]),
        "chrome and browser are not defined on window"
    );

    assert_eq!(
        tagged(snap, "ids")[0],
        &json!(["ids", true, "undefined", "undefined", id])
    );
    assert_eq!(
        tagged(snap, "url")[0],
        &json!([
            "url",
            format!("chrome-extension://{id}/a/b.js"),
            format!("chrome-extension://{id}/c.png")
        ])
    );
    assert_eq!(
        tagged(snap, "manifest")[0],
        &json!(["manifest", "Name EN", 3]),
        "getManifest is localized and returns a fresh copy"
    );
    assert_eq!(
        tagged(snap, "msg")[0],
        &json!([
            "msg",
            "Hello Bob, x",
            "",
            "Hi Zed!",
            "Hi !",
            "cost $5 $unknown$",
            "Hello Al, "
        ])
    );
    assert_eq!(
        tagged(snap, "msg-predefined")[0],
        &json!(["msg-predefined", "en", true, "ltr", "en"])
    );

    // Callback and promise styles, lastError only inside callbacks.
    assert_eq!(tagged(snap, "set-cb")[0], &json!(["set-cb", 0, true]));
    assert_eq!(
        tagged(snap, "set-promise")[0],
        &json!(["set-promise", true])
    );
    assert_eq!(tagged(snap, "get-cb")[0], &json!(["get-cb", true, "boom"]));
    assert_eq!(
        tagged(snap, "get-reject")[0],
        &json!(["get-reject", true, "boom"])
    );
    assert_eq!(tagged(snap, "bytes")[0], &json!(["bytes", 42]));
    assert_eq!(tagged(snap, "session")[0], &json!(["session", {"d": 1}]));
    assert_eq!(
        tagged(snap, "sendMessage-cb")[0],
        &json!(["sendMessage-cb", true, "Could not establish connection. Receiving end does not exist."])
    );
    assert_eq!(
        tagged(snap, "lastError-after")[0],
        &json!(["lastError-after", "undefined"])
    );
    assert_eq!(
        tagged(snap, "tabs.sendMessage")[0],
        &json!(["tabs.sendMessage", "Could not establish connection. Receiving end does not exist."])
    );
    assert_eq!(tagged(snap, "unsupported").len(), 11);
    for e in tagged(snap, "unsupported") {
        assert_eq!(e[2], "Not supported in Friebrogz", "{e}");
    }
    assert_eq!(tagged(snap, "events")[0], &json!(["events", true, 10]));
    assert_eq!(
        tagged(snap, "create-cb")[0][1]["url"],
        "chrome-extension://x/z"
    );
    assert_eq!(tagged(snap, "badge")[0], &json!(["badge", "7"]));
    assert_eq!(tagged(snap, "rulesets")[0], &json!(["rulesets", ["main"]]));
    assert_eq!(
        tagged(snap, "enums")[0],
        &json!(["enums", "block", "function"])
    );

    // storage.onChanged: same-document changes only, both the area and the global event.
    assert_eq!(tagged(snap, "area-onChanged").len(), 1);
    assert_eq!(
        tagged(snap, "area-onChanged")[0][1],
        json!({"a": {"newValue": 1}})
    );
    let global = tagged(snap, "onChanged");
    assert_eq!(global.len(), 1, "empty change sets do not fire");
    assert_eq!(
        global[0],
        &json!(["onChanged", {"a": {"newValue": 1}}, "local"])
    );

    // Every RPC goes to the intercepted URL with the per-principal token; unsupported APIs make no request.
    let calls = snap["calls"].as_array().unwrap();
    let methods: Vec<&str> = calls.iter().map(|c| c["m"].as_str().unwrap()).collect();
    for c in calls {
        assert_eq!(c["origin"], "https://friebrogz.internal/rpc");
        assert_eq!(c["t"], format!("tok-{id}"));
    }
    for banned in ["cookies.get", "tabs.executeScript"] {
        assert!(
            !methods.contains(&banned),
            "{banned} must not reach the browser"
        );
    }
    let find = |m: &str| calls.iter().filter(|c| c["m"] == m).collect::<Vec<_>>();

    let get_null = find("storage.local.get")
        .into_iter()
        .find(|c| !c["hasP"].as_bool().unwrap())
        .unwrap();
    assert_eq!(
        get_null["keys"],
        json!(["t", "c", "m"]),
        "null params are omitted"
    );
    let get_k = find("storage.local.get")
        .into_iter()
        .find(|c| c["hasP"].as_bool().unwrap())
        .unwrap();
    assert_eq!(get_k["keys"], json!(["t", "c", "m", "p"]));
    assert_eq!(get_k["params"], json!("k"));

    assert_eq!(
        find("tabs.update")[0]["params"],
        json!({"tabId": 5, "url": "https://x.test/"})
    );
    assert_eq!(
        find("tabs.update")[1]["params"],
        json!({"url": "https://y.test/"})
    );
    assert_eq!(find("tabs.query")[0]["params"], json!({"active": true}));
    assert_eq!(find("tabs.create")[0]["params"], json!({"url": "z"}));
    assert_eq!(
        find("action.setBadgeText")[0]["params"],
        json!({"text": "7"})
    );
    assert_eq!(
        find("declarativeNetRequest.updateDynamicRules")[0]["params"],
        json!({"addRules": [], "removeRuleIds": [1]})
    );

    let sets = find("storage.sync.set");
    let big = sets
        .iter()
        .find(|c| c["params"].get("big").is_some())
        .unwrap();
    assert_eq!(big["params"]["unicode"], "é☃😀", "UTF-8 survives base64url");
    assert_eq!(big["params"]["big"].as_str().unwrap().len(), 59_999);
    assert_eq!(find("storage.local.remove")[0]["params"], json!(["a", "b"]));
    assert_eq!(find("storage.local.clear").len(), 1);
}

const MESSAGING_PROBE: &str = r#"
var L = (window.__log = window.__log || []);
function log() { L.push([].slice.call(arguments)); }
chrome.runtime.onMessage.addListener(function (m, s, send) {
  log('listener-1', m.kind, s.tab && s.tab.id, s.frameId);
  if (m.kind === 'sync') { send('r:' + m.n); }
});
chrome.runtime.onMessage.addListener(function (m, s, send) {
  if (m.kind === 'async') { Promise.resolve().then(function () { send('later'); }); return true; }
  if (m.kind === 'promise') { return Promise.resolve('p:' + m.n); }
});
chrome.runtime.onConnect.addListener(function (port) {
  log('connect', port.name, port.sender && port.sender.id);
  port.onMessage.addListener(function (msg, p) { log('port-msg', msg, p === port); });
  port.onDisconnect.addListener(function (p) { log('port-disc', p === port); });
  port.postMessage({ hello: port.name });
});
chrome.storage.onChanged.addListener(function (c, a) { log('changed', c, a); });
chrome.runtime.sendMessage({ q: 1 }).then(function (v) { log('answer', v); });
chrome.runtime.sendMessage({ q: 2 }, function (v) { log('cb-error', v === undefined, chrome.runtime.lastError && chrome.runtime.lastError.message); });
var out = chrome.runtime.connect({ name: 'up' });
out.onMessage.addListener(function (m) { log('out-msg', m); });
out.onDisconnect.addListener(function () { log('out-disc', chrome.runtime.lastError === undefined); });
out.postMessage({ early: true });
"#;

#[test]
fn messaging_inside_the_shim() {
    if node().is_none() {
        return;
    }
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "msg",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"M","version":"1",
                    "content_scripts":[{"matches":["<all_urls>"],"run_at":"document_start","js":["probe.js"]}]}"#,
            ),
            ("probe.js", MESSAGING_PROBE),
        ],
    );
    let js = inject_js(&m, "https://a.test/");
    syntax_check(t.path(), "messaging", &js);
    let deliveries = json!([
        {"k": "msg", "rid": 1, "msg": {"kind": "sync", "n": 1}, "sender": {"id": "x", "tab": {"id": 7}, "frameId": 0}},
        {"k": "msg", "rid": 2, "msg": {"kind": "async"}, "sender": {"id": "x", "frameId": 0}},
        {"k": "msg", "rid": 3, "msg": {"kind": "promise", "n": 3}, "sender": {"id": "x", "frameId": 0}},
        {"k": "msg", "rid": 4, "msg": {"kind": "none"}, "sender": {"id": "x", "frameId": 0}},
        {"k": "evt", "name": "storage.onChanged", "args": [{"k": {"newValue": 1}}, "local"]},
        {"k": "conn", "pid": 9, "name": "chan", "sender": {"id": "x"}},
        {"k": "port", "pid": 9, "msg": {"x": 1}},
        {"k": "disc", "pid": 9},
        {"k": "resp", "cid": 1, "ok": true, "v": "A"},
        {"k": "resp", "cid": 2, "err": "The message port closed before a response was received."}
    ]);
    // Arrives after the connect reply, so the early message has been sent by then.
    let later = json!([
        {"k": "port", "pid": 5, "lid": 1, "msg": "from bg"},
        {"k": "disc", "pid": 5, "lid": 1}
    ]);
    let results = run_scenarios(
        t.path(),
        &[json!({
            "scripts": [js], "href": "https://a.test/", "top": true, "readyState": "loading",
            "responses": {"runtime.connect": {"ok": {"pid": 5}}, "runtime.poll": {"seq": [{"ok": deliveries}, {"ok": later}]}},
            "steps": [{"run": 0}, {"flush": true}, {"snap": "a"}]
        })],
    );
    let snap = &results[0]["snaps"]["a"];
    assert_eq!(snap["thrown"], json!([]));

    // Listeners see the browser's sender; sendResponse, `return true` and a returned promise
    // all answer, and a message nobody claims is answered with "no response".
    let seen: Vec<&Value> = tagged(snap, "listener-1");
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0], &json!(["listener-1", "sync", 7, 0]));
    let calls = snap["calls"].as_array().unwrap();
    let find = |m: &str| -> Vec<&Value> { calls.iter().filter(|c| c["m"] == m).collect() };
    let mut answers: Vec<Value> = find("runtime.respond").iter().map(|c| c["params"].clone()).collect();
    answers.sort_by_key(|a| a["rid"].as_u64());
    assert_eq!(
        answers,
        vec![
            json!({"rid": 1, "v": "r:1"}),
            json!({"rid": 2, "v": "later"}),
            json!({"rid": 3, "v": "p:3"}),
            json!({"rid": 4, "none": true}),
        ]
    );

    // Our own requests: the answer resolves the promise, the error reaches the callback.
    assert_eq!(tagged(snap, "answer")[0], &json!(["answer", "A"]));
    assert_eq!(
        tagged(snap, "cb-error")[0],
        &json!(["cb-error", true, "The message port closed before a response was received."])
    );
    assert_eq!(find("runtime.sendMessage")[0]["params"], json!({"message": {"q": 1}, "cid": 1}));
    assert_eq!(find("runtime.sendMessage")[1]["params"]["cid"], 2);

    // Events, an incoming port and an outgoing one.
    assert_eq!(tagged(snap, "changed")[0], &json!(["changed", {"k": {"newValue": 1}}, "local"]));
    assert_eq!(tagged(snap, "connect")[0], &json!(["connect", "chan", "x"]));
    assert_eq!(tagged(snap, "port-msg")[0], &json!(["port-msg", {"x": 1}, true]));
    assert_eq!(tagged(snap, "port-disc")[0], &json!(["port-disc", true]));
    let posts: Vec<Value> = find("port.post").iter().map(|c| c["params"].clone()).collect();
    assert!(posts.contains(&json!({"pid": 9, "msg": {"hello": "chan"}})), "{posts:?}");
    assert!(posts.contains(&json!({"pid": 5, "msg": {"early": true}})), "a message posted before the port is open is sent after: {posts:?}");
    assert_eq!(find("runtime.connect")[0]["params"], json!({"lid": 1, "name": "up"}));
    assert_eq!(tagged(snap, "out-msg")[0], &json!(["out-msg", "from bg"]));
    assert_eq!(tagged(snap, "out-disc")[0], &json!(["out-disc", true]));

    // One poll carried the listener set; the browser holds the next one open.
    let polls = find("runtime.poll");
    assert_eq!(polls.len(), 3);
    assert_eq!(
        polls[0]["params"]["events"],
        json!(["runtime.onConnect", "runtime.onMessage", "storage.onChanged"])
    );
    for c in calls {
        assert_eq!(c["t"], format!("tok-{id}"));
    }
}

#[test]
fn page_shim_behaviour() {
    if node().is_none() {
        return;
    }
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "pg",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":2,"name":"Page","version":"1","browser_action":{"default_popup":"p.html"}}"#,
            ),
            ("p.html", "<p>"),
        ],
    );
    let shim = m.page_shim(&id, BASE, "page-tok");
    syntax_check(t.path(), "shim", &shim);
    let results = run_scenarios(
        t.path(),
        &[json!({
            "scripts": [shim], "href": format!("chrome-extension://{id}/p.html"), "top": true, "readyState": "loading",
            "responses": {"storage.local.get": {"ok": {"k": "v"}}},
            "steps": [
                {"run": 0},
                {"eval": "(window.__log = []).push([typeof window.chrome, typeof window.browser, window.chrome === window.browser, chrome.runtime.id, browser.runtime.getURL('p.html')]);"},
                {"eval": "browser.storage.local.get('k').then(function (r) { __log.push(['get', r]); }); window.close();"},
                {"flush": true},
                {"snap": "a"}
            ]
        })],
    );
    let snap = &results[0]["snaps"]["a"];
    assert_eq!(
        snap["log"][0],
        json!([
            "object",
            "object",
            true,
            id,
            format!("chrome-extension://{id}/p.html")
        ])
    );
    assert_eq!(snap["log"][1], json!(["get", {"k": "v"}]));
    let calls = snap["calls"].as_array().unwrap();
    let close = calls
        .iter()
        .find(|c| c["m"] == "window.close")
        .expect("window.close() reaches the browser");
    assert_eq!(close["t"], "page-tok");
    assert_eq!(close["hasP"], false);
    let keys = snap["keys"].as_array().unwrap();
    assert!(
        !keys.contains(&json!("chrome")) && !keys.contains(&json!("browser")),
        "defined as non-enumerable"
    );
}

#[test]
fn every_generated_script_has_valid_syntax() {
    if node().is_none() {
        return;
    }
    let t = tempdir().unwrap();
    let mut m = manager(t.path());
    let id = install_unpacked(
        &mut m,
        t.path(),
        "syntax",
        &[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"Quote \" and \\ and </script> \u2028","version":"1",
                    "default_locale":"en",
                    "content_scripts":[
                      {"matches":["<all_urls>"],"all_frames":true,"run_at":"document_end","js":["a.js","b.js"],"css":["a.css"]},
                      {"matches":["https://*.example.com/*"],"include_globs":["*a?b*"],"exclude_globs":["*\"quote*"],"js":["a.js"]}]}"#,
            ),
            ("a.js", "var x = 1 // trailing comment without newline"),
            ("b.js", "'use strict'; var y = 2;"),
            ("a.css", "a::before { content: \"\\\"\"; }"),
            (
                "_locales/en/messages.json",
                "{\"m\":{\"message\":\"quote \\\" backslash \\\\ newline \\n sep \\u2028 emoji \\ud83d\\ude00\"}}",
            ),
        ],
    );
    syntax_check(
        t.path(),
        "content-a",
        &inject_js(&m, "https://www.example.com/"),
    );
    syntax_check(t.path(), "content-b", &inject_js(&m, "https://other.test/"));
    syntax_check(t.path(), "shim", &m.page_shim(&id, BASE, "tok"));
    m.set_ui_language("ru-RU");
    syntax_check(
        t.path(),
        "content-ru",
        &inject_js(&m, "https://www.example.com/"),
    );
}
