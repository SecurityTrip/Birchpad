# ADR 0077: Open protected local files in a separate Windows administrator window

On Windows, a readable local file can deny writing at its ACL without carrying the read-only
attribute. Opening such a file ordinarily succeeds, but Save cannot write it. Birchpad checks
write access without creating, truncating, or changing the file. Sharing violations, missing
files, network shares, and the explicit read-only attribute do not offer elevation.

The user can keep the original window, or ask Windows for elevation and open the one file in
a separate instance. Do not restart the original instance, transfer unsaved edits, bypass
UAC, or pass the filename through a shell interpreter. Cancelling either prompt leaves the
original document and tabs as they were.

The new process does not load user settings, keymaps, sessions, or plugins, or expose the
single-instance receiving socket. Its automatic Git, language server, update and default-app
checks are disabled; the Windows registry policy still applies. The window title marks the
administrator editor.

For release QA, open the real `hosts` file from a normal Windows account, decline and accept
UAC on separate attempts, and confirm the original tabs survive. Test an actual save instead
against a disposable file whose ACL allows writes only to administrators.
