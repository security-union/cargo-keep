#!/usr/bin/env bash
# `cargo keep init`: the compiler wrapper, the git hooks, the per-project
# switch, an sccache that was there first, and `uninstall` putting it all back.
source "$(dirname "$0")/../lib.sh"
fresh_home

config="$HOME/.cargo/config.toml"
registry="$HOME/.config/cargo-keep"

compile_requests() {
    sccache --show-stats | sed -n 's/^Compile requests  *\([0-9][0-9]*\)$/\1/p'
}

say "a machine that already uses sccache, and a repository with its own hook"
printf '[build]\nrustc-wrapper = "sccache"\njobs = 2\n\n[net]\noffline = true\n' >"$config"
cp "$config" "$HOME/config.before"

new_project "$HOME/work/demo"
project_settings 'keep = 1' 'grace = "0 hours"' 'every = "always"'
printf 'target/\n' >.gitignore
git init --quiet
printf '#!/bin/sh\necho "the existing hook ran" >> "$HOME/hook.log"\n' >.git/hooks/post-commit
chmod +x .git/hooks/post-commit
cp .git/hooks/post-commit "$HOME/post-commit.before"
git add --all
git commit --quiet --message "start"
rm -f "$HOME/hook.log"

say "init"
output="$(cargo keep init 2>&1)"
assert_contains "$output" 'chained to +sccache' "init"
assert_contains "$(cat "$config")" "^rustc-wrapper = \"$HOME/.cargo/cargo-keep-rustc-wrapper\" # cargo-keep\$" "Cargo config"
assert_contains "$(cat "$config")" '^jobs = 2$' "Cargo config"
assert_equal "$(cat "$registry/projects")" "$HOME/work/demo" "enabled projects"
assert_equal "$(cat "$registry/wrapper")" "sccache" "chained wrapper"
for hook in post-commit post-checkout post-merge; do
    [ -x ".git/hooks/$hook" ] || fail "$hook is not installed"
    assert_contains "$(cat ".git/hooks/$hook")" 'cargo-keep" tidy --auto' "$hook"
done
assert_contains "$(cat .git/hooks/post-commit)" 'the existing hook ran' "the existing hook"

say "init again changes nothing"
cp "$config" "$HOME/config.after-init"
cp .git/hooks/post-commit "$HOME/post-commit.after-init"
cargo keep init >/dev/null 2>&1
cmp "$config" "$HOME/config.after-init"
cmp .git/hooks/post-commit "$HOME/post-commit.after-init"
assert_equal "$(cat "$registry/projects")" "$HOME/work/demo" "enabled projects"

say "a build goes through cargo-keep, then sccache, then rustc"
build
assert_equal "$(./target/debug/demo)" "hello" "the binary"
[ -f target/.cargo-keep-check ] || fail "the wrapper did not start a check"
[ "$(compile_requests)" -gt 0 ] || fail "sccache saw no compile requests"
# The one tidy this build started waits for the build's lock, trying every
# two seconds. Wait for its result, so that it cannot run between the builds
# below.
wait_until 120 stamp_reports_a_finished_run
first_run="$(stat --format %y target/.cargo-keep-stamp)"

say "the other builds of the same session do not start another check"
sleep 1.1
build --features a
sleep 1.1
build --features b
sleep 1.1
build --features a,b
sleep 3
assert_equal "$(bin_variants)" 4 "builds"
assert_equal "$(stat --format %y target/.cargo-keep-stamp)" "$first_run" "time of the last automatic run"

say "ten minutes later, a build starts a tidy by itself"
age_file target/.cargo-keep-check 660
echo '// edited' >>src/main.rs
build --features a,b
wait_until 120 stamp_reports_removal
assert_equal "$(bin_variants)" 1 "builds after the wrapper's tidy"
assert_fresh build --features a,b

say "git commit starts a tidy"
build
sleep 1.1
build --features a
assert_equal "$(bin_variants)" 3 "builds"
git commit --quiet --all --message "edit"
wait_until 120 has_bin_variants 1
assert_equal "$(cat "$HOME/hook.log")" "the existing hook ran" "the existing hook's log"

say "git checkout starts a tidy"
build
sleep 1.1
build --features b
assert_equal "$(bin_variants)" 3 "builds"
git checkout --quiet -b side
wait_until 120 has_bin_variants 1

say "the hooks also run in a git worktree"
git worktree add --quiet "$HOME/work/tree" -b tree
(
    cd "$HOME/work/tree"
    build_four_variants
    assert_equal "$(bin_variants)" 4 "builds in the worktree"
    git commit --quiet --allow-empty --message "in the worktree"
    wait_until 120 has_bin_variants 1
)

say "a project that did not run init is left alone"
(
    new_project "$HOME/work/bystander"
    project_settings 'keep = 1' 'grace = "0 hours"' 'every = "always"'
    build_four_variants
    sleep 5
    [ ! -e target/.cargo-keep-check ] || fail "the wrapper started a check in a project that is not enabled"
    [ ! -e target/.cargo-keep-stamp ] || fail "a tidy ran in a project that is not enabled"
    assert_equal "$(bin_variants)" 4 "builds in the bystander"
)

say "builds survive cargo-keep's own files being unreadable or garbage"
chmod 000 "$registry"
echo '// edited again' >>src/main.rs
build
chmod 755 "$registry"
cp "$registry/projects" "$HOME/projects.saved"
head --bytes 4096 /dev/urandom >"$registry/projects"
echo '// and again' >>src/main.rs
build
cp "$HOME/projects.saved" "$registry/projects"

say "commits and builds survive the cargo-keep binary disappearing"
mv "$HOME/.cargo/bin/cargo-keep" "$HOME/cargo-keep.moved"
git commit --quiet --allow-empty --message "without cargo-keep"
requests_before="$(compile_requests)"
echo '// built without cargo-keep' >>src/main.rs
build
[ "$(compile_requests)" -gt "$requests_before" ] || fail "sccache was not used without cargo-keep"
(
    new_project "$HOME/work/unrelated"
    build
)
mv "$HOME/cargo-keep.moved" "$HOME/.cargo/bin/cargo-keep"

say "a second project shares the wrapper"
(
    new_project "$HOME/work/second"
    git init --quiet
    cargo keep init >/dev/null 2>&1
)
assert_equal "$(sort "$registry/projects")" "$(printf '%s\n' "$HOME/work/demo" "$HOME/work/second")" "enabled projects"
cmp "$config" "$HOME/config.after-init"

say "uninstall in the first project keeps the wrapper for the second"
output="$(cargo keep uninstall 2>&1)"
assert_contains "$output" 'wrapper +kept' "uninstall"
cmp "$config" "$HOME/config.after-init"
cmp .git/hooks/post-commit "$HOME/post-commit.before"
[ ! -e .git/hooks/post-checkout ] || fail "post-checkout is still there"
[ ! -e .git/hooks/post-merge ] || fail "post-merge is still there"
assert_equal "$(cat "$registry/projects")" "$HOME/work/second" "enabled projects"

say "uninstall in the last project restores Cargo's config to the byte"
(cd "$HOME/work/second" && cargo keep uninstall >/dev/null 2>&1)
cmp "$config" "$HOME/config.before"
assert_equal "$(cat "$registry/projects")" "" "enabled projects"
[ ! -e "$registry/wrapper" ] || fail "the chained wrapper file is still there"

say "after that, cargo-keep can be removed and builds go on with sccache"
rm "$HOME/.cargo/bin/cargo-keep"
requests_before="$(compile_requests)"
echo '// one last edit' >>src/main.rs
build
assert_equal "$(./target/debug/demo)" "hello" "the binary"
[ "$(compile_requests)" -gt "$requests_before" ] || fail "sccache is no longer the wrapper"

say "init on a machine with no Cargo config, outside git"
fresh_home
new_project "$HOME/work/bare"
output="$(cargo keep init 2>&1)"
assert_contains "$output" 'not a git repository' "init outside git"
build
[ -f target/.cargo-keep-check ] || fail "the wrapper did not start a check"

say "another tool's workspace wrapper still works, whatever it is called"
printf '#!/bin/sh\necho called >>"$HOME/workspace-wrapper.log"\nexec "$@"\n' >"$HOME/some-other-tool"
chmod +x "$HOME/some-other-tool"
rm -f "$HOME/workspace-wrapper.log"
echo '// edited' >>src/main.rs
RUSTC_WORKSPACE_WRAPPER="$HOME/some-other-tool" build
[ -s "$HOME/workspace-wrapper.log" ] || fail "the workspace wrapper was not called"
assert_equal "$(./target/debug/demo)" "hello" "the binary"

cargo keep uninstall >/dev/null 2>&1
assert_equal "$(cat "$config")" "" "Cargo config after uninstall"
[ ! -e "$HOME/.cargo/cargo-keep-rustc-wrapper" ] || fail "the wrapper script is still there"
build --features a
