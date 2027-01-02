# The asset pipeline's merge tests and clippy.
r=0
cargo test -p trino-asset-pipeline --test merge --no-fail-fast 2>&1 | tail -90; [ "${PIPESTATUS[0]}" = 0 ] || r=1
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tail -40; [ "${PIPESTATUS[0]}" = 0 ] || r=1
cargo fmt --all --check || r=1
exit $r
