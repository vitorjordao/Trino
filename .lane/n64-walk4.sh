# The walk's recording replayed in ares without the Expansion Pak (the lane's
# checkout only: `replay run` boots with it).
sed -i 's|crate::n64::boot_for_lines(project, true, \&mut on_line)?,|crate::n64::boot_for_lines(project, false, \&mut on_line)?,|' xtask/src/replay.rs
grep -q 'boot_for_lines(project, false, &mut on_line)?' xtask/src/replay.rs || exit 1
cargo xtask replay run examples/old-street/walk.trec --platform n64 > "$LANE_OUT/n64-replay-4mb.txt" 2>&1 && r=0 || r=$?
grep -hE "TRINO_REPLAY|TRINO_HW|TRINO_MEM|^replay|^error|\[n64\] (TEST|ROM)" "$LANE_OUT/n64-replay-4mb.txt" | cut -c1-300 | tail -20
exit $r
