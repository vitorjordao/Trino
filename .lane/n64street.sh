# Lane merge (#378): the street's scene (a measurement copy in this snapshot,
# and a temporary N64 bench that draws it) in ares, plain, static and proxy.
cargo build -q --release -p xtask || exit 1
x=./target/release/xtask
for v in plain static proxy; do
  echo "== budget $v"; $x scene budget scenes/zz-$v-street.scene.ron --platform n64 2>&1 | grep -E "draws,|RAM|CPU|merge:|static entities|left alone|proxies|proxy " | head -30
  echo "== budget wall $v"; $x scene budget scenes/zz-$v-wall.scene.ron --platform n64 2>&1 | grep -E "draws,|CPU" | head -6
done 2>&1 | tee "$LANE_OUT/budgets.txt"
$x assets report --platform n64 > "$LANE_OUT/memory.txt" 2>&1
grep -E "zz-|^error" "$LANE_OUT/memory.txt" | head -20
$x test n64 --expansion-pak on > "$LANE_OUT/ares.log" 2>&1; r=$?
echo "== ares exit $r (a golden or perf gate failing after TRINO_TEST_PASS is expected here)"
grep -E "TRINO_BENCH|TRINO_FRAME|TRINO_HEAP|TRINO_MEM|TRINO_TEST|TRINO_ASSET|panic|^error" "$LANE_OUT/ares.log" | cut -c1-300 | head -120
sha256sum target/assets/n64/*.blob 2>/dev/null | head -0
grep -q TRINO_TEST_PASS "$LANE_OUT/ares.log"
