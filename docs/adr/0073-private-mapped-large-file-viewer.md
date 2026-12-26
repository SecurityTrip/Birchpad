# ADR 0073: Large files as private, mapped snapshots

The snapshot and mapping decisions below are superseded by [ADR 0086](0086-on-demand-log-reads.md).

## Decision

Open and file drop route regular files over 2 GiB to the active pane as read-only
tabs. **File > Open Large File Read-Only…** forces this mode even for smaller files.
An existing tab takes precedence, including its unsaved edits. The tab uses the
editor for selection and copying on one bounded page. Its source is separate from
the writable path. There is no whole-file rope, line index, syntax analysis,
edit history, file watcher or session restore. Save All skips these tabs. Reopen
the file for a fresh snapshot. Invalid UTF-8 uses replacement characters in the display;
search matches original bytes and positions are byte offsets, not columns or line numbers.

On a background executor, copy the regular file with one 1 MiB buffer into an OS temporary
file. Skip zero-filled blocks when copying so a sparse-capable filesystem can store holes.
Opening can take time proportional to the source size and may require temporary disk space
proportional to nonzero data. The operating system manages its own file cache; a RAM-backed
temporary directory may consume RAM. A detected write or truncation during the copy refuses
the snapshot instead of showing an obviously partial result. This check is best effort; the
operation is not an atomic filesystem snapshot.

After copying, map only the selected preview or search window, never the whole file.
A preview maps approximately 4 KiB plus UTF-8 boundary bytes; a search maps at most
1 MiB plus query overlap, one window at a time. Searching is linear in the remaining
file size and doesn't accumulate results. Closing the last view requests cancellation
between reads or search windows and releases the snapshot when any outstanding operation exits.

## Mapping safety

A mapping directly into the user's file is unsound even if opened read-only, with
copy-on-write access, or after a metadata check; another process can still write or
truncate the underlying file. It is never mapped by Birchpad.

The private backing file is created by `tempfile::tempfile()`. Unix verifies link count
zero before copying any user bytes (some tempfile fallbacks ignore unlink errors).
On Windows the new temporary handle denies all sharing, and the OS deletes the file
on close. The application never gives away, clones, inherits, or mutates its completed
backing handle. The mapping is read-only and scoped to a method call while that handle
lives. This assumes ordinary OS/filesystem semantics and excludes an administrator,
debugger, or equivalent ability to alter the process or its non-inherited descriptors.
The narrow unsafe call requires a reviewer who agrees with this invariant.

Tests cover truncation and replacement of the original path after open, UTF-8 at a page
edge, literal matches spanning windows, cancellation, an invalid file type, and searching
past 2 GiB in a sparse file. No public API exposes a mapping slice or writable handle. In 0.9.5,
Windows mappings start with read-only protection and skip probing for writable and
executable rights, since a preview or search never promotes them.
