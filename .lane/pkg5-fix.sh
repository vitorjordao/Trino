# Package 5 (#367): the host run's failures that were this package's.
export CARGO_TERM_COLOR=never
rc=0
cargo fmt --all --check || rc=1
cargo clippy -p trino-asset-pipeline -p trino-editor -p xtask -p castle64 --all-targets -- -D warnings || rc=1
cargo test -p xtask --test cli --test access_cli --test texture_cli --test agents_sync --test feature_matrix --test ron_line_ends --test art_tools --no-fail-fast || rc=1
cargo test -p trino-editor --no-fail-fast -- --ignored --test-threads=1 accessibility palette || rc=1
cargo test -p trino-asset-pipeline --test console_palette_wall --test palette_bake || rc=1
exit $rc
