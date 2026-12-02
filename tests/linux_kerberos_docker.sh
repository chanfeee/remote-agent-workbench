#!/bin/sh
set -eu

CLI=/fixture-cli
STATE=/tmp/raw-client-state
SERVICE_STATE=/home/rawaccept/raw-kerberos-fixture-service
SSH_CONFIG=/tmp/ssh_config
REALM=RAW.TEST
SSH_PORT=2222
USER_NAME=rawaccept

fail() {
    printf 'FAIL %s\n' "$1" >&2
    exit 1
}

[ "${RAW_ISOLATED_KERBEROS_FIXTURE:-}" = 1 ] && [ -f /.dockerenv ] && [ -x "$CLI" ] \
    || fail 'run only in the disposable Docker fixture started by linux_kerberos_docker.py'
[ "$(ls /sys/class/net)" = lo ] || fail 'fixture must have only a loopback interface'
awk '$5 == "/fixture-cli" && $6 ~ /(^|,)ro(,|$)/ { found = 1 } END { exit !found }' /proc/self/mountinfo \
    || fail 'RAW artifact must be an isolated read-only bind mount'

export HOME=/tmp/fixture-home
export CODEX_HOME=/tmp/fixture-home/codex
export PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
unset SSH_AUTH_SOCK SSH_AGENT_PID REMOTE_CODEX_SSH_HOME XDG_RUNTIME_DIR
unset OPENAI_API_KEY OPENAI_BASE_URL CODEX_API_KEY CODEX_BASE_URL

CODEX_PATH=$(command -v codex) || fail 'official Codex CLI missing from local image PATH'
CODEX_VERSION=$(codex --version 2>/dev/null) || fail 'Codex CLI could not be executed'
export CODEX_PATH
printf 'PASS local Codex runtime version %s\n' "$CODEX_VERSION"

accepted_count() {
    awk '/Accepted gssapi-with-mic for rawaccept from 127\.0\.0\.1 / { count++ } END { print count + 0 }' /tmp/sshd.log
}

service_identity() {
    python3 - "$1" "$2" <<'PY'
import sqlite3
import sys
db = sqlite3.connect(sys.argv[1])
row = db.execute('''SELECT a.remote_identity FROM server_access a
                    JOIN connections c ON c.id=a.server
                    WHERE c.name=?''', (sys.argv[2],)).fetchone()
assert row and row[0], 'RAW service identity missing'
print(row[0])
PY
}

assert_server_list() {
    python3 - "$1" "$2" <<'PY'
import json
import sys
with open(sys.argv[1], encoding='utf-8') as stream:
    result = json.load(stream)
name = sys.argv[2]
payload = result.get('data', {})
assert payload.get('servers') and payload['servers'][0]['name'] == name, result
check = next((entry for entry in payload.get('refresh', []) if entry['server'] == name), None)
assert check and check['status'] == 'ready' and check['error'] is None, result
PY
}

restart_sshd() {
    kill "$SSHD_PID" 2>/dev/null || true
    wait "$SSHD_PID" 2>/dev/null || true
    KRB5_KTNAME=FILE:/tmp/sshd.keytab /usr/sbin/sshd -D -e -f /tmp/sshd_config >>/tmp/sshd.log 2>&1 &
    SSHD_PID=$!
    sleep 1
    if ! kill -0 "$SSHD_PID" 2>/dev/null; then
        tail -n 30 /tmp/sshd.log >&2
        fail 'sshd restart'
    fi
}

dev_cli() {
    python3 - "$1" "$2" <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys

action, output = sys.argv[1:]
environment = os.environ.copy()
dev = json.loads(environment.pop('RAW_DEV_ENV_JSON'))
environment.update(dev)
environment.pop('KRB5_KTNAME', None)
environment['CODEX_PATH'] = os.environ['CODEX_PATH']
if 'REMOTE_CODEX_DEV_PROFILE_DIR' in environment:
    raise SystemExit('launcher-only profile override leaked into the RAW Dev client')
name = 'dev'
arguments = [
    '/fixture-cli', '--data-dir', environment['REMOTE_CODEX_DATA_DIR'],
    '--name', name, '--json', 'server', action,
]
if action == 'add':
    arguments.extend([
        '--addr', 'kerberos-fixture', '--remote-codex', environment['CODEX_PATH'],
        '--service-data-dir', '/home/rawaccept/raw-kerberos-fixture-service',
        '--proxy-mode', 'direct', '--non-interactive',
    ])
result = subprocess.run(
    arguments,
    env=environment,
    stdin=subprocess.DEVNULL,
    capture_output=True,
    text=True,
    timeout=180,
)
Path(output).write_text(result.stdout, encoding='utf-8')
Path(output + '.err').write_text(result.stderr, encoding='utf-8')
sys.exit(result.returncode)
PY
}

cleanup() {
    if [ -n "${SSHD_PID:-}" ]; then kill "$SSHD_PID" 2>/dev/null || true; wait "$SSHD_PID" 2>/dev/null || true; fi
    if [ -n "${KDC_PID:-}" ]; then kill "$KDC_PID" 2>/dev/null || true; wait "$KDC_PID" 2>/dev/null || true; fi
}
trap cleanup EXIT HUP INT TERM

umask 077
mkdir -p /tmp/kdc "$CODEX_HOME" /run/sshd
export KRB5_CONFIG=/tmp/krb5.conf
export KRB5_KDC_PROFILE=/tmp/kdc.conf
export KRB5CCNAME=FILE:/tmp/raw-acceptance.ccache

cat > "$KRB5_CONFIG" <<'EOF'
[libdefaults]
 default_realm = RAW.TEST
 dns_lookup_kdc = false
 dns_lookup_realm = false
 rdns = false
 forwardable = true

[realms]
 RAW.TEST = {
  kdc = 127.0.0.1:10088
  admin_server = 127.0.0.1:10088
 }

[domain_realm]
 127.0.0.1 = RAW.TEST
EOF

cat > "$KRB5_KDC_PROFILE" <<'EOF'
[kdcdefaults]
 kdc_ports = 10088
 kdc_tcp_ports = 10088

[realms]
 RAW.TEST = {
  database_name = /tmp/kdc/principal
  acl_file = /tmp/kdc/kadm5.acl
  key_stash_file = /tmp/kdc/.k5.RAW.TEST
  max_life = 10h 0m 0s
  max_renewable_life = 1d 0h 0m 0s
 }
EOF

: > /tmp/kdc/kadm5.acl
MASTER_SECRET=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
kdb5_util create -s -r "$REALM" -P "$MASTER_SECRET" >/dev/null 2>&1 \
    || fail 'KDC database initialization'
unset MASTER_SECRET

kadmin.local -r "$REALM" -q "addprinc -randkey $USER_NAME@$REALM" >/dev/null 2>&1 \
    || fail 'client principal creation'
kadmin.local -r "$REALM" -q "addprinc -randkey host/127.0.0.1@$REALM" >/dev/null 2>&1 \
    || fail 'SSH service principal creation'
kadmin.local -r "$REALM" -q "ktadd -k /tmp/client.keytab $USER_NAME@$REALM" >/dev/null 2>&1 \
    || fail 'client keytab creation'
kadmin.local -r "$REALM" -q "ktadd -k /tmp/sshd.keytab host/127.0.0.1@$REALM" >/dev/null 2>&1 \
    || fail 'SSH keytab creation'
chmod 600 /tmp/client.keytab /tmp/sshd.keytab

useradd --create-home --shell /bin/sh "$USER_NAME" \
    || fail 'temporary SSH account creation'
TEMP_PASSWORD=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
printf '%s:%s\n' "$USER_NAME" "$TEMP_PASSWORD" | chpasswd >/dev/null 2>&1 \
    || fail 'temporary SSH account activation'
unset TEMP_PASSWORD

krb5kdc -n -r "$REALM" -P /tmp/kdc.pid >/tmp/kdc.log 2>&1 &
KDC_PID=$!
sleep 1
kill -0 "$KDC_PID" 2>/dev/null || fail 'KDC startup'

ssh-keygen -q -t ed25519 -N '' -f /tmp/ssh_host_ed25519_key \
    || fail 'sshd host key creation'
HOST_PUBLIC_KEY=$(ssh-keygen -y -f /tmp/ssh_host_ed25519_key)
printf '[127.0.0.1]:%s %s\n[kerberos-fixture]:%s %s\n' \
    "$SSH_PORT" "$HOST_PUBLIC_KEY" "$SSH_PORT" "$HOST_PUBLIC_KEY" > /tmp/known_hosts
unset HOST_PUBLIC_KEY

cat > /tmp/sshd_config <<EOF
AddressFamily inet
ListenAddress 127.0.0.1
Port $SSH_PORT
HostKey /tmp/ssh_host_ed25519_key
PidFile /tmp/sshd.pid
UsePAM no
PermitRootLogin no
AllowUsers $USER_NAME
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication no
HostbasedAuthentication no
AuthenticationMethods gssapi-with-mic
GSSAPIAuthentication yes
GSSAPICleanupCredentials no
GSSAPIStrictAcceptorCheck no
AuthorizedKeysFile none
StrictModes no
UseDNS no
X11Forwarding no
AllowTcpForwarding no
PermitTunnel no
LogLevel VERBOSE
EOF
KRB5_KTNAME=FILE:/tmp/sshd.keytab /usr/sbin/sshd -t -f /tmp/sshd_config \
    || fail 'sshd configuration validation'
KRB5_KTNAME=FILE:/tmp/sshd.keytab /usr/sbin/sshd -D -e -f /tmp/sshd_config >/tmp/sshd.log 2>&1 &
SSHD_PID=$!
sleep 1
if ! kill -0 "$SSHD_PID" 2>/dev/null; then
    sed -n '1,30p' /tmp/sshd.log >&2
    fail 'sshd startup'
fi

cat > "$SSH_CONFIG" <<EOF
Host kerberos-fixture
 HostName 127.0.0.1
 User $USER_NAME
 Port $SSH_PORT
 GSSAPIAuthentication yes
 GSSAPIDelegateCredentials no
 PreferredAuthentications gssapi-with-mic
 PubkeyAuthentication no
 PasswordAuthentication no
 KbdInteractiveAuthentication no
 NumberOfPasswordPrompts 0
 StrictHostKeyChecking yes
 UserKnownHostsFile /tmp/known_hosts
 GlobalKnownHostsFile /dev/null
 IdentityAgent none
 IdentityFile none
EOF

acquire_ticket() {
    kinit -k -t /tmp/client.keytab "$USER_NAME@$REALM" >/dev/null 2>&1 \
        || fail 'FILE-cache ticket acquisition'
    klist -s || fail 'FILE-cache ticket validation'
}

acquire_ticket
printf 'PASS isolated KDC ticket acquired into container FILE cache\n'

if ! ssh -vv -nT -F "$SSH_CONFIG" kerberos-fixture \
    "command -v codex; codex --version; printf terminal_gssapi_ok" \
    >/tmp/terminal.out 2>/tmp/terminal.err; then
    tail -n 80 /tmp/terminal.err >&2
    tail -n 40 /tmp/sshd.log >&2
    fail 'terminal SSH alias connection'
fi
grep -q terminal_gssapi_ok /tmp/terminal.out \
    || fail 'terminal SSH marker'
REMOTE_CODEX_PATH=$(sed -n '1p' /tmp/terminal.out)
[ "$REMOTE_CODEX_PATH" = "$CODEX_PATH" ] \
    || fail 'official Codex CLI is missing from the remote non-interactive PATH'
TERMINAL_ACCEPTS=$(accepted_count)
[ "$TERMINAL_ACCEPTS" -gt 0 ] || fail 'terminal GSSAPI acceptance log'
printf 'PASS terminal used alias, Codex PATH and fresh GSSAPI authentication\n'

mkdir -p "$STATE"
"$CLI" --data-dir "$STATE" --ssh-config "$SSH_CONFIG" --name kerberos-fixture \
    --json server add --addr kerberos-fixture \
    --remote-codex "$CODEX_PATH" --service-data-dir "$SERVICE_STATE" --proxy-mode direct --non-interactive \
    </dev/null >/tmp/server-add.json 2>/tmp/server-add.err \
    || {
        printf 'CLI server add failed (exit %s)\n' "$?" >&2
        cat /tmp/server-add.json /tmp/server-add.err >&2
        tail -n 30 /tmp/sshd.log >&2
        exit 1
    }
python3 - <<'PY'
import json
with open('/tmp/server-add.json', encoding='utf-8') as stream:
    result = json.load(stream)
payload = result.get('data', {})
server = payload.get('server')
if not server:
    raise SystemExit(f"RAW server add JSON: {json.dumps(result.get('error', result), sort_keys=True)}")
assert server['name'] == 'kerberos-fixture', server
PY
IDENTITY_BEFORE=$(service_identity "$STATE/state.sqlite3" kerberos-fixture) \
    || fail 'RAW service identity persistence'
ADD_ACCEPTS=$(accepted_count)
[ "$ADD_ACCEPTS" -gt "$TERMINAL_ACCEPTS" ] \
    || fail 'RAW server add did not create a new GSSAPI SSH connection'
printf 'PASS RAW installation and service handshake used GSSAPI\n'

raw_list() {
    "$CLI" --data-dir "$STATE" --ssh-config "$SSH_CONFIG" --name kerberos-fixture \
        --json server list </dev/null > "$1" 2>"$1.err" \
        || {
            printf 'CLI server list failed (exit %s)\n' "$?" >&2
            cat "$1" "$1.err" >&2
            tail -n 30 /tmp/sshd.log >&2
            exit 1
        }
}

check_list() {
    output=$1
    raw_list "$output"
    assert_server_list "$output" kerberos-fixture \
        || fail 'RAW server list did not report a ready connection'
    IDENTITY_AFTER=$(service_identity "$STATE/state.sqlite3" kerberos-fixture) \
        || fail 'RAW service identity after reconnect'
    [ "$IDENTITY_AFTER" = "$IDENTITY_BEFORE" ] \
        || fail 'RAW service identity changed during reconnect'
}

BEFORE=$(accepted_count)
check_list /tmp/server-list-1.json
AFTER_FIRST=$(accepted_count)
[ "$AFTER_FIRST" -gt "$BEFORE" ] \
    || fail 'first RAW reconnect did not create a fresh GSSAPI SSH connection'
printf 'PASS first RAW reconnect reached ready service with unchanged identity\n'

BEFORE=$AFTER_FIRST
check_list /tmp/server-list-2.json
AFTER_SECOND=$(accepted_count)
[ "$AFTER_SECOND" -gt "$BEFORE" ] \
    || fail 'second RAW reconnect did not create a fresh GSSAPI SSH connection'
printf 'PASS second RAW reconnect reached ready service with unchanged identity\n'

kdestroy || fail 'Kerberos FILE-cache ticket destruction'
if klist -s; then
    fail 'Kerberos credentials survived kdestroy'
fi
raw_list /tmp/server-list-no-ticket.json
python3 - /tmp/server-list-no-ticket.json <<'PY'
import json
import sys
from pathlib import Path

path = Path(sys.argv[1])
result = json.loads(path.read_text(encoding='utf-8'))
check = next(
    (entry for entry in result.get('data', {}).get('refresh', [])
     if entry['server'] == 'kerberos-fixture'),
    None,
)
assert check and check['status'] == 'auth_required', result
assert 'SSH/Kerberos authentication failed' in check['error'], check
assert 'SERVICE_START_FAILED' not in check['error'], check
stderr = path.with_suffix('.json.err').read_text(encoding='utf-8').lower()
assert 'password:' not in stderr, stderr
PY
[ "$(accepted_count)" -eq "$AFTER_SECOND" ] \
    || fail 'RAW authenticated without its Kerberos ticket'
[ "$(service_identity "$STATE/state.sqlite3" kerberos-fixture)" = "$IDENTITY_BEFORE" ] \
    || fail 'RAW lost its persisted service identity when authentication failed'
printf 'PASS RAW reported SSH/Kerberos authentication failure after kdestroy without password fallback\n'

acquire_ticket
check_list /tmp/server-list-renewed.json
AFTER_RENEWAL=$(accepted_count)
[ "$AFTER_RENEWAL" -gt "$AFTER_SECOND" ] \
    || fail 'RAW did not authenticate with the externally renewed ticket'
printf 'PASS RAW reconnected after external kinit with unchanged service identity\n'

DEV_PROFILE=$(python3 -c 'import json,os; print(json.loads(os.environ["RAW_DEV_ENV_JSON"])["REMOTE_CODEX_SSH_HOME"])')
DEV_DATA_DIR=$(python3 -c 'import json,os; print(json.loads(os.environ["RAW_DEV_ENV_JSON"])["REMOTE_CODEX_DATA_DIR"])')
DEV_CACHE=$(python3 -c 'import json,os; print(json.loads(os.environ["RAW_DEV_ENV_JSON"])["KRB5CCNAME"])')
mkdir -p "$DEV_PROFILE/.ssh" "$DEV_DATA_DIR" \
    "$DEV_PROFILE/preferences" "$DEV_PROFILE/codex" "$DEV_PROFILE/frontend"
cp "$SSH_CONFIG" "$DEV_PROFILE/.ssh/config"
cp /tmp/known_hosts "$DEV_PROFILE/.ssh/known_hosts"
chmod 700 "$DEV_PROFILE/.ssh"
chmod 600 "$DEV_PROFILE/.ssh/config" "$DEV_PROFILE/.ssh/known_hosts"
env -u KRB5_KTNAME KRB5_CONFIG="$KRB5_CONFIG" KRB5CCNAME="$DEV_CACHE" \
    kinit -k -t /tmp/client.keytab "$USER_NAME@$REALM" >/dev/null 2>&1 \
    || fail 'RAW Dev FILE-cache ticket acquisition'
env -u KRB5_KTNAME KRB5_CONFIG="$KRB5_CONFIG" KRB5CCNAME="$DEV_CACHE" \
    klist -s || fail 'RAW Dev FILE-cache ticket validation'
printf 'PASS Dev environment / CLI preserved isolated SSH and Kerberos environment\n'

dev_cli add /tmp/dev-add.json \
    || { printf 'RAW Dev server add failed (exit %s)\n' "$?" >&2; cat /tmp/dev-add.json /tmp/dev-add.json.err >&2; exit 1; }
python3 - <<'PY'
import json
with open('/tmp/dev-add.json', encoding='utf-8') as stream:
    result = json.load(stream)
server = result.get('data', {}).get('server')
if not server:
    raise SystemExit(f"RAW Dev server add JSON: {json.dumps(result.get('error', result), sort_keys=True)}")
assert server['name'] == 'dev', server
PY
IDENTITY_DEV=$(service_identity "$DEV_DATA_DIR/state.sqlite3" dev) \
    || fail 'RAW Dev service identity persistence'
[ "$IDENTITY_DEV" = "$IDENTITY_BEFORE" ] \
    || fail 'RAW Dev installed a different service identity'
DEV_AFTER_ADD=$(accepted_count)
[ "$DEV_AFTER_ADD" -gt "$AFTER_RENEWAL" ] \
    || fail 'RAW Dev server add did not create a new GSSAPI SSH connection'
printf 'PASS Dev environment / CLI add used the terminal alias and preserved service identity\n'

DEV_BEFORE_LIST=$(accepted_count)
dev_cli list /tmp/dev-list-1.json \
    || { printf 'RAW Dev server list failed (exit %s)\n' "$?" >&2; cat /tmp/dev-list-1.json /tmp/dev-list-1.json.err >&2; exit 1; }
assert_server_list /tmp/dev-list-1.json dev \
    || fail 'Dev environment / CLI list did not report a ready connection'
IDENTITY_DEV_AFTER=$(service_identity "$DEV_DATA_DIR/state.sqlite3" dev) \
    || fail 'RAW Dev identity after reconnect'
[ "$IDENTITY_DEV_AFTER" = "$IDENTITY_BEFORE" ] \
    || fail 'RAW Dev identity changed during reconnect'
DEV_AFTER_LIST=$(accepted_count)
[ "$DEV_AFTER_LIST" -gt "$DEV_BEFORE_LIST" ] \
    || fail 'RAW Dev server list did not authenticate with GSSAPI'
printf 'PASS Dev environment / CLI list reconnected with GSSAPI and unchanged identity\n'

restart_sshd
DEV_BEFORE_RESTARTED_LIST=$(accepted_count)
dev_cli list /tmp/dev-list-2.json \
    || { printf 'RAW Dev reconnect after sshd restart failed (exit %s)\n' "$?" >&2; cat /tmp/dev-list-2.json /tmp/dev-list-2.json.err >&2; exit 1; }
assert_server_list /tmp/dev-list-2.json dev \
    || fail 'Dev environment / CLI reconnect did not report a ready connection'
IDENTITY_DEV_RESTARTED=$(service_identity "$DEV_DATA_DIR/state.sqlite3" dev) \
    || fail 'RAW Dev identity after sshd restart'
[ "$IDENTITY_DEV_RESTARTED" = "$IDENTITY_BEFORE" ] \
    || fail 'RAW Dev identity changed after sshd restart'
DEV_AFTER_RESTARTED_LIST=$(accepted_count)
[ "$DEV_AFTER_RESTARTED_LIST" -gt "$DEV_BEFORE_RESTARTED_LIST" ] \
    || fail 'RAW Dev reconnect after sshd restart did not authenticate with GSSAPI'
printf 'PASS Dev environment / CLI reconnected after sshd restart with unchanged identity\n'

printf 'ACCEPTED_GSSAPI_CONNECTIONS=%s\n' "$DEV_AFTER_RESTARTED_LIST"
