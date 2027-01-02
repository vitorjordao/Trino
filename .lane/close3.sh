# close 3: decals over a marched wall
export TRINO_REQUIRE_GPU=1
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p trino-core -p trino-scene; c=$?
cargo test --no-fail-fast -p trino-asset-pipeline; d=$?
cargo test --no-fail-fast -p trino-render-wgpu; e=$?
cargo test --no-fail-fast -p trino-fuzz; h=$?
cargo test --no-fail-fast -p trino-platform-pc --test parallax --test decal_corner --test palette -- --nocapture > "$LANE_OUT/pc.txt" 2>&1; f=$?
grep -E "^mark|lost without|test result|panicked|FAILED" -A3 "$LANE_OUT/pc.txt" | head -80
cp -r target/evidence/parallax "$LANE_OUT/parallax" 2>/dev/null; cp -r target/evidence/decals "$LANE_OUT/decals" 2>/dev/null
cargo test --no-fail-fast -p xtask --test dep_graph --test agents_sync --test feature_matrix --test scene_codegen --test art_tools --test ron_line_ends --test engine_checks --test scene_cli --test old_street_shots; g=$?
echo "fmt $a clippy $b core+scene $c pipeline $d renderer $e pc $f xtask $g fuzz $h"
exit $((a + b + c + d + e + f + g + h))
