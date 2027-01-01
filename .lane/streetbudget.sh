# Lane merge (#378): the street copy's budgets on every target, final rules.
cargo build -q --release -p xtask || exit 1
x=./target/release/xtask
rc=0
for v in plain static proxy; do
  for p in pc web 3ds n64; do
    echo "== budget $v $p"
    $x scene budget scenes/zz-$v-street.scene.ron --platform $p > "$LANE_OUT/budget-$v-$p.txt" 2>&1 || rc=1
    grep -E "draws,|merge:|static entities|left alone|proxies:|proxy |drawing GPU|draws on|^error" "$LANE_OUT/budget-$v-$p.txt" | head -30
    echo "kept apart: $(grep -c 'kept apart' "$LANE_OUT/budget-$v-$p.txt")"
  done
done
exit $rc
