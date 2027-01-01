# Lane merge (#378): a street of four houses made of repository pieces, its
# frame and memory on each target with the pieces static and without.
gen() { # gen <static: true|false> <proxy line>
  cat <<HEAD
(version: 18, name: "zz-merge-street", environment: (clear: (120, 150, 200), camera: (eye: (2.0, 3.0, -12.0), target: (0.0, 1.5, 4.0), fov: 60.0)),
 entities: [
HEAD
  for h in 0 1 2 3; do
    px=$(( h * 6 - 9 ))
    echo "(name: \"house$h\", static: $1, $2 transform: (pos: ($px.0, 0.0, 6.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), children: ["
    i=0
    for y in 0 1 2; do for dx in -2 -1 0 1 2; do
      echo "(name: \"w$h-$i\", transform: (pos: ($dx.0, $y.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/wall\", material: Some(\"materials/stone\")))),"; i=$((i+1))
    done; done
    for dx in -2 -1 0 1 2; do echo "(name: \"r$h-$dx\", transform: (pos: ($dx.0, 3.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/c64_block_roof\"))),"; done
    for dx in -2 2; do echo "(name: \"p$h-$dx\", transform: (pos: ($dx.0, 0.5, -0.7), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/pillar\"))),"; done
    echo "(name: \"c$h\", transform: (pos: (0.0, 0.3, -1.2), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/crate\"))),"
    echo "]),"
  done
  echo "])"
}
mkdir -p target && cargo build -q --release -p xtask || exit 1
x=./target/release/xtask
rc=0
s=scenes/zz-merge-street.scene.ron
for variant in plain static proxy; do
  case $variant in plain) gen false "" ;; static) gen true "" ;; proxy) gen true "proxy: At(20.0)," ;; esac > $s
  echo "=== $variant"
  $x scene check > "$LANE_OUT/check-$variant.txt" 2>&1 || { echo "error: scene check"; tail -20 "$LANE_OUT/check-$variant.txt"; rc=1; }
  for p in pc web n64 3ds; do
    echo "--- budget $variant $p"
    $x scene budget $s --platform $p || rc=1
    $x scene shot $s --platform $p --size 640x480 --out "$LANE_OUT/$variant-$p.png" || rc=1
  done
  for p in pc n64 3ds web; do
    echo "--- memory $variant $p"
    $x assets report --platform $p > "$LANE_OUT/memory-$variant-$p.txt" 2>&1 || rc=1
    grep -i "zz-merge\|^error" "$LANE_OUT/memory-$variant-$p.txt" | head -8
  done
done 2>&1 | tee "$LANE_OUT/street.txt"
rm -f $s
grep -q "^error" "$LANE_OUT/street.txt" && rc=1
exit $rc
