#!/bin/bash
# Compatibility entry point. Smart Build owns compilation, signing and publication.
set -euo pipefail
cd "$(dirname "$0")/../.."
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == Darwin ]] || fail 'This app can only be built on macOS.'
command -v smart-build >/dev/null || fail 'Install the Smart Build revision in SmartBuild.lock (see README.md).'
case "$*" in
    --plan|--stage|--check|--verify) ;;
    ''|--adopt|--force)
        [[ ! -e 'Bookmark Cleaner.app' && ! -L 'Bookmark Cleaner.app' ]] ||
            fail 'Move the previous Bookmark Cleaner.app to a safe location before installing BomaklC.'
        if pgrep -x 'bookmark-review|bomaklc' >/dev/null; then
            fail 'Quit BomaklC or Bookmark Cleaner before updating.'
        else
            [[ $? -eq 1 ]] || fail 'Cannot check whether Bookmark Cleaner is running.'
        fi
        ;;
    *) fail 'Expected no arguments or one of --plan, --stage, --check, --verify, --adopt, --force.' ;;
esac
exec smart-build --config SmartBuild.toml "$@"
