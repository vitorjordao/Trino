# Lane doors: lint, the crates it touches, the guards, the 3DS type-check.
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p trino-core -p trino-scene -p trino-fuzz -p castle64 -p trino-app-pc; c=$?
cargo test --no-fail-fast -p trino-asset-pipeline --features watch; d=$?
cargo test --no-fail-fast -p trino-editor; e=$?
cargo test --no-fail-fast -p trino-editor -- --ignored --test-threads=1 a_selection_is_wrapped_in_a_cell the_status_bar_counts_notes_with_the_warnings editor_layout_is_clean a_wrap_under_a_turned_parent_keeps_places_and_undoes_at_once; f=$?
cargo test --no-fail-fast -p xtask --test engine_checks --test asset_groups --test feature_matrix --test agents_sync --test scene_codegen --test showcase_render --test cell_streaming --test dep_graph --test art_tools --test ron_line_ends; g=$?
cargo xtask scene check > "$LANE_OUT/scene-check.txt" 2>&1; h=$?; tail -20 "$LANE_OUT/scene-check.txt"
cargo xtask assets check; i=$?
cargo xtask agents sync; git status --porcelain -- .claude .agents | tee "$LANE_OUT/mirrors.txt" | grep . && j=1 || j=0
rustup toolchain install nightly-2026-11-18 --profile minimal --component rust-src
cargo +nightly-2026-11-18 check -Zbuild-std=core,alloc --target armv6k-nintendo-3ds -p trino-platform-3ds -p castle64 -p showcase --release; k=$?
echo "fmt $a clippy $b core+scene $c pipeline $d editor $e ignored $f xtask $g scene-check $h assets $i mirrors $j 3ds $k"
exit $((a + b + c + d + e + f + g + h + i + j + k))
