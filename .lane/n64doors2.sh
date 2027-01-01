# Lane doors: the base console's self-test and every symbol's size.
cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size.txt"; a=$?
head -8 "$LANE_OUT/size.txt"
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/test-off.log" 2>&1; b=$?
grep -aE "TRINO_HEAP|TRINO_MEM|TRINO_TEST_(PASS|FAIL)|TRINO_STEP:door|panicked" "$LANE_OUT/test-off.log" | tail -30
[ $b -eq 0 ] || tail -60 "$LANE_OUT/test-off.log"
echo "build $a test off $b"
exit $((a + b))
