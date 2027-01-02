# Lane merge (#378), the join with paint, decals and cascades: lint, every test of the
# workspace (the pipeline, the products and the decal and paint tests are in
# it), then the editor's product, decal, paint and Play here UI tests.
r=0
cargo fmt --all --check || r=1
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tail -60; [ "${PIPESTATUS[0]}" = 0 ] || { echo "clippy failed"; r=1; }
cargo test --workspace --no-fail-fast > "$LANE_OUT/workspace.log" 2>&1 || { echo "workspace failed"; r=1; }
grep -E "test result|FAILED|panicked|^error" -A4 "$LANE_OUT/workspace.log" | grep -vE "test result: ok|^--$" | head -120
echo "ok results: $(grep -c 'test result: ok' "$LANE_OUT/workspace.log")"
xvfb-run -a cargo test -p trino-editor -- --ignored --test-threads=1 \
  play paint brush stroke decal budget burned painted view_draws > "$LANE_OUT/editor.log" 2>&1 || { echo "editor failed"; r=1; }
grep -E "test result|FAILED|panicked|^error" -A4 "$LANE_OUT/editor.log" | head -80
echo "checks $r"
exit $r
