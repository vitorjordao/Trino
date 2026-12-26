//! What the sun's shadow map costs the main thread, and what it sends to the
//! GPU, a frame (`--ignored --nocapture`, release): a level of 360 still
//! casters and 12 posed ones under a camera that turns, without shadows,
//! with a map, and with a map whose casters are pulled in
//! ([`ShadowSettings::normal_bias`]); then the cases that keep nothing:
//! every caster moving, each frame or every second one, and a lens that zooms
//! (another texel each frame); then a level past `MemoryPolicy::shadow_casters`.

use std::time::Instant;

use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AnimRef, ClipId, Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams,
    Renderer, ShadowCast, ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PcRenderer, SimProfile};

/// The CPU time this thread ran, µs (not the wall's, which a busy machine
/// stretches).
#[cfg(target_os = "linux")]
fn thread_us(_: Instant) -> f64 {
    #[repr(C)]
    struct Timespec {
        s: std::ffi::c_long,
        ns: std::ffi::c_long,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: std::ffi::c_int, at: *mut Timespec) -> std::ffi::c_int;
    }
    const CLOCK_THREAD_CPUTIME_ID: std::ffi::c_int = 3;
    let mut t = Timespec { s: 0, ns: 0 };
    // SAFETY: the C library's own signature on 64-bit Linux, `t` is ours.
    assert_eq!(unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
    t.s as f64 * 1e6 + t.ns as f64 / 1e3
}

/// The wall's time, where the thread's isn't at hand.
#[cfg(not(target_os = "linux"))]
fn thread_us(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e6
}

const KINDS: u32 = 12;
const STILL: u32 = 360;
const POSED: u32 = 12;
const WARM: u32 = 30;
const FRAMES: u32 = 120;
const FLOOR: ModelId = ModelId(0x3150);
const RIG: ModelId = ModelId(0x3151);

/// A lathe of `rings` × `sides` quads, 3 m tall.
fn lathe(rings: u16, sides: u16) -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for r in 0..=rings {
        let y = f32::from(r) / f32::from(rings) * 3.0;
        for s in 0..sides {
            let (sin, cos) = (std::f32::consts::TAU * f32::from(s) / f32::from(sides)).sin_cos();
            let wide = 0.4 + 0.15 * (y * 4.0).sin();
            let at = Vec3::new(wide * cos, y, wide * sin);
            v.push(DynVertex::new(at, Vec3::new(cos, 0.0, sin), Color::WHITE));
            if r < rings {
                let (a, b) = (r * sides + s, r * sides + (s + 1) % sides);
                i.extend([a, a + sides, b, b, a + sides, b + sides]);
            }
        }
    }
    bake(&v, &i)
}

fn bake(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    bias: Option<f32>,
    moving: bool,
    zoom: bool,
    /// Frames between two steps of what moves.
    every: u32,
    /// `MemoryPolicy::shadow_casters`.
    limit: u64,
}

fn frame(r: &mut PcRenderer, c: &Case, n: u32) {
    let t = n as f32 / 60.0;
    let stepped = (n / c.every * c.every) as f32 / 60.0;
    r.begin_frame(Color::BLACK);
    let turn = 0.3 * t;
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 6.0, 0.0),
        target: Vec3::new(turn.sin() * 10.0, 3.0, turn.cos() * 10.0),
        fov_y: if c.zoom {
            1.0 + 0.05 * (t * 3.0).sin()
        } else {
            1.0
        },
        ..Camera3::DEFAULT
    });
    r.set_light(&Light {
        dir: Vec3::new(0.4, -1.0, 0.3),
        ..Light::DEFAULT
    });
    let settings = c.bias.map(|normal_bias| ShadowSettings {
        distance: 60.0,
        softness: 160,
        normal_bias,
        ..ShadowSettings::DEFAULT
    });
    r.set_shadows(settings.as_ref());
    let floor = ModelParams::DEFAULT;
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &floor);
    let cast = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    for k in 0..STILL {
        let (x, z) = ((k % 20) as f32 * 4.0 - 38.0, (k / 20) as f32 * 4.0 - 34.0);
        let m = Transform3 {
            position: Vec3::new(x, 0.0, z),
            rotation: Vec3::new(0.0, k as f32 + if c.moving { stepped } else { 0.0 }, 0.0),
            ..Transform3::default()
        }
        .matrix();
        let id = ModelId(0x3160 + k % KINDS);
        r.draw_model_matrix(id, &m, Material::VertexLit, &cast);
    }
    for k in 0..POSED {
        let p = ModelParams {
            anim: Some(AnimRef::new(ClipId::from_name("sway"), t + k as f32 * 0.1)),
            ..cast
        };
        let m = Transform3 {
            position: Vec3::new(k as f32 * 2.0 - 11.0, 0.0, 6.0),
            ..Transform3::default()
        }
        .matrix();
        r.draw_model_matrix(RIG, &m, Material::VertexLit, &p);
    }
    r.end_frame();
}

/// With `limit` for `MemoryPolicy::shadow_casters`, and nothing kept yet.
fn renderer(limit: u64) -> PcRenderer {
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).unwrap();
    r.set_memory_policy(MemoryPolicy {
        shadow_casters: limit,
        ..MemoryPolicy::KEEP
    });
    r.set_internal_size(1920, 1080);
    let up = Vec3::new(0.0, 1.0, 0.0);
    let quad = [(-60.0, -60.0), (-60.0, 60.0), (60.0, 60.0), (60.0, -60.0)]
        .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), up, Color::WHITE));
    r.upload_mesh(FLOOR, bake(&quad, &[0, 1, 2, 0, 2, 3]));
    for k in 0..KINDS {
        // 192 to 832 triangles.
        r.upload_mesh(
            ModelId(0x3160 + k),
            lathe(6 + k as u16 * 2, if k % 2 == 0 { 16 } else { 12 }),
        );
    }
    let rig = chain(20, 41, 32, 1.8, Binding::Two, 20);
    r.upload_mesh(RIG, rig.encode().unwrap());
    r
}

#[test]
#[ignore = "a measurement: run alone, in release"]
fn the_suns_map_by_case() {
    let case = |name, bias| Case {
        name,
        bias,
        moving: false,
        zoom: false,
        every: 1,
        limit: 64 << 20,
    };
    let cases = [
        case("no shadows", None),
        case("map", Some(0.0)),
        case("map, bias 1", Some(1.0)),
        Case {
            moving: true,
            ..case("bias 1, all moving", Some(1.0))
        },
        Case {
            zoom: true,
            ..case("bias 1, zoom", Some(1.0))
        },
        Case {
            moving: true,
            every: 2,
            ..case("bias 1, every two", Some(1.0))
        },
        // Room for a third of the level, and for next to none.
        Case {
            limit: 1 << 20,
            ..case("bias 1, 1 MB", Some(1.0))
        },
        Case {
            limit: 64 << 10,
            ..case("bias 1, 64 KB", Some(1.0))
        },
    ];
    for c in &cases {
        let mut r = renderer(c.limit);
        let (mut held, mut most) = (r.allocations(), 0);
        let mut grown = 0;
        let (mut cpu, mut sent, mut calls) = (Vec::new(), 0u64, 0);
        for n in 0..WARM + FRAMES {
            let start = Instant::now();
            let t0 = thread_us(start);
            frame(&mut r, c, n);
            let us = thread_us(start) - t0;
            // (Nothing waits for the GPU inside the time.)
            let _ = r.read_pixel(0, 0);
            if n < WARM {
                held = r.allocations();
            } else {
                cpu.push(us);
                sent += u64::from(r.frame_times().upload_bytes);
                calls += r.frame_times().draw_calls;
                grown += u32::from(r.allocations() != held);
                held = r.allocations();
                most = most.max(r.video_memory().buffers);
            }
        }
        cpu.sort_by(f64::total_cmp);
        let at = |q: usize| cpu[cpu.len() * q / 100] / 1000.0;
        println!(
            "SUN {:<20} cpu ms p50 {:6.3} p95 {:6.3}  sent {:9.1} KB/frame  scene calls {}  buffers {} KB, grown in {} frames",
            c.name,
            at(50),
            at(95),
            sent as f64 / f64::from(FRAMES) / 1024.0,
            calls / FRAMES,
            most >> 10,
            grown,
        );
    }
}
