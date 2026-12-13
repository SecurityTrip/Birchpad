# ADR 0084: Comparing files without opening editor tabs

## Context

The existing Compare commands are useful when the documents are already open in Birchpad.
Comparing several exported files is a different workflow: opening or copying each input
before comparing it is unnecessary, and highlighting an entire changed line does not
show which value changed.

## Decision

**Tools → Compare Files…** opens a dedicated, read-only view. Pick or drop local text
files into a shared list of up to 512 paths. Two panes are always present; a third can be
added when another input is available. Each pane has a searchable file selector. Any pane
can be closed when three are visible, without removing its file from the list.

Only the selected two or three files are read, off the UI thread, with explicit file-size
and row limits (4 MiB and 100,000 logical lines per file). A cancelled or superseded
comparison stops between bounded stages and its result is not shown. Align other panes against the leftmost file, with matching insertions
aligned inside the same gap where possible. Whole-line and inline highlighting use the same
alignment and switch without rereading the files. Navigation visits groups of changed rows.

This is text comparison, not an XML parser or a three-way merge. Read the files from
disk rather than substituting unsaved editor buffers; the existing Compare commands
remain the workflow for those buffers.

## Consequences

The application can compare local files with no dependencies on a workspace, network or
existing tabs. Switching panes reuses the same view. The window never saves inputs or
changes an existing editor comparison.

In 0.9.5 both entry points move under **Tools → Compare**. A tab's **Compare With…**
chooses another open buffer for live comparison, while the file tree's **Compare With…**
chooses another local path and fills the two read-only panes. The two modes and their
command IDs remain separate.
