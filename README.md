# Birchpad

<img src="packaging/icons/birchpad.svg" alt="" width="96" align="right">

English · [Русский](README.ru.md)

A fast, extensible, cross-platform text editor in the spirit of Notepad++, written in Rust.

> **Version 1.0.1.** A Notepad++-like editor: tabs and split views, encodings, syntax
> highlighting for 50 languages with folding, multi-cursor and column editing, bookmarks,
> sessions that keep unsaved work, Find in Files, macros, themes, an interface in English,
> German, Spanish, French, Russian and Korean, plugins as WebAssembly components and scripts in Rhai, with Compare, JSON and XML
> tools, a hex view, Markdown and PlantUML previews and spell checking built in, and, for code,
> language servers, Git's changes in the margin and a terminal. Full parity
> with Notepad++ comes next. Expect rough edges. See the [roadmap](docs/ROADMAP.md) and the
> [changelog](CHANGELOG.md).

## What is new in 1.0.1

- **Preferences → Appearance → UI zoom (%)** scales the interface from 80% to 150%
  independently of editor text zoom and system display scaling.
- **Preferences → Toolbar → Customize Toolbar** adds, removes, reorders and previews
  buttons and separators; the toolbar scrolls horizontally when space is limited.
- Find/Replace and tool panels keep controls in a more predictable order when resized.

## Birch Hub (1.0.0)

- Open an installed [Birch Hub](https://github.com/SecurityTrip/birch-hub/releases/latest)
  from **Help → Birch Hub**. The automatic installation offer was limited to stable 1.0.0.
- The editor still updates independently. You can turn off reporting for the Hub offer in
  [installation statistics settings](PRIVACY.md).

## Everyday file tools (0.9.4)

In 0.9.5, both comparison modes are under **Tools → Compare**.

- **Tools → Compare → Compare Tabs…** compares the current editor tab with another open
  tab and follows edits. Use **Compare With…** from the tab or a file in the tree to start
  from that source.
- **Tools → Compare → Compare Files…** compares local text files in two or three read-only panes,
  with a searchable file list and whole-line or inline differences.
- **Tools → JSON to YAML / YAML to JSON** converts the active document locally and opens
  the result in a new editable tab.
- The CSV Viewer adds a scrollable table and resizable columns. **Plugins → Open Large
  CSV…** opens saved UTF-8 exports without loading them into the editor; cell details can
  format JSON and export the original value. **View → Show Symbol** can toggle CSV/TSV
  column shading in the editor.

## Notification center (0.9.3)

Open **Help → Birchpad Notifications** to see new notices and saved history, mark
them read by opening the center, or check now. It works independently of update checks. Stop receiving
new notices in **Preferences → Updates → Receive Birchpad notifications**.
See the [privacy policy](PRIVACY.md#network-requests) for what the request sends.

## Goals

- **Feature parity with Notepad++ first**: tabs and split views, multi-cursor and column
  editing, syntax highlighting and folding, powerful find/replace and find-in-files,
  macros, sessions that never lose unsaved work, user-defined languages and themes.
- **Then go further**: LSP, command palette, Git integration, built-in terminal, huge-file mode,
  plugins in any language via WebAssembly.
- **Native and fast**: GPU-rendered UI, no browser engine, instant startup.
- **Cross-platform**: Windows, Linux and macOS from day one.
- **Enterprise-ready**: per-machine MSI, Group Policy / Intune templates, update channels that
  administrators control, and a guaranteed zero-network mode.

## Why "Birchpad"?

Before paper became common in medieval Novgorod, people wrote everyday notes, letters and
school exercises on strips of birch bark. Those birch-bark documents were the notepads of
their time, and Birchpad is named after them.

## Installing

Downloads are on the [releases page](https://github.com/SecurityTrip/Birchpad/releases):

| File | For |
|---|---|
| `birchpad-<version>-windows-x64-setup.exe`, `…-windows-arm64-setup.exe` | Windows, installed for the current user without administrator rights; updates itself |
| `birchpad-<version>-windows-x64.msi` | Windows, installed per machine by administrators, who also update it |
| `birchpad-<version>-windows-x64.zip`, `…-windows-arm64.zip` | Windows, portable: unzip and run |
| `birchpad-<version>-macos.dmg` | macOS 10.15.7 or later, Apple silicon and Intel. Open the image and drag Birchpad.app to Applications. |
| `birchpad-<version>-macos.pkg` | macOS on Apple silicon and Intel, with automatic updates. The installer is not signed with Developer ID yet. |
| `birchpad-<version>-linux-x64.zip` | Linux x64, portable |

On Linux, to see Birchpad in the applications menu, put `birchpad` on your `PATH` and copy
`io.github.securitytrip.birchpad.desktop` to `~/.local/share/applications/` and
`io.github.securitytrip.birchpad.png` to `~/.local/share/icons/hicolor/512x512/apps/`.

Windows releases are not signed yet (see the [code signing policy](#code-signing-policy)), so
Windows SmartScreen asks before the first start ("More info", "Run anyway"). Until the app is
notarized, macOS may block the first launch. On newer macOS, use [Open Anyway in Privacy &
Security](https://support.apple.com/en-us/102445) after trying to open the app. Each release
lists SHA-256 checksums and carries GitHub build provenance (`gh attestation verify <file>
--repo SecurityTrip/Birchpad`).

On Windows, the installer and the MSI add "Edit with Birchpad" to the Explorer's context menu
of files (the MSI's `ExplorerMenu` feature can be left out: `ADDLOCAL=Main`); Preferences > Files
adds it for a portable copy, or takes it away. At its first start Birchpad offers to open text
files (Settings > Make Birchpad the Default Editor does it later): on Windows you then choose it
in Default apps, which programs may not do themselves; on macOS, use Finder's Get Info > Open
with > Change All.

To uninstall, use Installed apps in Windows Settings for the installer and the MSI, or delete the
folder of a portable copy.

Nightly builds of the next version's branch are published as
pre-releases; set `updates.channel = "nightly"` to get them as updates.

### Optional Birch Hub installation

Only stable Birchpad 1.0.0 automatically offered Hub on eligible Windows x64 per-user
installations. Starting with 1.0.1, open Hub manually from Help.

When Setup is offered, choose **Install Birch Hub** to download it. Birchpad checks the signed
catalog, file size and SHA-256. Choose **Run installer** to start Setup.
On macOS and Linux, [download Hub separately](https://github.com/SecurityTrip/birch-hub/releases/latest).
See [ADR 0091](docs/adr/0091-optional-birch-hub.md).

## Large and remote files (0.9.0)

- Open or drop a file larger than 2 GiB to read it in a read-only tab. For a smaller file,
  choose **File > Open Large File Read-Only…**. An already open file keeps its edits.
  Select and copy visible text, jump to a byte offset or search for exact UTF-8 text.
  **Ctrl+F** focuses the log's case-sensitive search field. Use **F3** or
  **Shift+F3** to select the next or previous match, even during indexing.
  **Wrap around** continues at the opposite end. A displayed replacement
  character matches only if the file contains its actual UTF-8 bytes.
  Choose **Find All** to see matches as the scan runs. Double-click a row
  or use F4 and Shift+F4 to select its match in the log. **Stop** keeps partial
  counts but disables jumps from that group. Long excerpts are clipped. After
  16 MiB of preview text per search, rows show just the search term.
  Select **Regular expression** for case-sensitive, nonempty matches within a line.
  For example, `RNTI=0x[0-9A-Fa-f]{4}.*\bDRX\b` can span multiple reads.
  Anchors, lookaround, backreferences, inline flags and patterns that can cross
  lines are unsupported. Invalid UTF-8 or a line over 128 KiB stops the regex scan.
  Regex rows show up to 128 bytes from the match, then an ellipsis once the
  16 MiB preview budget runs out. Navigation still selects the full match.
  **Find All in All Opened Documents** skips log tabs and reports how many
  it skipped. Use **Find All** in a log to search the entire source.
  **Find in Files** can navigate matches up to 128 KiB in an open UTF-8 log.
  Repeat the search after opening or refreshing a log. A selection beyond
  the indexed lines prints without line numbers.
  You can print selected text. Whole-file printing and HTML export are unavailable
  for log tabs. Save All skips this tab. Text loads on demand without a temporary copy.
  While lines are indexed, **Ctrl+G** jumps within the indexed prefix. Cancel stops
  indexing and Refresh starts it again. Once complete, use the wheel, scrollbars,
  Page Up/Down or Ctrl+Home/End to browse the file. Long lines scroll horizontally
  in bounded fragments. A final line break adds an empty line.
  An initial UTF-8 BOM is hidden. Invalid sequences appear as � and UTF-16 is refused.
  Offsets include the BOM. A detected change stops navigation. Choose **Refresh**
  to read the file again from the start, including after it grows. Changes may go
  unnoticed if file metadata stays the same.
- **File > Open via SFTP…** opens an existing file or folder from
  `sftp://[user@]host/absolute/path`. Install OpenSSH and configure keys and a trusted host
  first. Save writes to the remote file; Save As makes a local copy. Remote text files are
  limited to 32 MiB. See [save and recovery limits](docs/adr/0074-remote-editing-over-sftp.md).

## Workbench layout

Workbench keeps the editor and its preview in one frame, with separate spaces for panels and
bottom tools. Turn off **Workbench layout** in **Preferences > Appearance** to use the classic
layout. Choose **Birch** or **Forest** in **Settings > Theme** for the website palettes; they are
optional, and the layout works with existing themes.

In **Preferences > Appearance**, set **UI zoom (%)** to any whole number from 80 to 150.
For example, enter 90 to make the controls smaller or 100 to restore their original size.
The change applies immediately in both layouts and leaves editor text and system scaling alone.

Use the left tool rail to open panels and its gear to change their order or pins.
Folder as Workspace shows Git status. **Commits** stages and unstages selected files
and makes local commits; rollback uses the index and preserves staged changes.

## Preview font (0.9.1)

**Preferences > Preview** sets the font family and base size for Markdown prose and default
PlantUML labels, without changing the editor. Leave the family empty or set the size to 0
to keep the original default; custom sizes are 4–72.

## Document Map and workspace (0.9.2)

The Document Map sits beside the active editor. Hover for a live preview, or click a
marker to jump to a search match, bookmark or language-server diagnostic. The map width
is configurable. Birchpad also remembers the window size and maximized state, dock
widths and expanded folders in the workspace.

## Code signing policy

Windows releases are not signed yet. The release workflow is ready to sign the Windows
executable, the per-user installers and the MSI of each release (not nightly builds) through
SignPath, and stays switched off until Birchpad has a code signing certificate; see
[ADR 0021](docs/adr/0021-authenticode-signing-with-signpath.md). Until then, each release's
SHA-256 checksums and GitHub build provenance show that a download is what the release workflow
built from this repository's source on GitHub-hosted runners.

Privacy policy: Birchpad checks for updates and project notices, both of which can be
turned off. It also connects when you ask it to install PlantUML,
plugins and dictionaries, or to open and save files over SFTP on a server you choose. Update checks send install statistics (a random id of the copy, its
version, channel, platform and PlantUML) unless `updates.statistics = false`; see
[PRIVACY.md](PRIVACY.md).

## Building

Birchpad needs the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml)
(rustup installs it automatically).

```bash
cargo run -p birchpad
```

```bash
cargo nextest run --workspace
```

or `cargo test --workspace`, more slowly; [CONTRIBUTING.md](CONTRIBUTING.md#development) has the
checks CI runs.

## Command line

Birchpad takes Notepad++'s options (Help > Command Line Arguments... lists them):

```text
birchpad [-n<line>] [-c<column>] [-p<position>] [-l<language>] [-udl="name"] [-ro]
         [-fullReadOnly] [-fullReadOnlySavingForbidden] [-monitor] [-r] [-multiInst] [-nosession] [-openSession] [-openFoldersAsWorkspace]
         [-notabbar] [-alwaysOnTop] [-systemtray] [-x<left>] [-y<top>] [-titleAdd="text"]
         [-settingsDir="folder"] [-loadingTime] [-quickPrint] [-qt="text"] [-qf="file"]
         [-qSpeed<1-3>] [-noPlugin] [-pluginMessage="text"] [-L<code>]
         [-notepadStyleCmdline] [-z <argument>] [--help] [FILE]...
```

A second launch opens its files as tabs in the running window and exits; `-multiInst` starts a
separate instance instead, as do every launch, or a launch with `-openSession`, when
Preferences > Multi-Instance says so (`instances.mode = "multi"` or `"session"`). `-l` takes
Notepad++'s language names (`-lcpp`, `-lpython`, `-lnormal`), `-openSession` opens the files as
sessions. File names with `*` and `?` open every file they match, in the folders below too with
`-r`. `-quickPrint` prints the files on the default printer and quits; `-qt` and `-qf` type a
text into a new document. The options of the window (`-notabbar`, `-alwaysOnTop`, `-x`, `-y`,
`-titleAdd`, `-settingsDir`, ...) apply when Birchpad starts. `-systemtray` starts in the
system tray on Windows and macOS, and minimized on Linux, which has no tray icon yet;
`-pluginMessage` hands its text to the plugins that ask for it;
`-qn` (Notepad++'s own easter eggs) is accepted and does nothing. `-L` (the one option whose case
counts) shows the interface in a language this time (`-Lde`, `-Lru`). To stand in for Windows
Notepad, `-notepadStyleCmdline -z` skips Notepad's path and reads the rest as one file name with
spaces.

## Portable mode and the network

Put a file named `birchpad-portable.txt` next to the executable (the Windows and Linux ZIPs come
with it) and Birchpad keeps its settings and data in a `data` folder next to it. Administrator
policies of the machine still apply.

On its own, Birchpad uses the network only to check for updates: once a day, and when you pick
Help > Check for Updates. It reads a manifest signed with the project's key and refuses any
other, from Birchpad's update service (`api.birchpad.ru`) or, when that fails, from GitHub; the
request carries the install statistics, or nothing with `updates.statistics = false`
([ADR 0064](docs/adr/0064-update-api-and-install-statistics.md)); installed
copies (the Windows installer) update themselves when Birchpad restarts, other copies show where
to download the new version. With `updates.mode = "off"` (a setting or an administrator policy)
Birchpad makes no update requests; `"notify"` announces new versions without downloading them.
PlantUML, plugins from the online list and dictionaries are downloaded only when you ask, and
not with `network.online-features = false`. See [ADR 0020](docs/adr/0020-signed-updates-and-nightly-builds.md) and the
[privacy policy](PRIVACY.md).

## Repository layout

| Path | Contents |
|---|---|
| `crates/core` | Text model: rope buffer, selections, change sets, transactions, undo history, search. No UI. |
| `crates/config` | Layered settings: defaults, machine defaults, user settings, administrator policies; sessions. |
| `crates/i18n` | The interface languages: YAML locales, texts by key, plural forms, the language in use. No UI. |
| `crates/commands` | Command catalog, keymaps, the menu model, macros and Run commands, as data. No UI. |
| `crates/io` | Encoding detection and conversion, reading and safely saving files, searching them (Find in Files). No UI. |
| `crates/view` | Layout of a document view in cells: tab stops, word wrap, visual rows, right-to-left text. No UI. |
| `crates/syntax` | Languages and syntax trees: detection, tree-sitter parsing, highlighting, folding. No UI. |
| `crates/cli` | Notepad++-compatible command line and the single-instance hand-off. No UI. |
| `crates/git` | Git through its command line: a file's text in HEAD, a line's blame, the changes of lines. No UI. |
| `crates/lsp` | Language server client: the protocol, the server process, positions and URIs, the servers' answers as plain values. No UI. |
| `crates/terminal` | The terminal: a shell on a pseudo-terminal, the emulator, keys as bytes, the screen with its colors (on `alacritty_terminal`). No UI. |
| `crates/tools` | Built-in tools: JSON and XML formatting, XPath and schemas, hex dumps, comparing texts, spell checking, date formats, HTML export. No UI. |
| `crates/plugin` | Plugins as WebAssembly components (`wit/birchpad.wit`), Rhai scripts, the plugin manager. No UI. |
| `crates/update` | Updates: the signed update manifest, channels, versions, installing (Velopack on Windows and macOS); the online catalog. No UI. |
| `crates/release-tool` | `birchpad-release`: signing keys and the update manifest, for the release workflows. |
| `crates/diagrams` | PlantUML diagrams for the preview: PlantUML run and kept running, its mistakes by line, the files it includes, SVG drawn as pixels. No UI. |
| `crates/preferences` | What Preferences lists: the settings by section, how each is edited, their values as text. No UI. |
| `crates/ui` | What the window's parts share: the command registry, the settings and state of the application, dialog buttons, messages to the user, the dialogs that choose files. |
| `crates/widgets` | What the window's parts draw alike: the active theme, bars, the rows of lists, the text of errors. |
| `crates/buffer` | The buffer: one open document, its file, its syntax and its marks, shared by the views that show it. No window. |
| `crates/editor` | The editor: the editor view, a document's text drawn and edited in GPUI. |
| `crates/menu-bar` | The menu bar drawn in the window on Windows and Linux, with Windows' keyboard access. |
| `crates/quick-pick` | The list to pick from by typing that the command palette and Go to File show. |
| `crates/search-results` | The search results panel of Find All and Find in Files. |
| `crates/find-bar` | The find panel: its tabs, fields, search modes and options. |
| `crates/hex-editor` | The hex editor: a document's bytes shown and edited in place of its text. |
| `crates/language-servers` | Language servers kept in step with the open documents, their diagnostics and completions. |
| `crates/panels` | The side panels of the documents: Document List, Function List, Document Map, the JSON viewer, Clipboard History, the Character Panel. |
| `crates/spell-check` | The spell checker: misspelled words underlined, suggestions, the user's own words. |
| `crates/terminal-panel` | The terminal panel: the shell drawn under the documents, its keys and colors. |
| `crates/tray` | Minimizing to the system tray, with each platform's own calls (Windows, macOS). |
| `crates/print-dialog` | Printing through Windows' print dialog and GDI. |
| `crates/app` | The desktop application: the workspace, panes, the preview, the panels of the window's files and plugins, dialogs and menus. See ADRs 0041, 0058 and 0069 for the layout. |
| `packaging/` | Release packaging: per-machine MSI, macOS app bundle, portable-mode marker, update signing setup, the online catalog. |
| `docs/` | Roadmap, architecture decision records, and [writing plugins and scripts](docs/plugins.md). |

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## Relationship to Notepad++

Birchpad is an independent project, not affiliated with or endorsed by Notepad++ or its
authors. It is a clean-room reimplementation: it contains no code from Notepad++, Scintilla or
Notepad++'s plugins, and is written from Notepad++'s user manual, its behavior as a user sees it
and its file formats, never from its source ([the rules](CONTRIBUTING.md#clean-room)). Birchpad
reads Notepad++'s themes, sessions, user-defined languages and other files from the user's own
copy so that they carry over, but does not ship them. "Notepad++" is named only to describe
that compatibility.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.

Birchpad is an independent project and is not affiliated with Notepad++.
