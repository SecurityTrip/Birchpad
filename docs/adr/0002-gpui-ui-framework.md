# ADR 0002: GPUI as the UI framework

- Status: accepted (after the Phase 0 spike)
- Date: 2026-10-01

## Context

The editor view needs proper text shaping (complex scripts, font fallback, emoji), IME support,
fast custom painting of only the visible lines, and enough widgets for the rest of the application
(menus, tabs, docks, trees, dialogs). Candidates were GPUI (Zed's framework), egui and
iced with cosmic-text.

## Decision

Use **GPUI through `gpui-kit`** (Longbridge), which bundles GPUI, `gpui-base` and
`gpui-component` (dock, tabs, tree, menus, inputs, dialogs). Birchpad draws the editor
with its own element on top of `birchpad-core`.

### Linux D-Bus dependencies (0.9.7)

[RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html) affects
zbus before 6.9.0. GPUI 0.3.0 pulls in zbus 5 through both ashpd 0.13 and the Unix
AccessKit adapter. Updating notify-rust alone leaves those paths in place.

Every UI crate selects the same GPUI Kit backend, including when built on its own.
Windows and macOS keep the upstream backend (`gpui-pre`). Linux uses `gpui-fast`
with X11 and Wayland. Its ashpd 0.14 file chooser, settings and URI portals share
zbus 6 with oo7, notify-rust 4.19 and the AccessKit adapter.

The root manifest has two temporary Cargo patches. Both consist of re-exports.

- `compat/accesskit-unix` exposes the AccessKit 0.25 adapter from
  [NexAccess](https://crates.io/crates/nexaccess-unix), a separately maintained fork
  of the Unix adapter and AT-SPI crates that uses zbus 6.
- `compat/gpui-platform-linux` redirects the Linux package in the upstream backend's
  dependency list to GPUI Fast. Cargo resolves that list for the shared lockfile even
  when only Windows and macOS select upstream GPUI. Linux must select Fast for
  **both** core and platform so the GPUI types match.

Remove the patches and restore Kit defaults together once upstream GPUI supports
ashpd 0.14 or later and the [Unix adapter](https://github.com/AccessKit/accesskit/issues/881)
and [AT-SPI](https://github.com/odilia-app/atspi/pull/404) support fixed zbus releases.
Run `cargo deny --locked check` and
`python3 -m unittest discover -s .github -p linux_desktop_test.py`. Check the
file chooser, notifications and screen reader focus on X11 and Wayland.

## Spike results (Windows 11, x64)

The spike (`crates/app`) renders the document with `uniform_list`, one custom element per visible
line, carets and selections as quads, and an `EntityInputHandler` for typing and IME.

- Builds cleanly on Windows with MSVC; no extra SDKs needed. Clean debug build of dependencies
  takes about 2 minutes.
- Cyrillic, CJK (via font fallback), accented Latin and color emoji render correctly in Consolas.
- Typing (including Cyrillic), Enter, selection with Shift+arrows across lines, undo/redo and
  paging work through `birchpad-core`.
- Release build, generated 1 000 000-line, 75 MB document: building the rope takes ~0.1 s, the
  window is up in ~1.4 s including generating the text, Ctrl+End to the last line responds in
  ~60 ms, typing at line 1 000 000 is immediate, working set ~150 MB.
- Debug build, 200 000 lines / 15 MB: opens in ~0.3 s, ~100 MB working set.

## Risks

- GPUI Fast and upstream GPUI may diverge. Test both through the same `gpui_kit`
  interface whenever the dependency changes.
- API churn: GPUI is pre-1.0. Keep the editor view's GPUI surface small and isolated.
- Unverified yet: Linux (Wayland/X11) and macOS builds, Windows on ARM, real IME composition
  (Japanese/Chinese), screen readers.

## Fallback

If GPUI becomes untenable, the text model is UI-independent; iced with cosmic-text is the next
candidate for the editor view.
