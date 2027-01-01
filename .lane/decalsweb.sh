# Lane decals: the browser self-test in Chromium (its decals step).
cargo clippy -p trino-app-web --target wasm32-unknown-unknown -- -D warnings; a=$?
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) \
  && cargo xtask build web --release && xvfb-run -a cargo xtask test web --no-build --browsers chromium > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E "web-test\] chromium|TRINO_STEP:decals|^error" "$LANE_OUT/web.txt" | cut -c1-200 | head -20
echo "clippy $a web $d"
exit $((a + d))
