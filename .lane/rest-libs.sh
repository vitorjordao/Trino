# every crate but the renderer's tests, the editor and xtask; all failures at once
cargo test --workspace --exclude trino-platform-pc --exclude trino-editor --exclude xtask --no-fail-fast
