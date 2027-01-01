# Lane merge (#378): where merging earns. Sixty small pieces of ten different
# repository meshes, one material, plain and static; budgets on every target
# and frame times in ares (a temporary N64 bench, applied here only).
gen() { # gen <name> <static>
  echo "(version: 18, name: \"$1\", environment: (clear: (120, 150, 200), camera: (eye: (0.0, 7.0, -8.0), target: (0.0, 0.0, 3.0), fov: 60.0)), entities: ["
  echo "(name: \"yard\", static: $2, children: ["
  kinds=(crate stone rock pillar wall ramp tree-trunk tree-top lamp-post coin-ring)
  for i in $(seq 0 59); do
    k=${kinds[$(( (i * 7) % 10 ))]}
    x=$(python3 -I -c "print(round(($i % 10) * 1.2 - 5.4, 2))")
    z=$(python3 -I -c "print(round(($i // 10) * 1.2, 2))")
    r=$(( (i * 37) % 360 ))
    echo "(name: \"d$i\", transform: (pos: ($x, 0.25, $z), rot: (0.0, $r.0, 0.0), scale: (0.4, 0.4, 0.4)), model: Some((path: \"models/$k\"))),"
  done
  echo "]),"
  echo "])"
}
for v in plain static; do
  case $v in plain) s=false ;; *) s=true ;; esac
  gen zz-debris-$v $s > scenes/zz-debris-$v.scene.ron
  printf '\n[scenes.zz-debris-%s]\nfile = "scenes/zz-debris-%s.scene.ron"\n' $v $v >> assets/manifest.toml
done
cargo build -q --release -p xtask || exit 1
x=./target/release/xtask
for v in plain static; do
  for p in pc web n64 3ds; do
    echo "== budget $v $p"
    $x scene budget scenes/zz-debris-$v.scene.ron --platform $p 2>&1 | grep -E "draws,|CPU|merge:|static entities|left alone|kept apart" | head -12
  done
  $x scene shot scenes/zz-debris-$v.scene.ron --platform n64 --size 320x240 --out "$LANE_OUT/debris-$v-n64.png" >/dev/null 2>&1 || echo "shot $v failed"
done 2>&1 | tee "$LANE_OUT/budgets.txt"
python3 -I - <<'P'
p = 'apps/n64/src/lib.rs'
s = open(p).read()
a = '''        if N64Assets::exists("/test_mode") {
            run_self_test('''
assert s.count(a) == 1
s = s.replace(a, '''        if N64Assets::exists("/test_mode") {
            street_bench(trino_platform_n64::N64Host {
                renderer,
                audio,
                input,
                platform,
            });
        }
        #[allow(unreachable_code)]
        if N64Assets::exists("/test_mode") {
            run_self_test(''')
a = '''    /// The `asset groups` step's backends and the loader's frame.'''
assert s.count(a) == 1
s = s.replace(a, '''    struct Bench {
        nodes: alloc::vec::Vec<trino_core::SceneNode>,
        camera: trino_core::Camera3,
        light: trino_core::Light,
        clear: trino_core::Color,
    }

    impl Game for Bench {
        fn update(&mut self, _: &InputState, _: &mut dyn trino_core::Audio, _: f32) {}

        fn render(&mut self, r: &mut dyn trino_core::Renderer) {
            r.begin_frame(self.clear);
            r.set_camera(&self.camera);
            r.set_light(&self.light);
            let (root, eye) = (trino_core::Mat34::IDENTITY, self.camera.eye);
            trino_core::scene::draw_nodes(r, &self.nodes, &root, 0.0, eye);
            r.end_frame();
        }
    }

    #[inline(never)]
    fn street_bench(mut host: trino_platform_n64::N64Host) -> ! {
        for variant in ["plain", "static"] {
            let name = format!("scenes/zz-debris-{variant}");
            let id = trino_core::BlobId::from_path(&name);
            let bytes = trino_core::Platform::blob(&host.platform, id);
            let Some(scene) = bytes.and_then(|b| trino_core::BakedScene::parse(b).ok()) else {
                runtime::log(&format!("TRINO_BENCH:{name} missing\\n"));
                continue;
            };
            let mut bench = Bench {
                nodes: scene.nodes().collect(),
                camera: scene.camera(),
                light: scene.light(),
                clear: scene.clear(),
            };
            runtime::log(&format!("TRINO_BENCH:{name} nodes={}\\n", bench.nodes.len()));
            host.measure(&mut bench, 4, 1.0 / 60.0, |_| InputState::default());
            let r = host.measure(&mut bench, 30, 1.0 / 60.0, |_| InputState::default());
            host.report_frames(&name, &r);
        }
        runtime::log("TRINO_TEST_PASS\\n");
        loop {
            trino_core::Renderer::begin_frame(&mut host.renderer, trino_core::Color::BLACK);
            trino_core::Renderer::end_frame(&mut host.renderer);
        }
    }

''' + a)
open(p, 'w').write(s)
P
$x test n64 --expansion-pak on > "$LANE_OUT/ares.log" 2>&1; r=$?
echo "== ares exit $r (a golden or perf gate failing after TRINO_TEST_PASS is expected here)"
grep -E "TRINO_BENCH|TRINO_FRAME|TRINO_TEST|TRINO_ASSET|panic|^error" "$LANE_OUT/ares.log" | cut -c1-300 | head -60
grep -q TRINO_TEST_PASS "$LANE_OUT/ares.log"
