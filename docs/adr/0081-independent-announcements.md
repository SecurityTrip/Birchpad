# ADR 0081: An independent notification center

## Decision

Birchpad 0.9.3 adds a first-class notification center for news, known issues and
milestones. `birchpad-notifications` owns the signed wire format, delivery,
audience rules and the bounded local inbox. It has no GUI or updater dependency.
The app uses the existing HTTPS/proxy setup and trusted public keys, but verifies a
separate signature domain. It never uses the update or statistics request to receive
notifications.

A shared anonymous HTTPS feed is polled approximately every 15 minutes while online
delivery is enabled; the user can also check from **Help → Birchpad Notifications**.
Matching by release version, OS and build channel happens locally. The server
does not learn whether an announcement was seen or opened. The setting
`network.announcements` and the existing OnlineFeatures policy control the network
request, not access to saved history.

The inbox retains at most 128 notices after restart, distinguishes read and unread,
retains delivered notices after expiry, and supports explicit withdrawal and manual
archive clearing. The application shows an unread count and, if its window is active,
an in-app prompt when new items arrive. Plain-text notices may offer only fixed
project links, with no executable actions, web content or OS push notifications.

Maintainers author a versioned feed, sign it offline, and publish the result
through the separate HTTP route. See the [contract and runbook](../../packaging/announcements/README.md).

Debug development builds can opt into a local JSON fixture at launch, reload it
from the same center, and exercise an in-memory inbox without signing keys or
production requests. Optimized release builds do not compile that source.
