# ADR 0084: Comparing files without opening editor tabs

## Context

The existing Compare commands are useful when the documents are already open in Birchpad.
Comparing several exported files is a different workflow: opening or copying each input
before comparing it is unnecessary, and highlighting an entire changed XML line does not
show which value changed.

## Decision

**Tools → Compare Files…** opens a dedicated, read-only view. Select two to four local text
files or drop them into the view. A single pair occupies the two panes; with three or four
inputs, the other pairs are selectable without opening any extra editor tabs. Swapping the
sides and moving to the previous or next difference are view operations, not file edits.

Read and compare the selected pair off the UI thread, with explicit file-size and row limits.
Align changed lines, then highlight changed spans inside them. Keep unchanged context visible
and use distinct accents for the left and right sides. This is a text comparison, not an
XML parser or a three-way merge. Read the files from disk rather than substituting unsaved
editor buffers; the existing Compare commands remain the workflow for those buffers.

## Consequences

The application can compare local files with no dependencies on a workspace, network or
existing tabs. Comparing another pair reuses the same view. The window never saves input
files or changes an existing editor comparison.
