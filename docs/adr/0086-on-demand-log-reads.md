# ADR 0086: Read log tabs on demand

## Decision

Keep the protected workspace tab from ADR 0073. Supersede its snapshot and mapping
strategy. Waiting for EOF delays the first page and can require gigabytes of temporary
space. As with the CSV viewer (ADR 0085), refuse navigation across detected revisions.

Hold an open regular file identity (device and inode on Unix, volume and file index on
Windows), length and modification time. Reopen the path for independent reads. Compare
the open handle and current path against the retained revision before publishing a range.
Never map mutable files. Only the displayed fragment enters the selection editor.
Read up to 128 KiB plus scalar boundary context per viewport and up to 1 MiB plus
query overlap per search block. A viewport request preempts a search. Keep one active
request and only the latest pending request per tab. Closing or replacing work invalidates its deliveries.
A blocked OS read can delay cancellation until the read returns.

Offsets count source bytes including an initial UTF-8 BOM, which is hidden. Reject
UTF-16 BOMs. Decode invalid sequences as U+FFFD for display only. Exact matches use
original bytes. No legacy encoding detection, temporary copy or automatic following.

## Line navigation

After the first viewport, a separate background job reads 1 MiB at a time and
publishes at most one 8 MiB batch before waiting for the UI. Each 64 KiB block holds
16-bit line break offsets or a bitmap, whichever is smaller. Prefix counts support
binary search by line and direct lookup by byte. CRLF belongs to the block containing
LF, even across reads. A lone CR or LF also terminates a line. Lines start at one
and include a trailing empty line. Byte positions are 64-bit throughout the index.

Index growth updates coordinates without replacing the visible document. The editor
shows absolute gutter numbers and maps its scrollbar to the indexed prefix. A jump
past that prefix shows an unknown line number until indexing catches up. Horizontal
dragging within an exceptionally long row requests a fragment by source byte.
Unwrapped log views share the selection and clipboard behavior of the text editor.
Cancellation leaves the indexed prefix available. Refresh and close retire that
index and discard late work. File arguments over the editable limit use this same
tab instead of passing oversized files to the editable loader.

## Literal navigation

Ctrl+F focuses the tab's exact search input. Enter uses the workspace direction.
The two navigation commands start at the corresponding selection edge. Map display
positions through malformed UTF-8 chunks before searching. Scan original bytes in
either direction, with bounded overlap and a second, disjoint range for wrap.
The worker reads the matching fragment without waiting for the index. A changed
query retires its request. Recheck the revision before publishing a hit or miss
and select only in the originating view, without activating it.

## Find All in a log

Use the current-document worker queue, four queued batches, frame budget and
generation checks. Bypass the editable snapshot cache. A sequential cursor carries
the previous match end and line state across 1 MiB reads with bounded lookahead.
This preserves non-overlap even for a pattern such as `aba` in `ababa`. No worker
can outrun an earlier block. Deliver up to 512 rows at a time.

In a log result, the target and preview start are absolute source bytes. Line
numbers remain zero-based internally. The target can extend beyond the displayed
excerpt. Each search stores up to 16 MiB of contextual text, then shares the
literal across subsequent rows. Row metadata and visible highlights still scale
with the number of matching rows. A result jump requires both its group and its
log revision to remain live. Stop and removal retire the group. Refresh and
invalidation retire the revision. Reading another fragment leaves both intact.

### Line-local regular expressions

Log searches share the parsed line-local classification and compiled matcher
with document blocks. Require Match case, reject dot-all and classify before
reading search input. Carry split scalars and CRLF across 64 KiB reads. Reject
invalid UTF-8 and rows over 128 KiB (excluding the terminator) so each selected
match fits one viewer window. Keep at most one line of spans and 512 outgoing
rows per batch. Grouped rows target the first match. Regex excerpts have a
128-byte limit and use an ellipsis after the preview budget. Query errors
leave the source available. Previous and wrap scan forward from the start,
so reaching distant matches can take a full pass. Cancellation is cooperative
between matches and reads, including while the document queue is full.

## Consequences

These checks cannot provide an atomic snapshot. Writes after the last check, coarse or
preserved timestamps, delayed metadata updates and file identifier collisions can hide
changes. Recheck on the next request. On a detected change or read failure, clear the
page and search destination and disable navigation. Refresh explicitly reopens the same
path at the beginning in the same tab. Retry after the writer stops or access returns.
The CSV viewer and editable document loading are unchanged.

## Validation on Windows x64

To check the trade-off against the old preview, generate 3,145,728 ASCII rows
of 1,022 lowercase `x` bytes plus CRLF. Replace the first three bytes of every
1,024th row (one-based) with `HIT`. Expect 3,072 hits on distinct lines, the
last at byte 3,221,224,448, and zero for `MISS`. The trailing CRLF adds an
empty editor line. Check both directions from an early result, stop another
scan and close the tab beside unsaved work. Compare a stable real log against
an independent streaming count, keeping its data and images private.

On Windows 11 build 26300, Core Ultra 7 255H, 24 GiB RAM, SSD and Rust 1.100.0,
we compared the previous explicit snapshot preview with normal Open in
the development fork with log tabs. Normal Open previously rejected both files.
Each series used a fresh portable release process per observation, with one
first run and five repeats.
The OS cache was warm and log result caching was off. The table gives repeat
medians. Display times are upper bounds from confirming Open to seeing source
text or from sending input to seeing the gutter or tab change during indexing.

| Input | Preview display | Tab display | Wheel | Switch away | Additional private memory, preview / tab |
| --- | ---: | ---: | ---: | ---: | ---: |
| 3 GiB control | 2,941 ms | 251 ms | 27 ms | 25 ms | 12 / 25 MiB |
| 3,502,440,823-byte log | 3,443 ms | 262 ms | 24 ms | 24 ms | 13 / 40 MiB |

The tab traded higher peak private memory during browsing for earlier display
and no observed temporary copy. Peaks are sampled above each process's idle
workspace. The old preview used temporary space equal to the input size.
These observations apply to this machine and these line distributions. Dense
line indexes and accumulated search results can use more memory.
