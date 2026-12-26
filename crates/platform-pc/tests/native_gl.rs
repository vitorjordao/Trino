//! A PC without a Vulkan driver: wgpu falls back to its GL backend, whose
//! shaders are GLSL, as a browser's are. The renderer takes the same way
//! there as on WebGL2 (depth read as a float texture, no MSAA) and draws the
//! picture Vulkan draws.
//!
//! The Vulkan loader reads its driver list once, so the frame without one is
//! drawn by this same test in a child process. Linux only: elsewhere the
//! system normally has its own API.
#![cfg(target_os = "linux")]

mod common;

use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AmbientOcclusion, AoQuality, Color, Fog, Material, ModelId, ModelParams, Renderer,
    ShadowSettings, Transform3, Vec2, Vec3, Water,
};
use trino_platform_pc::{PcRenderer, RendererError, SimProfile};

const FLOOR: ModelId = ModelId(0x2001);
const CRATE: ModelId = ModelId(0x2002);
const SHEET: ModelId = ModelId(0x2003);
/// Where the child leaves its adapter's name and its frame.
const CHILD: &str = "TRINO_TEST_NATIVE_GL";

fn slab(size: [f32; 3], color: [u8; 4]) -> Vec<u8> {
    let shape = Shape::Box { size };
    let pivot = Pivot::Bottom;
    Primitive {
        shape,
        color,
        pivot,
        ..Primitive::default()
    }
    .build()
    .encode()
    .unwrap()
}

/// Every pass that reads the scene's depth: the water, the ambient
/// occlusion and the sun's map.
fn frame(r: &mut PcRenderer) -> Vec<u8> {
    r.upload_mesh(FLOOR, slab([12.0, 0.2, 12.0], [190, 150, 110, 255]));
    r.upload_mesh(CRATE, slab([1.0, 2.0, 1.0], [230, 230, 220, 255]));
    r.upload_mesh(SHEET, slab([5.0, 0.02, 12.0], [40, 120, 230, 150]));
    r.set_msaa(true);
    r.begin_frame(Color::rgb(130, 170, 220));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 3.5, -6.0),
        target: Vec3::new(0.0, 0.0, 0.5),
        fov_y: 60.0f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: Vec3::new(0.4, -0.8, 0.3),
        ambient: 0.45,
        color: Color::WHITE,
        fog: Fog::NONE,
        ..Light::DEFAULT
    });
    r.set_shadows(Some(&ShadowSettings::DEFAULT));
    r.set_ambient_occlusion(Some(&AmbientOcclusion {
        radius: 0.6,
        intensity: 1.2,
        bias: 0.025,
        quality: AoQuality::High,
    }));
    r.set_water(0.5, &[]);
    let water = ModelParams {
        gloss: 170,
        water: Some(Water {
            flow_speed: Vec2::new(0.0, 0.3),
            detail_flow: Vec2::new(0.1, -0.4),
            wave_amplitude: 0.0,
            wave_frequency: 0.6,
            ripple_responsiveness: 1.0,
        }),
        ..ModelParams::DEFAULT
    };
    for (model, position, params) in [
        (FLOOR, Vec3::new(0.0, -0.8, 0.0), ModelParams::DEFAULT),
        (CRATE, Vec3::new(-1.6, -0.6, 0.5), ModelParams::DEFAULT),
        (CRATE, Vec3::new(1.2, -0.6, 0.5), ModelParams::DEFAULT),
        (SHEET, Vec3::new(2.5, 0.0, 0.0), water),
    ] {
        let at = Transform3 {
            position,
            ..Transform3::default()
        };
        r.draw_model(model, &at, Material::VertexLit, &params);
    }
    r.end_frame();
    r.read_offscreen()
}

#[test]
fn a_pc_without_vulkan_draws_the_same_picture() {
    if let Ok(out) = std::env::var(CHILD) {
        let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
            Ok(r) => r,
            // No file: the parent skips. A device that doesn't open is a
            // failure.
            Err(RendererError::NoAdapter(_)) => return,
            Err(e) => panic!("{e}"),
        };
        let img = frame(&mut r);
        std::fs::write(&out, img).unwrap();
        std::fs::write(format!("{out}.adapter"), r.adapter_info()).unwrap();
        return;
    }
    let Some(mut r) = common::headless(SimProfile::Native) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("frame");
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "a_pc_without_vulkan_draws_the_same_picture",
            "--nocapture",
        ])
        .env(CHILD, &out)
        .env("VK_DRIVER_FILES", "/dev/null")
        .env("VK_ICD_FILENAMES", "/dev/null")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "without Vulkan:\n{text}");
    let adapter_file = format!("{}.adapter", out.display());
    let Ok(adapter) = std::fs::read_to_string(adapter_file) else {
        assert!(
            std::env::var("TRINO_REQUIRE_GPU").is_err(),
            "TRINO_REQUIRE_GPU set but there is no GL adapter (Mesa's EGL)"
        );
        eprintln!("skipping: no GL adapter either");
        return;
    };
    let gl = std::fs::read(&out).unwrap();
    assert!(adapter.contains("Gl"), "the child drew with {adapter}");

    // (MSAA is off there: the edges differ.)
    let here = frame(&mut r);
    assert_eq!(gl.len(), here.len());
    let far = gl
        .iter()
        .zip(&here)
        .filter(|(a, b)| a.abs_diff(**b) > 12)
        .count();
    let share = far as f32 / here.len() as f32;
    assert!(
        share < 0.02,
        "{:.1} % of the picture differs from {}",
        share * 100.0,
        r.adapter_info()
    );
}
