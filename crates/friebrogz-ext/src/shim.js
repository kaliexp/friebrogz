/* Friebrogz extension API shim. ES5 + Promise only. Placeholders are filled by js.rs. */
var $w = window;
var $fetch = $w.fetch, $JSON = JSON, $stringify = $JSON.stringify, $parse = $JSON.parse;
var $btoa = $w.btoa, $TE = $w.TextEncoder, $Promise = $w.Promise, $enc = $w.encodeURIComponent;
var $fcc = String.fromCharCode, $setTimeout = $w.setTimeout, $Error = Error, $RegExp = RegExp;
var $slice = Array.prototype.slice, $hasOwn = Object.prototype.hasOwnProperty;
var $RPC = __FRIEBROGZ_RPC__, $TOKEN = __FRIEBROGZ_TOKEN__, $ID = __FRIEBROGZ_ID__, $LANG = __FRIEBROGZ_LANG__;
var $KIND = __FRIEBROGZ_KIND__;
var $MSGS = __FRIEBROGZ_MESSAGES__, $MANIFEST = __FRIEBROGZ_MANIFEST__;
var $lastError;

/* Names this document to the browser. The tab and the sender URL are the browser's business;
   this key only tells documents of one tab apart ('t' top frame, 's' other frame). */
var $CK = (function () {
  var s = '', i, a, top = true;
  try { a = new Uint8Array(12); $w.crypto.getRandomValues(a); for (i = 0; i < a.length; i++) { s += (a[i] % 36).toString(36); } } catch (e) {}
  while (s.length < 12) { s += Math.floor(Math.random() * 36).toString(36); }
  try { top = $w.top === $w; } catch (e) { top = false; }
  return (top ? 't' : 's') + s;
})();

function $b64(json) {
  var bytes = new $TE().encode(json), s = '', i;
  for (i = 0; i < bytes.length; i += 8192) {
    s += $fcc.apply(null, bytes.subarray(i, i + 8192));
  }
  return $btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function $rpc(method, params) {
  var url;
  try {
    url = $RPC + '?t=' + $TOKEN + '&c=' + $CK + '&m=' + $enc(method) +
      (params === undefined || params === null ? '' : '&p=' + $b64($stringify(params)));
  } catch (e) {
    return $Promise.reject(e);
  }
  return $fetch.call($w, url).then(function (r) { return r.json(); }).then(function (j) {
    if (j && $hasOwn.call(j, 'err')) { throw new $Error(j.err); }
    return j ? j.ok : undefined;
  });
}

function $report(e) { $setTimeout(function () { throw e; }, 0); }

function $invoke(cb, args, err) {
  $lastError = err ? { message: String(err && err.message !== undefined ? err.message : err) } : undefined;
  try { cb.apply(undefined, args); } catch (e) { $report(e); }
  $lastError = undefined;
}

/* Wraps impl so it supports promises and a trailing callback. */
function $api(impl) {
  return function () {
    var args = $slice.call(arguments), cb = null, p;
    if (args.length > 0 && typeof args[args.length - 1] === 'function') { cb = args.pop(); }
    try { p = $Promise.resolve(impl.apply(undefined, args)); } catch (e) { p = $Promise.reject(e); }
    if (!cb) { return p; }
    p.then(function (v) { $invoke(cb, v === undefined ? [] : [v], null); },
           function (e) { $invoke(cb, [], e); });
    return undefined;
  };
}

function $unsupportedFn() {
  return $api(function () { throw new $Error('Not supported in Friebrogz'); });
}

function $noEvent() {
  return {
    addListener: function () {}, removeListener: function () {},
    hasListener: function () { return false; }, hasListeners: function () { return false; }
  };
}

/* Events with a name are reported to the browser, which wakes a stopped background only for
   events it has listeners for, and routes broadcasts only to contexts that listen. */
var $named = {}, $reportTimer = 0, $lastReported = '';

function $eventNames() {
  var names = [], k, i, n;
  for (k in $named) {
    if ($hasOwn.call($named, k)) {
      n = 0;
      for (i = 0; i < $named[k].length; i++) { n += $named[k][i].count(); }
      if (n > 0) { names.push(k); }
    }
  }
  names.sort();
  return names;
}

function $touch() {
  if ($reportTimer) { return; }
  $reportTimer = $setTimeout(function () {
    var names = $eventNames(), j = $stringify(names);
    $reportTimer = 0;
    if (j === $lastReported) { return; }
    $lastReported = j;
    $ensurePolling();
    $rpc('runtime.listeners', { events: names }).then(null, function () { $lastReported = ''; });
  }, 0);
}

function $event(name) {
  var ls = [];
  var o = {
    api: {
      addListener: function (f) {
        if (typeof f === 'function' && ls.indexOf(f) < 0) { ls.push(f); if (name) { $touch(); } }
      },
      removeListener: function (f) {
        var i = ls.indexOf(f);
        if (i >= 0) { ls.splice(i, 1); if (name) { $touch(); } }
      },
      hasListener: function (f) { return ls.indexOf(f) >= 0; },
      hasListeners: function () { return ls.length > 0; }
    },
    fire: function () {
      var args = arguments, copy = ls.slice(), i;
      for (i = 0; i < copy.length; i++) {
        try { copy[i].apply(undefined, args); } catch (e) { $report(e); }
      }
    },
    listeners: function () { return ls.slice(); },
    count: function () { return ls.length; }
  };
  if (name) { ($named[name] = $named[name] || []).push(o); }
  return o;
}

function $ns(methods, events, base) {
  var o = base || {}, i;
  for (i = 0; i < methods.length; i++) { o[methods[i]] = $unsupportedFn(); }
  for (i = 0; i < events.length; i++) { o[events[i]] = $noEvent(); }
  return o;
}

function $assign(a, b) {
  var k;
  for (k in b) { if ($hasOwn.call(b, k)) { a[k] = b[k]; } }
  return a;
}

/* i18n */
function $subst(t, subs) {
  return t.replace(/\$([1-9])/g, function (_, k) { return subs[k - 1] || ''; });
}

function $expand(m, subs) {
  var s = m.m, n = s.length, out = '', i = 0, c, d, j, name;
  while (i < n) {
    c = s.charAt(i);
    if (c !== '$') { out += c; i++; continue; }
    d = s.charAt(i + 1);
    if (d === '$') { out += '$'; i += 2; continue; }
    if (d >= '1' && d <= '9') { out += subs[d.charCodeAt(0) - 49] || ''; i += 2; continue; }
    j = s.indexOf('$', i + 1);
    if (j > i + 1) {
      name = s.substring(i + 1, j).toLowerCase();
      if (m.p && $hasOwn.call(m.p, name)) { out += $subst(m.p[name], subs); i = j + 1; continue; }
    }
    out += c; i++;
  }
  return out;
}

function $getMessage(name, substitutions) {
  var key = String(name).toLowerCase(), subs = [], i, lang = $LANG.replace(/-/g, '_');
  var rtl = /^(ar|he|fa|ur)(_|$)/i.test(lang);
  if (substitutions !== undefined && substitutions !== null) {
    if (typeof substitutions === 'string') { subs = [substitutions]; }
    else { for (i = 0; i < substitutions.length && i < 9; i++) { subs.push(String(substitutions[i])); } }
  }
  switch (key) {
    case '@@ui_locale': return lang;
    case '@@extension_id': return $ID;
    case '@@bidi_dir': return rtl ? 'rtl' : 'ltr';
    case '@@bidi_reversed_dir': return rtl ? 'ltr' : 'rtl';
    case '@@bidi_start_edge': return rtl ? 'right' : 'left';
    case '@@bidi_end_edge': return rtl ? 'left' : 'right';
  }
  return $hasOwn.call($MSGS, key) ? $expand($MSGS[key], subs) : '';
}

/* storage */
var $storageChanged = $event('storage.onChanged'), $areaEvents = {};
function $storageArea(name) {
  var ev = $event('storage.onChanged');
  $areaEvents[name] = ev;
  function fire(changes) {
    var k, any = false;
    for (k in changes) { if ($hasOwn.call(changes, k)) { any = true; break; } }
    if (!any) { return; }
    ev.fire(changes);
    $storageChanged.fire(changes, name);
  }
  function call(op, arg) { return $rpc('storage.' + name + '.' + op, arg === undefined ? null : arg); }
  return {
    get: $api(function (keys) { return call('get', keys); }),
    set: $api(function (items) { return call('set', items).then(function (ch) { fire(ch); }); }),
    remove: $api(function (keys) { return call('remove', keys).then(function (ch) { fire(ch); }); }),
    clear: $api(function () { return call('clear').then(function (ch) { fire(ch); }); }),
    getBytesInUse: $api(function (keys) { return call('getBytesInUse', keys); }),
    onChanged: ev.api
  };
}

/* Deliveries from the browser. The browser never calls into the page: every context keeps one
   `runtime.poll` request open, and the browser answers it when something is queued for this
   context. That reaches every frame and needs no global name the page could find. */
var $cid = 0, $lid = 0, $pendingResp = {}, $portsByPid = {}, $portsByLid = {};
var $pollActive = false, $pollErrors = 0, $loaded = $KIND !== 'background';

function $ensurePolling() {
  if ($pollActive || !$loaded) { return; }
  $pollActive = true;
  $poll();
}

function $poll() {
  var started = new Date().getTime();
  $rpc('runtime.poll', { events: $eventNames() }).then(function (items) {
    var n = 0;
    $pollErrors = 0;
    if (items && items.length) { n = items.length; try { $deliver(items); } catch (e) { $report(e); } }
    /* The browser holds an empty poll for many seconds. One that comes back at once with
       nothing in it must not turn into a busy loop. */
    if (n === 0 && new Date().getTime() - started < 200) { $setTimeout($poll, 500); } else { $poll(); }
  }, function () {
    $pollErrors++;
    if ($pollErrors > 12) { $pollActive = false; return; }
    $setTimeout($poll, Math.min(5000, 250 * $pollErrors));
  });
}

if ($KIND === 'background') {
  $w.addEventListener('load', function () { $loaded = true; $ensurePolling(); });
} else {
  $w.addEventListener('pagehide', function () {
    if ($pollActive) { $rpc('runtime.contextClosed', null).then(null, function () {}); }
  });
}

/* A request whose answer arrives later as a `resp` delivery. */
function $call(method, params) {
  var cid = ++$cid, p;
  $ensurePolling();
  p = new $Promise(function (res, rej) { $pendingResp[cid] = { res: res, rej: rej }; });
  params.cid = cid;
  $rpc(method, params).then(null, function (e) {
    var h = $pendingResp[cid];
    delete $pendingResp[cid];
    if (h) { h.rej(e); }
  });
  return p;
}

var $runtimeOnMessage = $event('runtime.onMessage'), $runtimeOnConnect = $event('runtime.onConnect');

function $fireDisconnect(st, err) {
  var prev = $lastError;
  $lastError = err ? { message: String(err && err.message !== undefined ? err.message : err) } : undefined;
  try { st.onDisc.fire(st.port); } finally { $lastError = prev; }
}

function $dropPort(st) {
  st.dead = true;
  if (st.pid) { delete $portsByPid[st.pid]; }
  delete $portsByLid[st.lid];
}

function $newPort(name, sender, pid) {
  var st = { pid: pid || 0, lid: ++$lid, dead: false, wait: [], closeLater: false };
  var onMsg = $event(), onDisc = $event();
  st.onMsg = onMsg;
  st.onDisc = onDisc;
  st.port = {
    name: name,
    onMessage: onMsg.api,
    onDisconnect: onDisc.api,
    postMessage: function (m) {
      if (st.dead) { throw new $Error('Attempting to use a disconnected port object'); }
      if (st.pid) { $rpc('port.post', { pid: st.pid, msg: m === undefined ? null : m }).then(null, function () {}); }
      else { st.wait.push(m === undefined ? null : m); }
    },
    disconnect: function () {
      if (st.dead) { return; }
      if (st.pid) { $rpc('port.disconnect', { pid: st.pid }).then(null, function () {}); }
      else { st.closeLater = true; }
      $dropPort(st);
    }
  };
  if (sender) { st.port.sender = sender; }
  if (st.pid) { $portsByPid[st.pid] = st; }
  $portsByLid[st.lid] = st;
  return st;
}

/* connect to the extension (`runtime.connect`) or to a tab (`tabs.connect`). */
function $connect(method, extra, name) {
  var st = $newPort(name, null, 0), params = $assign({ lid: st.lid, name: name }, extra), i;
  $ensurePolling();
  $rpc(method, params).then(function (r) {
    if (!r || !r.pid) {
      if (!st.dead) { $dropPort(st); $fireDisconnect(st, 'Could not establish connection. Receiving end does not exist.'); }
      return;
    }
    st.pid = r.pid;
    if (st.dead && !st.closeLater) { return; }
    $portsByPid[st.pid] = st;
    for (i = 0; i < st.wait.length; i++) { $rpc('port.post', { pid: st.pid, msg: st.wait[i] }).then(null, function () {}); }
    st.wait = [];
    if (st.closeLater) { $rpc('port.disconnect', { pid: st.pid }).then(null, function () {}); }
  }, function (e) {
    if (st.dead) { return; }
    $dropPort(st);
    $fireDisconnect(st, e);
  });
  return st.port;
}

function $incomingMessage(item) {
  var done = false, claimed = false, ls = $runtimeOnMessage.listeners(), i, r;
  function reply(o) {
    if (done) { return; }
    done = true;
    o.rid = item.rid;
    $rpc('runtime.respond', o).then(null, function () {});
  }
  function sendResponse(v) { reply(v === undefined ? {} : { v: v }); }
  function viaPromise(p) {
    claimed = true;
    p.then(function (v) { sendResponse(v); }, function () { reply({ none: true }); });
  }
  for (i = 0; i < ls.length; i++) {
    try { r = ls[i](item.msg, item.sender, sendResponse); } catch (e) { $report(e); continue; }
    if (r === true) { claimed = true; }
    else if (r && typeof r.then === 'function') { viaPromise(r); }
  }
  if (!claimed && !done) { reply({ none: true }); }
}

function $incomingEvent(item) {
  var list = $named[item.name], i, a = item.args || [], st;
  if (item.name === 'storage.onChanged') {
    st = $areaEvents[a[1]];
    if (st) { st.fire(a[0]); }
    $storageChanged.fire(a[0], a[1]);
    return;
  }
  for (i = 0; list && i < list.length; i++) { list[i].fire.apply(undefined, a); }
}

function $deliver(items) {
  var i, item, h, st;
  for (i = 0; i < items.length; i++) {
    item = items[i];
    switch (item.k) {
      case 'evt': $incomingEvent(item); break;
      case 'msg': $incomingMessage(item); break;
      case 'resp':
        h = $pendingResp[item.cid];
        delete $pendingResp[item.cid];
        if (h) { if (item.err !== undefined) { h.rej(new $Error(item.err)); } else { h.res(item.v); } }
        break;
      case 'conn':
        st = $newPort(item.name, item.sender, item.pid);
        $runtimeOnConnect.fire(st.port);
        break;
      case 'port':
        st = item.lid ? $portsByLid[item.lid] : $portsByPid[item.pid];
        if (st && !st.dead) { st.onMsg.fire(item.msg, st.port); }
        break;
      case 'disc':
        st = item.lid ? $portsByLid[item.lid] : $portsByPid[item.pid];
        if (st && !st.dead) { $dropPort(st); $fireDisconnect(st); }
        break;
    }
  }
}

function $badgeApi(o) {
  o.setBadgeText = $api(function (d) { return $rpc('action.setBadgeText', d || {}); });
  o.getBadgeText = $api(function (d) { return $rpc('action.getBadgeText', d || {}); });
  o.onClicked = $event('action.onClicked').api;
  return $ns(['setTitle', 'getTitle', 'setIcon', 'setPopup', 'getPopup', 'setBadgeBackgroundColor',
    'getBadgeBackgroundColor', 'setBadgeTextColor', 'getBadgeTextColor', 'enable', 'disable',
    'isEnabled', 'openPopup', 'show', 'hide', 'isShown'], [], o);
}

var $runtime = {
  id: $ID,
  getURL: function (path) { return 'chrome-extension://' + $ID + '/' + String(path === undefined ? '' : path).replace(/^\/+/, ''); },
  getManifest: function () { return $parse($MANIFEST); },
  /* sendMessage([extensionId], message, [options], [callback]). Other extensions do not exist here. */
  sendMessage: $api(function () {
    var a = $slice.call(arguments), msg;
    if (typeof a[0] === 'string' && a.length >= 2) {
      if (a[0] !== $ID) { throw new $Error('Could not establish connection. Receiving end does not exist.'); }
      a.shift();
    }
    msg = a[0];
    return $call('runtime.sendMessage', { message: msg === undefined ? null : msg });
  }),
  connect: function (a, b) {
    var info = (typeof a === 'string' ? b : a) || {};
    var name = info.name === undefined ? '' : String(info.name), st;
    if (typeof a === 'string' && a !== $ID) {
      st = $newPort(name, null, 0);
      $dropPort(st);
      $setTimeout(function () { $fireDisconnect(st, 'Could not establish connection. Receiving end does not exist.'); }, 0);
      return st.port;
    }
    return $connect('runtime.connect', {}, name);
  },
  onMessage: $runtimeOnMessage.api,
  onConnect: $runtimeOnConnect.api,
  onInstalled: $event('runtime.onInstalled').api,
  onStartup: $event('runtime.onStartup').api
};
Object.defineProperty($runtime, 'lastError', {
  get: function () { return $lastError; }, enumerable: true, configurable: true
});
$ns(['sendNativeMessage', 'connectNative', 'getBackgroundPage', 'openOptionsPage',
  'reload', 'requestUpdateCheck', 'setUninstallURL', 'getPlatformInfo', 'getPackageDirectoryEntry'],
  ['onMessageExternal', 'onConnectExternal', 'onSuspend', 'onSuspendCanceled', 'onUpdateAvailable'], $runtime);

var $tabs = $ns(['getCurrent', 'reload', 'duplicate', 'executeScript',
  'insertCSS', 'removeCSS', 'captureVisibleTab', 'move', 'goBack', 'goForward', 'detectLanguage',
  'getZoom', 'setZoom', 'group', 'ungroup', 'highlight'],
  ['onMoved', 'onReplaced', 'onHighlighted', 'onZoomChange'], {
  query: $api(function (q) { return $rpc('tabs.query', q === undefined ? {} : q); }),
  get: $api(function (id) { return $rpc('tabs.get', { tabId: id }); }),
  remove: $api(function (ids) { return $rpc('tabs.remove', { tabIds: ids }); }),
  create: $api(function (p) { return $rpc('tabs.create', p || {}); }),
  update: $api(function (a, b) {
    return $rpc('tabs.update', typeof a === 'number' ? $assign({ tabId: a }, b || {}) : (a || {}));
  }),
  sendMessage: $api(function (tabId, message, options) {
    var p = { tabId: tabId, message: message === undefined ? null : message };
    if (options && options.frameId !== undefined) { p.frameId = options.frameId; }
    return $call('tabs.sendMessage', p);
  }),
  connect: function (tabId, info) {
    var extra = { tabId: tabId };
    if (info && info.frameId !== undefined) { extra.frameId = info.frameId; }
    return $connect('tabs.connect', extra, info && info.name !== undefined ? String(info.name) : '');
  },
  onCreated: $event('tabs.onCreated').api,
  onUpdated: $event('tabs.onUpdated').api,
  onActivated: $event('tabs.onActivated').api,
  onRemoved: $event('tabs.onRemoved').api
});

var $alarms = {
  create: $api(function (a, b) {
    var named = typeof a === 'string';
    return $rpc('alarms.create', { name: named ? a : '', info: (named ? b : a) || {} }).then(function () {});
  }),
  get: $api(function (name) {
    return $rpc('alarms.get', { name: name === undefined ? '' : name }).then(function (v) { return v === null ? undefined : v; });
  }),
  getAll: $api(function () { return $rpc('alarms.getAll', {}); }),
  clear: $api(function (name) { return $rpc('alarms.clear', { name: name === undefined ? '' : name }); }),
  clearAll: $api(function () { return $rpc('alarms.clearAll', {}); }),
  onAlarm: $event('alarms.onAlarm').api
};

/* Functions travel as source text and run in the page's world (there are no isolated worlds). */
function $injection(inj) {
  var o = $assign({}, inj || {});
  if (typeof o.func === 'function') { o.func = Function.prototype.toString.call(o.func); }
  return o;
}

var $scripting = $ns(['registerContentScripts', 'unregisterContentScripts', 'getRegisteredContentScripts',
  'updateContentScripts'], [], {
  executeScript: $api(function (inj) { return $call('scripting.executeScript', { injection: $injection(inj) }); }),
  insertCSS: $api(function (inj) { return $call('scripting.insertCSS', { injection: $injection(inj) }); }),
  removeCSS: $api(function (inj) { return $call('scripting.removeCSS', { injection: $injection(inj) }); })
});

var $dnr = $ns(['updateEnabledRulesets', 'getAvailableStaticRuleCount', 'getDisabledRuleIds',
  'updateStaticRules', 'getMatchedRules', 'setExtensionActionOptions', 'isRegexSupported',
  'testMatchOutcome', 'updateSessionRules', 'getSessionRules'], ['onRuleMatchedDebug'], {
  updateDynamicRules: $api(function (o) { return $rpc('declarativeNetRequest.updateDynamicRules', o || {}); }),
  getDynamicRules: $api(function () { return $rpc('declarativeNetRequest.getDynamicRules', {}); }),
  getEnabledRulesets: $api(function () { return $rpc('declarativeNetRequest.getEnabledRulesets', {}); }),
  RuleActionType: { BLOCK: 'block', REDIRECT: 'redirect', ALLOW: 'allow', UPGRADE_SCHEME: 'upgradeScheme',
    MODIFY_HEADERS: 'modifyHeaders', ALLOW_ALL_REQUESTS: 'allowAllRequests' },
  ResourceType: { MAIN_FRAME: 'main_frame', SUB_FRAME: 'sub_frame', STYLESHEET: 'stylesheet',
    SCRIPT: 'script', IMAGE: 'image', FONT: 'font', OBJECT: 'object', XMLHTTPREQUEST: 'xmlhttprequest',
    PING: 'ping', CSP_REPORT: 'csp_report', MEDIA: 'media', WEBSOCKET: 'websocket', OTHER: 'other' },
  DomainType: { FIRST_PARTY: 'firstParty', THIRD_PARTY: 'thirdParty' },
  RequestMethod: { CONNECT: 'connect', DELETE: 'delete', GET: 'get', HEAD: 'head', OPTIONS: 'options',
    PATCH: 'patch', POST: 'post', PUT: 'put', OTHER: 'other' },
  MAX_NUMBER_OF_DYNAMIC_RULES: 30000
});

var $local = $storageArea('local');
var $ext = {
  runtime: $runtime,
  extension: $ns(['getBackgroundPage', 'getViews', 'isAllowedIncognitoAccess', 'isAllowedFileSchemeAccess'],
    ['onRequest', 'onMessage'], {
      getURL: $runtime.getURL, inIncognitoContext: false
    }),
  i18n: $ns(['detectLanguage'], [], {
    getMessage: $getMessage,
    getUILanguage: function () { return $LANG; },
    getAcceptLanguages: $api(function () { return [$LANG]; })
  }),
  storage: {
    local: $local,
    sync: $storageArea('sync'),
    session: $storageArea('session'),
    onChanged: $storageChanged.api
  },
  tabs: $tabs,
  action: $badgeApi({}),
  browserAction: $badgeApi({}),
  pageAction: $badgeApi({}),
  declarativeNetRequest: $dnr,
  webRequest: $ns(['handlerBehaviorChanged'], ['onBeforeRequest', 'onBeforeSendHeaders', 'onSendHeaders',
    'onHeadersReceived', 'onAuthRequired', 'onResponseStarted', 'onBeforeRedirect', 'onCompleted',
    'onErrorOccurred']),
  alarms: $alarms,
  contextMenus: $ns(['create', 'update', 'remove', 'removeAll'], ['onClicked']),
  menus: $ns(['create', 'update', 'remove', 'removeAll'], ['onClicked']),
  notifications: $ns(['create', 'update', 'clear', 'getAll', 'getPermissionLevel'],
    ['onClicked', 'onClosed', 'onButtonClicked']),
  scripting: $scripting,
  cookies: $ns(['get', 'getAll', 'set', 'remove', 'getAllCookieStores'], ['onChanged']),
  permissions: $ns(['contains', 'getAll', 'request', 'remove'], ['onAdded', 'onRemoved']),
  windows: $ns(['get', 'getCurrent', 'getLastFocused', 'getAll', 'create', 'update', 'remove'],
    ['onCreated', 'onRemoved', 'onFocusChanged'])
};
