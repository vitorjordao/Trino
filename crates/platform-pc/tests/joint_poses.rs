//! Poses the game gives as matrices ([`Renderer::push_joint_pose`], issue
//! #179, ADR 0078) on the PC renderer: the picture of the same pose from a
//! clip, on both T&L paths and under every surface a clip takes; the picture
//! of the same skin moved on the CPU and drawn as a dynamic mesh, shadow
//! included, for poses no clip has; the cull that follows the pose; and
//! every refused pose drawing nothing. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_asset_pipeline::{SkinBudget, model::SubmeshData};
use trino_core::layers::{LayerBlend, SurfaceLayer, SurfaceLayers};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh, POSE_JOINTS};
use trino_core::shadow::{ShadowCast, ShadowPlane, ShadowSettings};
use trino_core::{
    AnimRef, ClipId, Color, DynVertex, DynamicMesh, Instance, LocalLight, Mat34, Material, ModelId,
    ModelParams, Renderer, Shading, SpriteId, SubmeshSurface, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

/// 65 joints, four weights.
const WIDE: ModelId = ModelId(1);
/// 32 joints, two weights.
const NARROW: ModelId = ModelId(2);
/// 12 joints, one each.
const RIGID: ModelId = ModelId(3);
/// 128 joints, four weights, in two submeshes.
const MOST: ModelId = ModelId(4);
const FLOOR: ModelId = ModelId(5);
const WHITE: SpriteId = SpriteId(6);
const RIGS: [ModelId; 4] = [WIDE, NARROW, RIGID, MOST];

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn rig(model: ModelId) -> Vec<u8> {
    let (joints, binding) = match model {
        WIDE => (65, Binding::Four),
        NARROW => (32, Binding::Two),
        RIGID => (12, Binding::Rigid),
        _ => (128, Binding::Four),
    };
    let mut data = chain(joints, 90, 12, 3.0, binding, 20);
    data.budget = Some(SkinBudget::WIDE);
    data.uvs = data.positions.iter().map(|p| [p[0], p[1]]).collect();
    data.texture = Some(WHITE.0);
    if model == MOST {
        let (n, half) = (data.indices.len() as u32, data.indices.len() as u32 / 6 * 3);
        data.submeshes = [(0, half), (half, n - half)]
            .map(|(first_index, index_count)| SubmeshData {
                first_index,
                index_count,
                texture: None,
                material: (first_index > 0) as u32,
                name: None,
            })
            .to_vec();
    }
    data.encode().unwrap()
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(480, 270);
                r.set_hw_tnl(true);
                for m in RIGS {
                    r.upload_mesh(m, rig(m));
                }
                r.upload_sprite(WHITE, 1, 1, &[255; 4]);
                let (v, i) = floor();
                let mesh = DynamicMesh::new(&v, &i);
                let mut blob = vec![0; mesh.tmdl_len().unwrap()];
                mesh.write_tmdl(&mut blob).unwrap();
                r.upload_mesh(FLOOR, blob);
            }
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn floor() -> (Vec<DynVertex>, Vec<u16>) {
    let up = Vec3::new(0.0, 1.0, 0.0);
    let v = [(-9.0, -9.0), (9.0, -9.0), (-9.0, 9.0), (9.0, 9.0)]
        .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), up, Color::rgb(150, 160, 140)));
    (v.to_vec(), vec![0, 2, 1, 1, 2, 3])
}

fn at(x: f32, y: f32, z: f32, yaw: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, y, z),
        rotation: Vec3::new(0.0, yaw, 0.0),
        ..Transform3::default()
    }
    .matrix()
}

fn begin(r: &mut PcRenderer, shadows: bool) {
    r.begin_frame(Color::rgb(40, 60, 90));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 3.0, -6.0),
        target: Vec3::new(0.0, 1.2, 0.0),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    if shadows {
        r.set_shadows(Some(&ShadowSettings::DEFAULT));
        r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    }
    let floor = &ModelParams::DEFAULT;
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, floor);
}

fn end(r: &mut PcRenderer) -> Vec<u8> {
    r.end_frame();
    r.read_offscreen()
}

fn mean(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let sum: u64 = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as u64).sum();
    sum as f64 / a.len() as f64
}

/// Pixels with a channel over 8/255 apart, of 1.
fn far(a: &[u8], b: &[u8]) -> f64 {
    let n = (a.chunks(4).zip(b.chunks(4)))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
        .count();
    n as f64 / (a.len() / 4) as f64
}

fn sway(t: f32) -> AnimRef {
    AnimRef::new(ClipId::from_name("sway"), t)
}

/// The joints of `model` in `anim`.
fn joints(r: &PcRenderer, model: ModelId, anim: &AnimRef) -> Vec<Mat34> {
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    let n = r.pose_joints(model, anim, &mut out);
    assert!(n > 0);
    out[..n].to_vec()
}

fn place(k: usize) -> Mat34 {
    at(k as f32 * 1.7 - 2.5, 0.0, 0.0, 0.4 * k as f32)
}

/// A pose no clip has: the chain curls, every other joint is squashed and
/// one is flattened to nothing along an axis.
fn curled(r: &PcRenderer, model: ModelId, phase: f32) -> Vec<Mat34> {
    let mut pose = joints(r, model, &sway(0.0));
    let n = pose.len() as f32;
    for (j, m) in pose.iter_mut().enumerate() {
        let u = j as f32 / n;
        let a = u * 2.2 + phase;
        let squash = 1.0 + 0.35 * (u * 9.0 + phase).sin();
        let local = Transform3 {
            position: Vec3::new(a.sin() * 0.9, 0.5 + u * 1.6, (a * 0.7).cos() * 0.3),
            rotation: Vec3::new(0.2 * u, a * 0.4, -a * 0.5),
            scale: Vec3::new(squash, 1.0 / squash, squash),
        };
        *m = local.matrix();
    }
    let k = pose.len() / 2;
    for row in &mut pose[k].m {
        row[0] = 0.0;
    }
    pose
}

/// The normal of vertex `i` under the pose `m`: along each joint's inverse
/// transpose (ADR 0081), as long as the joint would leave it, by weight.
fn skin_normal(mesh: &Mesh, i: usize, m: &[Mat34]) -> Vec3 {
    let n = mesh.normal(i);
    let mut sum = Vec3::ZERO;
    for (j, w) in mesh.influences(i) {
        let a = m[j].m;
        let minor = |r: usize, c: usize| {
            let (r1, r2, c1, c2) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
            a[r1][c1] * a[r2][c2] - a[r1][c2] * a[r2][c1]
        };
        let det: f32 = (0..3).map(|c| a[0][c] * minor(0, c)).sum();
        let row = |r: usize| minor(r, 0) * n.x + minor(r, 1) * n.y + minor(r, 2) * n.z;
        let along = Vec3::new(row(0), row(1), row(2));
        let moved = m[j].transform_dir(n);
        let len = along.dot(along).sqrt();
        sum += if len > 0.0 {
            along * (moved.dot(moved).sqrt() / len * if det < 0.0 { -w } else { w })
        } else {
            moved * w
        };
    }
    sum.normalized()
}

/// The surfaces the clip and the matrices are compared under.
fn surfaces(r: &mut PcRenderer) -> Vec<(&'static str, ModelParams)> {
    static LAYERS: SurfaceLayers =
        SurfaceLayers::new(WHITE, 1.0).with(0, SurfaceLayer::new(WHITE, 1.0, LayerBlend::Multiply));
    let d = ModelParams::DEFAULT;
    let layers = r.surface_layers(&LAYERS);
    vec![
        ("plain", d),
        ("glossy", ModelParams { gloss: 180, ..d }),
        (
            "flat",
            ModelParams {
                shading: Shading::Flat,
                ..d
            },
        ),
        (
            "glass",
            ModelParams {
                double_sided: true,
                ..ModelParams::tinted(Color::rgba(255, 220, 200, 150))
            },
        ),
        ("layers", ModelParams { layers, ..d }),
    ]
}

/// The same pose from a clip and from its joints' matrices: byte for byte
/// on both paths, for one, two and four weights and up to 128 joints, under
/// every surface, a lamp, the linear light, by submesh and instanced.
#[test]
fn a_clips_joints_draw_the_clips_picture() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let lamp = [LocalLight::point(
        Vec3::new(-1.0, 1.4, -1.5),
        Color::rgb(255, 190, 120),
        3.5,
    )];
    let anims = [0.1, 0.35, 0.6, 0.85].map(sway);
    let surfaces = surfaces(&mut r);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        for (name, p) in &surfaces {
            for linear in [false, true] {
                let mut frame = |given: bool| {
                    begin(&mut r, false);
                    r.set_local_lights(&lamp);
                    if linear {
                        r.set_linear_light(Some(&LinearLight::from_light(&DEFAULT_LIGHT)));
                    }
                    for (k, (&model, anim)) in RIGS.iter().zip(anims).enumerate() {
                        let pose = joints(&r, model, &anim);
                        let anim = if given {
                            r.push_joint_pose(model, &pose, None).expect("a good pose")
                        } else {
                            anim
                        };
                        assert_eq!(joints(&r, model, &anim), pose, "what the markers read");
                        let p = ModelParams {
                            anim: Some(anim),
                            ..*p
                        };
                        match k {
                            1 => r.draw_model_instances(
                                model,
                                &[
                                    Instance::new(place(k)),
                                    Instance::new(at(1.0, 0.0, 2.0, 0.0)),
                                ],
                                &p,
                            ),
                            3 => {
                                let tinted = |tint| SubmeshSurface {
                                    tint,
                                    ..SubmeshSurface::of(&p)
                                };
                                r.draw_model_submeshes(
                                    model,
                                    &place(k),
                                    Material::VertexLit,
                                    &p,
                                    &[
                                        tinted(Color::rgb(255, 90, 60)),
                                        tinted(Color::rgb(60, 90, 255)),
                                    ],
                                );
                            }
                            _ => r.draw_model_matrix(model, &place(k), Material::VertexLit, &p),
                        }
                    }
                    end(&mut r)
                };
                let what = format!("{name}, linear {linear}, GPU {gpu_path}");
                let (clip, given) = (frame(false), frame(true));
                assert!(clip == given, "{what}: mean {}", mean(&clip, &given));
            }
        }
    }
}

/// The skin itself against an oracle that shares none of the GPU's: every
/// vertex moved on the CPU by the pose and drawn as a dynamic mesh, lit and
/// with the shadow it casts on the floor; and the GPU path against the CPU
/// path. For poses with squashed and flattened joints.
#[test]
fn a_made_up_pose_draws_the_skin_the_cpu_moves() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for shadow in [ShadowCast::None, ShadowCast::Mesh] {
        let shadows = shadow != ShadowCast::None;
        let p = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        let given = |r: &mut PcRenderer, shadow: ShadowCast| {
            begin(r, shadows);
            for (k, &model) in RIGS.iter().enumerate() {
                let pose = curled(r, model, k as f32);
                let anim = r.push_joint_pose(model, &pose, None);
                assert!(anim.is_some());
                let p = ModelParams { anim, shadow, ..p };
                r.draw_model_matrix(model, &place(k), Material::VertexLit, &p);
            }
            end(r)
        };
        let d = tnl_oracle::compare(&mut r, |r| given(r, shadow)).expect("the GPU path");
        d.assert_within("made-up poses");
        let skin: Vec<_> = (RIGS.iter().enumerate())
            .map(|(k, &model)| {
                let blob = rig(model);
                let mesh = Mesh::from_tmdl(&blob).unwrap();
                let pose = curled(&r, model, k as f32);
                let mut m = [Mat34::IDENTITY; POSE_JOINTS];
                let n = mesh
                    .with_joints(&pose, (Vec3::ZERO, 9.0))
                    .pose(None, &mut m);
                assert_eq!(n, pose.len());
                let v: Vec<_> = (0..mesh.vertex_count)
                    .map(|i| {
                        let normal = skin_normal(&mesh, i, &m[..n]);
                        DynVertex::new(mesh.posed_position(i, &m, n), normal, mesh.color(i))
                    })
                    .collect();
                let i: Vec<_> = (0..mesh.index_count).map(|i| mesh.index(i)).collect();
                (v, i)
            })
            .collect();
        for gpu_path in [true, false] {
            r.set_hw_tnl(gpu_path);
            begin(&mut r, shadows);
            for (k, (v, i)) in skin.iter().enumerate() {
                r.draw_mesh(&DynamicMesh::new(v, i), &place(k), &p);
            }
            let want = end(&mut r);
            let got = given(&mut r, shadow);
            let (m, f) = (mean(&want, &got), far(&want, &got));
            eprintln!("shadow {shadows}, GPU {gpu_path}: mean {m:.4}/255, far {f:.5}");
            assert!(m <= 0.25 && f <= 0.003, "mean {m}, far {f}");
            if shadows {
                let bare = given(&mut r, ShadowCast::None);
                assert!(far(&bare, &got) > 0.01, "the skin's shadow is on the floor");
            }
        }
    }
}

/// A figure of ten loose parts posed from code is the same parts drawn one
/// by one, each at its joint (issue #179): what a game did before.
#[test]
fn ten_joints_draw_as_ten_separate_parts() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    const FIGURE: ModelId = ModelId(20);
    // Two rings of vertices per joint; the bands between joints are cut.
    let mut whole = chain(10, 20, 12, 3.0, Binding::Rigid, 2);
    let bones = whole.skeleton.take().unwrap();
    let owner = |i: u32| bones.joint_of_vertex[i as usize] as usize;
    let tris: Vec<[u32; 3]> = (whole.indices.as_chunks::<3>().0.iter().copied())
        .filter(|t| t.iter().all(|&i| owner(i) == owner(t[0])))
        .collect();
    whole.indices = tris.as_flattened().to_vec();
    assert_eq!(bones.joints.len(), 10);
    for (j, joint) in bones.joints.iter().enumerate() {
        let mut part = whole.clone();
        part.joint_names.clear();
        part.indices = (tris.iter().filter(|t| owner(t[0]) == j))
            .flatten()
            .copied()
            .collect();
        assert_eq!(part.indices.len(), 12 * 6, "joint {j}'s band");
        // In the joint's own space (its bind only moves).
        let bind = joint.inverse_bind;
        for p in &mut part.positions {
            *p = [0, 1, 2].map(|k| p[k] + bind[k][3]);
        }
        r.upload_mesh(ModelId(21 + j as u32), part.encode().unwrap());
    }
    whole.skeleton = Some(bones);
    r.upload_mesh(FIGURE, whole.encode().unwrap());
    // (Closer than the others: the bands are thin.)
    let near = at(0.0, 0.3, -2.5, 0.4);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        let pose = curled(&r, FIGURE, 0.6);
        begin(&mut r, false);
        let blank = end(&mut r);
        begin(&mut r, false);
        for (j, m) in pose.iter().enumerate() {
            let (model, p) = (ModelId(21 + j as u32), ModelParams::DEFAULT);
            r.draw_model_matrix(model, &near.mul(m), Material::VertexLit, &p);
        }
        let parts = end(&mut r);
        begin(&mut r, false);
        let p = ModelParams {
            anim: r.push_joint_pose(FIGURE, &pose, None),
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(FIGURE, &near, Material::VertexLit, &p);
        let posed = end(&mut r);
        let (m, f) = (mean(&parts, &posed), far(&parts, &posed));
        eprintln!("ten parts, GPU {gpu_path}: mean {m:.4}/255, far {f:.5}");
        assert!(far(&blank, &parts) > 0.01, "the parts are in view");
        assert!(m <= 0.1 && f <= 0.001, "mean {m}, far {f}");
    }
}

/// The view's cull and the shadow follow the pose, not the baked sphere: a
/// model behind the camera whose joints reach into the view draws, one in
/// the view whose joints left it doesn't, and a box the game gives decides.
#[test]
fn the_cull_follows_the_pose() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        let blank = {
            begin(&mut r, false);
            end(&mut r)
        };
        let mut shot = |z: f32, moved: f32, bounds: Option<(Vec3, Vec3)>| {
            begin(&mut r, false);
            let mut pose = joints(&r, WIDE, &sway(0.2));
            for m in &mut pose {
                m.m[2][3] += moved;
            }
            let p = ModelParams {
                anim: r.push_joint_pose(WIDE, &pose, bounds),
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(WIDE, &at(0.0, 0.0, z, 0.0), Material::VertexLit, &p);
            end(&mut r) != blank
        };
        let around = |z: f32| Some((Vec3::new(-2.0, -1.0, z - 1.0), Vec3::new(2.0, 4.0, z + 1.0)));
        assert!(shot(0.0, 0.0, None));
        assert!(shot(-30.0, 30.0, None), "in the view by its joints");
        assert!(!shot(0.0, -30.0, None), "out of it by its joints");
        assert!(shot(-30.0, 30.0, around(30.0)), "a box that holds it");
        assert!(
            !shot(-30.0, 30.0, around(0.0)),
            "a box that doesn't: culled"
        );
    }
}

/// What can't be posed is refused whole: no answer, no entry, no pixel, and
/// the next good pose draws. A degenerate matrix is no error.
#[test]
fn bad_poses_are_refused_and_draw_nothing() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        begin(&mut r, true);
        let blank = end(&mut r);
        begin(&mut r, true);
        let good = joints(&r, WIDE, &sway(0.2));
        let with = |v: f32| {
            let mut p = good.clone();
            p[40].m[1][3] = v;
            p
        };
        let long: Vec<_> = good.iter().chain(&good).copied().collect();
        // Every cell counts, not only where the joint is.
        for (row, col) in (0..12).map(|k| (k / 4, k % 4)) {
            for v in [f32::NAN, f32::NEG_INFINITY] {
                let mut p = good.clone();
                p[7].m[row][col] = v;
                for b in [None, Some((Vec3::ZERO, Vec3::new(1.0, 2.0, 1.0)))] {
                    let anim = r.push_joint_pose(WIDE, &p, b);
                    assert_eq!(anim, None, "{v} in [{row}][{col}]");
                }
            }
        }
        assert_eq!(r.joint_matrices(), 0, "nothing kept");
        let box_of = |v: f32| Some((Vec3::ZERO, Vec3::new(1.0, v, 1.0)));
        let bad: [(ModelId, &[Mat34], _); 10] = [
            (WIDE, &good[..64], None),
            (WIDE, &long[..66], None),
            (WIDE, &long, None),
            (WIDE, &[], None),
            (WIDE, &with(f32::NAN), None),
            (WIDE, &with(f32::INFINITY), None),
            (WIDE, &with(f32::MAX), None),
            (WIDE, &good, box_of(f32::NAN)),
            (FLOOR, &[Mat34::IDENTITY], None),
            (ModelId(999), &good, None),
        ];
        for (k, (model, pose, bounds)) in bad.into_iter().enumerate() {
            assert_eq!(r.push_joint_pose(model, pose, bounds), None, "pose {k}");
        }
        assert!(end(&mut r) == blank);
        // Every joint in one point, and a mirror of the pose: drawn, whole.
        begin(&mut r, true);
        let zero = vec![Mat34 { m: [[0.0; 4]; 3] }; good.len()];
        let mirror: Vec<_> = (good.iter())
            .map(|m| Mat34 {
                m: [m.m[0].map(|v| -v), m.m[1], m.m[2]],
            })
            .collect();
        for (k, pose) in [&zero, &mirror, &good].into_iter().enumerate() {
            let anim = r.push_joint_pose(WIDE, pose, None);
            assert!(anim.is_some(), "pose {k}");
            let p = ModelParams {
                anim,
                shadow: ShadowCast::Mesh,
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(WIDE, &place(k), Material::VertexLit, &p);
        }
        assert!(end(&mut r) != blank);
    }
}

/// An answer is this frame's and its model's: kept for the next frame, or
/// given to another model, it is the rest pose, never another's joints. A
/// model replaced under the same handle is measured again.
#[test]
fn an_answer_is_its_frames_and_its_models() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    begin(&mut r, false);
    let pose = curled(&r, WIDE, 0.0);
    let anim = r.push_joint_pose(WIDE, &pose, None).unwrap();
    assert_eq!(joints(&r, WIDE, &anim), pose);
    let rest = |r: &PcRenderer, m| joints(r, m, &AnimRef::new(ClipId(0), 0.0));
    assert_eq!(joints(&r, NARROW, &anim), rest(&r, NARROW));
    // As many joints, another model.
    const TWIN: ModelId = ModelId(7);
    r.upload_mesh(TWIN, rig(WIDE));
    assert_eq!(joints(&r, TWIN, &anim), rest(&r, TWIN));
    end(&mut r);
    begin(&mut r, false);
    assert_eq!(joints(&r, WIDE, &anim), rest(&r, WIDE), "last frame's");
    end(&mut r);
    // The same handle, now with its skin 30 m from its joints: in the view
    // only by its new boxes.
    begin(&mut r, false);
    let blank = end(&mut r);
    let mut far_skin = chain(65, 90, 12, 3.0, Binding::Four, 2);
    far_skin.budget = Some(SkinBudget::WIDE);
    for p in &mut far_skin.positions {
        p[2] += 30.0;
    }
    r.upload_mesh(WIDE, far_skin.encode().unwrap());
    begin(&mut r, false);
    let pose = rest(&r, WIDE);
    let p = ModelParams {
        anim: r.push_joint_pose(WIDE, &pose, None),
        ..ModelParams::DEFAULT
    };
    let place = at(0.0, 0.0, -30.0, 0.0);
    r.draw_model_matrix(WIDE, &place, Material::VertexLit, &p);
    assert!(end(&mut r) != blank, "the old skin's boxes");
    // The same handle, now the narrow rig: 32 joints, its own boxes.
    r.upload_mesh(WIDE, rig(NARROW));
    begin(&mut r, false);
    assert_eq!(r.push_joint_pose(WIDE, &pose, None), None);
    let narrow = curled(&r, WIDE, 0.0);
    assert!(r.push_joint_pose(WIDE, &narrow, None).is_some());
    end(&mut r);
}

/// Twenty enemies of one model is the usual case: last frame's answer names
/// a slot where another of them sits now. It draws the rest pose, not that
/// one's, whole, instanced and in its shadow, and is reported once; and the
/// table holds one frame's matrices however many went by.
#[test]
fn a_kept_answer_never_draws_anothers_pose() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let rest = AnimRef::new(ClipId(0), 0.0);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        begin(&mut r, true);
        let old = curled(&r, WIDE, 0.0);
        let old = r.push_joint_pose(WIDE, &old, None).unwrap();
        end(&mut r);
        let mut shot = |anim: Option<AnimRef>, instanced: bool| {
            begin(&mut r, true);
            let now = curled(&r, WIDE, 2.0);
            let now = r.push_joint_pose(WIDE, &now, None).unwrap();
            assert_eq!(r.joint_matrices(), 65, "this frame's alone");
            let p = ModelParams {
                anim: Some(anim.unwrap_or(now)),
                shadow: ShadowCast::Mesh,
                ..ModelParams::DEFAULT
            };
            if instanced {
                r.draw_model_instances(WIDE, &[Instance::new(place(1))], &p);
            } else {
                r.draw_model_matrix(WIDE, &place(1), Material::VertexLit, &p);
            }
            (end(&mut r), r.joint_poses_refused())
        };
        for instanced in [false, true] {
            let what = format!("instanced {instanced}, GPU {gpu_path}");
            let (posed, before) = shot(None, instanced);
            let (still, _) = shot(Some(rest), instanced);
            assert_eq!(before, (!gpu_path || instanced) as usize, "{what}");
            let (kept, said) = shot(Some(old), instanced);
            assert!(kept == still, "{what}: not the rest pose");
            assert!(far(&kept, &posed) > 0.01, "{what}: the other's pose");
            assert_eq!(said, 1, "{what}: said once");
        }
    }
}

/// Every kind of shadow falls from the pose: joints moved 1.2 m cast what
/// the same joints cast from a matrix moved 1.2 m, on the map, planar (a
/// player's `Off`) and as a blob, on both paths.
#[test]
fn every_shadow_follows_the_pose() {
    use trino_core::quality::{QualitySettings, ShadowSetting};
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for (level, map) in [(ShadowSetting::High, true), (ShadowSetting::Off, false)] {
        r.apply_quality(&QualitySettings {
            shadows: level,
            ..QualitySettings::HIGH
        });
        r.set_internal_size(480, 270);
        for cast in [ShadowCast::Mesh, ShadowCast::Blob { radius: 0.5 }] {
            for gpu_path in [true, false] {
                r.set_hw_tnl(gpu_path);
                let mut shot = |by_joints: bool, shadow: ShadowCast| {
                    begin(&mut r, true);
                    let mut pose = joints(&r, WIDE, &sway(0.3));
                    if by_joints {
                        for m in &mut pose {
                            m.m[0][3] += 1.2;
                        }
                    }
                    let p = ModelParams {
                        anim: r.push_joint_pose(WIDE, &pose, None),
                        shadow,
                        ..ModelParams::DEFAULT
                    };
                    let x = if by_joints { -0.6 } else { 0.6 };
                    r.draw_model_matrix(WIDE, &at(x, 0.0, 0.0, 0.0), Material::VertexLit, &p);
                    (end(&mut r), r.stats().shadows)
                };
                let what = format!("map {map}, {cast:?}, GPU {gpu_path}");
                let ((want, _), (got, s)) = (shot(false, cast), shot(true, cast));
                let (bare, _) = shot(true, ShadowCast::None);
                let kinds = (s.mapped > 0, s.planar > 0, s.blobs > 0);
                let mesh = cast == ShadowCast::Mesh;
                assert_eq!(kinds, (map && mesh, !map && mesh, !mesh), "{what}");
                assert!(far(&bare, &got) > 0.001, "{what}: no shadow");
                let (m, f) = (mean(&want, &got), far(&want, &got));
                assert!(m <= 0.05 && f <= 0.0005, "{what}: mean {m}, far {f}");
            }
        }
    }
}

/// The high-contrast ring is the body's, in its pose: from a clip and from
/// the same joints the same picture, and around joints 1.5 m from where the
/// model rests no ring is left standing there.
#[test]
fn the_outline_follows_the_pose() {
    use trino_core::access::{Outline, draw_outlined};
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let yellow = Color::rgb(255, 230, 0);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 1.5, -6.0),
        target: Vec3::new(0.0, 1.5, 0.0),
        fov_y: 1.0,
        ..Camera3::DEFAULT
    };
    // (No floor: it would hide the ring under the feet.)
    let shot =
        |r: &mut PcRenderer, anim: fn(&mut PcRenderer, f32) -> AnimRef, x: f32, ringed: bool| {
            r.begin_frame(Color::BLACK);
            r.set_camera(&camera);
            r.set_light(&DEFAULT_LIGHT);
            let p = ModelParams {
                anim: Some(anim(r, x)),
                shading: Shading::Unlit,
                tint: Color::rgb(0, 0, 255),
                ..ModelParams::DEFAULT
            };
            let ring = Outline::new(yellow, Vec3::new(x, 1.5, 0.0), 1.7);
            draw_outlined(
                r,
                &camera,
                WIDE,
                &Transform3::default(),
                Material::VertexLit,
                &p,
                ringed.then_some(&ring),
            );
            end(r)
        };
    let clip = |_: &mut PcRenderer, _: f32| sway(0.35);
    let given = |r: &mut PcRenderer, x: f32| {
        let mut pose = joints(r, WIDE, &sway(0.35));
        for m in &mut pose {
            m.m[0][3] += x;
        }
        r.push_joint_pose(WIDE, &pose, None).unwrap()
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        assert!(shot(&mut r, clip, 0.0, true) == shot(&mut r, given, 0.0, true));
        for x in [0.0, 1.5] {
            let plain = shot(&mut r, given, x, false);
            let ringed = shot(&mut r, given, x, true);
            let body = |px: usize| plain[px * 4 + 2] > 20;
            let ring: Vec<usize> = (0..480 * 270)
                .filter(|&px| ringed[px * 4] > 200 && ringed[px * 4 + 2] < 60 && !body(px))
                .collect();
            assert!(ring.len() > 200, "x {x}: {} pixels of ring", ring.len());
            // A ring: each of its pixels a few from the body.
            let (w, h) = (480i32, 270i32);
            let loose = ring.iter().filter(|&&px| {
                let (cx, cy) = (px as i32 % w, px as i32 / w);
                !(-7..=7).any(|dy| {
                    (-7..=7).any(|dx| {
                        let (x, y) = (cx + dx, cy + dy);
                        (0..w).contains(&x) && (0..h).contains(&y) && body((y * w + x) as usize)
                    })
                })
            });
            assert_eq!(
                loose.count(),
                0,
                "x {x}, GPU {gpu_path}: a ring off the body"
            );
        }
    }
}

/// The N64 takes no such pose, nor does its profile; the 3DS and its do
/// (ADR 0114), and draw what the clip draws.
#[test]
fn of_the_console_profiles_only_the_3ds_takes_a_joint_pose() {
    let _gpu = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        r.upload_mesh(RIGID, rig(RIGID));
        r.begin_frame(Color::BLACK);
        let pose = joints(&r, RIGID, &sway(0.0));
        let given = r.push_joint_pose(RIGID, &pose, None);
        assert_eq!(given.is_some(), profile == SimProfile::N3ds, "{profile:?}");
        if let Some(a) = given {
            let mut back = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
            let n = r.pose_joints(RIGID, &a, &mut back);
            assert_eq!(back[..n], pose[..]);
        }
        r.end_frame();
    }
}
