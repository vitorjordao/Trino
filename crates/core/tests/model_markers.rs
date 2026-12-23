//! Model markers and per-joint boxes through the `Renderer` a game holds
//! (issue #180): `inspect_model` is the one method a backend implements, and
//! `joint_world`, `marker_world` and `joint_bounds` are built on it and on
//! `pose_joints`. The recording renderer here is the same shape as a
//! backend's: it keeps the blob by `ModelId` and poses it with the core.

mod common;

use common::*;
use trino_core::{AnimRef, ClipId, Mat34, ModelId, Quat, Renderer, Transform3, Vec3};

const CUBE: ModelId = ModelId(7);

fn near(a: &Mat34, b: &Mat34) -> bool {
    a.m.iter()
        .flatten()
        .zip(b.m.iter().flatten())
        .all(|(x, y)| (x - y).abs() < 1e-4)
}

/// The two-joint rigged cube with a hand socket on the child joint, a hook
/// in model space, and a box for each joint.
fn renderer() -> Recorder {
    let mut blob = rigged_cube();
    let mut markers = 2u32.to_le_bytes().to_vec();
    for (joint, name, t) in [
        (1u8, "hand", [0.0, 0.5, 0.0]),
        (0xFF, "hook", [0.0, 3.0, 0.0]),
    ] {
        markers.push(joint);
        markers.push(name.len() as u8);
        markers.extend_from_slice(name.as_bytes());
        f32s(
            &mut markers,
            &[
                1.0, 0.0, 0.0, t[0], 0.0, 1.0, 0.0, t[1], 0.0, 0.0, 1.0, t[2],
            ],
        );
    }
    section(&mut blob, b"MRKR", &markers);
    let mut boxes = 1u32.to_le_bytes().to_vec();
    boxes.push(1);
    f32s(&mut boxes, &[-0.5, 0.0, -0.5, 0.5, 0.5, 0.5]);
    section(&mut blob, b"JBND", &boxes);
    let mut r = Recorder::new();
    r.add_mesh(CUBE, blob);
    r
}

#[test]
fn a_game_reads_a_marker_in_the_world_through_the_renderer() {
    let r = renderer();
    // `lift` at 0.5 s raises the child joint by 1.
    let lift = Some(AnimRef::new(ClipId::from_name("lift"), 0.5));
    let t = Transform3 {
        position: Vec3::new(10.0, 0.0, 0.0),
        rotation: Vec3::new(0.0, 0.7, 0.0),
        scale: Vec3::new(2.0, 2.0, 2.0),
    };
    let m = t.matrix();
    let hand = r.marker_world(CUBE, "hand", lift, &m).unwrap();
    // model * (the joint's posed matrix: up 1) * (the marker's matrix: up 0.5).
    let want = m
        .mul(&Mat34::from_trs(
            Vec3::new(0.0, 1.0, 0.0),
            Quat::IDENTITY,
            Vec3::ONE,
        ))
        .mul(&Mat34::from_trs(
            Vec3::new(0.0, 0.5, 0.0),
            Quat::IDENTITY,
            Vec3::ONE,
        ));
    assert!(near(&hand, &want), "{hand:?} vs {want:?}");
    // The point a thrown object starts from.
    let p = hand.transform_point(Vec3::ZERO);
    let d = p - m.transform_point(Vec3::new(0.0, 1.5, 0.0));
    assert!(d.dot(d) < 1e-8, "{p:?}");

    // With no animation: the rest pose.
    let rest = r.marker_world(CUBE, "hand", None, &m).unwrap();
    let want = m.mul(&Mat34::from_trs(
        Vec3::new(0.0, 0.5, 0.0),
        Quat::IDENTITY,
        Vec3::ONE,
    ));
    assert!(near(&rest, &want));

    // A marker in model space ignores the clip; an unknown name, an unknown
    // model and a renderer that keeps no mesh all say `None`.
    let hook = r.marker_world(CUBE, "hook", lift, &m).unwrap();
    assert!(near(
        &hook,
        &m.mul(&Mat34::from_trs(
            Vec3::new(0.0, 3.0, 0.0),
            Quat::IDENTITY,
            Vec3::ONE
        ))
    ));
    assert!(r.marker_world(CUBE, "nope", lift, &m).is_none());
    assert!(r.marker_world(ModelId(8), "hand", lift, &m).is_none());
}

#[test]
fn joint_world_and_joint_bounds_through_the_renderer() {
    let r = renderer();
    let lift = Some(AnimRef::new(ClipId::from_name("lift"), 0.5));
    let m = Transform3 {
        position: Vec3::new(1.0, 2.0, 3.0),
        ..Transform3::default()
    }
    .matrix();
    let j = r.joint_world(CUBE, 1, lift, &m).unwrap();
    assert!(near(
        &j,
        &m.mul(&Mat34::from_trs(
            Vec3::new(0.0, 1.0, 0.0),
            Quat::IDENTITY,
            Vec3::ONE
        ))
    ));
    let root = r.joint_world(CUBE, 0, lift, &m).unwrap();
    assert!(near(&root, &m), "the root joint does not move");
    assert!(r.joint_world(CUBE, 2, lift, &m).is_none(), "no third joint");
    assert!(r.joint_world(ModelId(8), 0, lift, &m).is_none());

    // The child's box, in the joint's own space: ride it with the joint.
    let (lo, hi) = r.joint_bounds(CUBE, 1).unwrap();
    assert_eq!(
        (lo, hi),
        (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 0.5, 0.5))
    );
    let top = j.transform_point(hi);
    let d = top - Vec3::new(1.5, 3.5, 3.5);
    assert!(d.dot(d) < 1e-8, "{top:?}");
    assert!(
        r.joint_bounds(CUBE, 0).is_none(),
        "no box baked for the root"
    );
    assert!(r.joint_bounds(ModelId(8), 1).is_none());
}
