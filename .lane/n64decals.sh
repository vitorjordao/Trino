# Lane decals: the N64 image before (env/surface-ready) and after, then the
# self-test on both consoles.
size_of() { # <tree> <name>
  docker run --rm -v "$1/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf' > "$LANE_OUT/$2.size.txt"
  docker run --rm -v "$1/target/n64:/w" trino-n64 sh -c 'mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/$2.nm.txt"
  echo "== $2"; grep -E "^\.(text|data|rodata|bss)|^Total" "$LANE_OUT/$2.size.txt"
}
git fetch -q --depth 1 origin 1ddc038595d142bc8d0a06999ff648c5d9e99fe5 && git worktree add -q ../Tbase FETCH_HEAD; a=$?
(cd ../Tbase && cargo xtask build n64) && size_of "$PWD/../Tbase" base; b=$?
cargo xtask build n64 && size_of "$PWD" decals; c=$?
cargo xtask test n64 --expansion-pak both; d=$?
echo "base $a $b build $c test $d"
exit $((a + b + c + d))
