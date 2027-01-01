# Lane merge (#378): formatting, clippy, every test, the repository's scenes,
# and the pictures of the merge and proxy tests.
rc=0
step() { echo "=== $*"; "$@"; e=$?; echo "=== exit $e"; [ $e = 0 ] || rc=1; }
cargo fmt --all
git diff > "$LANE_OUT/fmt.diff"; [ -s "$LANE_OUT/fmt.diff" ] && { echo "error: formatting differs"; head -40 "$LANE_OUT/fmt.diff"; rc=1; }
step cargo clippy --keep-going --workspace --all-targets -- -D warnings
step cargo test --no-fail-fast --workspace
step cargo test -p xtask --test merge -- --nocapture
step cargo xtask scene check
mkdir -p "$LANE_OUT/evidence" && cp target/evidence/merge/* "$LANE_OUT/evidence/" 2>/dev/null
exit $rc
