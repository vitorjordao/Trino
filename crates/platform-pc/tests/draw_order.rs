//! Which draws blend and in what order, said by the game (ADR 0082): a draw
//! that blends at full alpha (`DrawFlags::BLEND`, issue #266), an authored
//! order among translucent draws (`ModelParams::with_order`, issue #222 item
//! 6) and the frame's limit of dynamic meshes (item 7). On both T&L paths and
//! where they share a frame. GPU-gated like the goldens.

use trino_core::dynamic_mesh::{
    DEFAULT_MESHES_PER_FRAME, DropReason, MAX_DROPS_LISTED, MAX_MESHES_PER_FRAME,
};
use trino_core::lit::LinearBlend;
use trino_core::render3d::Camera3;
use trino_core::{
    Blend, Color, DrawFlags, DynVertex, DynamicMesh, Instance, Mat34, Material, ModelId,
    ModelParams, Renderer, Shading, SpriteId, SubmeshSurface, Vec2, Vec3, Water,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const SHEET: ModelId = ModelId(1);
/// White at alpha 128: a draw with it can't go on the GPU path.
const VEIL: SpriteId = SpriteId(9);
const BACK: Color = Color::rgb(250, 240, 230);

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// A 4 m sheet in the XY plane.
fn sheet() -> ([DynVertex; 4], [u16; 6]) {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-2.0, -2.0), (-2.0, 2.0), (2.0, 2.0), (2.0, -2.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(x * 0.25 + 0.5, y * 0.25 + 0.5),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    (v, [0, 1, 2, 0, 2, 3])
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(160, 120);
            }
            let (v, i) = sheet();
            let mesh = DynamicMesh {
                uvs: true,
                ..DynamicMesh::new(&v, &i)
            };
            let mut blob = vec![0; mesh.tmdl_len().unwrap()];
            mesh.write_tmdl(&mut blob).unwrap();
            r.upload_mesh(SHEET, blob);
            r.upload_sprite(VEIL, 4, 4, &[255, 255, 255, 128].repeat(16));
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn at(z: f32) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    m.m[2][3] = z;
    m
}

/// Unlit, both faces: its tint is its color from anywhere.
fn paint(tint: Color) -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::tinted(tint)
    }
}

fn blended(tint: Color) -> ModelParams {
    ModelParams {
        flags: DrawFlags::BLEND,
        ..paint(tint)
    }
}

fn frame_from(r: &mut PcRenderer, eye: Vec3, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    r.begin_frame(BACK);
    r.set_camera(&Camera3 {
        eye,
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    draw(r);
    r.end_frame();
    r.read_offscreen()
}

fn frame(r: &mut PcRenderer, draw: impl FnOnce(&mut PcRenderer)) -> Vec<u8> {
    frame_from(r, Vec3::new(0.0, 0.0, -5.0), draw)
}

/// The middle pixel.
fn middle(px: &[u8]) -> [u8; 3] {
    let w = 160;
    let at = (60 * w + w / 2) * 4;
    [px[at], px[at + 1], px[at + 2]]
}

fn close(what: &str, got: [u8; 3], want: [f32; 3], tol: f32) {
    let ok = got
        .iter()
        .zip(want)
        .all(|(&g, w)| (g as f32 - w).abs() <= tol);
    assert!(ok, "{what}: {got:?}, not {want:?}");
}

/// `src` over `dst` by `a`, by hand.
fn over(dst: [f32; 3], c: Color, a: f32) -> [f32; 3] {
    let s = [c.r as f32, c.g as f32, c.b as f32];
    [0, 1, 2].map(|k| s[k] * a + dst[k] * (1.0 - a))
}

fn back() -> [f32; 3] {
    [BACK.r as f32, BACK.g as f32, BACK.b as f32]
}

/// A room of `2 * half` around `c`, its six faces seen from inside.
fn room(c: Vec3, half: f32) -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let axes = [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    ];
    for a in 0..3 {
        for side in [-1.0f32, 1.0] {
            let (n, r, u) = (axes[a] * side, axes[(a + 1) % 3], axes[(a + 2) % 3]);
            let first = v.len() as u16;
            for (x, y) in [(-1.0f32, -1.0f32), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)] {
                let p = c + (n + r * x + u * y) * half;
                v.push(DynVertex::new(p, n * -1.0, Color::WHITE));
            }
            i.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// A mesh around the eye sorts at the near plane, whatever it hides behind:
/// a material's `order: 1` draws it after the rest, which is the same picture
/// with what is covered left unshaded.
#[test]
fn a_room_around_the_eye_drawn_late_is_the_same_picture_shaded_less() {
    const ROOM: ModelId = ModelId(2);
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // (The CPU path draws opaque triangles far to near, whatever their order.)
    r.set_hw_tnl(true);
    let eye = Vec3::new(0.0, 0.0, -5.0);
    r.upload_mesh(ROOM, room(eye, 20.0));
    let material = |text: &str| {
        trino_scene::MaterialDef::from_ron(text)
            .unwrap()
            .params(None)
    };
    let late = material("(version: 1, shading: Unlit, tint: (90, 140, 220, 255), order: 1)");
    let first = material("(version: 1, shading: Unlit, tint: (90, 140, 220, 255))");
    // The sheet, three times its size, covers the whole view.
    let mut wall = Mat34::IDENTITY;
    (wall.m[0][0], wall.m[1][1]) = (3.0, 3.0);
    let draw = |r: &mut PcRenderer, around: &ModelParams| {
        frame_from(r, eye, |r| {
            r.draw_model_matrix(ROOM, &Mat34::IDENTITY, Material::VertexLit, around);
            let paint = paint(Color::rgb(200, 90, 40));
            r.draw_model_matrix(SHEET, &wall, Material::VertexLit, &paint);
        })
    };
    let shaded = |r: &mut PcRenderer, around: &ModelParams| {
        let picture = draw(r, around);
        assert!(r.set_debug_view(trino_core::DebugView::Overdraw));
        draw(r, around);
        let values = r.read_view_values().unwrap();
        let fragments: f32 = values.iter().filter(|v| v[3] > 0.0).map(|v| v[0]).sum();
        assert!(r.set_debug_view(trino_core::DebugView::Off));
        (picture, fragments / values.len() as f32)
    };
    let (with_first, overdraw_first) = shaded(&mut r, &first);
    let (with_late, overdraw_late) = shaded(&mut r, &late);
    assert!(with_first == with_late, "the picture moved");
    assert!(overdraw_first > 1.8, "{overdraw_first}");
    assert!(overdraw_late < 1.05, "{overdraw_late}");
}

/// How a sheet reaches the renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Model,
    Instance,
    Dynamic,
    /// A model whose texture blends (half alpha): on the GPU path where
    /// nothing else has a place among its triangles' (ADR 0016 §15).
    Veiled,
    /// The same of a dynamic mesh.
    DynamicVeiled,
    /// With a fin at its corner, square to it: its triangles can cover one
    /// another, which keeps it on the CPU path. Its blob is written after the
    /// draw was decided (ADR 0042 §5).
    DynamicFinned,
}

fn put(r: &mut PcRenderer, way: Way, z: f32, p: &ModelParams) {
    match way {
        Way::Model => r.draw_model_matrix(SHEET, &at(z), Material::VertexLit, p),
        Way::Instance => r.draw_model_instances(SHEET, &[Instance::new(at(z))], p),
        Way::Dynamic => {
            let (v, i) = sheet();
            r.draw_mesh(&DynamicMesh::new(&v, &i), &at(z), p);
        }
        Way::Veiled => {
            let p = ModelParams {
                texture: Some(VEIL),
                ..*p
            };
            r.draw_model_matrix(SHEET, &at(z), Material::VertexLit, &p);
        }
        Way::DynamicVeiled => {
            let (v, i) = sheet();
            let mesh = DynamicMesh::new(&v, &i).textured(VEIL);
            r.draw_mesh(&mesh, &at(z), p);
        }
        Way::DynamicFinned => {
            let (v, i) = sheet();
            let (mut v, mut i) = (v.to_vec(), i.to_vec());
            let mut fin = v[2];
            fin.position.z = 0.01;
            v.push(fin);
            i.extend([2, 3, 4]);
            let mesh = DynamicMesh::new(&v, &i).textured(VEIL);
            r.draw_mesh(&mesh, &at(z), p);
        }
    }
}

/// At full alpha a marked draw covers what is behind it whole, writes no
/// depth (a farther draw placed after it shows over it) and is hidden by
/// what is in front.
#[test]
fn a_marked_draw_blends_at_full_alpha() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let ink = Color::rgb(16, 16, 18);
    let red = Color::rgba(200, 40, 20, 102);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for way in [Way::Model, Way::Instance, Way::Dynamic] {
            let what = format!("{way:?} hw {hw}");
            let alone = frame(&mut r, |r| put(r, way, 0.0, &blended(ink)));
            assert_eq!(middle(&alone), [16, 16, 18], "{what}: whole");
            // (Untouched by the mark: the same picture as the opaque draw.)
            let opaque = frame(&mut r, |r| put(r, way, 0.0, &paint(ink)));
            assert!(alone == opaque, "{what}: the same pixels");
            // The far sheet goes over the near one, which wrote no depth.
            let far = paint(red).with_order(1);
            let got = middle(&frame(&mut r, |r| {
                put(r, way, 0.0, &blended(ink));
                put(r, way, 1.0, &far);
            }));
            close(&what, got, over([16.0, 16.0, 18.0], red, 0.4), 1.5);
            // An opaque near one hides it.
            let got = middle(&frame(&mut r, |r| {
                put(r, way, 0.0, &paint(ink));
                put(r, way, 1.0, &far);
            }));
            assert_eq!(got, [16, 16, 18], "{what}: opaque writes its depth");
            let got = middle(&frame(&mut r, |r| {
                put(r, way, 0.0, &blended(ink));
                put(r, way, -1.0, &paint(Color::rgb(9, 200, 7)));
            }));
            assert_eq!(got, [9, 200, 7], "{what}: depth tested");
            // Sorted by distance among the others, whatever was drawn first.
            let got = middle(&frame(&mut r, |r| {
                put(r, way, -1.0, &paint(red));
                put(r, way, 0.0, &blended(ink));
            }));
            close(&what, got, over([16.0, 16.0, 18.0], red, 0.4), 1.5);
        }
    }
}

/// The numbers the flag was asked for (issue #266): black over white in
/// linear light leaves 13 at alpha 254 and nothing at 255.
#[test]
fn full_alpha_leaves_nothing_behind_in_linear_light() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut over_white = |p: &ModelParams| {
            middle(&frame(&mut r, |r| {
                r.set_linear_blend(Some(&LinearBlend {
                    scene: true,
                    ..LinearBlend::default()
                }));
                put(r, Way::Model, 1.0, &paint(Color::WHITE));
                put(r, Way::Model, 0.0, p);
            }))
        };
        assert_eq!(over_white(&blended(Color::BLACK)), [0; 3], "hw {hw}");
        let almost = over_white(&paint(Color::rgba(0, 0, 0, 254)));
        close("alpha 254", almost, [13.0; 3], 1.0);
    }
}

/// Five overlapping sheets at any depths come out in the authored order from
/// in front, behind, aside, above; through every way of drawing, all at once
/// too, which puts both T&L paths in one stream.
#[test]
fn five_translucent_draws_keep_the_authored_order_from_any_camera() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let colors = [
        Color::rgb(230, 30, 20),
        Color::rgb(20, 200, 40),
        Color::rgb(30, 60, 240),
        Color::rgb(240, 220, 10),
        Color::rgb(200, 20, 220),
    ];
    let depths = [0.3, -0.4, 0.1, 0.5, -0.2];
    let orders = [-8, -1, 0, 1, 7];
    let eyes = [
        Vec3::new(0.0, 0.0, -4.0),
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::new(2.2, 0.5, -3.2),
        Vec3::new(-1.0, 2.0, 3.5),
    ];
    let mixed = [
        Way::Veiled,
        Way::Model,
        Way::Dynamic,
        Way::DynamicFinned,
        Way::Instance,
    ];
    let mixed_dynamic = [
        Way::Dynamic,
        Way::DynamicVeiled,
        Way::Dynamic,
        Way::Model,
        Way::DynamicFinned,
    ];
    let half = 128.0 / 255.0;
    let mut want = back();
    for c in colors {
        want = over(want, c, half);
    }
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for ways in [
            [Way::Model; 5],
            [Way::Instance; 5],
            [Way::Dynamic; 5],
            [Way::Veiled; 5],
            [Way::DynamicVeiled; 5],
            [Way::DynamicFinned; 5],
            mixed,
            mixed_dynamic,
        ] {
            for eye in eyes {
                // Submitted in another order than the authored one.
                let px = frame_from(&mut r, eye, |r| {
                    for k in [3, 0, 4, 2, 1] {
                        let veiled = matches!(
                            ways[k],
                            Way::Veiled | Way::DynamicVeiled | Way::DynamicFinned
                        );
                        let mut tint = colors[k];
                        tint.a = if veiled { 255 } else { 128 };
                        let p = paint(tint).with_order(orders[k]);
                        put(r, ways[k], depths[k], &p);
                    }
                });
                close(&format!("{ways:?} {eye:?} hw {hw}"), middle(&px), want, 4.0);
            }
            if hw {
                let finned = ways.iter().filter(|&&w| w == Way::DynamicFinned).count();
                let s = r.stats().tnl;
                assert_eq!(s.pc_gpu_draws as usize, 5 - finned, "{ways:?}");
            }
        }
    }
}

/// Without an order nothing moves: distance decides, and among draws of one
/// order too; additive draws take their place by it as well.
#[test]
fn distance_decides_between_equal_orders() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (a, b) = (Color::rgba(250, 0, 0, 128), Color::rgba(0, 0, 250, 128));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut two = |oa: i8, ob: i8| {
            middle(&frame(&mut r, |r| {
                put(r, Way::Model, 0.0, &paint(a).with_order(oa));
                put(r, Way::Model, 1.0, &paint(b).with_order(ob));
            }))
        };
        let near_over_far = two(0, 0);
        assert_eq!(two(5, 5), near_over_far);
        assert_eq!(two(6, 5), near_over_far);
        assert_ne!(two(5, 6), near_over_far);
        // Light added first is dimmed by the sheet over it; last, it isn't.
        let mut glow = |order: i8| {
            middle(&frame(&mut r, |r| {
                put(r, Way::Model, 1.0, &paint(Color::rgb(0, 0, 0)));
                let light = ModelParams {
                    blend: Blend::Add,
                    ..paint(Color::rgb(0, 200, 0))
                };
                put(r, Way::Model, 0.0, &light.with_order(order));
                put(r, Way::Model, -0.5, &paint(a));
            }))
        };
        close("under", glow(0), [125.5, 99.6, 0.0], 1.5);
        close("over", glow(3), [125.5, 200.0, 0.0], 1.5);
    }
}

/// Water stays last and goes by distance: an order on it says nothing, on
/// either path.
#[test]
fn water_ignores_the_order() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut pools = |near: i8, far: i8, glass: i8| {
            frame(&mut r, |r| {
                r.set_water(0.4, &[]);
                put(r, Way::Model, 2.0, &paint(Color::rgb(40, 60, 90)));
                for (z, tint, order) in [
                    (0.0, Color::rgba(240, 60, 30, 150), near),
                    (1.0, Color::rgba(30, 90, 240, 150), far),
                ] {
                    let p = ModelParams {
                        water: Some(Water::default()),
                        double_sided: true,
                        ..ModelParams::tinted(tint)
                    };
                    put(r, Way::Model, z, &p.with_order(order));
                }
                let pane = paint(Color::rgba(20, 220, 60, 90));
                put(r, Way::Model, 0.5, &pane.with_order(glass));
            })
        };
        let by_distance = pools(0, 0, 0);
        assert!(pools(-8, 7, 0) == by_distance, "hw {hw}: near under far");
        assert!(pools(-8, -8, 7) == by_distance, "hw {hw}: under the glass");
        // (Two pools the other way round are another picture.)
        let swapped = frame(&mut r, |r| {
            r.set_water(0.4, &[]);
            put(r, Way::Model, 2.0, &paint(Color::rgb(40, 60, 90)));
            for (z, tint) in [
                (1.0, Color::rgba(240, 60, 30, 150)),
                (0.0, Color::rgba(30, 90, 240, 150)),
            ] {
                let p = ModelParams {
                    water: Some(Water::default()),
                    double_sided: true,
                    ..ModelParams::tinted(tint)
                };
                put(r, Way::Model, z, &p);
            }
        });
        assert_ne!(middle(&swapped), middle(&by_distance), "hw {hw}");
    }
}

/// What ends a batch: whatever comes after is over it, whatever the orders.
/// Changing the light, the lamps or the scissor doesn't.
#[test]
fn an_order_holds_inside_one_batch() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let eye = Camera3 {
        eye: Vec3::new(0.0, 0.0, -5.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    };
    type Between = fn(&mut PcRenderer, &Camera3);
    let cases: [(&str, bool, Between); 6] = [
        ("nothing", true, |_, _| {}),
        ("a light", true, |r, _| {
            r.set_light(&trino_core::Light::DEFAULT)
        }),
        ("a scissor", true, |r, _| r.set_scissor(None)),
        ("a rectangle", false, |r, _| {
            let rect = trino_core::Rect::new(0.0, 0.0, 4.0, 4.0);
            r.fill_rect(rect, Color::WHITE)
        }),
        ("the same camera", false, |r, c| r.set_camera(c)),
        ("the scene's blend", false, |r, _| {
            r.set_linear_blend(Some(&LinearBlend {
                scene: true,
                ..LinearBlend::default()
            }))
        }),
    ];
    let near = paint(Color::rgba(250, 0, 0, 128)).with_order(1);
    let far = paint(Color::rgba(0, 0, 250, 128)).with_order(0);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (what, holds, between) in cases {
            let px = middle(&frame(&mut r, |r| {
                put(r, Way::Model, 0.0, &near);
                between(r, &eye);
                put(r, Way::Model, 1.0, &far);
            }));
            assert_eq!(px[0] > px[2], holds, "{what}, hw {hw}: {px:?}");
        }
    }
}

/// Neither the mark nor the order touches an opaque frame, nor a console
/// profile, whose console has none.
#[test]
fn opaque_draws_and_console_profiles_ignore_them() {
    let _gpu = gpu();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        let native = profile == SimProfile::Native;
        assert_eq!(r.caps().draw_order, native);
        let mut shot = |f: DrawFlags, a: u8| {
            frame(&mut r, |r| {
                for (z, c) in [(0.0, [200, 30, 30]), (1.0, [30, 30, 200])] {
                    let p = ModelParams {
                        flags: if z > 0.0 { f } else { DrawFlags::NONE },
                        ..paint(Color::rgba(c[0], c[1], c[2], a))
                    };
                    r.draw_model_matrix(SHEET, &at(z), Material::VertexLit, &p);
                }
            })
        };
        let order = DrawFlags::NONE.with_order(3);
        assert!(
            shot(order, 255) == shot(DrawFlags::NONE, 255),
            "{profile:?}"
        );
        if !native {
            let marked = order.with(DrawFlags::BLEND);
            assert!(
                shot(marked, 128) == shot(DrawFlags::NONE, 128),
                "{profile:?}"
            );
            assert!(
                shot(marked, 255) == shot(DrawFlags::NONE, 255),
                "{profile:?}"
            );
        }
    }
}

/// The mark is a material's, the order the draw's.
#[test]
fn a_submesh_surface_carries_the_mark_and_not_the_order() {
    let base = ModelParams::DEFAULT.with_order(-3);
    let ink = ModelParams {
        flags: DrawFlags::BLEND.with(DrawFlags::DECAL).with_order(6),
        ..ModelParams::DEFAULT
    };
    let p = SubmeshSurface::of(&ink).over(&base);
    assert!(p.flags.blend() && p.flags.decal());
    assert_eq!(p.order(), -3);
}

/// 256 a frame unless asked; past the limit the frame says which calls it
/// left out, and the next one starts over.
#[test]
fn the_frame_says_which_dynamic_meshes_it_left_out() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (v, i) = sheet();
    let many = |r: &mut PcRenderer, n: u32| {
        frame(r, |r| {
            for _ in 0..n {
                let p = paint(Color::rgb(90, 90, 90));
                r.draw_mesh(&DynamicMesh::new(&v, &i), &at(0.0), &p);
            }
        });
        let s = r.stats();
        (s.dynamic_meshes, s.dynamic_rejected)
    };
    let max = DEFAULT_MESHES_PER_FRAME;
    assert_eq!(many(&mut r, max + 2), (max, 2));
    let d = r.dropped_meshes();
    assert_eq!((d.len(), d[0].call, d[1].call), (2, max, max + 1));
    assert_eq!((d[0].vertices, d[0].triangles), (4, 2));
    assert_eq!(d[0].reason, DropReason::Limit);

    assert_eq!(r.set_dynamic_mesh_limit(700), 700);
    assert_eq!(many(&mut r, 700), (700, 0));
    assert!(r.dropped_meshes().is_empty(), "a new frame");
    assert_eq!(r.set_dynamic_mesh_limit(3), 3);
    assert_eq!(many(&mut r, 100), (3, 97), "all counted");
    assert_eq!(r.dropped_meshes().len(), MAX_DROPS_LISTED);
    assert_eq!(r.set_dynamic_mesh_limit(u32::MAX), MAX_MESHES_PER_FRAME);

    // The others are told apart, and a call that drew counts.
    let bad = [0, 1, 9];
    frame(&mut r, |r| {
        r.draw_mesh(&DynamicMesh::new(&v, &i), &at(0.0), &paint(Color::WHITE));
        r.draw_mesh(&DynamicMesh::new(&v, &bad), &at(0.0), &paint(Color::WHITE));
        let big = vec![v[0]; r.caps().max_dynamic_vertices as usize + 1];
        r.draw_mesh(&DynamicMesh::new(&big, &i), &at(0.0), &paint(Color::WHITE));
    });
    let why: Vec<_> = r
        .dropped_meshes()
        .iter()
        .map(|d| (d.call, d.reason))
        .collect();
    assert_eq!(why, [(1, DropReason::Invalid), (2, DropReason::Vertices)]);

    // A console's profile grants none.
    if let Some(mut r) = renderer(SimProfile::N64) {
        assert_eq!(r.set_dynamic_mesh_limit(700), 0);
        assert_eq!(many(&mut r, 2), (0, 2));
        assert_eq!(r.dropped_meshes()[0].reason, DropReason::Vertices);
    }
}

/// Past the default limit every mesh still draws its own vertices, on both
/// paths, blended and ordered: 600 tiles are the picture of one mesh with all
/// of them.
#[test]
fn six_hundred_direct_meshes_keep_their_vertices() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (cols, n) = (30, 600usize);
    let normal = Vec3::new(0.0, 0.0, -1.0);
    let tile = |k: usize| {
        let (x, y) = ((k % cols) as f32, (k / cols) as f32);
        let c = Color::rgb((k % 251) as u8, (k * 7 % 256) as u8, (k / 3) as u8);
        [(0.1, 0.1), (0.1, 0.9), (0.9, 0.9), (0.9, 0.1)].map(|(u, v)| {
            let p = Vec3::new((x + u) * 0.2 - 3.0, (y + v) * 0.2 - 2.0, 0.0);
            DynVertex::new(p, normal, c)
        })
    };
    let quad = [0u16, 1, 2, 0, 2, 3];
    let all: Vec<DynVertex> = (0..n).flat_map(tile).collect();
    let indices: Vec<u16> = (0..n as u16)
        .flat_map(|k| quad.map(|i| k * 4 + i))
        .collect();
    assert_eq!(r.set_dynamic_mesh_limit(n as u32), n as u32);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for p in [paint(Color::WHITE), blended(Color::WHITE)] {
            let want = frame(&mut r, |r| {
                r.draw_mesh(&DynamicMesh::new(&all, &indices), &at(0.0), &p)
            });
            let got = frame(&mut r, |r| {
                for k in 0..n {
                    let p = p.with_order((k % 16) as i8 - 8);
                    r.draw_mesh(&DynamicMesh::new(&tile(k), &quad), &at(0.0), &p);
                }
            });
            assert!(got == want, "hw {hw}, {:?}", p.flags);
            let s = r.stats();
            assert_eq!((s.dynamic_meshes, s.dynamic_rejected), (600, 0));
            assert_eq!(s.tnl.pc_gpu_draws, if hw { 600 } else { 0 });
        }
    }
}

/// The limit counts every mesh that passed, whichever way its vertices went:
/// to the GPU, into a late blob, or nowhere (out of the view). What is left
/// out is named by its call and leaves no pixel; the next frame starts over.
#[test]
fn the_limit_counts_direct_and_late_meshes_alike() {
    let _gpu = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    assert_eq!(r.set_dynamic_mesh_limit(4), 4);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let four = |r: &mut PcRenderer| {
            put(r, Way::Dynamic, 0.4, &blended(Color::rgb(10, 90, 200)));
            put(r, Way::DynamicFinned, 0.2, &paint(Color::rgb(200, 40, 30)));
            put(r, Way::Dynamic, -90.0, &paint(Color::WHITE)); // behind the eye
            let glass = paint(Color::rgba(20, 220, 60, 90));
            put(r, Way::Dynamic, 0.6, &glass.with_order(2));
        };
        let want = frame(&mut r, four);
        assert!(r.dropped_meshes().is_empty());
        assert_eq!(r.stats().dynamic_meshes, 4, "hw {hw}");
        let got = frame(&mut r, |r| {
            four(r);
            let late = blended(Color::rgb(255, 0, 255)).with_order(7);
            put(r, Way::Dynamic, -1.0, &late);
            put(r, Way::DynamicFinned, -1.0, &late);
        });
        assert!(got == want, "hw {hw}: the dropped ones left no pixel");
        let why: Vec<_> = (r.dropped_meshes().iter())
            .map(|d| (d.call, d.reason))
            .collect();
        assert_eq!(why, [(4, DropReason::Limit), (5, DropReason::Limit)]);
        let s = r.stats();
        assert_eq!((s.dynamic_meshes, s.dynamic_rejected), (4, 2));
        assert!(frame(&mut r, four) == want, "hw {hw}: the next frame");
    }
}
