# Lane decals before "ready": lint, every crate but the editor and xtask, and the checks.
export TRINO_REQUIRE_GPU=1
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --workspace --exclude trino-platform-pc --exclude trino-editor --exclude xtask --no-fail-fast; c=$?
cargo test -p trino-platform-pc --features gamepad --no-fail-fast; d=$?
cargo xtask scene check > "$LANE_OUT/scene-check.txt" 2>&1; e=$?; tail -5 "$LANE_OUT/scene-check.txt"
cargo xtask assets check; f=$?
cargo xtask trim check; g=$?
echo "fmt $a clippy $b libs $c pc $d scene $e assets $f trim $g"
exit $((a + b + c + d + e + f + g))
