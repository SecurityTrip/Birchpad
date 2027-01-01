# Privacy policy

English · [Русский](PRIVACY.ru.md)

Birchpad has no crash reporting or accounts. Your
local documents, sessions and backups stay on your computer. Sessions and backups are in
Birchpad's data folder (or, in portable mode, the `data` folder next to it). The large-file
viewer reads bounded ranges from the local source without making a temporary copy of the file.
[Install statistics](#install-statistics) cover update checks and the optional Hub offer.
You can turn them off with one setting.

## Network requests

Birchpad connects to the network for updates, project notifications, and the operations below.

- **Project notifications**: when enabled, `GET https://api.birchpad.ru/v1/announcements`
  runs approximately every 15 minutes while Birchpad is open and on a manual check. It
  sends a generic Birchpad User-Agent and, when available, a cache validator for the public feed.
  It does not send an installation ID, version, OS, locale, receipt, or request body.
  The connection exposes the usual network address. The inbox and read state remain on this
  device. Turn receiving off in **Preferences → Updates → Receive Birchpad notifications**,
  or with `network.online-features = false`. Update checks remain separately controlled.

- **Notification statistics**: on by default. Birchpad sends batches to
  `POST https://api.birchpad.ru/v1/announcements/events` when a notice enters the
  inbox, is shown in the center while unread, or its project link is clicked.
  Each entry contains only the notice ID, event type and a random per-event ID
  reused on retries; no installation ID, text, URL, or user ID. The connection
  exposes the usual network address. Disable sending in **Preferences → Updates →
  Send notification statistics**; unsent entries are discarded. Turning off
  notification reception or online features also stops sending. Debug notices
  are excluded. This is separate from install statistics.

- **Checking for updates**: once a day while Birchpad runs, and when you pick Help > Check for
  Updates, it asks Birchpad's update service for the update manifest:
  `POST https://api.birchpad.ru/v1/updates/check`, with the
  [install statistics](#install-statistics) in the request's body, or `{}` with them off. The
  service answers with the manifest as it is published on GitHub, which Birchpad checks
  against the keys built into it, as any manifest. When the service does not answer, or its
  answer does not check out, Birchpad downloads the manifest from GitHub instead,
  `https://github.com/SecurityTrip/Birchpad/releases/download/updates/birchpad-updates.json`,
  which is sent nothing. With the `updates.url` setting (an administrator's copy of the
  manifest) Birchpad downloads it from there alone, and sends no statistics. Each of these
  requests also says which version of Birchpad asks and on which operating system (the
  `User-Agent` header, such as `Birchpad/1.0.1 (windows)`), and nothing about your files.
- **Downloading updates**: with `updates.mode = "auto"` (the default), a copy installed with the
  per-user Windows installer downloads the package of a newer version, from the address the
  manifest lists (GitHub's release downloads).
- **Optional Birch Hub**. A local `hub-offer-1.0.0.shown` file prevents repeat
  automatic offers, which are restricted to stable 1.0.0. With installation statistics enabled, Birchpad reports the
  offer, its outcome and download or setup steps to
  `https://api.birchpad.ru/v2/products/birch-hub/conversion`. Each event includes
  a random ID for this offer, the source (automatic or Help), the event name,
  the editor version and platform. It contains no installation ID, file names,
  URLs from your workspace or error text. An offer does not fetch the catalog.
  On eligible Windows x64 builds, **Install Birch Hub** requests the signed catalog
  from `https://api.birchpad.ru/v2/catalog`, with an optional GitHub Releases fallback,
  then downloads Setup from GitHub. These requests send no `installId` or install
  statistics. The latest accepted checkpoint stays in `hub-install/catalog.checkpoint`
  to prevent rollback. Running Setup requires a second confirmation. The macOS and
  Linux download page opens in your browser only on request. Hub runs separately
  with its own update settings.
  For Windows Setup a temporary receipt in
  `%LOCALAPPDATA%\Birch\HubOffer\v1.json` lets Hub use the same offer ID for
  seven days. With Hub statistics enabled it can report opening the panel and
  launching the editor. This does not link the apps’ permanent installation IDs.
  The server counts each reported stage once per offer and keeps aggregated
  results after the measurement window. Turn off `updates.statistics` to disable
  offer reporting in Birchpad. Hub has a separate statistics switch.
- **Installing PlantUML**: when you click Install PlantUML in the preview of a PlantUML
  document (or View > Preview > Install PlantUML), Birchpad downloads PlantUML and the Java that
  runs it from a release of its repository on GitHub (`plantuml-*`), once. With
  `network.online-features = false` it does not.
- **The online list of plugins and dictionaries**: when you click Refresh List in Plugins
  Admin, or open Plugins > Spell Checker > Download Languages..., Birchpad reads the list from
  `https://raw.githubusercontent.com/SecurityTrip/Birchpad/main/packaging/catalog/catalog.json`
  (or the address in `network.catalog`); when you install a plugin or download a dictionary
  from it, Birchpad downloads that plugin's or dictionary's files from the addresses the list
  names, and checks them against it. With `network.online-features = false` it does neither.

**SFTP** connects only when you open or save a remote file. The server you select sees the
path and receives the contents you save; Birchpad sends neither to its own services.
The connection uses your OpenSSH configuration, not the updater proxy. If unsaved-session
backups are enabled, a copy of unsaved remote edits can be stored in the local session backup;
on restart, Birchpad does not reconnect automatically.

The HTTP requests above go through the proxy of Help > Set Updater Proxy... (`updates.proxy`) when one is set, else
through the one of `HTTPS_PROXY` or `ALL_PROXY` or, on Windows, the system's.

The Markdown preview loads no images from the web, and a link in it opens in your browser
only when you click it. PlantUML diagrams are drawn by PlantUML on your computer (yours, or the
one Birchpad installed), not by a server. Language servers (Preferences > Language Servers) are
programs you configure, which Birchpad starts on your computer and sends the text of your
documents of their language; Birchpad sends nothing about them anywhere else. Git
(Preferences > Git) is your own `git` program, which Birchpad asks for the last commit of your
files and the blame of a line; it never fetches, pulls or pushes.

GitHub serves the other files and, like any web server, sees the requests: the address of your
computer or network and the time. Its
[privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)
covers them.

## Install statistics

With `updates.statistics = true` (the default), an update check tells `api.birchpad.ru`:

| Field | What it is | Why |
|---|---|---|
| `installId` | A random id (a UUID, version 4) | To count copies of Birchpad, not checks |
| `version` | The version of Birchpad, such as `1.0.1` | To know which versions are in use, and when an old one can stop being tested |
| `channel` | `stable`, `beta` or `nightly` (`updates.channel`) | To know who gets which builds |
| `platform` | `windows-x64`, `windows-arm64`, `linux-x64`, `macos-arm64` or `macos-x64` | To know which builds are needed |
| `plantuml` | Which PlantUML the previews draw with: `component` (the one Birchpad installed), `custom` (another one) or `none` | To know whether PlantUML updates reach those who use it |
| `plantumlVersion` | The version of the PlantUML Birchpad installed, with `component` only | The same |

The `installId` is made by your copy of Birchpad at its first check with statistics on and kept
in `state.toml` in Birchpad's data folder. It is random: it is not derived from your computer,
your name, your account or anything else, and it names a copy of Birchpad, not a person (two
users of one computer, or a portable copy beside an installed one, have two ids). Nothing else
is sent: no file names, no settings, no documents.

The service keeps one row for each `installId`: the version it was first seen with and the
current version, the channel, the platform, the PlantUML and its version, and the times of the
first and the last check. It does not keep IP addresses, the `User-Agent` or a history of
checks.

Rows are kept for TODO(retention). To have the row of your copy deleted, write to
TODO(deletion-address) with its `installId` (`[updates] install-id` in `state.toml`).

With statistics off, the request's body is `{}`: the service then learns nothing a download of
the manifest from GitHub does not carry (the address and the `User-Agent`), and keeps nothing.
Turning them off also deletes the `installId` from `state.toml`; turning them on again makes a
new one, which nothing ties to the old.

## Turning it off

- `updates.statistics = false` (Preferences > Updates > Send install statistics) sends no
  statistics: update checks send `{}`.
- `updates.mode = "off"`, in Birchpad's settings, stops the requests for updates, and with them
  the statistics.
- `updates.mode = "notify"` checks and announces new versions, but downloads nothing.
- `network.online-features = false` disables SFTP, the Hub installation offer, installing
  PlantUML and the online list of plugins and dictionaries. With updates off as well,
  Birchpad makes no network requests. Opening a local Hub passes `--offline` in this mode.
  An already running Hub keeps its own mode.
- Administrators can set the same with the `UpdateStatistics` (0 turns the statistics off),
  `UpdateMode` and `OnlineFeatures` policies (the Windows registry), which users cannot
  override; with `UpdateUrl`, update checks go to the administrator's copy of the manifest and
  send no statistics.

A link you choose to open (Open Download Page in an update notice, or Birchpad's home page,
manual and forum in the Help menu) goes to your browser.
