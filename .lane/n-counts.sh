# How many pipelines each part of a whole warm-up holds (#367).
export CARGO_TERM_COLOR=never
python3 - <<'P'
p='crates/platform-pc/tests/palette.rs'; s=open(p).read()
i=s.index("/// Every pipeline of the surface family a warm-up can name")
s=s[:i]+'''#[test]
fn zz_counts() {
    let _gpu = gpu();
    let all = trino_core::LinearPasses { reflection: true, measured: true, sky_table: true, lamp_shadows: true };
    let none = trino_core::LinearPasses { reflection: false, measured: false, sky_table: false, lamp_shadows: false };
    for (kind, palette, depth) in [("maps", false, false), ("palette", true, false), ("palette+parallax", true, true)] {
        for (name, linear, blend, every, msaa) in [
            ("base", None, false, true, false),
            ("linear none", Some(none), false, true, false),
            ("linear all", Some(all), false, true, false),
            ("linear all + blend", Some(all), true, true, false),
            ("none + blend", Some(none), true, true, false),
            ("blend only", None, true, true, false),
            ("current: linear all + blend", Some(all), true, false, false),
            ("current msaa: linear all + blend", Some(all), true, false, true),
        ] {
            let mut r = headless(SimProfile::Native).unwrap();
            r.set_internal_size(SIZE.0, SIZE.1);
            r.note_data_map();
            if palette { upload(&mut r); }
            if depth { marching(&mut r, 100, Parallax::WRITE_DEPTH); }
            r.set_msaa(msaa);
            let mut q = if every { PrecompileRequest::EVERYTHING } else { PrecompileRequest::CURRENT }.with_surfaces();
            q.linear = linear;
            q.linear_blend = blend.then_some(trino_core::lit::LinearBlend::ALL);
            let t = std::time::Instant::now();
            r.precompile(&q.blocking());
            let c = r.pipeline_counts();
            eprintln!("{kind} / {name}: {} in {:.1} s", c.render_thread + c.precompiled, t.elapsed().as_secs_f32());
        }
    }
}

'''+s[i:]
open(p,'w').write(s)
P
cargo test -p trino-platform-pc --test palette zz_counts -- --nocapture 2>&1 | grep -E " / |test result|panicked|^error" -A3
