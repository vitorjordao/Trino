# The base console's image before (the branch's base) and after, then its self-test: n64gaps.sh
sizes() { docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "^\.text|^\.data|^\.bss|^Total"; mips64-elf-nm -S --size-sort -C /w/trino.elf' > "$LANE_OUT/$1"; echo "== $1"; grep -E "^\.text|^\.data|^\.bss|^Total" "$LANE_OUT/$1"; }
git fetch -q --depth=1 origin 08217df197bf7962ad10c087422135f3fef6e7b6 && git worktree add -q ../base FETCH_HEAD && (cd ../base && cargo xtask build n64 && sizes before.txt); b=$?
cargo xtask build n64 && sizes after.txt
cargo xtask test n64 --expansion-pak off > "$LANE_OUT/test.txt" 2>&1; r=$?
grep -E "TRINO_HEAP|TRINO_MEM|TRINO_TEST|^error" "$LANE_OUT/test.txt" | cut -c1-200 | head -30
echo "base $b test $r"
exit $((b + r))
