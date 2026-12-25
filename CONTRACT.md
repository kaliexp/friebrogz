# Friebrogz v1 contract

> **Status.** This file is the design contract from the first parallel build. Its API listings, the
> RPC bridge and the content injection design are still the reference for how the code behaves.
> Its ownership rules ("Owner" columns, "edit only your own crate", the shared target directory
> `/root/browser/target`) belong to that first build and no longer apply. Current rules are in
> `AGENTS.md`; the runtime picture is in `docs/architecture.md`.

Development contract between the app crate (`friebrogz`) and the library crates. Locked; changes go
through the integration owner (the `friebrogz` crate author). Anything uncertain goes to
"Verify at integration" at the bottom, not into more design.

## Layout and ownership

| Path | Owner | Depends on |
|---|---|---|
| `crates/friebrogz` | integration owner | servo 0.9.0, egui 0.34.3, the three crates below |
| `crates/friebrogz-core` | core agent | serde, url, dirs, sys-locale, platform APIs |
| `crates/friebrogz-blocker` | blocker agent | adblock 0.14, ureq 3 |
| `crates/friebrogz-ext` | ext agent | zip, sha2, regex, url, serde |
| `.github/`, `packaging/` | CI agent | none |

The three library crates do not depend on each other or on Servo. They must build and test in
seconds and `cargo check` for `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, and
`x86_64-unknown-linux-gnu`.

Rules for library agents:
- Only edit your own crate directory. Add deps to your crate's `Cargo.toml` with explicit versions; never edit the root `Cargo.toml`, `Cargo.lock` by hand, or other crates.
- Always use your own target dir: `CARGO_TARGET_DIR=/root/browser/target/<crate-short-name>`.
- Never build the `friebrogz` crate or Servo.
- Tests: deterministic, no network, temp dirs via `tempfile`. Cover the edge cases named below.
- Public API exactly as written here (extra public items allowed; renames are not).

## Engine decisions (app side, for reference)

- Servo 0.9.0 embedded via `ServoBuilder`; one `WindowRenderingContext`, one `OffscreenRenderingContext` for tabs (active webview shown, others hidden), egui composites it with `render_to_parent_callback`. Same pattern as servoshell `desktop/gui.rs`.
- Multiprocess on by default (`Opts.multiprocess = true`). Sandbox (multiprocess only): `FRIEBROGZ_SANDBOX=1` forces it on, `0` forces it off, unset is the platform default. Linux x86_64: on when a one-time probe in the browser process (`friebrogz_platform::sandbox::probe`: a forked child enters the same gaol profile and runs a few syscalls) passes, otherwise off with a `log::warn!` naming the reason (unprivileged user namespaces blocked by AppArmor/sysctl/container, kernel needs a syscall the filter lacks). Servo's gaol 0.2.1 is patched in `vendor/gaol` (see its `PATCHES.md`): the seccomp allowlist covers glibc >= 2.33, and there is no PID namespace. macOS arm64 and Windows: none, the setting is ignored. Servo 0.9.0's `create_sandbox` panics on aarch64 (servo.rs:1522-1534); CI run 51730707225 on macos-15 arm64 showed that panic in the content process with `FRIEBROGZ_SANDBOX=1`. macOS x86_64: Seatbelt, off by default (unverified, no Intel runner in CI), `1` forces it on. Settings can switch to single-process.
- `main()` handles `--content-process <token>` first and calls `servo::run_content_process`.
- jemalloc (servo-allocator `use-jemalloc`) on Linux/macOS; system heap on Windows.
- Lower-memory prefs: `session_history_max_length`, disk HTTP cache instead of in-memory, tuned in the app.
- New empty tab = no WebView (egui start page). A WebView is created only when a URL loads.
- Main-frame documents are never blocked by the content blocker.

## Bridge: page/extension → browser RPC

All page-to-browser calls use an intercepted HTTPS request. Servo calls
`WebViewDelegate::load_web_resource` for every fetch in a WebView, on the main thread, before any
network I/O (`net/request_interceptor.rs`). The request has no body, so the payload goes in the URL.

```
GET https://friebrogz.internal/rpc?t=<token>&m=<method>&p=<payload>
  token   = 32 lowercase hex chars, random per browser run per principal
  method  = e.g. "storage.get", "blocker.hide"
  payload = base64url (no padding) of UTF-8 JSON params; absent = null
Response: 200, content-type: application/json, access-control-allow-origin: *,
          cache-control: no-store
  body    = {"ok": <json>}  or  {"err": "<message>"}
```

- Principals: `Internal` (blocker generic-hide script) and `Extension(id)`. Unknown token → `{"err":"unauthorized"}`.
- Any request to host `friebrogz.internal` is answered by the app (404 for other paths) and never reaches DNS or the blocker.
- JS that calls the bridge must capture `fetch`, `JSON`, `encodeURIComponent`, `btoa`, `TextEncoder` at script start (page world; no isolated worlds in Servo) and keep the token in a closure, never on `window`.
- Shared JS helper contract: `rpc(method, params) -> Promise<value>` rejecting with `Error(err)`.
- base64url encoding of UTF-8: `btoa(String.fromCharCode(...new TextEncoder().encode(json)))` then `+`→`-`, `/`→`_`, strip `=` (chunk long arrays to avoid argument limits).

## Content injection

- Each tab has its own `servo::UserContentManager`.
- When `load_web_resource` sees `is_for_main_frame == true` (and the URL is http/https), the app recomputes that tab's user content for the target URL: blocker cosmetic CSS (`UserStyleSheet`), scriptlets + generic-hide script, extension content scripts/CSS. It removes the previous set and adds the new one. Changes apply to the next document, which is the one being fetched.
- User scripts run in every document of the tab, iframes included. Scripts that are main-frame-only or URL-specific must check at runtime (`window.top === window`, `location.href` against match patterns).

## friebrogz-core API

```rust
pub mod paths {
    pub struct Paths { pub config: PathBuf, pub data: PathBuf, pub cache: PathBuf }
    impl Paths {
        pub fn system() -> io::Result<Paths>;          // dirs::{config,data,cache}_dir()/Friebrogz, creates all
        pub fn under(root: &Path) -> io::Result<Paths>; // root/{config,data,cache}, creates all (tests, --profile)
        pub fn settings_file(&self) -> PathBuf;        // config/settings.json
        pub fn session_file(&self) -> PathBuf;         // data/session.json
        pub fn history_file(&self) -> PathBuf;         // data/history.json
        pub fn servo_dir(&self) -> PathBuf;            // data/servo (cookies, storage), created
        pub fn http_cache_dir(&self) -> PathBuf;       // cache/http, created
        pub fn blocker_dir(&self) -> PathBuf;          // cache/blocker, created
        pub fn extensions_dir(&self) -> PathBuf;       // data/extensions, created
        pub fn extension_storage_dir(&self) -> PathBuf;// data/extension-storage, created
    }
}

pub mod settings {
    // All structs: Serialize, Deserialize, Clone, Debug, PartialEq, #[serde(default)]
    pub struct Settings {
        pub language: Language,            // Auto
        pub search_engine: String,         // id from SEARCH_ENGINES, default "duckduckgo"
        pub process_mode: ProcessMode,     // Multi
        pub restore_session: bool,         // true
        pub javascript_jit: bool,          // true
        pub memory: MemorySettings,
        pub adblock: AdblockSettings,
        pub ui: UiSettings,
    }
    pub enum Language { Auto, En, Ru }     // serde lowercase
    pub enum ProcessMode { Multi, Single } // serde lowercase
    pub struct MemorySettings {
        pub max_live_tabs: u32,            // 4
        pub unload_after_secs: u64,        // 600
        pub unload_on_pressure: bool,      // true
    }
    pub struct AdblockSettings {
        pub enabled: bool,                 // true
        pub cosmetic: bool,                // true
        pub disabled_lists: Vec<String>,   // list ids from friebrogz_blocker::DEFAULT_LISTS
        pub enabled_lists: Vec<String>,    // ids enabled beyond their default
        pub custom_list_urls: Vec<String>,
        pub site_exceptions: Vec<String>,  // hosts with blocking off
        pub update_interval_hours: u64,    // 96
    }
    pub struct UiSettings {
        pub theme: Theme,                  // System
        pub compact_mode: bool,            // false
        pub sidebar_width: f32,            // 248.0, clamp 180..=420 on load
    }
    pub enum Theme { System, Light, Dark } // serde lowercase
    pub struct SearchEngine { pub id: &'static str, pub name: &'static str, pub template: &'static str } // "{query}" placeholder
    pub const SEARCH_ENGINES: &[SearchEngine]; // duckduckgo, google, yandex, bing, startpage
    impl Settings {
        pub fn load(path: &Path) -> Settings;  // missing → default; corrupt → rename to settings.json.bak, default
        pub fn save(&self, path: &Path) -> io::Result<()>; // atomic (tmp + rename)
        pub fn search_template(&self) -> &'static str; // unknown id → duckduckgo
        pub fn resolved_language(&self) -> Language;   // Auto → sys-locale: "ru*" → Ru, else En
    }
}

pub mod session {
    // Serialize, Deserialize, Clone, Debug, PartialEq, #[serde(default)] on all
    pub struct Session {
        pub workspaces: Vec<Workspace>,    // never empty after load (default: one "Main" workspace)
        pub active_workspace: usize,       // clamped on load
        pub essentials: Vec<TabRecord>,    // shared across workspaces (Zen "Essentials")
        pub window: Option<WindowGeometry>,
    }
    pub struct Workspace { pub id: u64, pub name: String, pub icon: String, pub accent: [u8; 3],
                           pub tabs: Vec<TabRecord>, pub active_tab: Option<usize> } // clamped on load
    pub struct TabRecord { pub id: u64, pub url: String, pub title: String, pub pinned: bool,
                           pub history: Vec<String>, pub history_index: usize } // index clamped
    pub struct WindowGeometry { pub x: i32, pub y: i32, pub width: u32, pub height: u32, pub maximized: bool }
    impl Session {
        pub fn load(path: &Path) -> Session; // missing/corrupt → default (corrupt renamed .bak)
        pub fn save(&self, path: &Path) -> io::Result<()>; // atomic
        pub fn max_tab_id(&self) -> u64;     // over all workspaces + essentials, 0 if none
    }
}

pub mod history {
    pub struct Suggestion { pub url: String, pub title: String }
    pub struct History { /* private */ }
    impl History {
        pub fn load(path: &Path) -> History;        // missing/corrupt → empty
        pub fn save(&self, path: &Path) -> io::Result<()>; // atomic
        pub fn record_visit(&mut self, url: &str, title: &str, now_unix: u64); // ignores non-http(s)
        pub fn set_title(&mut self, url: &str, title: &str);
        pub fn suggest(&self, query: &str, limit: usize, now_unix: u64) -> Vec<Suggestion>;
            // case-insensitive match in url (scheme/www stripped) or title; frecency ranked;
            // host-prefix matches rank first; empty query → []
        pub fn clear(&mut self);
        pub fn len(&self) -> usize;
    }
    pub const MAX_ENTRIES: usize = 10_000; // oldest-by-frecency evicted
}

pub mod url_input {
    pub fn resolve(input: &str, search_template: &str) -> Option<url::Url>;
    // trim; empty → None
    // explicit scheme (http, https, file, about, data, chrome-extension) → parsed as is
    // "localhost", "localhost:port", IPv4, [IPv6], with optional port/path → http://
    // host-like (no whitespace, has a dot, valid host, TLD not all digits) → https://
    // everything else → search template with "{query}" = percent-encoded input
}

pub mod sysmem {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Pressure { Normal, Moderate, Critical }
    pub struct SystemMemory { pub total: u64, pub available: u64 } // bytes
    pub fn system_memory() -> Option<SystemMemory>; // Linux /proc/meminfo MemAvailable; macOS host_statistics64; Windows GlobalMemoryStatusEx
    pub fn pressure(mem: &SystemMemory) -> Pressure; // available < 8% → Critical, < 15% → Moderate
    pub fn process_tree_footprint(root_pid: u32) -> Option<u64>;
    // bytes for root + all descendants. Linux: sum of Pss from /proc/<pid>/smaps_rollup
    // (descendants via /proc/*/stat ppid). macOS: proc_pid_rusage ri_phys_footprint per pid
    // (children via proc_listchildpids). Windows: PrivateUsage via K32GetProcessMemoryInfo,
    // children via Toolhelp32 snapshot.
}

pub mod tab_policy {
    pub struct TabSnapshot { pub id: u64, pub loaded: bool, pub active: bool, pub pinned: bool,
                             pub audible: bool, pub last_active: std::time::Instant }
    pub struct Policy { pub max_live_tabs: usize, pub unload_after: Duration }
    pub fn tabs_to_unload(tabs: &[TabSnapshot], policy: &Policy, pressure: Pressure, now: Instant) -> Vec<u64>;
    // never: active, audible, already unloaded
    // Normal: idle > unload_after (pinned exempt); then LRU until loaded <= max_live_tabs (pinned last)
    // Moderate: same with max_live_tabs halved (min 1), pinned not exempt from idle
    // Critical: every eligible tab
    // result ordered least-recently-active first, no duplicates
}
```

## friebrogz-blocker API

```rust
pub struct FilterList { pub id: &'static str, pub name: &'static str, pub url: &'static str, pub default_enabled: bool }
pub const DEFAULT_LISTS: &[FilterList];
// easylist, easyprivacy, ublock-filters, ublock-privacy, ublock-unbreak, ublock-quick-fixes,
// peter-lowe (all default on), ru-adlist (default off; the app enables it for Russian UI)
pub const RESOURCES_URL: &str; // brave/adblock-resources dist/resources.json

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind { Document, Subdocument, Stylesheet, Script, Image, Font, Media, Object, Xhr, Ping, Websocket, Other }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict { Allow, Block, Redirect(String) } // Redirect = data: URL from resources

pub struct Cosmetics {
    pub hide_css: String,     // "" or "sel,sel{display:none!important}" chunked (≤1000 selectors per rule) + style rules
    pub scriptlets: String,   // "" or JS, already wrapped to run once per document
    pub generichide: bool,
    pub exceptions: Vec<String>,
}

pub struct Blocker { /* Send + Sync */ }
impl Blocker {
    pub fn empty() -> Blocker;
    pub fn build(lists: &[(String /*id*/, String /*text*/)], resources_json: Option<&str>) -> Blocker;
    pub fn load_cache(dir: &Path) -> Option<Blocker>;   // engine.dat (+ resources.json if present)
    pub fn save_cache(&self, dir: &Path) -> io::Result<()>; // atomic
    pub fn check(&self, url: &str, source_url: &str, kind: RequestKind) -> Verdict; // never panics on bad URLs (→ Allow)
    pub fn cosmetics(&self, page_url: &str) -> Cosmetics;
    pub fn generic_hide_css(&self, classes: &[String], ids: &[String], exceptions: &[String]) -> String;
    pub fn rule_count(&self) -> usize;
}

pub trait Fetch { fn get(&self, url: &str) -> Result<String, String>; }
pub struct HttpFetch; // ureq; relies on the process-wide rustls CryptoProvider the app installs
impl Fetch for HttpFetch {}

pub fn cache_age(dir: &Path) -> Option<Duration>;     // since last successful update
pub fn update(dir: &Path, list_urls: &[(String, String) /*id,url*/], fetch: &dyn Fetch) -> Result<Blocker, String>;
// fetches every list + RESOURCES_URL; a failed list falls back to its previously saved raw copy in
// dir/lists/<id>.txt; fails only if no list text is available at all; saves raw lists + cache.

pub fn generic_hide_script(rpc_base: &str, token: &str, exceptions: &[String]) -> String;
// JS: collects class/id values (initial pass + batched MutationObserver, ≤ 1 request per 250 ms,
// only values not sent before), calls RPC "blocker.hide" {classes, ids, exceptions} → {css},
// appends returned CSS into one <style> it owns. Main frame and iframes both.
```

## friebrogz-ext API (WebExtensions subset)

```rust
pub struct Extension {
    pub id: String, pub name: String, pub version: String, pub description: String,
    pub manifest_version: u8, pub dir: PathBuf, pub enabled: bool,
    pub icon: Option<PathBuf>,        // best icon ≥ 32px
    pub popup: Option<String>,        // action.default_popup (MV3) or browser_action/page_action (MV2)
    pub permissions: Vec<String>, pub host_permissions: Vec<String>,
}
pub enum ExtError { Io(io::Error), BadPackage(String), BadManifest(String), Unsupported(String) } // Display + Error

pub struct ExtensionManager { /* private */ }
impl ExtensionManager {
    pub fn load(extensions_dir: &Path, storage_dir: &Path) -> ExtensionManager; // bad entries skipped with log::warn
    pub fn install_file(&mut self, path: &Path) -> Result<String, ExtError>;     // .crx (CRX2/CRX3), .xpi, .zip
    pub fn install_unpacked(&mut self, dir: &Path) -> Result<String, ExtError>;  // referenced in place
    pub fn uninstall(&mut self, id: &str) -> Result<(), ExtError>;
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), ExtError>;
    pub fn list(&self) -> &[Extension];
    pub fn get(&self, id: &str) -> Option<&Extension>;

    pub fn content_injections(&self, page_url: &Url, rpc_base: &str, token_for: &dyn Fn(&str) -> String) -> Vec<Injection>;
    // every enabled extension whose content_scripts match page_url, or that have all_frames=true.
    // Each JS body is wrapped: runtime check of location.href against matches/exclude_matches/
    // include_globs/exclude_globs, window.top check unless all_frames, run_at
    // (document_start: immediately; document_end: DOMContentLoaded; document_idle: load or 200 ms
    // after DOMContentLoaded), and `chrome`/`browser` passed as IIFE parameters (not on window).

    pub fn page_shim(&self, ext_id: &str, rpc_base: &str, token: &str) -> String;
    // for chrome-extension:// pages (popup): defines window.chrome and window.browser.

    pub fn check_request(&self, req: &NetRequest) -> NetAction; // declarativeNetRequest static + dynamic rules
    pub fn resource(&self, ext_id: &str, path: &str, initiator: Option<&Url>) -> Option<(Vec<u8>, String /*mime*/)>;
    // chrome-extension://<id>/<path>. Initiator None or same extension → any file in the
    // extension dir. Other origins → only web_accessible_resources matching that origin.
    // Path traversal (.., absolute, backslash, symlink escape) → None.

    pub fn handle_rpc(&mut self, ext_id: &str, ctx: &RpcContext, method: &str, params: serde_json::Value) -> RpcResult;
    pub fn flush(&mut self) -> io::Result<()>; // write dirty storage (app calls on a timer and on exit)
}

pub struct Injection { pub ext_id: String, pub js: String, pub css: String }

pub mod dnr { pub enum ResourceType { MainFrame, SubFrame, Stylesheet, Script, Image, Font, Object, Xmlhttprequest, Ping, Media, Websocket, Other } }
pub struct NetRequest<'a> { pub url: &'a Url, pub initiator: Option<&'a Url>, pub kind: dnr::ResourceType, pub method: &'a str }
#[derive(Debug, PartialEq, Eq)]
pub enum NetAction { None, Block, Redirect(Url), Upgrade(Url) } // Allow rules → None

pub struct TabInfo { pub id: u64, pub url: String, pub title: String }
pub struct RpcContext { pub tab: Option<TabInfo>, pub active_tab: Option<TabInfo>, pub sender_url: String }
pub enum Effect { OpenTab { url: String, active: bool }, ClosePopup, UpdateActiveTab { url: String } }
pub struct RpcResult { pub value: Result<serde_json::Value, String>, pub effects: Vec<Effect> }
```

Extension IDs: CRX3/CRX2 → Chrome algorithm (sha256 of public key, first 16 bytes, nibbles mapped to a–p); manifest `key` → same; Firefox `browser_specific_settings.gecko.id` / `applications.gecko.id` → sha256 of that string, same mapping; otherwise sha256 of the canonical install path.

RPC methods v1: `runtime.getManifest`, `runtime.getURL` (shim-side), `i18n.getMessage`/`getUILanguage` (shim-side from embedded `_locales`), `storage.{local,sync,session}.{get,set,remove,clear,getBytesInUse}` (`sync` aliases `local`; `session` in memory), `tabs.{query,get,remove,create,update,sendMessage,connect}`, `alarms.{create,get,getAll,clear,clearAll}`, `scripting.{executeScript,insertCSS,removeCSS}`, `declarativeNetRequest.{updateDynamicRules,getDynamicRules,getEnabledRulesets}`, `action.setBadgeText`/`getBadgeText` (stored, app may display), plus the messaging calls below. Anything else: the shim exposes the namespace and returns rejected promises / calls callbacks with `chrome.runtime.lastError` set: "Not supported in Friebrogz". Both promise and callback styles.

DNR: rule fields `id, priority, action {type: block|allow|allowAllRequests|redirect|upgradeScheme, redirect {url|extensionPath|regexSubstitution}}`, `condition {urlFilter, regexFilter, isUrlFilterCaseSensitive, requestDomains, excludedRequestDomains, initiatorDomains, excludedInitiatorDomains, resourceTypes, excludedResourceTypes, requestMethods, excludedRequestMethods, domainType}`. Chrome precedence: across extensions block/redirect/upgrade from any extension beats nothing; within one, highest priority wins, ties allow > allowAllRequests > block > upgradeScheme > redirect. `modifyHeaders` rules are skipped with a warning.

## Background contexts and messaging

**Hosting.** An enabled extension with `background` runs in a hidden WebView (own 1x1 `OffscreenRenderingContext`, never shown or painted) on `chrome-extension://<id>/<page>`: `_generated_background_page.html` (a `<script>` per file; `type="module"` for `"type": "module"`) or the MV2 `background.page`. Servo 0.9.0 cannot run service workers on the custom scheme, so a worker script is a page script; the page shim adds `self`, a synchronous `importScripts` (sync XHR plus indirect eval, classic scripts), `skipWaiting`, `clients`, `registration`, and fires `install`/`activate` on `load`. The page gets the extension-page token; its WebView is the `View::Background(id)` of `LoadCtx`.

**Lifecycle** (`friebrogz_ext::lifecycle`, pure, injected clock). `Stopped → Starting → Running`. A wake while stopped orders one start. Starting gives up after 20 s (crash cooldown 5 s). A running context stops after 30 s without activity when it has no open port and owes no answer; a persistent MV2 context never idles. Wake sources: `onInstalled` (install or version change; version kept in `<id>.bg.json`), `onStartup`, a message or port from a popup or content script, `alarms.onAlarm`, `action.onClicked`, `tabs.on*`, `storage.onChanged`. The names of the events the background has listeners for are reported by the page (`runtime.listeners`) and persisted; a stopped background wakes only for events it listens to. Until it has run once it is assumed to listen to everything. A bridge poll of the background counts as activity only on the first report after a start.

**Delivery.** Browser to page never calls into the page. Every context keeps one `runtime.poll` request open (`c=<document key>`); `Net` holds the intercepted load (`Reply::Hold`, 25 s keep-alive) and answers it when a delivery is queued for that context (`Net::pump`), so it reaches every frame without a global the page could find. A delivery is `{k: msg|resp|conn|port|disc|evt, ...}` (see `friebrogz_ext::messaging`). `Net::pump` runs after every engine spin; `Net::next_wake` gives the app its timer deadline. Scripts for `scripting.*` are the one exception: the app runs them with `WebView::evaluate_javascript` in the tab's page and they report back through a single-use token (`Principal::Exec`).

**Principals and sender identity.** Three tokens per extension: the extension-page token (popup, background; only valid from a WebView the app marked `View::Popup`/`View::Background` of that extension), the content token (only valid from a tab WebView; allowed methods: `runtime.*` messaging, `port.*`, `storage.*`, `runtime.getManifest`), and single-use exec tokens. `sender.tab` is the browser's own tab list entry for the WebView that sent the request, `sender.url` the tab URL (top frame) or the request referrer (sub-frames), `frameId` the order of first contact per tab. The page supplies only a random document key (`c`), used to tell documents of one tab apart; a retired key cannot register again.

**Unloaded tabs** have no WebView and no content scripts: `tabs.sendMessage`/`connect` fail with `Could not establish connection. Receiving end does not exist.`; so does a message to a context that does not listen.

**What a hostile page can do** (content scripts share the page's JS world; there are no isolated worlds in Servo 0.9.0, so `world: "MAIN"` and `"ISOLATED"` both run in the page world):
- Read the content token (wrap `fetch` before the script captures it, or read a script's `Function.toString`), then call the content methods above as that extension for its own tab: send messages to the background with the real `sender.tab`, read and write that extension's `storage`, open a port. It cannot choose another tab or URL, and cannot call `tabs.*`, `scripting.*`, `alarms.*`, `action.*`, DNR or `window.close`; before this change the same token allowed those too, so the exposure is narrower than before.
- See everything the content script sends and receives (it is the same world), including the answers to `tabs.sendMessage` aimed at its tab, and register as a frame of its own tab to receive messages meant for the extension's content script.
- Observe the exec token of an injected script and report a forged result for it once (the token is single use).
- It cannot forge `sender.tab`, `sender.url`, the extension id, or answers to requests that were not delivered to its context.

**Known limits.** Frame ids are approximate and `documentId` is empty; `scripting` targets only frame 0; `tabs.sendMessage` reaches content-script frames, not extension pages in tabs; stopped background WebViews leave a zombie process entry until exit (Servo cannot `wait()` for sandboxed processes); Servo lacks `SVGStyleElement` (content scripts get a local stand-in binding) and `IntersectionObserver`.

## v1 scope

In: tabs, workspaces, essentials, compact mode, history suggestions, session restore, tab unloading, memory indicator, adblock (network + cosmetic + scriptlets + per-site toggle), extensions (subset above, popup), settings UI, Linux/macOS/Windows builds.

Out: `webRequest`, `modifyHeaders`, extension options pages, devtools, sync, split view, PiP, `contextMenus`, `notifications`, `cookies`, `windows`, `permissions`, `declarativeNetRequest` session rules, dynamic content scripts (`registerContentScripts`), MAIN/ISOLATED worlds.

## Verify at integration

1. Intercepted response for a cross-origin `fetch()` is readable (no CORS rejection) and passes on pages with CSP `connect-src` (expected to fail on strict CSP; record as known limitation).
2. Servo's URL length limit for RPC payloads (storage.set with large values).
3. UCM update sent from `load_web_resource` applies to the document being fetched (race with response).
4. `Destination::Document` only for main frames; iframes are `IFrame`.
5. Several `OffscreenRenderingContext`s from one `WindowRenderingContext` (popup webview).
6. `Opts` construction for multiprocess + sandbox; content process spawn works with our binary.
7. jemalloc `malloc_conf` (prefixed symbol in tikv-jemalloc-sys) for faster page return; `background_thread` on macOS.
8. Custom scheme `chrome-extension` registration via `ProtocolRegistry` and `is_secure`/`is_fetchable`.
9. Tab restore loses back/forward history (no Servo API to seed it); keep record, load current URL.
