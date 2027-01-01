# Lane decals: scene check's time on main, the base and the branch (release,
# alternating), the time to cut on 10,000 entities, pictures of a decal over a
# corner and a sill, and the browser self-test (Chromium).
root=$PWD
cargo test --release -p trino-asset-pipeline --test decals -- --ignored --nocapture > "$LANE_OUT/cut-time.txt" 2>&1; a=$?
grep -iE "ms|test result|cut" "$LANE_OUT/cut-time.txt" | tail -8
nproc
for pair in main:88fe6c0c5118849636fea9575f49c75c62a6fbde base:c52eab15e2f55f9256fa61997636e42ccf7cd7c1; do
  name=${pair%%:*}; rev=${pair#*:}
  git fetch -q --depth 1 origin "$rev" && git worktree add -q "../$name" FETCH_HEAD && (cd "../$name" && cargo build -q --release -p xtask)
done
cargo build -q --release -p xtask; b=$?
for tree in ../main ../base "$root"; do (cd "$tree" && ./target/release/xtask scene check > /dev/null 2>&1); done
for round in 1 2 3 4 5; do
  order="../main ../base $root"; [ $((round % 2)) = 0 ] && order="$root ../base ../main"
  for tree in $order; do
    (cd "$tree" && s=$(date +%s%N); ./target/release/xtask scene check >/dev/null 2>&1; rc=$?; e=$(date +%s%N)
     echo "scene check $(basename "$PWD") round $round: $(( (e - s) / 1000000 )) ms, exit $rc")
  done
done | tee "$LANE_OUT/scene-check-time.txt"

cat > scenes/zz-decal-corner.scene.ron <<'SCENE'
(
    version: 18,
    name: "zz-decal-corner",
    environment: (clear: (40, 44, 52), camera: (eye: (2.0, 2.7, 2.2), target: (0.2, 1.8, 0.2), fov: 50.0)),
    entities: [
        (name: "wall", static: true, transform: (pos: (2.0, 0.0, -0.1), rot: (0.0, 0.0, 0.0), scale: (4.0, 3.0, 0.2)), model: Some((path: "models/wall"))),
        (name: "side", static: true, transform: (pos: (-0.1, 0.0, 2.0), rot: (0.0, 0.0, 0.0), scale: (0.2, 3.0, 4.0)), model: Some((path: "models/wall"))),
        (name: "sill", static: true, transform: (pos: (0.4, 1.75, 0.1), rot: (0.0, 0.0, 0.0), scale: (0.8, 0.12, 0.2)), model: Some((path: "models/wall"))),
        (name: "mark", static: true, transform: (pos: (0.25, 1.9, 0.25), rot: (0.0, 45.0, 0.0), scale: (1.0, 1.0, 1.0)),
         decal: Some((material: "materials/selftest-decal", size: (1.2, 1.0, 1.0), rect: (0.0, 0.5, 1.0, 0.75)))),
    ],
)
SCENE
c=0
for p in pc n64 web; do cargo xtask scene shot scenes/zz-decal-corner.scene.ron --platform $p --size 640x480 --out "$LANE_OUT/corner-$p.png" || c=1; done
rm scenes/zz-decal-corner.scene.ron

(cd tools/web-test && npm ci && npx playwright install --with-deps chromium) \
  && cargo xtask build web --release && xvfb-run -a cargo xtask test web --no-build --browsers chromium > "$LANE_OUT/web.txt" 2>&1; d=$?
grep -E "TRINO_STEP:decals|TRINO_TEST|golden|^error" "$LANE_OUT/web.txt" | head -20
echo "cut $a build $b shots $c web $d"
exit $((a + b + c + d))
