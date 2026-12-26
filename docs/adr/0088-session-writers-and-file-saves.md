# ADR 0088 · Session writers and file saves

Extends [ADR 0017](0017-sessions-and-backup.md), [ADR 0007](0007-encodings-and-saving.md)
and [ADR 0024](0024-find-in-files.md).

## Context

Independent instances can use one profile. A periodic write can still be in progress when
the window closes. Saving a document leaves the editor responsive, so the text visible when
the operation finishes may be newer than the text sent to disk.

## Decision

The first session writer holds an exclusive lock on `session.lock` in the data directory.
A concurrent instance uses a numbered directory under `sessions/` with a separate lock,
`session.toml` and `backup/`. Process exit releases the locks. The next primary instance
can adopt closed sessions while holding their locks. It copies the drafts and publishes
the combined session before retiring the source. A second unsaved copy of an already
listed path is recovered as an untitled document. Active slots stay independent.
A run with `-nosession` neither claims a slot nor restores drafts.

Each periodic operation owns an immutable snapshot. The final flush completes that operation
once, records its exact versions, and plans the final write from the current buffers. An
interactive close waits for outstanding backup I/O outside the foreground executor. If the
final write fails the window stays open. The operating system's forced shutdown callback
can only try to flush and report a failure to stderr. Each subsequent exit attempt checks
the current document versions again. Backup cleanup considers only files belonging to the
displaced fallback session, preserving copies still named by either retained manifest.

Local saves queue by buffer. A pending write also reserves its destination within the
workspace. A close after saving checks the version the user approved and whether any
changes are still unsaved. An explicit discard applies only to the version being confirmed.
File identity for existing paths comes from the filesystem. This lets replacement treat
links to one file as one target and prefer an open buffer over a second path on disk.

## Limits

The locks coordinate Birchpad sessions using the new layout. They cannot coordinate
older builds that ignore the locks or arbitrary external writers. Replacing in files is
atomic with respect to matching errors within a single file. If a later file fails,
earlier successful replacements remain in effect.
