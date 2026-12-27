//! Meshes made while a game runs and kept on the GPU
//! ([`DynamicMesh::kept`], ADR 0095) on the PC renderer: byte for byte the
//! picture of the same mesh sent every frame, on both T&L paths, under every
//! surface and shadow; sent once, and read once (the later frames are handed
//! other vertices under the old version); a new version shows at once; what
//! drops the GPU's copy (memory refused, a lost device) only has it sent
//! again. GPU-gated like the goldens.

use trino_core::lit::LinearLight;
use trino_core::quality::{QualitySettings, ShadowSetting};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Fog, PcGpuReject};
use trino_core::shadow::{ShadowCast, ShadowPlane, ShadowSettings};
use trino_core::water::Water;
use trino_core::{
    Blend, Color, DrawFlags, DynVertex, DynamicMesh, LightShadow, LocalLight, Mat34, ModelParams,
    RenderTarget, Renderer, Shading, SpriteId, Transform3, Vec2, Vec3, smooth_normals,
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
/// whatever its version says; a broken one under a new version is refused.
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

    // Refused: no more than half comes back, whatever the policy says, and the
    // rest is sent with each draw. A second refusal cuts no further.
    let half = r.kept_mesh_bytes() / 2;
    r.set_memory_policy(MemoryPolicy {
        kept_meshes: 2 * half,
        ..MemoryPolicy::SAVE
    });
    r.forget_gpu_meshes();
    for (what, policy) in [
        ("after a refusal", MemoryPolicy::SAVE),
        ("after a second one", MemoryPolicy::KEEP),
    ] {
        r.set_memory_policy(policy);
        for _ in 0..3 {
            let got = frame(&mut r, look, |r| all(r, &made, Some(1)));
            same(&want, &got, what);
        }
        assert!(r.frame_times().dynamic_bytes > FLOOR, "{what}");
        let now = r.kept_mesh_bytes();
        assert!(now <= half && now > half / 2, "{what}: {now} of {half}");
        r.forget_gpu_meshes();
    }

    let Some(mut next) = headless() else {
        return;
    };
    next.take_over(r);
    textures(&mut next);
    assert_eq!(next.kept_meshes(), 0);
    assert_eq!(next.mesh_copies(), 0, "no copy without an owner");
    assert_eq!(same_again(&mut next, "in another renderer"), sent);

    // Little is held when the GPU refuses: all of it may come back.
    assert!(next.kept_mesh_bytes() < MemoryPolicy::SAVE.kept_meshes / 32);
    next.forget_gpu_meshes();
    assert_eq!(same_again(&mut next, "refused with little held"), sent);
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

/// Let go of and named again in one frame, as a level that starts over does:
/// the new mesh shows, in that frame and after it, though its version and its
/// sizes are the old one's.
#[test]
fn an_id_let_go_of_is_free_in_the_same_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let old = sheet(8, 0.0, Color::rgb(220, 60, 60));
    let new = sheet(8, 2.0, Color::rgb(60, 220, 60));
    let mesh = |of: &'static Vertices| DynamicMesh::new(&of.0, &of.1);
    let (old, new) = (Box::leak(Box::new(old)), Box::leak(Box::new(new)));
    let (old, new) = (mesh(old), mesh(new));
    let m = at(0.0, 1.0, 0.0, Vec3::new(2.0, 2.0, 2.0));
    let p = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    let let_go = DynamicMesh::new(&[], &[]).kept(1, 0);
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        dress(&mut r, PLAIN);
        let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&new, &m, &p));
        // (The old one drawn before it in that frame too, out of the picture.)
        let away = at(0.0, 1.0, -60.0, Vec3::new(2.0, 2.0, 2.0));
        for drawn_too in [false, true] {
            let name = format!("gpu {gpu_path}, drawn too: {drawn_too}");
            for _ in 0..2 {
                frame(&mut r, PLAIN, |r| r.draw_mesh(&old.kept(1, 1), &m, &p));
            }
            let got = frame(&mut r, PLAIN, |r| {
                if drawn_too {
                    r.draw_mesh(&old.kept(1, 1), &away, &p);
                }
                r.draw_mesh(&let_go, &m, &p);
                r.draw_mesh(&new.kept(1, 1), &m, &p);
            });
            same(&want, &got, &format!("{name}, its frame"));
            for _ in 0..2 {
                let got = frame(&mut r, PLAIN, |r| r.draw_mesh(&new.kept(1, 1), &m, &p));
                same(&want, &got, &format!("{name}, after it"));
            }
            assert_eq!(r.kept_meshes(), 1, "{name}");
            frame(&mut r, PLAIN, |r| r.draw_mesh(&let_go, &m, &p));
            assert_eq!(r.kept_meshes(), 0, "{name}");
        }
    }
}

/// The first draw that needs something the mesh has not left yet (its
/// triangles wound the other way, a normal per corner, its vertices on the
/// CPU) comes in a later frame than the mesh: it is sent then, once.
#[test]
fn a_later_frame_draws_it_another_way() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (v, i) = sheet(8, 0.0, Color::WHITE);
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    let ways = draws();
    for look in [looks()[0], looks()[2], looks()[3]] {
        dress(&mut r, look);
        for (k, (m, p, cutoff)) in ways.iter().enumerate() {
            for back in [false, true] {
                let draw = |r: &mut PcRenderer, mesh: &DynamicMesh<'_>| {
                    r.set_alpha_cutoff(*cutoff);
                    r.set_back_faces(back);
                    r.draw_mesh(mesh, m, p);
                    r.set_back_faces(false);
                    r.set_alpha_cutoff(None);
                };
                let name = format!("{look:?}, way {k}, back {back}");
                let id = 100 + k as u64 * 2 + u64::from(back);
                let kept = mesh.kept(id, 1);
                let want = frame(&mut r, look, |r| draw(r, &mesh));
                // It arrives as the plainest of draws, without a shadow.
                frame(&mut r, look, |r| {
                    r.draw_mesh(&kept, &ways[0].0, &ModelParams::DEFAULT)
                });
                let got = frame(&mut r, look, |r| draw(r, &kept));
                same(&want, &got, &format!("{name}, the first time"));
                let got = frame(&mut r, look, |r| draw(r, &kept));
                same(&want, &got, &format!("{name}, the second"));
                let sent = r.frame_times().dynamic_bytes;
                assert!(sent <= FLOOR, "{name}: {sent} bytes the second time");
                frame(&mut r, look, |r| {
                    r.draw_mesh(&DynamicMesh::new(&[], &[]).kept(id, 0), m, p)
                });
            }
        }
    }
    assert_eq!(r.kept_meshes(), 0);
}

/// A mesh that can't be drawn, under a version the renderer knows: where
/// nothing has to be read the old one is drawn, and wherever something has
/// (no stream any more, another kind of stream, a shadow, the CPU path) the
/// draw is refused, as a mesh that isn't kept would be.
#[test]
fn a_broken_mesh_under_a_known_version_is_refused() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let made = sheet(8, 0.0, Color::WHITE);
    let broken = &rubbish(std::slice::from_ref(&made))[0];
    // (Only an index is wrong here: the vertices are the good ones.)
    let index = (made.0.clone(), vec![u16::MAX; made.1.len()]);
    let one = Vec3::new(1.0, 1.0, 1.0);
    let (plain, mirrored) = (
        at(0.0, 1.0, 0.0, one),
        at(0.0, 1.0, 0.0, Vec3::new(-1.0, 1.0, 1.0)),
    );
    let p = ModelParams::DEFAULT;
    let flat = ModelParams {
        shading: Shading::Flat,
        ..p
    };
    let decal = ModelParams {
        flags: DrawFlags::DECAL,
        ..p
    };
    let casts = ModelParams {
        shadow: ShadowCast::Mesh,
        ..p
    };
    let pane = ModelParams {
        texture: Some(PANE),
        ..p
    };
    // How the later draw differs, whether the GPU was refused memory between,
    // and whether the CPU path draws.
    let cases = [
        ("no stream any more", plain, p, true, true),
        ("no stream, flat", plain, flat, true, true),
        ("flat", plain, flat, false, true),
        ("a decal", plain, decal, false, true),
        ("mirrored", mirrored, p, false, true),
        ("a shadow", plain, casts, false, true),
        ("a texture that blends", plain, pane, false, true),
        ("the CPU path", plain, p, false, false),
    ];
    // The first refusal cuts the room of kept meshes to half of what is held:
    // it comes with plenty held, so that each case's mesh still has its stream.
    let big = sheet(100, 0.0, Color::WHITE);
    let big = DynamicMesh::new(&big.0, &big.1);
    frame(&mut r, PLAIN, |r| {
        r.draw_mesh(&big.kept(u64::MAX, 1), &plain, &p)
    });
    r.forget_gpu_meshes();
    frame(&mut r, PLAIN, |r| {
        r.draw_mesh(&DynamicMesh::new(&[], &[]).kept(u64::MAX, 0), &plain, &p)
    });
    let mut id = 0;
    for look in [looks()[0], looks()[2]] {
        dress(&mut r, look);
        for (what, m, p, forget, gpu_path) in cases {
            for (v, i) in [broken, &index] {
                id += 1;
                let good = DynamicMesh {
                    uvs: true,
                    ..DynamicMesh::new(&made.0, &made.1)
                };
                let bad = DynamicMesh {
                    uvs: true,
                    ..DynamicMesh::new(v, i)
                };
                r.set_hw_tnl(true);
                frame(&mut r, look, |r| {
                    r.draw_mesh(&good.kept(id, 1), &plain, &ModelParams::DEFAULT)
                });
                if forget {
                    r.forget_gpu_meshes();
                }
                r.set_hw_tnl(gpu_path);
                let none = frame(&mut r, look, |_| ());
                let got = frame(&mut r, look, |r| r.draw_mesh(&bad.kept(id, 1), &m, &p));
                let s = r.stats();
                let counts = (s.dynamic_meshes, s.dynamic_rejected);
                assert_eq!(counts, (1, 1), "{what}, {look:?}");
                same(&none, &got, what);
                // The good one comes back under the same version.
                let want = frame(&mut r, look, |r| r.draw_mesh(&good, &m, &p));
                let got = frame(&mut r, look, |r| r.draw_mesh(&good.kept(id, 1), &m, &p));
                same(&want, &got, &format!("{what}, good again"));
            }
        }
    }
}

/// Past the policy's bytes a mesh is drawn as one that isn't kept, sent every
/// frame, whatever is short of room: its stream, another kind of it, its
/// vertices for a shadow or the CPU path. What is held never passes the limit,
/// and there is room again when others go.
#[test]
fn what_is_held_stays_under_the_limit_of_bytes() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let made = meshes(0.0);
    for gpu_path in [true, false] {
        for look in [looks()[0], looks()[3]] {
            let mut last = u64::MAX;
            r.set_hw_tnl(gpu_path);
            dress(&mut r, look);
            let want = frame(&mut r, look, |r| all(r, &made, None));
            for limit in [0, 9_000, 40_000, 90_000, 1 << 20] {
                let name = format!("gpu {gpu_path}, {look:?}, {limit} bytes");
                r.set_memory_policy(MemoryPolicy {
                    kept_meshes: limit,
                    ..MemoryPolicy::KEEP
                });
                for _ in 0..3 {
                    let got = frame(&mut r, look, |r| all(r, &made, Some(1)));
                    same(&want, &got, &name);
                    assert!(r.kept_mesh_bytes() <= limit, "{name}");
                    let s = r.stats();
                    let counts = (s.dynamic_meshes as usize, s.dynamic_rejected);
                    assert_eq!(counts, (1 + made.len(), 0), "{name}");
                }
                // The more room, the less is sent; with enough, nothing.
                let sent = u64::from(r.frame_times().dynamic_bytes);
                assert!(sent <= last, "{name}: {sent} bytes after {last}");
                last = sent;
                if limit == 0 {
                    assert_eq!(r.kept_mesh_bytes(), 0);
                    assert_eq!(sent > u64::from(FLOOR), gpu_path, "{name}");
                } else if limit > 90_000 {
                    assert!(sent <= u64::from(FLOOR), "{name}: {sent}");
                    assert!(r.kept_mesh_bytes() > 40_000, "{name}");
                } else {
                    assert!(r.kept_mesh_bytes() > 0, "{name}");
                }
            }
            for k in 0..made.len() as u64 {
                frame(&mut r, look, |r| {
                    let gone = DynamicMesh::new(&[], &[]).kept(k, 0);
                    r.draw_mesh(&gone, &Mat34::IDENTITY, &ModelParams::DEFAULT);
                });
            }
            assert_eq!((r.kept_meshes(), r.kept_mesh_bytes()), (0, 0));
        }
    }
}

/// A picture drawn into a texture has its kept meshes too, the same ones as
/// the screen's.
#[test]
fn a_render_target_draws_them() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let made = meshes(0.0);
    let target = RenderTarget::new("targets/kept", 160, 90);
    let both = |r: &mut PcRenderer, version: Option<u64>| {
        r.begin_frame(Color::BLACK);
        let camera = Camera3 {
            eye: Vec3::new(0.0, 5.0, -7.0),
            target: Vec3::new(0.0, 0.2, 0.2),
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        };
        assert!(r.begin_target(&target, Color::rgb(20, 30, 60)));
        r.set_camera(&camera);
        r.set_light(&DEFAULT_LIGHT);
        all(r, &made, version);
        r.end_target();
        r.set_camera(&camera);
        all(r, &made, version);
        r.end_frame();
        let inside = r.read_target(&target).expect("the target was drawn");
        (inside, r.read_offscreen(), r.frame_times().dynamic_bytes)
    };
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        dress(&mut r, PLAIN);
        let want = both(&mut r, None);
        for step in 0..3 {
            let got = both(&mut r, Some(1));
            same(&want.0, &got.0, &format!("target, gpu {gpu_path}, {step}"));
            same(&want.1, &got.1, &format!("screen, gpu {gpu_path}, {step}"));
            assert!(step == 0 || got.2 == 0, "{} bytes again", got.2);
        }
    }
}

/// Strict mode reads what nothing else does, and says once that a mesh changed
/// under its version; the picture is the same as without it.
#[test]
fn strict_mode_tells_of_other_data_under_an_old_version() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (old, new) = (sheet(8, 0.0, Color::WHITE), sheet(8, 2.0, Color::WHITE));
    let m = at(0.0, 1.0, 0.0, Vec3::new(2.0, 2.0, 2.0));
    let p = ModelParams::DEFAULT;
    let show = |r: &mut PcRenderer, (v, i): &Vertices, version| {
        frame(r, PLAIN, |r| {
            r.draw_mesh(&DynamicMesh::new(v, i).kept(1, version), &m, &p)
        })
    };
    for strict in [false, true] {
        r.set_strict(strict);
        let before = r.kept_meshes_changed();
        let version = 1 + 10 * u64::from(strict);
        let want = show(&mut r, &old, version);
        show(&mut r, &old, version);
        assert_eq!(r.kept_meshes_changed(), before);
        for _ in 0..3 {
            let got = show(&mut r, &new, version);
            same(&want, &got, "the old mesh");
            assert_eq!(r.kept_meshes_changed(), before + u32::from(strict));
        }
        show(&mut r, &new, version + 1);
        show(&mut r, &new, version + 1);
        assert_eq!(r.kept_meshes_changed(), before + u32::from(strict));
    }
}

/// Flat panes whose texture blends leave the CPU path (ADR 0016 §15) and are
/// sent once, whatever their size: the shape is worked out from what is held.
/// Another version is looked at anew: bent, they are back on the CPU path.
#[test]
fn see_through_panes_at_rest_are_on_the_gpu_and_sent_once() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let panes = |r: &mut PcRenderer, (v, i): &Vertices, version: Option<u64>| {
        for k in 0..8 {
            let mesh = DynamicMesh {
                uvs: true,
                ..DynamicMesh::new(v, i)
            };
            let mesh = version.map_or(mesh, |n| mesh.kept(k, n));
            let m = at(
                (k % 4) as f32 * 2.2 - 3.3,
                0.8,
                (k / 4) as f32 * 2.6 - 1.0,
                Vec3::new(1.0, 1.0, 1.0),
            );
            let p = ModelParams {
                texture: Some(PANE),
                double_sided: true,
                ..ModelParams::DEFAULT
            };
            r.draw_mesh(&mesh, &m, &p);
        }
    };
    let stayed = |r: &PcRenderer| r.pc_gpu_rejects()[PcGpuReject::TextureAlpha.index()];
    dress(&mut r, PLAIN);
    let mut version = 0;
    // (One sent every frame is looked at up to 64 triangles.)
    for (n, exact) in [(5, true), (12, false)] {
        let bent = sheet(n, 0.7, Color::WHITE);
        let mut flat = bent.clone();
        for v in &mut flat.0 {
            v.position.y = 0.0;
            v.normal = Vec3::new(0.0, 1.0, 0.0);
        }
        version += 1;
        let want = frame(&mut r, PLAIN, |r| panes(r, &flat, None));
        for step in 0..3 {
            let got = frame(&mut r, PLAIN, |r| panes(r, &flat, Some(version)));
            assert_eq!(stayed(&r), 0, "{n} a side, {step}");
            let sent = r.frame_times().dynamic_bytes;
            assert_eq!(sent > FLOOR, step == 0, "{n} a side, {step}: {sent}");
            let worst = want.iter().zip(&got).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(u8::from(!exact)), "{n} a side: {worst:?}");
        }
        version += 1;
        let want = frame(&mut r, PLAIN, |r| panes(r, &bent, None));
        for step in 0..2 {
            let got = frame(&mut r, PLAIN, |r| panes(r, &bent, Some(version)));
            assert_eq!(stayed(&r), 8, "bent, {n} a side, {step}");
            same(&want, &got, "bent");
        }
    }
}

/// A blob shadow is made from the mesh's sphere: nothing of it is kept on the
/// CPU for that, as nothing is without a shadow.
#[test]
fn a_blob_shadow_makes_no_copy() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (v, i) = sheet(8, 0.0, Color::WHITE);
    let mesh = DynamicMesh::new(&v, &i);
    let m = at(0.0, 1.0, 0.0, Vec3::new(2.0, 2.0, 2.0));
    dress(&mut r, PLAIN);
    frame(&mut r, PLAIN, |_| ());
    let bare = r.mesh_copies();
    for (shadow, copies) in [
        (ShadowCast::None, false),
        (ShadowCast::Blob { radius: 0.8 }, false),
        (ShadowCast::Mesh, true),
    ] {
        let p = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&mesh, &m, &p));
        for _ in 0..2 {
            let got = frame(&mut r, PLAIN, |r| r.draw_mesh(&mesh.kept(1, 1), &m, &p));
            same(&want, &got, &format!("{shadow:?}"));
            assert_eq!(r.mesh_copies() > bare, copies, "{shadow:?}");
        }
    }
}

/// A scene's worth of meshes let go of in one frame goes without a walk of the
/// whole table of streams for each of them.
#[test]
fn many_meshes_go_without_a_walk_of_the_table_each() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    r.set_internal_size(32, 18);
    let (v, i) = sheet(3, 0.0, Color::WHITE);
    let mesh = DynamicMesh::new(&v, &i);
    let m = at(0.0, 1.0, 0.0, Vec3::new(1.0, 1.0, 1.0));
    let draw = |r: &mut PcRenderer, mesh: &DynamicMesh<'_>| {
        for k in 0..100 {
            r.draw_mesh(&mesh.kept(k, 1), &m, &ModelParams::DEFAULT);
        }
    };
    frame(&mut r, PLAIN, |r| draw(r, &mesh));
    assert_eq!(r.kept_meshes(), 100);
    assert!(r.kept_mesh_bytes() > 0);
    let before = r.mesh_table_sweeps();
    frame(&mut r, PLAIN, |r| draw(r, &DynamicMesh::new(&[], &[])));
    assert_eq!((r.kept_meshes(), r.kept_mesh_bytes()), (0, 0));
    assert_eq!(r.mesh_table_sweeps(), before);
}

/// A new version takes the room of all the old one's streams, the ones it is
/// not drawn with too, and writes again into the buffer of the one it is.
#[test]
fn a_new_version_lets_go_of_the_old_streams() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    r.set_internal_size(32, 18);
    let small = sheet(8, 0.0, Color::WHITE);
    let same_size = sheet(8, 2.0, Color::WHITE);
    let bigger = sheet(12, 2.0, Color::WHITE);
    let one = Vec3::new(1.0, 1.0, 1.0);
    let plain = at(0.0, 1.0, 0.0, one);
    let mirrored = at(0.0, 1.0, 0.0, Vec3::new(-1.0, 1.0, 1.0));
    let p = ModelParams::DEFAULT;
    let flat = ModelParams {
        shading: Shading::Flat,
        ..p
    };
    let show = |r: &mut PcRenderer, (v, i): &Vertices, ways: &[(Mat34, ModelParams)], version| {
        frame(r, PLAIN, |r| {
            for (m, p) in ways {
                r.draw_mesh(&DynamicMesh::new(v, i).kept(1, version), m, p);
            }
        });
    };
    let normal = [(plain, p)];
    let all_three = [(plain, p), (mirrored, p), (plain, flat)];
    show(&mut r, &small, &normal, 1);
    let one_stream = r.kept_mesh_bytes();
    show(&mut r, &small, &all_three, 1);
    assert!(r.kept_mesh_bytes() > 3 * one_stream);
    let buffers = r.mesh_buffers_created();
    show(&mut r, &same_size, &normal, 2);
    assert_eq!(r.kept_mesh_bytes(), one_stream);
    assert_eq!(r.mesh_buffers_created(), buffers, "its buffer again");

    // At the limit, a bigger version fits in the room of the old streams, none
    // of which it can write into.
    show(&mut r, &small, &[(mirrored, p), (plain, flat)], 3);
    r.set_memory_policy(MemoryPolicy {
        kept_meshes: r.kept_mesh_bytes(),
        ..MemoryPolicy::KEEP
    });
    for _ in 0..2 {
        show(&mut r, &bigger, &normal, 4);
    }
    assert_eq!(r.frame_times().dynamic_bytes, FLOOR, "not kept");
}

/// A refused draw is not drawn: the next draw of the same id, which gives its
/// own draw a stream, does not take it along.
#[test]
fn a_refused_draw_does_not_ride_on_the_next_one() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let made = sheet(8, 0.0, Color::WHITE);
    let broken = &rubbish(std::slice::from_ref(&made))[0];
    let one = Vec3::new(1.0, 1.0, 1.0);
    let (left, right) = (at(-1.0, 1.0, 0.0, one), at(1.0, 1.0, 0.0, one));
    let p = ModelParams::DEFAULT;
    let flat = ModelParams {
        shading: Shading::Flat,
        ..p
    };
    let good = DynamicMesh::new(&made.0, &made.1);
    let bad = DynamicMesh::new(&broken.0, &broken.1);
    dress(&mut r, PLAIN);
    frame(&mut r, PLAIN, |r| r.draw_mesh(&good.kept(1, 1), &right, &p));
    let want = frame(&mut r, PLAIN, |r| r.draw_mesh(&good, &right, &p));
    let got = frame(&mut r, PLAIN, |r| {
        r.draw_mesh(&bad.kept(1, 1), &left, &flat);
        r.draw_mesh(&bad.kept(1, 1), &right, &p);
    });
    let s = r.stats();
    assert_eq!((s.dynamic_meshes, s.dynamic_rejected), (2, 1));
    same(&want, &got, "the refused one shows");
}
