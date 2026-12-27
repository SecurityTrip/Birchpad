# ADR 0090: macOS file-open events

Finder, Open With and `open -a Birchpad file.txt` send LaunchServices document-open events,
not executable arguments. The bundle already declares the supported document types. A
registration on GPUI's Application before `run()` collects these events even if the
asynchronously created workspace is not ready yet.

Convert each batch of local absolute `file:` URLs using the standard URL parser in
`birchpad-cli`. Percent-encoded names are decoded exactly once, and are not interpreted as
command-line options. Ignore unsupported URLs, remote authorities and empty batches.

Use the same ordered channel and workspace command-line file-opening path as single-instance
IPC. Consume it only after the main window, session and panels are ready. The same window
handles later batches, including reactivating an already open tab; the event does not reset
session preferences or change CLI flags. Windows and Linux keep their existing IPC behavior.

The CLI tests cover encoded names, multiple files and rejected URLs. The macOS end-to-end
fixture uses an isolated application bundle and the native `open -a` entry point, without
changing Finder's default associations. The packaged-app release checklist includes both
cold and warm launches.
