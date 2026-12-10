# ADR 0085: Browsing disk-backed CSV exports

## Context

The live CSV panel follows editor changes and intentionally limits the amount it parses.
Loading a database export into the editor and building an in-memory table is not suitable
for files that are several gigabytes on disk or contain very large cells.

## Decision

**Plugins → Open Large CSV…** opens a saved file directly in a separate read-only viewer.
The live CSV panel can also open its saved source there, without substituting unsaved edits.
The streamed viewer initially scans the file off the UI thread, reports progress, and can
cancel. It indexes logical records, not newline counts. Quoted newlines and escaped quotes
are therefore retained, and indexes work with ragged rows. The input is UTF-8 (a BOM is
accepted); the user can choose comma, semicolon or tab instead of the detected separator.

The reader retains at most 65,536 sparse byte offsets and compacts them as needed. Subsequent
navigation reads a bounded tile of at most 64 rows and 32 columns instead of materializing
every row and column. The viewer scrolls through a page, supports row jumps and further
pages, and clamps previews without growing row height. Closing the window or replacing
an operation cancels stale work. Normal file replacement or modification invalidates the
index, so it cannot silently combine offsets from different revisions.

The detail panel reads one cell in fragments. JSON objects and arrays can be presented
as a formatted preview; incomplete previews are labeled and invalid JSON falls back to
plain text. Copying a source fragment and exporting the whole decoded value are separate
from formatting. Full export streams into a temporary file next to the destination and
does not overwrite an existing file or the source.

## Verification

The model tests exercise a sparse file larger than 2 GiB and jump to a later record,
a 2.4 MB JSON value, quoted CRLF, escaped quotes, cancellation and source changes.
The same sparse fixture can be opened through the GUI test by setting
`BIRCHPAD_TEST_SPARSE_CSV=1` on Unix. This proves the bounded path on a synthetic fixture,
not typical disk throughput.
