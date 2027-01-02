# The joint tree's tests on macOS, and the editor's that need a screenless run (#381).
export CARGO_TERM_COLOR=never
cargo test --workspace --no-fail-fast > "$LANE_OUT/tests.txt" 2>&1; d=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests.txt" | head -150
grep -E "^test result" "$LANE_OUT/tests.txt" | awk '{p+=$4; f+=$6} END {print p " passed, " f " failed"}'
cargo test -p trino-editor --bin trino-editor a_running_command_keeps -- --ignored --test-threads=1 > "$LANE_OUT/editor.txt" 2>&1; e=$?
grep -E "test result|panicked at|draws all|^error" -A4 "$LANE_OUT/editor.txt" | head -40
echo "tests $d editor $e"; exit $((d + e))
