# friebrogz-net

The network gate between Servo and everything that filters or serves requests. Depends on Servo.
This is the security boundary of the browser: untrusted pages call into it. Read the root
`AGENTS.md` first.

## What it does

`Net::handle_load` is called from `WebViewDelegate::load_web_resource` for every fetch in a
WebView, on the main thread, before any network I/O. `Net::handle_detached_load` does the same for
`ServoDelegate::load_web_resource` (workers), with the bridge, DNR and blocker only. Both go
through `process`, which turns a `Decision` into a response: pass the request on, cancel it,
redirect it (302), answer it with data, or answer it as an internal response. In order:

1. Requests to host `friebrogz.internal` are answered here and never reach DNS, DNR or the
   blocker (`is_internal`, `answer_internal`, `rpc.rs`). `GET /rpc?t=<token>&m=<method>&p=<base64url json>`
   returns `{"ok":..}` or `{"err":".."}` with status 200; other paths are 404.
2. Otherwise `decide`: extension declarativeNetRequest rules first (block, redirect, upgrade), then
   the adblock engine. The blocker is skipped for main-frame and `Document` destinations, when
   adblock is off, and for sites in the exception list. DNR still applies to documents.
3. On `Pass` for a main-frame, non-redirect http(s) request in a tab, `rebuild_content` replaces
   the tab's user content (cosmetic CSS, scriptlets, the generic-hide script, extension content
   scripts and CSS) on its `UserContentManager`. The set is hashed; an identical set is left alone.

`chrome-extension://<id>/<path>` is not handled in `process`. It is a custom scheme registered
through `Net::protocol_registry()` and served from the extension manager (`protocol.rs`).

## Files

| File | Responsibility |
|---|---|
| `lib.rs` | `Net`, `LoadCtx`, `TabCtx`, `NetEffect`, request handling, user content per tab, extension and filter-list data for the UI. |
| `rpc.rs` | Tokens (`Tokens`, one random 32-hex token per principal per run), request parsing, authentication, rate limiting, response bodies. Pure apart from token generation. |
| `ratelimit.rs` | Fixed-window limiter, one counter per key (`RPC_LIMIT_PER_SECOND` = 200 in `lib.rs`). |
| `classify.rs` | Servo fetch destinations to blocker `RequestKind` and DNR `ResourceType`. |
| `protocol.rs` | `chrome-extension://` handler. |
| `lists.rs` | Which filter lists are enabled; per-site exceptions. |
| `update.rs` | Background filter list updates on worker threads; results come back over a channel and the main thread collects them with `poll`. |
| `datauri.rs` | Decoding of the `data:` URLs the blocker returns for redirects. |
| `icons.rs` | Extension icons decoded once into egui textures. |

## Invariants

- Main-frame documents are never blocked by the content blocker (extension DNR rules can still act on them).
- An unknown or missing token yields `{"err":"unauthorized"}`. The handler runs only for an
  authenticated, in-limit, well-formed call.
- Tokens are never written to logs, URLs of real network requests, or `window`.
- Anything that arrives in `p` is attacker-controlled: decode defensively, cap list sizes
  (`MAX_HIDE_VALUES`), and never panic.
- Mutex access goes through `lock`, which tolerates poisoning. Keep using it.
- Servo calls the delegate from inside its event loop. Do not hold a `RefCell` borrow of shared state
  across a call that can re-enter. Effects that must not run inside a callback are returned as
  `NetEffect`s and applied by the shell afterwards.
- Everything pure (`rpc`, `ratelimit`, `classify`, `lists`, `datauri`) stays free of Servo types so
  it can be tested without an engine.

## Known limits

The list under "Verify at integration" in `CONTRACT.md` is unverified at runtime: CORS and CSP
behavior of intercepted responses, URL length limits for large payloads, and whether the user
content update applies to the document being fetched.

## Do not

- Add a new RPC method without authentication, rate limiting and a test that an unauthenticated
  call is refused.
- Change the response headers of `rpc_headers()` or the host name without updating the generated
  scripts in `friebrogz-ext` and `friebrogz-blocker`.
