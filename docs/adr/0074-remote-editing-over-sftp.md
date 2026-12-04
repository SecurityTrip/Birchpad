# ADR 0074: Remote editing over SFTP

## Decision

**File > Open via SFTP…** takes `sftp://[user@]host/absolute/path`. A directory opens
a filterable picker; navigate into a subdirectory or open an existing regular file.
OpenSSH client configuration supplies aliases (including non-default ports or IPv6),
keys and agent access. Verify an unfamiliar host's fingerprint outside Birchpad and
add it to your trusted OpenSSH `known_hosts` before connecting. Password prompts,
agent forwarding, automatic host-key update, and connection sharing are not used.
The `OnlineFeatures` policy disables opening and saving remotely.

The application invokes OpenSSH's SFTP subsystem, never a remote shell. Paths,
filenames and document contents travel as length-prefixed protocol fields.
Reads and writes run in the background. A session is bounded by an absolute timeout;
inputs are limited to regular files of up to 32 MiB and folder listings of 10,000
entries. The picker omits unsupported names and symbolic links. A file that cannot
be represented exactly in the detected text encoding is refused.

A remote tab does not become a local file or start local file monitoring,
Git or language servers. **Save** (Ctrl+S) writes to the remote file. **Save As**
writes a local copy and turns the tab into a local document. With unsaved-session
backups enabled, recovered edits reopen as a named untitled document for safety;
no SSH connection is made automatically on startup. Save the recovered copy locally
and reopen the current remote file before applying those edits.

## Save safety and scope

SFTP v3 has no conditional atomic replacement. Birchpad checks the initial
attributes, uploads to a private, exclusive staging file in the same folder,
then rereads and hashes the entire destination and compares both metadata
and contents with the version opened. It refuses to overwrite a file that has
changed, disappeared, become a symlink/non-regular file, or would lose its owner,
group or ordinary permission bits. It requests remote `fsync` when supported.
Only an acknowledgement of the OpenSSH atomic rename extension marks a revision
saved. If the server does not offer atomic rename, it does not save remotely.
Errors preserve the active local edits; interrupted uploads may leave a
`.birchpad-save-*` staging file on the server.

This is optimistic conflict detection, not a server-side compare-and-swap:
a non-cooperating writer can still race the final check and atomic rename.
Use directories controlled by the account or trusted collaborators. Replacement
is inode-based and does not preserve hard links, extended ACLs or xattrs;
do not use it to edit files whose correctness depends on those properties.
SFTP directory mutations, new remote files, and automatic session reconnect
are outside this scope.

To verify a loopback round trip with ephemeral keys, run
`sh crates/io/tests/run-sftp.sh` on a Unix system with OpenSSH server,
client, and Python installed. The fixture checks trust rejection, file/folder
access, regular save, permission preservation, and conflict detection.
Set `BIRCHPAD_SFTP_GUI_TEST=1` and provide an active display to also run the editor
round trip and unsaved recovery check.
