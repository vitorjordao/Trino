# the two tests in one process, with the fix, then without it (must fail there)
t() { cargo test -p trino-editor -- --ignored --test-threads=1 hierarchy_select_palette a_second_opening a_part_is_clicked; }
t; with=$?
sed -i '' 's/    std::fs::remove_file(stamp).unwrap();/    let _ = stamp;/' crates/editor/src/ui_tests.rs
git diff --stat
t; without=$?
echo "with the fix: $with, without it: $without (must not be 0)"
[ $with = 0 ] && [ $without != 0 ]
