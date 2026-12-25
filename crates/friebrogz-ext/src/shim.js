/* Friebrogz extension API shim. ES5 + Promise only. Placeholders are filled by js.rs. */
var $w = window;
var $fetch = $w.fetch, $JSON = JSON, $stringify = $JSON.stringify, $parse = $JSON.parse;
var $btoa = $w.btoa, $TE = $w.TextEncoder, $Promise = $w.Promise, $enc = $w.encodeURIComponent;
var $fcc = String.fromCharCode, $setTimeout = $w.setTimeout, $Error = Error, $RegExp = RegExp;
var $slice = Array.prototype.slice, $hasOwn = Object.prototype.hasOwnProperty;
var $RPC = __FRIEBROGZ_RPC__, $TOKEN = __FRIEBROGZ_TOKEN__, $ID = __FRIEBROGZ_ID__, $LANG = __FRIEBROGZ_LANG__;
var $MSGS = __FRIEBROGZ_MESSAGES__, $MANIFEST = __FRIEBROGZ_MANIFEST__;
var $lastError;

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
    url = $RPC + '?t=' + $TOKEN + '&m=' + $enc(method) +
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

function $event() {
  var ls = [];
  return {
    api: {
      addListener: function (f) { if (typeof f === 'function' && ls.indexOf(f) < 0) { ls.push(f); } },
      removeListener: function (f) { var i = ls.indexOf(f); if (i >= 0) { ls.splice(i, 1); } },
      hasListener: function (f) { return ls.indexOf(f) >= 0; },
      hasListeners: function () { return ls.length > 0; }
    },
    fire: function () {
      var args = arguments, copy = ls.slice(), i;
      for (i = 0; i < copy.length; i++) {
        try { copy[i].apply(undefined, args); } catch (e) { $report(e); }
      }
    }
  };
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
var $storageChanged = $event();
function $storageArea(name) {
  var ev = $event();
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

function $badgeApi(o) {
  o.setBadgeText = $api(function (d) { return $rpc('action.setBadgeText', d || {}); });
  o.getBadgeText = $api(function (d) { return $rpc('action.getBadgeText', d || {}); });
  return $ns(['setTitle', 'getTitle', 'setIcon', 'setPopup', 'getPopup', 'setBadgeBackgroundColor',
    'getBadgeBackgroundColor', 'setBadgeTextColor', 'getBadgeTextColor', 'enable', 'disable',
    'isEnabled', 'openPopup', 'show', 'hide', 'isShown'], ['onClicked'], o);
}

var $runtime = {
  id: $ID,
  getURL: function (path) { return 'chrome-extension://' + $ID + '/' + String(path === undefined ? '' : path).replace(/^\/+/, ''); },
  getManifest: function () { return $parse($MANIFEST); },
  connect: function (a, b) {
    return { name: (b && b.name) || '', postMessage: function () {}, disconnect: function () {},
      onMessage: $noEvent(), onDisconnect: $noEvent() };
  }
};
Object.defineProperty($runtime, 'lastError', {
  get: function () { return $lastError; }, enumerable: true, configurable: true
});
$ns(['sendMessage', 'sendNativeMessage', 'connectNative', 'getBackgroundPage', 'openOptionsPage',
  'reload', 'requestUpdateCheck', 'setUninstallURL', 'getPlatformInfo', 'getPackageDirectoryEntry'],
  ['onMessage', 'onMessageExternal', 'onConnect', 'onConnectExternal', 'onInstalled', 'onStartup',
   'onSuspend', 'onSuspendCanceled', 'onUpdateAvailable'], $runtime);

var $tabs = $ns(['sendMessage', 'get', 'getCurrent', 'remove', 'reload', 'duplicate', 'executeScript',
  'insertCSS', 'removeCSS', 'captureVisibleTab', 'move', 'goBack', 'goForward', 'detectLanguage',
  'getZoom', 'setZoom', 'connect', 'group', 'ungroup', 'highlight'],
  ['onCreated', 'onUpdated', 'onMoved', 'onActivated', 'onRemoved', 'onReplaced', 'onHighlighted',
   'onZoomChange'], {
  query: $api(function (q) { return $rpc('tabs.query', q === undefined ? {} : q); }),
  create: $api(function (p) { return $rpc('tabs.create', p || {}); }),
  update: $api(function (a, b) {
    return $rpc('tabs.update', typeof a === 'number' ? $assign({ tabId: a }, b || {}) : (a || {}));
  })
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
  alarms: $ns(['create', 'get', 'getAll', 'clear', 'clearAll'], ['onAlarm']),
  contextMenus: $ns(['create', 'update', 'remove', 'removeAll'], ['onClicked']),
  menus: $ns(['create', 'update', 'remove', 'removeAll'], ['onClicked']),
  notifications: $ns(['create', 'update', 'clear', 'getAll', 'getPermissionLevel'],
    ['onClicked', 'onClosed', 'onButtonClicked']),
  scripting: $ns(['executeScript', 'insertCSS', 'removeCSS', 'registerContentScripts',
    'unregisterContentScripts', 'getRegisteredContentScripts', 'updateContentScripts'], []),
  cookies: $ns(['get', 'getAll', 'set', 'remove', 'getAllCookieStores'], ['onChanged']),
  permissions: $ns(['contains', 'getAll', 'request', 'remove'], ['onAdded', 'onRemoved']),
  windows: $ns(['get', 'getCurrent', 'getLastFocused', 'getAll', 'create', 'update', 'remove'],
    ['onCreated', 'onRemoved', 'onFocusChanged'])
};
