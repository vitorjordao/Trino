# format, the Web crates' clippy, the guards over the docs and the skills
set -x
cargo fmt --all --check; a=$?
rustup target add wasm32-unknown-unknown; rustup component add clippy
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web -p trino-net --target wasm32-unknown-unknown -- -D warnings; b=$?
cargo test --no-fail-fast -p xtask --test agents_sync --test feature_matrix; c=$?
echo "fmt $a clippy $b guards $c"; exit $((a + b + c))
