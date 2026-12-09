# Birchpad announcements, v1

The existing update service can expose an independent HTTPS route:
`GET https://api.birchpad.ru/v1/announcements`. Do not send it to the update
statistics handler. It has no request body, installation ID, cookie or
authentication. The only optional request header for this feature is
`If-None-Match`. Do not add analytics or retain per-request logs for this route.

Serve the exact bytes of an offline-signed JSON envelope with
`Content-Type: application/json`, a content-based `ETag` and
`Cache-Control: public, max-age=60`. Return an empty `304 Not Modified` for
a matching validator, and `503` if no valid-sized feed is installed. No redirect
or GitHub fallback. The dependency-free WSGI adapter in `route.py` is a reference
implementation. It passes other routes, including `POST /v1/updates/check`, through.
If the service is not WSGI, mount the same static response contract in its router.
Keep the signing keys off the server.

## Prepare and publish a notice

1. Copy `thanks-100.example.json` and set `starts` and `expires` to actual Unix
   timestamps in UTC. The example uses 1–8 January 2030 as placeholders. Use an
   English fallback and translations where available. Confirm that the count is of
   installations registered by Birchpad, not GitHub package downloads.
2. On the maintainer's machine, sign the feed with one or more existing trusted key
   files (base64 Ed25519 seed, same input format as the update signer):
   ```sh
   cargo run --locked -p birchpad-release-tool --example sign-announcements -- \
     feed.json announcements.next.json /path/to/private-key
   ```
   The signature is domain-separated from update signatures. No private key,
   signing service, or arbitrary-message endpoint needs to be deployed.
3. Deploy the signed envelope to the update service as `announcements.json`
   (replace atomically on the same filesystem). Test the response with ordinary
   and conditional GETs, and verify an update check is unchanged. For staging or
   before first publication, serve a signed feed with an empty `announcements`
   array instead. Never reuse an ID for a different notice.

The client accepts at most 64 KiB, up to 32 entries, and at most 300 characters
of plain text per translation. An entry's time range must be contained in the
feed's validity and uses an exclusive expiry. Notices are not executable and
cannot initiate a download, open a page or run a command. An invalid, expired or
unreachable feed is ignored.
