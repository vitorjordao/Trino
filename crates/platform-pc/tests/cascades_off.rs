//! Cascades off is what `main` draws (ADR 0135): a street under one map, in
//! the base tier and the linear one, against goldens drawn by the engine
//! before cascades existed (`tests/golden/pc/cascades_off_*.png`). This file
//! uses only what that engine had, so it runs on it too: it prints each
//! frame's hash and the pipelines built, to compare byte for byte.

use std::path::PathBuf;

use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, LinearPasses, Material, ModelId, ModelParams, PrecompileRequest, Renderer, ShadowCast,
    ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const GROUND: ModelId = ModelId(0x6200);
const BEAM: ModelId = ModelId(0x6201);
const POST: ModelId = ModelId(0x6202);
const TOWER: ModelId = ModelId(0x6203);

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            let boxed = |size, color| {
                Primitive {
                    shape: Shape::Box { size },
                    color,
                    pivot: Pivot::Bottom,
                    ..Primitive::default()
                }
                .build()
                .encode()
                .unwrap()
            };
            r.upload_mesh(GROUND, boxed([30.0, 1.0, 210.0], [210, 200, 175, 255]));
            r.upload_mesh(BEAM, boxed([3.0, 0.1, 0.1], [170, 120, 100, 255]));
            r.upload_mesh(POST, boxed([0.4, 3.0, 0.4], [170, 120, 100, 255]));
            r.upload_mesh(TOWER, boxed([3.0, 10.0, 3.0], [170, 120, 100, 255]));
            Some(r)
        }
        Err(e) => {
            if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                panic!("TRINO_REQUIRE_GPU set but no adapter: {e}");
            }
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
    }
}

fn frame(r: &mut PcRenderer, linear: bool) -> Vec<u8> {
    r.begin_frame(Color::rgb(140, 175, 220));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 6.0, -2.0),
        target: Vec3::new(0.0, 2.0, 22.0),
        fov_y: 55.0 * core::f32::consts::PI / 180.0,
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: Vec3::new(0.35, -0.8, 0.45),
        ambient: 0.45,
        ..Light::DEFAULT
    });
    r.set_shadows(Some(&ShadowSettings {
        distance: 220.0,
        color: Color::rgba(0, 0, 0, 200),
        soft_growth: 0.15,
        ..ShadowSettings::DEFAULT
    }));
    if linear {
        r.set_linear_light(Some(&LinearLight::DEFAULT));
    }
    let mut draw = |model, x: f32, y: f32, z: f32, shadow| {
        let at = Transform3 {
            position: Vec3::new(x, y, z),
            ..Default::default()
        };
        let params = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        r.draw_model(model, &at, Material::VertexLit, &params);
    };
    draw(GROUND, 0.0, -1.0, 95.0, ShadowCast::None);
    draw(BEAM, 0.0, 1.15, 3.0, ShadowCast::Mesh);
    draw(TOWER, 0.0, 0.0, 148.0, ShadowCast::Mesh);
    for i in 0..11 {
        for x in [-6.0, 6.0] {
            draw(POST, x, 0.0, 9.0 + 12.0 * i as f32, ShadowCast::Mesh);
        }
    }
    r.end_frame();
    r.read_offscreen()
}

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}

fn golden(r: &PcRenderer, img: &[u8], name: &str) {
    let (w, h) = r.internal_size();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/pc")
        .join(format!("{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(img).unwrap();
        return;
    }
    let file = std::io::BufReader::new(
        std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    );
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (w, h), "{name}");
    let far = img
        .as_chunks::<4>()
        .0
        .iter()
        .zip(buf.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
        .count();
    let limit = (w * h) as usize / 200;
    assert!(far <= limit, "{name}: {far} pixels differ (limit {limit})");
}

#[test]
fn one_map_draws_what_main_draws() {
    // The pipelines a run without a warm-up builds.
    let Some(mut r) = headless() else { return };
    for (linear, name) in [(false, "cascades_off_base"), (true, "cascades_off_linear")] {
        let img = frame(&mut r, linear);
        eprintln!(
            "{name}: hash {:016x}, {} pipelines",
            hash(&img),
            r.pipeline_counts().render_thread
        );
        golden(&r, &img, name);
    }
    drop(r);
    // And a full warm-up.
    let Some(mut r) = headless() else { return };
    let status = r.precompile(
        &PrecompileRequest::EVERYTHING
            .with_linear(LinearPasses::default())
            .blocking(),
    );
    let counts = r.pipeline_counts();
    eprintln!(
        "warm-up: {} jobs, {} pipelines by workers, {} on the render thread",
        status.total, counts.precompiled, counts.render_thread
    );
}
