# Lane decals: the editor after the job's copy is patched, and the timing.
export TRINO_REQUIRE_GPU=1
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p trino-editor > /tmp/e.log 2>&1; c=$?; grep -E "panicked|test result|FAILED" -A3 /tmp/e.log | head -40
cargo test -p trino-editor -- a_decal_material_dropped --ignored --test-threads=1 > /tmp/u.log 2>&1; d=$?; grep -E "panicked|test result" -A3 /tmp/u.log | head
cargo test --release -p trino-editor --bin trino-editor the_ui_threads_share -- --ignored --nocapture > "$LANE_OUT/drag.txt" 2>&1; e=$?
grep -E "drag of|panicked" -A1 "$LANE_OUT/drag.txt"
cargo xtask agents sync; git status --porcelain -- .claude .agents | grep . && f=1 || f=0
cargo test -p xtask --test feature_matrix --test agents_sync; g=$?
echo "fmt $a clippy $b editor $c drop $d drag $e mirrors $f guards $g"
exit $((a + b + c + d + e + f + g))
