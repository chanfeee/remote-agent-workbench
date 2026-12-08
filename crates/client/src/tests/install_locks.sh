set -eu
umask 077
PATH=/usr/local/bin:/usr/bin:/bin
export PATH

# Adapt the Linux-only utility options used by the installers on macOS.
if test "$RC_TEST_OS" = macos; then
    stat() {
        case "$2" in
            %a) shift 2; command stat -f '%Lp' "$@" ;;
            %u) shift 2; command stat -f '%u' "$@" ;;
            %u:%a) shift 2; command stat -f '%u:%Lp' "$@" ;;
        esac
    }
    sha256sum() {
        if test "$1" = --check; then
            shift 2
            command shasum -a 256 -c -s "$@"
        else
            command shasum -a 256 "$@"
        fi
    }
    xargs() { command xargs -0 shasum -a 256; }
    find() (
        RC_FIND_ROOT=$1
        shift
        if test "$1" = -ignore_readdir_race; then shift; fi
        command find "$RC_FIND_ROOT" "$@"
    )
fi

mv() {
    if test "$1" = -T; then
        if test "$RC_TEST_RACE" = 1; then
            # Publish an identical candidate after the target existence check.
            cp -R -- "$2" "$2-winner" || return
            command mv "$2-winner" "$3" || return
            : > "$HOME/race-published"
        fi
        if test "$RC_TEST_OS" = macos; then
            shift
            # BSD mv would move the source inside the winning directory.
            if test -d "$2"; then return 1; fi
        fi
    fi
    command mv "$@"
}

flock() {
    : > "$HOME/flock-called"
    if test "$RC_TEST_FLOCK_ERROR" = hang; then
        command sleep 15
    elif test -n "$RC_TEST_FLOCK_ERROR"; then
        printf 'flock: %s\n' "$RC_TEST_FLOCK_ERROR" >&2
    fi
    return 1
}

sync() {
    if test "$#" -eq 1 && test "$1" = --help; then
        if test "$RC_TEST_SYNC_FAIL_AT" = unsupported; then
            printf 'Usage: sync\n'
        else
            printf '  -d, --data  sync file data\n'
        fi
        return 0
    fi
    if test "${1:-}" = -f; then
        : > "$HOME/syncfs-called"
        return 2
    fi
    if test "$#" -ne 2 || test "$1" != --; then
        : > "$HOME/global-sync-called"
        return 2
    fi
    printf '%s\n' "$2" >> "$HOME/sync-calls"
    if test "$2" = "$HOME/$RC_TEST_TARGET_PARENT"; then
        RC_TEST_SYNC_PHASE=after
    elif test -f "$2"; then
        RC_TEST_SYNC_PHASE=file
    else
        RC_TEST_SYNC_PHASE=directory
    fi
    case "$RC_TEST_SYNC_FAIL_AT" in
        all|"$RC_TEST_SYNC_PHASE")
            printf "sync: error syncing '%s': %s\n" "$2" "$RC_TEST_SYNC_ERROR" >&2
            return 1 ;;
    esac
}

RC_ROOT="$HOME/root"
mkdir -p "$RC_ROOT"
case "$RC_TEST_FIXTURE" in
    service)
        RC_INCOMING="$RC_ROOT/incoming"
        printf '#!/bin/sh\nexit 0\n' > "$RC_INCOMING"
        RC_HASH=$(sha256sum "$RC_INCOMING")
        RC_HASH=${RC_HASH%% *}
        ;;
    runtime)
        RC_VERSION=1.2.3
        RC_OPERATION=fixture
        RC_ARCHIVE="$RC_ROOT/incoming"
        RC_PACKAGE="$HOME/package"
        mkdir -p "$RC_PACKAGE/bin" "$RC_PACKAGE/codex-path" "$RC_PACKAGE/codex-resources"
        for RC_PROGRAM in bin/codex bin/codex-code-mode-host codex-path/rg codex-resources/bwrap; do
            printf '#!/bin/sh\nprintf "codex-cli 1.2.3\\n"\n' > "$RC_PACKAGE/$RC_PROGRAM"
            chmod 700 "$RC_PACKAGE/$RC_PROGRAM"
        done
        if ! test -f "$HOME/package.tar.gz"; then
            tar -czf "$HOME/package.tar.gz" -C "$RC_PACKAGE" bin codex-path codex-resources
        fi
        cp "$HOME/package.tar.gz" "$RC_ARCHIVE"
        RC_SHA256=$(sha256sum "$RC_ARCHIVE")
        RC_SHA256=${RC_SHA256%% *}
        ;;
esac

RC_FIXTURE_PARENT="$HOME/$RC_TEST_TARGET_PARENT"
if test "${RC_TEST_FIRST_INSTALL:-0}" = 0; then
    mkdir -p "$RC_FIXTURE_PARENT/$RC_TEST_STAGE_PREFIX-active" "$RC_FIXTURE_PARENT/$RC_TEST_STAGE_PREFIX-abandoned"
    touch -t 200001010000 "$RC_FIXTURE_PARENT/$RC_TEST_STAGE_PREFIX-abandoned"
fi
