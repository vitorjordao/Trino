set -u
export TRINO_REQUIRE_GPU=1
cargo test -p trino-platform-pc --test palette --test parallax --test decals --test cascades_off --no-fail-fast --no-run > /tmp/b.txt 2>&1 || { tail -30 /tmp/b.txt; exit 1; }
c=0
for t in palette parallax; do
  /usr/bin/time -v cargo test -p trino-platform-pc --test $t -- --nocapture > /tmp/$t.txt 2>&1 || c=1
  grep -E "^test .*FAILED|panicked at|^floor|^wall|^corner|pipelines after|^test result|Maximum resident|Elapsed" -A1 /tmp/$t.txt | head -60
done
exit $c
