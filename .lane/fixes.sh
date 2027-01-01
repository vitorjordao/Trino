# Lane paint (#372), the third review's fixes: the editor's paint tests and the
# layout audit, the products' tests, the painted draws and lint; then each fix
# taken out again, where its test has to fail.
rc=0
run() { "$@"; r=$?; echo "exit $r: $*"; rc=$((rc + (r != 0))); }
ui() { xvfb-run -a cargo test -p trino-editor --bin trino-editor -- --ignored --test-threads=1 "$@"; }
run ui editor_layout_is_clean_at_minimum_and_default_sizes ui_tests_paint::
run cargo test -p trino-editor --no-fail-fast
run cargo test -p trino-asset-pipeline --lib --test paint --test paint_stage --test products --test foliage_stage --no-fail-fast
run cargo test -p trino-platform-pc --test memory_policy --test surface_layers --no-fail-fast
run cargo test -p xtask --test paint_cli --test paint_draw --test feature_matrix --test agents_sync --no-fail-fast
run cargo clippy --workspace --all-targets -- -D warnings
run cargo test -p xtask --test engine_checks --no-fail-fast
run cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings

# red <file> <old> <new> <command..>: with `old` replaced the command must fail.
red() {
  file=$1 old=$2 new=$3; shift 3
  python3 -c 'import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
sys.exit(1) if s.count(old) != 1 else open(p, "w").write(s.replace(old, new))' "$file" "$old" "$new" \
    || { echo "NO SUCH TEXT in $file: $old"; rc=$((rc + 1)); return; }
  if "$@"; then echo "NOT RED: $*"; rc=$((rc + 1)); else echo "red as expected: $*"; fi
  git checkout -q -- "$file"
}
app=crates/editor/src/app.rs
echo "== A"
red_a() {
  sed -i 's/let entity = match named_by(&self.open_doc(path)?.scene, &f) {/let entity = match named_by(\&snapshot, \&f) {/' $app
  grep -q 'named_by(&snapshot' $app || { echo "NO SUCH TEXT: A"; return 0; }
  ui ui_tests_paint::kept_strokes_on_two_parts
}
sed -i 's/let (mut written, mut left, mut failed) =/let snapshot = self.open_doc(path)?.scene.clone(); let (mut written, mut left, mut failed) =/' $app
if red_a; then echo "NOT RED: A"; rc=$((rc + 1)); else echo "red as expected: A"; fi
git checkout -q -- $app
echo "== B"
red $app 'let kept = self.write_kept_paint(path);' \
  'let kept = self.write_kept_paint(path); if let Some(e) = &kept { return Err(e.clone()); }' \
  ui ui_tests_paint::a_stroke_that_cannot_be_written
echo "== C"
red $app 'self.doc.is_at(path.clone());' \
  'self.doc.is_at(path.clone()); self.doc.unwritten.clear();' \
  ui ui_tests_paint::save_as_takes_the_kept_stroke
echo "== D"
red crates/editor/src/tools/brush.rs 'let held = job.kept.iter().find(|k| k.is_of(&item.owner, &item.name));' \
  'let held: Option<&PaintedFile> = None;' \
  ui ui_tests_paint::a_second_refused_stroke
echo "== E"
red crates/asset-pipeline/src/products/masks.rs 'o != item && world.solid(o) && !gone[o as usize];' \
  'o != item && world.solid(o) && (!gone.is_empty());' \
  cargo test -p trino-asset-pipeline --test paint_stage auto_masks_take_no_door
echo "== E, a leaf alone"
red crates/asset-pipeline/src/products/masks.rs '|i| i.stand_in() || is_leaf(i)' '|i| i.stand_in()' \
  cargo test -p trino-asset-pipeline --test paint_stage auto_masks_take_no_door
echo "== E, the key"
red crates/asset-pipeline/src/products/key.rs 'automatic masks.)
        item.vis,' 'automatic masks.)
        item.vis.is_some(),' \
  cargo test -p trino-asset-pipeline --test paint_stage auto_masks_take_no_door
echo "== G"
red crates/render-wgpu/src/renderer/paint.rs 'if !self.memory.kept.read(model.0) {' \
  'if false {' \
  cargo test -p trino-platform-pc --test memory_policy a_painted_draw_of_a_released
echo "failures $rc"
[ $rc = 0 ]
