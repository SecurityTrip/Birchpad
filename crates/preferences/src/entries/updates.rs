//! Preferences > Updates.

use crate::{Entry, Kind, entry};

pub(super) const ENTRIES: &[Entry] = &[
    entry(
        "Updates",
        "network.announcements",
        "Receive Birchpad notifications",
        Kind::Bool,
    ),
    entry(
        "Updates",
        "network.announcement-metrics",
        "Send notification statistics",
        Kind::Bool,
    ),
    entry(
        "Updates",
        "network.catalog",
        "Online list of plugins and dictionaries",
        Kind::Text,
    ),
    entry(
        "Updates",
        "updates.mode",
        "Updates",
        Kind::Choice(&[("off", "Off"), ("notify", "Notify"), ("auto", "Automatic")]),
    ),
    entry(
        "Updates",
        "updates.channel",
        "Channel",
        Kind::Choice(&[
            ("stable", "Stable"),
            ("beta", "Beta"),
            ("nightly", "Nightly"),
        ]),
    ),
    entry(
        "Updates",
        "updates.statistics",
        "Send install statistics",
        Kind::Bool,
    ),
];
