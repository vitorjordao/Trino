# Lane cascades (#379): the base console and every test of the workspace.
cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"' > "$LANE_OUT/size.txt"
cat "$LANE_OUT/size.txt"
cargo xtask test n64 --expansion-pak off; n=$?
rm -rf target/n64
cargo test --workspace --no-fail-fast 2>&1 | tee "$LANE_OUT/tests.log"; t=${PIPESTATUS[0]}
TRINO_PC_TNL=cpu cargo test --no-fail-fast -p trino-platform-pc --test cascades --test cascades_off; c=$?
cargo test -p trino-editor shadows_panel -- --ignored --test-threads=1; p=$?
echo "n64 $n tests $t cpu $c panel $p"
exit $((n + t + c + p))
