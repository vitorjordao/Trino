# Lane decals: everything the review's fixes touch, and the drag timing.
export TRINO_REQUIRE_GPU=1
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p trino-core -p trino-scene; c=$?
cargo test --no-fail-fast -p trino-asset-pipeline --features watch; d=$?
cargo test --no-fail-fast -p trino-editor; e=$?
cargo test -p trino-editor -- a_decal_material_dropped --ignored --test-threads=1; f=$?
cargo test --no-fail-fast -p xtask --test engine_checks --test asset_groups --test cli --test feature_matrix --test agents_sync --test scene_codegen; g=$?
cargo xtask scene check > "$LANE_OUT/scene-check.txt" 2>&1; h=$?; tail -20 "$LANE_OUT/scene-check.txt"
cargo test --release -p trino-editor --bin trino-editor the_ui_threads_share -- --ignored --nocapture > "$LANE_OUT/drag.txt" 2>&1; i=$?
grep "drag of" "$LANE_OUT/drag.txt"
echo "fmt $a clippy $b core+scene $c pipeline $d editor $e drop $f xtask $g scene-check $h drag $i"
exit $((a + b + c + d + e + f + g + h + i))
