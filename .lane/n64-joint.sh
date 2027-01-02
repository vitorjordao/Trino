# The joint tree on the N64 (#381): the self-test with and without the Pak,
export CARGO_TERM_COLOR=never
# the image's size, then the old street's recorded walk in 4 MB.
rc=0
cargo xtask test n64 --expansion-pak both > "$LANE_OUT/ares.log" 2>&1; r=$?
echo "== self-test, both consoles rc=$r"; [ $r = 0 ] || rc=1
grep -E "TRINO_MEM|slack=|TRINO_TEST|golden|TEST FAIL|^error" "$LANE_OUT/ares.log" | cut -c1-260 | tail -30
docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size.txt"
grep -E "^\.|^Total" "$LANE_OUT/size.txt" | head -12
# (`replay run` boots with the Pak: this checkout only.)
sed -i 's|crate::n64::boot_for_lines(project, true, \&mut on_line)?,|crate::n64::boot_for_lines(project, false, \&mut on_line)?,|' xtask/src/replay.rs
grep -q 'boot_for_lines(project, false, &mut on_line)?' xtask/src/replay.rs || { echo "replay.rs moved"; exit 1; }
cargo xtask replay run examples/old-street/walk.trec --platform n64 > "$LANE_OUT/replay-4mb.txt" 2>&1; r=$?
echo "== the walk in 4 MB rc=$r"; [ $r = 0 ] || rc=1
grep -hE "TRINO_REPLAY|TRINO_HW|TRINO_MEM|^replay|^error|\[n64\] (TEST|ROM)" "$LANE_OUT/replay-4mb.txt" | cut -c1-300 | tail -20
exit $rc
