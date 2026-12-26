//! Draws whose texture blends (`PcGpuReject::TextureAlpha`, ADR 0016 §15) on
//! the PC renderer: on the GPU path where no order among their triangles, nor
//! with the batch's other translucent work, shows; on the CPU path, the very
//! same frame as before, where one does. GPU-gated like the goldens.

use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::lit::{LinearBlend, LinearLight};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Fog, PcGpuReject};
use trino_core::{
    AnimRef, BillboardParams, Blend, ClipId, Color, DynVertex, DynamicMesh, Liquid, LiquidWave,
    LocalLight, Mat34, ModelParams, POSE_JOINTS, RenderTarget, Renderer, SpriteId, Transform3,
    Vec2, Vec3, smooth_normals,
};
use trino_platform_pc::renderer::MemoryPolicy;
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

/// Lines on clear glass: clear, half and whole texels.
const LINES: SpriteId = SpriteId(71);
const PUFF: SpriteId = SpriteId(72);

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
            let texel = |k: u32| match k / 16 % 4 {
                0 => [90, 240, 255, 255],
                1 => [90, 240, 255, 120],
                _ => [90, 240, 255, 0],
            };
            let lines: Vec<u8> = (0..256).flat_map(texel).collect();
            r.upload_sprite(LINES, 16, 16, &lines);
            r.upload_sprite(PUFF, 1, 1, &[255, 255, 255, 128]);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

type Vertices = (Vec<DynVertex>, Vec<u16>);

/// A flat screen of `n` × `n` quads, 2 m a side, that faces the camera.
fn screen(n: u16) -> Vertices {
    let mut v = Vec::new();
    for y in 0..=n {
        for x in 0..=n {
            let (s, t) = (x as f32 / n as f32, y as f32 / n as f32);
            let at = Vec3::new(2.0 * s - 1.0, 1.0 - 2.0 * t, 0.0);
            v.push(DynVertex {
                uv: Vec2::new(s, t),
                ..DynVertex::new(at, Vec3::new(0.0, 0.0, -1.0), Color::rgb(250, 230, 220))
            });
        }
    }
    let row = n + 1;
    let quad = |k: u16| [k, k + 1, k + row, k + 1, k + row + 1, k + row];
    let i = (0..n).flat_map(|y| (0..n).map(move |x| y * row + x));
    (v, i.flat_map(quad).collect())
}

/// Two screens through each other.
fn crossed() -> Vertices {
    let (mut v, mut i) = screen(1);
    let turned: Vec<_> = (v.iter())
        .map(|a| DynVertex {
            position: Vec3::new(a.position.z, a.position.y, a.position.x),
            ..*a
        })
        .collect();
    i.extend(i.clone().iter().map(|k| k + v.len() as u16));
    v.extend(turned);
    (v, i)
}

/// A box, wound to show its outside.
fn cube() -> Vertices {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for (n, u) in [
        (Vec3::new(0.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 0.0)),
        (Vec3::new(0.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 0.0)),
        (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        (Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0)),
        (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
        (Vec3::new(0.0, -1.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
    ] {
        let w = u.cross(n);
        let k = v.len() as u16;
        for (s, t) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let at = n + u * (2.0 * s - 1.0) + w * (1.0 - 2.0 * t);
            v.push(DynVertex {
                uv: Vec2::new(s, t),
                ..DynVertex::new(at, n, Color::WHITE)
            });
        }
        i.extend([k, k + 1, k + 2, k + 1, k + 3, k + 2]);
    }
    // (Whichever way round that is, the screens' is the engine's.)
    let out = |a: &DynVertex, b: &DynVertex, c: &DynVertex| {
        (b.position - a.position)
            .cross(c.position - a.position)
            .dot(a.normal)
            > 0.0
    };
    let s = screen(1);
    let want = out(
        &s.0[s.1[0] as usize],
        &s.0[s.1[1] as usize],
        &s.0[s.1[2] as usize],
    );
    for t in i.as_chunks_mut::<3>().0 {
        if out(&v[t[0] as usize], &v[t[1] as usize], &v[t[2] as usize]) != want {
            t.swap(1, 2);
        }
    }
    (v, i)
}

/// Placed, turned about Y by `turn` degrees and scaled.
fn at(x: f32, y: f32, z: f32, turn: f32, scale: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, y, z),
        rotation: Vec3::new(0.0, turn.to_radians(), 0.0),
        scale: Vec3::new(scale, scale, scale),
    }
    .matrix()
}

fn lines() -> ModelParams {
    ModelParams {
        texture: Some(LINES),
        double_sided: true,
        ..ModelParams::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Look {
    fog: bool,
    linear: bool,
    blend: bool,
    lamp: bool,
    msaa: bool,
}

fn draw(r: &mut PcRenderer, (v, i): &Vertices, m: &Mat34, p: &ModelParams) {
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(v, i)
    };
    r.draw_mesh(&mesh, m, p);
}

fn tmdl(mesh: &DynamicMesh<'_>) -> Vec<u8> {
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// One frame: `scene` before a wall.
fn frame(r: &mut PcRenderer, look: Look, scene: &dyn Fn(&mut PcRenderer)) {
    r.set_msaa(look.msaa);
    r.begin_frame(Color::rgb(40, 60, 90));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.5, -8.0),
        target: Vec3::ZERO,
        fov_y: 50f32.to_radians(),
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
    if look.linear {
        r.set_linear_light(Some(&LinearLight::from_light(&light)));
    }
    if look.blend {
        r.set_linear_blend(Some(&LinearBlend {
            scene: true,
            ui: false,
            text: false,
        }));
    }
    if look.lamp {
        let lamp = LocalLight::point(Vec3::new(0.0, 1.0, -3.0), Color::rgb(255, 180, 90), 9.0);
        r.set_local_lights(&[lamp]);
    }
    let wall = ModelParams::tinted(Color::rgb(120, 60, 50));
    draw(r, &screen(4), &at(0.0, 0.0, 4.0, 0.0, 3.0), &wall);
    scene(r);
    r.end_frame();
}

fn stayed(r: &PcRenderer) -> u32 {
    r.pc_gpu_rejects()[PcGpuReject::TextureAlpha.index()]
}

/// Eight screens in a room, some before others, each leaning its own way: all
/// on the GPU path, the CPU path's picture, whatever order they are sent in.
#[test]
fn screens_that_stand_apart_go_to_the_gpu() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let looks = [
        Look::default(),
        Look {
            fog: true,
            msaa: true,
            ..Look::default()
        },
        Look {
            linear: true,
            ..Look::default()
        },
        Look {
            linear: true,
            blend: true,
            lamp: true,
            ..Look::default()
        },
        Look {
            lamp: true,
            ..Look::default()
        },
    ];
    let made = [screen(1), screen(5)];
    for look in looks {
        for backwards in [false, true] {
            let scene = |r: &mut PcRenderer| {
                for k in 0..8 {
                    let k = if backwards { 7 - k } else { k };
                    // Two rows: the far one shows between the near one's.
                    let (row, x) = (k / 4, (k % 4) as f32 * 2.2 - 3.3);
                    let m = at(x + row as f32 * 0.6, 0.0, row as f32 * 2.5, 30.0, 0.9);
                    let mirror = Transform3 {
                        scale: Vec3::new(if k % 3 == 0 { -1.0 } else { 1.0 }, 1.0, 1.0),
                        ..Transform3::default()
                    };
                    let p = ModelParams {
                        tint: Color::rgba(255, 255, 255, if k == 5 { 160 } else { 255 }),
                        ..lines()
                    };
                    draw(r, &made[k % 2], &m.mul(&mirror.matrix()), &p);
                }
            };
            let d = tnl_oracle::compare(&mut r, |r| {
                frame(r, look, &scene);
                r.read_offscreen()
            })
            .expect("the native profile has the GPU path");
            let worst = (d.gpu.iter().zip(&d.cpu))
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            eprintln!("{look:?}, backwards {backwards}: {d}, worst {worst:?}");
            d.assert_within("screens");
            // A moved draw is the same frame: no channel more than 1/255 off.
            assert!(
                worst <= Some(1),
                "{look:?}, backwards {backwards}: {worst:?}"
            );
            assert_eq!(d.gpu_draws, 9, "{look:?}: with the wall");
            r.set_hw_tnl(true);
            frame(&mut r, look, &scene);
            assert_eq!(stayed(&r), 0, "{look:?}");
        }
    }
}

/// Where an order shows, inside the mesh or among the batch's others, the
/// draws stay on the CPU path. Each case names how many do.
#[test]
fn draws_whose_order_shows_stay() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let one = |r: &mut PcRenderer, v: &Vertices, x, z, turn| {
        draw(r, v, &at(x, 0.0, z, turn, 1.0), &lines());
    };
    let glass = |r: &mut PcRenderer, z| {
        let glass = ModelParams::tinted(Color::rgba(250, 40, 40, 128));
        draw(r, &screen(1), &at(0.5, 0.0, z, 0.0, 1.0), &glass);
    };
    let puff = |r: &mut PcRenderer, z| {
        let puff = BillboardParams {
            size: Vec2::new(1.0, 1.0),
            ..BillboardParams::DEFAULT
        };
        r.draw_billboard(PUFF, Vec3::new(0.0, 0.0, z), &puff);
    };
    let one_sided = ModelParams {
        double_sided: false,
        ..lines()
    };
    type Scene<'a> = &'a dyn Fn(&mut PcRenderer);
    let cases: [(&str, u32, Scene); 10] = [
        ("crossed cards", 1, &|r| one(r, &crossed(), 0.0, 0.0, 20.0)),
        ("a box from both sides", 1, &|r| {
            one(r, &cube(), 0.0, 0.0, 30.0)
        }),
        ("a box from outside", 0, &|r| {
            draw(r, &cube(), &at(0.0, 0.0, 0.0, 30.0, 1.0), &one_sided)
        }),
        ("two through each other", 2, &|r| {
            one(r, &screen(1), 0.0, 0.0, 40.0);
            one(r, &screen(1), 0.0, 0.0, -40.0);
        }),
        ("two in one place", 2, &|r| {
            one(r, &screen(1), 0.0, 0.0, 0.0);
            one(r, &screen(1), 0.3, 0.0, 0.0);
        }),
        ("glass through it, a third apart", 1, &|r| {
            one(r, &screen(5), 0.0, 0.0, 40.0);
            glass(r, 0.0);
            one(r, &screen(1), -3.0, 0.0, 0.0);
        }),
        ("glass before and behind", 0, &|r| {
            glass(r, -1.0);
            one(r, &screen(1), 0.0, 0.0, 0.0);
            glass(r, 1.0);
        }),
        ("smoke in it", 1, &|r| {
            puff(r, 0.0);
            one(r, &screen(5), 0.0, 0.0, 40.0);
        }),
        ("smoke behind it", 0, &|r| {
            one(r, &screen(1), 0.0, 0.0, 0.0);
            puff(r, 0.5);
        }),
        ("glows in one place", 0, &|r| {
            for (v, turn) in [(crossed(), 0.0), (screen(1), 30.0)] {
                let p = ModelParams {
                    blend: Blend::Add,
                    ..lines()
                };
                draw(r, &v, &at(0.0, 0.0, 0.0, turn, 1.0), &p);
            }
        }),
    ];
    for (name, stay, scene) in cases {
        let d = tnl_oracle::compare(&mut r, |r| {
            frame(r, Look::default(), scene);
            r.read_offscreen()
        })
        .unwrap();
        eprintln!("{name}: {d}");
        d.assert_within(name);
        r.set_hw_tnl(true);
        frame(&mut r, Look::default(), scene);
        assert_eq!(stayed(&r), stay, "{name}");
        let s = r.stats().tnl;
        assert_eq!(d.gpu_draws, s.pc_gpu_draws, "{name}");
    }
}

/// A flat mesh of many triangles that only moves is looked at once: later
/// frames read none of its vertices on the way to the GPU. (A baked model's;
/// a dynamic one is looked at while it is small.)
#[test]
fn a_big_flat_model_goes_to_the_gpu() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (mut v, i) = screen(40);
    smooth_normals(&mut v, &i);
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    let blob = tmdl(&mesh);
    let id = trino_core::ModelId(9);
    r.upload_mesh(id, blob);
    for turn in 0..3 {
        let scene = |r: &mut PcRenderer| {
            let m = at(0.0, 0.0, 0.0, 10.0 * turn as f32, 1.5);
            r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &lines());
        };
        frame(&mut r, Look::default(), &scene);
        assert_eq!((stayed(&r), r.stats().tnl.verts), (0, 0));
        // The same made while the game runs stays.
        let scene = |r: &mut PcRenderer| {
            draw(
                r,
                &(v.clone(), i.clone()),
                &at(0.0, 0.0, 0.0, 0.0, 1.5),
                &lines(),
            )
        };
        frame(&mut r, Look::default(), &scene);
        assert_eq!(stayed(&r), 1);
    }
    // Another mesh under the same id is looked at anew.
    let (v, i) = crossed();
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    r.upload_mesh(id, tmdl(&mesh));
    frame(&mut r, Look::default(), &|r| {
        r.draw_model_matrix(
            id,
            &Mat34::IDENTITY,
            trino_core::Material::VertexLit,
            &lines(),
        );
    });
    assert_eq!(stayed(&r), 1);
}

/// With a budget for new meshes, a draw that has both paths doesn't wait
/// for its copy's mesh: the CPU's job needs none, so it is drawn at once.
#[test]
fn a_full_upload_budget_leaves_the_draw_to_the_cpu() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (wall, pane) = (trino_core::ModelId(9), trino_core::ModelId(10));
    let upload = |r: &mut PcRenderer, id| {
        let (v, i) = screen(2);
        let mesh = DynamicMesh {
            uvs: true,
            ..DynamicMesh::new(&v, &i)
        };
        r.upload_mesh(id, tmdl(&mesh));
    };
    r.set_memory_policy(MemoryPolicy::SAVE);
    upload(&mut r, wall);
    upload(&mut r, pane);
    r.set_mesh_upload_budget(Some(0));
    let scene = |r: &mut PcRenderer| {
        let plain = ModelParams::tinted(Color::rgb(200, 180, 60));
        let m = at(-1.5, 0.0, 1.0, 0.0, 1.0);
        r.draw_model_matrix(wall, &m, trino_core::Material::VertexLit, &plain);
        let m = at(0.8, 0.0, 0.0, 0.0, 1.0);
        r.draw_model_matrix(pane, &m, trino_core::Material::VertexLit, &lines());
    };
    // The wall takes the frame's one upload: the pane is drawn all the same.
    frame(&mut r, Look::default(), &scene);
    let first = r.read_offscreen();
    let t = r.frame_times();
    assert_eq!((t.mesh_uploads, t.meshes_waiting), (1, 0));
    assert_eq!(stayed(&r), 1);
    // With room, the pane goes to the GPU, and the picture is the same.
    frame(&mut r, Look::default(), &scene);
    assert_eq!(r.frame_times().mesh_uploads, 1);
    assert_eq!(stayed(&r), 0);
    let second = r.read_offscreen();
    let worst = first.iter().zip(&second).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(worst <= Some(1), "{worst:?}");
}

/// A skinned or swelling copy may show outside its sphere, so it is taken to
/// be anywhere on the picture: a screen at its depth stays on the CPU path,
/// however far aside the sphere is.
#[test]
fn a_copy_that_leaves_its_sphere_is_anywhere_on_the_picture() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let id = trino_core::ModelId(9);
    r.upload_mesh(id, chain(4, 20, 12, 2.0, Binding::Two, 2).encode().unwrap());
    let mut joints = [Mat34::IDENTITY; POSE_JOINTS];
    let sway = AnimRef::new(ClipId::from_name("sway"), 0.0);
    let n = r.pose_joints(id, &sway, &mut joints);
    assert!(n > 0);
    let red = Color::rgba(250, 40, 40, 128);
    // The skin stands before the screen; the box the game gives for it says
    // it is well to the right.
    let skin = |r: &mut PcRenderer| {
        let aside = (Vec3::new(2.8, 0.8, -0.2), Vec3::new(3.2, 1.2, 0.2));
        let p = ModelParams {
            anim: r.push_joint_pose(id, &joints[..n], Some(aside)),
            ..ModelParams::tinted(red)
        };
        assert!(p.anim.is_some());
        let m = at(0.0, -1.0, 0.0, 0.0, 1.0);
        r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &p);
    };
    // A sheet to the right of the screen, at rest or riding waves.
    let sheet = |r: &mut PcRenderer, waves: [LiquidWave; 2]| {
        let layers = r.liquid(&Liquid {
            mask: PUFF,
            waves,
            ..Liquid::DEFAULT
        });
        let p = ModelParams {
            layers,
            ..ModelParams::tinted(red)
        };
        draw(r, &screen(1), &at(3.0, 0.0, 0.0, 0.0, 0.8), &p);
    };
    type Scene<'a> = &'a dyn Fn(&mut PcRenderer);
    let cases: [(&str, u32, Scene); 3] = [
        ("a skin", 1, &skin),
        ("a swell", 1, &|r| {
            sheet(r, LiquidWave::deep_water(0.12, 0.6))
        }),
        ("a sheet at rest", 0, &|r| sheet(r, Liquid::DEFAULT.waves)),
    ];
    for (name, stay, other) in cases {
        let scene = |r: &mut PcRenderer| {
            draw(r, &screen(5), &at(0.0, 0.0, 0.0, 0.0, 1.0), &lines());
            other(r);
        };
        let d = tnl_oracle::compare(&mut r, |r| {
            frame(r, Look::default(), &scene);
            r.read_offscreen()
        })
        .unwrap();
        eprintln!("{name}: {d}");
        r.set_hw_tnl(true);
        frame(&mut r, Look::default(), &scene);
        assert_eq!(stayed(&r), stay, "{name}");
        d.assert_within(name);
    }
}

/// The worst channel between the two paths' frames of `scene`, after
/// checking that nothing of it stayed on the CPU path.
fn moved_worst(r: &mut PcRenderer, name: &str, look: Look, scene: &dyn Fn(&mut PcRenderer)) -> u8 {
    let d = tnl_oracle::compare(r, |r| {
        frame(r, look, scene);
        r.read_offscreen()
    })
    .unwrap();
    let worst = (d.gpu.iter().zip(&d.cpu))
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    eprintln!("{name}, {look:?}: {d}, worst {worst}");
    r.set_hw_tnl(true);
    frame(r, look, scene);
    assert_eq!(stayed(r), 0, "{name}, {look:?}");
    worst
}

/// The same frame where a moved draw multiplies, is a baked mesh of many
/// triangles, or is cut by the picture's edges or the near plane.
#[test]
fn other_moved_draws_are_the_same_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let id = trino_core::ModelId(9);
    let (mut v, i) = screen(12);
    smooth_normals(&mut v, &i);
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    r.upload_mesh(id, tmdl(&mesh));
    type Scene<'a> = &'a dyn Fn(&mut PcRenderer);
    let cases: [(&str, Scene); 4] = [
        ("multiply", &|r| {
            let p = ModelParams {
                blend: Blend::Multiply,
                ..lines()
            };
            draw(r, &screen(1), &at(-2.2, 0.0, 0.0, 30.0, 1.0), &p);
            draw(r, &screen(5), &at(0.3, 0.0, 1.5, -40.0, 1.2), &p);
            draw(r, &screen(1), &at(2.8, 0.0, 0.0, 0.0, 0.8), &p);
        }),
        ("a baked mesh of 288 triangles", &|r| {
            for (x, z, turn) in [(-1.8, 0.0, 35.0), (1.8, 1.0, -50.0)] {
                let m = at(x, 0.0, z, turn, 1.4);
                r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &lines());
            }
        }),
        ("cut by the picture's edges", &|r| {
            let dynamic = screen(5);
            for (x, y) in [(-6.6, 0.0), (6.6, 0.0)] {
                draw(r, &dynamic, &at(x, y, 0.0, 25.0, 1.5), &lines());
            }
            for (x, y) in [(0.0, 3.9), (0.0, -3.4)] {
                let m = at(x, y, 0.0, 25.0, 1.5);
                r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &lines());
            }
        }),
        ("cut by the near plane", &|r| {
            let m = at(0.6, 0.0, -7.0, 75.0, 2.0);
            r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &lines());
        }),
    ];
    let looks = [
        Look::default(),
        Look {
            fog: true,
            msaa: true,
            ..Look::default()
        },
        Look {
            linear: true,
            blend: true,
            lamp: true,
            ..Look::default()
        },
    ];
    for (name, scene) in cases {
        for look in looks {
            frame(&mut r, look, &|_| {});
            let wall = r.read_offscreen();
            let worst = moved_worst(&mut r, name, look, scene);
            assert!(wall != r.read_offscreen(), "{name}: in view");
            assert!(worst <= 1, "{name}, {look:?}: {worst}");
        }
    }
}

/// The same in a render target, whose batch is settled on its own, with
/// another of the screen's after it.
#[test]
fn a_moved_draw_in_a_target_is_the_same_picture() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let target = RenderTarget::new("see-through/target", 320, 180);
    let scene = |r: &mut PcRenderer| {
        draw(r, &screen(1), &at(-1.5, 0.0, 0.0, 30.0, 1.0), &lines());
        draw(r, &screen(5), &at(1.5, 0.0, 1.0, -30.0, 1.0), &lines());
    };
    let shot = |r: &mut PcRenderer| {
        r.begin_frame(Color::rgb(40, 60, 90));
        assert!(r.begin_target(&target, Color::rgb(90, 50, 40)));
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.5, -6.0),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        scene(r);
        r.end_target();
        r.set_camera(&Camera3 {
            eye: Vec3::new(1.0, 0.5, -8.0),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        });
        scene(r);
        r.end_frame();
        let mut both = r.read_target(&target).unwrap();
        both.extend(r.read_offscreen());
        both
    };
    r.set_hw_tnl(true);
    let gpu = shot(&mut r);
    assert_eq!(stayed(&r), 0);
    assert_eq!(r.stats().tnl.pc_gpu_draws, 4);
    r.set_hw_tnl(false);
    let cpu = shot(&mut r);
    let worst = gpu.iter().zip(&cpu).map(|(a, b)| a.abs_diff(*b)).max();
    eprintln!("target and screen: worst {worst:?}");
    assert!(worst <= Some(1), "{worst:?}");
}

/// A sheet much bigger than the CPU path's split: it divides a triangle that
/// spans more than 3 units of depth, but the pieces take the colors between
/// the fogged corners, as the GPU path does over the whole.
#[test]
fn a_big_sheet_in_fog() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let fog = Look {
        fog: true,
        ..Look::default()
    };
    // Standing, 12 m a side, seen aslant; then lying as a floor.
    let lying = Transform3 {
        position: Vec3::new(0.0, -1.5, 3.0),
        rotation: Vec3::new(std::f32::consts::FRAC_PI_2, 0.0, 0.0),
        scale: Vec3::new(6.0, 6.0, 6.0),
    }
    .matrix();
    let places = [("aslant", at(0.0, 0.0, 2.0, 70.0, 6.0)), ("lying", lying)];
    for (near, far) in [(5.0, 16.0), (8.0, 11.0), (2.0, 6.0)] {
        for n in [1u16, 4] {
            for (what, m) in &places {
                let scene = |r: &mut PcRenderer| {
                    let mut light = DEFAULT_LIGHT;
                    light.fog = Fog {
                        color: Color::rgb(140, 160, 190),
                        near,
                        far,
                    };
                    r.set_light(&light);
                    draw(r, &screen(n), m, &lines());
                };
                let name = format!("{what}, {n} quads a side, fog {near} to {far}");
                let worst = moved_worst(&mut r, &name, fog, &scene);
                assert!(worst <= 1, "{name}: {worst}");
            }
        }
    }
}

/// What the two paths cost a frame of 24 panes at rest (release, `--ignored
/// --nocapture`). The CPU path is where they all were.
#[test]
#[ignore = "a measure"]
fn see_through_cost() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let (v, i) = screen(27);
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &i)
    };
    let blob = tmdl(&mesh);
    let id = trino_core::ModelId(9);
    r.upload_mesh(id, blob);
    for on_gpu in [false, true, false, true] {
        r.set_hw_tnl(on_gpu);
        let mut times = Vec::new();
        for _ in 0..200 {
            let start = std::time::Instant::now();
            frame(&mut r, Look::default(), &|r| {
                for k in 0..24 {
                    let (x, y) = ((k % 6) as f32 * 1.3 - 3.2, (k / 6) as f32 * 1.3 - 2.0);
                    let m = at(x, y, k as f32 * 0.02, 10.0, 0.6);
                    r.draw_model_matrix(id, &m, trino_core::Material::VertexLit, &lines());
                }
            });
            times.push(start.elapsed().as_secs_f64() * 1e3);
            // The GPU keeps up: the time is the CPU's.
            r.read_pixel(0, 0);
        }
        times.sort_by(f64::total_cmp);
        eprintln!(
            "GPU path {on_gpu}: median {:.2} ms, fastest tenth {:.2} ms, {} of 24 stay, {} bytes sent",
            times[100],
            times[20],
            if on_gpu { stayed(&r) } else { 24 },
            r.frame_times().upload_bytes,
        );
    }
}
