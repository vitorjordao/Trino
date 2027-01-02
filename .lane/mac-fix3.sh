# The palette warm-up in parts on a Mac (#367).
export CARGO_TERM_COLOR=never
cargo test --no-fail-fast -p trino-platform-pc --test palette -- --nocapture > "$LANE_OUT/gpu.txt" 2>&1; a=$?
grep -E "test result|FAILED|panicked|^error|^(maps|ground|palette).*: [0-9]|whole warm-up" -A3 "$LANE_OUT/gpu.txt" | head -120
echo "gpu $a"; exit $a
