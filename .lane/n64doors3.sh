# Lane doors: the base console's self-test and the image's size, on the head and
# on the head with the polish lane's heap commit.
run() {
  cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size-$1.txt" || return 1
  head -8 "$LANE_OUT/size-$1.txt"
  cargo xtask test n64 --expansion-pak off > "$LANE_OUT/test-$1.log" 2>&1; r=$?
  grep -aE "TRINO_HEAP|TRINO_MEM|TRINO_TEST_(PASS|FAIL)|TRINO_STEP:door|panicked" "$LANE_OUT/test-$1.log" | tail -30
  [ $r -eq 0 ] || tail -60 "$LANE_OUT/test-$1.log"
  return $r
}
echo "== head"; run head; a=$?
git fetch -q origin 4fc1c83e994ea58cb4f450be18bc95494bec47f4 --depth 2 && git show 4fc1c83e -- apps examples | git apply --3way; p=$?
echo "== head with polish (apply $p)"; b=0
[ $p -eq 0 ] && { run polish; b=$?; }
echo "head $a apply $p polish $b"
exit $((a + p + b))
