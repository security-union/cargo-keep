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

# A scenario that hangs fails after this long, and first shows what was
# running, so the hang can be read from the log.
scenario_seconds=600

# Jobs get a process group of their own, so a hung scenario can be stopped
# with everything it started in the foreground.
set -m
for scenario in 01 02 03 05 06 07 10; do
    script="$(echo "$suite/scenarios/$scenario"-*.sh)"
    name="$(basename "$script" .sh)"
    echo "== $name"
    bash "$script" &
    scenario_pid=$!
    deadline=$((SECONDS + scenario_seconds))
    while kill -0 "$scenario_pid" 2>/dev/null && [ "$SECONDS" -lt "$deadline" ]; do
        sleep 1
    done
    if kill -0 "$scenario_pid" 2>/dev/null; then
        echo "$name did not finish in $scenario_seconds seconds. Processes still running:" >&2
        # The whole command line, so a cargo-keep tidy is told from a wrapper call.
        # shellcheck disable=SC2009
        ps -axo pid,ppid,pgid,etime,command | grep -E 'PID|[c]argo|[s]ccache|[r]ustc' >&2 || true
        kill -- -"$scenario_pid" 2>/dev/null || true
        exit 1
    fi
    wait "$scenario_pid"
done
echo "all scenarios passed"
