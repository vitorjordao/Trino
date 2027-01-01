# The story lane's N64 and Web checks (#380). Runs from the repository's root.
rc=0
size() {
  docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size-$1.txt"
  echo "== image $1"; grep -E "^\.|^Total" "$LANE_OUT/size-$1.txt" | head -12
}
# The base console, with the ROM the pull request's CI builds.
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/ares-off.log" 2>&1; r=$?
echo "== base console rc=$r"; [ $r = 0 ] || rc=1
grep -E "TRINO_MEM|slack=|TRINO_TEST|golden|TEST FAIL" "$LANE_OUT/ares-off.log"
size plain
# The story's step and golden, with the Expansion Pak.
TRINO_N64_STORY=1 cargo xtask test n64 --expansion-pak on > "$LANE_OUT/ares-story.log" 2>&1; r=$?
echo "== story with the Expansion Pak rc=$r"; [ $r = 0 ] || rc=1
grep -E "TRINO_STORY|TRINO_MEM|slack=|TRINO_TEST|golden|TEST FAIL" "$LANE_OUT/ares-story.log"
size story
cp -r tests/golden/n64/actual "$LANE_OUT/n64-actual" 2>/dev/null
# The browser: Chromium, WebGL2 and WebGPU.
(cd tools/web-test && npm ci > /dev/null 2>&1 && npx playwright install --with-deps chromium > /dev/null 2>&1)
cargo xtask test web --browsers chromium > "$LANE_OUT/web.log" 2>&1; r=$?
echo "== web rc=$r"; [ $r = 0 ] || rc=1
grep -E "TRINO_STORY|TRINO_TEST|\[web\]|FAIL" "$LANE_OUT/web.log" | head -40
for d in target/web-test/*/; do n=$(basename "$d"); cp "$d/story.png" "$LANE_OUT/web-story-$n.png" 2>/dev/null; done
exit $rc
