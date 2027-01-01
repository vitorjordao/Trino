xvfb-run -a cargo test -p trino-editor --no-run; a=$?
S=$(date +%s)
xvfb-run -a cargo test -p trino-editor ui_tests -- --ignored --test-threads=1 --nocapture > "$LANE_OUT/editor_ui.log" 2>&1; b=$?
echo "EDITOR UI SUITE: $(( $(date +%s) - S )) s, exit $b"
grep -E "^test result|FAILED|panicked at|library of" -A3 "$LANE_OUT/editor_ui.log"
exit $((a + b))
