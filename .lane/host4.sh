# Last gates of the walk's N64 work.
set -u
cargo fmt --all --check > /dev/null 2>&1; echo "fmt=$?"
cargo clippy -p old-street -p trino-core -p xtask --all-targets -- -D warnings > c.log 2>&1; r=$?; echo "clippy=$r"; [ $r = 0 ] || tail -30 c.log
cargo test -p old-street > t1.log 2>&1; r=$?; echo "old-street=$r"; [ $r = 0 ] || grep -E "panicked|^error" -A5 t1.log | head -30
cargo test -p trino-core > t2.log 2>&1; r=$?; echo "core=$r"; [ $r = 0 ] || grep -E "panicked|^error" -A5 t2.log | head -30
for t in art_tools ron_line_ends feature_matrix agents_sync dep_graph old_street_walk foliage_street scene_codegen asset_origin; do
  cargo test -p xtask --test $t > x-$t.log 2>&1; r=$?; echo "$t=$r"; [ $r = 0 ] || grep -E "panicked|^error|left|right" -A3 x-$t.log | head -20
done
true
