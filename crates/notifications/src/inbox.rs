use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Announcement, Client, Feed};

/// Keep recent history bounded, with no server acknowledgements or user identifiers.
const MAX_HISTORY: usize = 128;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Inbox {
    pub last_attempt: Option<u64>,
    revision: u64,
    entries: BTreeMap<String, InboxEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct InboxEntry {
    pub notice: Announcement,
    pub received: u64,
    pub read: bool,
}

impl Inbox {
    /// Apply a verified feed. A newer revision can correct existing text without re-notifying.
    /// Omission just stops delivery; explicit withdrawal also removes a card from history.
    /// Return the number of new unread notices.
    pub fn apply(&mut self, feed: &Feed, client: &Client, now: u64) -> usize {
        if feed.revision < self.revision || now >= feed.expires {
            return 0;
        }
        self.revision = feed.revision;
        for id in &feed.withdrawn {
            self.entries.remove(id);
        }
        let mut added = 0;
        for notice in &feed.announcements {
            if notice
                .audience
                .as_ref()
                .is_some_and(|audience| !audience.allows(client))
            {
                continue;
            }
            if let Some(entry) = self.entries.get_mut(&notice.id) {
                if notice.starts <= now && entry.notice != *notice {
                    entry.notice = notice.clone();
                }
            } else if notice.is_active(now) {
                self.entries.insert(
                    notice.id.clone(),
                    InboxEntry {
                        notice: notice.clone(),
                        received: now,
                        read: false,
                    },
                );
                added += 1;
            }
        }
        if self.entries.len() > MAX_HISTORY {
            let mut ids = self.entries.values().collect::<Vec<_>>();
            // Protect active notices; an old card should not be rediscovered on every poll.
            ids.sort_by_key(|entry| {
                (
                    entry.notice.is_active(now),
                    entry.received,
                    &entry.notice.id,
                )
            });
            let excess = self.entries.len() - MAX_HISTORY;
            let discard = ids[..excess]
                .iter()
                .map(|entry| entry.notice.id.clone())
                .collect::<Vec<_>>();
            for id in discard {
                self.entries.remove(&id);
            }
        }
        added
    }

    pub fn entries(&self) -> Vec<&InboxEntry> {
        let mut entries = self.entries.values().collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            b.received
                .cmp(&a.received)
                .then_with(|| a.notice.id.cmp(&b.notice.id))
        });
        entries
    }

    pub fn unread(&self) -> usize {
        self.entries.values().filter(|entry| !entry.read).count()
    }

    pub fn mark_read(&mut self, id: &str) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.read = true;
        }
    }

    pub fn mark_all_read(&mut self) {
        for entry in self.entries.values_mut() {
            entry.read = true;
        }
    }

    pub fn clear_history(&mut self, at: u64) {
        // Keep active IDs (even if read) so the next fetch will not resurrect them.
        self.entries.retain(|_, entry| entry.notice.is_active(at));
    }
}
