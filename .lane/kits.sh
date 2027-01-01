# Lane kits (#370): formatting, the scene, xtask and editor tests of the kits.
cargo fmt --all --check; f=$?
cargo test --no-fail-fast -p trino-scene; s=$?
cargo test --no-fail-fast -p xtask --test kit --test feature_matrix --test agents_sync \
  --test doc_snippets --test scene_codegen --test dep_graph; x=$?
cargo test -p trino-editor -- ui_tests_kit layout_audit --ignored --test-threads=1 --nocapture; e=$?
cargo xtask kit check old_town; k=$?
cargo xtask scene check; c=$?
cargo xtask assets check; g=$?
echo "fmt $f scene $s xtask $x editor $e kit $k scene-check $c assets $g"
exit $((f + s + x + e + k + c + g))
