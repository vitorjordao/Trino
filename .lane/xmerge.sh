cargo test -p xtask --test merge --no-fail-fast 2>&1 | tail -60; r=${PIPESTATUS[0]}
cargo clippy -p xtask --all-targets -- -D warnings 2>&1 | tail -20; c=${PIPESTATUS[0]}
cp target/evidence/merge/*.txt "$LANE_OUT"/ 2>/dev/null
echo "test $r clippy $c"
exit $((r + c))
