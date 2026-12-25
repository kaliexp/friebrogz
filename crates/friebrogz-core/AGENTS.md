# friebrogz-core

Engine-independent state and policy. No Servo dependency; builds and tests in seconds. Read the
root `AGENTS.md` first.

## Modules

| Module | Responsibility |
|---|---|
| `paths` | Per-profile directory layout (`Paths::system()`, `Paths::under(root)` for tests and `--profile`). Creating a `Paths` creates the directories. |
| `settings` | `Settings` and its sub-structs, stored as JSON. Every struct is `#[serde(default)]`, so old files stay loadable when fields are added. `SEARCH_ENGINES` lists the built-in engines. |
| `session` | Workspaces, tabs, essentials and window geometry that survive a restart. Indices are clamped on load; `workspaces` is never empty after load. |
| `history` | Visited pages with frecency ranking for address-bar suggestions. At most `MAX_ENTRIES` (10 000); the lowest frecency is evicted first. Only http(s) URLs are recorded. |
| `url_input` | `resolve(input, search_template)`: address bar text to a URL (explicit scheme, `localhost`/IP, host-like text, or a search). |
| `sysmem` | System memory, `Pressure` (Normal/Moderate/Critical) and the memory footprint of a process tree. Platform code with `unsafe`. |
| `tab_policy` | `tabs_to_unload`: which loaded tabs to unload for a `Policy` and a `Pressure`. Pure function. |
| `fsutil` (private) | Atomic write (temp file and rename) and `quarantine` (move a corrupt file to `<path>.bak`). |

## Invariants

- Every persistent file is written through `fsutil`. Loading a missing or corrupt file never
  fails: it returns defaults (and quarantines a corrupt settings or session file).
- Loaders clamp or repair values from disk (active indices, sidebar width). A hand-edited or
  truncated file must not panic.
- `tab_policy` never selects the active tab, an audible tab or an unloaded tab. The result is
  ordered least recently active first and has no duplicates.
- Time is passed in (`now_unix`, `Instant`), never read inside the logic being tested.
- `url_input::resolve` returns `None` only for empty input; everything else becomes a URL or a search.

## Tests

Unit tests sit next to the code (`#[cfg(test)]`). `tempfile` is used for directories. Add a test
for each new field's default and for each new clamp. Keep fixtures for old file versions when a
format changes, so migrations are tested.

## Do not

- Add a dependency on Servo, egui, or another workspace crate.
- Change a serialized field name or enum spelling (`serde` lowercase) without a migration. Add
  fields with `#[serde(default)]`.
- Read the clock, the environment or the network inside functions that tests call directly.
