# friebrogz-ui

The browser chrome drawn with egui. Engine-independent: it never talks to Servo. Read the root
`AGENTS.md` first.

## How it works

Every frame the app builds a read-only `Frame` snapshot (`model.rs`) and calls
`Chrome::show(ui, &frame)`. `show` returns an `Output` (`model.rs`) with:

- `actions`: the `Action`s the user triggered. The app applies them.
- `content_rect`: where the app composites the active page, valid every frame.
- `content_hovered`: the pointer is over the page and no UI covers it, so mouse input goes to the page.
- `ui_wants_keyboard`: a UI text field has keyboard focus, so keys go to the UI.
- `show_content`: the app composites the page this frame (false on the start page and in settings).

The UI never mutates browser state itself, and the app never draws chrome.

## Modules

| File | Responsibility |
|---|---|
| `lib.rs` | `Chrome` (`new`, `show`, `focus_url_bar`, `open_settings`, `close_overlays`), wordmark loading. |
| `model.rs` | `Frame`, `Action`, `Output`, views (`TabView`, `WorkspaceView`, `PageView`, `AdblockView`, `ExtensionView`, ...), `Lang`. This is the contract with the app. |
| `state.rs` | UI-only state (open menus, rename box, confirm steps, overlay). |
| `theme.rs` | Colors, fonts (Inter), spacing, light and dark skins, the neon-grill look. |
| `sidebar.rs`, `urlbar.rs`, `page.rs`, `start.rs`, `settings.rs`, `widgets.rs`, `util.rs` | The parts of the chrome. |
| `i18n.rs` | English and Russian strings. |
| `tests/` | Headless tests through a real egui context with injected events (`tests/common` has the `Harness`). `contract.rs` covers what the app relies on: the page rect in every mode, input routing and the address-bar keyboard flow. `idle_repaint.rs` covers repaint scheduling: no continuous redraw while idle, ambient effects throttled to 20 fps, loading pulses at 30 fps or less. `examples/demo.rs` runs the chrome in a window (needs `eframe`, a dev dependency). |

## Invariants

- No dependency on Servo. Textures are passed in as `egui::TextureId`.
- Fields of `model.rs` types are added at the end. Renaming or removing breaks the app crates.
- Every user-visible string exists in both languages in `i18n.rs`.
- An idle UI must not repaint continuously. Anything animated asks for a repaint only while it
  animates. `tests/idle_repaint.rs` guards this; keep it passing.
- Text that can be long (titles, URLs) is truncated by the widget, not by the model.
- `Frame.dark` selects the skin; do not read the system theme inside the UI.

## Tests

Tests drive `Chrome::show` through the `Harness` in `tests/common` and check the returned
`Output`. Add a test for each new `Action` (what input produces it) and for every change to
`content_rect`, `content_hovered`, `ui_wants_keyboard` or `show_content`, since the app's input
routing depends on them.

## Do not

- Call into the engine, the file system or the network from here.
- Add `eframe` to the normal dependencies; it is for the demo and tests only.
- Hard-code colors outside `theme.rs`.
