# The base console's self-test and the image's size, building the images when
# this branch can't restore them from the cache (the name must not start with
# "n64": that makes the workflow require the cache).
set -u
rustup toolchain install "${TRINO_NIGHTLY:-nightly-2026-11-18}" --profile minimal --component rust-src || exit 1
cargo xtask emulators setup ares || exit 1
cargo xtask build n64 || exit 1
docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/size.txt"
grep -E "^\.|^Total" "$LANE_OUT/size.txt" | head -20
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/selftest.log" 2>&1; r=$?
cargo xtask test n64 --expansion-pak on > "$LANE_OUT/selftest-pak.log" 2>&1 || r=1
grep -E "TRINO_TEST|golden|perf" "$LANE_OUT/selftest-pak.log" | tail -20
grep -E "TRINO_HEAP|TRINO_MEM|TRINO_TEST|heap|slack" "$LANE_OUT/selftest.log" | head -60
exit $r
