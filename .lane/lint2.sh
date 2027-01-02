# lint the crates this change touches (trino-app-pc's test lint fails on the base branch)
export CARGO_TERM_COLOR=never
cargo clippy -p trino-asset-pipeline -p trino-platform-pc -p trino-runner-pc -p xtask -p trino-editor --all-targets -- -D warnings
