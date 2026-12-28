# Birchpad notification delivery

Mount `GET https://api.birchpad.ru/v1/announcements` separately from the
update and statistics routes. The application sends no installation ID,
version, locale, cookie, request body or receipt. Audience filtering and
read state are local. Do not retain access logs or add analytics to this route.

Serve the exact bytes of an already-signed JSON envelope with
`Content-Type: application/json`, a content-based `ETag` and
`Cache-Control: public, max-age=60`. Return an empty `304 Not Modified` for
a matching validator, and `503` if no bounded feed is present. Never redirect.
The dependency-free WSGI adapter in `route.py` leaves other routes (including
`POST /v1/updates/check`) unchanged. For another server stack, mirror the
same response contract. The public endpoint does not need access to signing keys.

## Author a feed

- `schema`: **2** (the v1 URL is the HTTP routing contract, not the signed payload version).
- `revision`: positive, strictly increasing integer on every published change,
  including expiry extension and withdrawal. Never reuse a revision for different content.
- `expires`: UTC Unix seconds; the feed is invalid at or after this timestamp.
- `announcements`: up to 32 live or scheduled notices. Each has a stable `id`,
  `starts` (inclusive), `expires` (exclusive) and a `text` map keyed by language
  tag. Every notice must include `text.en`.
  `level` is `info` (default) or `important`. Optional `action` is one of
  `releases`, `discussions`, or `homepage`. The client supplies the destination
  and opens it only on a click; a feed cannot supply a URL or run a command.
- Optional `audience`: `version` (a SemVer requirement on the numeric release base),
  `platforms` (`windows`, `macos`, `linux`), and `channels` (`stable`, `beta`,
  `nightly`, `development`). Omitted or empty selectors don't restrict delivery.
  All configured dimensions must match; values in an array are alternatives. For example:
  `"audience": {"version": ">=0.9.3, <0.9.4", "platforms": ["windows"], "channels": ["stable"]}`.
- Optional `withdrawn`: up to 128 IDs to remove from local history after the next
  successful check. Do not also list an ID as active. Keep revoked IDs in subsequent
  revisions long enough for offline installations to return. Omission or expiry
  alone does not erase delivered history. Editing a delivered ID does not mark it unread.

### Rollout on the shared feed

While clients running 0.9.3–0.9.6 need to receive notices or withdrawals,
**use only `en`, `ru`, `de`, `es` and `fr`** in every notice on
`GET /v1/announcements`. English is required. The
[six-language example](thanks-100.example.json) is **for 0.9.7+ only**.
To use it during the transition, remove `text.ko` before signing. Korean
interfaces will display the English translation.

All clients receive the same signed bytes. Versions 0.9.3–0.9.6 validate the
entire feed before filtering by audience. Setting `audience.version` to
`>=0.9.7` cannot protect older clients. Even one notice with just `en` and
`ko` makes them reject the whole revision, including unrelated notices and
every withdrawal.

Publish `ko` or other new tags on this route only once the minimum supported
client for notification delivery is 0.9.7. If an expanded feed goes live too
early, remove unsupported translations from every notice, retain withdrawals,
increase the revision and sign the corrected feed before republishing.

### Translations

Birchpad 0.9.7+ retains every translation and selects the exact interface
language locally whenever it displays a card, including one in saved history.
A Korean interface uses `text.ko` when present and `text.en` otherwise.

These clients accept additional translations such as `ja`, `it`, `pt-BR` and
`zh-Hans` without a client update. Use ASCII letters for the language and
separate any additional alphanumeric subtags with hyphens. There is no
translation count limit. The entire signed envelope must fit in 128 KiB.

Every translation must contain exactly two nonblank plain-text strings, `title`
(up to 96 Unicode scalar values) and `body` (up to 1200). Only the body may
contain line feeds. Other control characters and bidirectional formatting
characters U+202A–U+202E and U+2066–U+2069 are forbidden. Invalid translations
still invalidate the feed, even when the interface does not use them.

## Sign and publish in Spring

1. Only a privileged administrator may publish. Check the
   [rollout requirements](#rollout-on-the-shared-feed) before using the
   [0.9.7+ example](thanks-100.example.json). Build and validate the entire
   feed with a new, strictly increasing revision. Check the claimed count is
   installations, not downloads.
2. Serialize the payload once. Sign the ASCII domain `birchpad-announcements-v2`,
   followed by one NUL byte, followed by the exact UTF-8 bytes of the payload.
   Use Ed25519, and put the standard padded Base64 signature in `signatures`.
   Keep the payload as a JSON string inside the envelope.
3. Save the finished envelope and its ETag in the same database transaction.
   Retain the previous publication on failure. GET serves only the published bytes,
   never signs on demand, and returns 304 for a matching ETag. Start staging with
   a signed empty feed and verify that update checks are unchanged.

Use only the dedicated notification private key mounted as a read-only Kubernetes
Secret in the Spring application. Never put the update-signing key on this service.
The corresponding public key is pinned in `birchpad-notifications`; rotation
requires shipping trust for the new key before switching the publisher.
The offline example signer is an optional tool for fixtures or recovery, not a
required part of publication from the admin UI.

## Test the center locally on Windows

Use the [0.9.7+ example](thanks-100.example.json) to test Korean locally.
Run these commands in PowerShell from the repository root.

```powershell
$env:BIRCHPAD_DEBUG_NOTIFICATIONS = Join-Path $env:TEMP 'birchpad-notifications.json'
$now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
$feed = Get-Content .\packaging\announcements\thanks-100.example.json -Raw -Encoding UTF8 | ConvertFrom-Json
$feed.expires = $now + 86400
$feed.announcements[0].starts = $now
$feed.announcements[0].expires = $feed.expires
$feed | ConvertTo-Json -Depth 10 | Set-Content $env:BIRCHPAD_DEBUG_NOTIFICATIONS -Encoding UTF8
cargo run --locked -p birchpad --bin birchpad -- -multiInst "-settingsDir=$env:TEMP\Birchpad-Notification-Test"
```

Open **Help → Birchpad Notifications → Check now**. Edit the temporary JSON and
use **Check now** again; no restart, signing key or server is needed. Increase the
feed's revision on edits. Keep the same ID to test an edit without a new unread
entry; give it a new ID to test delivery. The local inbox is cleared on restart,
and a malformed or expired file does not erase the inbox or fall back to HTTPS.

This source is only compiled into builds with debug assertions and is selected
only for the development build channel. Normal release builds ignore the
environment variable and use only the signed HTTPS feed. The local test mode
does not contact that feed or write test notices to the real inbox.

## Notification statistics

`POST /v1/announcements/events` accepts a JSON object with an `events` array
(1–32 entries). Each event contains only `event_id` (random UUIDv4 per event),
`notification_id`, and `kind` (`delivered`, `shown`, or `clicked`). Delivery
means it entered the local inbox; shown means an unread notice was included in
the opened center; clicked means the user used the notice's project link.

Count unique event IDs by notice and kind. Treat each request as a batch:
validate it before counting anything, make retries idempotent for at least seven
days, and return empty `204` even for already-counted valid events. Non-204 or
transport failures are retried with the same IDs for up to seven days. Do not
retain IP addresses or raw request logs for analytics. No installation ID or
client fingerprint is sent; counts are estimates, not verified unique users.

Statistics are on by default and independent from installation statistics.
Turning them off discards the pending queue. The local debug channel sends none.
