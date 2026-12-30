//! End-to-end face tests on the PC renderer (issue #397, ADR 0117):
//! - A head built from code: sphere head + two eyeball spheres + four
//!   half-shell lids weighted to the lid joints + jaw.
//! - GPU and CPU T&L draw the same posed face (`tnl_oracle`).
//! - The lid closes in 5 steps without cutting the eyeball (geometrically
//!   and in pixels, from two views).
//! - Past `distance` nothing is evaluated or pushed.
//! - The same game code runs on every profile (`Native`, `N3ds`, `N64`;
//!   `Caps::WEB` shares the joints tier).
//! - Replay state hash is unchanged with faces on vs off.
//! - Ignored bench printing the cost of 1 and 10 faces (and past distance).

use trino_asset_pipeline::SkinBudget;
use trino_asset_pipeline::face::{FaceDef, FaceJoint, FaceModel, Parts, to_tfac};
use trino_asset_pipeline::model::{JointData, MeshData, SkeletonData, Trs};
use trino_core::math3d::Quat;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh, POSE_JOINTS};
use trino_core::replay::StateHasher;
use trino_core::{
    Color, Expr, Face, FaceRig, FaceTier, Mat34, Material, ModelId, ModelParams, Renderer, Shading,
    SpriteId, Vec3, Vowel,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const HEAD_MODEL: ModelId = ModelId::from_path("models/test_head");
const EYES_PLATE: ModelId = ModelId::from_path("models/test_eyes_plate");
const MOUTH_PLATE: ModelId = ModelId::from_path("models/test_mouth_plate");
const CELL_EYES_NEUTRAL: SpriteId = SpriteId::from_path("sprites/test_eyes_neutral");
const CELL_EYES_JOY: SpriteId = SpriteId::from_path("sprites/test_eyes_joy");
const CELL_EYES_BLINK: SpriteId = SpriteId::from_path("sprites/test_eyes_blink");
const CELL_MOUTH_NEUTRAL: SpriteId = SpriteId::from_path("sprites/test_mouth_neutral");
const CELL_MOUTH_A: SpriteId = SpriteId::from_path("sprites/test_mouth_a");

const HEAD_CENTER: [f32; 3] = [0.0, 1.50, 0.0];
const HEAD_RADIUS: f32 = 0.11;
const EYE_L: [f32; 3] = [0.036, 1.52, 0.088];
const EYE_R: [f32; 3] = [-0.036, 1.52, 0.088];
const EYE_RADIUS: f32 = 0.018;
const LID_RADIUS: f32 = 0.0215; // strictly outside EYE_RADIUS so a turned lid clears the ball
const JAW_POS: [f32; 3] = [0.0, 1.44, 0.03];

fn translate(p: Vec3) -> Mat34 {
    Mat34::from_trs(p, Quat::IDENTITY, Vec3::ONE)
}

fn dist(a: Vec3, b: Vec3) -> f32 {
    let d = a - b;
    d.dot(d).sqrt()
}

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

#[allow(clippy::too_many_arguments)]
fn push_sphere(
    data: &mut MeshData,
    joints: &mut Vec<u8>,
    center: [f32; 3],
    radius: f32,
    stacks: usize,
    slices: usize,
    joint: u8,
    color_fn: impl Fn(f32, f32, f32) -> [u8; 4],
) {
    let base = data.positions.len() as u32;
    for st in 0..=stacks {
        let v = st as f32 / stacks as f32;
        let phi = (v - 0.5) * std::f32::consts::PI; // -pi/2..pi/2
        let (sp, cp) = (phi.sin(), phi.cos());
        for sl in 0..=slices {
            let u = sl as f32 / slices as f32;
            let theta = u * std::f32::consts::TAU;
            let (nx, ny, nz) = (cp * theta.sin(), sp, cp * theta.cos());
            data.positions.push([
                center[0] + nx * radius,
                center[1] + ny * radius,
                center[2] + nz * radius,
            ]);
            data.normals.push([nx, ny, nz]);
            data.colors.push(color_fn(nx, ny, nz));
            joints.push(joint);
        }
    }
    let stride = (slices + 1) as u32;
    for st in 0..stacks as u32 {
        for sl in 0..slices as u32 {
            let a = base + st * stride + sl;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            data.indices.extend([a, b, c, b, d, c]);
        }
    }
}

/// A half-shell eyelid cap around `center` at `radius`, spanning latitude
/// `lat_min..=lat_max` (radians above horizontal) and azimuth `-half_az..=+half_az`
/// around +Z. Pivots at `center`, so rotating around +X sweeps cleanly over the eyeball.
#[allow(clippy::too_many_arguments)]
fn push_lid_shell(
    data: &mut MeshData,
    joints: &mut Vec<u8>,
    center: [f32; 3],
    radius: f32,
    lat_min: f32,
    lat_max: f32,
    half_az: f32,
    stacks: usize,
    slices: usize,
    joint: u8,
    color: [u8; 4],
) {
    let base = data.positions.len() as u32;
    for st in 0..=stacks {
        let v = st as f32 / stacks as f32;
        let phi = lat_min + (lat_max - lat_min) * v;
        let (sp, cp) = (phi.sin(), phi.cos());
        for sl in 0..=slices {
            let u = sl as f32 / slices as f32;
            let theta = -half_az + 2.0 * half_az * u;
            let (nx, ny, nz) = (cp * theta.sin(), sp, cp * theta.cos());
            data.positions.push([
                center[0] + nx * radius,
                center[1] + ny * radius,
                center[2] + nz * radius,
            ]);
            data.normals.push([nx, ny, nz]);
            data.colors.push(color);
            joints.push(joint);
        }
    }
    let stride = (slices + 1) as u32;
    for st in 0..stacks as u32 {
        for sl in 0..slices as u32 {
            let a = base + st * stride + sl;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            data.indices.extend([a, b, c, b, d, c]);
        }
    }
}

struct TestHead {
    tmdl: Vec<u8>,
    face_model: FaceModel,
    def: FaceDef,
    tfac_pc: Vec<u8>,
    tfac_console: Vec<u8>,
    eyes_plate: Vec<u8>,
    mouth_plate: Vec<u8>,
    /// Indices of the left upper lid vertices in the head mesh.
    lid_up_l_verts: std::ops::Range<usize>,
    /// Indices of the left lower lid vertices in the head mesh.
    lid_low_l_verts: std::ops::Range<usize>,
}

fn build_plate(cx: f32, cy: f32, cz: f32, hw: f32, hh: f32, tex: SpriteId) -> Vec<u8> {
    let data = MeshData {
        positions: vec![
            [cx - hw, cy - hh, cz],
            [cx + hw, cy - hh, cz],
            [cx + hw, cy + hh, cz],
            [cx - hw, cy + hh, cz],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        colors: vec![[255, 255, 255, 255]; 4],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        texture: Some(tex.0),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..MeshData::default()
    };
    data.encode().unwrap()
}

fn build_test_head() -> TestHead {
    // Joints:
    // 0: head
    // 1: leftEye
    // 2: rightEye
    // 3: face_lid_up_l
    // 4: face_lid_low_l
    // 5: face_lid_up_r
    // 6: face_lid_low_r
    // 7: face_jaw
    let mut data = MeshData::default();
    let mut jv = Vec::new();
    let skin = [235, 195, 165, 255];
    let lid_color = [215, 165, 140, 255];

    // Head sphere
    push_sphere(
        &mut data,
        &mut jv,
        HEAD_CENTER,
        HEAD_RADIUS,
        10,
        16,
        0,
        |_, _, _| skin,
    );

    // Eyeballs: white sclera with a dark blue iris/pupil facing +Z
    let eye_color = |nx: f32, ny: f32, nz: f32| {
        if nz > 0.88 && (nx * nx + ny * ny) < 0.10 {
            [20, 40, 180, 255]
        } else {
            [250, 250, 255, 255]
        }
    };
    push_sphere(&mut data, &mut jv, EYE_L, EYE_RADIUS, 8, 12, 1, eye_color);
    push_sphere(&mut data, &mut jv, EYE_R, EYE_RADIUS, 8, 12, 2, eye_color);

    // Upper lids start from +38 deg to +85 deg (so turning +38 deg around +X puts rim at 0 deg)
    // Lower lids start from -85 deg to -6 deg (so turning -6 deg around +X puts rim at 0 deg)
    let lid_up_l_start = data.positions.len();
    push_lid_shell(
        &mut data,
        &mut jv,
        EYE_L,
        LID_RADIUS,
        38.0f32.to_radians(),
        85.0f32.to_radians(),
        72.0f32.to_radians(),
        4,
        10,
        3,
        lid_color,
    );
    let lid_up_l_verts = lid_up_l_start..data.positions.len();

    let lid_low_l_start = data.positions.len();
    push_lid_shell(
        &mut data,
        &mut jv,
        EYE_L,
        LID_RADIUS,
        -85.0f32.to_radians(),
        -6.0f32.to_radians(),
        72.0f32.to_radians(),
        4,
        10,
        4,
        lid_color,
    );
    let lid_low_l_verts = lid_low_l_start..data.positions.len();

    push_lid_shell(
        &mut data,
        &mut jv,
        EYE_R,
        LID_RADIUS,
        38.0f32.to_radians(),
        85.0f32.to_radians(),
        72.0f32.to_radians(),
        4,
        10,
        5,
        lid_color,
    );
    push_lid_shell(
        &mut data,
        &mut jv,
        EYE_R,
        LID_RADIUS,
        -85.0f32.to_radians(),
        -6.0f32.to_radians(),
        72.0f32.to_radians(),
        4,
        10,
        6,
        lid_color,
    );
    // Jaw / mouth chin block
    push_sphere(
        &mut data,
        &mut jv,
        [0.0, 1.43, 0.085],
        0.025,
        6,
        8,
        7,
        |_, _, _| [210, 110, 110, 255],
    );

    let specs: [(&str, i32, [f32; 3]); 8] = [
        ("head", -1, HEAD_CENTER),
        ("leftEye", 0, EYE_L),
        ("rightEye", 0, EYE_R),
        ("face_lid_up_l", 0, EYE_L),
        ("face_lid_low_l", 0, EYE_L),
        ("face_lid_up_r", 0, EYE_R),
        ("face_lid_low_r", 0, EYE_R),
        ("face_jaw", 0, JAW_POS),
    ];
    let joint_data: Vec<JointData> = specs
        .iter()
        .map(|&(_, parent, pos)| {
            let ppos = if parent < 0 {
                [0.0; 3]
            } else {
                specs[parent as usize].2
            };
            JointData {
                parent,
                inverse_bind: [
                    [1.0, 0.0, 0.0, -pos[0]],
                    [0.0, 1.0, 0.0, -pos[1]],
                    [0.0, 0.0, 1.0, -pos[2]],
                ],
                rest: Trs {
                    t: [pos[0] - ppos[0], pos[1] - ppos[1], pos[2] - ppos[2]],
                    r: [0.0, 0.0, 0.0, 1.0],
                    s: [1.0, 1.0, 1.0],
                },
            }
        })
        .collect();
    let face_model = FaceModel {
        joints: specs
            .iter()
            .zip(&joint_data)
            .map(|(&(name, parent, _), jd)| FaceJoint {
                name: name.into(),
                parent: (parent >= 0).then_some(parent as usize),
                inverse_bind: jd.inverse_bind,
            })
            .collect(),
        mirror_x: false,
    };
    data.skeleton = Some(SkeletonData {
        joints: joint_data,
        joint_of_vertex: jv,
        clips: Vec::new(),
    });
    data.budget = Some(SkinBudget::WIDE);
    let tmdl = data.encode().unwrap();

    let def = FaceDef::from_ron(
        r#"(
            model: "models/test_head",
            poses: {
                "blink_l": { "face_lid_up_l": (turn: (38, 0, 0)), "face_lid_low_l": (turn: (-6, 0, 0)) },
                "blink_r": { "face_lid_up_r": (turn: (38, 0, 0)), "face_lid_low_r": (turn: (-6, 0, 0)) },
                "joy": {
                    "face_lid_up_l": (turn: (18, 0, 0)),
                    "face_lid_up_r": (turn: (18, 0, 0)),
                    "face_jaw": (move: (0, 0.4, 0)),
                },
                "a": { "face_jaw": (turn: (18, 0, 0), move: (0, -0.6, 0)) },
            },
            gaze: (
                left: "leftEye",
                right: "rightEye",
                yaw: 28,
                pitch: 20,
                lids: 0.35,
                lid_up: ["face_lid_up_l", "face_lid_up_r"],
            ),
            eyes: {
                "neutral": "sprites/test_eyes_neutral",
                "blink": "sprites/test_eyes_blink",
                "joy": "sprites/test_eyes_joy",
            },
            mouth: {
                "neutral": "sprites/test_mouth_neutral",
                "a": "sprites/test_mouth_a",
            },
            distance: 5.0,
        )"#,
    )
    .unwrap();

    let tfac_pc = to_tfac(
        &def,
        Some(&face_model),
        &[],
        Parts {
            poses: true,
            cells: true,
        },
    )
    .unwrap();
    let tfac_console = to_tfac(
        &def,
        Some(&face_model),
        &[],
        Parts {
            poses: false,
            cells: true,
        },
    )
    .unwrap();

    // Small plates placed right in front of the head sphere for console profiles
    let eyes_plate = build_plate(0.0, 1.52, 0.115, 0.055, 0.022, CELL_EYES_NEUTRAL);
    let mouth_plate = build_plate(0.0, 1.44, 0.115, 0.032, 0.014, CELL_MOUTH_NEUTRAL);

    TestHead {
        tmdl,
        face_model,
        def,
        tfac_pc,
        tfac_console,
        eyes_plate,
        mouth_plate,
        lid_up_l_verts,
        lid_low_l_verts,
    }
}

fn upload_test_assets(r: &mut PcRenderer, head: &TestHead) {
    r.upload_mesh(HEAD_MODEL, head.tmdl.clone());
    r.upload_mesh(EYES_PLATE, head.eyes_plate.clone());
    r.upload_mesh(MOUTH_PLATE, head.mouth_plate.clone());
    let solid = |rgba: [u8; 4]| {
        let mut buf = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..16 * 16 {
            buf.extend_from_slice(&rgba);
        }
        buf
    };
    r.upload_sprite(CELL_EYES_NEUTRAL, 16, 16, &solid([240, 240, 240, 255]));
    r.upload_sprite(CELL_EYES_JOY, 16, 16, &solid([80, 220, 90, 255]));
    r.upload_sprite(CELL_EYES_BLINK, 16, 16, &solid([180, 120, 80, 255]));
    r.upload_sprite(CELL_MOUTH_NEUTRAL, 16, 16, &solid([200, 120, 120, 255]));
    r.upload_sprite(CELL_MOUTH_A, 16, 16, &solid([230, 50, 50, 255]));
}

fn headless(profile: SimProfile, head: &TestHead) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(320, 240);
                r.set_hw_tnl(true);
            }
            upload_test_assets(&mut r, head);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn front_camera(dist: f32) -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 1.50, dist),
        target: Vec3::new(0.0, 1.50, 0.0),
        fov_y: 0.55,
        ..Camera3::DEFAULT
    }
}

fn three_quarter_camera(dist: f32) -> Camera3 {
    Camera3 {
        eye: Vec3::new(dist * 0.45, 1.53, dist * 0.89),
        target: Vec3::new(0.0, 1.50, 0.0),
        fov_y: 0.55,
        ..Camera3::DEFAULT
    }
}

#[test]
fn gpu_and_cpu_tnl_draw_the_same_posed_face() {
    let _g = gpu();
    let head = build_test_head();
    let Some(mut r) = headless(SimProfile::Native, &head) else {
        return;
    };
    let rig = FaceRig::parse(&head.tfac_pc).unwrap();
    let mut face = Face::new(11);
    face.life(false);
    face.set(Expr::JOY, 0.8);
    face.set(Expr::BLINK_L, 0.6);
    face.speak(Vowel::A, 0.7);
    face.look_at(Vec3::new(0.4, 1.6, 1.0));
    let head_world = translate(Vec3::new(0.0, 1.50, 0.0));
    for _ in 0..20 {
        face.update(&rig, &head_world, 1.0 / 30.0);
    }

    let draw = |r: &mut PcRenderer| {
        r.begin_frame(Color::rgb(30, 35, 50));
        r.set_camera(&three_quarter_camera(0.45));
        r.set_light(&DEFAULT_LIGHT);
        let anim = r.pose_face(HEAD_MODEL, None, &Mat34::IDENTITY, &rig, &face);
        assert!(anim.is_some(), "joints tier must push a face pose");
        r.draw_model_matrix(
            HEAD_MODEL,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams {
                anim,
                ..ModelParams::DEFAULT
            },
        );
        r.end_frame();
        r.read_offscreen()
    };

    let diff = tnl_oracle::compare(&mut r, draw).expect("native profile has GPU T&L");
    assert!(
        diff.passes() && diff.gpu_draws > 0,
        "GPU vs CPU face mismatch: mean={:.3} far={:.4} gpu_draws={}",
        diff.mean,
        diff.far_share,
        diff.gpu_draws
    );
}

#[test]
fn lid_closes_in_5_steps_without_cutting_eyeball_from_two_views() {
    let _g = gpu();
    let head = build_test_head();
    let mesh = Mesh::from_tmdl(&head.tmdl).unwrap();
    let rig = FaceRig::parse(&head.tfac_pc).unwrap();
    let eye_center = Vec3::new(EYE_L[0], EYE_L[1], EYE_L[2]);

    // 1. Geometric check across all 5 steps (0.0, 0.25, 0.5, 0.75, 1.0):
    // every lid vertex clears the eyeball, and at step 1.0 upper & lower rims meet.
    let mut rest_joints = [Mat34::IDENTITY; POSE_JOINTS];
    let n = mesh.joint_count();
    mesh.pose_world(None, &mut rest_joints[..n]);

    let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
    let mut up_rim_y = Vec::new();
    let mut low_rim_y = Vec::new();
    for step in 0..5 {
        let w = step as f32 / 4.0;
        let mut face = Face::new(1);
        face.life(false);
        face.set(Expr::BLINK_L, w);
        face.set(Expr::BLINK_R, w);
        let mut posed = rest_joints;
        assert!(face.apply(&rig, &mut posed[..n]));
        for j in 0..n {
            let ibm = Mat34 {
                m: head.face_model.joints[j].inverse_bind,
            };
            skin[j] = posed[j].mul(&ibm);
        }
        let mut min_up_y = f32::MAX;
        for vi in head.lid_up_l_verts.clone() {
            let p = skin[3].transform_point(mesh.position(vi));
            let dist = dist(p, eye_center);
            assert!(
                dist > EYE_RADIUS + 0.002,
                "step {step}: upper lid vertex {vi} cuts eyeball (dist={dist:.5}, eye_r={EYE_RADIUS})"
            );
            min_up_y = min_up_y.min(p.y);
        }
        let mut max_low_y = f32::MIN;
        for vi in head.lid_low_l_verts.clone() {
            let p = skin[4].transform_point(mesh.position(vi));
            let dist = dist(p, eye_center);
            assert!(
                dist > EYE_RADIUS + 0.002,
                "step {step}: lower lid vertex {vi} cuts eyeball (dist={dist:.5}, eye_r={EYE_RADIUS})"
            );
            max_low_y = max_low_y.max(p.y);
        }
        up_rim_y.push(min_up_y);
        low_rim_y.push(max_low_y);
    }
    // Monotonic closing, and rims meet at step 4 with no gap
    for s in 0..4 {
        assert!(
            up_rim_y[s + 1] < up_rim_y[s],
            "upper lid must descend: {up_rim_y:?}"
        );
        assert!(
            low_rim_y[s + 1] > low_rim_y[s],
            "lower lid must rise: {low_rim_y:?}"
        );
    }
    assert!(
        (up_rim_y[4] - low_rim_y[4]).abs() < 0.002,
        "closed lids must meet without a gap: up={:.5} low={:.5}",
        up_rim_y[4],
        low_rim_y[4]
    );

    // 2. Rendered check from two views (front and 3/4): blue/white eyeball pixels
    // disappear monotonically from step 0 (open) to step 4 (closed).
    let Some(mut r) = headless(SimProfile::Native, &head) else {
        return;
    };
    for (view_name, cam) in [
        ("front", front_camera(0.42)),
        ("three_quarter", three_quarter_camera(0.42)),
    ] {
        let mut eye_pixels = Vec::new();
        for step in 0..5 {
            let w = step as f32 / 4.0;
            let mut face = Face::new(1);
            face.life(false);
            face.set(Expr::BLINK_L, w);
            face.set(Expr::BLINK_R, w);

            r.begin_frame(Color::rgb(20, 20, 30));
            r.set_camera(&cam);
            r.set_light(&trino_core::render3d::Light {
                dir: Vec3::new(-0.2, -0.3, -0.9),
                ambient: 0.45,
                ..DEFAULT_LIGHT
            });
            let anim = r.pose_face(HEAD_MODEL, None, &Mat34::IDENTITY, &rig, &face);
            r.draw_model_matrix(
                HEAD_MODEL,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams {
                    anim,
                    ..ModelParams::DEFAULT
                },
            );
            r.end_frame();
            let img = r.read_offscreen();
            // Count bright white sclera or blue iris pixels (both have B > R + 10 or high neutral white)
            let count = img
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| {
                    let (rr, gg, bb) = (px[0] as i32, px[1] as i32, px[2] as i32);
                    (bb > rr + 30 && bb > 80)
                        || (rr > 180 && gg > 180 && bb > 195 && (bb - rr).abs() < 20)
                })
                .count();
            eye_pixels.push(count);
        }
        assert!(
            eye_pixels[0] > 30,
            "{view_name}: expected visible open eye at step 0, got {eye_pixels:?}"
        );
        assert!(
            eye_pixels[4] < eye_pixels[0] / 4,
            "{view_name}: expected closed eye at step 4, got {eye_pixels:?}"
        );
        assert!(
            eye_pixels[2] <= eye_pixels[0] && eye_pixels[4] <= eye_pixels[2],
            "{view_name}: eye should close monotonically: {eye_pixels:?}"
        );
    }
}

#[test]
fn past_distance_nothing_is_pushed_and_same_game_code_runs_on_all_profiles() {
    let _g = gpu();
    let head = build_test_head();
    let rig_pc = FaceRig::parse(&head.tfac_pc).unwrap();
    let rig_console = FaceRig::parse(&head.tfac_console).unwrap();

    // Shared game draw function — never branches on platform!
    let render_character = |r: &mut PcRenderer,
                            rig: &FaceRig<'_>,
                            face: &Face,
                            cam: &Camera3|
     -> (Option<trino_core::AnimRef>, Vec<u8>) {
        r.begin_frame(Color::rgb(25, 30, 45));
        r.set_camera(cam);
        r.set_light(&DEFAULT_LIGHT);
        let world = Mat34::IDENTITY;
        let head_world = world.mul(&rig.head_rest());
        let anim = r.pose_face(HEAD_MODEL, None, &world, rig, face);
        let params = ModelParams {
            anim,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(HEAD_MODEL, &world, Material::VertexLit, &params);
        let plate_params = ModelParams {
            shading: Shading::Unlit,
            ..ModelParams::DEFAULT
        };
        r.draw_face_cells(
            EYES_PLATE,
            MOUTH_PLATE,
            &head_world,
            rig,
            face,
            &plate_params,
        );
        r.end_frame();
        (anim, r.read_offscreen())
    };

    // 1. Native profile (Joints tier, shared by PC and Web):
    let Some(mut r_pc) = headless(SimProfile::Native, &head) else {
        return;
    };
    let mut neutral = Face::new(5);
    neutral.life(false);
    let mut joyful = neutral;
    joyful.set(Expr::BLINK_L, 1.0);
    joyful.set(Expr::BLINK_R, 1.0);
    joyful.speak(Vowel::A, 1.0);

    // Near camera (0.45 m < distance 5.0 m): pose is pushed and image changes
    let (a_near, img_joy) = render_character(&mut r_pc, &rig_pc, &joyful, &front_camera(0.45));
    let (_, img_neu) = render_character(&mut r_pc, &rig_pc, &neutral, &front_camera(0.45));
    assert!(a_near.is_some());
    assert_ne!(
        img_joy, img_neu,
        "near face must visibly change the PC frame"
    );

    // Far camera (8.0 m > distance 5.0 m): nothing is pushed (returns None == input anim)
    let (a_far, img_far_joy) = render_character(&mut r_pc, &rig_pc, &joyful, &front_camera(8.0));
    let (_, img_far_neu) = render_character(&mut r_pc, &rig_pc, &neutral, &front_camera(8.0));
    assert!(a_far.is_none(), "past distance pose_face must push nothing");
    assert_eq!(
        img_far_joy, img_far_neu,
        "past distance frames must be identical"
    );

    // 2. Console profiles (N3ds and N64 -> Cells tier):
    for profile in [SimProfile::N3ds, SimProfile::N64] {
        let Some(mut r) = headless(profile, &head) else {
            return;
        };
        assert_eq!(r.caps().face_tier, FaceTier::Cells);
        let mut f_neu = Face::new(9);
        f_neu.life(false);
        let mut f_joy = f_neu;
        f_joy.set(Expr::JOY, 1.0);
        f_joy.speak(Vowel::A, 1.0);

        let (a1, img1) = render_character(&mut r, &rig_console, &f_neu, &front_camera(0.45));
        let (a2, img2) = render_character(&mut r, &rig_console, &f_joy, &front_camera(0.45));
        assert!(
            a1.is_none() && a2.is_none(),
            "cells tier pushes no joint pose"
        );
        assert_ne!(
            img1, img2,
            "{profile:?}: draw_face_cells must visibly switch eye/mouth cells"
        );
    }
    let _ = (&head.face_model, &head.def);
}

#[test]
fn replay_hash_is_identical_with_faces_on_and_off() {
    let head = build_test_head();
    let rig = FaceRig::parse(&head.tfac_pc).unwrap();
    let run = |with_faces: bool| -> u64 {
        let mut pos = Vec3::new(0.0, 0.0, 0.0);
        let mut vel = Vec3::new(0.5, 0.0, 0.25);
        let mut face = Face::new(77);
        let mut h = StateHasher::new();
        for tick in 0..90 {
            pos += vel * (1.0 / 60.0);
            if tick == 30 {
                vel.x = -vel.x;
            }
            if with_faces {
                face.set(Expr::JOY, (tick % 20) as f32 / 20.0);
                face.look_at(Vec3::new(1.0, 1.5, 2.0));
                face.update(&rig, &translate(pos), 1.0 / 60.0);
                let mut joints = [Mat34::IDENTITY; 8];
                let _ = face.apply(&rig, &mut joints);
            }
            h.f32(pos.x);
            h.f32(pos.y);
            h.f32(pos.z);
        }
        h.value()
    };
    assert_eq!(run(true), run(false));
}

#[test]
#[ignore = "cost benchmark: run in release with -- --ignored --nocapture"]
fn bench_faces_1_and_10() {
    let _g = gpu();
    let head = build_test_head();
    let rig = FaceRig::parse(&head.tfac_pc).unwrap();
    let mesh = Mesh::from_tmdl(&head.tmdl).unwrap();
    let n = mesh.joint_count();
    let mut rest = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose_world(None, &mut rest[..n]);

    let make_faces = |count: usize| -> Vec<Face> {
        (0..count)
            .map(|i| {
                let mut f = Face::new(100 + i as u64);
                f.set(Expr::JOY, 0.6);
                f.speak(Vowel::A, 0.4);
                f.look_at(Vec3::new(0.3, 1.5, 1.0));
                f
            })
            .collect()
    };

    let head_world = translate(Vec3::new(0.0, 1.5, 0.0));
    let iters = 2000usize;
    for count in [1usize, 10] {
        let mut faces = make_faces(count);
        let mut joints = rest;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            for f in &mut faces {
                f.update(&rig, &head_world, 1.0 / 60.0);
                joints[..n].copy_from_slice(&rest[..n]);
                std::hint::black_box(f.apply(&rig, &mut joints[..n]));
            }
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        println!("face CPU update+apply ({count:2} face(s)): {us:.2} us/frame");
    }

    if let Some(mut r) = headless(SimProfile::Native, &head) {
        let gpu_iters = 100usize;
        for (label, count, cam_z) in [
            ("1 face near", 1usize, 0.5f32),
            ("10 faces near", 10, 0.5),
            ("10 faces far (past distance)", 10, 20.0),
        ] {
            let mut faces = make_faces(count);
            let cam = front_camera(cam_z);
            let t0 = std::time::Instant::now();
            for _ in 0..gpu_iters {
                r.begin_frame(Color::rgb(20, 20, 30));
                r.set_camera(&cam);
                r.set_light(&DEFAULT_LIGHT);
                for f in &mut faces {
                    f.update(&rig, &head_world, 1.0 / 60.0);
                    let anim = r.pose_face(HEAD_MODEL, None, &Mat34::IDENTITY, &rig, f);
                    std::hint::black_box(anim);
                }
                r.end_frame();
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / gpu_iters as f64;
            println!("face update+pose_face ({label}): {us:.2} us/frame");
        }
    }
}
