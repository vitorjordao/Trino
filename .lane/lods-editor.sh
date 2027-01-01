# Lane lods: the editor's tests, its UI tests of this lane and the budgets, the fade.
cargo test --no-fail-fast -p trino-editor; a=$?
b=0
for t in a_consoles_master_saved_alone levels_of_detail_are_made platform_budget_shows the_budgets_of_a_large_scene ui_tests_materials; do
  cargo test -p trino-editor -- $t --ignored --test-threads=1 || { echo "FAILED $t"; b=1; }
done
cargo test -p trino-platform-pc --test lod_fade --test lod_levels; c=$?
echo "editor $a ui $b fade $c"
exit $((a + b + c))
