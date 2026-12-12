#!/usr/bin/env bash
# The command line: help, version, and every way of calling it wrong.
source "$(dirname "$0")/../lib.sh"
fresh_home
cd "$HOME/work"

say "cargo finds the subcommand"
assert_equal "$(cargo keep --version)" "cargo-keep $EXPECTED_VERSION" "version"
assert_equal "$(cargo-keep --version)" "cargo-keep $EXPECTED_VERSION" "version, called directly"
assert_contains "$(cargo keep --help)" 'cargo keep init' "help"

say "a directory with no builds in it"
assert_contains "$(cargo keep status "$HOME/work" 2>&1)" 'No Cargo target directories found' "status"
assert_contains "$(cargo keep tidy --apply 2>&1)" 'No Cargo target directories found' "tidy"

say "mistakes are refused"
fails_with 'unknown command' cargo keep frobnicate
fails_with 'unknown option' cargo keep status --frobnicate
fails_with 'only works with `tidy`' cargo keep status --apply
fails_with 'only works with `tidy`' cargo keep status --auto
fails_with 'cannot be used together' cargo keep tidy --apply --auto
fails_with 'is not a directory' cargo keep tidy "$HOME/work/missing"
fails_with 'needs a value' cargo keep tidy --keep
fails_with 'keep must be at least 1' cargo keep tidy --keep 0
fails_with 'not a whole number' cargo keep tidy --keep many
fails_with 'does not start with a whole number' cargo keep tidy --grace soon
fails_with 'is not a unit' cargo keep tidy --grace '3 fortnights'
fails_with 'takes no arguments' cargo keep init here
fails_with 'takes no arguments' cargo keep uninstall here
