# Lane decals: the three tests that failed, and the drag timing.
export TRINO_REQUIRE_GPU=1
cargo test --release -p trino-editor --bin trino-editor the_ui_threads_share -- --ignored --nocapture > "$LANE_OUT/drag.txt" 2>&1; a=$?
grep -E "drag of|panicked" -A1 "$LANE_OUT/drag.txt"
cargo test -p trino-asset-pipeline --test decals > /tmp/p.log 2>&1; b=$?; grep -E "panicked|test result" -A3 /tmp/p.log | head
cargo test -p trino-editor -- a_decal_material_dropped --ignored --test-threads=1 > /tmp/u.log 2>&1; c=$?; grep -E "panicked|test result" -A3 /tmp/u.log | head
echo "drag $a decals $b drop $c"
exit $((a + b + c))
