r=0
(
# format, every crate's clippy, the guards
set -x
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p xtask --test dep_graph --test agents_sync --test feature_matrix --test scene_codegen; c=$?
cargo xtask scene check; d=$?
cargo xtask assets check; e=$?
echo "fmt $a clippy $b guards $c scene $d assets $e"; exit $((a + b + c + d + e))

) || r=1
(
# every crate but the renderer's tests, the editor and xtask; all failures at once
cargo test --workspace --exclude trino-platform-pc --exclude trino-editor --exclude xtask --no-fail-fast

) || r=1
(
cargo test -p trino-platform-pc --features gamepad --no-fail-fast

) || r=1
exit $r
