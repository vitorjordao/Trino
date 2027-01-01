# The browsers' self-test in Chromium (WebGL2, WebGPU), with how long each step took.
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) \
  && cargo xtask build web --release && xvfb-run -a cargo xtask test web --no-build --browsers chromium > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E "web-test\] chromium|^error" "$LANE_OUT/web.txt" | cut -c1-700 | head -30
cp -r target/web-test "$LANE_OUT/" 2>/dev/null
echo "web $d"
exit $d
