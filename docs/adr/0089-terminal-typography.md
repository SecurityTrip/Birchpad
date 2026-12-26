# ADR 0089 · Terminal typography

Extends [ADR 0067](0067-integrated-terminal.md) and follows [ADR 0075](0075-preview-typography.md).

## Decision

Preferences > Terminal exposes `terminal.font-family` and `terminal.font-size` separately
([#124](https://github.com/SecurityTrip/Birchpad/issues/124)). An empty family inherits the
editor's theme font (or its platform monospace default). Size 0 inherits the editor's
current size including zoom; a nonzero size is an independent 4–72 pixels. Font families
are trimmed and must be single-line. Invalid values are rejected by the settings schema.

The terminal resolves its effective typography every render and computes glyph and line
metrics from it, then resizes the existing PTY grid as needed. Explicit size ignores
editor zoom without changing the theme, document font, or shell session.

Users should choose an installed monospace font for cell alignment. Font fallback is
handled by the text renderer, as for the editor.

## Alternatives

Changing the shared editor font or zoom would also change document typography. A single
combined terminal font setting would not allow overriding just the family or just the size.
