//! What Trino's Blender helpers make, read by the engine itself (issue #371,
//! ADR 0127): `soft_edges`' own normals survive the bake, and the normal map
//! `bake_maps` writes lights a flat square like the relief it was baked from.
//! The files under `tests/data/blender` are what `cargo xtask blender
//! arch-smoke` exports. Evidence PNGs in `target/evidence/blender-bake`.
//! GPU-gated like the goldens.

mod common;

use std::path::PathBuf;

use common::{headless, model, sprite, write_png};
use trino_asset_pipeline::{ModelOptions, bake_model};
use trino_core::math3d::Mat34;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, DEFAULT_LIGHT, Material, ModelId, ModelParams, Renderer, Surface, SurfaceMaps,
    TexFilter, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const SIZE: u32 = 240;
const CLEAR: Color = Color::rgb(0, 60, 0);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn renderer() -> Option<PcRenderer> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(SIZE, SIZE);
    Some(r)
}

fn data(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/blender")
        .join(file)
}

/// `file` baked as a model's master is, its UVs kept for a map, and uploaded.
fn upload(r: &mut PcRenderer, file: &str) -> ModelId {
    let options = ModelOptions {
        keep_uvs: true,
        ..ModelOptions::default()
    };
    let id = model(file);
    r.upload_mesh(id, bake_model(&data(file), &options).unwrap());
    id
}

fn picture(file: &str) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(data(file)).unwrap(),
    ));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    let channels = info.color_type.samples();
    assert!(channels >= 3, "{file}: {:?}", info.color_type);
    let rgba = pixels[..info.buffer_size()]
        .chunks_exact(channels)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    (info.width, info.height, rgba)
}

fn frame(
    r: &mut PcRenderer,
    camera: &Camera3,
    light: &Light,
    id: ModelId,
    at: &Mat34,
    surface: Option<&Surface>,
) -> Vec<u8> {
    r.begin_frame(CLEAR);
    r.set_camera(camera);
    r.set_light(light);
    let mut params = ModelParams {
        texture: Some(sprite("sprites/white")),
        filter: TexFilter::Bilinear,
        ..ModelParams::DEFAULT
    };
    if let Some(surface) = surface {
        params = surface.over(r, &params);
    }
    r.draw_model_matrix(id, at, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

/// The mean difference, in steps of 255, of the pixels `a` and `b` both draw.
fn apart(a: &[u8], b: &[u8]) -> f32 {
    let clear = [CLEAR.r, CLEAR.g, CLEAR.b];
    let (mut sum, mut pixels) = (0u64, 0u64);
    for (a, b) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        if a[..3] != clear && b[..3] != clear {
            sum += (0..3).map(|i| u64::from(a[i].abs_diff(b[i]))).sum::<u64>();
            pixels += 1;
        }
    }
    assert!(pixels > 4000, "too little drawn: {pixels}");
    sum as f32 / (pixels * 3) as f32
}

fn save(name: &str, pixels: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/blender-bake");
    write_png(&dir.join(name), SIZE, SIZE, pixels);
}

fn light(x: f32, y: f32, z: f32) -> Light {
    let long = (x * x + y * y + z * z).sqrt();
    Light {
        dir: Vec3::new(x / long, y / long, z / long),
        ambient: 0.25,
        ..DEFAULT_LIGHT
    }
}

/// `soft_edges` rounds a box's edges with one bevel and its own normals. In
/// the engine it reads as the six-segment bevel it stands for; the same mesh
/// with Blender's smooth normals does not.
#[test]
fn soft_edges_normals_survive_the_bake() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    r.upload_sprite(sprite("sprites/white"), 4, 4, &[255; 64]);
    let soft = upload(&mut r, "soft_box.glb");
    let six = upload(&mut r, "bevel6_box.glb");
    let plain = upload(&mut r, "plain_box.glb");
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, -2.4),
        target: Vec3::ZERO,
        fov_y: 40f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let at = Mat34::from_rotation_scale_translation(
        Vec3::new(0.45, 0.65, 0.0),
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::ZERO,
    );
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (n, sun) in [light(-0.4, -0.75, 0.5), light(0.8, -0.55, 0.2)]
            .iter()
            .enumerate()
        {
            let of = |r: &mut PcRenderer, id| frame(r, &camera, sun, id, &at, None);
            let (s, g, p) = (of(&mut r, soft), of(&mut r, six), of(&mut r, plain));
            save(&format!("soft_{hw}_{n}.png"), &s);
            save(&format!("bevel6_{hw}_{n}.png"), &g);
            save(&format!("plain_{hw}_{n}.png"), &p);
            // (Over the pixels both draw: a chamfer's outline is not the round one's.)
            let (soft_off, plain_off) = (apart(&s, &g), apart(&p, &g));
            eprintln!("hw {hw}, light {n}: soft {soft_off:.2}, plain {plain_off:.2} of 255");
            assert!(
                soft_off < 6.0 && soft_off * 3.0 < plain_off,
                "hw {hw}, light {n}: soft {soft_off:.2}, plain {plain_off:.2}"
            );
        }
    }
}

/// `bake_maps` onto a flat square: with its normal map the square is lit like
/// the dome it was baked from, and without it it is not.
#[test]
fn a_baked_normal_map_lights_like_its_relief() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    r.upload_sprite(sprite("sprites/white"), 4, 4, &[255; 64]);
    let (w, h, pixels) = picture("ornament_n.png");
    r.upload_sprite(sprite("sprites/ornament_n"), w, h, &pixels);
    let low = upload(&mut r, "ornament_low.glb");
    let high = upload(&mut r, "ornament_high.glb");
    let mapped = Surface::of(SurfaceMaps {
        normal: sprite("sprites/ornament_n"),
        ..SurfaceMaps::NONE
    });
    // Nearly from above: the dome's outline stays inside the square's.
    let camera = Camera3 {
        eye: Vec3::new(0.0, 1.9, -0.5),
        target: Vec3::ZERO,
        fov_y: 38f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let at =
        Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (n, sun) in [light(0.75, -0.55, 0.37), light(-0.4, -0.6, -0.69)]
            .iter()
            .enumerate()
        {
            let relief = frame(&mut r, &camera, sun, high, &at, None);
            let with = frame(&mut r, &camera, sun, low, &at, Some(&mapped));
            let without = frame(&mut r, &camera, sun, low, &at, None);
            save(&format!("relief_{hw}_{n}.png"), &relief);
            save(&format!("mapped_{hw}_{n}.png"), &with);
            save(&format!("flat_{hw}_{n}.png"), &without);
            let (on, off) = (apart(&with, &relief), apart(&without, &relief));
            eprintln!("hw {hw}, light {n}: mapped {on:.2}, flat {off:.2} of 255");
            assert!(
                on < 4.0 && on * 3.0 < off,
                "hw {hw}, light {n}: mapped {on:.2}, flat {off:.2}"
            );
        }
    }
}
