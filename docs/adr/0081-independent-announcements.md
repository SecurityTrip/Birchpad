# ADR 0081: Independent project announcements

- Status: accepted
- Date: 2026-12-09

Project notices can change without a new release. They use a separate HTTPS GET
on the update service, with a content validator, never the statistics endpoint.
They use a domain-separated Ed25519 envelope signed offline. A compromised web
server cannot create notices, and a notice signature cannot sign an update.

The main window waits 30–90 seconds on launch, then polls every 15 minutes plus
jitter without blocking the UI. A recent attempt survives restarts; transient
errors back off up to two hours. Only one currently valid unseen notice is
shown per poll, as plain text with a dismiss button. The ID is remembered
locally. Neither update mode nor install-statistics settings govern announcements;
the independent preference and the global online-features setting do.
See the [server contract](../../packaging/announcements/README.md).
