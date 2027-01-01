# Lane cascades (#379): the one-map frames as the epic (b46be6e1) draws them on
# this machine's GPU, for the "cascades off" golden.
set -e
git fetch -q --depth 1 origin b46be6e1b419ecd5819a5e5daec5b2e35b51d08e
git worktree add -q --detach ../base FETCH_HEAD
cp crates/platform-pc/tests/cascades_off.rs ../base/crates/platform-pc/tests/
cd ../base
mkdir -p tests/golden/pc
TRINO_BLESS=1 cargo test -p trino-platform-pc --test cascades_off -- --nocapture
cp tests/golden/pc/cascades_off_base.png "$LANE_OUT/cascades_off_base.lavapipe.png"
cp tests/golden/pc/cascades_off_linear.png "$LANE_OUT/cascades_off_linear.lavapipe.png"
