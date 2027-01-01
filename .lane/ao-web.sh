# Lane ao (#310): the browser self-test and its goldens in Chromium (WebGL2, WebGPU).
rm -f xtask/tests/ao_street_scratch.rs
cargo clippy -p trino-render-wgpu -p trino-platform-web --target wasm32-unknown-unknown -- -D warnings; a=$?
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) || exit 1
cargo xtask build web --release || exit 1
TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=900 xvfb-run -a cargo xtask test web --no-build --browsers chromium; b=$?
cp -r target/evidence "$LANE_OUT/" 2>/dev/null
echo "wasm-clippy $a web $b"
exit $((a + b))
