# The walk's compiled-in scenes exported again (SceneNode grew fields with
# env/wave4-next), then the walk's own tests and the door's light.
set -e
# xtask links the walk (`replay run --platform pc`), so a stale export keeps
# xtask itself from building: drop the link to export, then put it back.
sed -i '/^old-street = /d' xtask/Cargo.toml
sed -i '/"old-street" => Box::new(old_street::/d' xtask/src/replay.rs
cargo xtask scene export scenes/walk-street.scene.ron examples/old-street/src/walk_gen.rs
cargo xtask scene export scenes/old-street.scene.ron examples/old-street/src/street_pc.rs
cargo xtask scene export --platform n64 scenes/old-street.scene.ron examples/old-street/src/street_n64.rs
git checkout -- xtask/Cargo.toml xtask/src/replay.rs Cargo.lock
cp examples/old-street/src/walk_gen.rs examples/old-street/src/street_pc.rs examples/old-street/src/street_n64.rs "$LANE_OUT/"
r=0
cargo test -p old-street --no-fail-fast -- --nocapture > "$LANE_OUT/old-street.txt" 2>&1 || r=1
grep -E "test result|panicked|stale|at most" "$LANE_OUT/old-street.txt" || true
TRINO_REQUIRE_GPU=1 cargo test -p trino-platform-pc --test door_light -- --nocapture || r=1
exit $r
