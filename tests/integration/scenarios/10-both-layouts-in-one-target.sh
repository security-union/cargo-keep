#!/usr/bin/env bash
# A target directory that an older Cargo filled and a newer Cargo took over.
source "$(dirname "$0")/../lib.sh"

if [ -z "${OLDER_TOOLCHAIN:-}" ]; then
    say "this machine has one Cargo; nothing to do"
    exit 0
fi

fresh_home
new_project "$HOME/work/demo"

say "four builds with the older Cargo"
(
    export PATH="$OLDER_TOOLCHAIN/bin:$PATH"
    build_four_variants
)
[ -d target/debug/.fingerprint ] || fail "the older Cargo did not write .fingerprint"
assert_equal "$(bin_variants)" 4 "builds by the older Cargo"

say "four more with the newer one"
sleep 1.1
build_four_variants
[ -d target/debug/build/demo ] || fail "the newer Cargo did not write build/demo"
assert_equal "$(bin_variants)" 8 "builds by both"

say "the newer builds supersede the older ones"
cargo keep tidy --apply --keep 2 --grace 0 >/dev/null 2>&1
assert_equal "$(bin_variants)" 2 "builds after"
assert_equal "$(bin_variants target/debug/build/demo)" 2 "builds in the newer layout"
assert_equal "$(find target/debug/deps -name 'demo-*' | wc -l | tr -d ' ')" 0 "older-layout files of the demo binary"
assert_fresh build --features a,b
assert_fresh build --features b
assert_equal "$(./target/debug/demo)" "hello+b" "the binary"
