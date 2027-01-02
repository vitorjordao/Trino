# Lane paint (#372): the editor's paint tests with the one added for a save after
# the list moved, and that test red without the fix.
rc=0
run() { "$@"; r=$?; echo "exit $r: $*"; rc=$((rc + (r != 0))); }
ui() { xvfb-run -a cargo test -p trino-editor --bin trino-editor -- --ignored --test-threads=1 "$@"; }
run ui editor_layout_is_clean_at_minimum_and_default_sizes ui_tests_paint::
app=crates/editor/src/app.rs
old='let owner = f.owner_in(scene).ok_or_else(gone)?;'
[ "$(grep -c "$old" $app)" = 1 ] || { echo "NO SUCH TEXT"; rc=$((rc + 1)); }
sed -i 's/let owner = f\.owner_in(scene)\.ok_or_else(gone)?;/let owner = f.owner.clone();/' $app
if ui ui_tests_paint::a_kept_stroke_is_saved; then echo "NOT RED"; rc=$((rc + 1)); else echo "red as expected"; fi
git checkout -q -- $app
echo "failures $rc"
[ $rc = 0 ]
