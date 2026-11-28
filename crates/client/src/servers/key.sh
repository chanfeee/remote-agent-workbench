set -eu
umask 077
test ! -L "$HOME/.ssh"
mkdir -p "$HOME/.ssh"
test "$(stat -c %u "$HOME/.ssh")" = "$(id -u)"
test ! -L "$HOME/.ssh/authorized_keys"
RC_TEMP=
cleanup() {
    RC_CLEANUP_STATUS=0
    if test -n "$RC_TEMP"; then rm -f -- "$RC_TEMP" || RC_CLEANUP_STATUS=$?; fi
    unlock_installation
    return "$RC_CLEANUP_STATUS"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
lock_installation "$HOME/.ssh/.remote-codex-key.lock" "$HOME/.ssh/.remote-codex-key.d"
RC_KEYS="$HOME/.ssh/authorized_keys"
if test ! -e "$RC_KEYS"; then touch "$RC_KEYS"; fi
test -f "$RC_KEYS"
test "$(stat -c %u "$RC_KEYS")" = "$(id -u)"
if test "$RC_REVOKE" = 1; then
    RC_TEMP=$(mktemp "$HOME/.ssh/.remote-codex-key-XXXXXX")
    grep -Fvx -- "$RC_PUBLIC" "$RC_KEYS" > "$RC_TEMP" || test "$?" = 1
    chmod --reference="$RC_KEYS" "$RC_TEMP"
    mv -f -- "$RC_TEMP" "$RC_KEYS"
    RC_TEMP=
else
    if ! grep -Fx -- "$RC_PUBLIC" "$RC_KEYS" >/dev/null; then
        printf '\n%s\n' "$RC_PUBLIC" >> "$RC_KEYS"
    fi
fi
