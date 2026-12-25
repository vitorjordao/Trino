//! The PC and Web skeleton tier (issue #178, ADR 0055): a skeleton of up to
//! 128 joints and four weights per vertex (`SKW4`) through `Mesh`, the CPU
//! T&L (the oracle the GPU path matches), wide layer masks and the `Caps`
//! that tell the tiers apart.
//!
//! These run on the host build, which holds [`POSE_JOINTS`] = 128 joints; a
//! console build refuses a skeleton past 32 and `SKW4` outright (the
//! `console_*` tests state it for the build they are in).

mod common;

use common::*;
use trino_core::anim::{AnimPose, JointMask, LayerMode, PoseLayer, SampleRole};
use trino_core::render3d::{
    Camera3, DEFAULT_LIGHT, MAX_JOINTS, MAX_JOINTS_WIDE, MAX_SKIN_WEIGHTS, Mesh, MeshError,
    POSE_JOINTS, ScreenTri, posed_sphere, tessellate,
};
use trino_core::{AnimRef, Caps, ClipId, Mat34, ModelParams, Vec2, Vec3};

const JOINTS: usize = 65;

/// Joint `j`'s inverse bind: the chain's joints sit at `(0, j, 0)`.
fn inverse_bind(j: usize) -> [f32; 12] {
    let mut m = IDENT34;
    m[7] = -(j as f32);
    m
}

/// The chain's rest pose: each joint one unit above its parent.
fn rest(j: usize) -> [f32; 10] {
    sample(Vec3::new(0.0, if j == 0 { 0.0 } else { 1.0 }, 0.0))
}

/// `JOINTS` joints in a chain; the `sway` clip's second frame slides joint
/// `j` by `0.01 * j` along X relative to its parent, so joint `j`'s skinning
/// matrix translates by `0.01 * j (j + 1) / 2`.
fn chain_blob(joint_of_vertex: u8) -> Vec<u8> {
    let mut blob = cube_tmdl();
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    let joints: Vec<_> = (0..JOINTS)
        .map(|j| (j as i32 - 1, inverse_bind(j), rest(j)))
        .collect();
    section(
        &mut blob,
        b"SKEL",
        &skel(&vec![joint_of_vertex; n], &joints),
    );
    let frames = vec![
        (0..JOINTS).map(rest).collect(),
        (0..JOINTS)
            .map(|j| {
                sample(Vec3::new(
                    0.01 * j as f32,
                    if j == 0 { 0.0 } else { 1.0 },
                    0.0,
                ))
            })
            .collect(),
    ];
    section(
        &mut blob,
        b"ANIM",
        &anim(&[ClipDef {
            name: "sway",
            fps: 1.0,
            // Plays once: t = 1 is the last frame, not the loop's start.
            looping: false,
            frames,
        }]),
    );
    blob
}

/// The translation of joint `j`'s skinning matrix at the `sway` clip's end.
fn skin_x(j: usize) -> f32 {
    0.01 * (j * (j + 1)) as f32 / 2.0
}

fn sway_end() -> AnimRef {
    AnimRef::new(ClipId::from_name("sway"), 1.0)
}

/// `SKW4` body: the same record for every vertex.
fn skw4(vertices: usize, rec: [u8; 6]) -> Vec<u8> {
    (0..vertices).flat_map(|_| rec).collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn a_65_joint_skeleton_poses_every_joint() {
    let blob = chain_blob(0);
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(m.joint_count(), JOINTS);
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    assert_eq!(m.pose(Some(sway_end()), &mut out), JOINTS);
    for j in [0, 1, 31, 32, 33, 64] {
        assert!(
            near(out[j].m[0][3], skin_x(j)),
            "joint {j}: {} vs {}",
            out[j].m[0][3],
            skin_x(j)
        );
    }
    // The bind pose is the identity everywhere.
    m.pose(None, &mut out);
    assert!((0..JOINTS).all(|j| near(out[j].m[0][3], 0.0) && near(out[j].m[1][3], 0.0)));
}

#[test]
#[should_panic(expected = "pose buffer of 32 matrices for a mesh of 65 joints")]
fn a_pose_buffer_shorter_than_the_skeleton_is_refused() {
    let blob = chain_blob(0);
    let m = Mesh::from_tmdl(&blob).unwrap();
    let mut out = [Mat34::IDENTITY; MAX_JOINTS];
    m.pose(None, &mut out);
}

#[test]
fn skeletons_past_the_build_hold_are_refused() {
    let mut blob = cube_tmdl();
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    let joints: Vec<_> = (0..=POSE_JOINTS)
        .map(|j| (j as i32 - 1, IDENT34, REST))
        .collect();
    section(&mut blob, b"SKEL", &skel(&vec![0; n], &joints));
    assert_eq!(
        Mesh::from_tmdl(&blob).unwrap_err(),
        MeshError::TooManyJoints
    );
    // Exactly the build's limit is fine.
    let mut ok = cube_tmdl();
    let joints: Vec<_> = (0..POSE_JOINTS)
        .map(|j| (j as i32 - 1, IDENT34, REST))
        .collect();
    section(&mut ok, b"SKEL", &skel(&vec![0; n], &joints));
    assert_eq!(Mesh::from_tmdl(&ok).unwrap().joint_count(), POSE_JOINTS);
}

#[test]
fn skw4_reads_back_the_bytes_it_was_given() {
    let mut blob = chain_blob(10);
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    // Joints 20, 30, 40 with weights 64, 32, 16 (of 255); the first joint
    // keeps 143.
    section(&mut blob, b"SKW4", &skw4(n, [20, 30, 40, 64, 32, 16]));
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert!(m.has_blend() && m.has_wide_skin());
    assert_eq!(m.wide_raw(3), Some([20, 30, 40, 64, 32, 16]));
    let k = 1.0 / 255.0;
    let inf = m.influences(3);
    assert_eq!(
        inf.map(|(j, _)| j),
        [10, 20, 30, 40],
        "the SKEL joint, then the three extras"
    );
    assert!(near(inf[0].1, 143.0 * k) && near(inf[1].1, 64.0 * k));
    assert!(near(inf.iter().map(|x| x.1).sum::<f32>(), 1.0));
    assert_eq!(inf.len(), MAX_SKIN_WEIGHTS);
    // The rigid mesh answers one joint at full weight.
    let rigid = chain_blob(10);
    let r = Mesh::from_tmdl(&rigid).unwrap();
    assert!(!r.has_wide_skin() && r.wide_raw(0).is_none());
    assert_eq!(r.influences(0)[0], (10, 1.0));
    assert!(r.influences(0)[1..].iter().all(|x| x.1 == 0.0));
    // A layout rebuilds the same mesh.
    let layout = m.layout(&blob);
    let again = Mesh::from_layout(&blob, &layout);
    assert_eq!(again.wide_raw(5), m.wide_raw(5));
    assert!(again.has_wide_skin());
}

#[test]
fn skw4_is_validated() {
    let base = chain_blob(0);
    let n = Mesh::from_tmdl(&base).unwrap().vertex_count;
    let with = |body: &[u8]| {
        let mut b = base.clone();
        section(&mut b, b"SKW4", body);
        Mesh::from_tmdl(&b).err()
    };
    // A joint past the skeleton.
    assert_eq!(
        with(&skw4(n, [1, 2, JOINTS as u8, 10, 10, 10])),
        Some(MeshError::BadSection)
    );
    // Three weights over 255.
    assert_eq!(
        with(&skw4(n, [1, 2, 3, 100, 100, 100])),
        Some(MeshError::BadSection)
    );
    // Too short for the vertices.
    assert_eq!(
        with(&skw4(n - 1, [1, 2, 3, 1, 1, 1])),
        Some(MeshError::BadSection)
    );
    // Without a skeleton.
    let mut bare = cube_tmdl();
    section(&mut bare, b"SKW4", &skw4(n, [0; 6]));
    assert_eq!(Mesh::from_tmdl(&bare).unwrap_err(), MeshError::BadSection);
    // All zeros is a valid record (the first joint alone).
    assert_eq!(with(&skw4(n, [0; 6])), None);
}

#[test]
fn four_weights_replace_two() {
    let mut blob = chain_blob(0);
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    let skw2: Vec<u8> = (0..n).flat_map(|_| [5u8, 128]).collect();
    section(&mut blob, b"SKW2", &skw2);
    assert!(Mesh::from_tmdl(&blob).unwrap().blend_of(0).is_some());
    section(&mut blob, b"SKW4", &skw4(n, [7, 0, 0, 64, 0, 0]));
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert!(m.has_wide_skin());
    assert_eq!(m.blend_of(0), None, "SKW4 wins, whatever the order");
}

#[test]
fn posed_positions_are_the_weighted_sum_of_four_joints() {
    let mut blob = chain_blob(10);
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    section(&mut blob, b"SKW4", &skw4(n, [20, 30, 40, 64, 32, 16]));
    let m = Mesh::from_tmdl(&blob).unwrap();
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    let count = m.pose(Some(sway_end()), &mut out);
    let k = 1.0 / 255.0;
    let want = (143.0 * skin_x(10) + 64.0 * skin_x(20) + 32.0 * skin_x(30) + 16.0 * skin_x(40)) * k;
    for i in [0, 7, 23] {
        let p = m.position(i);
        let posed = m.posed_position(i, &out, count);
        assert!(near(posed.x, p.x + want), "{} vs {}", posed.x, p.x + want);
        assert!(near(posed.y, p.y) && near(posed.z, p.z));
        // A translation leaves normals alone.
        let n = m.posed_normal(i, &out, count);
        assert!(near(n.x, m.normal(i).x) && near(n.y, m.normal(i).y));
    }
}

fn screen() -> Vec2 {
    Vec2::new(320.0, 240.0)
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -6.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn tris(m: &Mesh, anim: Option<AnimRef>) -> Vec<ScreenTri> {
    let mut out = Vec::new();
    tessellate(
        m,
        &Mat34::IDENTITY,
        &camera(),
        &DEFAULT_LIGHT,
        &ModelParams {
            anim,
            ..ModelParams::DEFAULT
        },
        screen(),
        &mut |t| out.push(t),
    );
    out
}

fn same(a: &[ScreenTri], b: &[ScreenTri], tol: f32) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            (0..3).all(|k| {
                (x.pts[k].x - y.pts[k].x).abs() < tol
                    && (x.pts[k].y - y.pts[k].y).abs() < tol
                    && (x.colors[k].r as i32 - y.colors[k].r as i32).abs() <= 1
            })
        })
}

/// The oracle the GPU path matches: four weights summed over the joints
/// land where the two-weight lerp does when two of them are zero, and where
/// the rigid joint does when all three extras are.
#[test]
fn the_cpu_path_skins_four_weights_like_the_old_paths() {
    let rigid = chain_blob(10);
    let n = Mesh::from_tmdl(&rigid).unwrap().vertex_count;
    let rigid_m = Mesh::from_tmdl(&rigid).unwrap();
    let want_rigid = tris(&rigid_m, Some(sway_end()));
    assert!(!want_rigid.is_empty());

    // Weights all on the first joint: the rigid picture.
    let mut zero = rigid.clone();
    section(&mut zero, b"SKW4", &skw4(n, [0; 6]));
    let zero_m = Mesh::from_tmdl(&zero).unwrap();
    assert!(same(&tris(&zero_m, Some(sway_end())), &want_rigid, 1e-3));

    // Two weights: SKW2 (joint 10 toward 40 by 100/255) is SKW4 with one
    // extra.
    let mut two = rigid.clone();
    let skw2: Vec<u8> = (0..n).flat_map(|_| [40u8, 100]).collect();
    section(&mut two, b"SKW2", &skw2);
    let two_m = Mesh::from_tmdl(&two).unwrap();
    let mut four = rigid.clone();
    section(&mut four, b"SKW4", &skw4(n, [40, 0, 0, 100, 0, 0]));
    let four_m = Mesh::from_tmdl(&four).unwrap();
    let (a, b) = (
        tris(&two_m, Some(sway_end())),
        tris(&four_m, Some(sway_end())),
    );
    assert!(same(&a, &b, 1e-3), "SKW2 and a one-extra SKW4 differ");
    assert!(!same(&a, &want_rigid, 1e-3), "the blend moves the picture");

    // Four weights land between the extremes: moved from the rigid
    // picture, and not where only the heaviest extra would put them.
    let mut wide = rigid.clone();
    section(&mut wide, b"SKW4", &skw4(n, [20, 30, 40, 64, 32, 16]));
    let wide_m = Mesh::from_tmdl(&wide).unwrap();
    let w = tris(&wide_m, Some(sway_end()));
    assert!(!same(&w, &want_rigid, 1e-3));
    // Flat shading, which lights the faceted skinned face from the posed
    // positions, takes the same path.
    let mut flat = Vec::new();
    tessellate(
        &wide_m,
        &Mat34::IDENTITY,
        &camera(),
        &DEFAULT_LIGHT,
        &ModelParams {
            anim: Some(sway_end()),
            shading: trino_core::Shading::Flat,
            ..ModelParams::DEFAULT
        },
        screen(),
        &mut |t| flat.push(t),
    );
    assert_eq!(flat.len(), w.len());
}

#[test]
fn a_layer_mask_names_joints_past_31() {
    let high = JointMask::NONE.with(40).with(64).with(127);
    assert!(high.has(40) && high.has(64) && high.has(127));
    assert!(!high.has(39) && !high.has(128));
    assert_eq!(high.count(), 3);
    assert_eq!(
        (high.word(1), high.word(2), high.word(3)),
        (1 << 8, 1, 1 << 31)
    );
    assert_eq!(JointMask::from_words([1, 1 << 8, 1, 1 << 31]), high.with(0));
    assert!(JointMask::ALL.has(100));

    // The layered pose: the wave layer moves only joints 33..=64.
    let blob = chain_blob(0);
    let m = Mesh::from_tmdl(&blob).unwrap();
    let mut pose = AnimPose::clip(ClipId::from_name("sway"), 0.0);
    let mask = (33..=64).fold(JointMask::NONE, |m, j| m.with(j));
    let layer = pose
        .add_layer(PoseLayer {
            mask,
            mode: LayerMode::Override,
            weight: 1.0,
            decay: 0.0,
        })
        .unwrap();
    pose.push(layer, SampleRole::Pose, ClipId::from_name("sway"), 1.0, 1.0);
    let anim = AnimRef {
        pose: 1,
        ..AnimRef::new(ClipId::from_name("sway"), 0.0)
    };
    let table = [pose.table_entry(Caps::PC.anim_layers, 0).1.unwrap()];
    let m = m.with_poses(&table);
    let mut at0 = [Mat34::IDENTITY; POSE_JOINTS];
    let mut layered = [Mat34::IDENTITY; POSE_JOINTS];
    m.pose(Some(AnimRef::new(ClipId::from_name("sway"), 0.0)), &mut at0);
    m.pose(Some(anim), &mut layered);
    // Joints 0..=32 keep the base layer's first frame (the rest pose).
    for j in 0..33 {
        assert!(near(layered[j].m[0][3], at0[j].m[0][3]), "joint {j}");
    }
    // Joint 40 is under the mask: its own local slide shows (the joints
    // below 33 and the masked ones above 64 do not move, so joint 40
    // moves by the slides of joints 33..=40 only).
    let want: f32 = (33..=40).map(|j| 0.01 * j as f32).sum();
    assert!(
        near(layered[40].m[0][3], want),
        "{} vs {want}",
        layered[40].m[0][3]
    );
}

/// The tiers of `Caps`: the PC and the Web take the wide skeleton, the
/// consoles keep the limb model.
#[test]
fn caps_tell_the_tiers_apart() {
    for c in [Caps::PC, Caps::WEB] {
        assert_eq!(
            (c.max_joints as usize, c.max_skin_weights as usize),
            (MAX_JOINTS_WIDE, MAX_SKIN_WEIGHTS)
        );
    }
    for c in [Caps::N64, Caps::N64_EXPANDED, Caps::N3DS, Caps::N3DS_NEW] {
        assert_eq!((c.max_joints as usize, c.max_skin_weights), (MAX_JOINTS, 2));
    }
    // What this build can hold is what its tier takes.
    assert_eq!(POSE_JOINTS, MAX_JOINTS_WIDE);
}

/// The game's own matrices (ADR 0078) win over any clip, bind applied; a
/// count that is not the model's leaves the mesh as it was.
#[test]
fn given_joints_win_over_the_clip_and_miscounts_are_ignored() {
    let blob = chain_blob(40);
    let m = Mesh::from_tmdl(&blob).unwrap();
    let mut clip = [Mat34::IDENTITY; POSE_JOINTS];
    m.pose_world(Some(sway_end()), &mut clip);
    let mut given = clip;
    given[40].m[0][3] += 3.0;
    let ball = (Vec3::new(1.0, 2.0, 3.0), 4.0);
    let posed = m.with_joints(&given[..JOINTS], ball);
    assert_eq!(posed.bounds(), Some(ball));
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    for anim in [None, Some(sway_end())] {
        assert_eq!(posed.pose_world(anim, &mut out), JOINTS);
        assert_eq!(out[..JOINTS], given[..JOINTS]);
        assert_eq!(posed.pose(anim, &mut out), JOINTS);
        assert!(near(out[40].m[0][3], skin_x(40) + 3.0), "the bind applied");
        assert!(near(out[40].m[1][3], 0.0));
    }
    for n in [0, 1, JOINTS - 1, JOINTS + 1] {
        let same = m.with_joints(&given[..n], ball);
        assert_eq!(same.bounds(), m.bounds(), "{n} joints");
        same.pose_world(Some(sway_end()), &mut out);
        assert_eq!(out[..JOINTS], clip[..JOINTS], "{n} joints");
    }
    let still = cube_tmdl();
    let still = Mesh::from_tmdl(&still).unwrap();
    assert_eq!(
        still.with_joints(&given[..1], ball).bounds(),
        still.bounds()
    );
}

/// The sphere worked out from the joints holds every vertex, whatever the
/// joints do and however a vertex's weight is shared, and is not much wider
/// than the mesh.
#[test]
fn the_posed_sphere_holds_every_vertex_in_any_pose() {
    let mut blob = chain_blob(3);
    let n = Mesh::from_tmdl(&blob).unwrap().vertex_count;
    section(&mut blob, b"SKW4", &skw4(n, [10, 40, 64, 60, 50, 70]));
    let m = Mesh::from_tmdl(&blob).unwrap();
    let mut reach = [None; POSE_JOINTS];
    assert_eq!(m.joint_reach(&mut reach), JOINTS);
    let moves: Vec<_> = (0..JOINTS).filter(|&j| reach[j].is_some()).collect();
    assert_eq!(moves, [3, 10, 40, 64], "only the joints with weight");
    let mut rng = trino_core::Rng::new(7);
    for _ in 0..200 {
        let mut given = [Mat34::IDENTITY; JOINTS];
        for cell in given.iter_mut().flat_map(|m| m.m.as_flattened_mut()) {
            *cell = rng.range_f32(-2.0, 2.0);
        }
        let (c, r) = posed_sphere(&reach[..JOINTS], &given).unwrap();
        let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
        let count = m.with_joints(&given, (c, r)).pose(None, &mut skin);
        for i in 0..m.vertex_count {
            let d = m.posed_position(i, &skin, count) - c;
            assert!(d.dot(d).sqrt() <= r, "vertex {i} outside");
        }
    }
    // At the bind pose: as tight as a sphere around the cube's box is.
    let mut bind = [Mat34::IDENTITY; JOINTS];
    for (j, b) in bind.iter_mut().enumerate() {
        b.m[1][3] = j as f32;
    }
    let (c, r) = posed_sphere(&reach[..JOINTS], &bind).unwrap();
    let far = (0..m.vertex_count)
        .map(|i| (m.position(i) - c).dot(m.position(i) - c).sqrt())
        .fold(0.0, f32::max);
    assert!(r >= far && r <= far * 1.01, "{r} around {far}");
    assert_eq!(posed_sphere(&[None; 2], &bind), None);
}
