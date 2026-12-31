//! Character texture tools end to end, from Blender to the engine's pixels
//! (issue #401):
//! `tools/blender/paint_test.py` tests `unwrap`, `project`, `flatten`,
//! `fill_unseen`, `paint`, `atlas`, `to_vertex`, determinism, 1024x1024 speed,
//! and planted defects (flipped view, missing occlusion). Here the engine bakes
//! its exported `.glb` and PNG fixtures and draws them through `PcRenderer` to
//! prove the full color-space chain:
//!
//!   sheet pixel (sRGB) -> texture PNG (sRGB) / `to_vertex` (linear COLOR_0)
//!     -> exported .glb -> asset-pipeline bake -> drawn pixel
//!
//!   cargo test -p xtask --test blender_paint -- --ignored
//!
//! Skips cleanly where Blender is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use trino_asset_pipeline::{Platform, bake_all, load_dir};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, Material, Mesh, ModelId, ModelParams, Renderer, Shading, SpriteId, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// `$TRINO_BLENDER`, `PATH`, `~/.local/opt/blender*`: where `cargo xtask
/// blender` looks.
fn blender() -> Option<PathBuf> {
    let exe = format!("blender{}", std::env::consts::EXE_SUFFIX);
    let mut at: Vec<PathBuf> = std::env::var_os("TRINO_BLENDER")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        at.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    let dirs = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    if let Some(home) = std::env::var_os("HOME") {
        for d in dirs(&Path::new(&home).join(".local/opt")) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("blender"))
            {
                at.push(d.join(&exe));
                at.extend(dirs(&d).into_iter().map(|s| s.join(&exe)));
            }
        }
    }
    at.into_iter().find(|p| p.is_file())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => Some(r),
        Err(e) => {
            assert!(
                std::env::var("TRINO_REQUIRE_GPU").is_err(),
                "TRINO_REQUIRE_GPU set but renderer init failed: {e}"
            );
            eprintln!("skipping GPU color-space render check: {e}");
            None
        }
    }
}

#[track_caller]
fn assert_near(got: Color, want: [u8; 3], tol: u8, what: &str) {
    let g = [got.r, got.g, got.b];
    for c in 0..3 {
        assert!(
            g[c].abs_diff(want[c]) <= tol,
            "{what}: got {g:?}, want ~{want:?} (±{tol})"
        );
    }
}

fn draw_center(r: &mut PcRenderer, id: ModelId, eye: Vec3, params: &ModelParams) -> Color {
    let (w, h) = r.internal_size();
    let cam = Camera3 {
        eye,
        target: Vec3::new(0.0, 0.5, 0.0),
        fov_y: 0.7,
        ..Camera3::default()
    };
    r.begin_frame(Color::rgb(0, 0, 0));
    r.set_camera(&cam);
    r.set_light(&Light::DEFAULT);
    r.draw_model(id, &Transform3::default(), Material::VertexLit, params);
    r.end_frame();
    r.read_pixel(w / 2, h / 2).expect("center pixel")
}

#[test]
#[ignore = "needs Blender"]
fn paint_tools_gates_and_end_to_end_color_space() {
    let Some(blender) = blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let out = root().join("target/blender_paint");
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(root().join("tools/blender/paint_test.py"))
        .arg("--")
        .arg(&out)
        .output()
        .expect("start Blender");
    let said = String::from_utf8_lossy(&run.stdout);
    let report: Value = said
        .lines()
        .find_map(|l| l.strip_prefix("TRINO_BLENDER_PAINT "))
        .map(|l| serde_json::from_str(l).unwrap())
        .unwrap_or_else(|| panic!("{said}\n{}", String::from_utf8_lossy(&run.stderr)));
    assert!(report["ok"] == true && run.status.success(), "{report:#}");

    for gate in [
        "unwrap_body",
        "unwrap_mirror",
        "speed_1024",
        "to_vertex_cross_mesh",
        "roundtrip_4cam",
        "planted_flipped_view",
        "planted_no_occlusion",
        "fill_unseen_explicit",
        "flatten_palette",
        "paint_ops_and_reapply",
        "atlas_multi_object",
        "to_vertex_lost_detail",
        "determinism",
        "color_fixtures_exported",
    ] {
        assert_eq!(report["gates"][gate]["ok"], true, "gate {gate}: {report:#}");
        println!("[paint] ok {gate}: {}", report["gates"][gate]["detail"]);
    }

    // ---- End-to-end color-space round trip through the real engine bake ----
    let truth: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("color_truth.json")).unwrap())
            .unwrap();
    let rgb = |key: &str| -> [u8; 3] {
        let a = truth[key].as_array().unwrap();
        [
            a[0].as_u64().unwrap() as u8,
            a[1].as_u64().unwrap() as u8,
            a[2].as_u64().unwrap() as u8,
        ]
    };
    let front_srgb = rgb("front_srgb");
    let back_srgb = rgb("back_srgb");

    let proj = tempfile::tempdir().unwrap();
    let assets_dir = proj.path().join("assets");
    let shared = assets_dir.join("shared");
    std::fs::create_dir_all(shared.join("sprites")).unwrap();
    std::fs::create_dir_all(shared.join("models")).unwrap();

    for (src, dst) in [
        ("cs_tex.png", "sprites/cs_tex.png"),
        ("cs_slot.png", "sprites/cs_slot.png"),
        ("cs_textured.glb", "models/cs_textured.glb"),
        ("cs_vertex.glb", "models/cs_vertex.glb"),
        ("cs_slot_textured.glb", "models/cs_slot_textured.glb"),
        ("cs_slot_vertex.glb", "models/cs_slot_vertex.glb"),
    ] {
        std::fs::copy(out.join(src), shared.join(dst)).unwrap();
    }

    std::fs::write(
        assets_dir.join("manifest.toml"),
        r#"
version = 1

[sprites.cs_tex]
file = "sprites/cs_tex.png"

[sprites.cs_slot]
file = "sprites/cs_slot.png"

[models.cs_textured]
file = "models/cs_textured.glb"
texture = "sprites/cs_tex"
mirror_x = true

[models.cs_vertex]
file = "models/cs_vertex.glb"
mirror_x = true

[models.cs_slot_textured]
file = "models/cs_slot_textured.glb"
texture = "sprites/cs_slot"
mirror_x = true

[models.cs_slot_vertex]
file = "models/cs_slot_vertex.glb"
mirror_x = true
"#,
    )
    .unwrap();

    let baked_dir = proj.path().join("baked");
    bake_all(&assets_dir, Platform::Pc, &baked_dir).expect("bake color-space fixtures");
    let loaded = load_dir(&baked_dir, None).expect("load baked fixtures");

    // Verify `_SLOT` baked cleanly onto both the textured and transferred vertex models.
    for logical in ["models/cs_slot_textured", "models/cs_slot_vertex"] {
        let id = ModelId::from_path(logical).0;
        let m = loaded
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing baked {logical}"));
        let mesh = Mesh::from_tmdl(&m.tmdl).expect("parse baked TMDL");
        let slot1_verts = (0..mesh.vertex_count)
            .filter(|&i| mesh.slot(i) == 1)
            .count();
        assert!(
            slot1_verts >= 4,
            "{logical}: slot 1 vertices = {slot1_verts}"
        );
    }

    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for s in &loaded.sprites {
        r.upload_sprite(SpriteId(s.id), s.width, s.height, &s.rgba);
    }
    for m in &loaded.models {
        r.upload_mesh(ModelId(m.id), m.tmdl.clone());
    }

    let unlit = ModelParams {
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    let eye_front = Vec3::new(0.0, 0.5, 3.0);
    let eye_back = Vec3::new(0.0, 0.5, -3.0);

    // 1. Textured PC path: sheet sRGB -> PNG sRGB -> bake -> drawn pixel.
    let tex_front = draw_center(
        &mut r,
        ModelId::from_path("models/cs_textured"),
        eye_front,
        &unlit,
    );
    let tex_back = draw_center(
        &mut r,
        ModelId::from_path("models/cs_textured"),
        eye_back,
        &unlit,
    );
    assert_near(tex_front, front_srgb, 4, "textured front sRGB round-trip");
    assert_near(tex_back, back_srgb, 4, "textured back sRGB round-trip");

    // 2. Vertex-colored path: texture -> to_vertex (linear COLOR_0) -> bake -> drawn pixel.
    let vert_front = draw_center(
        &mut r,
        ModelId::from_path("models/cs_vertex"),
        eye_front,
        &unlit,
    );
    let vert_back = draw_center(
        &mut r,
        ModelId::from_path("models/cs_vertex"),
        eye_back,
        &unlit,
    );
    assert_near(vert_front, front_srgb, 4, "to_vertex front sRGB round-trip");
    assert_near(vert_back, back_srgb, 4, "to_vertex back sRGB round-trip");

    // 3. Color slots (`_SLOT` + `ModelParams::palette`) on both textured and vertex models.
    for (pal_rgb, label) in [([90, 180, 220], "sky"), ([210, 70, 130], "rose")] {
        let pal_params = ModelParams {
            shading: Shading::Unlit,
            palette: Some([
                Color::rgb(pal_rgb[0], pal_rgb[1], pal_rgb[2]),
                Color::WHITE,
                Color::WHITE,
                Color::WHITE,
            ]),
            ..ModelParams::DEFAULT
        };
        let st = draw_center(
            &mut r,
            ModelId::from_path("models/cs_slot_textured"),
            eye_front,
            &pal_params,
        );
        let sv = draw_center(
            &mut r,
            ModelId::from_path("models/cs_slot_vertex"),
            eye_front,
            &pal_params,
        );
        assert_near(st, pal_rgb, 6, &format!("slot textured ({label})"));
        assert_near(sv, pal_rgb, 6, &format!("slot vertex ({label})"));
    }

    // 4. Console profile (N64 CPU T&L, no N64 look dither) agrees on `to_vertex` colors.
    if let Some(mut r64) = headless(SimProfile::N64) {
        r64.set_n64_look(false);
        for m in &loaded.models {
            r64.upload_mesh(ModelId(m.id), m.tmdl.clone());
        }
        let n64_front = draw_center(
            &mut r64,
            ModelId::from_path("models/cs_vertex"),
            eye_front,
            &unlit,
        );
        assert_near(n64_front, front_srgb, 6, "N64 CPU T&L to_vertex front");
    }
}
