# Lane perf (#381): the browsers' self-test as ci.yml's web job runs it.
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings; a=$?
sudo apt-get install -y pulseaudio && pulseaudio --start --exit-idle-time=-1 && pactl load-module module-null-sink sink_name=trino
(cd tools/web-test && npm ci && npx playwright install --with-deps) \
  && cargo xtask build web --release \
  && TRINO_REQUIRE_WASM32=1 TRINO_WEB_TIMEOUT=1500 TRINO_WEB_FIREFOX_HEADED=1 xvfb-run -a cargo xtask test web --no-build > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E 'slowest steps|TRINO_STEP:parallax|^\[web-test\].*(FAIL|fail|passed)|^error' "$LANE_OUT/web.txt" | cut -c1-900 | head -50
cp -r target/web-test "$LANE_OUT/" 2>/dev/null
echo "clippy $a web $d"
exit $((a + d))
