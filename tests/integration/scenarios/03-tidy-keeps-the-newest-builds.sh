#!/usr/bin/env bash
# The core promise: superseded builds go, the newest stay, and Cargo finds
# the ones that stayed fresh.
source "$(dirname "$0")/../lib.sh"
fresh_home
new_project "$HOME/work/demo"
build_four_variants
assert_equal "$(bin_variants)" 4 "builds before"

say "keep the newest two of four"
output="$(cargo keep tidy --apply --keep 2 --grace 0 2>&1)"
assert_contains "$output" 'Deleted [1-9][0-9]* superseded variants' "tidy --apply"
assert_equal "$(bin_variants)" 2 "builds after"
[ -x target/debug/demo ] || fail "the final binary is gone"

say "the two newest are still fresh"
assert_fresh build --features a,b
assert_fresh build --features b
assert_equal "$(./target/debug/demo)" "hello+b" "the binary"

say "the two oldest build again, and work"
assert_rebuilds build
assert_equal "$(./target/debug/demo)" "hello" "the binary"
assert_rebuilds build --features a
assert_equal "$(./target/debug/demo)" "hello+a" "the binary"

say "a second run has nothing left to do"
cargo keep tidy --apply --keep 4 --grace 0 >/dev/null 2>&1
output="$(cargo keep tidy --apply --keep 4 --grace 0 2>&1)"
assert_contains "$output" 'Deleted 0 superseded variants' "second tidy"

say "release builds are tidied the same way"
build --release
sleep 1.1
build --release --features a
assert_equal "$(bin_variants target/release)" 2 "release builds before"
cargo keep tidy --apply --keep 1 --grace 0 >/dev/null 2>&1
assert_equal "$(bin_variants target/release)" 1 "release builds after"
assert_fresh build --release --features a

say "check output and build output are kept side by side"
new_project "$HOME/work/checked"
build --features a
sleep 1.1
cargo check --offline --quiet --features a
sleep 1.1
cargo check --offline --quiet --features b
sleep 1.1
build --features b
cargo keep tidy --apply --keep 1 --grace 0 >/dev/null 2>&1
assert_fresh build --features b
assert_fresh check --features b
assert_rebuilds build --features a

say "a target directory that lives away from its project"
new_project "$HOME/work/elsewhere-source"
export CARGO_TARGET_DIR="$HOME/work/elsewhere/shared-target"
build_four_variants
assert_equal "$(bin_variants "$CARGO_TARGET_DIR/debug")" 4 "builds before"
cargo keep tidy --apply --keep 1 --grace 0 "$HOME/work/elsewhere" >/dev/null 2>&1
assert_equal "$(bin_variants "$CARGO_TARGET_DIR/debug")" 1 "builds after"
assert_fresh build --features a,b
