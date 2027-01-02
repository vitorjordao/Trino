# The N64 self-test and goldens with the submesh hull check, both consoles.
set -u
export TRINO_EMU_TIMEOUT=3600 TRINO_EMU_IDLE=600
cargo xtask test n64 --expansion-pak both > self.log 2>&1; r=$?
echo "n64-selftest=$r"
grep -hE "TRINO_TEST_|TRINO_HEAP|TRINO_MEM|FAIL|panic|golden|perf" self.log | cut -c1-200 | tail -40
cp self.log "$LANE_OUT/"
[ $r = 0 ]
