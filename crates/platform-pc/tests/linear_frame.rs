//! What a frame that holds linear light costs (issue #300, ADR 0090): the
//! opaque draws' order from near to far, with the picture it must not change,
//! and the measurement by the GPU's own zones, the base way and the new one
//! in turns, on the machine it runs on.
//!
//! ```text
//! cargo test --release -p trino-platform-pc --features trino-core/trace \
//!     --test linear_frame -- --ignored --nocapture
//! ```
//! `TRINO_POWER=low|high` picks the adapter, `TRINO_BENCH_SIZE=1920x1080` the
//! picture, `TRINO_BENCH_FRAMES=120` the frames of each turn.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::headless;
use trino_core::lit::{LinearBlend, LinearLight};
use trino_core::trace::{TracePlatform, track};
use trino_core::{
    AmbientOcclusion, Atmosphere, Bloom, Camera3, Color, DynVertex, DynamicMesh, Light, Mat34,
    Material, ModelId, ModelParams, PostSettings, QualitySettings, Renderer, ScenePrecision,
    Shading, ShadowCast, ShadowSettings, SpriteId, Tonemap, Vec2, Vec3,
};
use trino_platform_pc::trace_host::TraceHost;
use trino_platform_pc::{PcRenderer, SimProfile};

const WALL: ModelId = ModelId(0x3101);
const POST: ModelId = ModelId(0x3102);
const HOLES: SpriteId = SpriteId(0x3111);
const BRICKS: SpriteId = SpriteId(0x3112);

/// One GPU test at a time in this binary (see `local_lights.rs`).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sheet of `n` × `n` cells, one unit wide, toward the camera (`up`: flat
/// on the ground), waving by `wave`.
fn sheet(n: u16, up: bool, wave: f32, c: Color) -> (Vec<DynVertex>, Vec<u16>) {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for b in 0..=n {
        for a in 0..=n {
            let (x, y) = (a as f32 / n as f32 - 0.5, b as f32 / n as f32 - 0.5);
            let h = wave * ((x * 9.0).sin() + (y * 7.0).cos());
            let (p, normal) = if up {
                (Vec3::new(x, h, y), Vec3::new(0.0, 1.0, 0.0))
            } else {
                (Vec3::new(x, y, h), Vec3::new(0.0, 0.0, -1.0))
            };
            v.push(DynVertex {
                uv: Vec2::new(x * 4.0, y * 4.0),
                ..DynVertex::new(p, normal, c)
            });
            if a < n && b < n {
                let k = b * (n + 1) + a;
                i.extend([k, k + n + 1, k + 1, k + 1, k + n + 1, k + n + 2]);
            }
        }
    }
    (v, i)
}

fn blob((v, i): &(Vec<DynVertex>, Vec<u16>)) -> Vec<u8> {
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(v, i)
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut b).unwrap();
    b
}

fn renderer(size: (u32, u32), msaa: u8) -> Option<PcRenderer> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(size.0, size.1);
    r.apply_quality(&QualitySettings {
        msaa,
        ..QualitySettings::default()
    });
    r.set_hw_tnl(true);
    // (The ids go against the distance: by state alone the far ones may
    // come first.)
    r.upload_mesh(
        WALL,
        blob(&sheet(12, false, 0.0, Color::rgb(190, 170, 150))),
    );
    r.upload_mesh(POST, blob(&sheet(2, false, 0.0, Color::rgb(120, 160, 110))));
    let holes: Vec<u8> = (0..64)
        .flat_map(|i| [120, 200, 90, if i % 3 == 0 { 0 } else { 255 }])
        .collect();
    r.upload_sprite(HOLES, 8, 8, &holes);
    let bricks: Vec<u8> = (0..64)
        .flat_map(|i| [200, 150 + (i % 8) as u8 * 6, 120, 255])
        .collect();
    r.upload_sprite(BRICKS, 8, 8, &bricks);
    Some(r)
}

fn placed(x: f32, y: f32, z: f32, s: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(s, s, s), Vec3::new(x, y, z))
}

const LIGHT: Light = Light {
    dir: Vec3::new(0.35, -0.8, 0.45),
    ..trino_core::DEFAULT_LIGHT
};

/// A street: walls one behind the other out to 120 m, solid and with holes,
/// drawn from the far end, and a sky behind them all.
fn street(r: &mut PcRenderer, scale: f32) -> u32 {
    let mut draws = 0;
    let mut put = |r: &mut PcRenderer, model, m: Mat34, p: &ModelParams| {
        r.draw_model_matrix(model, &m, Material::VertexLit, p);
        draws += 1;
    };
    let sky = ModelParams {
        shading: Shading::Unlit,
        tint: Color::rgb(120, 160, 220),
        ..ModelParams::DEFAULT
    }
    .with_order(7);
    put(
        r,
        WALL,
        placed(0.0, 0.0, 200.0 * scale, 600.0 * scale),
        &sky,
    );
    for k in (0..40).rev() {
        let z = 3.0 * k as f32 + 1.0;
        for side in [-1.0f32, 0.0, 1.0] {
            let holes = (k + side as i32).rem_euclid(3) == 0;
            let p = ModelParams {
                texture: Some(if holes { HOLES } else { BRICKS }),
                gloss: 60,
                shadow: ShadowCast::Mesh,
                ..ModelParams::DEFAULT
            };
            let model = if k % 2 == 0 { WALL } else { POST };
            let at = placed(
                side * (1.5 + 0.1 * z) * scale,
                0.4 * scale,
                z * scale,
                2.4 * scale,
            );
            put(r, model, at, &p);
        }
    }
    draws
}

fn frame(r: &mut PcRenderer, scale: f32, look: impl FnOnce(&mut PcRenderer)) -> u32 {
    r.begin_frame(Color::rgb(90, 130, 170));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 1.0 * scale, -4.0 * scale),
        target: Vec3::new(0.0, 0.6 * scale, 4.0 * scale),
        ..Camera3::DEFAULT
    });
    r.set_light(&LIGHT);
    look(r);
    let draws = street(r, scale);
    r.end_frame();
    draws
}

/// Near to far or by state alone, with a sky asked for last: one picture,
/// and the runs that share a call are still shared inside a band.
#[test]
fn the_order_of_opaque_draws_changes_no_pixel() {
    let _g = gpu();
    let Some(mut r) = renderer((480, 270), 1) else {
        return;
    };
    for scale in [1.0, 1.0 / 64.0] {
        let mut calls = Vec::new();
        let mut shots = Vec::new();
        for bands in [false, true] {
            r.set_opaque_bands(bands);
            let draws = frame(&mut r, scale, |_| {});
            assert_eq!(r.stats().tnl.pc_gpu_draws, draws, "all on the GPU path");
            calls.push(r.frame_times().draw_calls);
            shots.push(r.read_offscreen());
        }
        println!("scale {scale}: {calls:?} calls of 121 draws");
        assert!(shots[0] == shots[1], "scale {scale}: another picture");
        let distinct = shots[0].as_chunks::<4>().0.iter();
        let distinct: std::collections::HashSet<_> = distinct.collect();
        assert!(distinct.len() > 50, "it shows the street");
        // Six kinds of state before; no more than that in each octave.
        assert!(calls[0] < calls[1] && calls[1] <= 40, "{calls:?}");
    }
}

/// A turn of the bench.
struct Turn {
    name: &'static str,
    precision: ScenePrecision,
    /// The dynamic mesh as three vertices a triangle (flat shading asks for
    /// them) or each vertex once.
    whole: bool,
    bands: bool,
}

/// The base way and the new one in turns, by the GPU's zones. The occlusion
/// has no old way left in the code: compare its `ao apply` with this file
/// run on the commit before it.
#[test]
#[ignore = "a measurement: run it by hand, in release"]
fn linear_frame_by_zone() {
    let _g = gpu();
    let var = |k: &str| std::env::var(k).ok();
    let size = var("TRINO_BENCH_SIZE").and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    let size = size.unwrap_or((1920, 1080));
    let frames: usize = (var("TRINO_BENCH_FRAMES").and_then(|s| s.parse().ok())).unwrap_or(60);
    if !trino_core::trace::ENABLED {
        println!("no zones: build with --features trino-core/trace");
        return;
    }
    let turns = [
        Turn {
            name: "base",
            precision: ScenePrecision::Bits64,
            whole: true,
            bands: false,
        },
        Turn {
            name: "32 bits",
            precision: ScenePrecision::Bits32,
            whole: true,
            bands: false,
        },
        Turn {
            name: "near to far",
            precision: ScenePrecision::Bits64,
            whole: true,
            bands: true,
        },
        Turn {
            name: "shared vertices",
            precision: ScenePrecision::Bits64,
            whole: false,
            bands: false,
        },
        Turn {
            name: "all",
            precision: ScenePrecision::Bits32,
            whole: false,
            bands: true,
        },
    ];
    let cloth = sheet(140, true, 0.02, Color::rgb(200, 60, 60));
    for msaa in [1u8, 4] {
        let Some(mut r) = renderer(size, msaa) else {
            return;
        };
        println!(
            "\n{} at {}x{}, {msaa}x MSAA",
            r.adapter_info(),
            size.0,
            size.1
        );
        // zone -> µs of each frame, per turn; the work, per turn.
        let mut seen: Vec<Vec<(String, Vec<f64>)>> = vec![Vec::new(); turns.len()];
        let mut work = vec![String::new(); turns.len()];
        // The first round warms the pipelines and the clocks.
        for round in 0..5 {
            for k in 0..turns.len() {
                // Forward, then backward.
                let k = if round % 2 == 0 {
                    k
                } else {
                    turns.len() - 1 - k
                };
                let turn = &turns[k];
                r.set_opaque_bands(turn.bands);
                let post = PostSettings {
                    tonemap: Tonemap::Neutral,
                    bloom: Some(Bloom::DEFAULT),
                    precision: turn.precision,
                    ..PostSettings::DEFAULT
                };
                let look = |r: &mut PcRenderer| {
                    r.set_post(Some(&post));
                    r.set_linear_blend(Some(&LinearBlend::ALL));
                    r.set_linear_light(Some(&LinearLight::from_light(&LIGHT)));
                    r.set_shadows(Some(&ShadowSettings::default()));
                    r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
                    r.set_atmosphere(Some(&Atmosphere::DUSK));
                    let mesh = DynamicMesh::new(&cloth.0, &cloth.1);
                    let shading = if turn.whole {
                        Shading::Flat
                    } else {
                        Shading::Gouraud
                    };
                    let p = ModelParams {
                        shading,
                        ..ModelParams::DEFAULT
                    };
                    r.draw_mesh(&mesh, &placed(0.0, 0.0, 1.0, 6.0), &p);
                };
                let lines = Rc::new(RefCell::new(String::new()));
                let sink = lines.clone();
                let mut host = TraceHost::start(
                    TracePlatform::Pc,
                    "linear-frame",
                    Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
                )
                .expect("the ring installs");
                for _ in 0..frames {
                    frame(&mut r, 1.0, look);
                    r.wait_gpu();
                    host.frame();
                }
                host.finish();
                let t = r.frame_times();
                let m = r.scene_memory();
                work[k] = format!(
                    "{:.1} MB of float targets, {} KB of dynamic mesh, {} calls",
                    (m.scene + m.second + m.msaa + m.chain) as f64 / 1e6,
                    t.dynamic_bytes / 1000,
                    t.draw_calls,
                );
                if round == 0 {
                    continue;
                }
                let t = trino_trace::collect(&lines.borrow()).unwrap();
                let s = t.session("linear-frame").unwrap();
                for z in s.zones.iter().filter(|z| z.track == track::GPU) {
                    let name = s.name_of(z.name);
                    let us = z.dur as f64;
                    match seen[k].iter_mut().find(|(n, _)| n == name) {
                        Some((_, v)) => v.push(us),
                        None => seen[k].push((name.to_string(), vec![us])),
                    }
                }
            }
        }
        if seen[0].is_empty() {
            println!("this adapter has no timestamp queries: no zones");
        }
        print!("{:<14}", "ms (median)");
        turns.iter().for_each(|t| print!("{:>17}", t.name));
        println!();
        let names: Vec<String> = seen[0].iter().map(|(n, _)| n.clone()).collect();
        for name in names {
            print!("{name:<14}");
            for turn in &mut seen {
                let v = turn.iter_mut().find(|(n, _)| *n == name);
                let ms = v.map_or(f64::NAN, |(_, v)| {
                    v.sort_by(f64::total_cmp);
                    v[v.len() / 2] / 1000.0
                });
                print!("{ms:>17.3}");
            }
            println!();
        }
        for (t, w) in turns.iter().zip(&work) {
            println!("{:<16} {w}", t.name);
        }
    }
}
