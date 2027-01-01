//! Issue #367: what a palette wall costs the GPU beside the same wall with
//! one texture, at 1080p with 4x MSAA, and each surface its blend reads. A
//! measurement for ADR 0123, not a gate:
//!
//! ```sh
//! cargo test --release -p trino-platform-pc --test palette_bench -- --ignored --nocapture
//! ```
//!
//! `TRINO_BENCH_FRAMES` (default 120) sets the measured frames per row and
//! round.

use trino_core::mip::{MipAlpha, downsample_rgba8_with};
use trino_core::palette::{ENTRY_USED, PaletteId, array_layers};
use trino_core::render3d::Camera3;
use trino_core::{
    Color, DynRes, Mat34, Material, ModelId, ModelParams, QualityPreset, QualitySettings, Renderer,
    SpriteId, TexFilter, Vec3,
};
use trino_platform_pc::{PaletteArray, PcRenderer, SimProfile};

const SCREEN: (u32, u32) = (1920, 1080);
const SIDE: u32 = 512;
const SURFACES: usize = 3;
const PICTURE: SpriteId = SpriteId(77);
const ROUNDS: usize = 6;
const WARMUP: usize = 30;

fn id() -> PaletteId {
    PaletteId::from_name("surfaces/bench")
}

fn table() -> Vec<u8> {
    let layers = array_layers(SURFACES);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, SURFACES as u8, layers as u8, 0]);
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    // Span, blend, dirt scale, variation's scale, brightness and hue.
    for v in [2.0f32, 0.25, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for i in 0..SURFACES {
        out.extend_from_slice(&[160, 140, 120, 0]);
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(SURFACES - 1) as u32).to_le_bytes());
        }
    }
    out
}

/// Texels that don't compress the caches' work away.
fn noise(seed: u32) -> Vec<u8> {
    (0..SIDE * SIDE * 4)
        .map(|i| {
            let h = (i ^ (seed << 23)).wrapping_mul(0x9E37_79B1);
            96 + (h >> 25) as u8
        })
        .collect()
}

/// Every level of `base`, down to 4 texels.
fn chain(base: Vec<u8>, mean: MipAlpha) -> Vec<Vec<u8>> {
    let mut levels = vec![base];
    let mut side = SIDE;
    while side > 4 {
        let mut next = vec![0; (side / 2 * side / 2 * 4) as usize];
        downsample_rgba8_with(levels.last().unwrap(), side, side, &mut next, mean);
        levels.push(next);
        side /= 2;
    }
    levels
}

fn upload(r: &mut PcRenderer) {
    r.upload_palette(id(), &table()).expect("a whole table");
    let layers = array_layers(SURFACES) as u32;
    for (which, mean) in [
        (PaletteArray::Color, MipAlpha::Opacity),
        (PaletteArray::Maps, MipAlpha::Linear),
    ] {
        let data: Vec<Vec<Vec<u8>>> = (0..layers)
            .map(|i| {
                let seed = i.min(SURFACES as u32 - 1) + 10 * (mean == MipAlpha::Linear) as u32;
                let mut base = noise(seed);
                if mean == MipAlpha::Opacity {
                    base.as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .for_each(|p| p[3] = 255);
                }
                chain(base, mean)
            })
            .collect();
        let levels: Vec<Vec<&[u8]>> = data
            .iter()
            .map(|l| l.iter().map(Vec::as_slice).collect())
            .collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(Vec::as_slice).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
    r.upload_sprite_mipmapped(PICTURE, SIDE, SIDE, &noise(5));
}

/// A wall over the whole picture, four repeats across; `entries` are its
/// corners' surfaces (`None`: no palette).
fn wall(entries: Option<[u8; 3]>) -> Vec<u8> {
    const CORNERS: [[f32; 3]; 3] = [[-8.0, -2.0, 0.0], [0.0, 10.0, 0.0], [8.0, -2.0, 0.0]];
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for v in CORNERS.as_flattened() {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, -1.0].repeat(3) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 12]);
    for i in [0u16, 1, 2] {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&24u32.to_le_bytes());
    for v in [-8.0f32, 2.0, 0.0, -10.0, 8.0, 2.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(entries) = entries {
        out.extend_from_slice(b"SURF");
        out.extend_from_slice(&20u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&id().0.to_le_bytes());
        for e in entries {
            out.extend_from_slice(&[e, 0, 255, 0]);
        }
    }
    out
}

#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn palette_wall_cost_per_surface() {
    let frames: usize = std::env::var("TRINO_BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native))
        .unwrap_or_else(|e| panic!("no adapter: {e}"));
    // The renderer times its frames on the GPU for dynamic resolution only:
    // one that cannot move, with a target no frame misses.
    r.apply_quality(&QualitySettings {
        dynamic_resolution: Some(DynRes {
            target_us: 10_000_000,
            min_scale: 1.0,
            max_scale: 1.0,
        }),
        ..QualitySettings::preset(QualityPreset::High)
    });
    r.set_internal_size(SCREEN.0, SCREEN.1);
    r.set_msaa(true);
    assert!(r.has_gpu_timer(), "no timestamp queries on this adapter");
    upload(&mut r);
    let rows = [
        ("one texture", None),
        ("palette, one surface", Some([0u8, 0, 0])),
        ("palette, two surfaces", Some([0, 0, 1])),
        ("palette, three surfaces", Some([0, 1, 2])),
    ];
    println!(
        "{} at {SCREEN:?}, 4x MSAA, {ROUNDS} rounds of {frames} frames a row",
        r.adapter_info()
    );
    let models: Vec<ModelId> = (0..rows.len() as u32).map(|i| ModelId(100 + i)).collect();
    for (model, (_, entries)) in models.iter().zip(rows) {
        r.upload_mesh(*model, wall(entries));
    }
    // The rows take turns, forwards and backwards: a GPU that changes its
    // clock as it goes would otherwise charge the change to one of them.
    let mut times = vec![Vec::new(); rows.len()];
    for round in 0..ROUNDS {
        let mut order: Vec<usize> = (0..rows.len()).collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for at in order {
            let params = ModelParams {
                texture: rows[at].1.is_none().then_some(PICTURE),
                filter: TexFilter::Bilinear,
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            for frame in 0..frames + WARMUP {
                r.begin_frame(Color::BLACK);
                r.set_camera(&Camera3 {
                    eye: Vec3::new(0.0, 2.0, -4.0),
                    target: Vec3::new(0.0, 2.0, 0.0),
                    fov_y: 55f32.to_radians(),
                    ..Camera3::DEFAULT
                });
                r.draw_model_matrix(models[at], &Mat34::IDENTITY, Material::VertexLit, &params);
                r.end_frame();
                r.wait_gpu();
                if frame >= WARMUP {
                    times[at].push(r.gpu_frame_us());
                }
            }
        }
    }
    let mut first = 0.0;
    for (at, ((name, _), times)) in rows.into_iter().zip(&mut times).enumerate() {
        let spread: Vec<String> = times
            .chunks(frames)
            .map(|round| format!("{:.2}", median(&mut round.to_vec())))
            .collect();
        let all = median(times);
        if at == 0 {
            first = all;
        }
        println!(
            "{name}: {all:.2} ms of GPU ({:+.2} ms); rounds {}",
            all - first,
            spread.join(" ")
        );
    }
}

/// The median of `us`, in milliseconds.
fn median(us: &mut [u32]) -> f64 {
    us.sort_unstable();
    f64::from(us[us.len() / 2]) / 1000.0
}
