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
    mv() {
        # The fixture installs to a destination that does not exist.
        if test "$1" = -T; then shift; fi
        command mv "$@"
    }
fi

flock() {
    if test "$*" != "-w 15 9"; then exit 2; fi
    : > "$HOME/flock-called"
    if test -n "$RC_TEST_FLOCK_ERROR"; then
        printf 'flock: %s\n' "$RC_TEST_FLOCK_ERROR" >&2
    fi
    return 1
}

sync() {
    test -d "$RC_TEST_LOCK" || return 2
    if test "$#" -ne 0; then
        printf 'sync: invalid option\n' >&2
        return 1
    fi
    printf 'sync\n' >> "$HOME/sync-calls"
}

touch() {
    test -d "$RC_TEST_LOCK" || return 2
    command touch "$@"
}

RC_ROOT="$HOME/root"
mkdir "$RC_ROOT"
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
        tar -czf "$RC_ARCHIVE" -C "$RC_PACKAGE" bin codex-path codex-resources
        RC_SHA256=$(sha256sum "$RC_ARCHIVE")
        RC_SHA256=${RC_SHA256%% *}
        ;;
    key)
        RC_PUBLIC='ssh-ed25519 fixture'
        RC_REVOKE=0
        ;;
esac
