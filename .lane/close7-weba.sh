# Package 7 (#381): the measurement build of the web app (old street as committed).
set -e
export CARGO_TERM_COLOR=never
cargo test -p xtask --test bench_blob -- --nocapture
cargo xtask build web --release
cp -r target/web "$LANE_OUT/web"
du -sh "$LANE_OUT/web"
