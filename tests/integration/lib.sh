# shellcheck shell=bash
# Helpers shared by the scenarios. Source it first:
#
#   source "$(dirname "$0")/../lib.sh"
#
# A scenario is a bash script that exits non-zero when cargo-keep does
# something other than what the scenario says it does.

set -euo pipefail

SUITE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCENARIO="$(basename "$0" .sh)"
export PATH="$HOME/.cargo/bin:$PATH"

trap 'echo "FAILED $SCENARIO at line $LINENO: $BASH_COMMAND" >&2' ERR

say() { echo "[$SCENARIO] $*" >&2; }

fail() {
    echo "FAILED $SCENARIO: $*" >&2
    exit 1
}

assert_equal() { # <actual> <expected> <what>
    [ "$1" = "$2" ] || fail "$3: expected '$2', got '$1'"
}

assert_contains() { # <text> <extended regex> <what>
    grep -Eq -- "$2" <<<"$1" || fail "$3: no match for /$2/ in:
$1"
}

# Runs a command that must fail, and whose output must match the pattern.
fails_with() { # <extended regex> <command>...
    local pattern="$1" output status=0
    shift
    output="$("$@" 2>&1)" || status=$?
    [ "$status" -ne 0 ] || fail "'$*' succeeded, expected it to fail"
    assert_contains "$output" "$pattern" "output of '$*'"
}

wait_until() { # <seconds> <command>...
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        [ "$SECONDS" -lt "$deadline" ] || fail "gave up waiting for: $*"
        sleep 0.5
    done
}

# An empty home, with cargo-keep installed where `cargo install` puts it.
fresh_home() {
    # This deletes things in the home directory, so the harness has to say
    # that the one in use is disposable.
    [ "${CARGO_KEEP_THROWAWAY_HOME:-}" = "$HOME" ] || fail "$HOME is not marked as a throwaway home"
    cd "$HOME"
    sccache --stop-server >/dev/null 2>&1 || true
    chmod -R u+rwx "$HOME/.config" "$HOME/work" 2>/dev/null || true
    rm -rf "$HOME/.cargo" "$HOME/.config/cargo-keep" "$HOME/.cache/sccache" "$HOME/work"
    mkdir -p "$HOME/.cargo/bin" "$HOME/work"
    install -m 755 "$CARGO_KEEP_PACKAGE" "$HOME/.cargo/bin/cargo-keep"
    git config --global user.name "Alice"
    git config --global user.email "alice@example.invalid"
    git config --global init.defaultBranch main
}

# Copies the fixture project to the given directory and moves into it.
new_project() { # <directory>
    mkdir -p "$(dirname "$1")"
    cp -rL "$SUITE/fixture" "$1"
    chmod -R u+w "$1"
    cd "$1"
}

# Appends cargo-keep settings to the project's Cargo.toml.
project_settings() { # [--workspace] <line>...
    local table="package"
    if [ "$1" = "--workspace" ]; then
        table="workspace"
        shift
    fi
    printf '\n[%s.metadata.cargo-keep]\n' "$table" >>Cargo.toml
    printf '%s\n' "$@" >>Cargo.toml
}

build() { cargo build --offline --quiet "$@"; }

# The same binary built four ways, oldest first: no features, a, b, a and b.
# The pause keeps their build times a full second apart.
build_four_variants() {
    build
    sleep 1.1
    build --features a
    sleep 1.1
    build --features b
    sleep 1.1
    build --features a,b
}

# How many builds of the demo binary a profile directory holds. Cargo writes
# one `bin-demo.json` per build in either layout.
bin_variants() { # [profile directory]
    find "${1:-target/debug}" -name bin-demo.json | wc -l | tr -d ' '
}

has_bin_variants() { # <count> [profile directory]
    [ "$(bin_variants "${2:-target/debug}")" = "$1" ]
}

# `cargo <command>` must find everything already built.
assert_fresh() { # <cargo command> [arguments]...
    local output
    output="$(cargo "$@" --offline --verbose 2>&1)"
    if grep -Eq '^ +(Compiling|Dirty) ' <<<"$output"; then
        fail "cargo $* rebuilt something:
$output"
    fi
}

# `cargo <command>` must have to compile the demo binary again.
assert_rebuilds() { # <cargo command> [arguments]...
    local output
    output="$(cargo "$@" --offline --verbose 2>&1)"
    assert_contains "$output" '^ +Compiling demo ' "cargo $*"
}

# True while a cargo build holds a lock on the profile directory.
build_is_running() { # [profile directory]
    local name
    for name in .cargo-lock .cargo-build-lock .cargo-artifact-lock; do
        local lock="${1:-target/debug}/$name"
        if [ -f "$lock" ] && ! flock --nonblock "$lock" true; then
            return 0
        fi
    done
    return 1
}

# What the last automatic tidy wrote in the target directory.
stamp() { cat "${1:-target}/.cargo-keep-stamp" 2>/dev/null || true; }

stamp_reports_a_finished_run() { grep -q '^removed ' "${1:-target}/.cargo-keep-stamp" 2>/dev/null; }

stamp_reports_removal() { grep -q '^removed [1-9]' "${1:-target}/.cargo-keep-stamp" 2>/dev/null; }

# Makes a file look this much older, which is all cargo-keep looks at to
# decide whether an automatic run is due.
age_file() { # <file> <seconds>
    touch --date "@$(($(date +%s) - $2))" "$1"
}

# Moves the machine's clock forward.
advance_clock() { # <seconds>
    sudo date --set "@$(($(date +%s) + $1))" >/dev/null
}

# Every path under a directory with its size, inode and modification time.
tree_listing() { # <directory>
    find "$1" -printf '%p %y %s %i %T@\n' | sort
}

# One hash over the names and contents of everything under a directory.
content_hash() { # <directory>
    (
        cd "$1"
        find . -type f -print0 | sort -z | xargs -0 -r sha256sum
        find . ! -type f -printf '%p %y %l\n' | sort
    ) | sha256sum | cut -d ' ' -f 1
}

# A small ext4 filesystem in a file, mounted and owned by the current user.
small_disk() { # <megabytes> <mount point>
    local image
    image="/var/tmp/$(basename "$2").img"
    sudo umount "$2" 2>/dev/null || true
    sudo rm -f "$image"
    sudo truncate --size "${1}M" "$image"
    sudo mkfs.ext4 -q "$image"
    sudo mkdir -p "$2"
    sudo mount -o loop "$image" "$2"
    sudo chown "$(id -un)" "$2"
}

used_bytes() { df --output=used --block-size=1 "$1" | tail -1 | tr -d ' '; }
available_bytes() { df --output=avail --block-size=1 "$1" | tail -1 | tr -d ' '; }

# Fills the filesystem that holds the given path until not one more block can
# be written. One big file is not enough on ext4: delayed allocation reserves
# room for metadata while the file is written and hands it back afterwards, so
# the leftovers are taken a block at a time in files <path>.1, <path>.2, ...
fill_disk() { # <path of the filler file>
    local index=0
    dd if=/dev/zero of="$1" bs=1M 2>/dev/null || true
    sync
    while head -c 4096 /dev/zero >"$1.$index" 2>/dev/null; do
        index=$((index + 1))
        sync
    done
    sync
}

# True when a new file of one block cannot be written next to the given path.
disk_is_full() { # <path in the filesystem>
    local probe
    probe="$(dirname "$1")/.full-probe"
    if head -c 4096 /dev/zero >"$probe" 2>/dev/null && sync; then
        rm -f "$probe"
        return 1
    fi
    rm -f "$probe"
}
