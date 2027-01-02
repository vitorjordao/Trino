set -u
# The broken-export check of the walk's unlink, and its tests.
r=0
run() { echo "== $* ($(date +%T))"; "$@" || { echo "STEPFAIL: $*"; r=1; }; }
run cargo fmt --all
TRINO_BLESS=1 run cargo test -p old-street --test codegen the_walk_collision
ls -l examples/old-street/src/walk.tscn
# An export broken on purpose: the walk's hand-off must still write it again.
cp examples/old-street/src/walk.tscn "$LANE_OUT/"
mkdir -p target
cp examples/old-street/src/street_pc.rs target/street_pc.keep
sed -i '0,/^        name: /s/^        name: /        no_such_field: 0,\n        name: /' examples/old-street/src/street_pc.rs
grep -c no_such_field examples/old-street/src/street_pc.rs
run cargo xtask scene export scenes/old-street.scene.ron examples/old-street/src/street_pc.rs
echo "== the rewritten export against the one before"
cmp examples/old-street/src/street_pc.rs target/street_pc.keep && echo same || { echo "STEPFAIL: export differs"; r=1; }
cp target/street_pc.keep examples/old-street/src/street_pc.rs
run cargo test -p old-street --no-fail-fast -- --nocapture
run cargo clippy -p old-street -p xtask --all-targets -- -D warnings
run cargo build -p old-street --no-default-features
run cargo test -p xtask --no-fail-fast --test replay_cli
run git status --short
echo "== done ($(date +%T))"
exit $r
