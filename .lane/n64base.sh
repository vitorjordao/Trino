# The base console's self-test and the image's size: n64base.sh
cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size.txt"; head -8 "$LANE_OUT/size.txt"
cargo xtask test n64 --expansion-pak off; r=$?
exit $r
