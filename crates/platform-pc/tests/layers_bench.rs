//! Issue #188: what the fourth slot, a projected slot and the waterline cost
//! the GPU beside a wall of three slots, at 1080p with 4x MSAA. A measurement
//! for ADR 0123, not a gate:
//!
//! ```sh
//! cargo test --release -p trino-platform-pc --test layers_bench -- --ignored --nocapture
//! ```
//!
//! `TRINO_BENCH_FRAMES` (default 120) sets the measured frames per row and
//! round.

use trino_core::render3d::Camera3;
use trino_core::{
    Color, DynRes, DynVertex, DynamicMesh, LayerBlend, Mat34, Material, ModelId, ModelParams,
    QualityPreset, QualitySettings, Renderer, SpriteId, SurfaceLayer, SurfaceLayers, TexFilter,
    Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const SCREEN: (u32, u32) = (1920, 1080);
const SIDE: u32 = 512;
const ROUNDS: usize = 6;
const WARMUP: usize = 30;
const WALL: ModelId = ModelId(100);
const BASE: SpriteId = SpriteId(80);
const SLOTS: [SpriteId; 4] = [SpriteId(81), SpriteId(82), SpriteId(83), SpriteId(84)];

/// Texels that don't compress the caches' work away.
fn noise(seed: u32) -> Vec<u8> {
    (0..SIDE * SIDE * 4)
        .map(|i| {
            let h = (i ^ (seed << 23)).wrapping_mul(0x9E37_79B1);
            96 + (h >> 25) as u8
        })
        .collect()
}

/// A wall over the whole picture, four repeats across, every slot painted
/// fully.
fn wall() -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [
        ([-8.0, -2.0], [-8.0, 2.0]),
        ([0.0, 10.0], [0.0, -10.0]),
        ([8.0, -2.0], [8.0, 2.0]),
    ]
    .map(|([x, y], [u, w]): ([f32; 2], [f32; 2])| DynVertex {
        uv: Vec2::new(u, w),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    let mesh = DynamicMesh::new(&v, &[0, 1, 2]).textured(BASE);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn ground_layers_cost_at_1080p() {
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
    for (i, id) in [BASE].into_iter().chain(SLOTS).enumerate() {
        r.upload_sprite_mipmapped(id, SIDE, SIDE, &noise(i as u32));
    }
    r.upload_mesh(WALL, wall());
    let slot = |i: usize| SurfaceLayer::new(SLOTS[i], 1.0, LayerBlend::Multiply);
    let three = SurfaceLayers::painted()
        .with(0, slot(0))
        .with(1, slot(1))
        .with(2, slot(2));
    let four = three.with(3, slot(3));
    // (Name, layers, the water's height.)
    let rows = [
        ("three slots", three, None),
        ("four slots", four, None),
        (
            "four slots, one seen from above",
            four.with(3, slot(3).world(2.0)),
            None,
        ),
        (
            "four slots, one from three sides",
            four.with(3, slot(3).triplanar(2.0)),
            None,
        ),
        (
            "four slots, half under a waterline",
            four.wetting(),
            Some(2.0),
        ),
    ];
    println!(
        "{} at {SCREEN:?}, 4x MSAA, {ROUNDS} rounds of {frames} frames a row",
        r.adapter_info()
    );
    // The rows take turns, forwards and backwards: a GPU that changes its
    // clock as it goes would otherwise charge the change to one of them.
    let mut times = vec![Vec::new(); rows.len()];
    for round in 0..ROUNDS {
        let mut order: Vec<usize> = (0..rows.len()).collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for at in order {
            let (_, set, line) = rows[at];
            for frame in 0..frames + WARMUP {
                r.begin_frame(Color::BLACK);
                r.set_camera(&Camera3 {
                    eye: Vec3::new(0.0, 2.0, -4.0),
                    target: Vec3::new(0.0, 2.0, 0.0),
                    fov_y: 55f32.to_radians(),
                    ..Camera3::DEFAULT
                });
                r.set_waterline(line);
                let params = ModelParams {
                    filter: TexFilter::Bilinear,
                    double_sided: true,
                    layers: r.surface_layers(&set),
                    ..ModelParams::DEFAULT
                };
                r.draw_model_matrix(WALL, &Mat34::IDENTITY, Material::VertexLit, &params);
                r.end_frame();
                r.wait_gpu();
                if frame >= WARMUP {
                    times[at].push(r.gpu_frame_us());
                }
            }
        }
    }
    let mut first = 0.0;
    for (at, ((name, ..), times)) in rows.into_iter().zip(&mut times).enumerate() {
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
