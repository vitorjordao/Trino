# Lane relief (#368): the browser draws a mesh with march shares (`RLFW`).
# Chromium (WebGL2 and WebGPU) runs the web self-test.
rc=0
run() { echo "=== $*"; "$@"; r=$?; echo "=== rc=$r ($*)"; [ $r -eq 0 ] || rc=1; }
run cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings
sudo apt-get install -y pulseaudio
pulseaudio --start --exit-idle-time=-1
pactl load-module module-null-sink sink_name=trino
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium)
run cargo xtask build web --release
run env TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 xvfb-run -a cargo xtask test web --no-build --browsers chromium
mkdir -p "$LANE_OUT"
cp target/traces/web*.log target/web-test/*.log "$LANE_OUT" 2>/dev/null
exit $rc
