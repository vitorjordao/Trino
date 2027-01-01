# Lane ao (#310): fmt, clippy and the whole test suite on lavapipe.
rm -f xtask/tests/ao_street_scratch.rs
r=0
cargo fmt --all --check || { echo "fmt failed"; r=1; }
cargo clippy --workspace --all-targets -- -D warnings; a=$?
cargo clippy --workspace --all-targets --features trino-core/trace -- -D warnings; b=$?
cargo test --workspace --no-fail-fast; c=$?
cargo test -p trino-platform-pc --features trino-core/trace --test trace_zones; d=$?
echo "clippy $a trace-clippy $b tests $c zones $d fmt $r"
exit $((a + b + c + d + r))
