//! Meshes made while a game runs and kept on the GPU
//! ([`DynamicMesh::kept`], ADR 0095) on the PC renderer: byte for byte the
//! picture of the same mesh sent every frame, on both T&L paths, under every
//! surface and shadow; sent once, and read once (the later frames are handed
//! other vertices under the old version); a new version shows at once; what
//! drops the GPU's copy (memory refused, a lost device) only has it sent
//! again. GPU-gated like the goldens.

use trino_core::lit::LinearLight;
use trino_core::quality::{QualitySettings, ShadowSetting};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Fog};
use trino_core::shadow::{ShadowCast, ShadowPlane, ShadowSettings};
use trino_core::water::Water;
use trino_core::{
    Blend, Color, DrawFlags, DynVertex, DynamicMesh, LightShadow, LocalLight, Mat34, ModelParams,
    Renderer, Shading, SpriteId, Transform3, Vec2, Vec3, smooth_normals,
};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PcRenderer, SimProfile};

const CHECKER: SpriteId = SpriteId(21);
/// Whole or empty texels.
const HOLES: SpriteId = SpriteId(22);
/// Half see-through ones.
const PANE: SpriteId = SpriteId(23);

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
            textures(&mut r);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn textures(r: &mut PcRenderer) {
    for (id, off) in [
        (CHECKER, [60, 60, 70, 255]),
        (HOLES, [60, 60, 70, 0]),
        (PANE, [60, 60, 70, 110]),
    ] {
        let texel = |k: u32| {
            if (k % 16 / 4 + k / 16 / 4).is_multiple_of(2) {
                [250, 250, 250, 255]
            } else {
                off
            }
        };
        let px: Vec<u8> = (0..256).flat_map(texel).collect();
        r.upload_sprite(id, 16, 16, &px);
    }
}

type Vertices = (Vec<DynVertex>, Vec<u16>);

/// A rippled sheet of `n` × `n` quads, 1.4 m a side.
fn sheet(n: usize, phase: f32, color: Color) -> Vertices {
    let mut v = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            let (u, w) = (x as f32 / n as f32, z as f32 / n as f32);
            let y = 0.2 * ((u * 6.0 + phase).sin() * (w * 4.0 - phase).cos());
            let at = Vec3::new((u - 0.5) * 1.4, y, (w - 0.5) * 1.4);
            v.push(DynVertex {
                uv: Vec2::new(u * 2.0, w * 2.0),
                ..DynVertex::new(at, Vec3::ZERO, color)
            });
        }
    }
    let row = (n + 1) as u16;
    let quad = |k: u16| [k, k + row, k + 1, k + 1, k + row, k + row + 1];
    let i: Vec<u16> = (0..n as u16)
        .flat_map(|z| (0..n as u16).map(move |x| z * row + x))
        .flat_map(quad)
        .collect();
    smooth_normals(&mut v, &i);
    (v, i)
}

fn at(x: f32, y: f32, z: f32, scale: Vec3) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, y, z),
        rotation: Vec3::new(0.0, 0.3, 0.0),
        scale,
    }
    .matrix()
}

/// Every surface a mesh is drawn with: where, how, and under which cutoff.
/// All cast shadows.
fn draws() -> Vec<(Mat34, ModelParams, Option<f32>)> {
    let p = ModelParams {
        shadow: ShadowCast::Mesh,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let textured = |t| ModelParams {
        texture: Some(t),
        ..p
    };
    let one = Vec3::new(1.0, 1.0, 1.0);
    let surfaces = [
        (p, None, one),
        (ModelParams { gloss: 160, ..p }, None, one),
        (
            ModelParams {
                shading: Shading::Flat,
                double_sided: false,
                ..p
            },
            None,
            one,
        ),
        (
            ModelParams {
                flags: DrawFlags::DECAL,
                ..p
            },
            None,
            one,
        ),
        (
            ModelParams {
                tint: Color::rgba(255, 220, 220, 140),
                ..p
            },
            None,
            one,
        ),
        (
            ModelParams {
                blend: Blend::Add,
                ..p
            },
            None,
            one,
        ),
        (textured(CHECKER), None, one),
        (textured(HOLES), None, one),
        (textured(PANE), Some(0.7), one),
        (textured(PANE), None, one),
        // Stretched, and mirrored: other normals, another winding.
        (p, None, Vec3::new(1.3, 2.5, 0.6)),
        (
            ModelParams {
                double_sided: false,
                ..p
            },
            None,
            Vec3::new(-1.0, 1.0, 1.0),
        ),
        (
            ModelParams {
                shading: Shading::Flat,
                double_sided: false,
                ..p
            },
            None,
            Vec3::new(1.0, 1.0, -1.2),
        ),
        (
            ModelParams {
                water: Some(Water {
                    wave_amplitude: 0.06,
                    ..Water::DEFAULT
                }),
                shadow: ShadowCast::None,
                ..p
            },
            None,
            one,
        ),
        // One side only, wound as it comes: the mirrored one's opposite.
        (
            ModelParams {
                double_sided: false,
                ..p
            },
            None,
            one,
        ),
    ];
    let place = |k: usize| ((k % 5) as f32 * 1.7 - 3.4, (k / 5) as f32 * 1.9 - 1.6);
    (surfaces.into_iter().enumerate())
        .map(|(k, (p, cutoff, scale))| {
            let (x, z) = place(k);
            (at(x, 0.6 + 0.05 * k as f32, z, scale), p, cutoff)
        })
        .collect()
}

/// How a frame is lit and what it is drawn through.
#[derive(Clone, Copy, Debug)]
struct Look {
    linear: bool,
    lamp: bool,
    fog: bool,
    planar: bool,
    msaa: bool,
}

const PLAIN: Look = Look {
    linear: false,
    lamp: false,
    fog: false,
    planar: false,
    msaa: false,
};

fn looks() -> [Look; 5] {
    [
        PLAIN,
        Look { fog: true, ..PLAIN },
        Look {
            planar: true,
            ..PLAIN
        },
        Look {
            linear: true,
            lamp: true,
            ..PLAIN
        },
        Look {
            msaa: true,
            lamp: true,
            ..PLAIN
        },
    ]
}

fn dress(r: &mut PcRenderer, look: Look) {
    r.apply_quality(&QualitySettings {
        shadows: if look.planar {
            ShadowSetting::Off
        } else {
            ShadowSetting::High
        },
        ..QualitySettings::HIGH
    });
    r.set_msaa(look.msaa);
    r.set_internal_size(480, 270);
}

/// One frame: `draw` puts its meshes over a floor.
fn frame(r: &mut PcRenderer, look: Look, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(Color::rgb(40, 60, 90));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 5.0, -7.0),
        target: Vec3::new(0.0, 0.2, 0.2),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    let mut light = DEFAULT_LIGHT;
    if look.fog {
        light.fog = Fog {
            color: Color::rgb(140, 160, 190),
            near: 5.0,
            far: 16.0,
        };
    }
    r.set_light(&light);
    r.set_water(1.5, &[]);
    r.set_shadows(Some(&ShadowSettings::DEFAULT));
    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    if look.linear {
        r.set_linear_light(Some(&LinearLight::from_light(&light)));
    }
    if look.lamp {
        let at = Vec3::new(0.5, 3.0, 0.0);
        let lamp = LocalLight::point(at, Color::rgb(255, 200, 120), 9.0);
        r.set_local_lights(&[lamp]);
        r.set_light_shadows(&[LightShadow::of(&lamp)]);
    }
    let up = Vec3::new(0.0, 1.0, 0.0);
    let floor = [(-6.0, -5.0), (6.0, -5.0), (6.0, 7.0), (-6.0, 7.0)]
        .map(|(x, z)| DynVertex::new(Vec3::new(x, 0.0, z), up, Color::rgb(120, 150, 90)));
    let floor = DynamicMesh::new(&floor, &[0, 2, 1, 0, 3, 2]);
    r.draw_mesh(&floor, &Mat34::IDENTITY, &ModelParams::DEFAULT);
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

/// The bytes of the floor, which is not kept.
const FLOOR: u32 = 4 * 56 + 6 * 2;

/// The meshes of [`draws`], one each, in `version` or not kept.
fn all(r: &mut PcRenderer, meshes: &[Vertices], version: Option<u64>) {
    for (k, ((m, p, cutoff), (v, i))) in draws().iter().zip(meshes).enumerate() {
        let mesh = DynamicMesh {
            uvs: true,
            ..DynamicMesh::new(v, i)
        };
        let mesh = version.map_or(mesh, |n| mesh.kept(k as u64, n));
        r.set_alpha_cutoff(*cutoff);
        r.draw_mesh(&mesh, m, p);
    }
    r.set_alpha_cutoff(None);
}

fn meshes(phase: f32) -> Vec<Vertices> {
    let color = |k: usize| Color::rgb(250 - 9 * k as u8, 90 + 11 * k as u8, 120);
    (0..draws().len())
        .map(|k| sheet(6 + k % 3, phase + k as f32, color(k)))
        .collect()
}

/// As many vertices and indices, and nothing in them that can be drawn.
fn rubbish(meshes: &[Vertices]) -> Vec<Vertices> {
    let nan = DynVertex::new(Vec3::new(f32::NAN, 0.0, 0.0), Vec3::ZERO, Color::BLACK);
    (meshes.iter())
        .map(|(v, i)| (vec![nan; v.len()], vec![u16::MAX; i.len()]))
        .collect()
}

fn same(a: &[u8], b: &[u8], what: &str) {
    let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    let (differ, worst) = (off.clone().filter(|d| *d > 0).count(), off.max().unwrap());
    assert_eq!(differ, 0, "{what}: bytes differ, by up to {worst}/255");
}

/// A mesh at rest is sent, and read, once: every later frame hands over
/// rubbish under the old version, sends no byte, and is the picture of the
/// meshes sent whole each frame. A new version is that frame's picture.
#[test]
fn a_mesh_at_rest_is_sent_once_and_looks_the_same() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (first, second) = (meshes(0.0), meshes(2.0));
    let mut version = 0;
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        for look in looks() {
            dress(&mut r, look);
            let name = format!("gpu {gpu_path}, {look:?}");
            for made in [&first, &second] {
                version += 1;
                let want = frame(&mut r, look, |r| all(r, made, None));
                let sent = r.frame_times().dynamic_bytes;
                assert_eq!(sent > FLOOR, gpu_path, "{name}");
                assert_eq!(r.stats().dynamic_rejected, 0, "{name}");
                let new = frame(&mut r, look, |r| all(r, made, Some(version)));
                assert_eq!(
                    r.frame_times().dynamic_bytes,
                    sent,
                    "{name}: its first frame"
                );
                same(&want, &new, &format!("{name}, sent"));
                let empty = rubbish(made);
                let buffers = r.mesh_buffers_created();
                for _ in 0..3 {
                    let kept = frame(&mut r, look, |r| all(r, &empty, Some(version)));
                    let sent = r.frame_times().dynamic_bytes;
                    assert_eq!(sent, if gpu_path { FLOOR } else { 0 }, "{name}: sent again");
                    assert_eq!(r.stats().dynamic_rejected, 0, "{name}");
                    assert_eq!(r.stats().dynamic_meshes as usize, 1 + made.len(), "{name}");
                    same(&want, &kept, &format!("{name}, kept"));
                }
                assert_eq!(r.mesh_buffers_created(), buffers, "{name}");
            }
        }
    }
}

/// One id many times in a frame: moved, mirrored, flat, each as the mesh sent
/// for that draw alone; and in two versions, where the GPU's copy can only be
/// one of them.
#[test]
fn one_mesh_is_drawn_many_ways_in_a_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let made = [sheet(8, 0.0, Color::WHITE), sheet(8, 2.0, Color::WHITE)];
    let ways = |r: &mut PcRenderer, id: Option<u64>, moved: f32| {
        for (k, (m, p, cutoff)) in draws().iter().enumerate() {
            let which = usize::from(k % 4 == 1);
            let mesh = DynamicMesh {
                uvs: true,
                ..DynamicMesh::new(&made[which].0, &made[which].1)
            };
            let mesh = id.map_or(mesh, |id| mesh.kept(id, 7 + which as u64));
            r.set_alpha_cutoff(*cutoff);
            r.draw_mesh(
                &mesh,
                &at(moved, 0.0, 0.0, Vec3::new(1.0, 1.0, 1.0)).mul(m),
                p,
            );
        }
        r.set_alpha_cutoff(None);
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        dress(&mut r, PLAIN);
        for step in 0..4 {
            let x = step as f32 * 0.1;
            let want = frame(&mut r, PLAIN, |r| ways(r, None, x));
            let got = frame(&mut r, PLAIN, |r| ways(r, Some(1), x));
            same(&want, &got, &format!("gpu {gpu_path}, step {step}"));
        }
        assert_eq!(r.kept_meshes(), 1);
    }
}

/// A mesh with vertices of another count, or other UVs, is another mesh
/// whatever its version says; a broken one is refused, and the old one with it.
#[test]
fn a_mesh_of_another_size_is_new_under_an_old_version() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let p = ModelParams::DEFAULT;
    let m = at(0.0, 1.0, 0.0, Vec3::new(2.0, 2.0, 2.0));
    for n in [4, 9, 5] {
        let (v, i) = sheet(n, n as f32, Color::WHITE);
        let mesh = DynamicMesh::new(&v, &i);
        let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&mesh, &m, &p));
        let got = frame(&mut r, PLAIN, |r| r.draw_mesh(&mesh.kept(3, 1), &m, &p));
        same(&want, &got, &format!("{n} quads a side"));
        let textured = mesh.textured(CHECKER);
        let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&textured, &m, &p));
        let got = frame(&mut r, PLAIN, |r| r.draw_mesh(&textured.kept(3, 1), &m, &p));
        same(&want, &got, &format!("{n} quads a side, textured"));
    }
    let (v, i) = &rubbish(&[sheet(5, 0.0, Color::WHITE)])[0];
    frame(&mut r, PLAIN, |r| {
        r.draw_mesh(&DynamicMesh::new(v, i).kept(3, 2), &m, &p)
    });
    assert_eq!(r.stats().dynamic_rejected, 1);
}

/// What the GPU holds of them is in the video memory's count; whatever takes
/// it away has the next draw send it again, the same picture.
#[test]
fn a_kept_mesh_comes_back_and_is_counted() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    // What the Web's host asks for: meshes the GPU has leave the CPU.
    r.set_memory_policy(MemoryPolicy {
        release_meshes: Some(1),
        ..MemoryPolicy::SAVE
    });
    let made = meshes(0.0);
    let look = looks()[3];
    dress(&mut r, look);
    let want = frame(&mut r, look, |r| all(r, &made, None));
    let sent = r.frame_times().dynamic_bytes;
    let before = r.video_memory().meshes;
    let same_again = |r: &mut PcRenderer, what: &str| {
        let got = frame(r, look, |r| all(r, &made, Some(1)));
        same(&want, &got, what);
        let first = r.frame_times().dynamic_bytes;
        for _ in 0..6 {
            r.memory_asked();
            r.memory_is_fine();
            let got = frame(r, look, |r| all(r, &made, Some(1)));
            same(&want, &got, what);
            assert_eq!(r.frame_times().dynamic_bytes, FLOOR, "{what}");
        }
        assert!(r.take_wanted_meshes().is_empty(), "{what}");
        first
    };
    assert_eq!(same_again(&mut r, "kept"), sent);
    let held = r.video_memory().meshes - before;
    assert_eq!(held, u64::from(sent - FLOOR), "counted, as big as it is");

    r.forget_gpu_meshes();
    assert_eq!(same_again(&mut r, "after a refusal"), sent);

    let Some(mut next) = headless() else {
        return;
    };
    next.take_over(r);
    textures(&mut next);
    assert_eq!(next.kept_meshes(), 0);
    assert_eq!(next.mesh_copies(), 0, "no copy without an owner");
    // (Taking over applies the quality, and so its own antialiasing.)
    dress(&mut next, look);
    assert_eq!(same_again(&mut next, "in another renderer"), sent);
}

/// An empty mesh lets go of its id once the frame is drawn, and so does not
/// being drawn for a long while.
#[test]
fn a_kept_mesh_is_let_go_of() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    r.set_internal_size(32, 18);
    let (v, i) = sheet(8, 0.0, Color::WHITE);
    let mesh = DynamicMesh::new(&v, &i);
    let m = at(0.0, 1.0, 0.0, Vec3::new(2.0, 2.0, 2.0));
    let p = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    frame(&mut r, PLAIN, |_| ());
    let bare = (r.resident_mesh_bytes(), r.mesh_copies());
    let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&mesh.kept(1, 1), &m, &p));
    assert!(r.resident_mesh_bytes() > bare.0 && r.mesh_copies() > bare.1);
    let last = frame(&mut r, PLAIN, |r| {
        r.draw_mesh(&mesh.kept(1, 1), &m, &p);
        r.draw_mesh(&DynamicMesh::new(&[], &[]).kept(1, 0), &m, &p);
    });
    same(&want, &last, "the frame it is let go of in");
    assert_eq!(r.kept_meshes(), 0);
    assert_eq!((r.resident_mesh_bytes(), r.mesh_copies()), bare);
    // Its key is free for another.
    let other = sheet(3, 1.0, Color::rgb(200, 30, 30));
    let other = DynamicMesh::new(&other.0, &other.1);
    let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&other, &m, &p));
    // (The slot of the mesh sent whole keeps its buffers.)
    let bare = (r.resident_mesh_bytes(), r.mesh_copies());
    let got = frame(&mut r, PLAIN, |r| r.draw_mesh(&other.kept(2, 1), &m, &p));
    same(&want, &got, "another in its place");
    for _ in 0..500 {
        frame(&mut r, PLAIN, |_| ());
    }
    assert_eq!(r.kept_meshes(), 1, "a while is not long");
    for _ in 0..200 {
        frame(&mut r, PLAIN, |_| ());
    }
    assert_eq!(r.kept_meshes(), 0);
    assert_eq!((r.resident_mesh_bytes(), r.mesh_copies()), bare);
}

/// Kept or not, a mesh is one of the frame's limit.
#[test]
fn kept_meshes_count_toward_the_limit() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    r.set_dynamic_mesh_limit(3);
    let (v, i) = sheet(3, 0.0, Color::WHITE);
    let mesh = DynamicMesh::new(&v, &i);
    for _ in 0..2 {
        frame(&mut r, PLAIN, |r| {
            for k in 0..3 {
                r.draw_mesh(&mesh.kept(k, 1), &Mat34::IDENTITY, &ModelParams::DEFAULT);
            }
        });
        let s = r.stats();
        assert_eq!((s.dynamic_meshes, s.dynamic_rejected), (3, 1));
    }
}
