# Lane merge (#378): the 3DS work baseline after the two draws moved to the GPU.
cargo test -p xtask --test perf_budget 2>&1 | tail -30
r=${PIPESTATUS[0]}
echo "checks $r"
exit $r
