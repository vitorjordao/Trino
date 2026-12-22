//! Surface layers (Bongo-Kart #82, ADR 0047) on the PC renderer: a floor
//! whose texture is blended with up to three layers by a control texture
//! reads the colors `trino_core::layers::shade` predicts, on the GPU T&L
//! path and on the CPU T&L path alike (the oracle); a set of layers whose
//! weights are all zero draws the base; the PC's console profiles draw the
//! base alone; the untiled second sample changes the picture; the relief
//! tilts the sun's light by the layers' heights, the opposite way with the
//! sun on the other side. Evidence PNGs in `target/evidence/surface-layers`.
//! GPU-gated like the goldens.

use std::path::{Path, PathBuf};

use trino_core::layers::{self, LayerBlend, SurfaceLayer, SurfaceLayers, Texel};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, DynVertex, DynamicMesh, LayersId, Light, Mat34, Material, ModelId, ModelParams,
    Renderer, Shading, SpriteId, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const FLOOR: ModelId = ModelId(51);
const BASE: SpriteId = SpriteId(61);
const LAYER_A: SpriteId = SpriteId(62);
const LAYER_B: SpriteId = SpriteId(63);
const LAYER_C: SpriteId = SpriteId(64);
const CONTROL: SpriteId = SpriteId(65);
/// A base with a pattern (the untile and evidence frames).
const PATTERN: SpriteId = SpriteId(66);
/// Heights rising along u (the relief).
const RAMP: SpriteId = SpriteId(67);
/// The control's other weights (set per test).
const CONTROL_B: SpriteId = SpriteId(68);
const SIDE: u32 = 16;
const CLEAR: Color = Color::rgb(30, 40, 60);
const W: u32 = 320;
const H: u32 = 180;

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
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

fn evidence(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/surface-layers")
        .join(name)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn flat(c: [u8; 4]) -> Vec<u8> {
    (0..SIDE * SIDE).flat_map(|_| c).collect()
}

/// A soft blotchy pattern: a base with something to untile and to show.
fn pattern() -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let a = ((x * 7 + y * 3) % SIDE) as f32 / SIDE as f32;
            let b = ((x * 2 + y * 5) % SIDE) as f32 / SIDE as f32;
            let v = |k: f32| (60.0 + 150.0 * k) as u8;
            px.extend_from_slice(&[v(a), v(0.5 * a + 0.5 * b), v(b), 255]);
        }
    }
    px
}

/// Heights 0 → 1 along u, mid-grey color.
fn ramp() -> Vec<u8> {
    let mut px = Vec::new();
    for _y in 0..SIDE {
        for x in 0..SIDE {
            let h = (x as f32 / (SIDE - 1) as f32 * 255.0) as u8;
            px.extend_from_slice(&[128, 128, 128, h]);
        }
    }
    px
}

/// A 40 × 40 m floor around the origin, the texture repeating every 8 m.
fn floor_blob() -> Vec<u8> {
    let n = Vec3::new(0.0, 1.0, 0.0);
    let white = Color::rgb(255, 255, 255);
    let mut v = Vec::new();
    let mut i = Vec::new();
    // Subdivided (8 × 8): fog and lights interpolate per vertex.
    let cells = 8;
    for zi in 0..=cells {
        for xi in 0..=cells {
            let x = -20.0 + 40.0 * xi as f32 / cells as f32;
            let z = -20.0 + 40.0 * zi as f32 / cells as f32;
            v.push(DynVertex {
                uv: Vec2::new(x / 8.0, z / 8.0),
                ..DynVertex::new(Vec3::new(x, 0.0, z), n, white)
            });
        }
    }
    for zi in 0..cells {
        for xi in 0..cells {
            let a = (zi * (cells + 1) + xi) as u16;
            let b = a + 1;
            let c = a + (cells + 1) as u16;
            let d = c + 1;
            i.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let mesh = DynamicMesh::new(&v, &i).textured(BASE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

const BASE_RGBA: [u8; 4] = [90, 110, 150, 255];
const A_RGBA: [u8; 4] = [220, 80, 40, 180];
const B_RGBA: [u8; 4] = [200, 200, 90, 128];
const C_RGBA: [u8; 4] = [40, 160, 70, 255];

fn upload(r: &mut PcRenderer, control: [u8; 4]) {
    r.upload_mesh(FLOOR, floor_blob());
    r.upload_sprite_mipmapped(BASE, SIDE, SIDE, &flat(BASE_RGBA));
    r.upload_sprite_mipmapped(LAYER_A, SIDE, SIDE, &flat(A_RGBA));
    r.upload_sprite_mipmapped(LAYER_B, SIDE, SIDE, &flat(B_RGBA));
    r.upload_sprite_mipmapped(LAYER_C, SIDE, SIDE, &flat(C_RGBA));
    r.upload_sprite_mipmapped(CONTROL, SIDE, SIDE, &flat(control));
    r.upload_sprite_mipmapped(CONTROL_B, SIDE, SIDE, &flat([0, 0, 0, 255]));
    r.upload_sprite_mipmapped(PATTERN, SIDE, SIDE, &pattern());
    r.upload_sprite_mipmapped(RAMP, SIDE, SIDE, &ramp());
}

fn three_layers(control: SpriteId) -> SurfaceLayers {
    SurfaceLayers::new(control, 4.0)
        .with(
            0,
            SurfaceLayer::new(LAYER_A, 1.5, LayerBlend::Height { sharpness: 160 }),
        )
        .with(
            1,
            SurfaceLayer::new(LAYER_B, 0.75, LayerBlend::Overlay).turned(0.2),
        )
        .with(2, SurfaceLayer::new(LAYER_C, 2.25, LayerBlend::Multiply))
}

/// The floor seen from above, unlit (the texel reaches the screen as is)
/// or lit by `light`.
fn frame(
    r: &mut PcRenderer,
    texture: SpriteId,
    layers: Option<SurfaceLayers>,
    light: Option<&Light>,
) -> Vec<u8> {
    r.begin_frame(CLEAR);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 9.0, -6.0),
        target: Vec3::new(0.0, 0.0, 2.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(light.unwrap_or(&DEFAULT_LIGHT));
    // (Asked every frame: the renderer interns by value.)
    let layers = layers.map_or(LayersId::NONE, |l| r.surface_layers(&l));
    let params = ModelParams {
        shading: if light.is_some() {
            Shading::Gouraud
        } else {
            Shading::Unlit
        },
        texture: Some(texture),
        filter: TexFilter::Bilinear,
        layers,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    r.read_offscreen()
}

fn at(px: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

/// Mean absolute difference per channel over the whole frame, and the
/// largest one.
fn diff(a: &[u8], b: &[u8]) -> (f32, u8) {
    let mut sum = 0u64;
    let mut max = 0u8;
    for (x, y) in a.iter().zip(b) {
        let d = x.abs_diff(*y);
        sum += d as u64;
        max = max.max(d);
    }
    (sum as f32 / a.len() as f32, max)
}

fn expected(layers: &SurfaceLayers, control: [u8; 4]) -> [f32; 3] {
    let t = |c: [u8; 4]| Texel::from_bytes(c);
    let out = layers::shade(
        layers,
        t(BASE_RGBA),
        t(BASE_RGBA),
        t(control),
        [t(A_RGBA), t(B_RGBA), t(C_RGBA)],
    );
    out.rgb.map(|v| v.clamp(0.0, 1.0) * 255.0)
}

#[test]
fn layers_blend_like_the_cpu_reference_on_both_paths() {
    let _g = gpu();
    // Weights that exercise each mode: the height layer half in, the
    // overlay and the multiply partway.
    for control in [
        [128, 90, 200, 0],
        [255, 0, 0, 0],
        [0, 255, 255, 0],
        [60, 160, 30, 0],
    ] {
        for hw in [true, false] {
            let Some(mut r) = headless(SimProfile::Native) else {
                return;
            };
            r.set_hw_tnl(hw);
            upload(&mut r, control);
            let l = three_layers(CONTROL);
            let px = frame(&mut r, BASE, Some(l), None);
            let want = expected(&l, control);
            // The middle of the floor (flat colors: every pixel is the same).
            let got = at(&px, W / 2, H * 2 / 3);
            for c in 0..3 {
                assert!(
                    (got[c] as f32 - want[c]).abs() <= 2.0,
                    "control {control:?} hw {hw}: got {got:?}, want {want:?}"
                );
            }
        }
    }
}

#[test]
fn zero_weights_draw_the_base_and_the_paths_agree() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r, [0, 0, 0, 0]);
    let plain = frame(&mut r, PATTERN, None, None);
    let zero = frame(&mut r, PATTERN, Some(three_layers(CONTROL)), None);
    let (mean, max) = diff(&plain, &zero);
    assert!(
        mean < 0.05 && max <= 1,
        "zero weights: mean {mean}, max {max}"
    );
    // The oracle: the GPU T&L path and the CPU T&L path, same layers.
    let l = three_layers(CONTROL);
    let mut r2 = headless(SimProfile::Native).unwrap();
    upload(&mut r2, [140, 80, 160, 200]);
    r2.set_hw_tnl(true);
    let gpu_px = frame(&mut r2, PATTERN, Some(l.untiled()), None);
    r2.set_hw_tnl(false);
    let cpu_px = frame(&mut r2, PATTERN, Some(l.untiled()), None);
    let (mean, max) = diff(&gpu_px, &cpu_px);
    assert!(
        mean <= 1.0 / 255.0 * 255.0 && max <= 8,
        "paths: mean {mean}, max {max}"
    );
    write_png(&evidence("paths_gpu.png"), W, H, &gpu_px);
    write_png(&evidence("paths_cpu.png"), W, H, &cpu_px);
}

#[test]
fn untiling_changes_the_floor_where_the_control_says() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // Alpha 255: the second sample everywhere.
    upload(&mut r, [0, 0, 0, 255]);
    let plain = frame(&mut r, PATTERN, None, None);
    let untiled = frame(
        &mut r,
        PATTERN,
        Some(SurfaceLayers::new(CONTROL, 4.0).untiled()),
        None,
    );
    let (mean, _) = diff(&plain, &untiled);
    assert!(mean > 2.0, "the second sample shows: mean diff {mean}");
    // Untile off with the same control: the base.
    let off = frame(
        &mut r,
        PATTERN,
        Some(SurfaceLayers::new(CONTROL, 4.0)),
        None,
    );
    let (mean, max) = diff(&plain, &off);
    assert!(mean < 0.05 && max <= 1, "untile off: {mean} {max}");
    write_png(&evidence("untile_off.png"), W, H, &plain);
    write_png(&evidence("untile_on.png"), W, H, &untiled);
}

#[test]
fn console_profiles_draw_the_base_alone() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert!(!r.caps().surface_layers);
        // They hand out no ids: the draw is the one without layers.
        assert_eq!(r.surface_layers(&three_layers(CONTROL)), LayersId::NONE);
        upload(&mut r, [255, 255, 255, 255]);
        let base = {
            r.begin_frame(CLEAR);
            frame(&mut r, BASE, None, None)
        };
        let layered = frame(
            &mut r,
            BASE,
            Some(three_layers(CONTROL).untiled().with_relief(40)),
            None,
        );
        let (mean, max) = diff(&base, &layered);
        assert!(mean == 0.0 && max == 0, "{profile:?}: {mean} {max}");
    }
}

/// The PC hands out one id per set, by value: the same set (even a copy)
/// the same id, another set another, and the draws that share it share a
/// bind group.
#[test]
fn the_renderer_interns_layers_by_value() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    assert!(r.caps().surface_layers);
    let a = three_layers(CONTROL);
    let b = three_layers(CONTROL).untiled();
    let ia = r.surface_layers(&a);
    let ib = r.surface_layers(&b);
    assert!(!ia.is_none() && !ib.is_none() && ia != ib);
    assert_eq!(r.surface_layers(&a.clone()), ia);
    assert_eq!(r.surface_layers(&b), ib);
}

/// A low sun from +x or −x.
fn sun(from_x: f32) -> Light {
    Light {
        dir: Vec3::new(-from_x, -0.35, 0.1),
        ambient: 0.3,
        ..DEFAULT_LIGHT
    }
}

/// The median, over the floor's pixels, of `b`'s luma minus `a`'s: the
/// ramp's long gentle slope, not its seam (a drop within one texel).
fn median_luma_change(a: &[u8], b: &[u8]) -> f32 {
    let luma = |p: &[u8]| p[0] as f32 * 0.2126 + p[1] as f32 * 0.7152 + p[2] as f32 * 0.0722;
    let mut d: Vec<f32> = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, _)| p[..3] != [CLEAR.r, CLEAR.g, CLEAR.b])
        .map(|(p, q)| luma(q) - luma(p))
        .collect();
    d.sort_by(|x, y| x.total_cmp(y));
    d[d.len() / 2]
}

#[test]
fn relief_tilts_the_sun_by_the_layers_heights() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // The ramp layer everywhere (weight 1, height blend): heights rise
    // along +u = +x, so the relief's normal leans toward −x.
    upload(&mut r, [255, 0, 0, 0]);
    // The ramp repeats every 2 m: a 0.2 m rise is a 5.7° tilt.
    let l = SurfaceLayers::new(CONTROL, 4.0).with(
        0,
        SurfaceLayer::new(RAMP, 4.0, LayerBlend::Height { sharpness: 255 }),
    );
    let mut luma = [[0.0f32; 2]; 2];
    for (hw_i, hw) in [true, false].into_iter().enumerate() {
        r.set_hw_tnl(hw);
        for (si, side) in [1.0f32, -1.0].into_iter().enumerate() {
            let light = sun(side);
            let flat = frame(&mut r, BASE, Some(l), Some(&light));
            let relief = frame(&mut r, BASE, Some(l.with_relief(200)), Some(&light));
            luma[hw_i][si] = median_luma_change(&flat, &relief);
            if hw {
                write_png(
                    &evidence(&format!(
                        "relief_sun_{}.png",
                        if side > 0.0 { "east" } else { "west" }
                    )),
                    W,
                    H,
                    &relief,
                );
                write_png(
                    &evidence(&format!(
                        "flat_sun_{}.png",
                        if side > 0.0 { "east" } else { "west" }
                    )),
                    W,
                    H,
                    &flat,
                );
            }
        }
    }
    for (hw, l) in luma.iter().enumerate() {
        // Sun from +x: the faces lean away, darker; from −x, brighter.
        assert!(l[0] < -1.0 && l[1] > 1.0, "hw {}: {:?}", hw == 0, l);
    }
    // Both paths shade the relief alike.
    assert!(
        (luma[0][0] - luma[1][0]).abs() < 1.5 && (luma[0][1] - luma[1][1]).abs() < 1.5,
        "{luma:?}"
    );
}

#[test]
fn evidence_a_floor_with_and_without_layers() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r, [0, 0, 0, 0]);
    // A blotchy control: the weights change across the floor.
    let mut ctl = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let fx = x as f32 / SIDE as f32;
            let fy = y as f32 / SIDE as f32;
            let w = |k: f32| (k.clamp(0.0, 1.0) * 255.0) as u8;
            ctl.extend_from_slice(&[
                w(1.0 - 2.0 * (fx - 0.3).abs() - fy * 0.3),
                w(fy),
                w(2.0 * (fx - 0.6)),
                w(fx * fy * 2.0),
            ]);
        }
    }
    r.upload_sprite_mipmapped(CONTROL_B, SIDE, SIDE, &ctl);
    let light = sun(0.8);
    let plain = frame(&mut r, PATTERN, None, Some(&light));
    let rich = frame(
        &mut r,
        PATTERN,
        Some(
            three_layers(CONTROL_B)
                .with(
                    0,
                    SurfaceLayer::new(RAMP, 1.5, LayerBlend::Height { sharpness: 200 }),
                )
                .untiled()
                .with_relief(60),
        ),
        Some(&light),
    );
    write_png(&evidence("floor_plain.png"), W, H, &plain);
    write_png(&evidence("floor_layers.png"), W, H, &rich);
    assert_ne!(plain, rich);
}
