# What lane polish changes, and what reads it.
set -u
rc=0
cargo fmt --all --check || rc=1
cargo clippy --workspace --all-targets -- -D warnings || rc=1
cargo test --no-fail-fast -p trino-scene -p trino-asset-pipeline -p trino-editor -p trino-app-pc -p castle64 || rc=1
cargo test -p trino-editor an_outside_write -- --ignored --test-threads=1 || rc=1
cargo test --no-fail-fast -p xtask --test scene_cli --test physics_cli --test post_cli --test scene_budget --test feature_matrix --test agents_sync --test doc_snippets --test scene_codegen --test showcase_render --test engine_checks --test dep_graph || rc=1
cargo xtask scene check || rc=1
cargo xtask physics check || rc=1
N="${TRINO_NIGHTLY:-nightly-2026-11-18}"
rustup toolchain install "$N" --profile minimal --component rust-src || exit 1
cargo +"$N" check -Zbuild-std=core,alloc --target armv6k-nintendo-3ds -p castle64 || rc=1
exit $rc
