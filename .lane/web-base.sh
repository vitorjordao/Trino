# The browsers' self-test of the base this lane merged (env/wave3), Chromium
# only, to compare the lane's seconds with.
git fetch -q --depth=300 origin "$GITHUB_REF_NAME" && git worktree add -q ../before 29f728c4 || exit 2
cd ../before && (cd tools/web-test && npm ci && npx playwright install --with-deps chromium) > "$LANE_OUT/playwright.txt" 2>&1 \
  && cargo xtask build web --release && TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 xvfb-run -a cargo xtask test web --no-build --browsers chromium > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E "web-test\] chromium|^error" "$LANE_OUT/web.txt" | cut -c1-900 | head -20
cp target/web-test/results.json "$LANE_OUT/" 2>/dev/null
exit $d
