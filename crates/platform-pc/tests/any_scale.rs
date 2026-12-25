//! Draws whose matrix scales unevenly, shears or mirrors (issue #222, items 2
//! and 3, ADR 0081): each gives the picture of the same geometry baked where
//! the matrix puts it, on both T&L paths, in every shading and pass: models,
//! instances, dynamic meshes and skins. The reference bakes with its own
//! inverse transpose, in f64. The console profiles keep their console's.
//! GPU-gated like the goldens.

use trino_asset_pipeline::SkinBudget;
use trino_asset_pipeline::primitive::{Pivot, Primitive, Shape};
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh};
use trino_core::{
    AnimRef, Blend, Caps, ClipId, Color, DynVertex, DynamicMesh, Instance, LocalLight, Mat34,
    Material, ModelId, ModelParams, Renderer, Shading, ShadowCast, ShadowPlane, ShadowSettings,
    ShadowTier, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const BALL: ModelId = ModelId(1);
const WEDGE: ModelId = ModelId(2);
const ROBOT: ModelId = ModelId(3);
/// Columns that bend: two weights per vertex, and four over 40 joints.
const BENT2: ModelId = ModelId(4);
const BENT4: ModelId = ModelId(7);
const FLOOR: ModelId = ModelId(5);
const CUP: ModelId = ModelId(6);
/// Where [`baked`] meshes go.
const BAKED: ModelId = ModelId(50);
const W: u32 = 320;
const H: u32 = 240;

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn prim(shape: Shape, color: [u8; 4], segments: u32) -> Vec<u8> {
    let p = Primitive {
        shape,
        color,
        pivot: Pivot::Center,
        segments,
        ..Primitive::default()
    };
    p.build().encode().unwrap()
}

fn column(joints: usize, binding: Binding) -> Vec<u8> {
    let mut data = chain(joints, 60, 12, 1.4, binding, 20);
    data.budget = Some(SkinBudget::WIDE);
    data.encode().unwrap()
}

fn bake_file(file: &str) -> Vec<u8> {
    let opts = trino_asset_pipeline::model::ModelOptions {
        anim_fps: 20.0,
        ..Default::default()
    };
    trino_asset_pipeline::model::bake_model(&root().join("assets/shared").join(file), &opts)
        .unwrap_or_else(|e| panic!("{e}"))
}

fn blob(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

/// An open half sphere: its inside shows when it is drawn inside out.
fn cup() -> (Vec<DynVertex>, Vec<u16>) {
    let (rings, sides) = (6u16, 14u16);
    let mut v = Vec::new();
    let mut i = Vec::new();
    for r in 0..=rings {
        for s in 0..=sides {
            let a = r as f32 / rings as f32 * std::f32::consts::FRAC_PI_2;
            let b = s as f32 / sides as f32 * std::f32::consts::TAU;
            let n = Vec3::new(a.sin() * b.cos(), a.sin() * b.sin(), -a.cos());
            let red = 90 + 11 * s as u8;
            v.push(DynVertex::new(n * 0.5, n, Color::rgb(red, 160, 230)));
        }
    }
    for r in 0..rings {
        for s in 0..sides {
            let a = r * (sides + 1) + s;
            let b = a + sides + 1;
            i.extend_from_slice(&[a, b + 1, b, a, a + 1, b + 1]);
        }
    }
    (v, i)
}

fn upload(r: &mut PcRenderer) -> Vec<(ModelId, Vec<u8>)> {
    let (v, i) = cup();
    let all = vec![
        (
            BALL,
            prim(Shape::Sphere { radius: 0.5 }, [200, 170, 120, 255], 14),
        ),
        (
            WEDGE,
            prim(
                Shape::Ramp {
                    size: [1.0, 0.7, 1.2],
                },
                [120, 190, 140, 255],
                1,
            ),
        ),
        (ROBOT, bake_file("models/showcase/robot.glb")),
        (BENT2, column(12, Binding::Two)),
        (BENT4, column(40, Binding::Four)),
        (
            FLOOR,
            prim(
                Shape::Box {
                    size: [9.0, 0.2, 9.0],
                },
                [150, 150, 150, 255],
                1,
            ),
        ),
        (CUP, blob(&v, &i)),
    ];
    for (id, b) in &all {
        r.upload_mesh(*id, b.clone());
    }
    all
}

struct Rig {
    r: PcRenderer,
    blobs: Vec<(ModelId, Vec<u8>)>,
}

fn rig(profile: SimProfile) -> Option<Rig> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
            let blobs = upload(&mut r);
            Some(Rig { r, blobs })
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

/// The inverse transpose of `m`'s 3×3 on `n`, normalized, and `m`'s
/// determinant: its own f64 arithmetic, by the adjugate over the determinant.
fn reference_normal(m: &Mat34, n: Vec3) -> (Vec3, f64) {
    let a = m.m.map(|r| [r[0] as f64, r[1] as f64, r[2] as f64]);
    let minor = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        a[r1][c1] * a[r2][c2] - a[r1][c2] * a[r2][c1]
    };
    let det: f64 = (0..3).map(|c| a[0][c] * minor(0, c)).sum();
    let n = [n.x as f64, n.y as f64, n.z as f64];
    let o: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| minor(r, c) / det * n[c]).sum());
    let l = o.iter().map(|v| v * v).sum::<f64>().sqrt();
    let v = o.map(|v| (v / l) as f32);
    (Vec3::new(v[0], v[1], v[2]), det)
}

/// `blob` as `m` places it, posed by `anim` first.
fn baked(blob: &[u8], m: &Mat34, anim: Option<AnimRef>) -> Vec<u8> {
    let mesh = Mesh::from_tmdl(blob).unwrap();
    let mut joints = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
    let n = mesh.pose(anim, &mut joints);
    let mut mirrored = false;
    let v: Vec<DynVertex> = (0..mesh.vertex_count)
        .map(|i| {
            let p = m.transform_point(mesh.posed_position(i, &joints, n));
            let (normal, det) = reference_normal(m, mesh.posed_normal(i, &joints, n));
            mirrored = det < 0.0;
            DynVertex::new(p, normal, mesh.color(i))
        })
        .collect();
    let mut i: Vec<u16> = (0..mesh.index_count).map(|k| mesh.index(k)).collect();
    if mirrored {
        i.as_chunks_mut::<3>()
            .0
            .iter_mut()
            .for_each(|t| t.swap(1, 2));
    }
    self::blob(&v, &i)
}

fn scaled(s: [f32; 3], turn: Vec3) -> Mat34 {
    let s = Vec3::new(s[0], s[1], s[2]);
    Mat34::from_rotation_scale_translation(turn, s, Vec3::new(0.1, 0.2, 0.0))
}

/// Stretched, flattened, mirrored on one axis, on two (no mirror) and on
/// three, all of it at once, and sheared.
fn matrices() -> Vec<(&'static str, Mat34)> {
    let turn = Vec3::new(0.3, 0.7, -0.2);
    // (Mirrored on three axes a cup looks away: half a turn more.)
    let half = turn + Vec3::new(0.0, std::f32::consts::PI, 0.0);
    let mut shear = scaled([1.0, 1.0, 1.0], turn);
    for row in &mut shear.m {
        row[1] += 0.8 * row[0];
    }
    // Leaning too, but with axes of one length.
    let mut lean = scaled([1.0, 1.0, 1.0], turn);
    for row in &mut lean.m {
        row[1] = 0.8 * row[1] + 0.6 * row[0];
    }
    vec![
        ("tall", scaled([1.0, 3.0, 1.0], Vec3::ZERO)),
        ("tall and turned", scaled([1.0, 3.0, 1.0], turn)),
        ("low", scaled([1.6, 0.4, 1.2], turn)),
        ("mirrored x", scaled([-1.0, 1.0, 1.0], turn)),
        ("mirrored y", scaled([1.0, -1.0, 1.0], turn)),
        ("mirrored xyz", scaled([-1.0, -1.0, -1.0], half)),
        ("turned by two", scaled([-1.0, -1.0, 1.0], turn)),
        ("mirrored and tall", scaled([-0.8, 2.2, 1.3], turn)),
        ("sheared", shear),
        ("leaning", lean),
    ]
}

/// The frame's light and what else a case asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lit {
    Sun,
    Lamp,
    Linear,
}

fn frame(r: &mut PcRenderer, lit: Lit, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(Color::rgb(20, 24, 40));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.6, 1.2, -4.2),
        target: Vec3::new(0.0, 0.1, 0.0),
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    });
    let light = trino_core::Light {
        dir: Vec3::new(0.7, -0.55, 0.45),
        ambient: 0.25,
        ..DEFAULT_LIGHT
    };
    r.set_light(&light);
    match lit {
        Lit::Sun => {}
        Lit::Lamp => r.set_local_lights(&[LocalLight::point(
            Vec3::new(-1.2, 0.9, -1.6),
            Color::rgb(255, 180, 90),
            4.0,
        )]),
        Lit::Linear => {
            r.set_linear_light(Some(&LinearLight::from_light(&light)));
        }
    }
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

/// Mean difference of the channels, and the share of pixels far off.
fn diff(a: &[u8], b: &[u8]) -> (f64, f64) {
    let d = trino_platform_pc::tnl_oracle::diff(W, H, a.to_vec(), b.to_vec(), 0);
    (d.mean, d.far_share)
}

/// Pixels that aren't the background.
fn drawn(a: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .filter(|p| **p != a[..4])
        .count()
}

fn same(name: &str, got: &[u8], want: &[u8]) {
    assert!(drawn(want) > 300, "{name}: the reference shows something");
    let (mean, far) = diff(got, want);
    if mean > 0.12 || far > 0.002 {
        let dir = root().join("target/evidence/any-scale");
        std::fs::create_dir_all(&dir).unwrap();
        for (which, px) in [("got", got), ("want", want)] {
            let f = std::fs::File::create(dir.join(format!("{name}-{which}.png"))).unwrap();
            let mut e = png::Encoder::new(f, W, H);
            e.set_color(png::ColorType::Rgba);
            e.write_header().unwrap().write_image_data(px).unwrap();
        }
    }
    assert!(
        mean <= 0.12 && far <= 0.002,
        "{name}: mean {mean:.3}/255, {:.3} % of pixels far from the baked mesh",
        far * 100.0
    );
}

/// Every matrix, on both paths: `params` on `model` against its baked twin.
fn sweep(rig: &mut Rig, what: &str, model: ModelId, lit: Lit, params: &ModelParams) {
    let blob = rig.blobs.iter().find(|b| b.0 == model).unwrap().1.clone();
    let still = ModelParams {
        anim: None,
        ..*params
    };
    let r = &mut rig.r;
    for (name, m) in matrices() {
        r.upload_mesh(BAKED, baked(&blob, &m, params.anim));
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let want = frame(r, lit, |r| {
                r.draw_model_matrix(BAKED, &Mat34::IDENTITY, Material::VertexLit, &still)
            });
            let got = frame(r, lit, |r| {
                r.draw_model_matrix(model, &m, Material::VertexLit, params)
            });
            let path = if hw { "gpu" } else { "cpu" };
            same(&format!("{what} {name} {path}"), &got, &want);
            if hw && params.shading == Shading::Gouraud {
                assert_eq!(r.stats().tnl.pc_gpu_draws, 1, "{what} {name}: on the GPU");
            }
        }
    }
}

#[test]
fn a_model_is_lit_and_culled_as_if_baked_with_its_matrix() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let gouraud = ModelParams::DEFAULT;
    let flat = ModelParams {
        shading: Shading::Flat,
        ..gouraud
    };
    let gloss = ModelParams {
        gloss: 160,
        ..gouraud
    };
    for (what, model, lit, p) in [
        ("ball", BALL, Lit::Sun, gouraud),
        ("ramp", WEDGE, Lit::Sun, gouraud),
        ("cup", CUP, Lit::Sun, gouraud),
        ("flat ramp", WEDGE, Lit::Sun, flat),
        ("flat cup", CUP, Lit::Sun, flat),
        ("ball by a lamp", BALL, Lit::Lamp, gloss),
        ("flat cup by a lamp", CUP, Lit::Lamp, flat),
        ("ball in linear light", BALL, Lit::Linear, gloss),
    ] {
        sweep(&mut rig, what, model, lit, &p);
    }
}

#[test]
fn blended_and_two_sided_draws_keep_their_faces() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let glass = ModelParams::tinted(Color::rgba(255, 255, 255, 140));
    let both = ModelParams {
        double_sided: true,
        ..glass
    };
    let add = ModelParams {
        blend: Blend::Add,
        ..glass
    };
    let solid = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    sweep(&mut rig, "glass cup", CUP, Lit::Sun, &glass);
    sweep(&mut rig, "added cup", CUP, Lit::Sun, &add);
    sweep(&mut rig, "two-sided cup", CUP, Lit::Sun, &solid);
    // Far sides under near ones: the GPU's order, a pair of passes.
    sweep(&mut rig, "two-sided glass", BALL, Lit::Sun, &both);
}

#[test]
fn a_skin_is_lit_and_culled_as_if_baked_in_its_pose() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    for (what, model) in [
        ("robot", ROBOT),
        ("two weights", BENT2),
        ("four weights", BENT4),
    ] {
        let mesh = Mesh::from_tmdl(&rig.blobs.iter().find(|b| b.0 == model).unwrap().1).unwrap();
        let clip: ClipId = mesh.clip(0).expect("a clip").id;
        for (kind, shading) in [("", Shading::Gouraud), ("flat ", Shading::Flat)] {
            let p = ModelParams {
                anim: Some(AnimRef::new(clip, 0.35)),
                shading,

                ..ModelParams::DEFAULT
            };
            sweep(&mut rig, &format!("{kind}{what}"), model, Lit::Sun, &p);
        }
    }
}

/// One call with copies wound both ways, stretched and plain: the frame of
/// the draws one by one, and of the baked meshes.
#[test]
fn instances_wound_either_way_share_a_call() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let blob = rig.blobs.iter().find(|b| b.0 == CUP).unwrap().1.clone();
    let r = &mut rig.r;
    let copies: Vec<Instance> = (0..8)
        .map(|k| {
            let s = if k % 3 == 1 { -0.5 } else { 0.5 };
            let tall = if k % 2 == 0 { 1.1 } else { 0.5 };
            let mut m = scaled([s, tall, 0.5], Vec3::new(0.2, 0.5 * k as f32 - 1.6, 0.0));
            m.m[0][3] = (k % 4) as f32 * 0.8 - 1.2;
            m.m[1][3] = (k / 4) as f32 * 1.1 - 0.5;
            Instance::new(m)
        })
        .collect();
    for (k, i) in copies.iter().enumerate() {
        r.upload_mesh(ModelId(60 + k as u32), baked(&blob, &i.matrix, None));
    }
    for (what, p) in [
        ("solid", ModelParams::DEFAULT),
        (
            "glass",
            ModelParams::tinted(Color::rgba(255, 255, 255, 130)),
        ),
    ] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let want = frame(r, Lit::Sun, |r| {
                for k in 0..copies.len() as u32 {
                    r.draw_model_matrix(ModelId(60 + k), &Mat34::IDENTITY, Material::VertexLit, &p);
                }
            });
            let got = frame(r, Lit::Sun, |r| r.draw_model_instances(CUP, &copies, &p));
            same(&format!("{what} copies hw {hw}"), &got, &want);
        }
    }
}

#[test]
fn a_dynamic_mesh_with_a_matrix_too() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let r = &mut rig.r;
    let (v, i) = cup();
    let source = blob(&v, &i);
    for (name, m) in matrices() {
        r.upload_mesh(BAKED, baked(&source, &m, None));
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let p = ModelParams::DEFAULT;
            let want = frame(r, Lit::Sun, |r| {
                r.draw_model_matrix(BAKED, &Mat34::IDENTITY, Material::VertexLit, &p)
            });
            let got = frame(r, Lit::Sun, |r| {
                r.draw_mesh(&DynamicMesh::new(&v, &i), &m, &p)
            });
            same(&format!("dynamic {name} hw {hw}"), &got, &want);
        }
    }
    // The direct path takes no other sums than the same mesh uploaded: a
    // box's normals too, which a stretch along its axes leaves alone.
    for source in [
        blob(&v, &i),
        prim(Shape::Box { size: [1.0; 3] }, [180, 200, 90, 255], 1),
    ] {
        let mesh = Mesh::from_tmdl(&source).unwrap();
        let v: Vec<DynVertex> = (0..mesh.vertex_count)
            .map(|k| DynVertex::new(mesh.position(k), mesh.normal(k), mesh.color(k)))
            .collect();
        let i: Vec<u16> = (0..mesh.index_count).map(|k| mesh.index(k)).collect();
        r.upload_mesh(BAKED, blob(&v, &i));
        for (name, m) in matrices() {
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                let p = ModelParams::DEFAULT;
                let want = frame(r, Lit::Lamp, |r| {
                    r.draw_model_matrix(BAKED, &m, Material::VertexLit, &p)
                });
                let got = frame(r, Lit::Lamp, |r| {
                    r.draw_mesh(&DynamicMesh::new(&v, &i), &m, &p)
                });
                assert!(
                    got == want,
                    "direct {name} hw {hw}: the uploaded mesh's bytes"
                );
            }
        }
    }
}

/// `blob`'s joints in `anim`, each moved by `m`: what a game hands over.
fn moved_joints(r: &PcRenderer, model: ModelId, anim: &AnimRef, m: &Mat34) -> Vec<Mat34> {
    let mut out = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
    let n = r.pose_joints(model, anim, &mut out);
    assert!(n > 0);
    out[..n].iter().map(|j| m.mul(j)).collect()
}

fn first_clip(blob: &[u8]) -> AnimRef {
    let mesh = Mesh::from_tmdl(blob).unwrap();
    AnimRef::new(mesh.clip(0).expect("a clip").id, 0.35)
}

const SKINS: [(&str, ModelId); 3] = [
    ("robot", ROBOT),
    ("two weights", BENT2),
    ("four weights", BENT4),
];

/// A body the game's own joints stretch, shear or mirror whole (ADR 0078) is
/// the mesh baked that way, single sided; mirrored by its joints and by the
/// draw's matrix, it is as it was.
#[test]
fn joints_that_mirror_the_whole_body_show_its_outside() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let r = &mut rig.r;
    let flip = scaled([-1.0, 1.0, 1.0], Vec3::ZERO);
    for (what, model) in SKINS {
        let blob = rig.blobs.iter().find(|b| b.0 == model).unwrap().1.clone();
        let anim = first_clip(&blob);
        let mut cases: Vec<_> = matrices()
            .into_iter()
            .map(|(name, m)| (name.to_string(), m, Mat34::IDENTITY))
            .collect();
        cases.push(("mirrored twice".into(), flip, flip));
        for (name, by_joints, by_matrix) in cases {
            r.upload_mesh(BAKED, baked(&blob, &by_matrix.mul(&by_joints), Some(anim)));
            for shading in [Shading::Gouraud, Shading::Flat] {
                let still = ModelParams {
                    shading,
                    ..ModelParams::DEFAULT
                };
                for hw in [true, false] {
                    r.set_hw_tnl(hw);
                    let want = frame(r, Lit::Sun, |r| {
                        r.draw_model_matrix(BAKED, &Mat34::IDENTITY, Material::VertexLit, &still)
                    });
                    let got = frame(r, Lit::Sun, |r| {
                        let pose = moved_joints(r, model, &anim, &by_joints);
                        let p = ModelParams {
                            anim: r.push_joint_pose(model, &pose, None),
                            ..still
                        };
                        assert!(p.anim.is_some());
                        r.draw_model_matrix(model, &by_matrix, Material::VertexLit, &p)
                    });
                    same(
                        &format!("joints {what} {name} {shading:?} hw {hw}"),
                        &got,
                        &want,
                    );
                }
            }
        }
    }
}

/// The limit both ADRs state: a draw has one winding, so one mirrored limb
/// shows its inside, and the whole pose is right with `double_sided`.
#[test]
fn one_mirrored_limb_needs_both_sides() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let r = &mut rig.r;
    let blob = rig.blobs.iter().find(|b| b.0 == ROBOT).unwrap().1.clone();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let anim = first_clip(&blob);
    let owner = |i: usize| mesh.influences(i)[0].0;
    // The joint with the most triangles, mirrored where it stands.
    let mut tris = [0usize; trino_core::POSE_JOINTS];
    (0..mesh.index_count / 3).for_each(|t| tris[owner(mesh.index(t * 3) as usize)] += 1);
    let limb = (0..mesh.joint_count()).max_by_key(|&j| tris[j]).unwrap();
    let mut pose = moved_joints(r, ROBOT, &anim, &Mat34::IDENTITY);
    assert!(pose.len() > 2);
    pose[limb] = pose[limb].mul(&Mat34 {
        m: [
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    });
    let mut skin = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
    let n = mesh
        .with_joints(&pose, (Vec3::ZERO, 9.0))
        .pose(None, &mut skin);
    let v: Vec<DynVertex> = (0..mesh.vertex_count)
        .map(|i| {
            let (normal, _) = reference_normal(&skin[owner(i)], mesh.normal(i));
            DynVertex::new(mesh.posed_position(i, &skin, n), normal, mesh.color(i))
        })
        .collect();
    let mut i: Vec<u16> = (0..mesh.index_count).map(|k| mesh.index(k)).collect();
    for t in i.as_chunks_mut::<3>().0 {
        if owner(t[0] as usize) == limb {
            t.swap(1, 2);
        }
    }
    r.upload_mesh(BAKED, self::blob(&v, &i));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let still = ModelParams::DEFAULT;
        let want = frame(r, Lit::Sun, |r| {
            r.draw_model_matrix(BAKED, &Mat34::IDENTITY, Material::VertexLit, &still)
        });
        let mut posed = |double_sided: bool| {
            frame(r, Lit::Sun, |r| {
                let p = ModelParams {
                    anim: r.push_joint_pose(ROBOT, &pose, None),
                    double_sided,
                    ..still
                };
                r.draw_model_matrix(ROBOT, &Mat34::IDENTITY, Material::VertexLit, &p)
            })
        };
        let (one, both) = (posed(false), posed(true));
        same(&format!("mirrored limb, both sides, hw {hw}"), &both, &want);
        assert!(
            diff(&one, &want).1 > 0.002,
            "hw {hw}: the limit the ADRs state"
        );
    }
}

/// [`same`], and what an effect changes (`want` against the frame without
/// it) comes out alike: at most a tenth of those pixels off.
fn effect(name: &str, got: &[u8], want: &[u8], without: &[u8]) {
    same(name, got, want);
    let (of, off) = (diff(want, without).1, diff(got, want).1);
    assert!(of > 0.001, "{name}: {of} of the picture shows it");
    assert!(off <= 0.1 * of, "{name}: {off} off, of {of}");
}

/// Joints from the game under a stretched and a mirrored matrix, with what
/// the other branch brought: a place in the order at full alpha, the ring of
/// high contrast, and the shadow on the map and flattened.
#[test]
fn a_joint_pose_takes_scale_order_outline_and_shadow() {
    use trino_core::access::Outline;
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let r = &mut rig.r;
    let picked = ["tall and turned", "mirrored and tall", "sheared"];
    let shear = scaled([1.0, 1.25, 0.8], Vec3::new(0.0, 0.3, 0.1));
    for (what, model) in SKINS {
        let blob = rig.blobs.iter().find(|b| b.0 == model).unwrap().1.clone();
        let anim = first_clip(&blob);
        for (name, m) in matrices().into_iter().filter(|m| picked.contains(&m.0)) {
            // Whole and in the middle of the view, a metre around.
            let there = baked(&blob, &m.mul(&shear), Some(anim));
            let (lo, hi) = Mesh::from_tmdl(&there).unwrap().aabb().unwrap();
            let size = hi - lo;
            let k = 2.8 / size.dot(size).sqrt();
            let c = (lo + hi) * (-0.5 * k);
            let fit = Mat34 {
                m: [
                    [k, 0.0, 0.0, c.x],
                    [0.0, k, 0.0, c.y + 0.1],
                    [0.0, 0.0, k, c.z],
                ],
            };
            let m = fit.mul(&m);
            r.upload_mesh(BAKED, baked(&blob, &m.mul(&shear), Some(anim)));
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                // The draw of `p` by joints or baked, with its ring or not.
                let put = |r: &mut PcRenderer, given: bool, p: &ModelParams, ring: bool| {
                    let (id, at, anim) = if given {
                        let pose = moved_joints(r, model, &anim, &shear);
                        (model, m, r.push_joint_pose(model, &pose, None))
                    } else {
                        (BAKED, Mat34::IDENTITY, None)
                    };
                    assert_eq!(anim.is_some(), given);
                    if ring {
                        let camera = Camera3 {
                            eye: Vec3::new(0.6, 1.2, -4.2),
                            target: Vec3::new(0.0, 0.1, 0.0),
                            fov_y: 50f32.to_radians(),
                            ..Camera3::DEFAULT
                        };
                        let centre = Vec3::new(0.0, 0.1, 0.0);
                        let ring = Outline::new(Color::rgb(255, 230, 0), centre, 1.4);
                        ring.draw_posed(r, &camera, id, &at, Material::VertexLit, anim);
                    }
                    let p = ModelParams { anim, ..*p };
                    r.draw_model_matrix(id, &at, Material::VertexLit, &p);
                };
                let label = |k: &str| format!("{k} {what} {name} hw {hw}");
                let solid = ModelParams::DEFAULT;

                let mut ring = |given, on| frame(r, Lit::Sun, |r| put(r, given, &solid, on));
                let (want, bare) = (ring(false, true), ring(false, false));

                effect(&label("ring"), &ring(true, true), &want, &bare);

                // A pane before it, over it or under it by the order.
                let mut pane = |given: bool, order: i8| {
                    frame(r, Lit::Sun, |r| {
                        let ink = ModelParams {
                            flags: trino_core::DrawFlags::BLEND,
                            ..solid
                        };
                        put(r, given, &ink.with_order(order), false);
                        let glass = ModelParams::tinted(Color::rgba(90, 160, 255, 140));
                        let near = scaled([2.4, 2.4, 0.1], Vec3::ZERO);
                        let mut near = near;
                        near.m[2][3] = -1.8;
                        r.draw_model_matrix(BALL, &near, Material::VertexLit, &glass);
                    })
                };
                let (under, over) = (pane(false, 0), pane(false, 4));
                effect(&label("under the pane"), &pane(true, 0), &under, &over);
                effect(&label("over the pane"), &pane(true, 4), &over, &under);

                for tier_max in [ShadowTier::Map, ShadowTier::Planar] {
                    let mut cast = |given: bool, shadow: ShadowCast| {
                        frame(r, Lit::Sun, |r| {
                            r.set_shadows(Some(&ShadowSettings {
                                tier_max,
                                ..ShadowSettings::DEFAULT
                            }));
                            r.set_shadow_receivers(&[ShadowPlane::ground(-0.9)]);
                            let mut floor = Mat34::IDENTITY;
                            floor.m[1][3] = -1.0;
                            r.draw_model_matrix(FLOOR, &floor, Material::VertexLit, &solid);
                            put(r, given, &ModelParams { shadow, ..solid }, false);
                        })
                    };
                    let want = cast(false, ShadowCast::Mesh);
                    let bare = cast(false, ShadowCast::None);
                    let what = label(&format!("{tier_max:?} shadow"));
                    effect(&what, &cast(true, ShadowCast::Mesh), &want, &bare);
                }
            }
        }
    }
}

/// The planar tier flattens a mirrored caster from the faces it shows.
#[test]
fn a_mirrored_sheet_casts_its_planar_shadow() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    // One-sided, facing up: the sun reaches the only face it has.
    let n = Vec3::new(0.0, 1.0, 0.0);
    let v = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
        .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), n, Color::WHITE));
    let sheet = blob(&v, &[0, 2, 1, 0, 3, 2]);
    let r = &mut rig.r;
    r.upload_mesh(BALL, sheet.clone());
    let m = scaled([-1.3, 1.0, 0.8], Vec3::new(0.0, 0.4, 0.0));
    r.upload_mesh(BAKED, baked(&sheet, &m, None));
    let mut shot = |id: ModelId, m: &Mat34, cast: ShadowCast| {
        frame(r, Lit::Sun, |r| {
            r.set_shadows(Some(&ShadowSettings {
                tier_max: ShadowTier::Planar,
                ..ShadowSettings::DEFAULT
            }));
            r.set_shadow_receivers(&[ShadowPlane::ground(-0.9)]);
            let mut floor = Mat34::IDENTITY;
            floor.m[1][3] = -1.0;
            r.draw_model_matrix(FLOOR, &floor, Material::VertexLit, &ModelParams::DEFAULT);
            let p = ModelParams {
                shadow: cast,
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(id, m, Material::VertexLit, &p);
        })
    };
    let want = shot(BAKED, &Mat34::IDENTITY, ShadowCast::Mesh);
    let bare = shot(BAKED, &Mat34::IDENTITY, ShadowCast::None);
    assert!(diff(&want, &bare).1 > 0.005, "the baked sheet casts one");
    same("planar shadow", &shot(BALL, &m, ShadowCast::Mesh), &want);
    // A dynamic one too, whose blob this shadow asks for.
    let got = frame(r, Lit::Sun, |r| {
        r.set_shadows(Some(&ShadowSettings {
            tier_max: ShadowTier::Planar,
            ..ShadowSettings::DEFAULT
        }));
        r.set_shadow_receivers(&[ShadowPlane::ground(-0.9)]);
        let mut floor = Mat34::IDENTITY;
        floor.m[1][3] = -1.0;
        r.draw_model_matrix(FLOOR, &floor, Material::VertexLit, &ModelParams::DEFAULT);
        let p = ModelParams {
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        r.draw_mesh(&DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2]), &m, &p);
    });
    same("direct planar shadow", &got, &want);
}

/// The console profiles draw what their console does: inside out, and lit by
/// the matrix. `Caps::any_scale` says which.
#[test]
fn the_caps_say_where() {
    for caps in [Caps::N64, Caps::N64_EXPANDED, Caps::N3DS, Caps::N3DS_NEW] {
        assert!(!caps.any_scale);
    }
    for caps in [Caps::PC, Caps::WEB] {
        assert!(caps.any_scale);
    }
}

/// What it costs (ADR 0081), release only:
/// `cargo test --release -p trino-platform-pc --test any_scale -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn cost_per_draw() {
    let _gpu = gpu();
    let Some(mut rig) = rig(SimProfile::Native) else {
        return;
    };
    let r = &mut rig.r;
    let turn = Vec3::new(0.3, 0.7, -0.2);
    for (what, model, n) in [("ball", BALL, 4000), ("robot", ROBOT, 1000)] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            // The CPU path pays for every vertex: fewer draws say as much.
            let n = if hw { n } else { n / 20 };
            let mut best = [f64::MAX; 3];
            for _ in 0..40 {
                for (k, s) in [[1.0; 3], [1.0, 3.0, 1.0], [-1.0, 1.0, 1.0]]
                    .into_iter()
                    .enumerate()
                {
                    let m = scaled(s, turn);
                    r.begin_frame(Color::BLACK);
                    r.set_camera(&Camera3::DEFAULT);
                    r.set_light(&DEFAULT_LIGHT);
                    let t = std::time::Instant::now();
                    for _ in 0..n {
                        r.draw_model_matrix(model, &m, Material::VertexLit, &ModelParams::DEFAULT);
                    }
                    r.end_frame();
                    best[k] = best[k].min(t.elapsed().as_secs_f64() * 1e9 / n as f64);
                    r.read_offscreen();
                }
            }
            println!(
                "TRINO_ANY_SCALE_COST: {what} {} ns/draw: plain {:.0} stretched {:.0} mirrored {:.0}",
                if hw { "gpu" } else { "cpu" },
                best[0],
                best[1],
                best[2]
            );
        }
    }
}
