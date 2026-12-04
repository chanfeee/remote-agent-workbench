sync_paths_supported() {
    # Older implementations may ignore operands and sync the whole filesystem.
    LC_ALL=C sync --help 2>&1 | grep -q -- '--data'
}

sync_file() {
    if RC_SYNC_ERROR=$(LC_ALL=C sync -- "$1" 2>&1); then return 0; fi
    RC_SYNC_REASON=${RC_SYNC_ERROR##*: }
    case "$RC_SYNC_REASON" in
        "Operation not supported"|"Not supported"|"Function not implemented"|"Invalid argument")
            return 0 ;;
    esac
    printf '%s\n' "$RC_SYNC_ERROR" >&2
    return 1
}

sync_path() {
    sync_paths_supported || return 0
    for RC_SYNC_PATH do
        sync_file "$RC_SYNC_PATH" || return
    done
}

sync_tree_entries() {
    for RC_SYNC_ENTRY in "$1"/* "$1"/.[!.]* "$1"/..?*; do
        if test -L "$RC_SYNC_ENTRY"; then
            continue
        elif test -d "$RC_SYNC_ENTRY"; then
            sync_tree_entries "$RC_SYNC_ENTRY" || return
        elif test -f "$RC_SYNC_ENTRY"; then
            sync_file "$RC_SYNC_ENTRY" || return
        fi
    done
    sync_file "$1"
}

sync_tree() {
    sync_paths_supported || return 0
    sync_tree_entries "$1"
}
