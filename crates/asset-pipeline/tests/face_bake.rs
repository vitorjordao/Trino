//! Face baking tests (issue #397, ADR 0117): `assets/art/<name>.face.ron`
//! bakes per platform (poses on PC/Web, cells on N64/3DS, both on PC for its
//! console profiles), rides `ui::bake`, collects `face:` clip events from the
//! manifest, and bakes console cells even when the PC model has
//! `platforms = ["pc", "web"]`.

mod common;

use std::fs;
use std::path::Path;

use common::write_png;
use trino_asset_pipeline::{Manifest, Platform, face, ui};
use trino_core::anim::face::{HAS_CELLS, HAS_POSES};
use trino_core::{EventId, Expr, ExprId, FaceRig, SpriteId};

/// Write a tiny minimal valid GLB with joints `head`, `leftEye`, `rightEye`,
/// `face_lid_up_l`, `face_lid_up_r`.
fn write_head_glb(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // 3 positions (a triangle), 3 normals, 3 indices, 3 joints, 3 weights, 5 IBMs (5*64 bytes)
    let mut bin: Vec<u8> = Vec::new();
    let push_f32 = |b: &mut Vec<u8>, s: &[f32]| {
        for v in s {
            b.extend_from_slice(&v.to_le_bytes());
        }
    };
    let pos_off = bin.len();
    push_f32(&mut bin, &[0.0, 1.5, 0.1, 0.1, 1.5, 0.1, 0.0, 1.6, 0.1]);
    let pos_len = bin.len() - pos_off;

    let norm_off = bin.len();
    push_f32(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let norm_len = bin.len() - norm_off;

    let idx_off = bin.len();
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let j_off = bin.len();
    bin.extend_from_slice(&[0u8, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]);
    let j_len = bin.len() - j_off;

    let w_off = bin.len();
    push_f32(
        &mut bin,
        &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
    );
    let w_len = bin.len() - w_off;

    let ibm_off = bin.len();
    let translations = [
        [0.0f32, 1.5, 0.0],
        [0.03, 1.55, 0.08],
        [-0.03, 1.55, 0.08],
        [0.03, 1.55, 0.08],
        [-0.03, 1.55, 0.08],
    ];
    for t in translations {
        // column-major 4x4 inverse of translation(t)
        let m: [f32; 16] = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -t[0], -t[1], -t[2], 1.0,
        ];
        push_f32(&mut bin, &m);
    }
    let ibm_len = bin.len() - ibm_off;

    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0, 5]}}],
  "nodes": [
    {{"name": "head", "translation": [0, 1.5, 0], "children": [1, 2, 3, 4]}},
    {{"name": "leftEye", "translation": [0.03, 0.05, 0.08]}},
    {{"name": "rightEye", "translation": [-0.03, 0.05, 0.08]}},
    {{"name": "face_lid_up_l", "translation": [0.03, 0.05, 0.08]}},
    {{"name": "face_lid_up_r", "translation": [-0.03, 0.05, 0.08]}},
    {{"name": "mesh", "mesh": 0, "skin": 0}}
  ],
  "skins": [{{"joints": [0, 1, 2, 3, 4], "inverseBindMatrices": 5}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1, "JOINTS_0": 3, "WEIGHTS_0": 4}}, "indices": 2}}]}}],
  "buffers": [{{"byteLength": {}}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len}}},
    {{"buffer": 0, "byteOffset": {norm_off}, "byteLength": {norm_len}}},
    {{"buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len}}},
    {{"buffer": 0, "byteOffset": {j_off}, "byteLength": {j_len}}},
    {{"buffer": 0, "byteOffset": {w_off}, "byteLength": {w_len}}},
    {{"buffer": 0, "byteOffset": {ibm_off}, "byteLength": {ibm_len}}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 1.5, 0.1], "max": [0.1, 1.6, 0.1]}},
    {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR"}},
    {{"bufferView": 3, "componentType": 5121, "count": 3, "type": "VEC4"}},
    {{"bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC4"}},
    {{"bufferView": 5, "componentType": 5126, "count": 5, "type": "MAT4"}}
  ]
}}"#,
        bin.len()
    );
    let mut json_bytes = json.into_bytes();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    fs::write(path, glb).unwrap();
}

#[test]
fn face_bakes_per_platform_rides_ui_bake_and_collects_events() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let assets = root.join("assets");
    write_head_glb(&assets.join("shared/models/hero.glb"));
    write_png(
        &assets.join("shared/sprites/eyes_neutral.png"),
        32,
        32,
        [200, 200, 200, 255],
    );
    write_png(
        &assets.join("shared/sprites/eyes_blink.png"),
        32,
        32,
        [80, 80, 80, 255],
    );
    write_png(
        &assets.join("shared/sprites/mouth_neutral.png"),
        32,
        16,
        [200, 100, 100, 255],
    );

    fs::write(
        assets.join("manifest.toml"),
        r#"version = 1

[sprites.eyes_neutral]
file = "sprites/eyes_neutral.png"
formats = { n64 = "CI4" }

[sprites.eyes_blink]
file = "sprites/eyes_blink.png"
formats = { n64 = "CI4" }

[sprites.mouth_neutral]
file = "sprites/mouth_neutral.png"
formats = { n64 = "CI4" }

[models.hero]
file = "models/hero.glb"
skinning = "smooth4"
platforms = ["pc", "web"]
events.wave = [{ at = 0.2, name = "face:joy:0.8:0.15" }]
"#,
    )
    .unwrap();

    fs::create_dir_all(assets.join("art")).unwrap();
    fs::write(
        assets.join("art/hero.face.ron"),
        r#"(
    model: "models/hero",
    poses: {
        "blink_l": { "face_lid_up_l": (turn: (38, 0, 0)) },
        "blink_r": { "face_lid_up_r": (turn: (38, 0, 0)) },
        "joy": { "face_lid_up_l": (turn: (18, 0, 0)), "face_lid_up_r": (turn: (18, 0, 0)) },
    },
    gaze: (left: "leftEye", right: "rightEye", lid_up: ["face_lid_up_l", "face_lid_up_r"]),
    eyes: { "neutral": "sprites/eyes_neutral", "blink": "sprites/eyes_blink" },
    mouth: { "neutral": "sprites/mouth_neutral" },
)"#,
    )
    .unwrap();

    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();

    for platform in Platform::ALL {
        let blobs = ui::bake(root, &manifest, platform).unwrap();
        let entry = blobs
            .iter()
            .find(|b| b.logical == "face/hero")
            .unwrap_or_else(|| panic!("face/hero missing on {platform:?}"));
        let rig = FaceRig::parse(&entry.bytes).unwrap();
        let ev = rig.event(EventId::from_name("face:joy:0.8:0.15"));
        assert_eq!(ev, Some((Expr::JOY, 0.8, 0.15)));
        match platform {
            Platform::Pc => {
                assert_eq!(rig.flags(), HAS_POSES | HAS_CELLS);
                assert!(rig.has_pose(Expr::JOY));
                assert_eq!(
                    rig.eye_cell(ExprId::from_name("neutral")),
                    Some(SpriteId::from_path("sprites/eyes_neutral"))
                );
            }
            Platform::Web => {
                assert_eq!(rig.flags(), HAS_POSES);
                assert!(rig.has_pose(Expr::JOY));
                assert!(rig.eye_cell(ExprId::from_name("neutral")).is_none());
            }
            Platform::N64 | Platform::N3ds => {
                assert_eq!(rig.flags(), HAS_CELLS);
                assert_eq!(rig.joint_count(), 0);
                assert!(!rig.has_pose(Expr::JOY));
                assert_eq!(
                    rig.eye_cell(ExprId::from_name("neutral")),
                    Some(SpriteId::from_path("sprites/eyes_neutral"))
                );
            }
        }
    }

    // Bad sprite name fails bake with near candidate
    fs::write(
        assets.join("art/hero.face.ron"),
        r#"(model: "models/hero", eyes: { "neutral": "sprites/eyes_neutrall" })"#,
    )
    .unwrap();
    let err = face::bake_all(root, &manifest, Platform::Pc).unwrap_err();
    assert!(
        err.contains("eyes_neutrall") && err.contains("near:") && err.contains("eyes_neutral"),
        "{err}"
    );
}
