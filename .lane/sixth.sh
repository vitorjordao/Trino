# Lane paint (#372) joined with decals (#373) and wave4-next: lint, the tests of
# the products, the masks, the decals, the watcher, the scene check and the
# pinned bake, the editor's paint and decal tests; then each new rule taken out,
# where its test has to fail.
rc=0
run() { "$@"; r=$?; echo "exit $r: $*"; rc=$((rc + (r != 0))); }
ui() { xvfb-run -a cargo test -p trino-editor --bin trino-editor -- --ignored --test-threads=1 "$@"; }
unit() { xvfb-run -a cargo test -p trino-editor --bin trino-editor -- "$@"; }
run cargo fmt --all --check
run cargo clippy --workspace --all-targets -- -D warnings
run cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web --target wasm32-unknown-unknown -- -D warnings
run cargo test -p trino-asset-pipeline --lib --test decals --test paint --test paint_stage --test products --test watch --test scene_check --test bake_pinned --no-fail-fast
run unit products:: budget::
run ui editor_layout_is_clean_at_minimum_and_default_sizes ui_tests_paint:: decal play_here budgets_of
run cargo test -p xtask --test cli --test paint_cli --test paint_draw --test feature_matrix --test agents_sync --test engine_checks --no-fail-fast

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
echo "== the burns before the masks"
red crates/asset-pipeline/src/products/masks.rs '    burned(input, burns, out);' '    let _ = (burns, burned);' \
  cargo test -p trino-asset-pipeline --test decals a_model_with_a_burn
echo "== layer weights"
red crates/asset-pipeline/src/products/decals.rs 'if it.colors_weigh_layers() {' 'if false {' \
  cargo test -p trino-asset-pipeline --test decals a_burn_leaves_layer
echo "== a job from before a stroke"
red crates/editor/src/products.rs 'let old = read != rev;' 'let old = read != read;' \
  unit what_a_job_read_before
echo "== 1, a burn that only meets layer weights"
red crates/asset-pipeline/src/products/decals.rs 'if changed == 0 && weighed.is_none() {' 'if changed == 0 {' \
  cargo test -p trino-asset-pipeline --test decals a_burn_leaves_layer
echo "== 2, Play here and the masks"
red crates/editor/src/play.rs 'let chunks = products::apply_chunked(&mut resolved, &made);' \
  'let chunks = { products::apply(&mut resolved, &made); made.chunks.clone() };' ui play_here_draws_the_painted
echo "== 3, the budgets count the paint"
red crates/editor/src/budget.rs 'stages: Stages(Stages::DECALS.0 | Stages::MASKS.0),' 'stages: Stages::DECALS,' \
  unit the_platform_budgets_count_the_paint
echo "== 3, a paint file changes the budgets"
red crates/editor/src/app.rs 'assets.wrapping_add(self.products_rev))' 'assets)' \
  ui the_budgets_of_a_painted_scene
echo "== 4, a stroke on a burned item"
red crates/editor/src/viewport.rs 'brush.mask(i).is_some() && overlay.is_some_and(|o| o.copies.contains(&i));' 'false && brush.mask(i).is_some();' \
  ui a_stroke_on_a_burned_instance
echo "failures $rc"
[ $rc = 0 ]
