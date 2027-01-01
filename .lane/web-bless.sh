# Lane decals: Chromium's self-test with its goldens written, for the corner's
# picture (ADR 0129).
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) \
  && cargo xtask build web --release && xvfb-run -a cargo xtask test web --no-build --browsers chromium --bless > "$LANE_OUT/web.txt" 2>&1; r=$?
grep -E "web-test\] chromium|decals|^error" "$LANE_OUT/web.txt" | cut -c1-300 | head -20
cp tests/golden/web/decals_corner.png "$LANE_OUT/" || r=1
git status --short tests/golden/web
exit $r
