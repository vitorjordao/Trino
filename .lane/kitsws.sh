# Lane kits (#370): clippy and the tests of the whole workspace.
cargo clippy --workspace --all-targets -- -D warnings; a=$?
cargo test --workspace --no-fail-fast; b=$?
echo "clippy $a tests $b"
exit $((a + b))
