# Architecture

How Friebrogz fits together at runtime. This describes the code as it is. Where a statement comes
from a design contract and has not been checked on a running build, it says so. The unverified
list is "Verify at integration" in `CONTRACT.md`.

## Processes and threads

- **Browser process.** One winit event loop on the main thread. Servo, egui, the tabs, the network
  gate and all WebView callbacks run there.
- **Content processes.** Servo's multiprocess mode (default) re-executes the same binary with
  `--content-process <token>`. `main()` handles that argument first and calls
  `servo::run_content_process`. Single-process mode is a setting. On Linux x86_64 the content
  processes run in Servo's sandbox (the patched gaol in `vendor/gaol`) when a one-time probe at
  startup passes (`friebrogz-platform::sandbox::probe`); otherwise they run without it and the
  reason is logged. `FRIEBROGZ_SANDBOX=0` or `1` forces it off or on. There is no sandbox on
  macOS arm64 or Windows (Servo 0.9.0 has none there); on Intel Macs it is off unless forced.
- **Worker threads.** Filter list updates (`friebrogz-net::update`), the memory `Monitor`
  (`friebrogz-platform::memory`). They wake the event loop with a `Waker`/`UserEvent`
  (`friebrogz/src/events.rs`) and never touch Servo or egui directly.

## Crate layering

```
friebrogz (bin)
 ├── friebrogz-tabs      ── core, ui, servo
 ├── friebrogz-net       ── core, ui, blocker, ext, servo
 ├── friebrogz-platform  ── core, ui, servo
 ├── friebrogz-ui        ── core, egui
 └── friebrogz-core
friebrogz-blocker, friebrogz-ext: no workspace dependencies, no Servo
```

`core`, `blocker`, `ext` and `ui` are Servo-free and test in seconds. Logic goes there whenever it can.

## One frame

1. The shell builds a `friebrogz_ui::Frame` snapshot: tabs, workspaces, settings, page state,
   suggestions, adblock and extension views, memory.
2. `Chrome::show` draws the chrome with egui and returns an `Output`: the user's `Action`s, the page
   rectangle (`content_rect`), and routing facts (`content_hovered`, `ui_wants_keyboard`, `show_content`).
3. The app applies the actions (`actions.rs`), records the facts (`facts.rs`) for input routing,
   and composites the active WebView into `content_rect` through an offscreen rendering context
   (`gfx.rs`, the same pattern as servoshell).
4. Input goes to egui first. The page receives pointer events only where `content_hovered` was true
   in the last frame, and keys only while `ui_wants_keyboard` was false (`input.rs`).

## Tabs and memory

- `friebrogz-tabs::store::Model` is the pure model of workspaces, essentials and tabs. `Tabs` adds
  the WebView lifecycle. A tab's `WebView` is the only strong handle to its page; dropping it
  unloads the page. An unloaded tab keeps its URL and title and reloads on activation.
- A new empty tab has no WebView. It is created when a URL first loads.
- `friebrogz_core::tab_policy::tabs_to_unload` chooses which tabs to unload from the idle time,
  `max_live_tabs` and the system `Pressure`. `friebrogz/src/timers.rs` schedules the check and a
  delayed allocator purge after unloading.
- `friebrogz-platform::config` sets Servo prefs for low memory (history length 5, disk HTTP cache,
  small thread pools). `friebrogz-platform::memory` configures jemalloc (not on Windows).

## Requests: the network gate

`friebrogz-net::Net` receives every WebView request through `load_web_resource`, on the main thread,
before any network I/O (see `friebrogz-net/AGENTS.md` for the decision order):

```
request ── friebrogz.internal? ── yes ──> RPC bridge (token, rate limit, method) ──> JSON response
   │
   no ──> extension DNR rules ──> block / redirect / upgrade
   │
   └────> adblock engine (skipped for documents and excepted sites) ──> allow / block / data: redirect
   │
   └────> pass; for a main-frame http(s) document, rebuild the tab's user content
```

`chrome-extension://` URLs are a registered custom scheme served from `ExtensionManager::resource`.

## The RPC bridge

Pages and extension scripts call the browser by fetching
`https://friebrogz.internal/rpc?t=<token>&m=<method>&p=<base64url JSON>`. There is no request body, so
the payload is in the URL. A token identifies a principal (`Internal` for the blocker's generic-hide
script, `Extension(id)`), is random per run, and lives only in the closure of the generated script.
Generated scripts capture `fetch`, `JSON`, `btoa`, `TextEncoder` and `Promise` at start, because Servo
has no isolated worlds and page and script share one world. Unknown tokens get `{"err":"unauthorized"}`;
calls are rate limited to 200 per second.

## Content injection

Each tab has its own `UserContentManager`. When a main-frame document is about to load, `Net`
installs, for that URL: cosmetic CSS and scriptlets from the blocker, the generic-hide script, and
extension content scripts and styles. It removes the previous set first and skips the update when the
hash of the new set is unchanged. User scripts run in every document of the tab, iframes included, so
scripts that apply to the top frame only check `window.top === window` at runtime.

## Extensions

`friebrogz-ext` installs `.crx`, `.xpi`, `.zip` and unpacked directories, parses manifests (MV2 and
MV3), injects `content_scripts`, evaluates `declarativeNetRequest` rules, stores `storage` areas, and
generates the `chrome`/`browser` shim that calls the RPC bridge. The popup is a WebView in its own
offscreen context (`friebrogz/src/popup.rs`).

Backgrounds (MV3 service workers, MV2 event and background pages) run in hidden WebViews
(`friebrogz/src/background.rs`). Servo 0.9.0 cannot run service workers on `chrome-extension://`,
so a worker script runs as a page script with a shim for `self`, `importScripts` and the worker
lifecycle events. `friebrogz_ext::lifecycle` starts a background on demand (install, startup, a
message or port, an alarm, `action.onClicked`, tab and storage events it listens to) and stops it
after 30 s idle with no open port and no pending answer; a persistent MV2 background never stops.
Messages, ports, events and `scripting` results reach a page through a held `runtime.poll` request
that `Net::pump` answers. The browser builds `sender` itself; a page cannot forge it. The full
design is under "Hosting" and "Lifecycle" in `CONTRACT.md`.

## Persistent state

All under the profile directory (`Paths`): `config/settings.json`, `data/session.json`,
`data/history.json`, `data/servo` (cookies and storage), `data/extensions`, `data/extension-storage`,
`cache/http`, `cache/blocker`. JSON files are written atomically and a corrupt one is moved to `.bak`.
The session saves on a timer and when the model reports a change.

## Known limits

- Content scripts share the page's JS world (Servo has no isolated worlds), so a page can read the
  extension's content token and act as its content script in its own tab (see "What a hostile page
  can do" in `CONTRACT.md`).
- Servo 0.9.0 lacks `SVGStyleElement` and `IntersectionObserver`; some extensions only partly work
  (Dark Reader leaves Wikipedia white). A stopped background leaves a zombie process entry until exit.
- Back/forward history is not restored after a restart (Servo has no API to seed it); the current
  URL is.
- When unprivileged user namespaces are blocked (Ubuntu 24.04 AppArmor default, many containers and
  CI runners) the Linux sandbox cannot start and pages run without it.
- Intercepted responses on pages with a strict CSP `connect-src` may be refused. Unverified.
