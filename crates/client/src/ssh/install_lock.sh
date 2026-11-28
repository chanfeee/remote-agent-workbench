RC_INSTALL_LOCK=
lock_installation() {
    if command -v flock >/dev/null 2>&1; then
        exec 9> "$1"
        if RC_LOCK_ERROR=$(LC_ALL=C flock -w 15 9 2>&1); then return; fi
        # util-linux reports syscall errors on stderr and contention silently.
        test -n "$RC_LOCK_ERROR" || exit 75
        exec 9>&-
    fi

    RC_LOCK_DIR=$2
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

unlock_installation() {
    if test -n "$RC_INSTALL_LOCK"; then rmdir -- "$RC_INSTALL_LOCK"; fi
}
