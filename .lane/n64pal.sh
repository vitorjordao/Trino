# The palette's maps in BC7 (M8) and the N64 image and PC pipelines against
# env/surface-ready, then the base console's self-test (#367).
cargo test -p trino-asset-pipeline --test palette_bake the_packed_maps -- --nocapture 2>&1 | grep -E "BC7|test result" | tee "$LANE_OUT/m8.txt"; a=${PIPESTATUS[0]}
git fetch -q --depth=1 origin 1ddc038595d142bc8d0a06999ff648c5d9e99fe5 && git worktree add -q ../base FETCH_HEAD; b=$?
here=$PWD
for tree in "$here" "$here/../base"; do
  n=branch; [ "$tree" = "$here" ] || n=base
  cd "$tree"
  cargo xtask build n64 > "$LANE_OUT/build-$n.log" 2>&1 || { tail -30 "$LANE_OUT/build-$n.log"; b=1; }
  docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "^\.(text|data|rodata|bss)|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size-$n.txt"
  echo "== $n"; head -5 "$LANE_OUT/size-$n.txt"
  TRINO_HEADLESS=1 TRINO_SMOKE_FRAMES=60 TRINO_SIM=native cargo run -p trino-app-pc 2>&1 | grep -o "pipes=[0-9]*" | tail -1 | sed "s/^/$n /" | tee -a "$LANE_OUT/pipes.txt"
done
cd "$here"
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/n64.log" 2>&1; c=$?
grep -E "TRINO_TEST_(PASS|FAIL)|TRINO_HEAP|slack=|FAILED|panicked" "$LANE_OUT/n64.log" | tail -15
echo "m8 $a build $b n64 $c"; exit $((a + b + c))
