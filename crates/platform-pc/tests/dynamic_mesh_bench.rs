//! What a crowd posed by the game costs the main thread, and what it
//! allocates (`--ignored --nocapture`, release): characters of 3 000
//! vertices whose vertices the game writes every frame
//! ([`Renderer::draw_mesh`]). A file of its own: it counts every allocation
//! of the process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use trino_core::render3d::Camera3;
use trino_core::shadow::ShadowCast;
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, ModelParams, Renderer, ShadowSettings, Vec2, Vec3,
    smooth_normals,
};
use trino_platform_pc::{PcRenderer, SimProfile};

struct Counting;
static CALLS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size() as u64, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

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

const RINGS: usize = 59;
const SIDES: usize = 50;
const CROWD: usize = 20;
const FRAMES: usize = 120;

/// A tube of 60 rings of 50 vertices: 3 000 vertices, 5 900 triangles.
fn tube() -> (Vec<DynVertex>, Vec<u16>) {
    let mut v = Vec::new();
    for r in 0..=RINGS {
        for s in 0..SIDES {
            let a = s as f32 / SIDES as f32 * std::f32::consts::TAU;
            let y = r as f32 / RINGS as f32 * 1.8;
            v.push(DynVertex {
                uv: Vec2::ZERO,
                ..DynVertex::new(
                    Vec3::new(a.cos() * 0.25, y, a.sin() * 0.25),
                    Vec3::ZERO,
                    Color::rgb(200, 150 + (r % 8) as u8 * 8, 120),
                )
            });
        }
    }
    let mut i = Vec::new();
    for r in 0..RINGS {
        for s in 0..SIDES {
            let k = |r: usize, s: usize| (r * SIDES + s % SIDES) as u16;
            let (a, b, c, d) = (k(r, s), k(r, s + 1), k(r + 1, s), k(r + 1, s + 1));
            i.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    smooth_normals(&mut v, &i);
    (v, i)
}

fn place(k: usize) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    m.m[0][3] = (k % 5) as f32 * 1.2 - 2.4;
    m.m[2][3] = (k / 5) as f32 * 1.2;
    m
}

/// Runs `draws` for a while in a lit frame and prints the median frame's
/// thread time in them, in the rest of the frame, and what it allocated.
fn measure(r: &mut PcRenderer, name: &str, shadows: bool, draws: &mut dyn FnMut(&mut PcRenderer)) {
    let start = Instant::now();
    let (mut inside, mut rest) = (Vec::new(), Vec::new());
    let mut heap = (0, 0);
    for f in 0..FRAMES + 20 {
        let t0 = thread_us(start);
        let a0 = (CALLS.load(Relaxed), BYTES.load(Relaxed));
        r.begin_frame(Color::rgb(40, 60, 90));
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 2.5, -6.0),
            target: Vec3::new(0.0, 0.9, 1.5),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        });
        if shadows {
            r.set_shadows(Some(&ShadowSettings::DEFAULT));
        }
        let t1 = thread_us(start);
        draws(r);
        let t2 = thread_us(start);
        r.end_frame();
        let t3 = thread_us(start);
        if f >= 20 {
            inside.push(t2 - t1);
            rest.push(t1 - t0 + t3 - t2);
            heap.0 += CALLS.load(Relaxed) - a0.0;
            heap.1 += BYTES.load(Relaxed) - a0.1;
        }
        // Outside the measure: the GPU catches up.
        r.read_offscreen();
    }
    let mid = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2] / 1e3
    };
    let (a, b) = (mid(&mut inside), mid(&mut rest));
    eprintln!(
        "{name:<34} draws {a:6.2} ms, rest of the frame {b:5.2} ms, {:5} allocations, {:7.1} KB",
        heap.0 / FRAMES as u64,
        heap.1 as f64 / FRAMES as f64 / 1024.0
    );
}

#[test]
#[ignore]
fn crowd_cost() {
    let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
        eprintln!("skipping: no adapter");
        return;
    };
    r.set_internal_size(480, 270);
    let (v, i) = tube();
    eprintln!(
        "{CROWD} characters of {} vertices, {} triangles",
        v.len(),
        i.len() / 3
    );
    for gpu in [true, false] {
        r.set_hw_tnl(gpu);
        let path = if gpu { "GPU" } else { "CPU" };
        for shadows in [false, true] {
            let shadow = if shadows {
                ShadowCast::Mesh
            } else {
                ShadowCast::None
            };
            let p = ModelParams {
                shadow,
                ..ModelParams::DEFAULT
            };
            let name = format!("draw_mesh, {path}{}", if shadows { ", shadow" } else { "" });
            measure(&mut r, &name, shadows, &mut |r| {
                for k in 0..CROWD {
                    r.draw_mesh(&DynamicMesh::new(&v, &i), &place(k), &p);
                }
            });
        }
    }
}
