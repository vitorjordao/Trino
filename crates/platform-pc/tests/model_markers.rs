//! Model markers and joint boxes through the PC renderer (issue #180): a
//! glTF empty baked by the real pipeline, the model uploaded the way a host
//! does, and the `Renderer` a game holds asked for the empty's world matrix
//! at a clip time, headless, on every simulated profile.

mod common;

use common::headless;
use trino_asset_pipeline::{Platform, bake_all, load_dir};
use trino_core::{AnimRef, ClipId, Mat34, ModelId, Quat, Renderer, Transform3, Vec3};
use trino_platform_pc::SimProfile;

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let v = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= n {
                T[(v >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// `body` and an `arm` that turns 90 degrees about Z over one second, and
/// the empty `hand_socket` under the arm at (1, 0.5, 0).
fn write_arm(path: &std::path::Path) {
    let mut buf: Vec<u8> = Vec::new();
    let mut f = |vals: &[f32]| {
        for v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    f(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    for i in [0u16, 1, 2, 0] {
        buf.extend_from_slice(&i.to_le_bytes());
    }
    let h = std::f32::consts::FRAC_PI_4;
    let mut f = |vals: &[f32]| {
        for v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    f(&[0.0, 1.0]);
    f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, h.sin(), h.cos()]);
    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [0]}}],
  "nodes": [
    {{"name": "body", "mesh": 0, "children": [1]}},
    {{"name": "arm", "mesh": 0, "translation": [2.0, 0.0, 0.0], "children": [2]}},
    {{"name": "hand_socket", "translation": [1.0, 0.5, 0.0]}}
  ],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1}}, "indices": 2}}]}}],
  "animations": [{{"name": "wave",
    "samplers": [{{"input": 3, "output": 4, "interpolation": "LINEAR"}}],
    "channels": [{{"sampler": 0, "target": {{"node": 1, "path": "rotation"}}}}]}}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
    {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
    {{"buffer": 0, "byteOffset": 72, "byteLength": 6}},
    {{"buffer": 0, "byteOffset": 80, "byteLength": 8}},
    {{"buffer": 0, "byteOffset": 88, "byteLength": 32}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]}},
    {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}},
    {{"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}},
    {{"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC4"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

fn near(a: &Mat34, b: &Mat34) -> bool {
    a.m.iter()
        .flatten()
        .zip(b.m.iter().flatten())
        .all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn a_games_renderer_reports_a_hand_sockets_world_matrix_and_the_joint_boxes() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/models")).unwrap();
    write_arm(&assets.join("shared/models/arm.gltf"));
    std::fs::write(
        assets.join("manifest.toml"),
        r#"version = 1

[models.arm]
file = "models/arm.gltf"
once = ["wave"]
joint_bounds = true
"#,
    )
    .unwrap();
    let out = dir.path().join("out");
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let loaded = load_dir(&out, None).unwrap();
    let id = ModelId::from_path("models/arm");

    // The glTF's own numbers: the arm's node turned by the clip's last key
    // (90 degrees about Z), the socket under it, the draw's model matrix
    // outside.
    let h = std::f32::consts::FRAC_PI_4;
    let t = Transform3 {
        position: Vec3::new(4.0, -1.0, 2.0),
        rotation: Vec3::new(0.0, 0.5, 0.0),
        scale: Vec3::new(1.5, 1.5, 1.5),
    };
    let model = t.matrix();
    let arm = Mat34::from_trs(
        Vec3::new(2.0, 0.0, 0.0),
        Quat::new(0.0, 0.0, h.sin(), h.cos()),
        Vec3::ONE,
    );
    let socket = Mat34::from_trs(Vec3::new(1.0, 0.5, 0.0), Quat::IDENTITY, Vec3::ONE);
    let want = model.mul(&arm).mul(&socket);
    let wave = Some(AnimRef::new(ClipId::from_name("wave"), 1.0));

    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        for m in &loaded.models {
            r.upload_mesh(ModelId(m.id), m.tmdl.clone());
        }
        let got = r.marker_world(id, "hand_socket", wave, &model).unwrap();
        assert!(near(&got, &want), "{profile:?}: {got:?} vs {want:?}");
        // The arm's turn puts the socket's origin at (2 - 0.5, 1, 0) in the
        // model: the point a thrown object would start from.
        let at = Mat34::IDENTITY;
        let p = r
            .marker_world(id, "hand_socket", wave, &at)
            .unwrap()
            .transform_point(Vec3::ZERO);
        assert!(
            (p - Vec3::new(1.5, 1.0, 0.0)).dot(p - Vec3::new(1.5, 1.0, 0.0)) < 1e-6,
            "{p:?}"
        );
        assert!(r.marker_world(id, "nope", wave, &model).is_none());
        assert!(
            r.marker_world(ModelId(9), "hand_socket", wave, &model)
                .is_none()
        );

        // The empty is a joint of a node-animated file (index 2); the arm's
        // box is the triangle it owns, in the arm's own space.
        let joint = r.joint_world(id, 2, wave, &model).unwrap();
        assert!(near(&joint, &want));
        let (lo, hi) = r.joint_bounds(id, 1).unwrap();
        assert_eq!((lo, hi), (Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0)));
        let corner = r
            .joint_world(id, 1, wave, &model)
            .unwrap()
            .transform_point(hi);
        let expect = model.mul(&arm).transform_point(hi);
        assert!((corner - expect).dot(corner - expect) < 1e-6);
    }
}
