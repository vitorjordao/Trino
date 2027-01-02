# The joint tree's lints and its whole workspace's tests (#381).
export CARGO_TERM_COLOR=never
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets --keep-going -- -D warnings > "$LANE_OUT/clippy.txt" 2>&1; b=$?
grep -E "^(error|warning)" -A12 "$LANE_OUT/clippy.txt" | head -80
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings > "$LANE_OUT/wasm.txt" 2>&1; c=$?
grep -E "^(error|warning)" -A12 "$LANE_OUT/wasm.txt" | head -40
RUST_BACKTRACE=0 cargo test --workspace --no-fail-fast > "$LANE_OUT/tests.txt" 2>&1; d=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests.txt" | head -150
grep -E "^test result" "$LANE_OUT/tests.txt" | awk '{p+=$4; f+=$6} END {print p " passed, " f " failed"}'
echo "fmt $a clippy $b wasm $c tests $d"; exit $((a + b + c + d))
