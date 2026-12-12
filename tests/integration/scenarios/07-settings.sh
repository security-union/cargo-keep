#!/usr/bin/env bash
# Where the numbers come from: option, environment, Cargo.toml, default.
source "$(dirname "$0")/../lib.sh"
fresh_home

rule() { cargo keep tidy "$@" 2>&1 | grep '^Rule'; }

say "defaults"
new_project "$HOME/work/plain"
build
assert_contains "$(rule)" '^Rule: keep the newest 4 variants .* last 1 day\.$' "default rule"

say "the package table"
new_project "$HOME/work/package"
project_settings 'keep = 3' 'grace = "7 days"   # a comment'
build
assert_contains "$(rule)" 'from its Cargo.toml: keep the newest 3 variants .* last 7 days\.$' "package rule"

say "the workspace table wins over the package table"
project_settings --workspace 'keep = 6'
assert_contains "$(rule)" 'newest 6 variants .* last 7 days\.$' "workspace rule"

say "the environment wins over Cargo.toml, an option wins over both"
export CARGO_KEEP_KEEP=2 CARGO_KEEP_GRACE='2 weeks'
assert_contains "$(rule)" 'newest 2 variants .* last 14 days\.$' "environment rule"
assert_contains "$(rule --keep 1 --grace 36)" 'newest variant of each crate target, and anything built in the last 36 hours\.$' "option rule"
unset CARGO_KEEP_KEEP CARGO_KEEP_GRACE

say "the Cargo.toml numbers are the ones used to delete"
new_project "$HOME/work/three"
project_settings 'keep = 3' 'grace = "0 hours"'
build_four_variants
cargo keep tidy --apply >/dev/null 2>&1
assert_equal "$(bin_variants)" 3 "builds with keep = 3"

say "a typo stops the delete instead of falling back to defaults"
new_project "$HOME/work/typo"
project_settings 'kep = 1' 'grace = "0 hours"'
build_four_variants
fails_with 'unknown cargo-keep setting `kep`' cargo keep tidy --apply
assert_equal "$(bin_variants)" 4 "builds after a refused tidy"
CARGO_KEEP_DETACHED=1 cargo keep tidy --auto --every always
assert_equal "$(bin_variants)" 4 "builds after a refused automatic tidy"

say "so does a bad value in the environment"
new_project "$HOME/work/bad-environment"
build_four_variants
CARGO_KEEP_GRACE=soon fails_with 'CARGO_KEEP_GRACE' cargo keep tidy --apply --keep 1
assert_equal "$(bin_variants)" 4 "builds after a refused tidy"

say "every = never switches automatic runs off"
new_project "$HOME/work/never"
project_settings 'keep = 1' 'grace = "0 hours"' 'every = "never"'
build_four_variants
cargo keep tidy --auto
sleep 5
assert_equal "$(stamp)" "" "stamp"
assert_equal "$(bin_variants)" 4 "builds"

say "unless this one run says otherwise"
cargo keep tidy --auto --every always
wait_until 120 stamp_reports_removal
assert_equal "$(bin_variants)" 1 "builds"

say "by default an automatic run happens once a day"
new_project "$HOME/work/daily"
project_settings 'keep = 1' 'grace = "0 hours"'
build_four_variants
cargo keep tidy --auto
wait_until 120 stamp_reports_removal
assert_equal "$(bin_variants)" 1 "builds after the first run"
build
sleep 1.1
build --features a
assert_equal "$(bin_variants)" 3 "builds made since"
cargo keep tidy --auto
sleep 5
assert_equal "$(bin_variants)" 3 "builds after a run that was not due"
age_file target/.cargo-keep-stamp $((25 * 3600))
cargo keep tidy --auto
wait_until 120 has_bin_variants 1
