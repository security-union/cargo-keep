#!/usr/bin/env bash
# `status` and `tidy` without --apply leave every file exactly as it was.
source "$(dirname "$0")/../lib.sh"
fresh_home
new_project "$HOME/work/demo"
build_four_variants

say "this Cargo writes the $EXPECTED_LAYOUT layout"
if [ "$EXPECTED_LAYOUT" = older ]; then
    [ -d target/debug/.fingerprint ] || fail "expected target/debug/.fingerprint"
else
    [ ! -e target/debug/.fingerprint ] || fail "did not expect target/debug/.fingerprint"
    [ -d target/debug/build/demo ] || fail "expected target/debug/build/demo"
fi
assert_equal "$(bin_variants)" 4 "builds of the demo binary"

before="$(tree_listing "$HOME/work")"

say "status, from the home directory by default"
output="$(cd "$HOME" && cargo keep status 2>&1)"
assert_contains "$output" 'work/demo/target' "status"
assert_contains "$output" 'Nothing was deleted' "status"

say "dry runs, with the most aggressive rule there is"
output="$(cargo keep tidy --keep 1 --grace 0 --groups 2>&1)"
assert_contains "$output" 'Dry run. Nothing was deleted' "tidy"
assert_contains "$output" 'CRATE TARGET' "tidy --groups"
cargo keep status --keep 1 --grace 0 . >/dev/null 2>&1

assert_equal "$(tree_listing "$HOME/work")" "$before" "files after status and dry runs"
