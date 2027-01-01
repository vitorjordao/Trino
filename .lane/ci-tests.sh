# Lane trims with env/surface-ready merged: clippy for the workspace, the tests
# of the crates it touches, and the trim tests.
fail=0
run() { echo "=== $*"; "$@" || { echo "=== FAILED: $*"; fail=1; }; }
run cargo clippy --workspace --all-targets -- -D warnings
run cargo test --no-fail-fast -p trino-scene -p trino-asset-pipeline -p trino-editor -p trino-fuzz
run cargo test --no-fail-fast -p xtask --test trim_cli --test trim_bleed --test trim_doorway --test dep_graph --test agents_sync --test scene_codegen --test feature_matrix
run cargo test -p trino-editor a_trim_sheet_is_swapped -- --ignored --test-threads=1
exit $fail
