# Birchpad notification delivery

Mount `GET https://api.birchpad.ru/v1/announcements` separately from the
update and statistics routes. The application sends no installation ID,
version, locale, cookie, request body or receipt. Audience filtering and
read state are local. Do not retain access logs or add analytics to this route.

Serve the exact bytes of an offline-signed JSON envelope with
`Content-Type: application/json`, a content-based `ETag` and
`Cache-Control: public, max-age=60`. Return an empty `304 Not Modified` for
a matching validator, and `503` if no bounded feed is present. Never redirect.
The dependency-free WSGI adapter in `route.py` leaves other routes (including
`POST /v1/updates/check`) unchanged. For another server stack, mirror the
same static response contract. Keep signing keys off the server.

## Author a feed

- `schema`: **2** (the v1 URL is the HTTP routing contract, not the signed payload version).
- `revision`: positive, strictly increasing integer on every published change,
  including expiry extension and withdrawal. Never reuse a revision for different content.
- `expires`: UTC Unix seconds; the feed is invalid at or after this timestamp.
- `announcements`: up to 32 live or scheduled notices. Each has a stable `id`,
  `starts` (inclusive), `expires` (exclusive) and a `text` map keyed by
  `en`, `ru`, `de`, `es`, or `fr`. English is required as a fallback.
  Each translation has a title (96 characters) and plain-text body (1200 characters).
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

## Sign and publish

1. Copy [the 100-install example](thanks-100.example.json) and replace its placeholder dates.
   Check that the source measures installations, not GitHub package downloads.
   For an initial staging feed, use an empty `announcements` array.
2. On the maintainer's machine, use one or more trusted key files (the same base64
   Ed25519 seed file format as the update signer; signatures have a separate domain):
   ```sh
   cargo run --locked -p birchpad-release-tool --example sign-announcements -- \
     feed.json announcements.next.json /path/to/private-key
   ```
   Signing validates the complete feed, including the 128 KiB envelope limit, and
   refuses to overwrite an existing output.
3. Transfer only the signed envelope to the service; replace the production file
   atomically on the same filesystem. Check that the unchanged route returns
   `304`, an independent update check still works, and Birchpad shows a matching
   notice under **Help → Birchpad Notifications**. Leave an empty signed feed in
   place if there is nothing to announce.

## Test the center locally on Windows

From the repository root in PowerShell, create a temporary feed from the example:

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
