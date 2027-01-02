#!/bin/bash
# Breaks one thing at a time and asks that the test which holds it fails.
# A mutant counts only when its test ran and panicked: a build error or an
# edit that changed nothing is an error of this script.
export CARGO_TERM_COLOR=never
rc=0; n=0
mutant() { # <label> <test name> <command...>
  local label=$1 test=$2; shift 2; n=$((n + 1))
  local log=$LANE_OUT/mutant-$n.log
  echo "--- $n. $label"
  if git diff --quiet; then echo "SCRIPT ERROR: the edit changed nothing"; rc=1; return; fi
  git diff -U0 | grep -E '^[+-]' | grep -vE '^(\+\+\+|---)' | cut -c1-160
  "$@" > "$log" 2>&1
  if grep -qE "^test (.*::)?$test \.\.\. FAILED" "$log"; then
    echo "CAUGHT by $test:"; grep -A3 "panicked at" "$log" | cut -c1-260 | head -5
    grep -E "^test .*FAILED|^test result" "$log"
  elif grep -q "^error" "$log"; then echo "SCRIPT ERROR: it did not build"; grep -A6 "^error" "$log" | head -20; rc=1
  else echo "SURVIVED"; grep -E "^test " "$log"; rc=1; fi
  git checkout -q -- .
}
X="cargo test -p xtask --test"; PC="cargo test -p trino-platform-pc"

sed -i 's/pos: (0.0, 3.0, 1.5)/pos: (0.0, 4.0, 1.5)/' xtask/tests/kit.rs
mutant "one side of four stands 1 m higher" a_house_on_a_slope_floats_nowhere_until_its_foundation_is_cut_short $X kit -- a_house_on_a_slope
P=crates/asset-pipeline/src/products
M="$X merge -- a_proxy_draws_with_cells"; T=a_proxy_draws_with_cells_and_shadow_casters
sed -i 's/let indoors = |t: &\[V3; 3\]| rooms.iter()/let indoors = |t: \&[V3; 3]| false \&\& rooms.iter()/' $P/proxy.rs
mutant "the proxy keeps what is indoors" $T $M
perl -0pi -e 's/(model: Some\(base\),\n\s+)cell,/$1cell: if cell == NO_CELL { cell } else { NO_CELL },/' $P/merge.rs
mutant "a room's cluster forgets its cell" $T $M
sed -i 's/if soup.casts {/if false \&\& soup.casts {/' $P/proxy.rs
mutant "the proxy casts no shadow" $T $M
sed -i 's/node.lod.push((distance, reach, None));/let _ = (distance, reach);/' $P/proxy.rs
mutant "the clusters stay under their proxy" $T $M
sed -i 's/(name: "leaf", static: false, transform: (pos: (0.0, 1.25, 2.1)/(name: "leaf", static: false, transform: (pos: (0.0, -9.0, 2.1)/' xtask/tests/merge.rs
mutant "the proxy's hole is seen: no leaf in the doorway" $T $M
echo "$n mutants, rc $rc"
exit $rc
