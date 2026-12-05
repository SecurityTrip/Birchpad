//! Preferences > Preview.

use crate::{Entry, Kind, entry};

pub(super) const ENTRIES: &[Entry] = &[
    entry(
        "Preview",
        "preview.font-family",
        "Preview font family (empty for default)",
        Kind::Text,
    ),
    entry(
        "Preview",
        "preview.font-size",
        "Preview font size (0 for default)",
        Kind::Number { min: 0, max: 72 },
    ),
    entry(
        "Preview",
        "preview.plantuml",
        "PlantUML (command or plantuml.jar)",
        Kind::Text,
    ),
    entry(
        "Preview",
        "preview.plantuml-include-path",
        "PlantUML: more folders to include from",
        Kind::Text,
    ),
    entry(
        "Preview",
        "preview.plantuml-layout",
        "PlantUML layout",
        Kind::Choice(&[
            ("automatic", "Graphviz when installed, else smetana"),
            ("smetana", "Smetana (built into PlantUML)"),
            ("graphviz", "Graphviz"),
            (
                "elk",
                "ELK (not with relations to groups when unlinked ones are removed)",
            ),
        ]),
    ),
    entry(
        "Preview",
        "preview.plantuml-background",
        "Diagram background",
        Kind::Choice(&[("white", "White"), ("theme", "As the theme")]),
    ),
    entry(
        "Preview",
        "preview.plantuml-png-scale",
        "Diagrams copied or exported as PNG: scale",
        Kind::Number { min: 1, max: 8 },
    ),
];
