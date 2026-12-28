# ADR 0081: An independent notification center

## Decision

Birchpad 0.9.3 adds a first-class notification center for news, known issues and
milestones. `birchpad-notifications` owns the signed wire format, delivery,
audience rules and the bounded local inbox. It has no GUI or updater dependency.
The app uses the existing HTTPS/proxy setup, but verifies a separate signature
domain with a dedicated pinned Ed25519 public key. Update keys are not trusted
for notifications, and the notification key cannot sign an update. It never uses the update or statistics request to receive
notifications.

A shared anonymous HTTPS feed is polled approximately every 15 minutes while online
delivery is enabled; the user can also check from **Help → Birchpad Notifications**.
Matching by release version, OS and build channel happens locally. The GET request carries no delivery or viewing information. The setting
`network.announcements` and the existing OnlineFeatures policy control the network
request, not access to saved history.

The inbox retains at most 128 notices after restart, distinguishes read and unread,
retains delivered notices after expiry, and supports explicit withdrawal and manual
archive clearing. The application shows an unread count and, if its window is active,
an in-app prompt when new items arrive. Plain-text notices may offer only fixed
project links, with no executable actions, web content or OS push notifications.

Starting with 0.9.7, translation keys in schema 2 are independent of the
interface languages built into a client. Restricting the keys or their count to
those languages meant that adding a translation could break delivery of every
notice in the shared feed. The client verifies the original signed payload,
validates every translation under the same rules and keeps the full `text` map
in local history. The 128 KiB envelope limit still applies.

The center selects the exact current interface language at display time and
falls back to the required `en` entry. This works for Korean (`ko`) and for
saved notices received before a language change. Clients running 0.9.7 or
later accept new languages without an update or a locale in the request.

Versions 0.9.3–0.9.6 reject an entire feed containing an unfamiliar language
before applying audience rules or withdrawals. While those clients still need
delivery, the shared feed must use only `en`, `ru`, `de`, `es` and `fr`.
Publish Korean and other new tags only when the minimum supported client
for notification delivery is 0.9.7. See the
[rollout instructions](../../packaging/announcements/README.md#rollout-on-the-shared-feed).

The authenticated admin UI publishes a versioned feed. Spring validates and signs
it using a notification-only secret, then stores the published envelope and ETag
in one transaction. The public route only reads the result. See the
[contract and runbook](../../packaging/announcements/README.md).

Debug development builds can opt into a local JSON fixture at launch, reload it
from the same center, and exercise an in-memory inbox without signing keys or
production requests. Optimized release builds do not compile that source.


Opening the center marks the inbox read and dismisses its toast. New entries
shown in the active center are read automatically. A separate POST accepts
delivery, shown and project-link events. This setting defaults on, can be
disabled independently, and sends no installation ID. Retries reuse their
per-event UUID. Debug notifications do not enter the statistics outbox.
