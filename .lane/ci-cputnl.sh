set -u
export TRINO_REQUIRE_GPU=1 TRINO_PC_TNL=cpu
(while sleep 20; do free -m | awk 'NR==2{print $3}'; done > /tmp/mem.txt) &
cargo test -p trino-platform-pc --no-fail-fast > /tmp/out.txt 2>&1; c=$?
grep -E "^test .*FAILED|panicked at|^---- " -A5 /tmp/out.txt | head -150
grep -E "^test result" /tmp/out.txt | awk '{p+=$4; f+=$6} END {print p " passed, " f " failed"}'
echo "peak memory MB: $(sort -n /tmp/mem.txt | tail -1)"
exit $c
