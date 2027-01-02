# The walk's recording replayed in ares (the CI step of the `n64` job).
cargo xtask replay run examples/old-street/walk.trec --platform n64 > "$LANE_OUT/n64-replay.txt" 2>&1 && r=0 || r=$?
grep -hE "TRINO_REPLAY|^replay|^error|\[n64\] (TEST|ROM)" "$LANE_OUT/n64-replay.txt" | cut -c1-300 | tail -20
exit $r
