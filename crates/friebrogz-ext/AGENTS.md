# friebrogz-ext

A subset of WebExtensions (MV2 and MV3). No Servo dependency. This is the largest library crate
and the one that parses the most untrusted input (packages, manifests, rules). Read the root
`AGENTS.md` first.

## Modules

| File | Responsibility |
|---|---|
| `lib.rs` | `Extension`, `ExtError`, `ExtensionManager` (install, uninstall, enable, list, content injections, `check_request`, `resource`, `handle_rpc`, background commands, `flush`). |
| `package.rs` | CRX2, CRX3, XPI and ZIP packages. Signatures are not verified in v1; the CRX header only yields the extension ID. |
| `manifest.rs` | `manifest.json` parsing, validation, localization, extension IDs. |
| `content.rs` | `content_scripts` and `web_accessible_resources` parsing and matching. |
| `pattern.rs` | Match patterns and globs compiled to regex sources. The same source string is used by the Rust `regex` crate and by JavaScript `RegExp`. |
| `dnr.rs` | declarativeNetRequest: rule parsing, compilation, matching and precedence. |
| `js.rs` | Generates the JavaScript: `chrome`/`browser` shim, extension page shim, wrapped content scripts. |
| `rpc.rs` | Extension-page RPC methods (`runtime.getManifest`, `storage.*`, `tabs.query/create/update`, `declarativeNetRequest.*`, `action.*`, `window.close`). |
| `hub.rs` | Background contexts, messaging, alarms and tab events as the manager drives them; dispatches the background, popup and content-script RPC methods. |
| `messaging.rs` | `runtime.sendMessage`, `tabs.sendMessage`, ports, broadcast events and `scripting.executeScript` replies. Senders are built from browser-side facts. |
| `background.rs` | The `background` manifest entry and the generated page that hosts a service worker or event page. |
| `lifecycle.rs` | One background's start/idle/stop bookkeeping with an injected clock. |
| `alarms.rs` | `chrome.alarms` scheduling and persistence. |
| `tabinfo.rs` | The Chrome `Tab` object, `tabs.query` filters and `tabs.on*` events from two tab-list snapshots. |
| `storage.rs` | `chrome.storage` areas. `local` and `sync` share one file-backed map; `session` is in memory. |
| `i18n.rs` | `_locales` message loading and `__MSG_name__` substitution. |
| `util.rs` | Path-safety and file helpers. |
| `shim.js` | The embedded JavaScript template for the shim. |
| `tests/` | Integration tests with a shared `common` module (it builds zip and CRX packages in memory). `js_runtime.rs` runs the generated JavaScript in Node's `vm` with a fake page (`harness.js`). It is skipped with a message when `node` is not installed, so a green run without Node did not execute those tests. |

## Invariants

- **Path safety.** Any path from a package, a manifest or a request goes through `util.rs`.
  `..`, absolute paths, backslashes and symlink escapes yield `None` or an error, never a file
  outside the extension directory.
- **Pattern parity.** `pattern.rs` emits only constructs that the `regex` crate and JavaScript
  `RegExp` both accept and interpret the same way. If you add a construct, test it in both
  (the Rust side in the unit tests of `pattern.rs`, the JavaScript side in `tests/js_runtime.rs`,
  which needs Node).
- **Scripts keep the token private.** Generated scripts capture natives first and keep the RPC
  token in a closure. The `chrome`/`browser` object is passed to content scripts as IIFE
  parameters and is never assigned to `window` there.
- **Unsupported APIs fail loudly but safely.** The shim exposes the namespace and rejects (or
  sets `chrome.runtime.lastError` to "Not supported in Friebrogz"). Promise and callback styles
  both work.
- **DNR precedence** is fixed in `dnr.rs` docs: within one extension the highest priority wins,
  ties go allow > allowAllRequests > block > upgradeScheme > redirect. `modifyHeaders` and
  redirect `transform` rules are skipped with a warning.
- **Bad entries do not stop loading.** `ExtensionManager::load` skips a broken extension with
  `log::warn!`.
- Extension IDs follow the Chrome algorithm (see `CONTRACT.md`, "friebrogz-ext API").

## Out of scope in v1

`webRequest`, `modifyHeaders`, extension options pages, devtools, `declarativeNetRequest` session
rules, `registerContentScripts`, separate MAIN/ISOLATED worlds. Adding any of them is a design task,
not a bug fix. Backgrounds and messaging exist (see `hub.rs`, `lifecycle.rs`, `messaging.rs` and
"Hosting"/"Lifecycle" in `CONTRACT.md`); change them as features, not as v1 exceptions.

## Tests

No network. Use `tempfile` for extension directories and build packages in the test. For every
parser add cases for: empty input, truncated input, wrong magic bytes, oversized fields,
duplicate entries, entries with unsafe names, deeply nested JSON, and invalid UTF-8. Many
`unwrap()` calls in this crate are in tests; keep non-test code free of them.

## Do not

- Skip `util.rs` when you touch the file system with an extension-controlled path.
- Interpolate extension-controlled strings into generated JavaScript without escaping them as
  JSON string literals.
- Read from disk or network inside `check_request`; it runs on every request on the main thread.
