# Security review: RPC bridge, extensions, filter lists

Scope: code reading only. Nothing was compiled or run when this review was written, and the
fixes listed under "Changed in this branch" have not been compiled or tested. Run the Servo-free
test command from `AGENTS.md` before merging. Items marked **needs a running build** cannot be
settled by reading code.

Reviewed: `friebrogz-net` (`lib.rs`, `rpc.rs`, `ratelimit.rs`, `protocol.rs`, `update.rs`,
`icons.rs`, `datauri.rs`), `friebrogz-ext` (`lib.rs`, `package.rs`, `util.rs`, `rpc.rs`,
`storage.rs`, `js.rs`, `dnr.rs`), `friebrogz-blocker` (`update.rs`, `script.rs`).
Not reviewed: `manifest.rs`, `i18n.rs`, `content.rs`, `pattern.rs`, `shim.js`, `friebrogz-core`
loaders, the Servo glue in `friebrogz`, `friebrogz-tabs` and `friebrogz-platform`.

## Open: needs a running build

### S1. The RPC token may be readable by page scripts (high if confirmed)

Every RPC call is a `fetch` to `https://friebrogz.internal/rpc?t=<token>&m=...&p=...`. Scripts
run in the page's own world (Servo has no isolated worlds). If Servo records these fetches in
Resource Timing, any page script can read the full URL, including the token, with
`performance.getEntriesByType("resource")` or a `PerformanceObserver`. With an extension's
token a page could call that extension's RPC: `storage.*` (read and write its data),
`tabs.create` and `tabs.update` (open or navigate to http(s) URLs),
`declarativeNetRequest.updateDynamicRules` (block or redirect the user's requests). With the
internal token it could call `blocker.hide`.

Check: in a page with an extension content script or the generic-hide script, run
`performance.getEntriesByType("resource").filter(e => e.name.includes("friebrogz.internal"))`.
If entries appear, the token is exposed.

If it is exposed, options, from smallest change to largest:
1. Call `performance.clearResourceTimings()` after each RPC. Does not stop a
   `PerformanceObserver` that is already registered.
2. Move the token out of the URL into a request header the page cannot read from timing entries.
   Only CORS-safelisted headers avoid a preflight; check how Servo treats preflight for
   intercepted requests before choosing this.
3. Use a per-call value derived from a secret kept in the closure, accepted once and in order by
   `Tokens`, so that a token read from a timing entry is already spent.

### S2. A document request without referrer or origin gets unrestricted file access (medium)

`friebrogz-net/src/protocol.rs` `resolve_initiator` returns `Initiator::Browser` for a document
request that has no referrer and no web origin, and `ExtensionManager::resource` serves every
file of the extension to `Browser`. If a page can trigger such a request, for example
`window.open(url, "_blank", "noreferrer")`, `<a rel="noreferrer" target="_blank">` or a
`Referrer-Policy: no-referrer` navigation, it could open non-web-accessible extension pages.
The response carries `Access-Control-Allow-Origin: *`, but a page cannot read a cross-origin
document, so the effect is opening or framing the page, not reading it.

Check: from a web page, open `chrome-extension://<id>/<non web-accessible file>` with each of
the methods above. Expected: refused. If it loads, make `Browser` depend on a signal that a page
cannot produce (for example a navigation the shell started itself).

### S3. Shared page world (needs a running build)

Generated scripts capture natives first (`fetch`, `JSON`, `btoa`, `TextEncoder`, `Promise`) and
keep the token in a closure. Not checked: a same-origin iframe whose window object is reused
from `about:blank` (the parent could change globals before the script runs), and page code that
patches prototypes (`Promise.prototype.then`, `Array.prototype`) that the scripts use after
capturing. Both need tests in a real page.

## Changed in this branch (uncompiled and untested)

| Id | Problem | Change |
|---|---|---|
| F1 | `dispatch` parsed and percent-decoded the whole query before it checked the token, so a caller with no valid token could make the main thread decode an arbitrarily long URL. | `friebrogz-net/src/rpc.rs`: `MAX_RPC_URL_BYTES` (8 MiB) is checked before parsing. Test: `oversized_urls_are_refused_before_the_query_is_parsed`. |
| F2 | The number of rules with `regexFilter` was unbounded, and each compiled regex may use up to 1 MiB (`size_limit`), so one extension could take gigabytes. | `friebrogz-ext/src/dnr.rs`: `MAX_REGEX_RULES` (1000, as in Chrome), enforced per static ruleset and for dynamic rules (`update_dynamic` returns an error). Tests: `static_regex_rules_are_capped`, `dynamic_regex_rules_are_capped`. |
| F3 | A DNR redirect could point to any scheme except `javascript:` (for example `file:` or `blob:`), including the URL built by `regexSubstitution`. | Same file: only `http`, `https`, `data` and `chrome-extension` are allowed, at parse time and for the final URL. Test: `redirects_only_to_allowed_schemes`. |
| F4 | `HttpFetch` downloaded filter lists from `http://` URLs (`custom_list_urls` accepts any URL), so a list could be replaced in transit. | `friebrogz-blocker/src/update.rs`: refuses non-HTTPS URLs. A redirect from https to http is still followed; ureq's `https_only` would close that. Test: `http_fetch_refuses_non_https_urls_without_touching_the_network`. |

F2 and F3 change behavior for existing extensions: a rule that redirects to `file:` or similar, and
rulesets with more than 1000 regex rules, are now skipped with a warning. F4 makes a custom list
with an `http://` URL fail with an error.

## Open: not changed

- **S4. Extension storage has no quota** (`storage.rs`). `set` accepts any amount and `flush` writes
  the whole map. Chrome limits `local` to 10 MiB unless the extension has `unlimitedStorage`.
  A fix needs the permission list and a running byte count, not a serialization per call.
- **S5. Icon decoding** (`friebrogz-net/src/icons.rs`) calls `image::open` and only then shrinks the
  image, on the main thread. No explicit width and height limit. Use `image::ImageReader` with
  `Limits` (check the exact API of the `image` version in `Cargo.lock`).
- **S6. Package limits are generous.** 512 MiB package read fully into memory, 1 GiB extracted,
  50 000 entries (`package.rs`). Static rulesets have no size or count limit.
- **S7. Crash during reinstall can lose the old version.** `install_extracted` renames the old
  directory to `.old-<id>-…` and then the new one into place. `ExtensionManager::load` deletes `.old-*`
  directories at startup. If the process dies between the two renames, the old version is deleted
  and the new one is not installed. Fix: at load, if `.old-<id>-…` exists and `<id>` does not,
  rename it back.
- **S8. Windows names in packages.** `clean_rel` rejects `..`, backslashes, drive-like components and
  NUL, but not reserved device names (`CON`, `NUL`) or trailing dots and spaces.
- **S9. `random_token` panics** (`.expect`) if the OS random source fails. That fails closed;
  noted here so nobody replaces it with a weak fallback.
- **S10. Package signatures are not verified** (documented in `package.rs`). A CRX can claim any
  extension ID through its header.
- **S11. `access-control-allow-origin: *`** on RPC responses and extension resources is by
  design (pages must read RPC answers). The protection is the token and, for resources, the
  web-accessible check (see S2).

## Verified by reading

- Archive extraction: names pass `clean_rel`, symlink entries are refused, the target must start
  with the destination, output is bounded by `MAX_EXTRACTED_BYTES` using the bytes actually
  written (not the size the archive declares), CRX2 and CRX3 headers are bounds-checked with
  checked arithmetic, and the protobuf walker cannot overflow or loop.
- `resource()`: the path is cut at `?` and `#` before percent-decoding, then cleaned, so `%2e%2e` and
  `%00` are refused; `resolve_in` canonicalizes and requires the result to stay inside the
  extension directory.
- `uninstall` deletes a directory only for installed (not unpacked) extensions and only when the id
  passes `valid_id`.
- RPC: unknown tokens all share one rate-limit bucket (the limiter cannot be grown by guessing);
  extension methods validate their parameters; `tabs.create` and `tabs.update` accept only
  http(s), `about:blank` and the extension's own pages; `blocker.hide` caps its lists.
- The generic-hide script and content scripts embed values as JSON string literals; there is a test
  for quotes in the token and in the exceptions.
- `update` keeps its previous raw lists when a download fails; downloads are capped at 64 MiB.
- Regex engines are the `regex` crate (no catastrophic backtracking) with a compile size limit.
