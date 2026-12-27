//! The sun's casters kept on the GPU (ADR 0025 §14): one that stays as it was
//! sends nothing, one that changes in anything its triangles come from is
//! placed again, and the picture is always the one of a renderer that keeps
//! none (`MemoryPolicy::shadow_casters` 0: every caster placed and sent every
//! frame). Bytes are counted, not time. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::lit::{Ambient, LinearLight};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AnimRef, ClipId, Color, DrawFlags, DynVertex, DynamicMesh, Instance, LightShadow, LocalLight,
    Mat34, Material, ModelId, ModelParams, Renderer, ShadowCast, ShadowSettings, SpriteId,
    TexFilter, TextureImage, Transform3, UvScroll, Vec2, Vec3,
};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PcRenderer, SimProfile};

const FLOOR: ModelId = ModelId(0x3170);
const POST: ModelId = ModelId(0x3171);
const RIG: ModelId = ModelId(0x3172);
const LEAF: ModelId = ModelId(0x3173);
/// Two tubes side by side, a submesh each, without a texture of their own.
const PAIR: ModelId = ModelId(0x3174);
/// Frames until what is still is kept (the last one places it).
const STILL: u32 = 9;
const HOLES: [SpriteId; 2] = [
    SpriteId::from_path("runtime/holes-a"),
    SpriteId::from_path("runtime/holes-b"),
];

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn bake(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    blob(&DynamicMesh::new(v, i).textured(HOLES[0]))
}

fn blob(mesh: &DynamicMesh) -> Vec<u8> {
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// An upright tube of radius `r`, `sides` quads around.
fn tube(r: f32, sides: u16) -> (Vec<DynVertex>, Vec<u16>) {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for s in 0..sides {
        let (sin, cos) = (std::f32::consts::TAU * f32::from(s) / f32::from(sides)).sin_cos();
        for y in [0.0, 1.5] {
            let p = Vec3::new(r * cos, y, r * sin);
            v.push(DynVertex::new(p, Vec3::new(cos, 0.0, sin), Color::WHITE));
        }
        let (a, b) = (2 * s, 2 * ((s + 1) % sides));
        i.extend([a, a + 1, b, b, a + 1, b + 1]);
    }
    (v, i)
}

fn pair() -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for x in [-0.5, 0.5] {
        let (mut tv, ti) = tube(0.35, 24);
        for (k, v) in tv.iter_mut().enumerate() {
            v.uv = Vec2::new((k / 2) as f32 / 12.0, v.position.y);
            v.position.x += x;
        }
        let base = v.len() as u16;
        v.append(&mut tv);
        i.extend(ti.iter().map(|k| k + base));
    }
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    let mut body = 2u32.to_le_bytes().to_vec();
    let half = i.len() as u32 / 2;
    for k in 0..2 {
        for w in [k * half, half, 0, k, 1] {
            body.extend(w.to_le_bytes());
        }
        for f in [0.0f32, 0.0, 0.0, 9.0] {
            body.extend(f.to_le_bytes());
        }
    }
    blob.extend(b"SUBM");
    blob.extend((body.len() as u32).to_le_bytes());
    blob.extend(body);
    blob
}

/// A sheet `size` a side lying at `y`, its normal up.
fn sheet(size: f32, y: f32) -> ([DynVertex; 4], [u16; 6]) {
    let v = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)].map(|(a, b)| DynVertex {
        uv: Vec2::new(a, b),
        ..DynVertex::new(
            Vec3::new((a - 0.5) * size, y, (b - 0.5) * size),
            Vec3::new(0.0, 1.0, 0.0),
            Color::WHITE,
        )
    });
    (v, [0, 1, 2, 0, 2, 3])
}

/// Bytes the tube, the rig and the sheet send, whole and pulled in.
const VERT: u32 = 12;
const CUT_VERT: u32 = 24;

fn write_holes(r: &mut PcRenderer, id: SpriteId, bits: u8, version: u64) {
    let rgba: Vec<u8> = (0..64u32)
        .flat_map(|k| [90, 160, 60, if bits >> (k % 8) & 1 == 1 { 255 } else { 0 }])
        .collect();
    let image = TextureImage {
        width: 8,
        height: 8,
        rgba: &rgba,
    };
    r.write_texture(id, &image, version).unwrap();
}

fn renderer(shadow_casters: u64) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_memory_policy(MemoryPolicy {
                shadow_casters,
                ..MemoryPolicy::KEEP
            });
            r.set_internal_size(480, 270);
            load(&mut r);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn load(r: &mut PcRenderer) {
    // (Without holes: the CPU T&L writes no depth for a texture that blends,
    // and what has none takes no mapped shadow.)
    let (v, i) = sheet(24.0, 0.0);
    r.upload_mesh(FLOOR, blob(&DynamicMesh::new(&v, &i)));
    let (v, i) = tube(0.3, 24);
    r.upload_mesh(POST, bake(&v, &i));
    let (v, i) = sheet(1.6, 1.2);
    r.upload_mesh(LEAF, bake(&v, &i));
    r.upload_mesh(PAIR, pair());
    r.upload_mesh(
        RIG,
        chain(8, 12, 12, 1.6, Binding::Two, 20).encode().unwrap(),
    );
    write_holes(r, HOLES[0], 0b0011_0101, 1);
    write_holes(r, HOLES[1], 0b0101_1100, 1);
}

/// All that a frame's casters come from.
#[derive(Clone, Copy, Debug)]
struct World {
    post: Vec3,
    turn: Vec3,
    scale: Vec3,
    pose: f32,
    holes: SpriteId,
    scroll: f32,
    clock: f32,
    cutoff: Option<f32>,
    clamp: bool,
    /// The part of the pair that has the holes.
    part: usize,
    filter: TexFilter,
    sun: Vec3,
    bias: f32,
    map: u16,
    both: bool,
    /// The camera's lens and where it looks.
    lens: f32,
    look: f32,
    /// Lit by the linear tier.
    linear: bool,
}

const WORLD: World = World {
    post: Vec3::new(-2.0, 0.0, 0.0),
    turn: Vec3::ZERO,
    scale: Vec3::ONE,
    pose: 0.2,
    holes: HOLES[0],
    scroll: 0.25,
    clock: 1.5,
    // (Not a half: there a bilinear edge is where the point one is.)
    cutoff: Some(0.3),
    clamp: false,
    part: 1,
    filter: TexFilter::Point,
    sun: Vec3::new(0.5, -1.0, 0.4),
    bias: 0.0,
    map: 512,
    both: false,
    lens: 0.9,
    look: 0.0,
    linear: false,
};

fn begin(r: &mut PcRenderer, w: &World) {
    r.begin_frame(Color::BLACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 6.5, -6.0),
        target: Vec3::new(w.look, 0.0, 0.5),
        fov_y: w.lens,
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: w.sun,
        ..Light::DEFAULT
    });
    if w.linear {
        r.set_linear_light(Some(&LinearLight {
            sun: Vec3::ONE * 0.7,
            ambient: Ambient::Flat(Vec3::ONE * 0.15),
            ..LinearLight::DEFAULT
        }));
    }
    r.set_shadows(Some(&ShadowSettings {
        distance: 14.0,
        map_size: w.map,
        softness: 60,
        normal_bias: w.bias,
        ..ShadowSettings::DEFAULT
    }));
    r.set_water(w.clock, &[]);
    r.draw_model_matrix(
        FLOOR,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
}

fn place(position: Vec3, rotation: Vec3, scale: Vec3) -> Mat34 {
    Transform3 {
        position,
        rotation,
        scale,
    }
    .matrix()
}

fn caster(w: &World) -> ModelParams {
    ModelParams {
        shadow: ShadowCast::Mesh,
        double_sided: w.both,
        ..ModelParams::DEFAULT
    }
}

fn end(r: &mut PcRenderer) -> (Vec<u8>, u32) {
    r.end_frame();
    assert_eq!(r.frame_times().shadow_maps, 1);
    (r.read_offscreen(), r.frame_times().caster_bytes)
}

/// A post, a posed rig, a sheet with holes and a pair with holes in a part; the bytes sent for them.
fn frame(r: &mut PcRenderer, w: &World) -> (Vec<u8>, u32) {
    begin(r, w);
    let p = caster(w);
    let v = Material::VertexLit;
    r.draw_model_matrix(POST, &place(w.post, w.turn, w.scale), v, &p);
    let posed = ModelParams {
        anim: Some(AnimRef::new(ClipId::from_name("sway"), w.pose)),
        ..p
    };
    let rig = place(Vec3::new(0.3, 0.0, 0.0), Vec3::ZERO, Vec3::ONE);
    r.draw_model_matrix(RIG, &rig, v, &posed);
    r.set_alpha_cutoff(w.cutoff);
    let mut leaf = ModelParams {
        texture: Some(w.holes),
        filter: w.filter,
        uv_scroll: UvScroll::new(w.scroll, 0.0),
        ..p
    };
    if w.clamp {
        leaf.flags = leaf.flags.with(DrawFlags::CLAMP);
    }
    let sheet = place(Vec3::new(2.4, 0.0, 0.0), Vec3::ZERO, Vec3::ONE);
    r.draw_model_matrix(LEAF, &sheet, v, &leaf);
    let side = place(Vec3::new(0.0, 0.0, 2.5), Vec3::ZERO, Vec3::ONE);
    r.draw_model_matrix(PAIR, &side, v, &leaf.only_submesh(w.part - 1));
    r.set_alpha_cutoff(None);
    end(r)
}

/// Until all that is still is kept.
fn settle(r: &mut PcRenderer, w: &World) {
    for _ in 0..STILL {
        frame(r, w);
    }
    assert_eq!(frame(r, w).1, 0, "still, and sent again");
}

/// Everything a caster's triangles come from, changed alone: that very frame
/// is the one of a renderer that keeps nothing, the picture is another, what
/// changed is sent, and the same again sends nothing. Then back, where the old
/// ones may still be there.
#[test]
fn a_kept_caster_knows_what_it_was_made_from() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (renderer(64 << 20), renderer(0)) else {
        return;
    };
    type Change = fn(&mut World);
    // What changes, and whether any triangle does.
    let changes: [(&str, Change, bool); 18] = [
        ("place", |w| w.post.x += 0.4, true),
        ("turn", |w| w.turn.z = 0.7, true),
        ("stretch", |w| w.scale = Vec3::new(1.0, 1.0, 2.5), true),
        ("mirror", |w| w.scale = Vec3::new(1.6, 1.0, -1.0), true),
        ("pose", |w| w.pose = 0.55, true),
        ("texture", |w| w.holes = HOLES[1], true),
        ("scroll", |w| w.clock = 0.75, true),
        ("cutoff off", |w| w.cutoff = None, true),
        ("wrap", |w| w.clamp = true, true),
        ("part", |w| w.part = 2, true),
        ("filter", |w| w.filter = TexFilter::Bilinear, true),
        ("sun", |w| w.sun = Vec3::new(-0.6, -1.0, 0.1), false),
        ("map size", |w| w.map = 256, false),
        ("lens", |w| w.lens = 0.8, false),
        ("look", |w| w.look = 0.7, false),
        ("bias", |w| w.bias = 2.0, true),
        ("both sides", |w| w.both = true, false),
        ("tier", |w| w.linear = true, false),
    ];
    for bias in [0.0, 1.5] {
        let base = World {
            bias,
            sun: Vec3::new(0.5, -0.6, 0.4),
            ..WORLD
        };
        settle(&mut kept, &base);
        for (what, change, moves) in changes {
            let what = format!("{what}, bias {bias}");
            let mut w = base;
            change(&mut w);
            if bias == w.bias && what.starts_with("bias") {
                continue;
            }
            // Under a bias the sun and the texel are in every triangle, and
            // so are the sides that cast.
            let pulled = ["sun", "map size", "lens", "both sides"];
            let moves = moves || bias > 0.0 && pulled.iter().any(|p| what.starts_with(p));
            let old = frame(&mut kept, &base).0;
            let (img, sent) = frame(&mut kept, &w);
            let want = frame(&mut fresh, &w).0;
            assert!(img == want, "{what}: a stale caster");
            assert_eq!(sent > 0, moves, "{what}: {sent} bytes");
            // (A closed post casts the same from both sides, or nearly.)
            assert!(img != old || what.starts_with("both"), "{what}: no change");
            settle(&mut kept, &w);
            let (img, sent) = frame(&mut kept, &w);
            assert!(img == want && sent == 0, "{what}: again, {sent} bytes");
            let (img, _) = frame(&mut kept, &base);
            let want = frame(&mut fresh, &base).0;
            assert!(img == want, "{what}: and back");
            settle(&mut kept, &base);
        }
        // The cut at another alpha, on a texture sampled between its texels.
        let soft = World {
            filter: TexFilter::Bilinear,
            ..base
        };
        settle(&mut kept, &soft);
        let other = World {
            cutoff: Some(0.9),
            ..soft
        };
        let (old, _) = frame(&mut kept, &soft);
        let (img, sent) = frame(&mut kept, &other);
        assert!(sent > 0 && img != old && img == frame(&mut fresh, &other).0);
        // A mesh written again under the same name.
        settle(&mut kept, &base);
        for wide in [0.6, 0.3] {
            let (v, i) = tube(wide, 24);
            for r in [&mut kept, &mut fresh] {
                r.upload_mesh(POST, bake(&v, &i));
            }
            let (img, sent) = frame(&mut kept, &base);
            assert!(sent > 0 && img == frame(&mut fresh, &base).0, "rewritten");
        }
        // Another picture in the same texture: the holes are read as the map
        // is drawn, so nothing is sent, and the shadow has them.
        settle(&mut kept, &base);
        for (bits, version) in [(0b1000_0001, 2), (0b0011_0101, 3)] {
            let version = version + bias.to_bits() as u64;
            let old = frame(&mut kept, &base).0;
            for r in [&mut kept, &mut fresh] {
                write_holes(r, HOLES[0], bits, version);
            }
            let (img, sent) = frame(&mut kept, &base);
            assert!(img != old && img == frame(&mut fresh, &base).0, "pixels");
            assert_eq!(sent, 0, "pixels");
        }
    }
}

/// A level under a camera that turns sends nothing at all; one post that
/// moves sends itself, and a rig that walks sends itself.
#[test]
fn a_still_caster_is_never_sent_again() {
    let _gpu = gpu();
    let Some(mut r) = renderer(64 << 20) else {
        return;
    };
    for (bias, linear, msaa) in [(0.0, false, false), (1.5, false, true), (1.5, true, false)] {
        r.set_msaa(msaa);
        let shot = |r: &mut PcRenderer, n: u32, mover: Option<f32>, walker: bool| {
            let w = World {
                bias,
                linear,
                look: (n as f32 * 0.05).sin() * 0.6,
                ..WORLD
            };
            begin(r, &w);
            let p = caster(&w);
            for k in 0..300 {
                let at = Vec3::new(
                    k as f32 % 20.0 * 0.4 - 4.0,
                    0.0,
                    (k / 20) as f32 * 0.4 - 3.0,
                );
                let m = place(at, Vec3::new(0.0, k as f32, 0.0), Vec3::ONE * 0.3);
                r.draw_model_matrix(POST, &m, Material::VertexLit, &p);
            }
            if let Some(x) = mover {
                let m = place(Vec3::new(x, 1.0, 0.0), Vec3::ZERO, Vec3::ONE);
                r.draw_model_matrix(POST, &m, Material::VertexLit, &p);
            }
            if walker {
                let p = ModelParams {
                    anim: Some(AnimRef::new(ClipId::from_name("sway"), n as f32 / 60.0)),
                    ..p
                };
                r.draw_model_matrix(RIG, &Mat34::IDENTITY, Material::VertexLit, &p);
            }
            end(r).1
        };
        let what = format!("bias {bias}, linear {linear}, msaa {msaa}");
        for n in 0..STILL {
            shot(&mut r, n, None, false);
        }
        for n in STILL..100 {
            assert_eq!(shot(&mut r, n, None, false), 0, "{what}, frame {n}");
        }
        let runs = r.frame_times().caster_draws;
        // (One per block: five of them hold 1 MB.)
        assert!(runs <= 5, "{what}: {runs} draws of one level");
        let (post, rig) = (24 * 2 * 3 * VERT, 11 * 12 * 2 * 3 * VERT);
        for n in 0..20 {
            let sent = shot(&mut r, n, Some(n as f32 * 0.03), false);
            // (A pulled one leaves the faces that turn away from the sun.)
            assert!(sent > 0 && sent <= post, "{what}: {sent} for one post");
            let sent = shot(&mut r, n, None, true);
            assert!(sent > 0 && sent <= rig, "{what}: {sent} for one rig");
        }
        // In steps longer than a frame: 60 Hz at 120, and 50 Hz at 60.
        let held = r.allocations();
        let steps: [fn(u32) -> u32; 2] = [|n| n / 2, |n| n - n / 6];
        for (step, x) in steps.into_iter().zip([1.0, -3.0]) {
            for n in 0..60 {
                let sent = shot(&mut r, n, Some(step(n) as f32 * 0.03 + x), false);
                assert!(sent > 0 && sent <= post, "{what}: {sent} in steps");
            }
        }
        assert_eq!(r.allocations(), held, "{what}: what steps is kept");
    }
}

/// Every way a caster reaches the map, still and then moved, against a
/// renderer that keeps nothing: copies of an instanced call, mirrored and
/// leaning ones, a dynamic mesh (always sent), under a lamp whose map is kept
/// by its own rule, and in a store with room for next to none.
#[test]
fn every_way_of_casting_is_the_same_picture() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut small), Some(mut fresh)) =
        (renderer(64 << 20), renderer(100 << 10), renderer(0))
    else {
        return;
    };
    let shot = |r: &mut PcRenderer, w: &World, t: f32| {
        begin(r, w);
        if w.linear {
            let lamp = LocalLight::point(Vec3::new(0.0, 3.0, 1.0), Color::WHITE, 9.0);
            r.set_local_lights(&[lamp]);
            r.set_light_shadows(&[LightShadow::of(&lamp)]);
        }
        let p = caster(w);
        let copies: Vec<_> = (0..40)
            .map(|k| {
                let x = k as f32 * 0.22 - 4.4;
                let flip = if k % 3 == 0 { -0.5 } else { 0.5 };
                let turn = Vec3::new(0.3 * (k % 4) as f32, t, 0.0);
                Instance::new(place(
                    Vec3::new(x, 0.0, 1.5),
                    turn,
                    Vec3::new(flip, 0.7, 0.2 + 0.02 * k as f32),
                ))
            })
            .collect();
        r.draw_model_instances(POST, &copies, &p);
        // Solid and cut in one: in little room, one part may find it alone.
        r.set_alpha_cutoff(Some(0.5));
        let holed = ModelParams {
            texture: Some(HOLES[0]),
            filter: TexFilter::Point,
            ..p
        };
        for k in 0..12 {
            let at = Vec3::new(k as f32 * 0.7 - 4.0, 0.0, 0.2);
            let m = place(at, Vec3::new(0.0, t, 0.0), Vec3::ONE * 0.5);
            r.draw_model_matrix(PAIR, &m, Material::VertexLit, &holed.only_submesh(k % 2));
        }
        r.set_alpha_cutoff(None);
        // Leaning: a stretch over a turn.
        let lean = place(
            Vec3::new(-2.5, 0.0, -1.5),
            Vec3::ZERO,
            Vec3::new(2.0, 1.0, 0.4),
        )
        .mul(&place(Vec3::ZERO, Vec3::new(0.5, 0.8, 0.3), Vec3::ONE));
        r.draw_model_matrix(POST, &lean, Material::VertexLit, &p);
        let (v, i) = tube(0.4, 12);
        let at = place(Vec3::new(2.5, 0.2, -1.5), Vec3::ZERO, Vec3::ONE);
        r.draw_mesh(&DynamicMesh::new(&v, &i), &at, &p);
        end(r)
    };
    for hw in [true, false] {
        for (bias, linear, both) in [
            (0.0, false, false),
            (1.5, false, false),
            (1.5, true, true),
            (0.0, true, false),
        ] {
            let w = World {
                bias,
                linear,
                both,
                ..WORLD
            };
            for r in [&mut kept, &mut small, &mut fresh] {
                r.set_hw_tnl(hw);
            }
            let still = STILL as usize + 1;
            for n in 0..2 * still + 2 {
                let t = [0.0, 0.3, 0.0][n / still];
                let what = format!("{w:?}, hw {hw}, frame {n}");
                let (want, all) = shot(&mut fresh, &w, t);
                let (img, sent) = shot(&mut kept, &w, t);
                assert!(img == want, "{what}");
                assert!(shot(&mut small, &w, t).0 == want, "little room: {what}");
                if n < 2 * still && n % still == still - 1 {
                    let own = 12 * 2 * 3 * VERT;
                    assert!(sent > 0 && sent <= own, "{what}: {sent} of {all}");
                }
            }
        }
    }
}

/// The room is counted, bounded, and given back: past the policy's bytes a
/// caster is sent every frame, and a while without a map frees them all.
#[test]
fn what_is_kept_is_counted_and_let_go() {
    let _gpu = gpu();
    let limit = 2 << 20;
    let Some(mut r) = renderer(limit) else {
        return;
    };
    // The CPU T&L's triangles are in the same count.
    r.set_hw_tnl(true);
    let (v, i) = tube(0.2, 1000);
    r.upload_mesh(POST, bake(&v, &i));
    let shot = |r: &mut PcRenderer, posts: u32| {
        begin(r, &WORLD);
        for k in 0..posts {
            let at = Vec3::new(k as f32 * 0.2 - 4.0, 0.0, 1.0);
            let m = place(at, Vec3::ZERO, Vec3::ONE);
            r.draw_model_matrix(POST, &m, Material::VertexLit, &caster(&WORLD));
        }
        end(r).1
    };
    let bare = r.video_memory().buffers;
    let one = 1000 * 2 * 3 * VERT;
    for _ in 0..STILL {
        shot(&mut r, 10);
    }
    let (sent, held) = (shot(&mut r, 10), r.video_memory().buffers - bare);
    assert_eq!(sent, 0);
    assert!(held >= u64::from(10 * one), "{held} bytes counted for ten");
    let before = r.allocations();
    // 40 × 72 KB is past 2 MB: the rest goes each frame.
    for _ in 0..STILL {
        shot(&mut r, 40);
    }
    let sent = shot(&mut r, 40);
    let fit = limit as u32 / one;
    assert!(
        sent >= (40 - fit) * one && sent <= (40 - fit + 4) * one,
        "{sent}"
    );
    assert_ne!(r.allocations(), before, "the host hears of new buffers");
    // One left in view: the frame's own buffer shrinks to what it needs.
    for _ in 0..80 {
        shot(&mut r, 1);
    }
    let held = r.video_memory().buffers - bare;
    assert!(held <= limit + (128 << 10), "{held}");
    // No shadows for a while, and then again.
    let was = {
        shot(&mut r, 10);
        r.read_offscreen()
    };
    for _ in 0..602 {
        r.begin_frame(Color::BLACK);
        r.end_frame();
    }
    assert!(r.video_memory().buffers <= bare + (64 << 10));
    assert_eq!(shot(&mut r, 10), 10 * one);
    assert!(r.read_offscreen() == was);
}

/// Targets made again, a model in another's place, and a renderer that goes
/// on for one whose device was lost: the picture is the same.
#[test]
fn other_targets_and_a_new_renderer_start_over() {
    let _gpu = gpu();
    let (Some(mut r), Some(mut next)) = (renderer(16 << 20), renderer(16 << 20)) else {
        return;
    };
    for bias in [0.0, 1.5] {
        let w = World { bias, ..WORLD };
        settle(&mut r, &w);
        let want = frame(&mut r, &w).0;
        r.release_targets();
        r.rebuild_targets();
        assert!(frame(&mut r, &w).0 == want, "other targets, bias {bias}");
        // A model gone and another in its place.
        settle(&mut r, &w);
        r.remove_mesh(POST);
        assert!(frame(&mut r, &w).0 != want);
        let (v, i) = tube(0.3, 24);
        r.upload_mesh(POST, bake(&v, &i));
        assert!(frame(&mut r, &w).0 == want, "back, bias {bias}");
    }
    let w = World { bias: 1.5, ..WORLD };
    settle(&mut r, &w);
    let want = frame(&mut r, &w).0;
    next.take_over(r);
    load(&mut next);
    let (img, sent) = frame(&mut next, &w);
    assert!(img == want && sent > 3 * CUT_VERT, "taken over");
    settle(&mut next, &w);
    assert!(frame(&mut next, &w).0 == want);
}

/// The GPU refused an allocation: what is kept may be what had no room, so it
/// goes and stays away, whatever the smaller targets leave free. Else it
/// would be refused again and again, down to the smallest picture. Only
/// another renderer keeps casters again.
#[test]
fn a_refusal_ends_the_keeping_until_another_renderer() {
    let _gpu = gpu();
    let (Some(mut r), Some(mut next)) = (renderer(16 << 20), renderer(16 << 20)) else {
        return;
    };
    let w = World { bias: 1.5, ..WORLD };
    let moved = frame(&mut r, &w).1;
    settle(&mut r, &w);
    let (want, still) = frame(&mut r, &w);
    assert!(still < moved, "{still} of {moved}: they are kept");
    // What the Web's host does.
    r.set_memory_fit(1.0, 1.0);
    r.forget_gpu_meshes();
    r.release_targets();
    r.rebuild_targets();
    let mut held = 0;
    for n in 0..100 {
        let (img, sent) = frame(&mut r, &w);
        assert!(img == want && sent == moved, "frame {n}: {sent} of {moved}");
        // (The first frame makes the frame's own buffers again.)
        let now = r.allocations();
        assert!(n == 0 || now == held, "frame {n}: the host would ask again");
        held = now;
    }
    next.take_over(r);
    load(&mut next);
    assert_eq!(frame(&mut next, &w).1, moved);
    settle(&mut next, &w);
    let (img, sent) = frame(&mut next, &w);
    assert!(img == want && sent == still, "{sent}, not {still}");
}
