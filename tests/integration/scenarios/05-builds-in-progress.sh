#!/usr/bin/env bash
# A build that is running is never disturbed: `--apply` skips the directory,
# `--auto` waits for the build to finish.
source "$(dirname "$0")/../lib.sh"
fresh_home
new_project "$HOME/work/demo"
project_settings 'keep = 1' 'grace = "0 hours"' 'every = "always"'
build_four_variants

stamp_says_running() { [ "$(stamp)" = running ]; }

say "tidy --apply during a build"
export DEMO_SLEEP=25
build --features a &
build_process=$!
wait_until 120 build_is_running
output="$(cargo keep tidy --apply 2>&1)"
assert_contains "$output" 'skipped .*a cargo build is running here' "tidy --apply"
assert_contains "$output" 'Deleted 0 superseded variants' "tidy --apply"
assert_equal "$(bin_variants)" 4 "builds while the build runs"
wait "$build_process" || fail "the build failed"
assert_fresh build --features a

say "tidy --auto during a build"
export DEMO_SLEEP=26
build --features b &
build_process=$!
wait_until 120 build_is_running
cargo keep tidy --auto
kill -0 "$build_process" || fail "tidy --auto did not return while the build was running"
wait_until 60 stamp_says_running
assert_equal "$(bin_variants)" 4 "builds while the build runs"
wait "$build_process" || fail "the build failed"

say "it tidies once the build is done"
wait_until 120 stamp_reports_removal
assert_equal "$(bin_variants)" 1 "builds afterwards"
assert_fresh build --features b
assert_equal "$(./target/debug/demo)" "hello+b" "the binary"
