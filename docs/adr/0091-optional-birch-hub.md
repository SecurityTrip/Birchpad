# ADR 0091: Optional Birch Hub integration

Birchpad remains independently installable and updatable. The stable 1.0.0 editor
can offer the separate Hub once, after restoring the workspace, showing the window
and resolving the default editor prompt. A non-modal card keeps the editor usable.
Closing it or declining leaves the v1 editor updater and notification settings alone.

## Local decision

Claim `hub-offer-1.0.0.shown` by exclusive creation in the user data directory only
when eligible to show the card. This avoids races between profile writers. If the
claim fails, skip the automatic offer. Skip elevated and administrator sessions,
portable copies, MSI, unsupported targets, disabled online features and installations
where Hub is already present. Showing or declining the offer sends no requests or
metrics. Help can open an installed Hub from a recognized local path with `--show`.
When online features are disabled it also passes `--offline`. Hub has its own process
and update settings. An existing instance retains its mode.

## Delivery and rollback

The stable build workflow maps repository variables to `BIRCHPAD_HUB_OFFER` per
target. All are empty by default. Keep them unset until the corresponding release
files and delivery path have passed the release checklist.

- `BIRCHPAD_HUB_WINDOWS_X64=setup` enables the per-user Velopack path with valid
  `BIRCH_REGISTRY_TRUSTED_KEYS`. Only an explicit install action requests
  `GET https://api.birchpad.ru/v2/catalog`. An optional `BIRCH_REGISTRY_FALLBACK`
  points to the same signed file on GitHub Releases. These requests carry no
  `installId`. Registry keys and checkpoints are independent of the v1 updater.
- `BIRCHPAD_HUB_MACOS=page` and `BIRCHPAD_HUB_LINUX_X64=page` allow a manual
  browser action. Verify both `/hub/` and `/en/hub/` on birchpad.ru before enabling.

Birch Kit verifies the catalog signature, identity, validity and checkpoint.
Keep the latest accepted checkpoint even when a newer catalog withdraws Hub.
Accept only the latest stable `birch-hub` release from 0.1.0 with its exact Windows
x64 Setup asset in `SecurityTrip/birch-hub`. Limit the download to 256 MiB and
verify the size and SHA-256. A second action confirms launch. Recheck the file,
expiry and checkpoint before starting Setup. Cancellation drops the temporary file.

To withdraw a bad package, publish a replacement catalog with a greater signing
timestamp and update the mirror and fallback together. Already downloaded copies
may remain valid until expiry. Changing a workflow variable affects future builds
only. Removing the offer from distributed binaries requires an editor update.
