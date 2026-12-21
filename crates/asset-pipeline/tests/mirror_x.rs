//! `mirror_x = true` on `[models.*]` (issue #171): mirroring right-handed
//! glTF geometry, normals, winding, skeletons, inverse-bind matrices, clips,
//! root motion, bounds and collision meshes into Trino's left-handed world.

use std::path::Path;

use trino_asset_pipeline::{
    Manifest, ModelOptions, Platform, bake_all, bake_model, collision, load_dir,
};
use trino_core::anim::ClipTable;
use trino_core::physics::{MeshCollider, MeshInstance};
use trino_core::render3d::tmdl_section;
use trino_core::{AnimRef, ClipId, MAX_JOINTS, Mat34, Mesh, Vec3};

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let v = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= n {
                out.push(T[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn push_f32s(buf: &mut Vec<u8>, vals: &[f32]) {
    for v in vals {
        buf.extend_from_slice(&v.to_le_bytes());
    }
}

fn push_u16s(buf: &mut Vec<u8>, vals: &[u16]) {
    for v in vals {
        buf.extend_from_slice(&v.to_le_bytes());
    }
}

fn norm_quat(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
}

fn mirror_v3(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

fn dist(a: Vec3, b: Vec3) -> f32 {
    let d = a - b;
    (d.x * d.x + d.y * d.y + d.z * d.z).sqrt()
}

/// Asymmetric static glTF: a front-facing (+Z) quad split into a blue left
/// half (x in [-1, 0]) and red right half (x in [0, 1]), plus an asymmetric
/// green fin jutting out to x = +2 with an angled normal (0.6, 0.0, 0.8) and
/// a small back base so it has volume for `auto-hull`.
fn write_asymmetric_static_gltf(path: &Path) {
    // 10 vertices, each with a distinct color red/green/blue tag so we can pair
    // mirrored vs unmirrored vertices unambiguously even after vertex-cache
    // reordering.
    let positions: &[[f32; 3]] = &[
        // Left (blue) quad facing +Z (CCW in right-handed glTF)
        [-1.0, -0.5, 0.2],
        [0.0, -0.5, 0.2],
        [0.0, 0.5, 0.2],
        [-1.0, 0.5, 0.2],
        // Right (red) quad facing +Z
        [0.0, -0.5, 0.2],
        [1.0, -0.5, 0.2],
        [1.0, 0.5, 0.2],
        [0.0, 0.5, 0.2],
        // Asymmetric green fin on +X side, angled normal (0.6, 0.0, 0.8)
        [2.0, 0.25, -0.3],
        // Back anchor (gives 3D volume for auto-hull)
        [0.5, 0.0, -0.8],
    ];
    let normals: &[[f32; 3]] = &[
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [0.6, 0.0, 0.8],
        [0.0, 0.0, -1.0],
    ];
    let colors: &[[f32; 4]] = &[
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, 0.9, 1.0],
        [0.0, 0.0, 0.8, 1.0],
        [0.0, 0.0, 0.7, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.9, 0.0, 0.0, 1.0],
        [0.8, 0.0, 0.0, 1.0],
        [0.7, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.5, 0.5, 0.5, 1.0],
    ];
    let indices: &[u16] = &[
        0, 1, 2, 0, 2, 3, // left blue half
        4, 5, 6, 4, 6, 7, // right red half
        5, 8, 6, // asymmetric fin on +X
        0, 9, 5, // depth triangle for volume
    ];

    let mut buf = Vec::new();
    let pos_off = buf.len();
    for p in positions {
        push_f32s(&mut buf, p);
    }
    let pos_len = buf.len() - pos_off;

    let nrm_off = buf.len();
    for n in normals {
        push_f32s(&mut buf, n);
    }
    let nrm_len = buf.len() - nrm_off;

    let col_off = buf.len();
    for c in colors {
        push_f32s(&mut buf, c);
    }
    let col_len = buf.len() - col_off;

    let idx_off = buf.len();
    push_u16s(&mut buf, indices);
    let idx_len = buf.len() - idx_off;
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }

    let vc = positions.len();
    let ic = indices.len();
    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"name": "card", "mesh": 0}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1, "COLOR_0": 2}}, "indices": 3}}]}}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len}}},
    {{"buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len}}},
    {{"buffer": 0, "byteOffset": {col_off}, "byteLength": {col_len}}},
    {{"buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len}}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": {vc}, "type": "VEC3", "min": [-1.0, -0.5, -0.8], "max": [2.0, 0.5, 0.2]}},
    {{"bufferView": 1, "componentType": 5126, "count": {vc}, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5126, "count": {vc}, "type": "VEC4"}},
    {{"bufferView": 3, "componentType": 5123, "count": {ic}, "type": "SCALAR"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

/// Rigged, skinned, animated glTF with two joints (`root` -> `arm`),
/// non-identity rest poses and inverse-bind matrices, rigid AND smooth-weighted
/// asymmetric vertices, and 3-axis rotation + translation + non-uniform scale
/// animation channels.
fn write_skinned_animated_gltf(path: &Path) {
    // Bind pose:
    //   root: translation (0.3, 0.0, 0.1), identity rot, scale 1
    //   arm:  local translation (0.8, 0.5, -0.2), identity rot, scale 1
    //     -> world arm = (1.1, 0.5, -0.1)
    // Inverse bind matrices (column-major):
    //   IBM[0] = translate(-0.3, 0.0, -0.1)
    //   IBM[1] = translate(-1.1, -0.5, 0.1)
    let positions: &[[f32; 3]] = &[
        [0.1, 0.0, 0.2],  // v0: 100% root
        [0.6, 0.1, 0.3],  // v1: 100% root
        [0.8, 0.5, 0.0],  // v2: 50/50 root & arm
        [1.5, 0.7, 0.2],  // v3: 100% arm
        [1.2, 1.3, -0.4], // v4: 100% arm
        [1.9, 0.9, -0.1], // v5: 25% root / 75% arm
    ];
    let normals: &[[f32; 3]] = &[
        [0.0, 0.0, 1.0],
        [0.6, 0.0, 0.8],
        [0.0, 0.8, 0.6],
        [0.36, 0.48, 0.8],
        [-0.6, 0.8, 0.0],
        [0.8, 0.6, 0.0],
    ];
    let colors: &[[f32; 4]] = &[
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 1.0, 0.0, 1.0],
        [1.0, 0.0, 1.0, 1.0],
        [0.0, 1.0, 1.0, 1.0],
    ];
    let indices: &[u16] = &[0, 1, 2, 2, 3, 4, 3, 5, 4];
    let joints: &[[u16; 4]] = &[
        [0, 1, 0, 0],
        [0, 1, 0, 0],
        [0, 1, 0, 0],
        [1, 0, 0, 0],
        [1, 0, 0, 0],
        [1, 0, 0, 0],
    ];
    let weights: &[[f32; 4]] = &[
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.5, 0.5, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.75, 0.25, 0.0, 0.0],
    ];
    let ibm0: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, // col 0
        0.0, 1.0, 0.0, 0.0, // col 1
        0.0, 0.0, 1.0, 0.0, // col 2
        -0.3, 0.0, -0.1, 1.0, // col 3
    ];
    let ibm1: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, // col 0
        0.0, 1.0, 0.0, 0.0, // col 1
        0.0, 0.0, 1.0, 0.0, // col 2
        -1.1, -0.5, 0.1, 1.0, // col 3
    ];

    let times: &[f32] = &[0.0, 0.5, 1.0];
    // Root translates diagonally in XZ and turns about Y (tests root motion too).
    let root_t: &[[f32; 3]] = &[[0.3, 0.0, 0.1], [0.9, 0.1, 0.7], [1.4, 0.0, 1.5]];
    let root_r: &[[f32; 4]] = &[
        [0.0, 0.0, 0.0, 1.0],
        norm_quat([0.0, 0.25, 0.0, 0.968]),
        norm_quat([0.0, 0.5, 0.0, 0.866]),
    ];
    // Arm rotates in full 3D (x, y, z all non-zero) and scales non-uniformly.
    let arm_r: &[[f32; 4]] = &[
        [0.0, 0.0, 0.0, 1.0],
        norm_quat([0.35, -0.25, 0.4, 0.809]),
        norm_quat([-0.2, 0.45, -0.3, 0.817]),
    ];
    let arm_s: &[[f32; 3]] = &[[1.0, 1.0, 1.0], [1.2, 0.85, 1.1], [0.9, 1.15, 0.95]];

    let mut buf = Vec::new();
    let add_f32s = |buf: &mut Vec<u8>, slice: &[f32]| -> (usize, usize) {
        let off = buf.len();
        push_f32s(buf, slice);
        (off, buf.len() - off)
    };
    let (pos_off, pos_len) = add_f32s(&mut buf, positions.as_flattened());
    let (nrm_off, nrm_len) = add_f32s(&mut buf, normals.as_flattened());
    let (col_off, col_len) = add_f32s(&mut buf, colors.as_flattened());
    let idx_off = buf.len();
    push_u16s(&mut buf, indices);
    let idx_len = buf.len() - idx_off;
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
    let jnt_off = buf.len();
    push_u16s(&mut buf, joints.as_flattened());
    let jnt_len = buf.len() - jnt_off;
    let (wgt_off, wgt_len) = add_f32s(&mut buf, weights.as_flattened());
    let ibm_off = buf.len();
    push_f32s(&mut buf, &ibm0);
    push_f32s(&mut buf, &ibm1);
    let ibm_len = buf.len() - ibm_off;
    let (t_off, t_len) = add_f32s(&mut buf, times);
    let (rt_off, rt_len) = add_f32s(&mut buf, root_t.as_flattened());
    let (rr_off, rr_len) = add_f32s(&mut buf, root_r.as_flattened());
    let (ar_off, ar_len) = add_f32s(&mut buf, arm_r.as_flattened());
    let (as_off, as_len) = add_f32s(&mut buf, arm_s.as_flattened());

    let vc = positions.len();
    let ic = indices.len();
    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0, 2]}}],
  "nodes": [
    {{"name": "root", "translation": [0.3, 0.0, 0.1], "children": [1]}},
    {{"name": "arm", "translation": [0.8, 0.5, -0.2]}},
    {{"name": "hero", "mesh": 0, "skin": 0}}
  ],
  "skins": [{{"joints": [0, 1], "inverseBindMatrices": 6}}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{"POSITION": 0, "NORMAL": 1, "COLOR_0": 2, "JOINTS_0": 4, "WEIGHTS_0": 5}},
      "indices": 3
    }}]
  }}],
  "animations": [{{
    "name": "swing",
    "samplers": [
      {{"input": 7, "output": 8, "interpolation": "LINEAR"}},
      {{"input": 7, "output": 9, "interpolation": "LINEAR"}},
      {{"input": 7, "output": 10, "interpolation": "LINEAR"}},
      {{"input": 7, "output": 11, "interpolation": "LINEAR"}}
    ],
    "channels": [
      {{"sampler": 0, "target": {{"node": 0, "path": "translation"}}}},
      {{"sampler": 1, "target": {{"node": 0, "path": "rotation"}}}},
      {{"sampler": 2, "target": {{"node": 1, "path": "rotation"}}}},
      {{"sampler": 3, "target": {{"node": 1, "path": "scale"}}}}
    ]
  }}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len}}},
    {{"buffer": 0, "byteOffset": {nrm_off}, "byteLength": {nrm_len}}},
    {{"buffer": 0, "byteOffset": {col_off}, "byteLength": {col_len}}},
    {{"buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len}}},
    {{"buffer": 0, "byteOffset": {jnt_off}, "byteLength": {jnt_len}}},
    {{"buffer": 0, "byteOffset": {wgt_off}, "byteLength": {wgt_len}}},
    {{"buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len}}},
    {{"buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len}}},
    {{"buffer": 0, "byteOffset": {rt_off}, "byteLength": {rt_len}}},
    {{"buffer": 0, "byteOffset": {rr_off}, "byteLength": {rr_len}}},
    {{"buffer": 0, "byteOffset": {ar_off}, "byteLength": {ar_len}}},
    {{"buffer": 0, "byteOffset": {as_off}, "byteLength": {as_len}}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": {vc}, "type": "VEC3", "min": [0.1, 0.0, -0.4], "max": [1.9, 1.3, 0.3]}},
    {{"bufferView": 1, "componentType": 5126, "count": {vc}, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5126, "count": {vc}, "type": "VEC4"}},
    {{"bufferView": 3, "componentType": 5123, "count": {ic}, "type": "SCALAR"}},
    {{"bufferView": 4, "componentType": 5123, "count": {vc}, "type": "VEC4"}},
    {{"bufferView": 5, "componentType": 5126, "count": {vc}, "type": "VEC4"}},
    {{"bufferView": 6, "componentType": 5126, "count": 2, "type": "MAT4"}},
    {{"bufferView": 7, "componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [1.0]}},
    {{"bufferView": 8, "componentType": 5126, "count": 3, "type": "VEC3"}},
    {{"bufferView": 9, "componentType": 5126, "count": 3, "type": "VEC4"}},
    {{"bufferView": 10, "componentType": 5126, "count": 3, "type": "VEC4"}},
    {{"bufferView": 11, "componentType": 5126, "count": 3, "type": "VEC3"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

/// Rigid-part (node-animated, no skin) glTF with a parent and rotated child.
fn write_node_animated_gltf(path: &Path) {
    let positions: &[[f32; 3]] = &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.2], [0.2, 1.0, 0.0]];
    let normals: &[[f32; 3]] = &[[0.0, 0.0, 1.0]; 3];
    let indices: &[u16] = &[0, 1, 2];
    let times: &[f32] = &[0.0, 1.0];
    let rots: &[[f32; 4]] = &[[0.0, 0.0, 0.0, 1.0], norm_quat([0.2, 0.4, 0.3, 0.843])];
    let trans: &[[f32; 3]] = &[[1.5, 0.2, 0.0], [2.2, 0.6, -0.5]];

    let mut buf = Vec::new();
    let add = |buf: &mut Vec<u8>, s: &[f32]| -> (usize, usize) {
        let off = buf.len();
        push_f32s(buf, s);
        (off, buf.len() - off)
    };
    let (p_off, p_len) = add(&mut buf, positions.as_flattened());
    let (n_off, n_len) = add(&mut buf, normals.as_flattened());
    let i_off = buf.len();
    push_u16s(&mut buf, indices);
    let i_len = buf.len() - i_off;
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
    let (t_off, t_len) = add(&mut buf, times);
    let (r_off, r_len) = add(&mut buf, rots.as_flattened());
    let (tr_off, tr_len) = add(&mut buf, trans.as_flattened());

    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [
    {{"name": "body", "mesh": 0, "children": [1]}},
    {{"name": "limb", "mesh": 0, "translation": [1.5, 0.2, 0.0]}}
  ],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1}}, "indices": 2}}]}}],
  "animations": [{{
    "name": "wave",
    "samplers": [
      {{"input": 3, "output": 4, "interpolation": "LINEAR"}},
      {{"input": 3, "output": 5, "interpolation": "LINEAR"}}
    ],
    "channels": [
      {{"sampler": 0, "target": {{"node": 1, "path": "rotation"}}}},
      {{"sampler": 1, "target": {{"node": 1, "path": "translation"}}}}
    ]
  }}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": {p_off}, "byteLength": {p_len}}},
    {{"buffer": 0, "byteOffset": {n_off}, "byteLength": {n_len}}},
    {{"buffer": 0, "byteOffset": {i_off}, "byteLength": {i_len}}},
    {{"buffer": 0, "byteOffset": {t_off}, "byteLength": {t_len}}},
    {{"buffer": 0, "byteOffset": {r_off}, "byteLength": {r_len}}},
    {{"buffer": 0, "byteOffset": {tr_off}, "byteLength": {tr_len}}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0.2]}},
    {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}},
    {{"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [1.0]}},
    {{"bufferView": 4, "componentType": 5126, "count": 2, "type": "VEC4"}},
    {{"bufferView": 5, "componentType": 5126, "count": 2, "type": "VEC3"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

#[test]
fn asymmetric_static_gltf_mirrors_positions_normals_winding_bounds_and_collision() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    let shared = assets.join("shared/models");
    std::fs::create_dir_all(&shared).unwrap();
    let gltf_path = shared.join("card.gltf");
    write_asymmetric_static_gltf(&gltf_path);

    // Manifest with default (absent), explicit false, and explicit true + collision.
    std::fs::write(
        assets.join("manifest.toml"),
        r#"version = 1

[models.card_default]
file = "models/card.gltf"
collision = "visual"

[models.card_false]
file = "models/card.gltf"
mirror_x = false

[models.card_mirrored]
file = "models/card.gltf"
mirror_x = true
collision = "visual"

[models.card_hull]
file = "models/card.gltf"
mirror_x = true
collision = "auto-hull"
"#,
    )
    .unwrap();

    let out = dir.path().join("out");
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let loaded = load_dir(&out, None).unwrap();
    let blob_of = |logical: &str| {
        let id = trino_core::asset_id(logical);
        loaded
            .models
            .iter()
            .find(|m| m.id == id)
            .expect(logical)
            .tmdl
            .clone()
    };
    let raw_blob = blob_of("models/card_default");
    let false_blob = blob_of("models/card_false");
    let mir_blob = blob_of("models/card_mirrored");

    // Default (key absent) stays byte-identical to `mirror_x = false`.
    assert_eq!(raw_blob, false_blob);
    assert_ne!(raw_blob, mir_blob);

    let raw = Mesh::from_tmdl(&raw_blob).unwrap();
    let mir = Mesh::from_tmdl(&mir_blob).unwrap();
    assert_eq!(raw.vertex_count, mir.vertex_count);
    assert_eq!(raw.index_count, mir.index_count);

    // Pair every vertex by its unique color and check position + normal mirroring.
    for i in 0..raw.vertex_count {
        let c = raw.color(i);
        let j = (0..mir.vertex_count)
            .find(|&k| mir.color(k) == c)
            .expect("same vertex color in mirrored mesh");
        assert!(
            dist(mir.position(j), mirror_v3(raw.position(i))) < 1e-5,
            "pos {i}: {:?} vs {:?}",
            mir.position(j),
            raw.position(i)
        );
        assert!(
            dist(mir.normal(j), mirror_v3(raw.normal(i))) < 1e-5,
            "normal {i}: {:?} vs {:?}",
            mir.normal(j),
            raw.normal(i)
        );
    }

    // Check triangle winding: every mirrored triangle's geometric face normal
    // `(v1 - v0) × (v2 - v0)` must equal `S * raw_face_normal` (outward faces
    // stay outward, matching front-face culling).
    let raw_tris: Vec<([trino_core::Color; 3], Vec3)> = (0..raw.index_count / 3)
        .map(|t| {
            let [a, b, c] = [
                raw.index(t * 3) as usize,
                raw.index(t * 3 + 1) as usize,
                raw.index(t * 3 + 2) as usize,
            ];
            let mut cols = [raw.color(a), raw.color(b), raw.color(c)];
            cols.sort_by_key(|x| (x.r, x.g, x.b, x.a));
            let n = (raw.position(b) - raw.position(a))
                .cross(raw.position(c) - raw.position(a))
                .normalized();
            (cols, n)
        })
        .collect();
    for t in 0..mir.index_count / 3 {
        let [a, b, c] = [
            mir.index(t * 3) as usize,
            mir.index(t * 3 + 1) as usize,
            mir.index(t * 3 + 2) as usize,
        ];
        let mut cols = [mir.color(a), mir.color(b), mir.color(c)];
        cols.sort_by_key(|x| (x.r, x.g, x.b, x.a));
        let n = (mir.position(b) - mir.position(a))
            .cross(mir.position(c) - mir.position(a))
            .normalized();
        let (_, raw_n) = raw_tris
            .iter()
            .find(|(rc, _)| *rc == cols)
            .expect("matching triangle");
        assert!(
            dist(n, mirror_v3(*raw_n)) < 1e-5,
            "triangle {t} winding flipped wrong: got {n:?}, expected {:?}",
            mirror_v3(*raw_n)
        );
    }

    // Bounds (BNDS) and AABB flip X cleanly.
    let (rc, rr) = raw.bounds().unwrap();
    let (mc, mr) = mir.bounds().unwrap();
    assert!(dist(mc, mirror_v3(rc)) < 1e-4, "{mc:?} vs {rc:?}");
    assert!((mr - rr).abs() < 1e-4, "{mr} vs {rr}");
    let (rmin, rmax) = raw.aabb().unwrap();
    let (mmin, mmax) = mir.aabb().unwrap();
    assert!((mmin.x - (-rmax.x)).abs() < 1e-5);
    assert!((mmax.x - (-rmin.x)).abs() < 1e-5);
    assert!((mmin.y - rmin.y).abs() < 1e-5 && (mmax.z - rmax.z).abs() < 1e-5);

    // Collision meshes follow `mirror_x` too (both `visual` and `auto-hull`).
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let cols = collision::bake_all(&assets, &manifest, Platform::Pc).unwrap();
    let col_of = |name: &str| {
        let m = cols.iter().find(|c| c.model == name).unwrap();
        MeshCollider::parse(&m.bytes).unwrap()
    };
    let raw_col = col_of("models/card_default");
    let mir_col = col_of("models/card_mirrored");
    let hull_col = col_of("models/card_hull");
    // Unmirrored fin sits at x = +2; mirrored fin sits at x = -2.
    assert!((raw_col.bounds().max.x - 2.0).abs() < 1e-4);
    assert!((mir_col.bounds().min.x - (-2.0)).abs() < 1e-4);
    assert!((mir_col.bounds().max.x - 1.0).abs() < 1e-4);
    assert!((hull_col.bounds().min.x - (-2.0)).abs() < 1e-4);
    assert!((hull_col.bounds().max.x - 1.0).abs() < 1e-4);
    // Raycast against the fin: hits at x = -1.5 on the mirrored collider and
    // misses there on the unmirrored collider.
    let hit_mir = MeshInstance::new(mir_col, Mat34::IDENTITY).raycast(
        Vec3::new(-1.5, 0.1, 2.0),
        Vec3::new(0.0, 0.0, -1.0),
        10.0,
    );
    let hit_raw = MeshInstance::new(raw_col, Mat34::IDENTITY).raycast(
        Vec3::new(-1.5, 0.1, 2.0),
        Vec3::new(0.0, 0.0, -1.0),
        10.0,
    );
    assert!(
        hit_mir.is_some(),
        "mirrored collider must hit the fin at -X"
    );
    assert!(hit_raw.is_none(), "unmirrored collider has no fin at -X");
}

#[test]
fn rigged_and_skinned_animated_gltf_mirrors_at_three_sampled_times() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("skinned.gltf");
    write_skinned_animated_gltf(&path);

    for (smooth, compress) in [(false, false), (true, false), (true, true)] {
        let base_opts = ModelOptions {
            anim_fps: 20.0,
            smooth,
            anim_compression: compress.then(Default::default),
            root_motion: vec!["swing".into()],
            ..ModelOptions::default()
        };
        let raw_blob = bake_model(&path, &base_opts).unwrap();
        let mir_blob = bake_model(
            &path,
            &ModelOptions {
                mirror_x: true,
                ..base_opts
            },
        )
        .unwrap();

        let raw = Mesh::from_tmdl(&raw_blob).unwrap();
        let mir = Mesh::from_tmdl(&mir_blob).unwrap();
        assert_eq!(raw.joint_count(), 2);
        assert_eq!(mir.joint_count(), 2);
        assert_eq!(raw.vertex_count, mir.vertex_count);

        // Pair vertices by unique color (vertex-cache reordering may permute
        // indices differently after winding swap).
        let pair: Vec<usize> = (0..raw.vertex_count)
            .map(|i| {
                let c = raw.color(i);
                (0..mir.vertex_count)
                    .find(|&k| mir.color(k) == c)
                    .expect("same vertex color")
            })
            .collect();

        // Bind pose plus three sampled clip times (start, mid-frame
        // interpolated, late interpolated).
        let clip_id = ClipId::from_name("swing");
        let tol = if compress { 6e-3 } else { 1e-3 };
        let samples = [
            None,
            Some(AnimRef::new(clip_id, 0.0)),
            Some(AnimRef::new(clip_id, 0.37)),
            Some(AnimRef::new(clip_id, 0.85)),
        ];
        let mut raw_skin = [Mat34::IDENTITY; MAX_JOINTS];
        let mut mir_skin = [Mat34::IDENTITY; MAX_JOINTS];
        for anim in samples {
            let rn = raw.pose(anim, &mut raw_skin);
            let mn = mir.pose(anim, &mut mir_skin);
            assert_eq!(rn, mn);
            for (i, &j) in pair.iter().enumerate() {
                let rp = raw.posed_position(i, &raw_skin, rn);
                let mp = mir.posed_position(j, &mir_skin, mn);
                assert!(
                    dist(mp, mirror_v3(rp)) < tol,
                    "smooth={smooth} compress={compress} anim={anim:?} v{i}: got {mp:?}, expected {:?}",
                    mirror_v3(rp)
                );
                let rnm = raw.posed_normal(i, &raw_skin, rn).normalized();
                let mnm = mir.posed_normal(j, &mir_skin, mn).normalized();
                assert!(
                    dist(mnm, mirror_v3(rnm)) < tol * 2.0,
                    "smooth={smooth} compress={compress} anim={anim:?} normal v{i}: got {mnm:?}, expected {:?}",
                    mirror_v3(rnm)
                );
            }
        }

        // Root motion track (`ROOT`): x and yaw negate, z stays.
        let raw_root = ClipTable::roots(tmdl_section(&raw_blob, b"ROOT").unwrap())
            .unwrap()
            .root_of(clip_id)
            .unwrap();
        let mir_root = ClipTable::roots(tmdl_section(&mir_blob, b"ROOT").unwrap())
            .unwrap()
            .root_of(clip_id)
            .unwrap();
        for t in [0.0f32, 0.37, 0.85] {
            let r = raw_root.at(t);
            let m = mir_root.at(t);
            assert!(
                (m.x - (-r.x)).abs() < 1e-4,
                "root x at {t}: {} vs -{}",
                m.x,
                r.x
            );
            assert!(
                (m.z - r.z).abs() < 1e-4,
                "root z at {t}: {} vs {}",
                m.z,
                r.z
            );
            assert!(
                (m.yaw - (-r.yaw)).abs() < 1e-4,
                "root yaw at {t}: {} vs -{}",
                m.yaw,
                r.yaw
            );
        }

        // Bounds over every animated frame mirror X cleanly.
        let (rc, rr) = raw.bounds().unwrap();
        let (mc, mr) = mir.bounds().unwrap();
        assert!(dist(mc, mirror_v3(rc)) < tol * 2.0, "{mc:?} vs {rc:?}");
        assert!((mr - rr).abs() < tol * 2.0, "{mr} vs {rr}");
    }
}

#[test]
fn node_animated_gltf_mirrors_at_three_sampled_times() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("node_anim.gltf");
    write_node_animated_gltf(&path);

    let raw_blob = bake_model(
        &path,
        &ModelOptions {
            anim_fps: 20.0,
            ..ModelOptions::default()
        },
    )
    .unwrap();
    let mir_blob = bake_model(
        &path,
        &ModelOptions {
            anim_fps: 20.0,
            mirror_x: true,
            ..ModelOptions::default()
        },
    )
    .unwrap();

    let raw = Mesh::from_tmdl(&raw_blob).unwrap();
    let mir = Mesh::from_tmdl(&mir_blob).unwrap();
    assert_eq!(raw.joint_count(), 2);
    assert_eq!(mir.joint_count(), 2);

    // Pair vertices by mirrored bind position + joint.
    let pair: Vec<usize> = (0..raw.vertex_count)
        .map(|i| {
            let want = mirror_v3(raw.position(i));
            (0..mir.vertex_count)
                .find(|&k| dist(mir.position(k), want) < 1e-5)
                .expect("matching vertex")
        })
        .collect();

    let clip_id = ClipId::from_name("wave");
    let mut raw_skin = [Mat34::IDENTITY; MAX_JOINTS];
    let mut mir_skin = [Mat34::IDENTITY; MAX_JOINTS];
    for t in [0.0f32, 0.33, 0.9] {
        let anim = Some(AnimRef::new(clip_id, t));
        let rn = raw.pose(anim, &mut raw_skin);
        let mn = mir.pose(anim, &mut mir_skin);
        for (i, &j) in pair.iter().enumerate() {
            let rp = raw.posed_position(i, &raw_skin, rn);
            let mp = mir.posed_position(j, &mir_skin, mn);
            assert!(
                dist(mp, mirror_v3(rp)) < 1e-3,
                "t={t} v{i}: got {mp:?}, expected {:?}",
                mirror_v3(rp)
            );
        }
    }
}

#[test]
fn fake_objects_ignore_mirror_x() {
    // A `.prim.ron` is built in the engine's own frame: there is no glTF
    // handedness to convert, so the key leaves it alone (a ramp keeps
    // climbing the way the editor's preview shows it).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ramp.prim.ron");
    std::fs::write(
        &path,
        "(shape: Ramp(size: (2.0, 1.0, 3.0)), color: (170, 170, 180, 255), pivot: Bottom)",
    )
    .unwrap();
    let plain = bake_model(&path, &ModelOptions::default()).unwrap();
    let keyed = bake_model(
        &path,
        &ModelOptions {
            mirror_x: true,
            ..ModelOptions::default()
        },
    )
    .unwrap();
    assert_eq!(plain, keyed);
}

#[test]
fn a_pose_exported_from_a_mirrored_model_is_not_mirrored_again() {
    // `model pose` writes the baked (already mirrored) pose as a glTF in
    // the engine's frame and declares it without `mirror_x`: the static
    // model stands where the animated one does.
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/models")).unwrap();
    let source = assets.join("shared/models/hero.gltf");
    write_skinned_animated_gltf(&source);
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[models.hero]\nfile = \"models/hero.gltf\"\nanim_fps = 20\nmirror_x = true\n",
    )
    .unwrap();

    let time = 0.37;
    let export = trino_asset_pipeline::anim::export_pose(
        &assets,
        "models/hero",
        Some("swing"),
        time,
        "hero_pose",
    )
    .unwrap();
    assert!(export.manifest_changed);
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    assert!(manifest.models["hero"].mirror_x);
    assert!(
        !manifest.models["hero_pose"].mirror_x,
        "the pose is already in the engine's frame"
    );

    // The animated model's pose, mirrored once by its bake.
    let hero_blob = bake_model(&source, &manifest.models["hero"].options()).unwrap();
    let hero = Mesh::from_tmdl(&hero_blob).unwrap();
    let mut skin = [Mat34::IDENTITY; MAX_JOINTS];
    let n = hero.pose(
        Some(AnimRef::new(ClipId::from_name("swing"), time)),
        &mut skin,
    );
    // The master's pose, unmirrored: the reference the mirror is held to.
    let raw_blob = bake_model(
        &source,
        &ModelOptions {
            anim_fps: 20.0,
            ..ModelOptions::default()
        },
    )
    .unwrap();
    let raw = Mesh::from_tmdl(&raw_blob).unwrap();
    let mut raw_skin = [Mat34::IDENTITY; MAX_JOINTS];
    let rn = raw.pose(
        Some(AnimRef::new(ClipId::from_name("swing"), time)),
        &mut raw_skin,
    );

    let pose_blob = bake_model(
        &assets.join(&export.file),
        &manifest.models["hero_pose"].options(),
    )
    .unwrap();
    let pose = Mesh::from_tmdl(&pose_blob).unwrap();
    assert_eq!(pose.joint_count(), 0, "a pose is a static model");
    assert_eq!(pose.vertex_count, hero.vertex_count);
    for i in 0..hero.vertex_count {
        let c = hero.color(i);
        let want = hero.posed_position(i, &skin, n);
        let k = (0..pose.vertex_count)
            .find(|&k| pose.color(k) == c)
            .expect("same vertex color in the pose");
        assert!(
            dist(pose.position(k), want) < 1e-4,
            "v{i}: pose {:?}, animated model {want:?}",
            pose.position(k)
        );
        let r = (0..raw.vertex_count)
            .find(|&r| raw.color(r) == c)
            .expect("same vertex color in the master");
        let master = mirror_v3(raw.posed_position(r, &raw_skin, rn));
        assert!(
            dist(pose.position(k), master) < 1e-3,
            "v{i}: pose {:?}, the master's pose mirrored {master:?}",
            pose.position(k)
        );
    }
}
