//! What a crowd posed by the game costs the main thread, and what it
//! allocates (`--ignored --nocapture`, release): characters of 3 000
//! vertices whose vertices the game writes every frame
//! ([`Renderer::draw_mesh`]), and the same skin by its joints' matrices
//! ([`Renderer::push_joint_pose`]). A file of its own: it counts every
//! allocation of the process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use trino_asset_pipeline::SkinBudget;
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::render3d::{Camera3, Mesh, POSE_JOINTS};
use trino_core::shadow::ShadowCast;
use trino_core::{
    AnimRef, ClipId, Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams,
    Renderer, ShadowSettings, SpriteId, Vec2, Vec3, smooth_normals,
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

/// The same skin, 64 joints and four weights, posed by the game: every
/// vertex moved on the CPU and drawn as a dynamic mesh, against the joints'
/// matrices, with the box worked out and given.
#[test]
#[ignore]
fn skinned_crowd_cost() {
    let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
        eprintln!("skipping: no adapter");
        return;
    };
    r.set_internal_size(480, 270);
    let mut data = chain(64, RINGS + 1, SIDES, 1.8, Binding::Four, 30);
    data.budget = Some(SkinBudget::WIDE);
    let blob = data.encode().unwrap();
    let model = ModelId(1);
    r.upload_mesh(model, blob.clone());
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let index: Vec<_> = (0..mesh.index_count).map(|i| mesh.index(i)).collect();
    eprintln!(
        "{CROWD} characters of {} vertices, {} triangles, {} joints",
        mesh.vertex_count,
        index.len() / 3,
        mesh.joint_count()
    );
    // One pose per character, worked out beforehand: both ways need it.
    let pose = |k: usize, skin: bool| {
        let anim = Some(AnimRef::new(ClipId::from_name("sway"), k as f32 * 0.05));
        let mut m = [Mat34::IDENTITY; POSE_JOINTS];
        let n = if skin {
            mesh.pose(anim, &mut m)
        } else {
            mesh.pose_world(anim, &mut m)
        };
        m[..n].to_vec()
    };
    let skins: Vec<_> = (0..CROWD).map(|k| pose(k, true)).collect();
    let joints: Vec<_> = (0..CROWD).map(|k| pose(k, false)).collect();
    let around = Some((Vec3::new(-2.0, -1.0, -2.0), Vec3::new(2.0, 3.0, 2.0)));
    let mut moved = vec![DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE); mesh.vertex_count];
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
            let end = if shadows { ", shadow" } else { "" };
            let name = format!("CPU skin + draw_mesh, {path}{end}");
            measure(&mut r, &name, shadows, &mut |r| {
                for (k, m) in skins.iter().enumerate() {
                    for (i, v) in moved.iter_mut().enumerate() {
                        let n = mesh.posed_normal(i, m, m.len());
                        *v = DynVertex::new(mesh.posed_position(i, m, m.len()), n, mesh.color(i));
                    }
                    r.draw_mesh(&DynamicMesh::new(&moved, &index), &place(k), &p);
                }
            });
            for (what, bounds) in [("joints", None), ("joints + box", around)] {
                let name = format!("{what}, {path}{end}");
                measure(&mut r, &name, shadows, &mut |r| {
                    for (k, m) in joints.iter().enumerate() {
                        let anim = r.push_joint_pose(model, m, bounds);
                        assert!(anim.is_some());
                        let p = ModelParams { anim, ..p };
                        r.draw_model_matrix(model, &place(k), Material::VertexLit, &p);
                    }
                });
            }
        }
    }
}

/// Still meshes made in the game, sent every frame and kept (ADR 0095): 24
/// walls of 800 vertices, and 24 panes whose texture is half see-through (what
/// a menu of screens with transparent lines draws).
#[test]
#[ignore]
fn still_mesh_cost() {
    let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) else {
        eprintln!("skipping: no adapter");
        return;
    };
    r.set_internal_size(480, 270);
    let glass = SpriteId(77);
    let texel = |k: u32| [200, 220, 255, if k / 16 % 4 == 0 { 90 } else { 200 }];
    let px: Vec<u8> = (0..256).flat_map(texel).collect();
    r.upload_sprite(glass, 16, 16, &px);
    // A sheet of 27 by 27 quads, facing the camera.
    let side = 28;
    let point = |k: usize| {
        let (u, w) = (k % side, k / side);
        let at = |c: usize| c as f32 / (side - 1) as f32;
        DynVertex {
            uv: Vec2::new(at(u) * 4.0, at(w) * 4.0),
            ..DynVertex::new(
                Vec3::new(at(u) - 0.5, at(w), 0.0),
                Vec3::new(0.0, 0.0, -1.0),
                Color::WHITE,
            )
        }
    };
    let v: Vec<_> = (0..side * side).map(point).collect();
    let quads = (0..side - 1).flat_map(|w| (0..side - 1).map(move |u| (w * side + u) as u16));
    let row = side as u16;
    let i: Vec<u16> = quads
        .flat_map(|k| [k, k + row, k + 1, k + 1, k + row, k + row + 1])
        .collect();
    let mesh = DynamicMesh::new(&v, &i);
    eprintln!(
        "24 meshes of {} vertices, {} triangles",
        v.len(),
        i.len() / 3
    );
    for (what, texture) in [("walls", None), ("glass", Some(glass))] {
        for shadows in [false, true] {
            if shadows && texture.is_some() {
                continue;
            }
            for kept in [false, true] {
                let p = ModelParams {
                    texture,
                    shadow: if shadows {
                        ShadowCast::Mesh
                    } else {
                        ShadowCast::None
                    },
                    ..ModelParams::DEFAULT
                };
                let mesh = if texture.is_some() {
                    mesh.textured(glass)
                } else {
                    mesh
                };
                let name = format!(
                    "{what}{}, {}",
                    if shadows { " with shadow" } else { "" },
                    if kept { "kept" } else { "sent" }
                );
                measure(&mut r, &name, shadows, &mut |r| {
                    for k in 0..24 {
                        let mesh = if kept {
                            mesh.kept(k as u64, 1 + texture.is_some() as u64)
                        } else {
                            mesh
                        };
                        r.draw_mesh(&mesh, &place(k), &p);
                    }
                });
                let t = r.frame_times();
                eprintln!(
                    "{:34} {:8} bytes of meshes, {:8} bytes of triangles and the rest a frame",
                    "", t.dynamic_bytes, t.upload_bytes
                );
            }
        }
    }
}
