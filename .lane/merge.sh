# The palette lane after merging wave 4: lints (native and wasm) and the tests
# of what the merge and the review's fixes touched.
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets --keep-going -- -D warnings > "$LANE_OUT/clippy.txt" 2>&1; b=$?
grep -E "^(error|warning)" -A14 "$LANE_OUT/clippy.txt" | head -150
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings > "$LANE_OUT/wasm.txt" 2>&1; c=$?
grep -E "^(error|warning)" -A14 "$LANE_OUT/wasm.txt" | head -40
cargo test --no-fail-fast -p trino-platform-pc --test palette --test palette_oracle --test layers2 \
  --test parallax --test surface_maps --test surface_layers --test material_surface --test debug_view \
  --test wind --test cascades --test cascades_off --test cascades_crease --test shadows --test take_over --test precompile --test lazy_pipelines > "$LANE_OUT/tests-pc.txt" 2>&1; d=$?
cargo test --no-fail-fast -p trino-scene -p trino-core -p trino-render-wgpu -p trino-asset-pipeline > "$LANE_OUT/tests.txt" 2>&1; e=$?
cargo test -p trino-editor surface_palette -- --ignored --test-threads=1 > "$LANE_OUT/editor.txt" 2>&1; f=$?
cargo test --no-fail-fast -p xtask --test palette_cli --test palette_house --test model_inspect \
  --test engine_checks --test feature_matrix --test agents_sync --test dep_graph > "$LANE_OUT/xtask.txt" 2>&1; g=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests-pc.txt" "$LANE_OUT/tests.txt" "$LANE_OUT/editor.txt" "$LANE_OUT/xtask.txt" | head -150
cargo test -p trino-platform-pc --test palette -- --nocapture --test-threads=1 every_surface a_warm_up a_palettes_pipelines > "$LANE_OUT/counts.txt" 2>&1
grep -hE "^pipelines|pipelines after|a palette after|pipes " "$LANE_OUT/counts.txt" | head -20
echo "fmt $a clippy $b wasm $c pc $d rest $e editor $f xtask $g"; exit $((a + b + c + d + e + f + g))
