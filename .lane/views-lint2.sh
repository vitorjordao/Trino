# Lane views (#362): the workspace's clippy, without and with the zones.
cargo clippy --workspace --all-targets --keep-going -- -D warnings; a=$?
cargo clippy --workspace --all-targets --features trino-core/trace --keep-going -- -D warnings; b=$?
echo "clippy $a, with the zones $b"; exit $((a + b))
