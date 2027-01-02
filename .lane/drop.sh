#!/bin/bash
# The palette panel's UI tests (#367), six times in one process: the drop must not flake.
export CARGO_TERM_COLOR=never
export TRINO_EVIDENCE_DIR="$LANE_OUT/evidence"
fail=0
for i in 1 2 3 4 5 6; do
  cargo test -p trino-editor -- ui_tests_palette surface_palette --ignored --test-threads=1 > run.log 2>&1 || { fail=1; cp run.log "$LANE_OUT/failed-$i.log"; }
  grep -E "test result|panicked|timed out|^error" run.log
done
echo "CHECK fail=$fail"
exit $fail
