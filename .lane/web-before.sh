# The palette lane's "before": the same self-test, Chromium only, with the
# warm-up building the palettes' pipelines for every setting, as it did.
f=crates/render-wgpu/src/renderer/mod.rs
line='let narrow = self.linear_drawn.is_some() && self.before_palette.contains(asked);'
grep -qF "$line" "$f" || { echo "no line to change"; exit 1; }
sed -i 's/let narrow = self.linear_drawn.is_some() && self.before_palette.contains(asked);/let narrow = false;/' "$f"
grep -qF 'let narrow = false;' "$f" || { echo "the line was not changed"; exit 1; }
(cd tools/web-test && npm ci >/dev/null && npx playwright install --with-deps chromium >/dev/null) \
  && cargo xtask build web --release \
  && TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 xvfb-run -a cargo xtask test web --no-build --browsers chromium > "$LANE_OUT/web.txt" 2>&1; w=$?
grep -E "web-test\] [a-z0-9-]+|^error" "$LANE_OUT/web.txt" | cut -c1-600 | head -40
cp target/web-test/results.json "$LANE_OUT/" 2>/dev/null
echo "web $w"; exit $w
