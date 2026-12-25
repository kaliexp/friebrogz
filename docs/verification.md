# Verification checklist for a real build

`CONTRACT.md` ends with nine assumptions to verify "at integration". This file records what the
code does for each one and what has to be checked by running the browser. Written from reading
the code; nothing here was executed. Update the **Result** column when you run a check, with
the date, the commit and the platform.

How to run the browser: `cargo build --release -p friebrogz`, then `./target/release/friebrogz --profile /tmp/fb-test`.
Use a fresh `--profile` directory for each check. The default log level is `warn`; set `RUST_LOG=warn,friebrogz_net=debug` for more.

| # | Assumption | What the code does | Result |
|---|---|---|---|
| 1 | An intercepted response is readable by a cross-origin `fetch()`, also on pages with a CSP `connect-src` | RPC and `data:` responses set `Access-Control-Allow-Origin: *` (`friebrogz-net/src/lib.rs`, `rpc_headers`). Nothing handles CSP. | not run |
| 2 | Servo's URL length limit for RPC payloads | The payload is in the URL. There is no splitting. A unit test round-trips 600 KB. `security/hardening` adds an 8 MiB cap on the browser side. | not run |
| 3 | A user-content update made inside `load_web_resource` applies to the document being fetched | `rebuild_content` runs on `Pass` for a main-frame http(s) request, before the request is released. | not run |
| 4 | `Destination::Document` is only for main frames; iframes are `IFrame` | `classify.rs` maps `Document` to `MainFrame` and `IFrame`/`Frame` to `SubFrame`; `decide` also checks `is_for_main_frame`. Unit-tested mapping only. | not run |
| 5 | Several `OffscreenRenderingContext`s from one `WindowRenderingContext` | Tabs share one (`window.rs`); the popup creates its own (`popup.rs`, `offscreen_context`). | not run |
| 6 | `Opts` for multiprocess and sandbox, and content processes spawn from this binary | `config.rs` `servo_opts`; `main.rs` handles `--content-process` first. Linux x86_64: the sandbox is on when the startup probe passes. CI smoke-tests the packaged build on Linux, macOS and Windows (`--smoke-test`). | 2026-12-25, `4e03d47`, Linux x86_64 under Xvfb: `--smoke-test` passed, probe "ok" in 8.2 ms. On GitHub's ubuntu-24.04 runner the probe fails (user namespaces blocked) and pages run unsandboxed. |
| 7 | jemalloc `malloc_conf` takes effect; `background_thread` works on macOS | `_rjem_malloc_conf` export in `memory.rs`; `friebrogz-platform/tests/jemalloc_conf.rs` reads the options back. That crate depends on Servo, so the CI `test` job does not run it. | not run |
| 8 | The `chrome-extension` scheme registers and is secure and fetchable | `Net::protocol_registry` registers the handler (`app.rs` passes it to Servo); the handler returns `true` for `is_secure` and `is_fetchable`. | not run |
| 9 | A restored tab loses back/forward history | The session keeps the history list, but only the current URL is loaded. See the note below. | not run |

## Procedures

**1. CORS and CSP.** Install any extension with a content script that calls `chrome.storage.local.get`.
Open a plain page and a page served with `Content-Security-Policy: connect-src 'self'` (a local
`python3 -m http.server` with a small header-adding wrapper is enough). Expected: the call works on
the first and may fail on the second. A failure on the strict page is a known limitation; record it.
Also confirm the generic-hide script still reaches the browser on the strict page (ads' cosmetic
hiding stops working there if it does not).

**2. URL length.** From an extension, `chrome.storage.local.set({k: "x".repeat(N)})` for N = 100 KB,
1 MB, 5 MB, 9 MB. Record where it fails and with what error. If Servo's limit is lower than the
8 MiB cap, lower the cap to match so errors come from one place.

**3. Race.** Open a page that an installed content script should modify at `document_start` (for
example one that sets `document.documentElement.dataset.fb = "1"`). Reload 50 times. Expected: the
attribute is present every time. Repeat with cosmetic filtering on a page with a known ad selector.

**4. Frames.** Add a custom filter list entry (or edit a cached list) with
`||frame.test^$subdocument` and serve a page that embeds `http://frame.test/` in an iframe (map the
host in `/etc/hosts`). Expected: the iframe is blocked; opening `http://frame.test/` directly as a page
is not (main-frame documents are never blocked by the blocker). This shows that iframes and main
frames are told apart. The code does not log the classification.

**5. Popup context.** Open an extension popup while two tabs are open and the active one is playing
a video. Expected: the popup renders, the video keeps playing, closing the popup does not blank the page.

**6. Processes.** Start normally and run `ps` (or Task Manager). Expected: one browser process and at
least one `friebrogz --content-process …` child. On Linux, start with
`RUST_LOG=warn,friebrogz_platform=info` and check the `sandbox probe took … ms` line; with "ok",
`grep -E 'Seccomp|NoNewPrivs' /proc/<child pid>/status` shows `2` and `1`. Switch to single-process
in settings and restart; expected: no child processes.

**7. jemalloc.** On Linux and macOS run `cargo test -p friebrogz-platform --test jemalloc_conf`
(builds Servo). Expected: pass. Also check the memory figure at the bottom of the sidebar drops
after unloading tabs.

**8. Extension scheme.** Open `chrome-extension://<id>/<popup file>` by typing it in the address
bar: it should load. From a normal web page, `fetch("chrome-extension://<id>/manifest.json")` and an
`<img src>` to a file that is not in `web_accessible_resources`: both must fail. Then run the
`no-referrer` checks listed under S2 in `docs/security-audit.md` (`security/hardening`).

**9. Restore.** Open a tab, navigate through three pages, quit, start again, activate the tab.
Expected by design: the tab loads the last URL. Look at the Back button right after activation.

## Note on 9

`Views::page` computes `can_go_back` and `can_go_forward` from the saved record
(`history_index`, `history`, `friebrogz-tabs/src/lib.rs`). After a restore that record holds the old
history, but the new WebView has one entry. The Back button can therefore look enabled and do
nothing, because `Action::Back` checks `WebView::can_go_back()`. It corrects itself when Servo's first
history callback calls `on_history_changed`. Suggested fix: when a restored tab gets a WebView, reset
its record to the single current URL (`history = [url]`, `history_index = 0`). Not changed here,
because `friebrogz-tabs` cannot be compiled or tested without building Servo.
