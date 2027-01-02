# Lane decals: the editor's tests that depend on its text-file watcher.
export TRINO_REQUIRE_GPU=1
cargo clippy -p trino-editor --all-targets -- -D warnings; a=$?
cargo test -p trino-editor; b=$?
cargo test -p trino-editor -- --ignored --test-threads=1 ui_tests_level_files ui_tests_paths ui_tests_problems ui_tests_follow ui_tests_kept outside external edit_writes reload; c=$?
echo "clippy $a unit $b ui $c"
exit $((a + b + c))
