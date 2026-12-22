//! Models with submeshes (issue #177, ADR 0055) on the PC renderer: a model
//! baked with two materials draws one batch per submesh, each with its own
//! texture, on the GPU T&L path and on the CPU one, within the oracle's
//! tolerance; per-submesh surfaces over the call's params; one instanced
//! call per submesh; one shadow however many batches. GPU-gated like the
//! goldens.

use std::path::{Path, PathBuf};

use trino_core::render3d::{Camera3, DEFAULT_LIGHT, TMDL_MAGIC};
use trino_core::{
    Color, Instance, Mat34, Material, ModelId, ModelParams, Renderer, ShadowCast, ShadowPlane,
    ShadowSettings, SpriteId, SubmeshSurface, Transform3, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const HOUSE: ModelId = ModelId(31);
const RED: SpriteId = SpriteId(41);
const BLUE: SpriteId = SpriteId(42);
const GREEN: SpriteId = SpriteId(43);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(480, 270);
            r.set_hw_tnl(true);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn solid(color: [u8; 4]) -> Vec<u8> {
    (0..8 * 8).flat_map(|_| color).collect()
}

fn f32s(out: &mut Vec<u8>, v: &[f32]) {
    for x in v {
        out.extend_from_slice(x.to_le_bytes().as_slice());
    }
}

fn section(blob: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    blob.extend_from_slice(tag);
    blob.extend_from_slice(&(body.len() as u32).to_le_bytes());
    blob.extend_from_slice(body);
}

/// Two quads facing the camera (-Z), the left (x -1.6..-0.1) the first
/// submesh with texture `RED`, the right (x 0.1..1.6) the second with
/// `BLUE`; white vertices, UVs over each quad, `SUBM` between them.
fn house() -> Vec<u8> {
    let quad = |x0: f32, x1: f32| {
        [
            [x0, 0.0, 0.0],
            [x1, 0.0, 0.0],
            [x1, 1.5, 0.0],
            [x0, 1.5, 0.0],
        ]
    };
    let mut pos = Vec::new();
    for q in [quad(-1.6, -0.1), quad(0.1, 1.6)] {
        pos.extend(q);
    }
    let mut blob = Vec::new();
    blob.extend_from_slice(TMDL_MAGIC);
    blob.extend_from_slice(&8u32.to_le_bytes());
    blob.extend_from_slice(&12u32.to_le_bytes());
    for p in &pos {
        f32s(&mut blob, p);
    }
    for _ in &pos {
        f32s(&mut blob, &[0.0, 0.0, -1.0]);
    }
    for _ in &pos {
        blob.extend_from_slice(&[255, 255, 255, 255]);
    }
    // Wound to face -Z from the camera's side.
    for base in [0u16, 4] {
        for k in [0u16, 2, 1, 0, 3, 2] {
            blob.extend_from_slice(&(base + k).to_le_bytes());
        }
    }
    let mut uv = Vec::new();
    for _ in 0..2 {
        f32s(&mut uv, &[0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
    }
    section(&mut blob, b"TXUV", &uv);
    let record = |first: u32, tex: u32, mat: u32, cx: f32| {
        let mut r = Vec::new();
        for w in [first, 6, tex, mat, 1] {
            r.extend_from_slice(&w.to_le_bytes());
        }
        f32s(&mut r, &[cx, 0.75, 0.0, 1.2]);
        r
    };
    let mut subm = 2u32.to_le_bytes().to_vec();
    subm.extend(record(0, RED.0, 0, -0.85));
    subm.extend(record(6, BLUE.0, 1, 0.85));
    section(&mut blob, b"SUBM", &subm);
    blob
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.8, -4.5),
        target: Vec3::new(0.0, 0.7, 0.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn begin(r: &mut PcRenderer) {
    r.begin_frame(Color::rgb(30, 30, 30));
    r.set_camera(&camera());
    r.set_light(&DEFAULT_LIGHT);
}

fn at(x: f32, y: f32, z: f32, yaw: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, y, z),
        rotation: Vec3::new(0.0, yaw, 0.0),
        ..Transform3::default()
    }
    .matrix()
}

fn setup(r: &mut PcRenderer) {
    r.upload_mesh(HOUSE, house());
    r.upload_sprite(RED, 8, 8, &solid([230, 40, 40, 255]));
    r.upload_sprite(BLUE, 8, 8, &solid([40, 40, 230, 255]));
    r.upload_sprite(GREEN, 8, 8, &solid([40, 230, 40, 255]));
}

/// (red pixels, mean x of red, blue pixels, mean x of blue, green pixels).
fn tally(r: &PcRenderer, img: &[u8]) -> (usize, f32, usize, f32, usize) {
    let (w, _) = r.internal_size();
    let (mut red, mut rx, mut blue, mut bx, mut green) = (0usize, 0f32, 0usize, 0f32, 0usize);
    for (i, p) in img.as_chunks::<4>().0.iter().enumerate() {
        let x = (i % w as usize) as f32;
        let (pr, pg, pb) = (p[0] as i32, p[1] as i32, p[2] as i32);
        if pr > 100 && pg < 90 && pb < 90 {
            red += 1;
            rx += x;
        } else if pb > 100 && pr < 90 && pg < 90 {
            blue += 1;
            bx += x;
        } else if pg > 100 && pr < 90 && pb < 90 {
            green += 1;
        }
    }
    (
        red,
        rx / red.max(1) as f32,
        blue,
        bx / blue.max(1) as f32,
        green,
    )
}

fn frame_whole(r: &mut PcRenderer) -> Vec<u8> {
    begin(r);
    r.draw_model_matrix(
        HOUSE,
        &at(0.0, 0.0, 0.0, 0.0),
        Material::VertexLit,
        &ModelParams::DEFAULT,
    );
    r.end_frame();
    r.read_offscreen()
}

/// A model baked with two materials draws two textures, one batch per
/// submesh, on the GPU path and on the CPU path (identical pixels), and the
/// GPU path stays within the oracle's tolerance of the CPU path.
#[test]
fn two_materials_draw_two_textures_on_both_paths() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    setup(&mut r);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        let img = frame_whole(&mut r);
        let (red, rx, blue, bx, green) = tally(&r, &img);
        let name = if gpu_path { "gpu" } else { "cpu" };
        assert!(red > 400 && blue > 400, "{name}: red {red}, blue {blue}");
        assert_eq!(green, 0, "{name}");
        assert!(
            (rx - bx).abs() > 40.0,
            "{name}: the two textures sit on different quads ({rx} vs {bx})"
        );
        assert_eq!(r.stats().models, 2, "{name}: one batch per submesh");
        let (w, h) = r.internal_size();
        write_png(
            &root().join(format!("target/evidence/submeshes/{name}.png")),
            w,
            h,
            &img,
        );
    }
    // The two paths draw the same picture.
    r.set_hw_tnl(true);
    let d = tnl_oracle::compare(&mut r, frame_whole).expect("the native profile has GPU T&L");
    let (w, h, side) = d.side_by_side();
    write_png(
        &root().join("target/evidence/submeshes/oracle.png"),
        w,
        h,
        &side,
    );
    d.assert_within("two_materials");
    assert!(d.gpu_draws >= 2, "both batches on the GPU: {}", d.gpu_draws);
}

/// One submesh alone, by `ModelParams::only_submesh`.
#[test]
fn a_draw_can_select_one_submesh() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    setup(&mut r);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        for (i, want_red) in [(0usize, true), (1, false)] {
            begin(&mut r);
            r.draw_model_matrix(
                HOUSE,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams::DEFAULT.only_submesh(i),
            );
            r.end_frame();
            let (red, _, blue, _, _) = tally(&r, &r.read_offscreen());
            assert_eq!(r.stats().models, 1);
            if want_red {
                assert!(red > 400 && blue == 0, "gpu {gpu_path}: {red} {blue}");
            } else {
                assert!(blue > 400 && red == 0, "gpu {gpu_path}: {red} {blue}");
            }
        }
        // A submesh the model does not have draws nothing.
        begin(&mut r);
        r.draw_model_matrix(
            HOUSE,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams::DEFAULT.only_submesh(5),
        );
        r.end_frame();
        let (red, _, blue, _, _) = tally(&r, &r.read_offscreen());
        assert_eq!((red, blue), (0, 0));
    }
}

/// `draw_model_submeshes`: a surface per submesh over the call's params; the
/// second one swaps its texture, the first tints.
#[test]
fn a_surface_per_submesh_overrides_texture_and_tint() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    setup(&mut r);
    let base = ModelParams::DEFAULT;
    let surfaces = [
        SubmeshSurface {
            tint: Color::rgb(255, 140, 140),
            ..SubmeshSurface::of(&base)
        },
        SubmeshSurface {
            texture: Some(GREEN),
            ..SubmeshSurface::of(&base)
        },
    ];
    let frame = |r: &mut PcRenderer| {
        begin(r);
        r.draw_model_submeshes(
            HOUSE,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &base,
            &surfaces,
        );
        r.end_frame();
        r.read_offscreen()
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        let img = frame(&mut r);
        let (red, _, blue, _, green) = tally(&r, &img);
        assert!(
            red > 300,
            "gpu {gpu_path}: the tinted red still shows ({red})"
        );
        assert_eq!(blue, 0, "gpu {gpu_path}: the blue texture was replaced");
        assert!(green > 400, "gpu {gpu_path}: {green}");
    }
    r.set_hw_tnl(true);
    let d = tnl_oracle::compare(&mut r, frame).unwrap();
    d.assert_within("surfaces");
    // Fewer surfaces than submeshes: the rest are not drawn.
    begin(&mut r);
    r.draw_model_submeshes(
        HOUSE,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &base,
        &surfaces[..1],
    );
    r.end_frame();
    let (red, _, _, _, green) = tally(&r, &r.read_offscreen());
    assert!(red > 300 && green == 0);
}

/// Instances of a model with submeshes: one instanced call per submesh on
/// the GPU path, the same picture as drawing each copy by itself.
#[test]
fn instances_draw_every_submesh() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    setup(&mut r);
    let copies: Vec<Instance> = (0..6)
        .map(|i| {
            Instance::new(at(
                (i % 3) as f32 * 0.4 - 0.4,
                (i / 3) as f32 * 1.7 - 0.2,
                i as f32 * 0.15,
                0.0,
            ))
        })
        .collect();
    let instanced = |r: &mut PcRenderer| {
        begin(r);
        r.draw_model_instances(HOUSE, &copies, &ModelParams::DEFAULT);
        r.end_frame();
        r.read_offscreen()
    };
    let one_by_one = |r: &mut PcRenderer| {
        begin(r);
        for c in &copies {
            r.draw_model_matrix(HOUSE, &c.matrix, Material::VertexLit, &ModelParams::DEFAULT);
        }
        r.end_frame();
        r.read_offscreen()
    };
    r.set_hw_tnl(true);
    let a = instanced(&mut r);
    let (red, _, blue, _, _) = tally(&r, &a);
    assert!(red > 400 && blue > 400, "{red} {blue}");
    let b = one_by_one(&mut r);
    let far = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    assert!(
        far * 200 < a.len() / 4,
        "instancing draws the picture of separate draws ({far} pixels differ)"
    );
    let d = tnl_oracle::compare(&mut r, instanced).unwrap();
    d.assert_within("instances");
}

/// The whole model's shadow is cast once, however many batches it draws.
#[test]
fn a_model_casts_one_shadow_however_many_batches() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    setup(&mut r);
    // Shadows are per frame: set after `begin_frame`.
    let shadowed = |r: &mut PcRenderer| {
        begin(r);
        r.set_shadows(Some(&ShadowSettings::DEFAULT));
        r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    };
    let cast = ModelParams {
        shadow: ShadowCast::Blob { radius: 1.0 },
        ..ModelParams::DEFAULT
    };
    shadowed(&mut r);
    r.draw_model_matrix(HOUSE, &Mat34::IDENTITY, Material::VertexLit, &cast);
    r.end_frame();
    let s = r.stats();
    assert_eq!(s.models, 2, "two batches");
    assert_eq!(s.shadows.blobs, 1, "one shadow");

    shadowed(&mut r);
    let surfaces = [SubmeshSurface::of(&cast); 2];
    r.draw_model_submeshes(
        HOUSE,
        &Mat34::IDENTITY,
        Material::VertexLit,
        &cast,
        &surfaces,
    );
    r.end_frame();
    assert_eq!(r.stats().shadows.blobs, 1, "also through the surfaces");
}
