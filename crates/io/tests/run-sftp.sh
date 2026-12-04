#!/bin/sh
# Local, ephemeral OpenSSH integration test. Requires ssh, ssh-keygen, sshd and python3.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)
ssh=$(command -v ssh)
sshd=$(command -v sshd || printf /usr/sbin/sshd)
p=$(mktemp -d)
server=
trap 'if [ -n "$server" ]; then kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; fi; rm -rf "$p"' EXIT HUP INT TERM
mkdir "$p/data" "$p/bin"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
ssh-keygen -q -t ed25519 -N '' -f "$p/host"
ssh-keygen -q -t ed25519 -N '' -f "$p/client"
printf '[127.0.0.1]:%s %s\n' "$port" "$(cut -d' ' -f1-2 "$p/host.pub")" > "$p/known_hosts"
cat > "$p/sshd.conf" <<CONFIG
Port $port
ListenAddress 127.0.0.1
HostKey $p/host
PidFile $p/server.pid
AuthorizedKeysFile $p/client.pub
StrictModes no
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
Subsystem sftp internal-sftp
CONFIG
cat > "$p/ssh.conf" <<CONFIG
Host birchpad-fixture birchpad-untrusted
 HostName 127.0.0.1
 Port $port
 User $(id -un)
 IdentityFile $p/client
 IdentitiesOnly yes
 GlobalKnownHostsFile none
Host birchpad-fixture
 UserKnownHostsFile $p/known_hosts
Host birchpad-untrusted
 UserKnownHostsFile none
CONFIG
cat > "$p/bin/ssh" <<CONFIG
#!/bin/sh
exec "$ssh" -F "$p/ssh.conf" "\$@"
CONFIG
chmod +x "$p/bin/ssh"
"$sshd" -D -e -f "$p/sshd.conf" > "$p/server.log" 2>&1 &
server=$!
python3 - "$port" <<'PY'
import socket, sys, time
for _ in range(50):
    try:
        socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=.1).close()
        break
    except OSError:
        time.sleep(.1)
else:
    raise SystemExit("Loopback SSH server did not start")
PY
cd "$root"
export PATH="$p/bin:$PATH" BIRCHPAD_SFTP_FIXTURE_PATH="$p/data"
run_tests() {
    "$@" || {
        result=$?
        cat "$p/server.log" >&2
        exit "$result"
    }
}
# An explicit command lets CI run the same tests under its coverage runner.
if [ "${1:-}" = -- ]; then
    shift
    run_tests "$@"
    exit
fi
run_tests cargo test -p birchpad-io --locked --test sftp -- --include-ignored "$@"
if [ "${BIRCHPAD_SFTP_GUI_TEST:-0}" = 1 ]; then
    run_tests cargo test -p birchpad --locked --features e2e --test e2e remote_document_saves_over_sftp_and_recovers_as_untitled -- --ignored
fi
