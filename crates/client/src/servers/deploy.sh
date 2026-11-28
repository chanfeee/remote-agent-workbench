set -eu
umask 077
PATH=/usr/local/bin:/usr/bin:/bin
export PATH
test ! -L "$RC_ROOT"
test "$(stat -c %u:%a "$RC_ROOT")" = "$(id -u):700"
for RC_DIR in "$RC_ROOT/locks" "$RC_ROOT/runtimes" "$RC_ROOT/runtimes/service"; do
    test ! -L "$RC_DIR"
    mkdir -p "$RC_DIR"
    test "$(stat -c %a "$RC_DIR")" = 700
done
RC_STAGE=
cleanup() {
    RC_CLEANUP_STATUS=0
    if test -n "$RC_STAGE"; then rm -rf -- "$RC_STAGE" || RC_CLEANUP_STATUS=$?; fi
    rm -f -- "$RC_INCOMING" || RC_CLEANUP_STATUS=$?
    unlock_installation
    return "$RC_CLEANUP_STATUS"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

lock_installation "$RC_ROOT/locks/service-install.lock" "$RC_ROOT/locks/service-install.d"
test ! -L "$RC_INCOMING"
printf '%s  %s\n' "$RC_HASH" "$RC_INCOMING" | sha256sum --check --status
RC_TARGET="$RC_ROOT/runtimes/service/$RC_HASH"
test ! -L "$RC_TARGET"
if test -d "$RC_TARGET"; then
    printf '%s  %s\n' "$RC_HASH" "$RC_TARGET/remote-codex-server" | sha256sum --check --status
else
    RC_STAGE=$(mktemp -d "$RC_ROOT/runtimes/service/.stage-XXXXXX")
    cp -- "$RC_INCOMING" "$RC_STAGE/remote-codex-server"
    chmod 700 "$RC_STAGE/remote-codex-server"
    "$RC_STAGE/remote-codex-server" --version >/dev/null
    sync -f "$RC_STAGE" 2>/dev/null || sync
    mv -T "$RC_STAGE" "$RC_TARGET"
    RC_STAGE=
    sync -f "$RC_ROOT/runtimes/service" 2>/dev/null || sync
fi
printf 'REMOTE_CODEX_SERVICE_INSTALLED_V1\n'
