# Lane merge (#378): the 3DS self-test in Azahar with a temporary bench that
# draws the street (a measurement copy in this snapshot, never committed).
rc=0
# The baseline: the sphere test alone and the 3DS's 8 m clusters (b62effd6).
python3 -I - <<'Q' || exit 1
def edit(p, a, b):
    s = open(p).read()
    assert s.count(a) == 1, (p, a)
    open(p, 'w').write(s.replace(a, b))
edit('crates/core/src/render3d/hw.rs', 'if !(past > 0.0 && (past * past > r2 || hull_ahead(mesh, mv, ctx.near, 0.0))) {', 'if !(past > 0.0 && past * past > r2) {')
edit('crates/asset-pipeline/src/products/merge.rs', 'Target::N3ds => (16.0, 16.0, 8_192, 16.0),', 'Target::N3ds => (8.0, 8.0, 8_192, 8.0),')
# (The near-floor step holds the new rule: without it here.)
p = 'apps/3ds/src/main.rs'
s = open(p).read()
i = s.index('gpu_tnl_frame(renderer, "near-floor"')
j = s.index('})?;', i) + 4
open(p, 'w').write(s[:i] + 'let _ = (camera, floor, block);' + s[j:])
Q
python3 -I - <<'P' || exit 1
p = 'apps/3ds/src/main.rs'
s = open(p).read()
a = '''            "TRINO_FRAME:{}{label} avg_us={avg} max_us={max} frames={FRAMES} fps={} cpu_us={} {} {stereo}\\n",'''
assert s.count(a) == 1
s = s.replace(a, '''            "TRINO_FRAME:{}{label} avg_us={avg} max_us={max} frames={FRAMES} fps={} cpu_us={} {} {stereo} gpu_draws={} models={} off_gpu={}\\n",''')
a = '''            trino_core::Platform::memory(platform).heap_field()
        ));
    }'''
assert s.count(a) == 1
s = s.replace(a, '''            trino_core::Platform::memory(platform).heap_field(),
            trino_core::Renderer::stats(renderer).tnl.gpu_draws,
            trino_core::Renderer::stats(renderer).models,
            trino_platform_3ds::off_gpu_list(&renderer.gpu_rejects().map(u32::from))
        ));
    }''')
a = '''                    // 6) The showcase's touch panel'''
assert s.count(a) == 1
s = s.replace(a, '''                    street_bench(renderer, platform);
''' + a)
a = '''    /// The `--trace` session of the worker check's jobs'''
assert s.count(a) == 1
s = s.replace(a, '''    /// A measurement, never committed: the street's baked scenes, 30
    /// frames each.
    #[inline(never)]
    fn street_bench(renderer: &mut N3dsRenderer, platform: &mut N3dsPlatform) {
        use trino_core::Renderer;
        for view in ["street", "wall"] {
            for variant in ["plain", "static", "proxy"] {
                let name = format!("scenes/zz-{variant}-{view}");
                let id = trino_core::BlobId::from_path(&name);
                let bytes = trino_core::Platform::blob(platform, id);
                let Some(scene) = bytes.and_then(|b| trino_core::BakedScene::parse(b).ok())
                else {
                    runtime::log(&format!("TRINO_BENCH:{name} missing\\n"));
                    continue;
                };
                let nodes: alloc::vec::Vec<trino_core::SceneNode> = scene.nodes().collect();
                let (camera, light, clear) = (scene.camera(), scene.light(), scene.clear());
                let mut draw = |r: &mut N3dsRenderer| {
                    r.begin_frame(clear);
                    r.set_camera(&camera);
                    r.set_light(&light);
                    let root = trino_core::Mat34::IDENTITY;
                    trino_core::scene::draw_nodes(r, &nodes, &root, 0.0, camera.eye);
                    r.end_frame();
                };
                for _ in 0..4 {
                    draw(renderer);
                }
                let _ = renderer.take_wait_us();
                let mut cpu = 0u32;
                for _ in 0..30 {
                    let t0 = runtime::now_us();
                    draw(renderer);
                    let us = runtime::now_us().wrapping_sub(t0);
                    cpu += us.saturating_sub(renderer.take_wait_us());
                }
                let stats = Renderer::stats(renderer);
                let off = renderer.gpu_rejects().map(u32::from);
                runtime::log(&format!(
                    "TRINO_BENCH:{name} cpu_us={} models={} gpu_draws={} gpu_tris={} cpu_tris={} off_gpu={}\\n",
                    cpu / 30,
                    stats.models,
                    stats.tnl.gpu_draws,
                    stats.tnl.gpu_tris,
                    stats.tnl.emitted,
                    trino_platform_3ds::off_gpu_list(&off),
                ));
            }
        }
    }

''' + a)
open(p, 'w').write(s)
P
docker run --rm -v "$PWD:/w" -w /w devkitpro/devkitarm:latest bash -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain nightly --component rust-src && export PATH=$HOME/.cargo/bin:$PATH && rustup toolchain install stable --profile minimal && cargo xtask build 3ds --selftest' > "$LANE_OUT/build.log" 2>&1; r=$?; echo "3ds build $r"; rc=$((rc + r))
[ $r = 0 ] || { grep -E "^error|panicked" -A8 "$LANE_OUT/build.log" | head -60; exit 1; }
sudo chown -R "$(id -u):$(id -g)" . && rm -rf target/debug
sudo apt-get update -qq
sudo apt-get install -y -qq --no-install-recommends libasound2-dev xvfb xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 libxkbcommon-x11-0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 libxcb-shape0 libxcb-cursor0 libdbus-1-3 libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0 > /dev/null
cargo xtask emulators setup azahar && TRINO_EMU_TIMEOUT=900 xvfb-run -a -s "-screen 0 1280x720x24" cargo xtask test 3ds --no-build > "$LANE_OUT/test.log" 2>&1; r=$?; echo "azahar $r"; rc=$((rc + r))
cp "$(find "$HOME" -name azahar_log.txt 2>/dev/null | head -1)" "$LANE_OUT/azahar_log.txt" 2>/dev/null
grep -hoE "TRINO_(BENCH|FRAME|TEST)[^\n]*|TRINO_STEP:gpu tnl[^\n]*" "$LANE_OUT/azahar_log.txt" | cut -c1-260
tail -15 "$LANE_OUT/test.log" | cut -c1-260
cp -r tests/golden/3ds/actual "$LANE_OUT/" 2>/dev/null
for v in plain static proxy; do
  for view in street wall; do
    echo "== budget $v $view"
    cargo xtask scene budget scenes/zz-$v-$view.scene.ron --platform 3ds 2>&1 | grep -E "draws,|static entities|left alone|proxies" | head -12
  done
done > "$LANE_OUT/budgets.txt" 2>&1
cat "$LANE_OUT/budgets.txt"
[ $rc = 0 ]
