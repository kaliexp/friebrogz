const TEMPLATE: &str = r#"(function () {
'use strict';
var RPC_BASE = __RPC_BASE__;
var TOKEN = __TOKEN__;
var EXCEPTIONS = __EXCEPTIONS__;
var DEBOUNCE_MS = 250;
var MAX_VALUES = 1000;

var fetchFn = window.fetch;
var jsonParse = JSON.parse;
var jsonStringify = JSON.stringify;
var btoaFn = window.btoa;
var Encoder = window.TextEncoder;
var setTimer = window.setTimeout;
var Observer = window.MutationObserver;
var encodeUri = window.encodeURIComponent;
var fromCharCode = String.fromCharCode;
var SetCtor = Set;
var win = window;

var seenClasses = new SetCtor();
var seenIds = new SetCtor();
var pendingClasses = new SetCtor();
var pendingIds = new SetCtor();
var timer = 0;
var style = null;
var cssText = '';

function toBase64Url(text) {
  var bytes = new Encoder().encode(text);
  var bin = '';
  for (var i = 0; i < bytes.length; i += 8192) {
    bin += fromCharCode.apply(null, bytes.subarray(i, i + 8192));
  }
  return btoaFn.call(win, bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function rpc(method, params) {
  var url = RPC_BASE + '?t=' + encodeUri(TOKEN) + '&m=' + encodeUri(method) +
    '&p=' + toBase64Url(jsonStringify(params));
  return fetchFn.call(win, url).then(function (r) { return r.text(); }).then(function (t) {
    var body = jsonParse(t);
    if (body && body.err !== undefined) { throw new Error(String(body.err)); }
    return body ? body.ok : null;
  });
}

function attachStyle() {
  if (!cssText) { return; }
  if (!style) {
    style = document.createElement('style');
    style.setAttribute('data-friebrogz-hide', '');
  }
  if (style.textContent !== cssText) { style.textContent = cssText; }
  if (!style.parentNode) {
    (document.head || document.documentElement).appendChild(style);
  }
}

function addValue(seen, pending, value) {
  if (value && !seen.has(value) && !pending.has(value)) { pending.add(value); }
}

function collect(el) {
  if (!el || el.nodeType !== 1) { return; }
  var id = el.getAttribute('id');
  if (id) { addValue(seenIds, pendingIds, id.trim()); }
  var cls = el.getAttribute('class');
  if (cls) {
    var parts = cls.split(/\s+/);
    for (var i = 0; i < parts.length; i++) { addValue(seenClasses, pendingClasses, parts[i]); }
  }
}

function scan(root) {
  collect(root);
  if (root.querySelectorAll) {
    var all = root.querySelectorAll('[class],[id]');
    for (var i = 0; i < all.length; i++) { collect(all[i]); }
  }
}

function take(pending, seen, limit) {
  var out = [];
  var it = pending.values();
  while (out.length < limit) {
    var n = it.next();
    if (n.done) { break; }
    out.push(n.value);
  }
  for (var i = 0; i < out.length; i++) { pending.delete(out[i]); seen.add(out[i]); }
  return out;
}

function schedule() {
  if (timer || (pendingClasses.size === 0 && pendingIds.size === 0)) { return; }
  timer = setTimer(flush, DEBOUNCE_MS);
}

function flush() {
  timer = 0;
  var classes = take(pendingClasses, seenClasses, MAX_VALUES);
  var ids = take(pendingIds, seenIds, MAX_VALUES - classes.length);
  schedule();
  if (classes.length === 0 && ids.length === 0) { return; }
  rpc('blocker.hide', { classes: classes, ids: ids, exceptions: EXCEPTIONS }).then(function (res) {
    var css = res && typeof res.css === 'string' ? res.css : '';
    if (css) {
      cssText = cssText ? cssText + '\n' + css : css;
      attachStyle();
    }
  }, function () {});
}

function onMutations(records) {
  for (var i = 0; i < records.length; i++) {
    var rec = records[i];
    if (rec.type === 'attributes') {
      collect(rec.target);
    } else {
      for (var j = 0; j < rec.addedNodes.length; j++) {
        var node = rec.addedNodes[j];
        if (node.nodeType === 1) { scan(node); }
      }
    }
  }
  if (cssText && (!style || !style.parentNode)) { attachStyle(); }
  schedule();
}

function start() {
  var root = document.documentElement;
  scan(root);
  new Observer(onMutations).observe(root, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ['class', 'id']
  });
  schedule();
}

if (document.documentElement) {
  start();
} else {
  var waiter = new Observer(function () {
    if (document.documentElement) { waiter.disconnect(); start(); }
  });
  waiter.observe(document, { childList: true });
}
})();
"#;

/// Self-contained JS for the page world. `rpc_base` is the bridge endpoint (for example
/// `https://friebrogz.internal/rpc`), `token` the `Internal` principal token.
pub fn generic_hide_script(rpc_base: &str, token: &str, exceptions: &[String]) -> String {
    let literal = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned());
    let exceptions = serde_json::to_string(exceptions).unwrap_or_else(|_| "[]".to_owned());
    TEMPLATE
        .replace("__RPC_BASE__", &literal(rpc_base))
        .replace("__TOKEN__", &literal(token))
        .replace("__EXCEPTIONS__", &exceptions)
}
