//! Pixel-level verification of `[models.*] mirror_x = true` (issue #171) on
//! every PC rendering path (native GPU T&L, native CPU T&L) and console
//! simulation profile (N64, 3DS).
//!
//! An asymmetric glTF card facing +Z (Blender Front view: blue on viewer's
//! left = -X, red on viewer's right = +X) draws mirrored without `mirror_x`
//! and matches Blender with `mirror_x = true`, with front-face culling on.

mod common;

use common::headless;
use trino_asset_pipeline::{Platform, bake_all, load_dir};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{Color, Material, ModelId, ModelParams, Renderer, Shading, Transform3, Vec3};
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
            if i <= n {
                out.push(T[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Asymmetric glTF card facing +Z (Blender Front view):
/// - x in [-1, 0]: blue (viewer's left in Blender Front view)
/// - x in [ 0, 1]: red  (viewer's right in Blender Front view)
fn write_asymmetric_card_gltf(path: &std::path::Path) {
    let positions: &[[f32; 3]] = &[
        // Left (blue) quad facing +Z (CCW in right-handed glTF)
        [-1.0, -0.8, 0.0],
        [0.0, -0.8, 0.0],
        [0.0, 0.8, 0.0],
        [-1.0, 0.8, 0.0],
        // Right (red) quad facing +Z
        [0.0, -0.8, 0.0],
        [1.0, -0.8, 0.0],
        [1.0, 0.8, 0.0],
        [0.0, 0.8, 0.0],
    ];
    let normals: &[[f32; 3]] = &[[0.0, 0.0, 1.0]; 8];
    let colors: &[[f32; 4]] = &[
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0, 1.0],
    ];
    let indices: &[u16] = &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];

    let mut buf = Vec::new();
    let push_f = |b: &mut Vec<u8>, s: &[f32]| {
        let off = b.len();
        for v in s {
            b.extend_from_slice(&v.to_le_bytes());
        }
        (off, b.len() - off)
    };
    let (p_off, p_len) = push_f(&mut buf, positions.as_flattened());
    let (n_off, n_len) = push_f(&mut buf, normals.as_flattened());
    let (c_off, c_len) = push_f(&mut buf, colors.as_flattened());
    let i_off = buf.len();
    for i in indices {
        buf.extend_from_slice(&i.to_le_bytes());
    }
    let i_len = buf.len() - i_off;
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }

    let json = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"name": "card", "mesh": 0}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1, "COLOR_0": 2}}, "indices": 3}}]}}],
  "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteOffset": {p_off}, "byteLength": {p_len}}},
    {{"buffer": 0, "byteOffset": {n_off}, "byteLength": {n_len}}},
    {{"buffer": 0, "byteOffset": {c_off}, "byteLength": {c_len}}},
    {{"buffer": 0, "byteOffset": {i_off}, "byteLength": {i_len}}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3", "min": [-1, -0.8, 0], "max": [1, 0.8, 0]}},
    {{"bufferView": 1, "componentType": 5126, "count": 8, "type": "VEC3"}},
    {{"bufferView": 2, "componentType": 5126, "count": 8, "type": "VEC4"}},
    {{"bufferView": 3, "componentType": 5123, "count": 12, "type": "SCALAR"}}
  ]
}}"#,
        len = buf.len(),
        data = b64(&buf),
    );
    std::fs::write(path, json).unwrap();
}

#[test]
fn asymmetric_gltf_draws_as_blender_shows_it_with_mirror_x_on_every_path() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("shared/models")).unwrap();
    write_asymmetric_card_gltf(&assets.join("shared/models/card.gltf"));
    std::fs::write(
        assets.join("manifest.toml"),
        r#"version = 1

[models.card_raw]
file = "models/card.gltf"

[models.card_mirrored]
file = "models/card.gltf"
mirror_x = true
"#,
    )
    .unwrap();

    let out = dir.path().join("out");
    bake_all(&assets, Platform::Pc, &out).unwrap();
    let loaded = load_dir(&out, None).unwrap();

    // Camera looking at the model's front (+Z face), matching Blender Front view.
    let cam = Camera3 {
        eye: Vec3::new(0.0, 0.0, 3.0),
        target: Vec3::ZERO,
        fov_y: 60.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    };
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: false,
        ..ModelParams::DEFAULT
    };
    let raw_id = ModelId::from_path("models/card_raw");
    let mir_id = ModelId::from_path("models/card_mirrored");

    // Probe all PC paths (native GPU T&L and native CPU T&L) and both console profiles.
    for (label, profile, hw_tnl) in [
        ("native GPU T&L", SimProfile::Native, true),
        ("native CPU T&L", SimProfile::Native, false),
        ("N64 profile", SimProfile::N64, false),
        ("3DS profile", SimProfile::N3ds, false),
    ] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        r.set_hw_tnl(hw_tnl);
        for m in &loaded.models {
            r.upload_mesh(ModelId(m.id), m.tmdl.clone());
        }
        let (w, h) = r.internal_size();
        let left_px = (w * 3 / 8, h / 2);
        let right_px = (w * 5 / 8, h / 2);

        // With `mirror_x = true`: blue on screen left, red on screen right
        // (matching Blender's Front view), front-facing (not back-face culled).
        r.begin_frame(Color::BLACK);
        r.set_camera(&cam);
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model(mir_id, &Transform3::default(), Material::VertexLit, &params);
        r.end_frame();
        // The draw took the path this pass names: the GPU's T&L or the
        // core's (the console profiles never take the GPU's).
        assert_eq!(
            r.stats().tnl.pc_gpu_draws,
            u32::from(hw_tnl),
            "{label}: T&L path"
        );
        let ml = r.read_pixel(left_px.0, left_px.1).unwrap();
        let mr = r.read_pixel(right_px.0, right_px.1).unwrap();
        assert!(
            ml.b > 200 && ml.r < 30,
            "{label} mirror_x=true left half must be blue (Blender left): {ml:?}"
        );
        assert!(
            mr.r > 200 && mr.b < 30,
            "{label} mirror_x=true right half must be red (Blender right): {mr:?}"
        );

        // Without `mirror_x`: draws mirrored (red on left, blue on right).
        r.begin_frame(Color::BLACK);
        r.set_camera(&cam);
        r.set_light(&DEFAULT_LIGHT);
        r.draw_model(raw_id, &Transform3::default(), Material::VertexLit, &params);
        r.end_frame();
        let rl = r.read_pixel(left_px.0, left_px.1).unwrap();
        let rr = r.read_pixel(right_px.0, right_px.1).unwrap();
        assert!(
            rl.r > 200 && rl.b < 30,
            "{label} mirror_x=false left half must be red (mirrored): {rl:?}"
        );
        assert!(
            rr.b > 200 && rr.r < 30,
            "{label} mirror_x=false right half must be blue (mirrored): {rr:?}"
        );
    }
}
