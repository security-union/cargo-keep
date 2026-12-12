#!/usr/bin/env bash
# Runs the scenarios that need no virtual machine, in a home directory that is
# created for the run and removed afterwards. Start it from the shell in
# ./on-host.nix.
#
# Left out: 04 moves the system clock, 08 and 09 make and mount filesystems.
set -euo pipefail

suite="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$(mktemp -d)" && pwd -P)"
# Everything below deletes only inside this new, empty directory.
[ -d "$root" ] && [ "$root" != / ] && [ -z "$(ls -A "$root")" ] || {
    echo "mktemp did not give a new empty directory: $root" >&2
    exit 1
}

export HOME="$root/home"
export CARGO_KEEP_THROWAWAY_HOME="$HOME"
export CARGO_NET_OFFLINE=true
export GIT_CONFIG_NOSYSTEM=1
# A port and cache of its own, so a sccache already running is left alone.
export SCCACHE_SERVER_PORT=4327
export SCCACHE_DIR="$HOME/.cache/sccache"
unset CARGO_HOME CARGO_TARGET_DIR RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER XDG_CONFIG_HOME
mkdir -p "$HOME"
trap 'sccache --stop-server >/dev/null 2>&1 || true; chmod -R u+w "$root"; rm -rf "$root"' EXIT

for scenario in 01 02 03 05 06 07 10; do
    script="$(echo "$suite/scenarios/$scenario"-*.sh)"
    echo "== $(basename "$script" .sh)"
    bash "$script"
done
echo "all scenarios passed"
