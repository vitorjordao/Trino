set -u
export TRINO_REQUIRE_GPU=1
c=0
/usr/bin/time -v cargo test -p xtask --test old_street_shots --test cli --no-fail-fast -- --nocapture > /tmp/street.txt 2>&1 || c=1
cargo test -p trino-platform-pc --test palette --test parallax --no-run > /tmp/b.txt 2>&1 || { tail -30 /tmp/b.txt; exit 1; }
for t in palette parallax; do
  /usr/bin/time -v cargo test -p trino-platform-pc --test $t -- --nocapture > /tmp/$t.txt 2>&1 || c=1
done
for t in street palette parallax; do
  echo "=== $t"; grep -E "^error|^test .*FAILED|panicked at|^golden|mean difference|^floor|^wall|^corner|pipelines after|^test result|Maximum resident|Elapsed" -A1 /tmp/$t.txt | head -60
done
exit $c
