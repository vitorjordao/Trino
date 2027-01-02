# The old street's goldens on this machine's driver, its pictures kept.
export CARGO_TERM_COLOR=never
cargo test -p xtask --test old_street_shots the_street_matches -- --nocapture > "$LANE_OUT/shots.txt" 2>&1; r=$?
grep -E "differs|mean diff|test result|^error" "$LANE_OUT/shots.txt"
cp -r tests/golden/pc/actual "$LANE_OUT/actual" 2>/dev/null
vulkaninfo --summary 2>/dev/null | grep -iE "deviceName|driverInfo" || apt list --installed 2>/dev/null | grep -i mesa-vulkan
exit $r
