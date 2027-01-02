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
cat > "$LANE_OUT/memo-patch.py" <<'MEMO'
# MEASUREMENT ONLY (never committed), on top of measure-patch.py: per frame,
# textured RSP draws rebuilt, their CPU time, how many of them found their old
# command and only moved, and whether the view turned.
# Usage: python3 -I memo-patch.py <worktree>
import sys
root = sys.argv[1]

def edit(path, pairs):
    p = root + '/' + path
    s = open(p).read()
    for old, new in pairs:
        assert s.count(old) == 1, (path, old)
        s = s.replace(old, new)
    open(p, 'w').write(s)

def append(path, text):
    p = root + '/' + path
    open(p, 'a').write(text)

# 0 rebuilds, 1 rebuild us, 2 textured moved (could be patched), 3 colored
# moved, 4 view turned, 5 textured hits kept, 6 moved but not eligible,
# 7 us of those candidates' rebuilds
append('crates/platform-n64/src/prof.rs', '''
pub static MEMO_M: [core::sync::atomic::AtomicU32; 9] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 9];
pub fn memo_m(i: usize, v: u32) {
    use core::sync::atomic::Ordering::Relaxed;
    MEMO_M[i].store(MEMO_M[i].load(Relaxed).wrapping_add(v), Relaxed);
}
''')

R = 'crates/platform-n64/src/renderer.rs'
edit(R, [
('''                let colored = w[0] & (rsp::COLORED | rsp::TEXTURED) != 0;
''', '''                let colored = w[0] & (rsp::COLORED | rsp::TEXTURED) != 0;
                if !still && colored && !lit {
                    let textured = w[0] & rsp::TEXTURED != 0;
                    let ok = self.meshes.get(&model.0).is_some_and(|(tmdl, layout)| {
                        let mesh = Mesh::from_layout(tmdl, layout).with_submesh(params.submesh);
                        let mv = self.tnl_ctx.projection().0.mul(matrix);
                        trino_core::render3d::rsp_check_mv(&self.tnl_ctx, &mesh, matrix, &mv, params)
                            .is_ok()
                    });
                    if ok {
                        prof::memo_m(if textured { 2 } else { 3 }, 1);
                        self.memo_cand = true;
                    } else {
                        prof::memo_m(6, 1);
                    }
                } else if still && w[0] & rsp::TEXTURED != 0 {
                    prof::memo_m(5, 1);
                }
'''),
('''        if trino_core::trace::ENABLED && key.is_some() {
            prof::bump(prof::Counter::MemoMiss);
        }''', '''        if trino_core::trace::ENABLED && key.is_some() {
            prof::bump(prof::Counter::MemoMiss);
        }
        let m_in = now_us();
        let m_cand = core::mem::take(&mut self.memo_cand);'''),
('''                self.pending_rsp.push(words);
                self.queue_rsp(entry);
                self.count_rsp(model, t0, tris);
                return;
            }''', '''                self.pending_rsp.push(words);
                self.queue_rsp(entry);
                self.count_rsp(model, t0, tris);
                let us = now_us().wrapping_sub(m_in);
                prof::memo_m(0, 1);
                prof::memo_m(1, us);
                if m_cand {
                    prof::memo_m(7, us);
                }
                return;
            }'''),
('''            if turned {
                self.memo_gen''', '''            if turned {
                prof::memo_m(4, 1);
                self.memo_gen'''),
('''    memo: Vec<MemoSlot<MEMO_WORDS>>,''', '''    memo: Vec<MemoSlot<MEMO_WORDS>>,
    memo_cand: bool,'''),
])
s = open(root + '/' + R).read()
import re
n = len(re.findall(r'\n(\s+)memo_gen: 0,', s))
assert n == 1, n
s = re.sub(r'\n(\s+)memo_gen: 0,', r'\n\1memo_gen: 0,\n\1memo_cand: false,', s)
open(root + '/' + R, 'w').write(s)

edit('apps/n64/src/lib.rs', [
('''            if option_env!("TRINO_WALK_DUMP")''', '''            {
                let m: [u32; 9] = core::array::from_fn(|k| {
                    trino_platform_n64::prof::MEMO_M[k].swap(0, core::sync::atomic::Ordering::Relaxed)
                });
                runtime::log(&format!("TRINO_MEMO:{i} {m:?}\\n"));
            }
            if option_env!("TRINO_WALK_DUMP")'''),
])
print("memo patch applied")
MEMO
python3 -I "$LANE_OUT/memo-patch.py" "$PWD" || exit 1
run() { # name, then env
  n=$1; shift; mkdir -p "$LANE_OUT/$n"
  env "$@" TRINO_DUMPDIR="$LANE_OUT/$n" \
    cargo xtask replay run examples/old-street/walk.trec --platform n64 ${TRACE:-} > "$LANE_OUT/$n.log" 2>&1
  echo "$n rc=$? frames=$(grep -c TRINO_FT: "$LANE_OUT/$n.log")"
  grep -hE "TRINO_HEAP|TRINO_MEM|TRINO_REPLAY:" "$LANE_OUT/$n.log" | cut -c1-200 | head -8
}
run plain TRINO_WALK_DUMP=1
