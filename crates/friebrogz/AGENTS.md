# friebrogz (binary)

The application. Depends on every other crate and on Servo. Read the root `AGENTS.md` first.

## Startup (`main.rs`)

1. `--content-process <token>`: Servo's multiprocess mode re-executes this binary. Configure the
   allocator, call `servo::run_content_process`, return. Nothing else may run first.
2. Browser process: configure the allocator, install the logger (not `Servo::setup_logging`; it
   panics when a logger exists), install the rustls `aws-lc-rs` provider once, then `run()`.
3. `run()` parses args (`args.rs`: `friebrogz [--profile <dir>] [--smoke-test [--smoke-timeout <secs>]] [url-or-path]`), builds `Paths`, loads
   `Settings`, `Session` and `History`, creates the event loop, `Net`, `Tabs` and the memory
   `Monitor`, and runs `App`.

## Modules

| File | Responsibility |
|---|---|
| `app.rs` | The winit application: creates the window and Servo, draws a frame on demand, feeds input, runs timers. |
| `shell.rs` | `Shell` owns Servo, tabs, the network gate and settings; answers every WebView callback; implements `WebViewHost`. The largest file. |
| `delegate.rs` | The one object Servo talks to. Forwards callbacks to `Shell` through a weak reference. |
| `actions.rs` | Routes the `friebrogz_ui::Action`s the chrome emits. |
| `input.rs`, `shortcuts.rs` | Input routing to the chrome, the extension popup or the page; browser shortcuts matched before keys reach the page. |
| `gfx.rs`, `window.rs` | egui on the window's GL context, WebView compositing, native window and rendering contexts. Ported from servoshell. |
| `facts.rs` | What the last drawn frame said about where the page is and who owns the pointer. |
| `popup.rs` | Extension popup: a WebView in its own offscreen rendering context drawn in an egui area. |
| `background.rs` | Hidden WebViews for extension backgrounds; `Net::background_commands` decides when they start and stop. |
| `smoke.rs` | `--smoke-test`: loads a JS page on a throwaway profile, prints `smoke: ok` or `smoke: timeout` and exits. CI runs it on the packaged build. |
| `timers.rs` | Deadlines for periodic jobs (saves, tab policy, delayed allocator purge). Pure bookkeeping. |
| `events.rs` | `UserEvent` and `Waker`: how other threads wake the event loop. |

## Invariants

- Servo calls the delegate from inside `Servo::spin_event_loop`. Never hold a `RefCell` borrow of the
  shell's state while spinning. Work that must not run inside a callback is queued and applied
  right after the spin.
- The delegate holds only a weak reference to the shell so Servo, the WebViews and the shell do
  not keep each other alive.
- egui sees every input event first. The page gets pointer events only where the last frame said
  the page is under the pointer (`content_hovered`), and keys only while no UI text field has the
  keyboard (`ui_wants_keyboard`).
- Everything periodic goes through `timers.rs` so it stays testable.
- Errors during startup are returned as `Err(String)` and end in a non-zero exit code, not a panic.

## Tests

Only the pure modules have unit tests (`args`, `timers`, `shortcuts`, `facts`, `actions`, `window`,
`input`, `popup`). Compiling this crate compiles Servo; if you cannot, say so and keep the change small.

## Do not

- Add logic to `shell.rs` that could live in a crate with tests (`tabs::store`, `net`'s pure
  modules, `core`).
- Change `Cargo.toml`'s servo feature block or the target-specific blocks.
