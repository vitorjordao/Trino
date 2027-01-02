# The memo pan check must fail without the change (negative run, #361).
set -u
export TRINO_EMU_TIMEOUT=3600 TRINO_EMU_IDLE=600
sed -i 's|let colored = w\[0\] \& rsp::COLORED != 0;|let colored = w[0] \& (rsp::COLORED \| rsp::TEXTURED) != 0;|' crates/platform-n64/src/renderer.rs
grep -q 'let colored = w\[0\] & (rsp::COLORED | rsp::TEXTURED) != 0;' crates/platform-n64/src/renderer.rs || { echo "sed missed"; exit 1; }
cargo xtask test n64 --expansion-pak on > "$LANE_OUT/ares.log" 2>&1
echo "self-test without the change rc=$?"
grep -E "memo pan|TRINO_TEST_FAIL|TEST FAIL" "$LANE_OUT/ares.log" | cut -c1-200 | head -8
grep -q "TRINO_TEST_FAIL:rsp memo pan" "$LANE_OUT/ares.log" && echo "the check fails without the change, as it must"
