# Lane doors: the N64 image and the base console's heap before (the epic
# without the doors) and after, then the self-test on both consoles.
main() {
  size_of() { # <tree> <name>
    docker run --rm -v "$1/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf' > "$LANE_OUT/$2.size.txt"
    docker run --rm -v "$1/target/n64:/w" trino-n64 sh -c 'mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/$2.nm.txt"
    echo "== $2"; grep -E "^\.(text|data|rodata|bss)|^Total" "$LANE_OUT/$2.size.txt"
  }
  git fetch -q --depth 1 origin f535b65912b4bf9ea86c5c56f8ca8a84427b590a && git worktree add -q ../Tbase FETCH_HEAD; a=$?
  (cd ../Tbase && cargo xtask build n64) && size_of "$PWD/../Tbase" base; b=$?
  (cd ../Tbase && cargo xtask test n64 --expansion-pak off) > "$LANE_OUT/base-test.log" 2>&1; c=$?
  cargo xtask build n64 && size_of "$PWD" doors; d=$?
  cargo xtask test n64 --expansion-pak off > "$LANE_OUT/doors-test-off.log" 2>&1; e=$?
  cargo xtask test n64 --expansion-pak on > "$LANE_OUT/doors-test-on.log" 2>&1; f=$?
  for n in base-test doors-test-off doors-test-on; do
    echo "== $n"; grep -aE "TRINO_HEAP|TRINO_MEM|TRINO_TEST_(PASS|FAIL)|TRINO_STEP:door|panicked" "$LANE_OUT/$n.log" | tail -30
  done
  [ $e -eq 0 ] || tail -60 "$LANE_OUT/doors-test-off.log"
  [ $f -eq 0 ] || tail -60 "$LANE_OUT/doors-test-on.log"
  echo "base $a $b $c build $d test off $e on $f"
  exit $((a + b + c + d + e + f))
}
main
