# The joint tree's tests on Windows, as ci.yml runs them (#381).
export CARGO_TERM_COLOR=never
cargo test --workspace --exclude trino-platform-pc --no-fail-fast > "$LANE_OUT/tests.txt" 2>&1; d=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests.txt" | head -150
grep -E "^test result" "$LANE_OUT/tests.txt" | awk '{p+=$4; f+=$6} END {print p " passed, " f " failed"}'
# The renderer's tests of what this wave brings (ci.yml deals all of them out).
cargo test -p trino-platform-pc --features gamepad --no-fail-fast --test palette --test parallax --test surface_maps --test post > "$LANE_OUT/renderer.txt" 2>&1; e=$?
grep -E "test result|^test .*FAILED|panicked at|^error" -A4 "$LANE_OUT/renderer.txt" | head -60
echo "tests $d renderer $e"; exit $((d + e))
