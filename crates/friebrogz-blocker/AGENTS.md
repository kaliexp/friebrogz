# friebrogz-blocker

Content blocker on top of adblock-rust (`adblock` 0.14). No Servo dependency. Read the root
`AGENTS.md` first.

## Modules

| File | Responsibility |
|---|---|
| `lib.rs` | `FilterList`, `DEFAULT_LISTS`, `RequestKind`, `Verdict`, `Cosmetics`, `Blocker` (`build`, `check`, `cosmetics`, `generic_hide_css`, cache load/save). |
| `update.rs` | `Fetch` trait, `HttpFetch` (ureq), `update`, `cache_age`. Downloads lists and the resources file, keeps raw copies for fallback. |
| `cache.rs` | Serialized engine and resources on disk. |
| `script.rs` | `generic_hide_script`: the JavaScript injected into pages that asks the browser for hide rules over the RPC bridge. |
| `tests.rs` | Unit tests. |

## Invariants

- `Blocker` is `Send + Sync` (the `adblock` crate's `single-thread` feature is off on purpose) so
  it can be built on a worker thread and handed to the UI thread.
- `check` never panics on bad URLs. An unparseable URL is `Allow`.
- Main-frame documents are never blocked. The caller (`friebrogz-net`) enforces this; do not
  rely on list contents.
- `update` fails only when no list text is available at all. A list that fails to download falls
  back to its previous raw copy in `dir/lists/<id>.txt`.
- Cache writes are atomic.
- The generic-hide script batches (at most one request per 250 ms, only values not sent before)
  and keeps its RPC token in a closure. Its generated JavaScript must stay valid when an
  exception list is empty or contains quotes; escape every interpolated value.

## Tests

No network. Use a fake `Fetch` implementation. Cover: empty list text, a list with only
comments, rules that the engine rejects, very long lines, a list that fails while the others
succeed, and the corrupt-cache path.

## Do not

- Enable the `single-thread` feature of `adblock`.
- Make `HttpFetch` the only way to call `update`. Tests depend on the `Fetch` seam.
- Add network access to anything outside `update.rs`.
