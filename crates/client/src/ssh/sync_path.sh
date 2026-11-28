sync_path() {
    command -v sync >/dev/null 2>&1 || return 0
    if RC_SYNC_ERROR=$(LC_ALL=C sync -f "$1" 2>&1); then return 0; fi
    case "$RC_SYNC_ERROR" in
        *"invalid option"*|*"unrecognized option"*|*"illegal option"*|*"usage:"*|*"Usage:"*|\
        *"Operation not supported"*|*"Not supported"*|*"Function not implemented"*|*"Invalid argument"*)
            return 0 ;;
    esac
    printf '%s\n' "$RC_SYNC_ERROR" >&2
    return 1
}
