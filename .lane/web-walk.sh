# The walk's recording replayed in Chromium (software GPU: about a frame a second).
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) \
  && TRINO_WEB_TIMEOUT=2700 xvfb-run -a cargo xtask replay run examples/old-street/walk.trec --platform web > "$LANE_OUT/replay.txt" 2>&1; r=$?
grep -hE "TRINO_REPLAY|web-test\] chromium|^replay|^error" "$LANE_OUT/replay.txt" target/web-replay/*/console.log | cut -c1-400 | head -20
cp -r target/web-replay "$LANE_OUT/" 2>/dev/null
exit $r
