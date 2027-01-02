# The far band, unseen house sides, coarser grass, white plain texture and the
# submesh hull check (issue #361).
set -u
cargo fmt --all --check > /dev/null 2>&1; echo "fmt=$?"
cargo test -p old-street > t1.log 2>&1; r=$?; echo "old-street=$r"; [ $r = 0 ] || grep -E "panicked|^error|FAILED|failed" -A3 t1.log | head -60
cargo test -p trino-core > t2.log 2>&1; r=$?; echo "core=$r"; [ $r = 0 ] || grep -E "panicked|^error|FAILED" -A5 t2.log | head -60
cargo clippy -p old-street -p trino-core --all-targets -- -D warnings > t3.log 2>&1; r=$?; echo "clippy=$r"; [ $r = 0 ] || tail -40 t3.log
for t in old_street_walk old_street_shots foliage_street asset_origin asset_groups scene_budget dep_graph; do
  cargo test -p xtask --test $t > x-$t.log 2>&1; r=$?; echo "$t=$r"; [ $r = 0 ] || grep -E "panicked|^error|FAILED|differs|golden" -A6 x-$t.log | head -40
done
cargo xtask scene check > t5.log 2>&1; r=$?; echo "scene-check=$r"; [ $r = 0 ] || tail -20 t5.log
cargo xtask assets check > t6.log 2>&1; r=$?; echo "assets-check=$r"; [ $r = 0 ] || tail -20 t6.log
find target tests -name '*old_street*' -name '*.png' -newer t1.log -exec cp {} "$LANE_OUT/" \; 2>/dev/null
cp x-old_street_shots.log "$LANE_OUT/" 2>/dev/null
true
