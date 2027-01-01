cargo fmt --all --check; f=$?
cargo clippy --workspace --all-targets -- -D warnings; a=$?
xvfb-run -a cargo test --workspace --no-fail-fast > "$LANE_OUT/workspace.log" 2>&1; b=$?
grep -E "FAILED|panicked at|^error" -A3 "$LANE_OUT/workspace.log" | head -200
grep -cE "^test result: ok" "$LANE_OUT/workspace.log"
echo "fmt $f clippy $a tests $b"; exit $((f + a + b))
