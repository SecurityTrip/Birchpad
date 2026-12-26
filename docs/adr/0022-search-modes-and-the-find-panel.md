# ADR 0022: Search modes and the find panel

- Status: accepted
- Date: 2026-10-06

## Context

Phase 1 had a simple find panel: literal text, Find Next and Previous, Replace and Replace
All. Notepad++'s Find dialog has three search modes (Normal, Extended, Regular expression),
options (match case, whole word, wrap around, backward, in selection, `.` matches newline), and
tabs: Find, Replace, Find in Files and Mark. Phase 3 brings Birchpad to that.

## Decision

### The search engine (`birchpad_core::search`)

- **Normal** stays as it was: literal text matched on the rope's chunks, case folding, whole
  words.
- **Extended** turns Notepad++'s escapes into literal text before searching: `\n`, `\r`, `\t`,
  `\0`, `\\`, and characters by code (`\xHH`, `\uHHHH`, `\oNNN`, `\dNNN`, `\bNNNNNNNN`). The
  replacement reads the same escapes.
- **Regular expressions** use `fancy-regex`: Perl syntax with back-references and look-around,
  which the `regex` crate lacks; it hands the parts without them to `regex`, so plain patterns
  stay linear. As in Notepad++, `^` and `$` match at every line, with any line ending (CRLF
  mode), and `.` matches line breaks only with the option. Matching runs on one copy of the text
  per operation (a few milliseconds for 10 MB): look-behind and anchors then see the whole
  text, also when only a selection is searched. A backtracking limit stops runaway patterns,
  and the error is reported, not taken for "no match".
- **Empty matches** work as in Notepad++: replacing `^` with `// ` comments out every line,
  and Find Next steps over an empty match at the caret instead of finding it forever.
- **Replacements** of regular expressions expand `$1`, `\1`, `${name}`, `$&` and `$$`, and
  change case with `\U`, `\L`, `\E`, `\u` and `\l` (Boost's syntax, which Notepad++ uses).
  Replace All builds all its edits in one pass and applies them as one undo step.

### The find panel

- **A panel, not a dialog.** It stays at the bottom of the window, above the status bar, with
  the tabs Find, Replace and Mark (and Find in Files, [ADR 0024](0024-find-in-files.md)). Notepad++'s
  dialog is modeless and floats over the text; a docked panel never covers it, and GPUI dialogs
  are modal.
- **Find:** Find Next and Previous (F3, Shift+F3), Count. **Replace:** Replace, Replace All,
  Replace All in All Opened Documents (one undo step per document; read-only documents are left
  and counted). **Mark:** Mark All, with Bookmark line and Purge for each search; Clear All
  Marks; Copy Marked Text (one marked text per line, like Copy Styled Text).
- **Options:** match whole word (not for regular expressions, as in Notepad++), match case,
  wrap around, backward, in selection (Count, Replace All and Mark All), the search mode, and
  `.` matches newline. Opening the panel with a selection on one line puts it in Find what;
  with a selection over several lines, In selection is turned on instead.
- **Marks** are a layer of the document's decorations, like token styles: every view of the
  document shows them, edits move them, and they are drawn in Notepad++'s "Find Mark Style",
  a translucent red.
- **Select and Find Next / Previous** (Ctrl+F3, Ctrl+Shift+F3) search for the selection or the
  word at the caret. **Mark...** is Ctrl+M on Windows and Linux (macOS uses Cmd+M to minimize).

### The search results panel

- **Find All in Current Document** (in the selection with In selection) and **in All Opened
  Documents** list their matches in a panel under the documents, with a splitter, as
  Notepad++'s Search results window does: `Search "foo" (5 hits in 2 files of 3 searched)`, each
  document with its count, and one row per line with its matches highlighted. The active
  document comes first.
- **Find All in Current Document** takes a snapshot of the open buffer, including unsaved
  edits, with the selected byte range and search options at submission. A background task
  walks the same matches in order. A regular expression sees the entire snapshot even when
  the search is limited to a selection. The first hit can be opened immediately. Later hits
  on the same line extend the row already shown.
- For full documents of at least 1 MiB, Find All can search complete lines in parallel.
  Blocks target 32 KiB first and 1 MiB thereafter, ending at a line break or EOF.
  Each block stops after at most 512 lines. A shared pool uses up to eight workers.
  Each search limits outstanding input to 8 MiB and holds one reply per worker,
  at most 4,096 queued rows before delivery to the bounded UI channel. Workers group
  matches as they scan, checking cancellation between matches. Replies are read
  in order, including blocks without hits.
  The original matcher handles selections, whole-word literals, very long lines,
  the one-row-per-match setting (also excluded from caching), and
  patterns that may be empty, span lines or depend on document context. The regex
  syntax tree only determines eligibility. Matching uses the validated expression.
  ASCII folding is used only when both the folded literal and the block are ASCII.
- A window can reuse one completed search of at least 1 MiB, up to 8,192 rows and
  an estimated 8 MiB. The buffer, revision, range and query must all agree.
  This copy is independent of panel history. Editing, reloading or closing the last
  view invalidates it. A cancelled or failed search never supplies a cache entry.
- The results panel shows a running count and **Stop**. Stopping keeps the rows already
  displayed. A new search, editing or closing the source document, or removing the search
  invalidates outstanding batches. Hiding the panel or switching tabs leaves the search
  running. A matcher call already in progress may return after cancellation. Only the latest
  pending request waits for the worker, and cancelled work cannot update a newer search.
- Batches enter the list ahead of older searches without changing the selected or top
  visible row. Wrapped scrolling uses height estimates for incoming rows, including
  when the search is stopped. Purge for Every Search applies once, when the search starts.
- Searches stack, the newest on top. Clear also discards results and progress from
  requests submitted before the click, including pending References and Find in Files
  listings. Clicking a search or a document folds it.
  Drag the vertical scrollbar to move through results. With Wrap Long Lines off, the
  horizontal scrollbar reaches the rest of a wide preview. Turning wrapping on returns
  to the left edge. The toolbar stays fixed above both virtual lists.
  A preview shows up to 16 KiB on UTF-8 boundaries. When the first match starts beyond
  that limit, the excerpt begins about 4 KiB before it. Copy and Find in These Search
  Results use the preview. Matches outside it count but have no visible highlight.
  Navigation keeps the source byte offset even when the preview starts mid-line.
  In per-match mode, Find All in Current Document creates a row from each source
  range before clipping highlights. Even empty matches and matches beyond the
  first preview remain separate F4 destinations across batch boundaries.
- **Going to a result:** double-click or Enter, and F4 / Shift+F4 from anywhere, which walk the
  lines and wrap around. The result's tab comes forward and its first match on the line is
  selected. Results keep the line number and the offsets in the line, as Notepad++ does, so an
  edit above a match moves it away from its result. F7 shows or hides the panel. When the
  results have focus, Escape hides the panel and returns focus to the active editor.
  Reopening the panel shows the same history.
- **Removing results:** the × beside a search heading removes just that search, even when
  folded. Removing a running search stops it. Removing an older search leaves the running
  one alone. Delete, or Remove in the right-click menu,
  takes the selected line, document or search out of the list. A document without lines left
  goes with it, and a search without documents left; the heading counts only what is still
  listed ("of N searched" stays). Remove and Delete act on one selected row only.
  The menu also has Copy Selected Lines, Copy Selected Pathname,
  Fold All, Unfold All and Clear All, as Notepad++'s has.
- **Copying results:** Ctrl/Cmd-click toggles line selection, Shift-click or Shift+Up/Down
  selects a range of matching lines, and Ctrl/Cmd+A unfolds and selects all matching lines
  across the result history. Ctrl/Cmd+C and Copy Selected Lines copy previews in panel order,
  without headers, paths or line-number prefixes. The per-line/per-match preference still
  controls the rows copied; preview length is unchanged. Folding, removal and a new search
  reset selection rather than retaining stale row indices.

### Incremental search

- **A bar of its own**, as Notepad++'s (Search > Incremental Search, Ctrl+Alt+I), under the find
  panel when both are open. It searches the active document in Normal mode, with Match case
  and Whole word, and opens with the selection as its text when it is on one line.
- **As the text is typed**, the search starts again from the start of the selection, so the
  match grows with the text instead of jumping ahead. Enter and Shift+Enter (or the > and <
  buttons) find the next and previous match; the search always wraps around and says so. The
  field turns red with "Phrase not found"; an emptied field leaves the caret where the match
  began. The field also reports a change after Enter when nothing changed; only a different
  text searches again.
- **Highlight all** marks every match of the document in Notepad++'s "Incremental highlight
  all" blue, a decoration layer of the buffer like the find marks, and counts them. Closing the
  bar (Escape) removes the highlights and returns to the text.
- Ctrl+Alt+I was iNVERT cASE in Birchpad's keymap; Notepad++ gives it to Incremental Search and
  no shortcut to iNVERT cASE, so Birchpad now does the same.

## Consequences

- `fancy-regex` is a new dependency of `birchpad-core` (MIT; it brings no new crates besides).
- Regular expressions copy the text for each search; incremental search on very large files
  will want a cached copy.
- Not yet: remembering past searches. (Find in Files came later, [ADR
  0024](0024-find-in-files.md).)
