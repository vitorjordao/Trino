# The base console's self-test and image size, then the browsers' self-test.
fail=0
cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size.txt"; head -8 "$LANE_OUT/size.txt"
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/n64.txt" 2>&1; r=$?; echo "n64 $r"; [ $r = 0 ] || fail=1
grep -E "TRINO_MEM|TRINO_HEAP|slack=|TRINO_TEST" "$LANE_OUT/n64.txt" | head -20
# The same of the base this lane merged (env/wave3), for before and after.
git fetch -q --depth=300 origin "$GITHUB_REF_NAME" && git worktree add -q ../before 29f728c4 && (
  cd ../before &&
  cargo xtask build n64 > /dev/null && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"' > "$LANE_OUT/size-before.txt"
  cat "$LANE_OUT/size-before.txt"
  cargo xtask test n64 --expansion-pak off > "$LANE_OUT/n64-before.txt" 2>&1
  echo "before: n64 $?"; grep -E "TRINO_MEM|TRINO_HEAP|slack=|TRINO_TEST" "$LANE_OUT/n64-before.txt" | head -20
)
# The three browsers, set up as CI's web job sets them up.
sudo apt-get install -y -q pulseaudio > /dev/null && pulseaudio --start --exit-idle-time=-1 && pactl load-module module-null-sink sink_name=trino > /dev/null
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium firefox webkit) > "$LANE_OUT/playwright.txt" 2>&1 \
  && cargo xtask build web --release && TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 TRINO_WEB_FIREFOX_HEADED=1 xvfb-run -a cargo xtask test web --no-build > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E "web-test\] |^error|slowest" "$LANE_OUT/web.txt" | grep -E "PASS|FAIL|slowest|^error|parallax" | cut -c1-900 | head -40
cp -r target/web-test "$LANE_OUT/" 2>/dev/null
echo "web $d"; [ $d = 0 ] || fail=1
exit $fail
