# Release checklist

English · [Русский](release-checklist.ru.md)

The tests run in CI cover what a program can check (CONTRIBUTING.md, Tests). This list is what
they cannot: real input methods, screen readers, displays, installers and updates on real
systems. Before publishing a draft release (ADR 0009), a maintainer goes through it with the
draft's own artifacts, not a local build, and notes in the release what was not checked or
did not work.

Tick each item on at least one machine per platform: Windows 11 x64, macOS on Apple Silicon,
Linux (Ubuntu or Debian, under X11 and under Wayland). Windows on ARM, Intel Macs and other
desktops are welcome but not required.

## Before tagging

- [ ] CI is green on `main`, the non-blocking jobs included (Windows on ARM, the end-to-end
      tests on Linux and macOS, fuzzing); a red one is understood and written down
- [ ] `CHANGELOG.md`: the `[Unreleased]` section becomes the version's, with the date; the
      workspace version in `Cargo.toml` matches the tag
- [ ] `cargo run -p birchpad-release-tool -- crate-versions` passes: the crates that changed
      since the last release rose, the others kept their versions (the release workflow checks
      it again)
- [ ] `docs/ROADMAP.md` and `docs/ROADMAP.ru.md` mark what the release delivers

## Installers and the first start

- [ ] Windows MSI (stable versions): installs, the Start menu shortcut starts Birchpad with its
      icon, Explorer shows its name and version in the executable's details; installing over the
      previous version keeps the settings and the session; uninstalling leaves the user's data
- [ ] Windows per-user installer: installs without administrator rights, starts, and appears in
      Settings > Apps
- [ ] Portable ZIPs: unpacked anywhere, Birchpad keeps everything in its `data` folder (Help >
      About says portable) and runs beside an installed copy
- [ ] macOS disk image: Finder shows Birchpad.app and the Applications shortcut. Drag the app
      to Applications and eject the image. The app opens (use Privacy & Security > Open Anyway
      if prompted), has its icon in the Dock, and quitting from the Dock keeps the session
- [ ] macOS PKG: install it and start the app. With a newer signed update available, choose
      Automatic under Preferences > Updates and wait for the download. Restart and verify
      the installed version and that the session was restored. A copy from the disk image
      offers the download page.
- [ ] Linux: the binary starts from the ZIP on X11 and on Wayland; with the desktop file
      installed, the launcher shows the icon
- [ ] On macOS, double-click a text file or use Finder > Open With with Birchpad fully quit,
      then open a second file while it runs; both become tabs, with session restore on and off.
- [ ] Opening a file from Explorer, Finder or the file manager while Birchpad runs opens it in
      the running window

## Optional Birch Hub ([ADR 0091](adr/0091-optional-birch-hub.md))

- [ ] Keep each target disabled until its Hub release files and delivery path are verified.
      Check Windows x64 per-user Setup against the signed Registry catalog and verify the
      Russian and English download pages for macOS and Linux. Disabling a build flag
      takes a new build. Withdraw a bad installer with a newer signed catalog.
- [ ] On fresh and upgraded profiles check the first visible start, after the default editor
      question. Keep editing, decline, restart and verify no second offer or change to updates.
      Check tray restore, two instances, portable, MSI, elevated mode and disabled online features.
- [ ] Verify that the offer fetches neither the catalog nor Setup before consent.
      With installation statistics enabled, displaying the offer can send a `shown` event.
      Disable statistics and verify that the editor sends no offer events.
- [ ] Test cancellation, retry, rejection of expired or modified files, the separate
      launch confirmation and opening an installed Hub from Help.

## Updates

- [ ] After publishing the stable release, download `winget-manifests` from its Release workflow.
      Run `winget validate --manifest <version-directory>` and submit that directory under
      `manifests/s/SecurityTrip/Birchpad/` to `microsoft/winget-pkgs`. Once accepted, check
      `winget install --id SecurityTrip.Birchpad --exact` and, when an older MSI version is
      installed, `winget upgrade --id SecurityTrip.Birchpad --exact`.
- [ ] Help > Check for Updates finds the previous release up to date and offers the new one
      once it is published (stable and nightly channels)
- [ ] After publishing, the release is in the signed update manifest (`update-manifest.yml`),
      and an installed previous version with `updates.mode = "auto"` updates itself and starts
      again with its session
- [ ] With `updates.mode = "off"`, nothing goes to the network (Help > Check for Updates is
      disabled)
- [ ] The check posts to `api.birchpad.ru` and is answered with the same signed manifest as
      GitHub's; with `api.birchpad.ru` blocked it still finds the new release, from GitHub; with
      `updates.statistics = false` the body is `{}` and `install-id` is gone from `state.toml`
      ([ADR 0064](adr/0064-update-api-and-install-statistics.md))

## Input methods and keyboards

- [ ] Windows: Microsoft Japanese IME and Chinese Pinyin; macOS: Japanese and Chinese input;
      Linux: IBus and Fcitx 5. The composition shows at the caret with its underline, the
      candidate window opens next to it, Enter commits, Escape cancels, and Undo removes the
      committed text in one step
- [ ] Dead keys (US International: `'` then `e` gives `é`) and AltGr characters (German,
      Polish layouts) type their characters instead of running shortcuts
- [ ] With a Russian layout active, Ctrl+C, Ctrl+V, Ctrl+Z and Ctrl+F still work
- [ ] The menu bar from the keyboard: Alt or F10, Alt+letter, arrows into submenus

## Screen readers

- [ ] Windows Narrator and NVDA, macOS VoiceOver: what they read of the window title, the
      menus, the tabs, the text and the dialogs is noted in the release; a regression from the
      previous release blocks it

## Displays

- [ ] Turn off the tray icon. Maximize the main window, resize its side docks and expand
      nested folders. After closing and reopening, verify window, dock and tree state, then
      grab the Document Map frame in a long file and drag it without a jump.

- [ ] Windows at 100 %, 150 % and 200 % scaling, and a window moved between monitors of
      different scaling: text, margins, tabs and panels stay sharp and in proportion
- [ ] macOS on a Retina display and on a non-Retina external one; Linux with fractional scaling
      under Wayland
- [ ] Fonts: CJK text, emoji and combining marks render; the caret blinks and the selection
      shows in both views

## Workbench

- [ ] In a large Git worktree with an expanded subtree, create and delete files outside Birchpad
      and replace a directory with a file. After a refresh, unrelated subtrees stay expanded,
      the tree and Git badges match disk, and the editor still accepts input while polling.
- [ ] Open Function List and Document Map with two editor panes and a long CRLF document.
      Switch panes, drag the map while it scrolls, and hover across several rows without
      stopping. Search, bookmark and diagnostic markers jump to the right pane and location.
- [ ] Stage one change, edit the same file again, and roll back just the unstaged file or a
      changed editor fragment. Verify the index is untouched, cancellation works for a whole
      file, and Undo works for the editor action.
- [ ] Open a Git worktree as a folder. Check the labels for new, modified and conflicted
      files. Stage one file in Commits, commit locally, and confirm the rest remain unstaged.
- [ ] With no folder open, open Terminal from the left rail and toggle it twice. In Appearance,
      move a tool up, unpin one and restart; the order and pins persist.
- [ ] In Default, Dark, Birch, Forest and an imported theme, switch between Workbench and
      Classic while an unsaved Markdown file is open. Text, tab selection and stored theme
      settings stay unchanged; the preview controls do not cover the document.
- [ ] At narrow and wide sizes, open the left and right docks, split the editor both ways,
      and resize the terminal and search results. The window never traps the keyboard or
      hides essential controls; Post-It and Distraction Free still show only the document.
- [ ] In Workbench and Classic at default UI size, narrow the floating Find window from 810 to
      780 logical pixels on the Replace tab. The buttons stay beside the fields and the options
      keep their rows. Move the open window to a 1080 px wide portrait display at 150% scale.
      Resize it to fit, run a search with the buttons below the fields and move it back.
- [ ] Drag the Project, JSON Viewer and CSV Viewer dividers and check that the controls keep
      their order. With a saved CSV, leave about 80 px below the dock header. Check that the
      grid remains visible and scroll the toolbar to copy a selected cell.
- [ ] Open Preferences, Style Configurator, Shortcut Mapper, Plugins Admin, Quick Pick and
      Find (floating and docked). Test keyboard focus, Enter, Escape, scrolling, and returning
      to the editor. Open or save a file through the operating system's native picker.

## Development tools

- [ ] View > Terminal on each platform (ConPTY on Windows, a pty on macOS and Linux): the
      system's shell starts in the document's folder, colors and full-screen programs (`vim`,
      `htop` or `less`) draw, Ctrl+C interrupts, resizing the panel resizes the terminal, and
      `exit` offers a new shell with Enter ([ADR 0067](adr/0067-integrated-terminal.md))
- [ ] A language server (`rust-analyzer` or `clangd`) in Preferences > Language Servers:
      diagnostics underlined, completions in the list, hover, Go to Definition, Find References,
      Rename Symbol and Format Document; quitting Birchpad leaves no server process
      ([ADR 0065](adr/0065-language-server-client.md))
- [ ] A file in a Git repository: the Git margin marks added, modified and deleted lines, a
      commit made outside Birchpad clears them when the window comes back, and Blame Line shows
      the last commit ([ADR 0066](adr/0066-git-through-its-command-line.md))

## The rest of the desktop

- [ ] Files and a folder dragged from the file manager open as tabs and as Folder as Workspace
- [ ] Folder as Workspace: a folder with an open file in it renamed, dragged into another folder
      and moved to the recycle bin, where it can be restored from; the file's tab follows it
- [ ] The find panel opens in a window of its own over the main one, stays above it when the
      main window is clicked, can be moved onto another monitor, docks under the documents by
      its button and floats again; Enter, F3 and Escape work in it either way; closing the main
      window closes it too
- [ ] Copy and paste to and from other programs, in plain text with Windows and Unix line
      endings; Clipboard History lists what other programs copied
- [ ] A file changed by another program is reloaded or asked about when the window comes back
- [ ] A 100 MB file opens, scrolls and searches without freezing the window
- [ ] Windows and macOS: with Preferences > MISC > Minimize to system tray, minimizing the window
      takes it off the taskbar (out of the Dock) to an icon in the notification area (the menu
      bar), and a click on the icon brings it back; `-systemtray` starts it there
- [ ] On Windows, minimize to the tray and double-click a text file in Explorer. The same
      window comes to the front with the file selected and the tray icon disappears.
      With Close to tray enabled, maximize the window before closing it with ×. Use
      Open with > Birchpad on an already open file. The window must return maximized
      with that file selected and the tray icon gone.
