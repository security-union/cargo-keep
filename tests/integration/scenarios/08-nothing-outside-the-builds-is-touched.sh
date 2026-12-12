#!/usr/bin/env bash
# The destructive part. Each case sets a trap for a tool that deletes files,
# then runs the most aggressive tidy there is: keep 1, no grace.
source "$(dirname "$0")/../lib.sh"
fresh_home

tidy_hard() { cargo keep tidy --apply --keep 1 --grace 0 "$@"; }

say "a folder that is named target and looks like Cargo's, but is not"
lookalike="$HOME/work/photos/target"
mkdir -p "$lookalike/debug/deps" "$lookalike/debug/.fingerprint/holiday-0123456789abcdef" \
    "$lookalike/debug/incremental/holiday-1a2b3c4d5e6f7"
for stamp_file in "$lookalike/debug/deps/libholiday-0123456789abcdef.rlib" \
    "$lookalike/debug/deps/libholiday-fedcba9876543210.rlib" \
    "$lookalike/debug/.fingerprint/holiday-0123456789abcdef/lib-holiday.json"; do
    echo "not a build" >"$stamp_file"
    touch --date '30 days ago' "$stamp_file"
done
before="$(content_hash "$HOME/work/photos")"
tidy_hard "$HOME/work" >/dev/null 2>&1
assert_equal "$(content_hash "$HOME/work/photos")" "$before" "the lookalike folder"

say "symlinks out of a real target directory, dressed up as superseded builds"
precious="$HOME/work/precious"
mkdir -p "$precious/fingerprint" "$precious/out" "$precious/nested"
echo '{"rustc":1}' >"$precious/fingerprint/bin-demo.json"
echo 'x' >"$precious/fingerprint/bin-demo"
echo 'x' >"$precious/lib-demo.json"
echo 'x' >"$precious/bin-demo.json"
echo 'the only copy' >"$precious/important.txt"
echo 'the only copy' >"$precious/nested/also-important.txt"
find "$precious" -exec touch --date '30 days ago' {} +
before="$(content_hash "$precious")"

new_project "$HOME/work/demo"
build_four_variants
profile="target/debug"
mkdir -p "$profile/deps" "$profile/incremental" "$profile/build/demo"
traps=(
    "$profile/deps/libdemo-0123456789abcdef.rlib:$precious/important.txt"
    "$profile/deps/demo-0123456789abcdef:$precious/important.txt"
    "$profile/incremental/demo-1a2b3c4d5e6f7:$precious"
    "$profile/build/demo-0123456789abcdef:$precious"
    "$profile/build/demo/0123456789abcdef:$precious"
    "$profile/build/demo/fedcba9876543210:$precious"
)
[ ! -d "$profile/.fingerprint" ] || traps+=("$profile/.fingerprint/demo-0123456789abcdef:$precious")
for entry in "${traps[@]}"; do
    ln -s "${entry#*:}" "${entry%%:*}"
    touch --no-dereference --date '30 days ago' "${entry%%:*}"
done
tidy_hard >/dev/null 2>&1 || say "tidy reported failures, which is allowed here"
assert_equal "$(content_hash "$precious")" "$before" "the files the symlinks point to"
assert_equal "$(bin_variants)" 1 "real builds left"
for entry in "${traps[@]}"; do rm -f "${entry%%:*}"; done
assert_fresh build --features a,b

say "files cargo-keep is not allowed to delete"
new_project "$HOME/work/locked"
build_four_variants
find target -type d -exec chmod a-w {} +
status=0
output="$(tidy_hard 2>&1)" || status=$?
assert_equal "$status" 1 "exit status when deletes fail"
assert_contains "$output" '^failed ' "the list of failures"
assert_contains "$output" ' 0\.0 KiB +[0-9]+ target directories$' "FREED when every delete failed"
find target -type d -exec chmod u+w {} +
say "whatever state that left behind, Cargo recovers and so does cargo-keep"
for features in "" "--features a" "--features b" "--features a,b"; do
    # shellcheck disable=SC2086
    build $features
    sleep 1.1
done
assert_equal "$(./target/debug/demo)" "hello+a+b" "the binary"
tidy_hard >/dev/null 2>&1
assert_equal "$(bin_variants)" 1 "builds after a clean tidy"
assert_fresh build --features a,b

say "tidying the whole machine, as root"
new_project "$HOME/work/whole-machine"
build_four_variants
machine_listing() {
    sudo find /etc /home /root -xdev \( -type d -name target -prune \) -o -print | sort
}
before="$(machine_listing)"
failed_before="$(systemctl --failed --no-legend | wc -l)"
sudo timeout 1800 "$HOME/.cargo/bin/cargo-keep" tidy --apply --keep 1 --grace 0 / >/dev/null 2>&1
assert_equal "$(machine_listing)" "$before" "files outside target directories"
assert_equal "$(systemctl --failed --no-legend | wc -l)" "$failed_before" "failed system services"
assert_equal "$(bin_variants)" 1 "builds left in the project"
assert_fresh build --features a,b
assert_rebuilds build

say "a disk with no space left"
small_disk 256 /mnt/full
new_project /mnt/full/demo
build_four_variants
fill_disk /mnt/full/filler
disk_is_full /mnt/full/filler || fail "the disk is not full"
available_before="$(available_bytes /mnt/full)"
tidy_hard >/dev/null 2>&1
assert_equal "$(bin_variants)" 1 "builds after tidying a full disk"
[ "$(available_bytes /mnt/full)" -gt "$available_before" ] || fail "tidy freed nothing on the full disk"

say "the automatic tidy on a full disk, where it cannot even write its stamp"
sleep 1.1
build
project_settings 'keep = 1' 'grace = "0 hours"' 'every = "always"'
fill_disk /mnt/full/filler2
disk_is_full /mnt/full/filler2 || fail "the disk is not full again"
CARGO_KEEP_DETACHED=1 cargo keep tidy --auto
assert_equal "$(bin_variants)" 1 "builds after the automatic tidy"
rm -f /mnt/full/filler*
assert_fresh build
cd "$HOME"
sudo umount /mnt/full
