# Lane merge (#378), the join on the consoles and the browsers: the N64 ROM
# against env/wave4-next (65da8633), ares with and without the Expansion Pak,
# then the browsers' self-test as CI's web job runs it.
size() { docker run --rm -v "$1/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"'; }
cargo xtask build n64; a=$?
size "$PWD" | tee "$LANE_OUT/size.txt"
cargo xtask test n64 --expansion-pak both > "$LANE_OUT/n64.txt" 2>&1; b=$?
grep -E "TRINO_MEM|TRINO_HEAP|TRINO_TEST_|TRINO_HW|^error|panicked" "$LANE_OUT/n64.txt" | tail -40
cp -r target/perf "$LANE_OUT/perf" 2>/dev/null
git fetch -q --unshallow origin 2>/dev/null
if git worktree add -q --detach ../base 65da8633; then
  (cd ../base && cargo xtask build n64 > "$LANE_OUT/base-build.log" 2>&1) && { echo "== base 65da8633"; size "$PWD/../base" | tee "$LANE_OUT/size-base.txt"; }
fi
(cd tools/web-test && npm ci > /dev/null && npx playwright install --with-deps chromium firefox webkit > /dev/null) \
  && cargo xtask build web --release && xvfb-run -a cargo xtask test web --no-build > "$LANE_OUT/web.txt" 2>&1; c=$?
grep -E "slowest steps|web-test\] [a-z-]+|^error|FAIL" "$LANE_OUT/web.txt" | cut -c1-600 | head -40
cp -r target/web-test "$LANE_OUT/" 2>/dev/null
echo "n64 build $a test $b web $c"; exit $((a + b + c))
