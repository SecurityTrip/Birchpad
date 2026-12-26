# ADR 0087: Dictionary encodings and spelling actions in the editor

- Status: accepted
- Date: 2026-12-25
- Extends [ADR 0050](0050-spell-checker-options-and-built-in-dictionary.md) and
  [ADR 0051](0051-online-catalog.md).

## Context

Issue [#120](https://github.com/SecurityTrip/Birchpad/issues/120) reports that imported
Russian Hunspell dictionaries using KOI8-R are corrupt when read as UTF-8, and reports
false spelling errors for initial-capital Cyrillic words. It also requests corrections
and a personal dictionary action on right-click, a clearer combined-language setting,
and more downloadable dictionaries.

## Decision

- Read the `.aff` and `.dic` pair using the encoding declared by the affix file's `SET`
  header. Report unsupported or invalid encodings; do not silently replace bytes.
  Preserve the parser's case-sensitive affix and capitalization rules; do not
  implement capitalization by accepting arbitrary lowercased words. The declared
  ASCII repertoire and Hunspell flag identity must survive decoding: a dictionary
  that cannot be represented faithfully is rejected instead of changing its rules.
- The editor context menu offers suggestions for the misspelled word actually clicked
  and an action to add it to the personal dictionary. Replacement is undoable, targets
  only the captured buffer document generation, revision and range, and is unavailable
  in read-only documents. Revalidate bounds, UTF-8 boundaries, captured text and spelling
  before applying an action. Reloads invalidate the spelling cache and actions; hit
  testing must not use geometry drawn for a previous document generation or revision.
- Explain the installed dictionary IDs and the empty-list fallback to the language
  selected in the Plugins menu in Preferences > Spell Checker.
- The online catalog gains UTF-8 German, French, Spanish and Russian dictionaries,
  downloaded directly from immutable upstream revisions and still verified by size and
  SHA-256. Their respective license notices are recorded in the catalog README. The
  existing online-feature policy and explicit-download behavior remain unchanged.

## Consequences

- Imported legacy dictionaries can be used without manual conversion when their
  declared encoding is supported; corrupted or unsupported files are not accepted as
  valid dictionaries.
- Spelling corrections and adding personal words are available where errors are drawn;
  ordinary editor actions and existing spelling commands remain available.
- Users can choose additional dictionaries without Birchpad bundling or redistributing
  them. Spelling remains local, and downloaded dictionaries do not send document text.
