//! Integration tests for helper joints (TMDL `HLPR`, issue #396, ADR 0114).

use trino_core::anim::helpers::{BEND_FLAG_SCALE, KIND_BEND, KIND_TWIST, TwistAxis};
use trino_core::anim::{AnimPose, IkPose, JointMask, LayerMode, PoseLayer, SampleRole};
use trino_core::math::Vec3;
use trino_core::math3d::{Mat34, Quat};
use trino_core::render::{AnimRef, ClipId};
use trino_core::render3d::{Mesh, MeshError, POSE_JOINTS, TMDL_MAGIC};

fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_trs(out: &mut Vec<u8>, t: [f32; 3], q: Quat, s: [f32; 3]) {
    for v in t {
        put_f32(out, v);
    }
    for v in [q.x, q.y, q.z, q.w] {
        put_f32(out, v);
    }
    for v in s {
        put_f32(out, v);
    }
}

fn section(blob: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    blob.extend_from_slice(tag);
    put_u32(blob, body.len() as u32);
    blob.extend_from_slice(body);
}

struct JointSpec {
    parent: i32,
    rest_t: [f32; 3],
    rest_q: Quat,
    rest_s: [f32; 3],
}

impl JointSpec {
    fn at(parent: i32, t: [f32; 3]) -> Self {
        JointSpec {
            parent,
            rest_t: t,
            rest_q: Quat::IDENTITY,
            rest_s: [1.0, 1.0, 1.0],
        }
    }
}

type TrsSample = ([f32; 3], Quat, [f32; 3]);

struct ClipSpec {
    name: &'static str,
    fps: f32,
    frames: Vec<Vec<TrsSample>>,
}

/// Build a TMDL blob with vertices, `SKEL`, optional `SKW2`, `ANIM`, `IKCH`, `HLPR`.
#[allow(clippy::too_many_arguments)]
fn build_tmdl(
    positions: &[[f32; 3]],
    indices: &[u16],
    joint_of_vertex: &[u8],
    skw2: Option<&[[u8; 2]]>,
    joints: &[JointSpec],
    clips: &[ClipSpec],
    ik: Option<&[u8]>,
    hlpr: Option<&[u8]>,
) -> Vec<u8> {
    let v = positions.len();
    let i = indices.len();
    let mut blob = Vec::new();
    blob.extend_from_slice(TMDL_MAGIC);
    put_u32(&mut blob, v as u32);
    put_u32(&mut blob, i as u32);
    for p in positions {
        for c in p {
            put_f32(&mut blob, *c);
        }
    }
    for _ in 0..v {
        put_f32(&mut blob, 0.0);
        put_f32(&mut blob, 1.0);
        put_f32(&mut blob, 0.0);
    }
    for _ in 0..v {
        blob.extend_from_slice(&[200, 200, 200, 255]);
    }
    for idx in indices {
        blob.extend_from_slice(&idx.to_le_bytes());
    }

    // Compute bind-pose world positions for inverse_bind matrices.
    let mut rest_world = vec![Mat34::IDENTITY; joints.len()];
    for (j, spec) in joints.iter().enumerate() {
        let local = Mat34::from_trs(
            Vec3::new(spec.rest_t[0], spec.rest_t[1], spec.rest_t[2]),
            spec.rest_q,
            Vec3::new(spec.rest_s[0], spec.rest_s[1], spec.rest_s[2]),
        );
        rest_world[j] = if spec.parent >= 0 {
            rest_world[spec.parent as usize].mul(&local)
        } else {
            local
        };
    }

    let mut skel = Vec::new();
    put_u32(&mut skel, joints.len() as u32);
    skel.extend_from_slice(joint_of_vertex);
    for (j, spec) in joints.iter().enumerate() {
        skel.extend_from_slice(&spec.parent.to_le_bytes());
        // Inverse of pure translation/rotation rest_world:
        let inv = invert_mat34(&rest_world[j]);
        for row in inv.m {
            for c in row {
                put_f32(&mut skel, c);
            }
        }
        put_trs(&mut skel, spec.rest_t, spec.rest_q, spec.rest_s);
    }
    section(&mut blob, b"SKEL", &skel);

    if let Some(w) = skw2 {
        let body: Vec<u8> = w.iter().flatten().copied().collect();
        section(&mut blob, b"SKW2", &body);
    }

    if let Some(ik_body) = ik {
        section(&mut blob, b"IKCH", ik_body);
    }

    if let Some(hlpr_body) = hlpr {
        section(&mut blob, b"HLPR", hlpr_body);
    }

    if !clips.is_empty() {
        let mut anim = Vec::new();
        put_u32(&mut anim, clips.len() as u32);
        for c in clips {
            put_u32(&mut anim, ClipId::from_name(c.name).0);
            put_f32(&mut anim, c.fps);
            put_u32(&mut anim, c.frames.len() as u32);
            put_u32(&mut anim, 1); // looping
            for frame in &c.frames {
                for &(t, q, s) in frame {
                    put_trs(&mut anim, t, q, s);
                }
            }
        }
        section(&mut blob, b"ANIM", &anim);
    }

    blob
}

fn invert_mat34(m: &Mat34) -> Mat34 {
    let a = &m.m;
    let c00 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
    let c01 = a[0][2] * a[2][1] - a[0][1] * a[2][2];
    let c02 = a[0][1] * a[1][2] - a[0][2] * a[1][1];
    let c10 = a[1][2] * a[2][0] - a[1][0] * a[2][2];
    let c11 = a[0][0] * a[2][2] - a[0][2] * a[2][0];
    let c12 = a[0][2] * a[1][0] - a[0][0] * a[1][2];
    let c20 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
    let c21 = a[0][1] * a[2][0] - a[0][0] * a[2][1];
    let c22 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    let det = a[0][0] * c00 + a[0][1] * c10 + a[0][2] * c20;
    let inv = 1.0 / det;
    let r = [
        [c00 * inv, c01 * inv, c02 * inv],
        [c10 * inv, c11 * inv, c12 * inv],
        [c20 * inv, c21 * inv, c22 * inv],
    ];
    let (tx, ty, tz) = (a[0][3], a[1][3], a[2][3]);
    Mat34 {
        m: [
            [
                r[0][0],
                r[0][1],
                r[0][2],
                -(r[0][0] * tx + r[0][1] * ty + r[0][2] * tz),
            ],
            [
                r[1][0],
                r[1][1],
                r[1][2],
                -(r[1][0] * tx + r[1][1] * ty + r[1][2] * tz),
            ],
            [
                r[2][0],
                r[2][1],
                r[2][2],
                -(r[2][0] * tx + r[2][1] * ty + r[2][2] * tz),
            ],
        ],
    }
}

fn hlpr_twist(target: u8, from: u8, axis: TwistAxis, share: f32) -> Vec<u8> {
    let mut b = vec![KIND_TWIST, target, from, axis as u8];
    put_f32(&mut b, share);
    b
}

fn hlpr_bend(target: u8, from: u8, at: &[(f32, [f32; 3])], scale: &[(f32, [f32; 3])]) -> Vec<u8> {
    let flags = if scale.is_empty() { 0 } else { BEND_FLAG_SCALE };
    let mut b = vec![
        KIND_BEND,
        target,
        from,
        flags,
        at.len() as u8,
        scale.len() as u8,
    ];
    for &(ang, off) in at {
        put_f32(&mut b, ang);
        for c in off {
            put_f32(&mut b, c);
        }
    }
    for &(ang, sc) in scale {
        put_f32(&mut b, ang);
        for c in sc {
            put_f32(&mut b, c);
        }
    }
    b
}

fn hlpr_section(rules: &[Vec<u8>]) -> Vec<u8> {
    let mut b = Vec::new();
    put_u32(&mut b, rules.len() as u32);
    for r in rules {
        b.extend_from_slice(r);
    }
    b
}

/// Criterion 1 (#396): A forearm turned 90° keeps at least 90 % of its
/// cross-section thickness with the twist helper, where without helpers it
/// keeps about 71 % (cos 45°).
#[test]
fn forearm_turned_90_degrees_keeps_section_with_twist_helper() {
    // Tube along +X (length 0.30 m, radius 0.05 m), 5 rings x 16 sides.
    // Joints: 0 = forearm (x=0), 1 = twist_forearm (parent 0, x=0.15), 2 = hand (parent 0, x=0.30).
    let radius = 0.05f32;
    let rings = 5usize;
    let sides = 16usize;
    let mut positions = Vec::new();
    let mut j0 = Vec::new();
    let mut skw2 = Vec::new();
    for r in 0..rings {
        let frac = r as f32 / (rings - 1) as f32;
        let x = frac * 0.30;
        // Ring weights:
        //   r=0: 100% forearm
        //   r=1: 50% forearm, 50% twist_forearm
        //   r=2: 100% twist_forearm
        //   r=3: 50% twist_forearm, 50% hand
        //   r=4: 100% hand
        let (primary, blend) = match r {
            0 => (0u8, [0u8, 0u8]),
            1 => (0, [1, 128]),
            2 => (1, [0, 0]),
            3 => (1, [2, 128]),
            _ => (2, [0, 0]),
        };
        for s in 0..sides {
            let a = s as f32 / sides as f32 * core::f32::consts::TAU;
            positions.push([x, radius * a.cos(), radius * a.sin()]);
            j0.push(primary);
            skw2.push(blend);
        }
    }
    let mut indices = Vec::new();
    for r in 0..rings - 1 {
        for s in 0..sides {
            let a = (r * sides + s) as u16;
            let b = (r * sides + (s + 1) % sides) as u16;
            let c = ((r + 1) * sides + s) as u16;
            let d = ((r + 1) * sides + (s + 1) % sides) as u16;
            indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }

    let joints = [
        JointSpec::at(-1, [0.0, 0.0, 0.0]),
        JointSpec::at(0, [0.15, 0.0, 0.0]),
        JointSpec::at(0, [0.30, 0.0, 0.0]),
    ];
    let q90 = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(1.0, 0.0, 0.0));
    let clip = ClipSpec {
        name: "twist",
        fps: 10.0,
        frames: vec![
            vec![
                ([0.0, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.15, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.30, 0.0, 0.0], q90, [1.0; 3]),
            ],
            vec![
                ([0.0, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.15, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.30, 0.0, 0.0], q90, [1.0; 3]),
            ],
        ],
    };

    let hlpr = hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, 0.5)]);
    let blob = build_tmdl(
        &positions,
        &indices,
        &j0,
        Some(&skw2),
        &joints,
        &[clip],
        None,
        Some(&hlpr),
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.helper_count(), 1);
    let anim = Some(AnimRef::new(ClipId::from_name("twist"), 0.0));

    let min_section_ratio = |m: &Mesh<'_>| -> f32 {
        let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
        let n = m.pose(anim, &mut skin);
        let mut worst = 1.0f32;
        for r in 0..rings {
            let mut sum_r = 0.0f32;
            for s in 0..sides {
                let p = m.posed_position(r * sides + s, &skin, n);
                sum_r += (p.y * p.y + p.z * p.z).sqrt();
            }
            let mean_r = sum_r / sides as f32;
            worst = worst.min(mean_r / radius);
        }
        worst
    };

    let with_helper = min_section_ratio(&mesh);
    let without_helper = min_section_ratio(&mesh.without_helpers());
    assert!(
        with_helper >= 0.90,
        "with twist helper expected >= 90% section, got {:.1}%",
        with_helper * 100.0
    );
    assert!(
        (without_helper - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.03,
        "without twist helper expected ~71% section, got {:.1}%",
        without_helper * 100.0
    );
}

/// Criterion 2 (#396): An elbow bent 120° keeps its cross-section volume with
/// the bend helper and collapses without it.
#[test]
fn elbow_at_120_degrees_keeps_volume_with_bend_helper() {
    // Upper arm along +X (0..0.3), forearm along +X (0.3..0.6) bending +120° around Z
    // (forearm folds upward toward +Y / -X, outer elbow points toward +X / -Y).
    // Joints: 0 = upperArm (0,0,0), 1 = lowerArm (0.3,0,0), 2 = help_elbow (parent 0, at 0.3,0,0).
    let radius = 0.05f32;
    let sides = 16usize;
    let mut positions = Vec::new();
    let mut j0 = Vec::new();
    let mut skw2 = Vec::new();
    // Elbow ring at x = 0.30: outer-elbow vertices weighted 50/50 between upperArm & help_elbow
    // (and without helper, help_elbow stays at rest while the inner/outer skin blends upper+lower).
    // More directly: every elbow-ring vertex blends 50% lowerArm and 50% help_elbow; without the
    // helper moving/scaling, 50/50 blend at 120° collapses thickness to cos(60°) = 50% (and area
    // along the bend plane collapses sharply). With the bend helper pushing outward and scaling
    // along the crease, the elbow ring preserves >= 90% of its rest diameter!
    for s in 0..sides {
        let a = s as f32 / sides as f32 * core::f32::consts::TAU;
        positions.push([0.30, radius * a.cos(), radius * a.sin()]);
        j0.push(2); // help_elbow
        skw2.push([1, 128]); // 50% lowerArm
    }
    let mut indices = Vec::new();
    for s in 0..sides {
        indices.extend_from_slice(&[0, s as u16, ((s + 1) % sides) as u16]);
    }

    let joints = [
        JointSpec::at(-1, [0.0, 0.0, 0.0]),
        JointSpec::at(0, [0.30, 0.0, 0.0]),
        JointSpec::at(0, [0.30, 0.0, 0.0]),
    ];
    let deg120 = 120.0f32.to_radians();
    let q120 = Quat::angle_axis(deg120, Vec3::new(0.0, 0.0, 1.0));
    let clip = ClipSpec {
        name: "bend",
        fps: 10.0,
        frames: vec![
            vec![
                ([0.0, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.30, 0.0, 0.0], q120, [1.0; 3]),
                ([0.30, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
            ],
            vec![
                ([0.0, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
                ([0.30, 0.0, 0.0], q120, [1.0; 3]),
                ([0.30, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
            ],
        ],
    };

    // At 120° bend, offset outer elbow + scale the helper so the blended ring
    // keeps its cross-section radius.
    let hlpr = hlpr_section(&[hlpr_bend(
        2,
        1,
        &[
            (0.0, [0.0, 0.0, 0.0]),
            (90.0f32.to_radians(), [0.012, -0.008, 0.0]),
            (150.0f32.to_radians(), [0.024, -0.016, 0.0]),
        ],
        &[
            (0.0, [1.0, 1.0, 1.0]),
            (120.0f32.to_radians(), [2.0, 2.0, 1.0]),
        ],
    )]);
    let blob = build_tmdl(
        &positions,
        &indices,
        &j0,
        Some(&skw2),
        &joints,
        &[clip],
        None,
        Some(&hlpr),
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let anim = Some(AnimRef::new(ClipId::from_name("bend"), 0.0));

    let ring_radius_ratio = |m: &Mesh<'_>| -> f32 {
        let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
        let n = m.pose(anim, &mut skin);
        let pts: Vec<Vec3> = (0..sides).map(|i| m.posed_position(i, &skin, n)).collect();
        let center = pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) * (1.0 / sides as f32);
        let mean_r: f32 = pts
            .iter()
            .map(|p| {
                let d = *p - center;
                (d.x * d.x + d.y * d.y + d.z * d.z).sqrt()
            })
            .sum::<f32>()
            / sides as f32;
        mean_r / radius
    };

    let with_helper = ring_radius_ratio(&mesh);
    let without_helper = ring_radius_ratio(&mesh.without_helpers());
    assert!(
        with_helper >= 0.90,
        "elbow with bend helper expected >= 90% radius, got {:.1}%",
        with_helper * 100.0
    );
    assert!(
        without_helper < 0.80,
        "elbow without bend helper expected collapse (< 80%), got {:.1}%",
        without_helper * 100.0
    );
}

/// Criterion 3 (#396): Foot IK bends a knee past the clip, and the knee's
/// helper follows (in both plain `pose_world` and `pose_world_layered`).
#[test]
fn foot_ik_bends_knee_and_knee_helper_follows() {
    // Leg: 0 = hips (0, 1.0, 0), 1 = knee (0, 0.5, 0.02), 2 = foot (0, 0.0, 0),
    //      3 = help_knee (child of hips, at (0, 0.5, 0.02)).
    let positions = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]];
    let indices = [0, 1, 2];
    let j0 = [0, 1, 3];
    let joints = [
        JointSpec::at(-1, [0.0, 1.0, 0.0]),
        JointSpec::at(0, [0.0, -0.5, 0.02]),
        JointSpec::at(1, [0.0, -0.5, -0.02]),
        JointSpec::at(0, [0.0, -0.5, 0.02]), // help_knee
    ];
    let frame = vec![
        ([0.0, 1.0, 0.0], Quat::IDENTITY, [1.0; 3]),
        ([0.0, -0.5, 0.02], Quat::IDENTITY, [1.0; 3]),
        ([0.0, -0.5, -0.02], Quat::IDENTITY, [1.0; 3]),
        ([0.0, -0.5, 0.02], Quat::IDENTITY, [1.0; 3]),
    ];
    let clip = ClipSpec {
        name: "stand",
        fps: 10.0,
        frames: vec![frame.clone(), frame],
    };
    // IKCH: 1 leg, no pelvis drop, [hip=0, knee=1, foot=2]
    let ik = [1u8, 0xFF, 0, 1, 2];
    let hlpr = hlpr_section(&[hlpr_bend(
        3,
        1,
        &[
            (0.0, [0.0, 0.0, 0.0]),
            (90.0f32.to_radians(), [0.0, 0.01, 0.03]),
            (150.0f32.to_radians(), [0.0, 0.02, 0.05]),
        ],
        &[],
    )]);
    let blob = build_tmdl(
        &positions,
        &indices,
        &j0,
        None,
        &joints,
        &[clip],
        Some(&ik),
        Some(&hlpr),
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();

    // Without IK: knee is straight (angle 0) -> helper stays at rest offset.
    let mut w_plain = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose_world(
        Some(AnimRef::new(ClipId::from_name("stand"), 0.0)),
        &mut w_plain,
    );
    let plain_z = w_plain[3].m[2][3];

    // With foot IK raising the foot 25 cm: knee bends strongly -> helper must follow!
    let ik_pose = IkPose::from_units(0.25, 0.0);
    let mut w_ik = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose_world(
        Some(AnimRef::new(ClipId::from_name("stand"), 0.0).with_ik(ik_pose)),
        &mut w_ik,
    );
    let mut w_ik_no_help = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.without_helpers().pose_world(
        Some(AnimRef::new(ClipId::from_name("stand"), 0.0).with_ik(ik_pose)),
        &mut w_ik_no_help,
    );
    let shift = Vec3::new(
        w_ik[3].m[0][3] - w_ik_no_help[3].m[0][3],
        w_ik[3].m[1][3] - w_ik_no_help[3].m[1][3],
        w_ik[3].m[2][3] - w_ik_no_help[3].m[2][3],
    );
    let dist = (shift.x * shift.x + shift.y * shift.y + shift.z * shift.z).sqrt();
    assert!(
        dist > 0.015,
        "knee helper must follow IK bend (shifted {:.4} m; plain_z={plain_z:.4})",
        dist
    );

    // Layered pose path with the same foot IK gives the exact same helper matrix.
    let mut layered = AnimPose::clip(ClipId::from_name("stand"), 0.0).with_ik(ik_pose);
    let l1 = layered
        .add_layer(PoseLayer {
            mask: JointMask::NONE,
            mode: LayerMode::Override,
            weight: 0.0,
            decay: 0.0,
        })
        .unwrap();
    layered.push(l1, SampleRole::Pose, ClipId::from_name("stand"), 0.0, 1.0);
    let poses = [layered];
    let anim_l = AnimRef {
        pose: 1,
        ..AnimRef::new(ClipId::from_name("stand"), 0.0).with_ik(ik_pose)
    };
    let mut w_layered = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.with_poses(&poses)
        .pose_world(Some(anim_l), &mut w_layered);
    assert_eq!(
        w_layered[3], w_ik[3],
        "layered pose path must match plain path"
    );
}

/// Poses pushed by matrix (`with_joints` / `push_joint_pose`) bypass helpers,
/// and models without helpers are bit-identical.
#[test]
fn given_poses_bypass_helpers_and_descendants_follow() {
    let positions = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]];
    let indices = [0, 1, 2];
    let j0 = [0, 1, 3];
    // 0 = root, 1 = helper (child of 0), 2 = child_of_helper (child of 1), 3 = driver (child of 0)
    let joints = [
        JointSpec::at(-1, [0.0, 0.0, 0.0]),
        JointSpec::at(0, [0.0, 0.2, 0.0]),
        JointSpec::at(1, [0.0, 0.1, 0.0]),
        JointSpec::at(0, [0.0, 0.4, 0.0]),
    ];
    let q90 = Quat::angle_axis(core::f32::consts::FRAC_PI_2, Vec3::new(0.0, 1.0, 0.0));
    let frame = vec![
        ([0.0, 0.0, 0.0], Quat::IDENTITY, [1.0; 3]),
        ([0.0, 0.2, 0.0], Quat::IDENTITY, [1.0; 3]),
        ([0.0, 0.1, 0.0], Quat::IDENTITY, [1.0; 3]),
        ([0.0, 0.4, 0.0], q90, [1.0; 3]),
    ];
    let clip = ClipSpec {
        name: "turn",
        fps: 10.0,
        frames: vec![frame.clone(), frame],
    };
    let hlpr = hlpr_section(&[hlpr_bend(
        1,
        3,
        &[
            (0.0, [0.0, 0.0, 0.0]),
            (90.0f32.to_radians(), [0.05, 0.0, 0.0]),
        ],
        &[],
    )]);
    let blob = build_tmdl(
        &positions,
        &indices,
        &j0,
        None,
        &joints,
        &[clip],
        None,
        Some(&hlpr),
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();

    // Helper moves +0.05 in X, and its child joint 2 moves +0.05 in X with it.
    let mut w = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.pose_world(Some(AnimRef::new(ClipId::from_name("turn"), 0.0)), &mut w);
    assert!(
        (w[1].m[0][3] - 0.05).abs() < 1e-4,
        "helper x = {}",
        w[1].m[0][3]
    );
    assert!(
        (w[2].m[0][3] - 0.05).abs() < 1e-4,
        "child x = {}",
        w[2].m[0][3]
    );

    // `with_joints` bypasses helpers completely.
    let given = [Mat34::IDENTITY; 4];
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    mesh.with_joints(&given, (Vec3::ZERO, 1.0))
        .pose_world(Some(AnimRef::new(ClipId::from_name("turn"), 0.0)), &mut out);
    assert_eq!(&out[..4], &given);

    // Round-trip through `MeshLayout` and `without_vertices` preserves helpers.
    let layout = mesh.layout(&blob);
    let mut w2 = [Mat34::IDENTITY; POSE_JOINTS];
    Mesh::from_layout(&blob, &layout)
        .pose_world(Some(AnimRef::new(ClipId::from_name("turn"), 0.0)), &mut w2);
    assert_eq!(&w[..4], &w2[..4]);

    let mut kept = Vec::new();
    let slim = mesh.without_vertices(&blob, &mut |b| kept.extend_from_slice(b));
    let mut w3 = [Mat34::IDENTITY; POSE_JOINTS];
    Mesh::from_layout(&kept, &slim)
        .pose_world(Some(AnimRef::new(ClipId::from_name("turn"), 0.0)), &mut w3);
    assert_eq!(&w[..4], &w3[..4]);
}

/// Malformed `HLPR` sections are all rejected with `MeshError::BadSection`.
#[test]
fn malformed_hlpr_sections_are_rejected() {
    let positions = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]];
    let indices = [0, 1, 2];
    let j0 = [0, 1, 2];
    let joints = [
        JointSpec::at(-1, [0.0, 0.0, 0.0]),
        JointSpec::at(0, [0.0, 0.2, 0.0]),
        JointSpec::at(0, [0.0, 0.4, 0.0]),
    ];

    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("truncated header", vec![1, 0]),
        (
            "from >= joints",
            hlpr_section(&[hlpr_twist(1, 3, TwistAxis::X, 0.5)]),
        ),
        (
            "target >= joints",
            hlpr_section(&[hlpr_twist(3, 1, TwistAxis::X, 0.5)]),
        ),
        (
            "self driving",
            hlpr_section(&[hlpr_twist(1, 1, TwistAxis::X, 0.5)]),
        ),
        (
            "duplicate target",
            hlpr_section(&[
                hlpr_twist(1, 2, TwistAxis::X, 0.5),
                hlpr_twist(1, 0, TwistAxis::Y, 0.5),
            ]),
        ),
        (
            "from is itself a helper",
            hlpr_section(&[
                hlpr_twist(1, 2, TwistAxis::X, 0.5),
                hlpr_twist(0, 1, TwistAxis::X, 0.5),
            ]),
        ),
        ("bad axis", {
            let mut b = hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, 0.5)]);
            b[7] = 3;
            b
        }),
        (
            "nan share",
            hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, f32::NAN)]),
        ),
        (
            "inf share",
            hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, f32::INFINITY)]),
        ),
        (
            "unsorted angles",
            hlpr_section(&[hlpr_bend(1, 2, &[(1.0, [0.0; 3]), (0.5, [0.0; 3])], &[])]),
        ),
        (
            "duplicate angles",
            hlpr_section(&[hlpr_bend(1, 2, &[(0.5, [0.0; 3]), (0.5, [0.0; 3])], &[])]),
        ),
        (
            "negative angle",
            hlpr_section(&[hlpr_bend(1, 2, &[(-0.1, [0.0; 3])], &[])]),
        ),
        (
            "nan offset",
            hlpr_section(&[hlpr_bend(1, 2, &[(0.0, [f32::NAN, 0.0, 0.0])], &[])]),
        ),
        ("trailing byte", {
            let mut b = hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, 0.5)]);
            b.push(0);
            b
        }),
        ("unknown kind", {
            let mut b = hlpr_section(&[hlpr_twist(1, 2, TwistAxis::X, 0.5)]);
            b[4] = 9;
            b
        }),
    ];

    for (label, hlpr) in cases {
        let blob = build_tmdl(
            &positions,
            &indices,
            &j0,
            None,
            &joints,
            &[],
            None,
            Some(&hlpr),
        );
        assert_eq!(
            Mesh::from_tmdl(&blob).unwrap_err(),
            MeshError::BadSection,
            "case `{label}` should fail with BadSection"
        );
    }
}

/// Ignored cost benchmark (#396): 12 helpers (4 twist + 8 bend) for 1 and 20
/// characters. Run with:
/// `cargo test --release -p trino-core --test helpers helpers_cost_bench -- --ignored --nocapture`
#[test]
#[ignore = "cost benchmark"]
fn helpers_cost_bench() {
    use std::time::Instant;

    let positions = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0]];
    let indices = [0, 1, 2];
    let j0 = [0, 1, 2];

    // 24 joints: 12 main joints (0..12) + 12 helpers (12..24)
    let mut joints = vec![JointSpec::at(-1, [0.0, 1.0, 0.0])];
    for i in 1..12i32 {
        joints.push(JointSpec::at(i - 1, [0.0, 0.15, 0.0]));
    }
    for i in 0..12i32 {
        joints.push(JointSpec::at(i, [0.0, 0.05, 0.0]));
    }
    let q = Quat::angle_axis(1.2, Vec3::new(1.0, 0.2, 0.3));
    let mut frame = Vec::with_capacity(24);
    for (i, spec) in joints.iter().enumerate() {
        let rot = if i > 0 && i < 12 { q } else { Quat::IDENTITY };
        frame.push((spec.rest_t, rot, spec.rest_s));
    }
    let clip = ClipSpec {
        name: "run",
        fps: 20.0,
        frames: vec![frame.clone(), frame],
    };

    let mut rules = Vec::new();
    for i in 0..4u8 {
        rules.push(hlpr_twist(12 + i, 1 + i, TwistAxis::X, 0.5));
    }
    for i in 4..12u8 {
        rules.push(hlpr_bend(
            12 + i,
            1 + (i % 10),
            &[
                (0.0, [0.0, 0.0, 0.0]),
                (90.0f32.to_radians(), [0.0, -0.008, 0.004]),
                (150.0f32.to_radians(), [0.0, -0.016, 0.009]),
            ],
            &[],
        ));
    }
    let hlpr = hlpr_section(&rules);
    let blob = build_tmdl(
        &positions,
        &indices,
        &j0,
        None,
        &joints,
        &[clip],
        None,
        Some(&hlpr),
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let plain = mesh.without_helpers();
    let anim = Some(AnimRef::new(ClipId::from_name("run"), 0.0));
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];

    for chars in [1usize, 20] {
        let rounds = 5000usize;
        let t0 = Instant::now();
        for _ in 0..rounds {
            for _ in 0..chars {
                core::hint::black_box(plain.pose_world(anim, &mut out));
            }
        }
        let plain_us = t0.elapsed().as_secs_f64() * 1e6 / rounds as f64;

        let t1 = Instant::now();
        for _ in 0..rounds {
            for _ in 0..chars {
                core::hint::black_box(mesh.pose_world(anim, &mut out));
            }
        }
        let with_us = t1.elapsed().as_secs_f64() * 1e6 / rounds as f64;
        println!(
            "helpers (12 rules) x {chars:2} chars: plain={plain_us:.2} us  with_helpers={with_us:.2} us  delta={:.2} us",
            with_us - plain_us
        );
    }
}
