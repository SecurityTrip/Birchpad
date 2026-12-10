# ADR 0083: Local data-format conversion

## Context

Formatters and viewers present the same data in another layout. A format converter needs a
different workflow: users should be able to inspect and save the result without overwriting the
document they started from.

## Decision

Birchpad ships JSON ↔ YAML as built-in Tools commands. Conversion runs locally on a snapshot
of the current document, without a network request or external executable. Its result opens as
an editable, unsaved tab with the target syntax. Input errors open no result and leave the
source unchanged.

Conversion targets the JSON data model, not a byte-for-byte reconstruction of the source.
Comments and presentation style are not part of that model. YAML constructs that cannot be
represented safely and unambiguously as JSON are rejected rather than silently coerced.
Input size, output size and nesting are bounded so an accidental large conversion cannot
consume unbounded resources.

## Consequences

The conversion logic belongs in `birchpad-tools`, independent of the UI; the application owns
command registration and tab creation. We do not add a new plug-in API for this one pair of
formats. Specialized converters can use the existing extension mechanism where it fits, or
motivate an extension point later when there is a concrete need.
