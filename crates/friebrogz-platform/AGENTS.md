# friebrogz-platform

Glue between the app, the OS and Servo. Depends on Servo. Read the root `AGENTS.md` first.

## Modules

| File | Responsibility |
|---|---|
| `config.rs` | `servo_preferences` and the `Opts` for multiprocess or single-process mode, tuned for low memory: history length 5, disk HTTP cache in `Paths::http_cache_dir()` (64 MB) plus a small in-memory cache, thread pools sized to `min(cores, 4)`, JIT per setting, embedder name and user agent suffix. |
| `memory.rs` | jemalloc configuration (`_rjem_malloc_conf` export), heap purging after unloading tabs, and the `Monitor` thread that samples system memory and the process tree's footprint. |
| `dialogs.rs` | Embedder dialogs (alert, confirm, prompt, authentication, permissions, pickers, context menu). Ported from servoshell `desktop/dialog.rs`, restyled with `friebrogz_ui::theme`, translated for `friebrogz_ui::Lang`. One stack per WebView; only the active WebView's top dialog is drawn, inside the page rectangle. |
| `keys.rs` | winit to Servo keyboard event mapping (carries the MPL-2.0 header). |
| `tests/jemalloc_conf.rs` | Checks that the jemalloc options take effect in a real process. |

## Invariants

- `configure_allocator` runs first in `main()` for both the browser and content processes.
  jemalloc options are read at the first allocation of every process built from the binary.
- Sandboxing is off by default and enabled with `FRIEBROGZ_SANDBOX=1` (Linux x86_64 and macOS
  only). The reason is in the root README. Do not change the default without evidence from a real run.
- Every dialog string exists in English and Russian (`tr(lang, "en", "ru")`).
- `unsafe` blocks carry a `// SAFETY:` comment that states the invariant. Keep that.
- Windows uses the system heap; jemalloc code is `#[cfg(not(windows))]`.

## Tests

The crate has unit tests and `tests/jemalloc_conf.rs`. Anything that needs a window or Servo
is not testable here; say so in your report instead of claiming it works.

## Do not

- Change Servo prefs without a reason tied to memory, stability or privacy, and note it in the PR.
- Remove the license header from `dialogs.rs` or `keys.rs`.
