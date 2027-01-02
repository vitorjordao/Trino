#!/bin/bash
# The palette panel's unit tests, clippy and the doc gates (#367).
export CARGO_TERM_COLOR=never
fail=0
cargo fmt --all --check || fail=1
cargo test -p trino-scene --lib palette:: || fail=1
cargo test -p trino-editor surface_palette:: || fail=1
cargo test -p trino-editor no_number_box || fail=1
cargo clippy -p trino-editor --all-targets -- -D warnings || fail=1
cargo test -p xtask --test art_tools --test ron_line_ends --test feature_matrix --test agents_sync --test doc_snippets || fail=1
echo "CHECK fail=$fail"
exit $fail
