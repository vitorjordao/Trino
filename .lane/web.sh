# The browsers' self-test as CI's web job runs it (Firefox needs a sound
export CARGO_TERM_COLOR=never
# server, ci.yml).
sudo apt-get update -qq && sudo apt-get install -y -qq pulseaudio >/dev/null 2>&1
pulseaudio --start --exit-idle-time=-1 && pactl load-module module-null-sink sink_name=trino
(cd tools/web-test && npm ci >/dev/null && npx playwright install --with-deps chromium firefox webkit >/dev/null) \
  && cargo xtask build web --release \
  && TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 TRINO_WEB_FIREFOX_HEADED=1 xvfb-run -a cargo xtask test web --no-build > "$LANE_OUT/web.txt" 2>&1; w=$?
grep -E "web-test\] [a-z0-9-]+|^error" "$LANE_OUT/web.txt" | cut -c1-600 | head -60
cp target/web-test/results.json "$LANE_OUT/" 2>/dev/null
echo "web $w"; exit $w
