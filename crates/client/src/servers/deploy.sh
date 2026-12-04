set -eu
umask 077
PATH=/usr/local/bin:/usr/bin:/bin
export PATH
test ! -L "$RC_ROOT" || { echo 'RAW service data directory must not be a symbolic link' >&2; exit 1; }
test "$(stat -c %u:%a "$RC_ROOT")" = "$(id -u):700" ||
    { echo 'RAW service data directory must be owned by the SSH user and have mode 700' >&2; exit 1; }
for RC_DIR in "$RC_ROOT/runtimes" "$RC_ROOT/runtimes/service"; do
    test ! -L "$RC_DIR" || { printf 'RAW service directory must not be a symbolic link: %s\n' "$RC_DIR" >&2; exit 1; }
    if test ! -d "$RC_DIR"; then
        mkdir -p "$RC_DIR"
        sync_path "${RC_DIR%/*}"
    fi
    test "$(stat -c %a "$RC_DIR")" = 700 ||
        { printf 'RAW service directory must have mode 700: %s\n' "$RC_DIR" >&2; exit 1; }
done
RC_STAGE=
cleanup() {
    RC_CLEANUP_STATUS=0
    if test -n "$RC_STAGE"; then rm -rf -- "$RC_STAGE" || RC_CLEANUP_STATUS=$?; fi
    rm -f -- "$RC_INCOMING" || RC_CLEANUP_STATUS=$?
    return "$RC_CLEANUP_STATUS"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

test ! -L "$RC_INCOMING" || { echo 'RAW service upload must not be a symbolic link' >&2; exit 1; }
printf '%s  %s\n' "$RC_HASH" "$RC_INCOMING" | sha256sum --check --status ||
    { RC_STATUS=$?; echo 'RAW service upload checksum verification failed' >&2; exit "$RC_STATUS"; }
RC_TARGET="$RC_ROOT/runtimes/service/$RC_HASH"
verify_target() {
    test ! -L "$RC_TARGET" && test -d "$RC_TARGET" ||
        { printf 'RAW service installation must be a directory and cannot be a symbolic link: %s\n' "$RC_TARGET" >&2; return 1; }
    printf '%s  %s\n' "$RC_HASH" "$RC_TARGET/remote-codex-server" | sha256sum --check --status ||
        { RC_STATUS=$?; echo 'RAW installed service checksum verification failed' >&2; return "$RC_STATUS"; }
    sync_path "$RC_ROOT/runtimes/service"
}
if test -e "$RC_TARGET" || test -L "$RC_TARGET"; then
    verify_target
else
    find "$RC_ROOT/runtimes/service" -ignore_readdir_race -maxdepth 1 -type d -name '.stage-*' -mmin +60 -exec rm -rf -- {} +
    RC_STAGE=$(mktemp -d "$RC_ROOT/runtimes/service/.stage-XXXXXX")
    cp -- "$RC_INCOMING" "$RC_STAGE/remote-codex-server"
    chmod 700 "$RC_STAGE/remote-codex-server"
    "$RC_STAGE/remote-codex-server" --version >/dev/null
    sync_path "$RC_STAGE/remote-codex-server" "$RC_STAGE"
    if mv -T "$RC_STAGE" "$RC_TARGET" 2>/dev/null; then
        RC_STAGE=
        sync_path "$RC_ROOT/runtimes/service"
    else
        verify_target
    fi
fi
printf 'REMOTE_CODEX_SERVICE_INSTALLED_V1\n'
