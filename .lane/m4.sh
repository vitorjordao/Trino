# Lane merge (#378): the calls rule measured: the sixty pieces (draws and
# calls, and the N64 look with no 16-bit write and with the normals view) and
# the street copy.
gen() { # gen <name> <static>
  echo "(version: 18, name: \"$1\", environment: (clear: (120, 150, 200), camera: (eye: (0.0, 7.0, -8.0), target: (0.0, 0.0, 3.0), fov: 60.0)), entities: ["
  echo "(name: \"yard\", static: $2, children: ["
  kinds=(crate stone rock pillar wall ramp tree-trunk tree-top lamp-post coin-ring)
  for i in $(seq 0 59); do
    k=${kinds[$(( (i * 7) % 10 ))]}
    x=$(python3 -I -c "print(round(($i % 10) * 1.2 - 5.4, 2))")
    z=$(python3 -I -c "print(round(($i // 10) * 1.2, 2))")
    r=$(( (i * 37) % 360 ))
    echo "(name: \"d$i\", transform: (pos: ($x, 0.25, $z), rot: (0.0, $r.0, 0.0), scale: (0.4, 0.4, 0.4)), model: Some((path: \"models/$k\"))),"
  done
  echo "]),"
  echo "])"
}
for v in plain static; do
  case $v in plain) s=false ;; *) s=true ;; esac
  gen zz-debris-$v $s > scenes/zz-debris-$v.scene.ron
  printf '\n[scenes.zz-debris-%s]\nfile = "scenes/zz-debris-%s.scene.ron"\n' $v $v >> assets/manifest.toml
done
cargo build -q --release -p xtask || exit 1
x=./target/release/xtask
rc=0
for v in plain static; do
  for p in pc web n64 3ds; do
    echo "== debris $v $p"
    $x scene budget scenes/zz-debris-$v.scene.ron --platform $p > "$LANE_OUT/debris-$v-$p.txt" 2>&1 || rc=1
    grep -E "draws,|calls|merge:|static entities|left alone|^error" "$LANE_OUT/debris-$v-$p.txt" | head -14
  done
  shot="$x scene shot scenes/zz-debris-$v.scene.ron --platform n64 --size 320x240"
  $shot --out "$LANE_OUT/debris-$v-n64.png" >/dev/null 2>&1 || rc=1
  TRINO_LOOK=off $shot --out "$LANE_OUT/debris-$v-off.png" >/dev/null 2>&1 || rc=1
  $shot --view normals --out "$LANE_OUT/debris-$v-normals.png" || echo "no normals view"
done
for v in plain static proxy; do
  for p in pc web 3ds n64; do
    echo "== budget $v $p"
    $x scene budget scenes/zz-$v-street.scene.ron --platform $p > "$LANE_OUT/budget-$v-$p.txt" 2>&1 || rc=1
    grep -E "draws,|calls|merge:|static entities|left alone|proxies:|^error" "$LANE_OUT/budget-$v-$p.txt" | head -20
    echo "kept apart: $(grep -c 'kept apart' "$LANE_OUT/budget-$v-$p.txt")"
  done
done
exit $rc
