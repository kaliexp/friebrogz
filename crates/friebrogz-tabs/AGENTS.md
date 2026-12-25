# friebrogz-tabs

Tabs, workspaces and essentials, plus the WebView lifecycle. Depends on Servo. Read the root
`AGENTS.md` first.

## Structure

- `store.rs`: the pure data model (`Model`, `Tab`) and every operation that needs no engine call.
  Deterministic and testable without a running engine. Put new logic here when you can.
- `lib.rs`: `Tabs` wraps a `Model` and adds the WebView lifecycle. `WebViewHost` is the trait the
  shell implements (`create_webview`, `webview_released`). `Views` is the snapshot handed to the UI.
- `favicon.rs`: Servo `Image` to `egui::ColorImage`, with a length check so malformed data cannot panic.

## Invariants

- A tab's `WebView` is the only strong handle to its page. Dropping it unloads the page. Nothing
  else may keep a strong reference.
- A new empty tab has no WebView. One is created only when a URL loads.
- Unloaded tabs keep URL and title and reload when activated.
- A WebView dropped where no host is at hand (a crash) is queued in `released` and reported to the
  host by the next call that has one (`flush_released`). Every method that takes a host calls it first.
- `take_dirty` is true once after a change worth saving; the shell saves the session on a timer.
- New tab ids continue after `Session::max_tab_id`. A session with a tab or workspace id at or above
  `store::MAX_ID` (2^53 - 1, the largest integer JavaScript holds exactly) is renumbered from 1 at load.
- Which tabs to unload is decided by `friebrogz_core::tab_policy::tabs_to_unload`; this crate only
  applies the result.

## Tests

Tests build a `Model` from a `Session` and never create a WebView. A change that needs a
`WebView` should be split so the decision is in `store.rs` and tested there. Cover reordering,
moving tabs between workspaces, closing the active tab, empty workspaces, pinned and essential
tabs, and ids after a session with gaps.

## Do not

- Create a WebView outside `WebViewHost::create_webview`.
- Hold a `RefCell` borrow of the model across a call into Servo (callbacks re-enter).
- Change the servo feature block in `Cargo.toml`.
