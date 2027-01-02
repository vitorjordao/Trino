# Lane relief (#368), the parallax weight: lint (with and without the trace
# zones) and the tests of every crate the change touches.
rc=0
run() { echo "=== $*"; "$@"; r=$?; echo "=== rc=$r ($*)"; [ $r -eq 0 ] || rc=1; }
run cargo fmt --all --check
run cargo clippy --workspace --all-targets -- -D warnings
run cargo clippy --workspace --all-targets --features trino-core/trace -- -D warnings
run cargo xtask scene check
run cargo xtask agents check
run cargo test -p trino-core -p trino-render-wgpu -p trino-asset-pipeline -p trino-platform-pc -p trino-scene -p trino-fuzz --no-fail-fast
run cargo test -p xtask --no-fail-fast --test relief_shots --test engine_checks --test feature_matrix \
  --test agents_sync --test doc_snippets --test dep_graph --test kit --test model_inspect
mkdir -p "$LANE_OUT"
cp -r target/evidence/relief tests/golden/pc/actual "$LANE_OUT" 2>/dev/null
exit $rc
