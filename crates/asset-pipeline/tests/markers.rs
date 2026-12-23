//! Model markers and per-joint bounds (issue #180): glTF empties baked into
//! `MRKR`, a box per joint into `JBND`, and a posed joint's or marker's world
//! matrix for a clip time and a model matrix, checked against what the glTF
//! says (the keyframes composed by hand, not by the engine's own pose code).

mod common;

use std::path::Path;

use common::Gltf;
use trino_asset_pipeline::{ModelOptions, bake_model};
use trino_core::render3d::tmdl_section;
use trino_core::{AnimRef, ClipId, Mat34, Mesh, Quat, Vec3};

const QY90: [f32; 4] = [0.0, 0.707_106_77, 0.0, 0.707_106_77];

/// A tilted rotation (about a skew axis) so the matrices are not trivial.
fn tilt(angle: f32) -> [f32; 4] {
    let (x, y, z) = (0.3f32, -0.5f32, 0.8f32);
    let n = (x * x + y * y + z * z).sqrt();
    let s = (angle * 0.5).sin() / n;
    [x * s, y * s, z * s, (angle * 0.5).cos()]
}

fn trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat34 {
    Mat34::from_trs(
        Vec3::new(t[0], t[1], t[2]),
        Quat::new(q[0], q[1], q[2], q[3]),
        Vec3::new(s[0], s[1], s[2]),
    )
}

fn near(a: &Mat34, b: &Mat34, tol: f32) -> bool {
    a.m.iter()
        .flatten()
        .zip(b.m.iter().flatten())
        .all(|(x, y)| (x - y).abs() <= tol)
}

fn mirror(m: &Mat34) -> Mat34 {
    // S * M * S for S = diag(-1, 1, 1).
    let mut o = *m;
    for (r, c) in [(0, 1), (0, 2), (0, 3), (1, 0), (2, 0)] {
        o.m[r][c] = -o.m[r][c];
    }
    o
}

/// The model matrix a game would draw with.
fn model_matrix() -> Mat34 {
    trs([5.0, 0.5, -2.0], tilt(1.1), [1.5, 1.5, 1.5])
}

/// A skinned two-bone model: `root` (a joint), `arm` (its child joint),
/// `hero` (the skinned mesh) and, optionally, two empties: `hand_socket`
/// under the arm bone and `sky_hook` at the scene root. The root moves and
/// the arm turns over keyframes at 0, 0.5 and 1 s.
fn write_rig(path: &Path, with_empties: bool) {
    let mut g = Gltf::new();
    let pos = g.f32s(
        "VEC3",
        &[
            0.1, 0.0, 0.2, 0.6, 0.1, 0.3, 0.3, 0.4, 0.1, // owned by the root
            1.5, 0.7, 0.2, 1.2, 1.3, -0.4, 1.9, 0.9, -0.1, // owned by the arm
        ],
    );
    let nrm = g.f32s("VEC3", &[0.0, 0.0, 1.0].repeat(6));
    let idx = g.u16s("SCALAR", &[0, 1, 2, 3, 4, 5]);
    let joints = g.u16s(
        "VEC4",
        &[
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0,
        ],
    );
    let weights = g.f32s("VEC4", &[1.0, 0.0, 0.0, 0.0].repeat(6));
    #[rustfmt::skip]
    let ibm = g.f32s("MAT4", &[
        1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0,  -0.3, 0.0, -0.1, 1.0,
        1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0,  -1.1, -0.5, 0.1, 1.0,
    ]);
    let times = g.f32s("SCALAR", &[0.0, 0.5, 1.0]);
    let root_t = g.f32s("VEC3", &[0.3, 0.0, 0.1, 0.9, 0.1, 0.7, 1.4, 0.0, 1.5]);
    let arm_r = g.f32s("VEC4", &[tilt(0.0), tilt(0.9), tilt(1.7)].concat());
    let (nodes, scene, arm_children) = if with_empties {
        (
            r#",
    {"name": "hand_socket", "translation": [0.5, 0.2, 0.1], "rotation": [0.0, 0.70710677, 0.0, 0.70710677]},
    {"name": "sky_hook", "translation": [0.0, 3.0, 0.0]}"#,
            "[0, 2, 4]",
            r#", "children": [3]"#,
        )
    } else {
        ("", "[0, 2]", "")
    };
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": {scene}}}],
"nodes": [
    {{"name": "root", "translation": [0.3, 0.0, 0.1], "children": [1]}},
    {{"name": "arm", "translation": [0.8, 0.5, -0.2]{arm_children}}},
    {{"name": "hero", "mesh": 0, "skin": 0}}{nodes}
],
"skins": [{{"joints": [0, 1], "inverseBindMatrices": {ibm}}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}, "JOINTS_0": {joints}, "WEIGHTS_0": {weights}}}, "indices": {idx}}}]}}],
"animations": [{{"name": "swing",
  "samplers": [
    {{"input": {times}, "output": {root_t}, "interpolation": "LINEAR"}},
    {{"input": {times}, "output": {arm_r}, "interpolation": "LINEAR"}}],
  "channels": [
    {{"sampler": 0, "target": {{"node": 0, "path": "translation"}}}},
    {{"sampler": 1, "target": {{"node": 1, "path": "rotation"}}}}]}}]"#
        ),
    );
}

/// The clips play once, so the time 1.0 is the last key, not the wrap to
/// the first.
fn opts() -> ModelOptions {
    ModelOptions {
        anim_fps: 20.0,
        once: vec!["swing".into(), "wave".into()],
        ..ModelOptions::default()
    }
}

/// `blob` without its first `tag` section (the bytes around it untouched).
fn without_section(blob: &[u8], tag: &[u8; 4]) -> Vec<u8> {
    let body = tmdl_section(blob, tag).expect("the section is there");
    let end = body.as_ptr() as usize - blob.as_ptr() as usize + body.len();
    let start = end - body.len() - 8;
    [&blob[..start], &blob[end..]].concat()
}

/// What the glTF says the hand socket's matrix is at the clip's keyframe
/// `k` (0, 0.5 or 1 s): the root's translation key, the arm's rotation key,
/// the socket's own transform, each under its parent.
fn expected_socket(k: usize) -> Mat34 {
    let root_t = [[0.3, 0.0, 0.1], [0.9, 0.1, 0.7], [1.4, 0.0, 1.5]][k];
    let arm_q = [tilt(0.0), tilt(0.9), tilt(1.7)][k];
    let root = trs(root_t, [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
    let arm = trs([0.8, 0.5, -0.2], arm_q, [1.0; 3]);
    let socket = trs([0.5, 0.2, 0.1], QY90, [1.0; 3]);
    root.mul(&arm).mul(&socket)
}

#[test]
fn a_hand_socket_follows_its_joint_through_a_clip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.gltf");
    write_rig(&path, true);
    let clip = ClipId::from_name("swing");
    let at = |t: f32| Some(AnimRef::new(clip, t));
    let m = model_matrix();

    for compress in [false, true] {
        let blob = bake_model(
            &path,
            &ModelOptions {
                anim_compression: compress.then(Default::default),
                ..opts()
            },
        )
        .unwrap();
        let mesh = Mesh::from_tmdl(&blob).unwrap();
        // The tolerance of ANMC (0.5 degrees, 2 mm) vs exact samples.
        let tol = if compress { 1.5e-2 } else { 2e-4 };

        // The glTF's own keyframes, at the keys the bake samples exactly.
        for (k, t) in [(0, 0.0), (1, 0.5), (2, 1.0)] {
            let want = expected_socket(k);
            let model_space = mesh.marker_world("hand_socket", at(t), &Mat34::IDENTITY);
            assert!(
                near(&model_space.unwrap(), &want, tol),
                "compress={compress} t={t}: {model_space:?} vs {want:?}"
            );
            let world = mesh.marker_world("hand_socket", at(t), &m).unwrap();
            assert!(
                near(&world, &m.mul(&want), tol * 4.0),
                "t={t} under a model matrix"
            );
        }

        // No animation: the rest pose, the same as the clip's first key (the
        // clip starts at the rest values).
        let rest = mesh
            .marker_world("hand_socket", None, &Mat34::IDENTITY)
            .unwrap();
        assert!(near(&rest, &expected_socket(0), 2e-4), "rest: {rest:?}");

        // The marker moves with the arm: two times, two places.
        let a = mesh.marker_world("hand_socket", at(0.0), &m).unwrap();
        let b = mesh.marker_world("hand_socket", at(1.0), &m).unwrap();
        assert!(!near(&a, &b, 0.1));
    }
}

#[test]
fn markers_list_the_empties_with_their_joints_and_skip_bones_meshes_and_armatures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.gltf");
    write_rig(&path, true);
    let blob = bake_model(&path, &opts()).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();

    assert_eq!(mesh.marker_count(), 2);
    let all: Vec<_> = mesh.markers().collect();
    assert_eq!(all.len(), 2);
    assert_eq!(
        all.iter().map(|k| k.name).collect::<Vec<_>>(),
        ["hand_socket", "sky_hook"],
        "scene order; the bones and the skinned mesh are not markers"
    );
    // Joints are in preorder: root 0, arm 1.
    assert_eq!(all[0].joint, Some(1));
    assert_eq!(all[1].joint, None);
    // The socket in the arm's space at rest is its own local transform;
    // the hook, under no joint, is in model space.
    assert!(near(
        &all[0].local,
        &trs([0.5, 0.2, 0.1], QY90, [1.0; 3]),
        1e-5
    ));
    assert!(near(
        &all[1].local,
        &trs([0.0, 3.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
        1e-6
    ));
    assert_eq!(mesh.marker("hand_socket"), Some(all[0]));
    assert_eq!(mesh.marker("nope"), None);
    assert_eq!(mesh.marker("root"), None, "a bone is a joint, not a marker");

    // A marker under no joint is `model * local`, whatever the clip says.
    let m = model_matrix();
    let hook = mesh
        .marker_world(
            "sky_hook",
            Some(AnimRef::new(ClipId::from_name("swing"), 0.7)),
            &m,
        )
        .unwrap();
    assert!(near(&hook, &m.mul(&all[1].local), 1e-6));
}

#[test]
fn a_model_without_empties_bakes_byte_for_byte_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (with, without) = (
        dir.path().join("with.gltf"),
        dir.path().join("without.gltf"),
    );
    write_rig(&with, true);
    write_rig(&without, false);
    let plain = bake_model(&without, &opts()).unwrap();
    assert!(tmdl_section(&plain, b"MRKR").is_none());
    assert!(tmdl_section(&plain, b"JBND").is_none());
    // The same model with its empties is that blob plus one section: nothing
    // else (the bounds, the clips, the skeleton) moved.
    let marked = bake_model(&with, &opts()).unwrap();
    assert!(tmdl_section(&marked, b"MRKR").is_some());
    assert_eq!(without_section(&marked, b"MRKR"), plain);
    assert!(Mesh::from_tmdl(&plain).unwrap().markers().next().is_none());
}

#[test]
fn mirror_x_mirrors_the_markers_like_the_joints() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.gltf");
    write_rig(&path, true);
    let raw = bake_model(&path, &opts()).unwrap();
    let mir = bake_model(
        &path,
        &ModelOptions {
            mirror_x: true,
            ..opts()
        },
    )
    .unwrap();
    let (raw, mir) = (
        Mesh::from_tmdl(&raw).unwrap(),
        Mesh::from_tmdl(&mir).unwrap(),
    );
    let clip = ClipId::from_name("swing");
    for name in ["hand_socket", "sky_hook"] {
        for anim in [
            None,
            Some(AnimRef::new(clip, 0.5)),
            Some(AnimRef::new(clip, 1.0)),
        ] {
            let r = raw.marker_world(name, anim, &Mat34::IDENTITY).unwrap();
            let k = mir.marker_world(name, anim, &Mat34::IDENTITY).unwrap();
            assert!(
                near(&k, &mirror(&r), 1e-4),
                "{name} {anim:?}: {k:?} vs {:?}",
                mirror(&r)
            );
        }
    }
}

#[test]
fn joint_bounds_are_opt_in_and_box_each_joints_vertices_in_its_space() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.gltf");
    write_rig(&path, true);
    let plain = bake_model(&path, &opts()).unwrap();
    assert!(tmdl_section(&plain, b"JBND").is_none(), "off by default");
    assert!(Mesh::from_tmdl(&plain).unwrap().joint_bounds(0).is_none());

    let blob = bake_model(
        &path,
        &ModelOptions {
            joint_bounds: true,
            ..opts()
        },
    )
    .unwrap();
    assert_eq!(
        without_section(&blob, b"JBND"),
        plain,
        "one section more, nothing else"
    );
    let mesh = Mesh::from_tmdl(&blob).unwrap();

    // The root owns the first triangle: bind-space positions minus the root's
    // bind translation (0.3, 0, 0.1). The arm owns the second: minus (1.1,
    // 0.5, -0.1).
    let close = |a: Vec3, b: [f32; 3]| {
        (a.x - b[0]).abs() < 1e-5 && (a.y - b[1]).abs() < 1e-5 && (a.z - b[2]).abs() < 1e-5
    };
    let (lo, hi) = mesh.joint_bounds(0).unwrap();
    assert!(close(lo, [-0.2, 0.0, 0.0]), "{lo:?}");
    assert!(close(hi, [0.3, 0.4, 0.2]), "{hi:?}");
    let (lo, hi) = mesh.joint_bounds(1).unwrap();
    assert!(close(lo, [0.1, 0.2, -0.3]), "{lo:?}");
    assert!(close(hi, [0.8, 0.8, 0.3]), "{hi:?}");
    assert!(mesh.joint_bounds(2).is_none(), "no such joint");

    // The box rides its joint: the arm's box corner at a clip key is the
    // posed arm matrix applied to it.
    let clip = ClipId::from_name("swing");
    let anim = Some(AnimRef::new(clip, 1.0));
    let arm = mesh.joint_world(1, anim, &Mat34::IDENTITY).unwrap();
    let root_t = trs([1.4, 0.0, 1.5], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
    let want = root_t.mul(&trs([0.8, 0.5, -0.2], tilt(1.7), [1.0; 3]));
    assert!(near(&arm, &want, 2e-4));

    // Static models have no joints to box: the bake says so.
    let tri = dir.path().join("tri.gltf");
    common::write_triangle_gltf(&tri);
    let err = bake_model(
        &tri,
        &ModelOptions {
            joint_bounds: true,
            ..ModelOptions::default()
        },
    )
    .unwrap_err();
    assert!(err.contains("joint_bounds needs a skeleton"), "{err}");
}

/// A static model with nested empties: `holder` (scaled) and `socket` under
/// it, plus a camera node that is not a marker.
fn write_static_with_empties(path: &Path) {
    let mut g = Gltf::new();
    let (pos, nrm) = common::triangle(&mut g);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    g.write(
        path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, 1, 3]}}],
"nodes": [
  {{"name": "tri", "mesh": 0}},
  {{"name": "holder", "translation": [0.0, 1.0, 0.0], "scale": [2.0, 2.0, 2.0], "children": [2]}},
  {{"name": "socket", "translation": [1.0, 2.0, 3.0], "rotation": [0.0, 0.70710677, 0.0, 0.70710677]}},
  {{"name": "cam", "camera": 0}}
],
"cameras": [{{"type": "perspective", "perspective": {{"yfov": 0.8, "znear": 0.1}}}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}}}, "indices": {idx}}}]}}]"#
        ),
    );
}

#[test]
fn a_static_model_keeps_its_empties_in_model_space() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("static.gltf");
    write_static_with_empties(&path);
    let blob = bake_model(&path, &ModelOptions::default()).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(mesh.joint_count(), 0);
    assert_eq!(
        mesh.markers()
            .map(|k| (k.name, k.joint))
            .collect::<Vec<_>>(),
        [("holder", None), ("socket", None)],
        "the mesh node and the camera are not markers"
    );
    let holder = trs([0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0; 3]);
    let socket = holder.mul(&trs([1.0, 2.0, 3.0], QY90, [1.0; 3]));
    assert!(near(
        &mesh.marker_world("socket", None, &Mat34::IDENTITY).unwrap(),
        &socket,
        1e-5
    ));
    let m = model_matrix();
    assert!(near(
        &mesh.marker_world("socket", None, &m).unwrap(),
        &m.mul(&socket),
        1e-4
    ));
    // A static model has no joint to ask about.
    assert!(mesh.joint_world(0, None, &m).is_none());
}

#[test]
fn a_node_animated_empty_is_a_joint_and_a_marker() {
    // `body` (mesh) with an animated child `arm` (mesh) and, under the arm, a
    // static empty `tip` at (1, 0, 0): at the end of the clip the arm has
    // turned 90 degrees about Z around (2, 0, 0), so the tip is at (2, 1, 0).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arm.gltf");
    let mut g = Gltf::new();
    let (pos, nrm) = common::triangle(&mut g);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    let times = g.f32s("SCALAR", &[0.0, 1.0]);
    let h = std::f32::consts::FRAC_PI_4;
    let rot = g.f32s("VEC4", &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, h.sin(), h.cos()]);
    g.write(
        &path,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0]}}],
"nodes": [
  {{"name": "body", "mesh": 0, "children": [1]}},
  {{"name": "arm", "mesh": 0, "translation": [2.0, 0.0, 0.0], "children": [2]}},
  {{"name": "tip", "translation": [1.0, 0.0, 0.0]}}
],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}}}, "indices": {idx}}}]}}],
"animations": [{{"name": "wave",
  "samplers": [{{"input": {times}, "output": {rot}, "interpolation": "LINEAR"}}],
  "channels": [{{"sampler": 0, "target": {{"node": 1, "path": "rotation"}}}}]}}]"#
        ),
    );
    let blob = bake_model(&path, &opts()).unwrap();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let tip = mesh.marker("tip").unwrap();
    assert_eq!(tip.joint, Some(2), "preorder: body, arm, tip");
    let end = Some(AnimRef::new(ClipId::from_name("wave"), 1.0));
    let w = mesh.marker_world("tip", end, &Mat34::IDENTITY).unwrap();
    let p = w.transform_point(Vec3::ZERO);
    assert!(
        (p - Vec3::new(2.0, 1.0, 0.0)).dot(p - Vec3::new(2.0, 1.0, 0.0)) < 1e-6,
        "{p:?}"
    );
    let start = mesh
        .marker_world(
            "tip",
            Some(AnimRef::new(ClipId::from_name("wave"), 0.0)),
            &Mat34::IDENTITY,
        )
        .unwrap();
    assert!((start.transform_point(Vec3::ZERO).x - 3.0).abs() < 1e-6);
}

#[test]
fn bad_markers_fail_the_bake_with_a_name() {
    let dir = tempfile::tempdir().unwrap();
    // Two empties with one name.
    let dup = dir.path().join("dup.gltf");
    let mut g = Gltf::new();
    let (pos, nrm) = common::triangle(&mut g);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    g.write(
        &dup,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, 1, 2]}}],
"nodes": [{{"name": "tri", "mesh": 0}}, {{"name": "hand"}}, {{"name": "hand"}}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}}}, "indices": {idx}}}]}}]"#
        ),
    );
    let err = bake_model(&dup, &ModelOptions::default()).unwrap_err();
    assert!(err.contains("two markers are called `hand`"), "{err}");

    // More than the format holds.
    let many = dir.path().join("many.gltf");
    let mut g = Gltf::new();
    let (pos, nrm) = common::triangle(&mut g);
    let idx = g.u16s("SCALAR", &[0, 1, 2]);
    let empties: Vec<String> = (0..65).map(|i| format!(r#"{{"name": "m{i}"}}"#)).collect();
    let list: Vec<String> = (1..=65).map(|i| i.to_string()).collect();
    g.write(
        &many,
        &format!(
            r#""scene": 0, "scenes": [{{"nodes": [0, {}]}}],
"nodes": [{{"name": "tri", "mesh": 0}}, {}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {pos}, "NORMAL": {nrm}}}, "indices": {idx}}}]}}]"#,
            list.join(", "),
            empties.join(", ")
        ),
    );
    let err = bake_model(&many, &ModelOptions::default()).unwrap_err();
    assert!(
        err.contains("65 markers exceed the engine limit of 64"),
        "{err}"
    );
}
