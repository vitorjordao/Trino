# Where a Mac's cascades go wrong: the atlas read back, and variants of its pass and of its filter (#379).
export CARGO_TERM_COLOR=never
python3 - <<'P'
import re
def ed(p, prs):
    s=open(p).read()
    for a,b in prs:
        assert s.count(a)>=1,(p,a); s=s.replace(a,b,1)
    open(p,'w').write(s)
R='crates/render-wgpu/src/renderer/'
s=open(R+'shadow_map.rs').read(); i=s.index('fn map_texture'); j=s.index('TEXTURE_BINDING',i)
open(R+'shadow_map.rs','w').write(s[:j]+'TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC'+s[j+len('TEXTURE_BINDING'):])
ed(R+'mod.rs',[('    pub fn read_target(','''    pub fn zz_atlas(&self) -> Option<(Vec<u8>, u32, u32)> {
        let (view, _) = self.cascade_atlas.as_ref()?.view()?;
        let t = view.texture();
        Some((self.try_read_texture(t, (t.width(), t.height()))?, t.width(), t.height()))
    }

    pub fn read_target(''')])
s=open(R+'cascades.rs').read(); i=s.index('trino-shadow-cascade-pass')
t=s[i:]
t=t.replace('load: wgpu::LoadOp::Load,','load: if zz() == 1 && i == 0 { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load },',1)
t=t.replace('pass.draw(0..3, 0..1);\n            }\n            self.light','if zz() != 1 { pass.draw(0..3, 0..1); }\n            }\n            self.light',1)
assert 'zz() != 1' in t
open(R+'cascades.rs','w').write('fn zz() -> u32 { std::env::var("TRINO_ZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(0) }\n' + s[:i]+t if not s.startswith('//!') else s[:s.index('\nuse ')]+'\nfn zz() -> u32 { std::env::var("TRINO_ZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(0) }\n'+s[s.index('\nuse '):i]+t)
open('crates/platform-pc/tests/cascades.rs','a').write('''
#[test]
fn zz_dump() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let out = PathBuf::from(std::env::var("LANE_OUT").unwrap()).join("zz");
    std::fs::create_dir_all(&out).unwrap();
    let tag = std::env::var("ZZ_TAG").unwrap();
    eprintln!("{}", r.adapter_info());
    let lit = frame(&mut r, &blocks, Shot::with(None));
    let s = settings(3);
    let img = frame(&mut r, &blocks, Shot::with(Some(&s)));
    let (w, h) = r.internal_size();
    save_png(&out.join(format!("{tag}.png")), &img, w, h);
    let (bytes, w, h) = r.zz_atlas().unwrap();
    eprintln!("{tag}: atlas {w}x{h}");
    std::fs::write(out.join(format!("{tag}.f32")), &bytes).unwrap();
    for dz in [-0.45, 0.45] {
        let p = on_ground(Vec3::new(0.0, BEAM[1], BEAM[2]), SUN) + Vec3::new(0.0, 0.0, dz);
        eprintln!("{tag}: beside the beam {}", shade(&r, &CAMERA, &lit, &img, p));
    }
}
''')
P
run() { ZZ_TAG=$1 cargo test -p trino-platform-pc --test cascades zz_dump -- --nocapture 2>&1 | grep -E "^error|panicked|atlas|beside|test result|\(" -A3; }
TRINO_ZZ=0 run plain; TRINO_ZZ=1 run loadclear
W=crates/render-wgpu/src/renderer/shadow_cascades.wgsl; cp $W keep.wgsl
python3 - <<'P'
p='crates/render-wgpu/src/renderer/shadow_cascades.wgsl'; s=open(p).read()
a='''            lit = lit + textureSampleCompareLevel(
                t_shadow, s_shadow, atlas_uv(tile, uv + o, 0.5 * texel), reference);
'''
assert s.count(a)==1
s=s.replace(a,'''            let st = atlas_uv(tile, uv + o, 0.5 * texel) * vec2<f32>(textureDimensions(t_shadow)) - 0.5;
            let b = vec2<i32>(floor(st)); let f = st - floor(st);
            let d00 = f32(reference <= map_depth(b)); let d10 = f32(reference <= map_depth(b + vec2<i32>(1, 0)));
            let d01 = f32(reference <= map_depth(b + vec2<i32>(0, 1))); let d11 = f32(reference <= map_depth(b + vec2<i32>(1, 1)));
            lit = lit + mix(mix(d00, d10, f.x), mix(d01, d11, f.x), f.y);
'''); open(p,'w').write(s)
P
run byhand; cp keep.wgsl $W
python3 - <<'P'
p='crates/render-wgpu/src/renderer/shadow_cascades.wgsl'; s=open(p).read()
a='var blocked = tile_pcf(tile, uv, reference, slope, P.taps, spacing);'
assert s.count(a)==1
s=s.replace(a,'var blocked = tile_pcf(tile, uv, reference, slope, 3u, spacing); return blocked;'); open(p,'w').write(s)
P
run firstonly; cp keep.wgsl $W; rm keep.wgsl
cd "$LANE_OUT/zz"; gzip -9 *.f32; ls -la; exit 0
