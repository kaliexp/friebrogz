# AGENTS.md

Instructions for AI coding agents working in this repository. Humans can read it too.
`CLAUDE.md` and `GEMINI.md` point here. Per-crate details are in `crates/<name>/AGENTS.md`.
The architecture is in `docs/architecture.md`.

## What this is

Friebrogz is a desktop browser written in Rust. The page engine is Servo 0.9.0. The browser
chrome (tabs, sidebar, address bar, settings) is drawn with egui straight into the window's OpenGL
context; there is no WebView-based UI. License: MPL-2.0. The README is in Russian, the UI is
available in English and Russian, and code, comments, contracts and these docs are in English.

The project is early. Treat anything not covered by a test as unverified.

## Crates

| Crate | Depends on Servo | Role |
|---|---|---|
| `friebrogz` | yes | Binary. Window, GL, egui compositing, input routing, shortcuts, `WebViewDelegate`/`ServoDelegate`, extension popup. |
| `friebrogz-core` | no | Paths, settings, session, history, URL input, system memory, tab unload policy. |
| `friebrogz-blocker` | no | adblock-rust engine, filter list update, cosmetic filtering, generic-hide script. |
| `friebrogz-ext` | no | WebExtensions subset: packages, manifests, content scripts, declarativeNetRequest, storage, `chrome`/`browser` shim. |
| `friebrogz-ui` | no | egui chrome. Takes a `Frame` snapshot per frame, returns `Action`s. |
| `friebrogz-tabs` | yes | Tab/workspace model (`store`) plus WebView lifecycle and unloading. |
| `friebrogz-net` | yes | The `load_web_resource` gate: RPC bridge, adblock, DNR, per-tab content injection, `chrome-extension://`, list updates. |
| `friebrogz-platform` | yes | Servo `Preferences`/`Opts`, jemalloc tuning, memory monitor, dialogs, winit to Servo key mapping. |

Dependency direction: `friebrogz` depends on everything. `net`, `tabs` and `platform` depend on
`core`, `ui` and (for `net`) `blocker` and `ext`. `core`, `blocker`, `ext` and `ui` never depend
on Servo or on each other, except that `ui` depends on `core`. Keep it that way: the four
Servo-free crates are what makes fast tests possible.

## Commands

Fast, Servo-free checks. These two are what CI runs in its `test` job:

```sh
cargo test --locked -p friebrogz-core -p friebrogz-blocker -p friebrogz-ext -p friebrogz-ui
cargo clippy --locked --all-targets -p friebrogz-core -p friebrogz-blocker -p friebrogz-ext -p friebrogz-ui -- -D warnings
```

Some tests in `friebrogz-ext` (`tests/js_runtime.rs`) run generated JavaScript in Node and are
skipped with a message when `node` is not installed. A passing run without Node did not execute them.

Formatting (`rustfmt` is in the toolchain; CI does not check it yet):

```sh
cargo fmt --all -- --check
```

Slow, only when the task needs them:

- Any command that compiles `friebrogz`, `friebrogz-tabs`, `friebrogz-net` or `friebrogz-platform`
  compiles Servo. Expect minutes and several GB of disk. `cargo check -p <crate>` for one of those
  crates reuses the same Servo build only if the feature set is unchanged (see below).
- `cargo build --locked --profile production -p friebrogz` is the release build. CI runs it.
- Running the browser needs a display, GL and the system packages listed in `README.md`.

If you cannot run something (no toolchain, no display, no network), say so in your report and mark
the change as unverified. Do not write "tests pass" without running them.

## Hard rules

1. **Servo feature set.** Every Servo-using crate carries the same `servo` feature block
   (`aws-lc-rs`, `bundled`, `clipboard`, `js_jit`, `multiprocess`, `harfrust`) and the same
   target-specific block with `surfman` `sm-x11` on Linux. Do not change features, `servo = "=0.9.0"`,
   `servo-allocator`, or `rust-toolchain.toml` (1.99.1) without being asked. Any change rebuilds Servo.
2. **No new dependency in a Servo-free crate** without a stated reason. Use an explicit version
   (or `workspace = true` where the crate already does). Never edit `Cargo.lock` by hand.
3. **Public API.** Existing public items of the library crates are documented in `CONTRACT.md`
   ("API" sections). Add items freely; do not rename or remove without being asked. Add new struct
   fields at the end.
4. **Persistent files** (settings, session, history) are written atomically through
   `friebrogz-core/src/fsutil.rs` (temp file and rename). A corrupt file is moved to
   `<path>.bak` (`fsutil::quarantine`) and defaults are used. Reuse these helpers for new
   persistent state. Do not write the file directly.
5. **Main-frame documents are never blocked** by the content blocker.
6. **RPC bridge.** Page-to-browser calls go through the intercepted request to
   `https://friebrogz.internal/rpc`. Tokens are per principal and per run. Generated JavaScript
   captures natives (`fetch`, `JSON`, `btoa`, `TextEncoder`, `Promise`) at start and keeps the
   token in a closure, never on `window`. Do not weaken this.
7. **Extension files.** Any path that comes from an extension or a package goes through the
   path-safety helpers in `friebrogz-ext/src/util.rs`. No `..`, absolute paths, backslashes or
   symlink escapes.
8. **User-facing strings** exist in English and Russian (`friebrogz-ui/src/i18n.rs`,
   `friebrogz-platform/src/dialogs.rs`). Add both.
9. **Files ported from servoshell** (MPL-2.0; for example `friebrogz-platform/src/dialogs.rs` and
   `keys.rs`, `friebrogz/src/gfx.rs`, `input.rs` and `window.rs`, `friebrogz-tabs/src/favicon.rs`)
   keep their license header and the note about where they came from.

## Style

- Edition 2024, `rustfmt` defaults, clippy clean with `-D warnings`.
- No `unwrap()` or `expect()` in non-test code unless the invariant is local and obvious; prefer
  returning an error or logging with `log::warn!`. No `panic!` for input that comes from outside
  the process (files, network, pages, extensions).
- `unsafe` exists only in `core` (platform memory APIs), `platform` (jemalloc, key mapping), `ext`
  and `friebrogz`. Do not add more without a comment explaining the invariant.
- Doc comments (`//!` at the top of every module, `///` on public items) explain behavior and
  edge cases, not the code line by line. Keep them in sync when behavior changes.
- Prefer small, focused files. Follow the patterns already in the crate you are editing.

## Tests

- Deterministic. No network, no wall-clock sleeps, no shared global state. Temp directories via
  `tempfile`. Inject time and fetchers (see `Fetch` in `friebrogz-blocker`, `now_unix` arguments in
  `history`).
- Put a regression test next to each bug fix and each parser edge case. Parsers of external input
  (manifests, packages, filter lists, session files) need tests for empty, truncated, oversize and
  malformed input.
- Crates that depend on Servo keep their logic testable without an engine (`friebrogz-tabs::store`
  is the model; `friebrogz-net` splits pure parts such as `rpc`, `classify`, `ratelimit`).
  When you add logic there, put it in the pure part.

## Git

- Work on a branch, one topic per branch. Do not commit to `main` directly and do not force-push.
- Commit subjects use a type prefix and a lowercase imperative summary, as in the existing
  history (`feat: initial Friebrogz browser on Servo 0.9.0`, `ci: move macOS job to macos-15`).
- Do not commit build output (`/target`) or large binaries.

## Before you finish

State in your final message: what you changed, what you ran and its result, and what you could not
run. List new risks or open questions. Do not start follow-up refactors.

## Where things are documented

- `docs/architecture.md`: how the pieces fit together at runtime.
- `CONTRACT.md`, `CONTRACT-APP.md`: the original design contracts. Their API sections and the
  RPC and injection design are still the reference. Their ownership and parallel-build rules are
  historical (see the note at the top of each file).
- `README.md`: user-facing overview and build instructions.
