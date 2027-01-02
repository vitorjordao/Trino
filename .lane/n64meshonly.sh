# The walk timed on the N64 in ares: measurement patch applied on the runner only.
set -u
export TRINO_EMU_TIMEOUT=3600 TRINO_EMU_IDLE=600
cat > "$LANE_OUT/measure-patch.py" <<'PATCH'
# MEASUREMENT ONLY (never committed): the N64 walk replay times each frame and
# logs each CPU draw. Usage: python3 -I measure-patch.py <worktree>
import sys
root = sys.argv[1]

def edit(path, pairs):
    p = root + '/' + path
    s = open(p).read()
    for old, new in pairs:
        assert s.count(old) == 1, (path, old)
        s = s.replace(old, new)
    open(p, 'w').write(s)

edit('apps/n64/src/lib.rs', [
('''            host.run_named(&mut walk, "n64-old-street")
        }
''', '''            walk_times(&mut host, &mut walk);
            host.run_named(&mut walk, "n64-old-street")
        }
'''),
('''    #[unsafe(no_mangle)]
    pub extern "C" fn trino_rust_main() {''', '''    /// MEASUREMENT ONLY (not committed): the replay, each frame timed.
    #[cfg(feature = "old-street")]
    fn walk_times(host: &mut trino_platform_n64::N64Host, walk: &mut old_street::OldStreetGame) {
        let Some(mut s) = host.channel_session(walk) else {
            return;
        };
        let mut i = 0u32;
        loop {
            let live = host.poll_players();
            let Some((players, dt)) = s.input(&live, 1.0 / 60.0) else {
                break;
            };
            host.platform.players.publish_players(&players);
            N64Assets::pump(&mut host.renderer, &mut host.audio, &mut host.platform);
            let input = players.players[0];
            let r = host.measure(walk, 1, dt, |_| input);
            host.platform.sample_heap();
            host.platform.tick();
            runtime::log(&format!(
                "TRINO_FT:{i} us={} upd={} tnl={} sort={} sub={} spr={} end={} drain={} draws={} rsp={} culled={} d2={}\\n",
                r.avg_us, r.update_us, r.tnl_us, r.sort_us, r.submit_us, r.sprites_us,
                r.end_us, r.drain_us, r.draws, r.rsp_draws, r.culled, r.draws2d
            ));
            let c = trino_platform_n64::prof::window();
            if c.iter().any(|v| *v != 0) {
                let mut line = format!("TRINO_CNT:{i}");
                for (n, v) in trino_platform_n64::prof::NAMES.iter().zip(c) {
                    line.push_str(&format!(" {n}={v}"));
                }
                line.push('\\n');
                runtime::log(&line);
            }
            if option_env!("TRINO_WALK_DUMP").is_some() && [120, 300, 500, 700, 880].contains(&i) {
                host.dump_framebuffer();
            }
            s.after(walk, &players, dt);
            i += 1;
        }
        s.finish();
        runtime::log(&format!(
            "TRINO_SLACK: heap={:?} stack={} {:?}\\n",
            runtime::heap(),
            host.stack_used(),
            trino_core::Platform::memory(&host.platform)
        ));
        runtime::log("TRINO_REPLAY_DONE\\n");
        loop {
            walk.render(&mut host.renderer);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn trino_rust_main() {'''),
])

R = 'crates/platform-n64/src/renderer.rs'
edit(R, [
('''        tnl_zone.end();
        if !params.uv_scroll.is_none()''',
'''        tnl_zone.end();
        if option_env!("TRINO_WALK_CPU").is_some() {
            let us = now_us().wrapping_sub(t0);
            let why = match self.rsp_copy(model.0, slot) {
                None => trino_core::render3d::rsp_mesh_check(&mesh).err(),
                Some(_) => {
                    let mv = self.tnl_ctx.projection().0.mul(matrix);
                    trino_core::render3d::rsp_check_mv(&self.tnl_ctx, &mesh, matrix, &mv, params).err()
                }
            };
            crate::runtime::log(&alloc::format!(
                "TRINO_CPU: {:08x} sub={} why={why:?} tex={} in={} out={} back={} split={} clip={} culled={} verts={} us={us}\\n",
                model.0, params.submesh, texture.is_some() as u8, tnl.tris_in, tnl.emitted,
                tnl.backfaced, tnl.splits, tnl.clipped, tnl.culled, tnl.verts
            ));
        }
        if !params.uv_scroll.is_none()'''),
('''        let t1 = self.tick();
        trino_core::zone!("submit");
        if !textured {''',
'''        let t1 = self.tick();
        trino_core::zone!("submit");
        let m0 = now_us();
        let (mut binds, mut with_tex) = (0u32, 0u32);
        if !textured {'''),
('''                if bound != Some(tex) {''',
'''                if tex.is_some() {
                    with_tex += 1;
                }
                if bound != Some(tex) {
                    if tex.is_some() {
                        binds += 1;
                    }'''),
('''        self.charge(t1, |s| &mut s.submit);
        self.pending_tris.clear();''',
'''        self.charge(t1, |s| &mut s.submit);
        if option_env!("TRINO_WALK_CPU").is_some() {
            let us = now_us().wrapping_sub(m0);
            crate::runtime::log(&alloc::format!(
                "TRINO_FLUSH: tris={} textured={with_tex} binds={binds} sort={} submit={us}\\n",
                self.pending_tris.len(),
                m0.wrapping_sub(t0)
            ));
        }
        self.pending_tris.clear();'''),
])

edit('xtask/src/main.rs', [
('''        | (Some("build" | "run" | "test"), Some("n64" | "3ds" | "n3ds" | "web")) => Ok(()),''',
'''        | (Some("build" | "run" | "test"), Some("n64" | "3ds" | "n3ds" | "web")) | (Some("replay"), _) => Ok(()),'''),
])
edit('xtask/src/replay.rs', [
('''                shot_img = fb.image().ok();
''', '''                shot_img = fb.image().ok();
                if let (Ok(dir), Some((w, h, rgba))) = (std::env::var("TRINO_DUMPDIR"), &shot_img) {
                    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = crate::fbgolden::write_png(std::path::Path::new(&format!("{dir}/dump{n}.png")), *w, *h, rgba);
                }
'''),
('''        if line.contains("TRINO_REPLAY") {''', '''        if line.contains("TRINO_") {'''),
('''        "n64" => crate::n64::boot_for_lines(project, true, &mut on_line)?,''',
'''        "n64" => crate::n64::boot_for_lines(
            project,
            std::env::var("TRINO_PAK").map_or(true, |v| v != "0"),
            &mut on_line,
        )?,'''),
])
print("measurement patch applied")
PATCH
python3 -I "$LANE_OUT/measure-patch.py" "$PWD" || exit 1
# This arm leaves one half of the change out.
git apply -R <<'ARM' || exit 1
diff --git a/examples/old-street/src/lib.rs b/examples/old-street/src/lib.rs
index 6505d6be4..283882ccc 100644
--- a/examples/old-street/src/lib.rs
+++ b/examples/old-street/src/lib.rs
@@ -200,6 +200,9 @@ pub struct OldStreetGame {
     view: Option<View>,
     screen: Vec2,
     scale: Scale,
+    /// [`Self::camera`]'s last answer and the bits it was worked out from.
+    seen: Camera3,
+    seen_from: [u32; 5],
     shown: Shown,
     covered: bool,
     room_ready: bool,
@@ -224,6 +227,9 @@ impl OldStreetGame {
             view: None,
             screen,
             scale: Scale(DRAW_SCALE),
+            seen: Camera3::DEFAULT,
+            // No position, yaw and door has these bits.
+            seen_from: [u32::MAX; 5],
             shown: Shown::default(),
             covered: false,
             room_ready: false,
@@ -265,6 +271,19 @@ impl OldStreetGame {
         }
     }
 
+    /// [`Self::camera`], worked out once a frame: streaming and drawing both
+    /// ask, and its ray against the ground's mesh costs 0.35 ms on the N64.
+    /// The body, the yaw and the door are all that move it.
+    fn frame_camera(&mut self) -> Camera3 {
+        let p = Vec3::from(self.sim.body.pos);
+        let from = [p.x, p.y, p.z, self.sim.cam_yaw, self.sim.door.amount()].map(f32::to_bits);
+        if from != self.seen_from {
+            self.seen = self.camera();
+            self.seen_from = from;
+        }
+        self.seen
+    }
+
     fn draw_body(&self, r: &mut dyn Renderer) {
         let b = &self.sim.body;
         let feet = Vec3::from(b.pos) - Vec3::new(0.0, b.cfg.half.y, 0.0);
@@ -304,7 +323,7 @@ impl OldStreetGame {
         if self.view.is_none() && ready {
             self.view = Some(View::new());
         }
-        let camera = self.camera();
+        let camera = self.frame_camera();
         let amount = self.sim.door.amount();
         if let Some(v) = &mut self.view {
             if let Some(portal) = v.portal {
@@ -463,7 +482,7 @@ impl Game for OldStreetGame {
     }
 
     fn render(&mut self, r: &mut dyn Renderer) {
-        let camera = self.camera();
+        let camera = self.frame_camera();
         #[cfg(feature = "draw")]
         let clear = self.view.as_ref().map_or(SKY, |_| code::CLEAR);
         #[cfg(not(feature = "draw"))]
ARM
run() { # name, then env
  n=$1; shift; mkdir -p "$LANE_OUT/$n"
  env "$@" TRINO_DUMPDIR="$LANE_OUT/$n" \
    cargo xtask replay run examples/old-street/walk.trec --platform n64 ${TRACE:-} > "$LANE_OUT/$n.log" 2>&1
  echo "$n rc=$? frames=$(grep -c TRINO_FT: "$LANE_OUT/$n.log")"
  grep -hE "TRINO_HEAP|TRINO_MEM|TRINO_REPLAY:" "$LANE_OUT/$n.log" | cut -c1-200 | head -8
}
for p in 0 1024 3072 6144; do run pad$p TRINO_N64_TEXT_PAD=$p; done
