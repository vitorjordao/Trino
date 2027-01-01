//! Surface layers 2 (issue #188) on the PC renderer, on both T&L paths: the
//! fourth slot reads what `trino_core::layers::shade4` says; a slot seen from
//! above or from three sides is the slot on UVs that follow the world; below
//! the waterline a wall darkens. Goldens `tests/golden/pc/layers2_*`.
//! GPU-gated like the goldens.

#[path = "common/surface_ref.rs"]
mod surface_ref;

use std::path::PathBuf;

use trino_core::layers::{self, LayerBlend, SurfaceLayer, SurfaceLayers, Texel};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, DynVertex, DynamicMesh, Light, Mat34, Material, ModelId, ModelParams, Renderer,
    SpriteId, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const WALL: ModelId = ModelId(71);
/// The same wall with UVs that follow the world, metres per repeat.
const MAPPED: ModelId = ModelId(72);
const WHITE: SpriteId = SpriteId(81);
const PICTURE: SpriteId = SpriteId(82);
const GREEN: SpriteId = SpriteId(83);
const SIDE: u32 = 16;
const W: u32 = 320;
const H: u32 = 180;
const CLEAR: Color = Color::rgb(30, 40, 60);
const GREEN_RGBA: [u8; 4] = [40, 160, 70, 255];
/// The light that leaves a surface its own color.
const EVEN: Light = Light {
    ambient: 1.0,
    ..DEFAULT_LIGHT
};

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn picture() -> Vec<u8> {
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let v = |k: u32| (60 + 150 * (k % SIDE) / SIDE) as u8;
            [v(x * 3), v(y * 5), v(x + y), 255]
        })
        .collect()
}

/// An 8 × 4 m wall at z = 0, facing the camera (−z); `uv` of a corner's
/// (x, y).
fn wall(uv: impl Fn(f32, f32) -> Vec2, color: Color) -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v: Vec<DynVertex> = [(-4.0, 0.0), (4.0, 0.0), (-4.0, 4.0), (4.0, 4.0)]
        .iter()
        .map(|&(x, y)| DynVertex {
            uv: uv(x, y),
            ..DynVertex::new(Vec3::new(x, y, 0.0), n, color)
        })
        .collect();
    let mesh = DynamicMesh::new(&v, &[0, 2, 1, 1, 2, 3]).textured(WHITE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

/// `(UV wall's u, v)` for one repeat every 2 m, as a projected slot reads a
/// wall that faces −z.
fn world_uv(x: f32, y: f32) -> Vec2 {
    Vec2::new(x / 2.0, -y / 2.0)
}

/// One GPU test at a time, and Mesa's software filter exact (CI's Linux).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

fn renderer() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(W, H);
            r.upload_sprite_mipmapped(WHITE, SIDE, SIDE, &[255; (SIDE * SIDE * 4) as usize]);
            r.upload_sprite_mipmapped(PICTURE, SIDE, SIDE, &picture());
            let green: Vec<u8> = (0..SIDE * SIDE).flat_map(|_| GREEN_RGBA).collect();
            r.upload_sprite_mipmapped(GREEN, SIDE, SIDE, &green);
            r.upload_mesh(WALL, wall(|_, _| Vec2::new(0.0, 0.0), Color::WHITE));
            r.upload_mesh(MAPPED, wall(world_uv, Color::WHITE));
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn frame(r: &mut PcRenderer, model: ModelId, set: &SurfaceLayers, line: Option<f32>) -> Vec<u8> {
    r.begin_frame(CLEAR);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 2.0, -6.0),
        target: Vec3::new(0.0, 2.0, 0.0),
        fov_y: 55f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&EVEN);
    r.set_waterline(line);
    let layers = r.surface_layers(set);
    let params = ModelParams {
        filter: TexFilter::Bilinear,
        double_sided: true,
        layers,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(model, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

/// The pixel of the wall's point (x, y).
fn pixel(px: &[u8], x: f32, y: f32) -> [u8; 3] {
    let focal = H as f32 * 0.5 / (55f32.to_radians() * 0.5).tan();
    let sx = (W as f32 * 0.5 + x * focal / 6.0) as u32;
    let sy = (H as f32 * 0.5 - (y - 2.0) * focal / 6.0) as u32;
    let i = ((sy * W + sx) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

fn far(a: &[u8], b: &[u8], by: u8) -> usize {
    (a.as_chunks::<4>().0.iter())
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| (0..3).any(|k| p[k].abs_diff(q[k]) > by))
        .count()
}

/// Compare with `tests/golden/pc/<name>.png` (or bless it).
fn golden(frame: &[u8], name: &str) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() && !path.exists() {
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), W, H);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(frame).unwrap();
    }
    let file = std::fs::File::open(&path).expect("the golden (TRINO_BLESS=1 writes it)");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("a PNG");
    let mut want = vec![0; reader.output_buffer_size().expect("its size")];
    reader.next_frame(&mut want).expect("its pixels");
    let off = far(frame, &want, 2);
    assert!(off <= 60, "{name}: {off} pixels off the golden");
}

#[test]
fn the_fourth_slot_reads_the_reference() {
    let _gpu = gpu();
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let fourth = SurfaceLayer::new(GREEN, 1.0, LayerBlend::Multiply);
    let set = SurfaceLayers::painted().with(3, fourth);
    // The vertex alpha weighs it, and is no opacity then.
    r.upload_mesh(
        WALL,
        wall(|_, _| Vec2::new(0.0, 0.0), Color::rgba(0, 0, 0, 128)),
    );
    let white = Texel::new(1.0, 1.0, 1.0, 1.0);
    let green = Texel::from_bytes(GREEN_RGBA);
    let want = layers::shade4(
        &set,
        white,
        white,
        white,
        [0.0, 0.0, 0.0, 128.0 / 255.0],
        [white, white, white, green],
    );
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let got = pixel(&frame(&mut r, WALL, &set, None), 0.0, 2.0);
        for k in 0..3 {
            let want = want.rgb[k] * 255.0;
            assert!(
                (f32::from(got[k]) - want).abs() <= 2.0,
                "hw {hw}: {got:?} vs {want}"
            );
        }
    }
}

#[test]
fn a_projected_slot_is_a_slot_on_the_worlds_uvs() {
    let _gpu = gpu();
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let picture = SurfaceLayer::new(PICTURE, 1.0, LayerBlend::Multiply);
    let mapped = SurfaceLayers::painted().with(0, picture);
    // (Painted by white vertices: the weights are 1.)
    let triplanar = SurfaceLayers::painted().with(0, picture.triplanar(2.0));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let want = frame(&mut r, MAPPED, &mapped, None);
        let got = frame(&mut r, WALL, &triplanar, None);
        let off = far(&got, &want, 3);
        assert!(off < 200, "hw {hw}: {off} pixels differ");
        golden(&got, "layers2_triplanar");
    }
    // From above, a wall reads one line of the picture: x alone moves it.
    let above = SurfaceLayers::painted().with(0, picture.world(2.0));
    r.set_hw_tnl(true);
    let got = frame(&mut r, WALL, &above, None);
    let (low, high) = (pixel(&got, 0.3, 0.5), pixel(&got, 0.3, 3.5));
    assert!(
        (0..3).all(|k| low[k].abs_diff(high[k]) <= 2),
        "{low:?} {high:?}"
    );
}

#[test]
fn below_the_waterline_a_wall_darkens() {
    let _gpu = gpu();
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let set = SurfaceLayers::painted()
        .with(0, SurfaceLayer::new(PICTURE, 0.5, LayerBlend::Multiply))
        .wetting();
    r.upload_mesh(WALL, wall(world_uv, Color::WHITE));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let dry = frame(&mut r, WALL, &set, None);
        // Two heights of the water, one after the other and again: the
        // cached bind group follows.
        for (line, name) in [
            (1.0, "layers2_water_low"),
            (3.0, "layers2_water_high"),
            (1.0, "layers2_water_low"),
        ] {
            let wet = frame(&mut r, WALL, &set, Some(line));
            let (under, over) = (line - 0.4, line + 0.4);
            let luma = |p: [u8; 3]| p.iter().map(|&v| f32::from(v)).sum::<f32>();
            let ratio = luma(pixel(&wet, 0.7, under)) / luma(pixel(&dry, 0.7, under));
            assert!((0.5..0.8).contains(&ratio), "hw {hw} line {line}: {ratio}");
            let (a, b) = (pixel(&wet, 0.7, over), pixel(&dry, 0.7, over));
            assert!(
                (0..3).all(|k| a[k].abs_diff(b[k]) <= 2),
                "above {line}: {a:?} {b:?}"
            );
            golden(&wet, name);
        }
    }
}
