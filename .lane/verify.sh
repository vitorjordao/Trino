#!/bin/bash
# Package 4's tests, guards, clippy and format on the tree as it is.
export CARGO_TERM_COLOR=never
rc=0
step() { local n=$1; shift; "$@"; local r=$?; echo "== $n: exit $r"; [ $r = 0 ] || rc=1; }
step fmt cargo fmt --all --check
step clippy cargo clippy -p xtask -p trino-asset-pipeline -p trino-scene -p trino-fuzz -p trino-platform-pc --all-targets -- -D warnings
step clippy-trace cargo clippy -p trino-platform-pc --all-targets --features trino-core/trace -- -D warnings
step xtask-tests cargo test -p xtask --test trim_cli --test trim_doorway --test kit --test relief_shots --test merge --test model_inspect --test feature_matrix --test agents_sync --test ron_line_ends --test art_tools --test doc_snippets --no-fail-fast
step pipeline-tests cargo test -p trino-asset-pipeline --test scene_check --no-fail-fast
step scene-tests cargo test -p trino-scene --test surface_sets --test tscn_ladder --no-fail-fast
step fuzz-tests cargo test -p trino-fuzz --no-fail-fast
step pc-tests cargo test -p trino-platform-pc --test wind --test cascades_off --no-fail-fast
step pc-trace-tests cargo test -p trino-platform-pc --features trino-core/trace --test trace_zones --test trace_threads --test cascades_off --no-fail-fast -- --nocapture
step trim-check cargo run -q -p xtask -- trim check
cp target/evidence/merge/*cell-proxy* "$LANE_OUT/" 2>/dev/null
exit $rc
