# The palette lane (#367, #188): the review's fixes. Lint, the reference tests of
# the palettes and the ground layers, and the tests the fixes touch.
export TRINO_REQUIRE_GPU=1
cargo fmt --all --check; f=$?
cargo clippy --all-targets -p trino-core -p trino-scene -p trino-asset-pipeline -p trino-render-wgpu -p trino-platform-pc -p trino-editor -p xtask -- -D warnings; l=$?
cargo test --no-fail-fast -p trino-platform-pc --test palette_oracle --test palette --test layers2 --test surface_maps -- --test-threads=1 --nocapture; a=$?
cargo test --no-fail-fast -p trino-scene --test surface_sets; b=$?
cargo test --no-fail-fast -p trino-asset-pipeline --test palette_bake; c=$?
cargo test --no-fail-fast -p trino-core --test palette; d=$?
cargo test --no-fail-fast -p trino-editor multi::; e=$?
cargo test --no-fail-fast -p xtask --test palette_cli --test palette_shot --test feature_matrix --test doc_snippets; g=$?
mkdir -p "$LANE_OUT/evidence"
cp target/evidence/palette/*.png "$LANE_OUT/evidence/" 2>/dev/null
echo "fmt $f lint $l gpu $a scene $b bake $c core $d editor $e tools $g"; exit $((f + l + a + b + c + d + e + g))
