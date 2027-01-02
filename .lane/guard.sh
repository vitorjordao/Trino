# The link guard, and the lint of what changed with it.
r=0
cargo fmt --all --check || r=1
cargo test -p xtask --test dep_graph || r=1
cargo clippy -p xtask --all-targets -- -D warnings || r=1
exit $r
