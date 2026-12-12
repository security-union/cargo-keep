#!/usr/bin/env bash
# The FREED column against what the filesystem says. cargo-keep must never
# report more than the disk got back.
source "$(dirname "$0")/../lib.sh"
fresh_home

to_bytes() { # <number> <unit>
    awk -v number="$1" -v unit="$2" 'BEGIN {
        factor["KiB"] = 1024; factor["MiB"] = 1024 ^ 2; factor["GiB"] = 1024 ^ 3; factor["TiB"] = 1024 ^ 4
        printf "%d", number * factor[unit]
    }'
}

small_disk 1024 /mnt/measure
new_project /mnt/measure/demo
build_four_variants
build --release
sleep 1.1
build --release --features a
sleep 1.1
cargo test --offline --quiet --no-run
sleep 1.1
cargo test --offline --quiet --no-run --features b
sync

say "the dry run and the real run agree"
predicted_line="$(cargo keep tidy --keep 1 --grace 0 2>/dev/null | grep 'target directories$')"
used_before="$(used_bytes /mnt/measure)"
reported_line="$(cargo keep tidy --apply --keep 1 --grace 0 2>/dev/null | grep 'target directories$')"
sync
used_after="$(used_bytes /mnt/measure)"
assert_equal "$reported_line" "$predicted_line" "the totals line"

# The totals line reads: <was> <unit> <keeps> <unit> <freed> <unit> <count> target directories
read -r _ _ _ _ freed_number freed_unit _ <<<"$reported_line"
reported="$(to_bytes "$freed_number" "$freed_unit")"
actual=$((used_before - used_after))
say "reported $reported bytes ($freed_number $freed_unit), the filesystem gave back $actual bytes"

[ "$actual" -gt 0 ] || fail "the filesystem got nothing back"
# One rounding step of the report: 0.05 of its unit.
rounding="$(to_bytes 0.05 "$freed_unit")"
[ "$reported" -le $((actual + rounding)) ] || fail "reported more than the disk got back"
[ $((reported * 100)) -ge $((actual * 85)) ] || fail "reported less than 85% of what the disk got back"

cd "$HOME"
sudo umount /mnt/measure
