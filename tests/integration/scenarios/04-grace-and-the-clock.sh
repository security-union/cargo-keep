#!/usr/bin/env bash
# The grace period, tested by moving the machine's clock.
source "$(dirname "$0")/../lib.sh"
fresh_home
new_project "$HOME/work/demo"
build_four_variants

say "fresh builds are inside the default 24 hours"
output="$(cargo keep tidy --apply --keep 1 2>&1)"
assert_contains "$output" 'Deleted 0 superseded variants' "tidy right after building"
assert_equal "$(bin_variants)" 4 "builds"

say "25 hours later, a longer grace still protects them"
advance_clock $((25 * 3600))
output="$(cargo keep tidy --apply --keep 1 --grace '2 days' 2>&1)"
assert_contains "$output" 'Deleted 0 superseded variants' "tidy with --grace '2 days'"
output="$(CARGO_KEEP_GRACE='1 week' cargo keep tidy --apply --keep 1 2>&1)"
assert_contains "$output" 'Deleted 0 superseded variants' "tidy with CARGO_KEEP_GRACE"
assert_equal "$(bin_variants)" 4 "builds"

say "the default grace has run out"
cargo keep tidy --apply --keep 1 >/dev/null 2>&1
assert_equal "$(bin_variants)" 1 "builds"
assert_fresh build --features a,b
