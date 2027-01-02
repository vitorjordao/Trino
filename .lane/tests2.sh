# measuring palettes: the pipeline, the renderer's count, the CLI's probe
export CARGO_TERM_COLOR=never
cargo test --no-fail-fast -p trino-asset-pipeline -p trino-runner-pc -p xtask
