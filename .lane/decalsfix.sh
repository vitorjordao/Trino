# Lane decals: the review's findings 1 to 4, their tests, and each test against
# its fix taken out (it must fail there).
run() { "$@" > /tmp/t.log 2>&1; r=$?; [ $r = 0 ] || grep -E "^error|panicked|FAILED|^test result: F|assert" -A6 /tmp/t.log | head -60; return $r; }
cargo fmt --all --check; fmt=$?
run cargo clippy -p trino-asset-pipeline -p trino-editor -p trino-scene -p trino-core -p castle64 --all-targets -- -D warnings; clippy=$?
run cargo test --no-fail-fast -p trino-asset-pipeline --test decals --test products --test scene_check; pipe=$?
run cargo test -p trino-asset-pipeline --lib products; lib=$?
run cargo test -p xtask --test asset_groups the_browser; web_list=$?
run cargo test -p xtask --test cli assets_pc_bakes; cli=$?
echo "fmt $fmt clippy $clippy pipeline $pipe lib $lib web_list $web_list cli $cli"

# Without each fix, its test fails.
broken() { # <file> <sed script> <test command...>
  f=$1; cp "$f" /tmp/keep; sed -i "$2" "$f"; shift 2
  if cmp -s "$f" /tmp/keep; then echo "the mutation did not apply: $f"; return 1; fi
  "$@" > /tmp/m.log 2>&1; r=$?
  cp /tmp/keep "$f"
  grep -E "^test .*FAILED|panicked at|^error(\[|:)" /tmp/m.log | head -4
  [ $r != 0 ]
}
broken examples/castle64/src/selftest.rs 's/^    DECALS_GROUP,$/    PHYSICS_GROUP,/' \
  cargo test -p xtask --test asset_groups the_browser; m1=$?
broken crates/asset-pipeline/src/products/decals.rs 's/for z in at\.bends() {/for z in at.bends().take(0) {/' \
  cargo test -p trino-asset-pipeline --test decals a_fade_takes; m2=$?
broken crates/scene/src/bake.rs '/flags |= (p\.flags\.0 as u32 >> 2) << 20;/d' \
  cargo test -p trino-asset-pipeline --test decals a_baked_scene_keeps; m3=$?
broken crates/asset-pipeline/src/products/decals.rs 's/for (cell, mesh) in cut\.by_cell() {/for (cell, mesh) in [(item.cell, cut.mesh.clone())] {/' \
  cargo test -p trino-asset-pipeline --test decals a_decal_is_in_the_cell; m4=$?
echo "fails without its fix: 1=$m1 2=$m2 3=$m3 4=$m4"
exit $((fmt + clippy + pipe + lib + web_list + cli + m1 + m2 + m3 + m4))
