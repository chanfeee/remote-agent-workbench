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
RC_INSTALL_LOCK=
cleanup() {
    if test -n "$RC_INSTALL_LOCK"; then rmdir -- "$RC_INSTALL_LOCK"; fi
    if test -n "$RC_STAGE"; then rm -rf -- "$RC_STAGE"; fi
    rm -f -- "$RC_INCOMING"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

lock_installation() {
    if command -v flock >/dev/null 2>&1; then
        exec 9<> "$RC_ROOT/locks/service-install.lock"
        if RC_LOCK_ERROR=$(LC_ALL=C flock -w 15 9 2>&1); then return; fi
        # util-linux uses the same exit status for several flock syscall errors.
        case "$RC_LOCK_ERROR" in
            *": Operation not supported"|*": Function not implemented") ;;
            *)
                if test -n "$RC_LOCK_ERROR"; then printf '%s\n' "$RC_LOCK_ERROR" >&2; fi
                exit 75
                ;;
        esac
    fi

    RC_LOCK_DIR="$RC_ROOT/locks/service-install.d"
    RC_RETRIES=15
    until RC_LOCK_ERROR=$(LC_ALL=C mkdir -- "$RC_LOCK_DIR" 2>&1); do
        case "$RC_LOCK_ERROR" in
            *": File exists") test "$RC_RETRIES" -gt 0 || exit 75 ;;
            *) printf '%s\n' "$RC_LOCK_ERROR" >&2; exit 75 ;;
        esac
        sleep 1
        RC_RETRIES=$((RC_RETRIES - 1))
    done
    RC_INSTALL_LOCK=$RC_LOCK_DIR
}
lock_installation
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
    sync -f "$RC_STAGE"
    mv -T "$RC_STAGE" "$RC_TARGET"
    RC_STAGE=
    sync -f "$RC_ROOT/runtimes/service"
fi
printf 'REMOTE_CODEX_SERVICE_INSTALLED_V1\n'
