# Roadmap: features for an everyday browser

Reference product: [Ardia](https://ardia.dev/docs) (Chromium, Arc-style sidebar). Friebrogz runs
Servo 0.9.0, so some Ardia features need engine work first; those are marked **engine**.

Current state: `docs/architecture.md`, settings in `crates/friebrogz-core/src/settings.rs`.

## 1. Tab layout and settings window

| Feature | What | Notes |
|---|---|---|
| Tab layout | `ui.tab_layout`: `sidebar` (today) or `top` (horizontal tab strip with the URL bar under it). Toggle in Settings › Tabs and `Mod+Shift+S`. | Workspaces and Essentials stay: in `top` mode workspaces are a switcher at the left of the strip, Essentials are icons before the tabs. |
| Sidebar position | `ui.sidebar_side`: left or right. | Resize handle and compact overlay mirror. |
| Auto-hide sidebar | Rename compact mode to "auto-hide sidebar", keep `Mod+Alt+C`. | Already exists. |
| URL bar placement | In `sidebar` mode: in the sidebar (today) or as a toolbar above the page. | |
| Settings sections | General, Tabs, Appearance, Privacy and security, Adblock, Extensions, Memory, Downloads, Shortcuts, About, plus a search field over all rows. | Today: General, Memory, Adblock, Extensions, Privacy, About. |
| Startup | Restore session / open start page / open a URL. "Ask before quitting with N tabs". | `restore_session` exists. |
| New tab | Opens the start page or a custom URL; new tab position (end / next to current). | |
| After closing a tab | Activate the previous tab / the one below / the most recent. | |
| Switch to existing tab | Typing a URL that is already open switches to it. | |
| Appearance | Theme (exists), accent colour, interface size, tab corner radius, effects on/off (exists), sidebar text size. | |
| Search | Custom search engines (name, URL with `%s`), keywords, suggestions on/off. | 5 fixed engines today. |
| Shortcuts | List all shortcuts, rebind, reset. | Fixed table in `shortcuts.rs` today. |

## 2. Everyday features

| Feature | Engine support | Notes |
|---|---|---|
| Bookmarks | none needed | Bookmark star in URL bar, folders, bookmarks in URL-bar suggestions, import/export HTML. |
| History page | none needed | `friebrogz://history` with search and delete; data exists (`history.json`). |
| Per-site zoom | `set_page_zoom` exists | Remember zoom per host. Today zoom is per tab and not saved. |
| Per-site permissions | prompt exists | Remember Allow/Deny per site, a panel in the URL bar and a list in settings. |
| Clear browsing data | partial | History, cookies, cache, site data, by time range. Only "Clear history" today. |
| Private window | **engine** check | Needs a separate, non-persisted storage profile per window in Servo. |
| Downloads | **engine** | Servo 0.9.0 has no download path: `<a download>` is a TODO (`htmlhyperlinkelementutils.rs:638-642`) and there is no delegate hook. Possible route: intercept `Content-Disposition: attachment` responses in our request interceptor and fetch them ourselves. |
| Find in page | **engine** | No find API on `WebView`. Possible route: a JS find (`TreeWalker` + highlight) injected via `evaluate_javascript`. |
| Print / PDF | **engine** | No print API in Servo 0.9.0. Screenshot to PNG is possible (`take_screenshot`). |
| Split view | **engine** check | All tabs share one offscreen context and only the active one is shown (`window.rs:38-39`). Two visible tabs need a second context and compositing two rects. |
| Picture in picture | **engine** | Out of v1 scope (`CONTRACT.md`). |
| Reader mode | none needed | Readability-style extraction in JS, rendered as a local page. |
| Passwords and autofill | none needed (UI), OS keychain | Large; after bookmarks and downloads. |
| Import from Chrome/Firefox | none needed | Bookmarks and history first, passwords later. |
| Sync | none needed | Ardia-style: encrypted folder, no server. Last. |
| Devtools | **engine** | Servo has a devtools server for Firefox's devtools; not wired in. |

## 3. Tab features

| Feature | Notes |
|---|---|
| Tab search | `Mod+Shift+A`: search open tabs in all workspaces. |
| Tab folders/groups | Collapsible, coloured, inside a workspace. |
| Close duplicates, sort, "clear unpinned" button | |
| Auto-close unused tabs after N days | Unloading exists; this closes them into a "recently closed" list. |
| Reopen closed tab | `Mod+Shift+T`, list of recently closed tabs. |
| Multi-select tabs | Shift/Ctrl-click, then move/close/pin together. |
| Rename tab, custom icon | |
| Media in the sidebar | Play/pause and mute for the tab playing sound (media session events exist). |

## Order

1. Tab layout (sidebar/top, left/right) and the settings window with sections and search.
2. Bookmarks, history page, reopen closed tab, tab search.
3. Per-site zoom and permissions, clear browsing data, custom search engines.
4. Downloads and find in page (engine workarounds).
5. Split view, reader mode, import.
6. Passwords, sync, private windows.
