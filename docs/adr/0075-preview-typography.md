# ADR 0075: Preview typography

## Decision

Preferences > Preview stores a common family and base size in `preview.font-family` and
`preview.font-size` ([issue #94](https://github.com/SecurityTrip/Birchpad/issues/94)). Empty
family and zero size retain each renderer's default. The editor's theme is untouched.

Markdown gets the family and size on its text view, preserving heading proportions and
monospace code. PlantUML gets default font skin parameters as separate command arguments.
This leaves the document, included files and diagnostic line numbers unchanged; the
diagram can still declare more specific styling. The font has to be installed where the
renderer runs. Changing the preferences redraws the visible diagram, so copying or
exporting it also uses its new typography.

## Alternatives

Putting typography in the editor theme would couple two different reading surfaces.
Inserting lines into PlantUML source would require remapping diagnostics and respecting
per-diagram boundaries.
