# Lane cascades (#379): the base console's ROM size, to compare with the lane's.
cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"' > "$LANE_OUT/size.txt"; r=$?
cat "$LANE_OUT/size.txt"
exit $r
