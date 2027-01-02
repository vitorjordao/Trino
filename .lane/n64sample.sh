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
cat > "$LANE_OUT/sample-patch.py" <<'SAMPLE'
# MEASUREMENT ONLY (never committed), on top of measure-patch.py: the CPU
# sampler runs only around update_with, accumulated over the whole walk.
# Usage: python3 -I sample-patch.py <worktree>   (build with --prof sample)
import sys
root = sys.argv[1]

def edit(path, pairs):
    p = root + '/' + path
    s = open(p).read()
    for old, new in pairs:
        assert s.count(old) == 1, (path, old)
        s = s.replace(old, new)
    open(p, 'w').write(s)

P = 'crates/platform-n64/src/prof.rs'
edit(P, [
('''    sample::start();
    // SAFETY: one thread (see FRAME).
    unsafe { *core::ptr::addr_of_mut!(SCENE) = true };''', '''    // SAFETY: one thread (see FRAME).
    unsafe { *core::ptr::addr_of_mut!(SCENE) = true };'''),
('''pub const PERIOD_US: u32 = 100;''', '''pub const PERIOD_US: u32 = 200;
    static mut TOTAL: usize = 0;'''),
('''            let buf = &mut *core::ptr::addr_of_mut!(BUF);
            buf.clear();
            buf.resize(CAP, 0);
            ON = true;
            ffi::trino_prof_sample_start(buf.as_mut_ptr(), CAP as u32, PERIOD_US);''',
'''            let buf = &mut *core::ptr::addr_of_mut!(BUF);
            if buf.is_empty() {
                buf.resize(CAP, 0);
                TOTAL = 0;
            }
            ON = true;
            let at = TOTAL;
            ffi::trino_prof_sample_start(buf.as_mut_ptr().add(at), (CAP - at) as u32, PERIOD_US);'''),
('''            TAKEN = (n.min(CAP), lost);''', '''            TOTAL = (TOTAL + n).min(CAP);
            TAKEN = (TOTAL, TAKEN.1 + lost);'''),
])
edit('crates/platform-n64/src/prof.rs', [
('''    #[cfg(feature = "prof-sample")]
    if !scene_on() {
        sample::stop();
    }''', '''    #[cfg(feature = "prof-sample")]
    if !scene_on() {
        sample::stop();
    }'''),
])
H = 'crates/platform-n64/src/host.rs'
edit(H, [
('''            game.update_with(&mut self.platform, &state, &mut self.audio, dt);
            let t1 = runtime::now_us();''', '''            #[cfg(feature = "prof-sample")]
            crate::prof::sample::start();
            game.update_with(&mut self.platform, &state, &mut self.audio, dt);
            let t1 = runtime::now_us();
            #[cfg(feature = "prof-sample")]
            crate::prof::sample::stop();'''),
('''        crate::prof::end_scene();
        let vblanks''', '''        let vblanks'''),
])
edit('apps/n64/src/lib.rs', [
('''        s.finish();
        runtime::log(&format!(
            "TRINO_SLACK:''', '''        s.finish();
        // Scene-on stays set: nothing but update_with was sampled.
        runtime::log(&trino_platform_n64::prof::window_report("walk", i));
        runtime::log(&format!(
            "TRINO_SLACK:'''),
])
print("sample patch applied")
SAMPLE
python3 -I "$LANE_OUT/sample-patch.py" "$PWD" || exit 1
run() { # name, then env
  n=$1; shift; mkdir -p "$LANE_OUT/$n"
  env "$@" TRINO_DUMPDIR="$LANE_OUT/$n" \
    cargo xtask replay run examples/old-street/walk.trec --platform n64 ${TRACE:-} > "$LANE_OUT/$n.log" 2>&1
  echo "$n rc=$? frames=$(grep -c TRINO_FT: "$LANE_OUT/$n.log")"
  grep -hE "TRINO_HEAP|TRINO_MEM|TRINO_REPLAY:" "$LANE_OUT/$n.log" | cut -c1-200 | head -8
}
TRACE='--prof sample' run sample
cp target/n64/trino.syms target/n64/trino.elf "$LANE_OUT/"
grep -c TRINO_PROF_SAMPLE "$LANE_OUT/sample.log"
