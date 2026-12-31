//! CLI integration tests for `cargo xtask face check|list|shot` (issue #397).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn xtask() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_xtask"))
}

fn write_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        let data: Vec<u8> = std::iter::repeat_n(rgba, (w * h) as usize)
            .flatten()
            .collect();
        wr.write_image_data(&data).unwrap();
    }
    fs::write(path, out).unwrap();
}

/// Minimal valid skinned GLB with a head quad + 5 face joints.
fn write_head_glb(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bin: Vec<u8> = Vec::new();
    let push_f32 = |b: &mut Vec<u8>, s: &[f32]| {
        for v in s {
            b.extend_from_slice(&v.to_le_bytes());
        }
    };
    let pos_off = bin.len();
    push_f32(
        &mut bin,
        &[
            -0.08, 1.42, 0.08, 0.08, 1.42, 0.08, 0.08, 1.58, 0.08, -0.08, 1.58, 0.08,
        ],
    );
    let pos_len = bin.len() - pos_off;
    let norm_off = bin.len();
    push_f32(
        &mut bin,
        &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
    );
    let norm_len = bin.len() - norm_off;
    let idx_off = bin.len();
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_len = bin.len() - idx_off;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let j_off = bin.len();
    bin.extend_from_slice(&[0u8, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0]);
    let j_len = bin.len() - j_off;
    let w_off = bin.len();
    for _ in 0..4 {
        push_f32(&mut bin, &[1.0, 0.0, 0.0, 0.0]);
    }
    let w_len = bin.len() - w_off;
    let ibm_off = bin.len();
    let translations = [
        [0.0f32, 1.50, 0.0],
        [0.03, 1.52, 0.08],
        [-0.03, 1.52, 0.08],
        [0.03, 1.52, 0.08],
        [-0.03, 1.52, 0.08],
    ];
    for t in translations {
        push_f32(
            &mut bin,
            &[
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -t[0], -t[1], -t[2],
                1.0,
            ],
        );
    }
    let ibm_len = bin.len() - ibm_off;
    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0, 5]}}],
  "nodes": [
    {{"name": "head", "translation": [0, 1.5, 0], "children": [1, 2, 3, 4]}},
    {{"name": "leftEye", "translation": [0.03, 0.02, 0.08]}},
    {{"name": "rightEye", "translation": [-0.03, 0.02, 0.08]}},
    {{"name": "face_lid_up_l", "translation": [0.03, 0.02, 0.08]}},
    {{"name": "face_lid_up_r", "translation": [-0.03, 0.02, 0.08]}},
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
    {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-0.08, 1.42, 0.08], "max": [0.08, 1.58, 0.08]}},
    {{"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}},
    {{"bufferView": 3, "componentType": 5121, "count": 4, "type": "VEC4"}},
    {{"bufferView": 4, "componentType": 5126, "count": 4, "type": "VEC4"}},
    {{"bufferView": 5, "componentType": 5126, "count": 5, "type": "MAT4"}}
  ]
}}"#,
        bin.len()
    );
    let mut jb = json.into_bytes();
    while !jb.len().is_multiple_of(4) {
        jb.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + jb.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(jb.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&jb);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    fs::write(path, glb).unwrap();
}

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let assets = tmp.path().join("assets");
    write_head_glb(&assets.join("shared/models/hero.glb"));
    write_png(
        &assets.join("shared/sprites/hero_eyes.png"),
        32,
        32,
        [230, 230, 230, 255],
    );
    write_png(
        &assets.join("shared/sprites/hero_eyes_blink.png"),
        32,
        32,
        [140, 110, 90, 255],
    );
    write_png(
        &assets.join("shared/sprites/hero_mouth.png"),
        32,
        16,
        [210, 110, 110, 255],
    );
    write_png(
        &assets.join("shared/sprites/huge_eyes.png"),
        128,
        64,
        [200, 50, 50, 255],
    );
    fs::write(
        assets.join("manifest.toml"),
        r#"version = 1

[sprites.hero_eyes]
file = "sprites/hero_eyes.png"
formats = { n64 = "CI4" }

[sprites.hero_eyes_blink]
file = "sprites/hero_eyes_blink.png"
formats = { n64 = "CI4" }

[sprites.hero_mouth]
file = "sprites/hero_mouth.png"
formats = { n64 = "CI4" }

[sprites.huge_eyes]
file = "sprites/huge_eyes.png"
formats = { n64 = "RGBA5551" }

[models.hero]
file = "models/hero.glb"
skinning = "smooth4"
platforms = ["pc", "web"]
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
    eyes: { "neutral": "sprites/hero_eyes", "blink": "sprites/hero_eyes_blink" },
    mouth: { "neutral": "sprites/hero_mouth" },
)"#,
    )
    .unwrap();
    tmp
}

#[test]
fn face_check_validates_joints_sprites_required_names_and_n64_tmem() {
    let tmp = fixture();
    let dir = tmp.path().to_str().unwrap();

    // Clean check with JSON report
    let out = Command::new(xtask())
        .args(["face", "check", "hero", "--dir", dir, "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ok"], true);
    let face = &doc["faces"][0];
    assert_eq!(face["ok"], true);
    assert!(face["bytes"]["pc"].as_u64().unwrap() > 0);
    assert!(face["bytes"]["n64"].as_u64().unwrap() > 0);
    assert!(
        face["missing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("brow_up"))
    );
    assert!(
        face["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["fits_32_ci4"] == true)
    );

    // Oversized N64 cell fails TMEM check
    fs::write(
        tmp.path().join("assets/art/bad_tmem.face.ron"),
        r#"(
    model: "models/hero",
    eyes: { "neutral": "sprites/huge_eyes", "blink": "sprites/hero_eyes_blink" },
)"#,
    )
    .unwrap();
    let bad = Command::new(xtask())
        .args(["face", "check", "bad_tmem", "--dir", dir, "--json"])
        .output()
        .unwrap();
    assert!(!bad.status.success(), "oversized N64 cell must fail check");
    let bad_doc: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad_doc["ok"], false);
    assert!(
        bad_doc["faces"][0]["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap().contains("TMEM")),
        "{bad_doc}"
    );
}

#[test]
fn face_shot_renders_single_view_and_labeled_sheet_across_platforms() {
    let tmp = fixture();
    let dir = tmp.path().to_str().unwrap();

    // Single shot on PC with --expr and --look
    let single_png = tmp.path().join("single.png");
    let out = Command::new(xtask())
        .args([
            "face",
            "shot",
            "hero",
            "--dir",
            dir,
            "--expr",
            "joy=1,blink_l=0.5",
            "--look",
            "15,-5",
            "--platform",
            "pc",
            "--size",
            "128x128",
            "--out",
            single_png.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        if (stderr.contains("GPU unavailable") || stdout.contains("GPU unavailable"))
            && std::env::var("TRINO_REQUIRE_GPU").is_err()
        {
            return;
        }
        panic!("single face shot failed:\nstdout: {stdout}\nstderr: {stderr}");
    }
    assert!(single_png.exists());
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["tier"], "joints");
    assert_eq!(doc["width"], 128);
    assert_eq!(doc["height"], 128);

    // Sheet on PC (neutral + 3 poses = 4 tiles in 4x1 grid)
    let sheet_png = tmp.path().join("sheet.png");
    let out_sheet = Command::new(xtask())
        .args([
            "face",
            "shot",
            "hero",
            "--dir",
            dir,
            "--platform",
            "pc",
            "--size",
            "96x96",
            "--sheet",
            "--out",
            sheet_png.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out_sheet.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_sheet.stdout),
        String::from_utf8_lossy(&out_sheet.stderr)
    );
    let sdoc: serde_json::Value = serde_json::from_slice(&out_sheet.stdout).unwrap();
    assert_eq!(sdoc["sheet"], true);
    assert_eq!(sdoc["labels"].as_array().unwrap().len(), 4);
    assert_eq!(sdoc["width"], 96 * 4);
    assert_eq!(sdoc["height"], 96);

    // Console platform shot (N64 -> cells tier)
    let n64_png = tmp.path().join("n64.png");
    let out_n64 = Command::new(xtask())
        .args([
            "face",
            "shot",
            "hero",
            "--dir",
            dir,
            "--expr",
            "blink_l=1,blink_r=1",
            "--platform",
            "n64",
            "--out",
            n64_png.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out_n64.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_n64.stdout),
        String::from_utf8_lossy(&out_n64.stderr)
    );
    let ndoc: serde_json::Value = serde_json::from_slice(&out_n64.stdout).unwrap();
    assert_eq!(ndoc["tier"], "cells");
    assert!(n64_png.exists());
}
