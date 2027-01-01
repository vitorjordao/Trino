# The palette's shading half (#367) and #188 on env/surface-ready: lints for
# every target and the workspace's tests.
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web -p trino-net --target wasm32-unknown-unknown -- -D warnings; c=$?
rustup toolchain install nightly-2026-11-18 --component rust-src >/dev/null 2>&1
cargo +nightly-2026-11-18 check -Zbuild-std=core,alloc -Zjson-target-spec --target platforms/n64/mips-nintendo64-none.json -p trino-app-n64 --release; d=$?
cargo +nightly-2026-11-18 check -Zbuild-std=core,alloc --target armv6k-nintendo-3ds -p trino-platform-3ds -p castle64 -p showcase --release; e=$?
cargo test --no-fail-fast --workspace > "$LANE_OUT/tests.txt" 2>&1; f=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests.txt" | head -150
echo "fmt $a clippy $b wasm $c n64 $d 3ds $e tests $f"; exit $((a + b + c + d + e + f))
