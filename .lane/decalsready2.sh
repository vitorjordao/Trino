# Lane decals before "ready": the editor, xtask and the editor's headless UI tests.
export TRINO_REQUIRE_GPU=1
cargo test -p trino-editor -p xtask --no-fail-fast; a=$?
cargo test -p trino-editor ui_tests -- --ignored --test-threads=1; b=$?
echo "tools $a ui $b"
exit $((a + b))
