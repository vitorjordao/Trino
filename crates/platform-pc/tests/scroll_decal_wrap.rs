//! Texture scroll, decals and clamped textures (issue #186, ADR 0066) on
//! the PC renderer. A scrolled draw is, byte for byte, the frame of a mesh
//! whose coordinates were baked that far along, on both T&L paths and on
//! the console profiles; a clock with nothing scrolling changes no byte; a
//! mark in its surface's plane keeps every pixel at 1, 10 and 50 m; a
//! clamped texture shows none of its opposite edge. Evidence PNGs in
//! `target/evidence/scroll-decal-wrap`. GPU-gated like the goldens.

use std::path::{Path, PathBuf};

use trino_core::layers::{LayerBlend, SurfaceLayer, SurfaceLayers};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Blend, Color, DetailTexture, DrawFlags, DynVertex, DynamicMesh, Fog, Instance, LocalLight,
    Mat34, Material, ModelId, ModelParams, Renderer, Shading, SpriteId, SubmeshSurface, TexFilter,
    UvScroll, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const CARD: ModelId = ModelId(0x1871);
/// The card with its coordinates [`SHIFT`] further along.
const MOVED: ModelId = ModelId(0x1872);
const SURFACE: ModelId = ModelId(0x1873);
const MARK: ModelId = ModelId(0x1874);
/// The card with coordinates past its edges, −0.5 to 1.5.
const WIDE: ModelId = ModelId(0x1875);
const TILES: SpriteId = SpriteId(0x1876);
const GLASS: SpriteId = SpriteId(0x1877);
const EDGES: SpriteId = SpriteId(0x1878);
/// All white. Its id is past [`GLASS`]'s: a batch draws its opaque triangles
/// by texture, so a glass taken for opaque goes before a wall of this one.
const PLAIN: SpriteId = SpriteId(0x1879);
const W: u32 = 320;
const H: u32 = 180;

/// A scroll and a time that give [`SHIFT`], exact in the coordinates' floats.
const SCROLL: UvScroll = UvScroll([256, -512]);
const TIME: f32 = 1.5;
const SHIFT: Vec2 = Vec2::new(0.375, 0.25);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
            r.set_hw_tnl(true);
            upload(&mut r);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn evidence(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/scroll-decal-wrap")
        .join(format!("{name}.png"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// A `side` meters square of `cells` × `cells` around `at` in the plane of
/// `u`, `v`, its coordinates `uv0` to `uv0 + span`.
fn sheet(at: Vec3, [u, v]: [Vec3; 2], side: f32, cells: u16, uv0: Vec2, span: f32) -> Vec<u8> {
    let (mut vs, mut is) = (Vec::new(), Vec::new());
    let n = Vec3::new(0.0, 0.0, -1.0);
    for y in 0..=cells {
        for x in 0..=cells {
            let (a, b) = (x as f32 / cells as f32, y as f32 / cells as f32);
            let p = at + u * ((a - 0.5) * side) + v * ((b - 0.5) * side);
            vs.push(DynVertex {
                uv: uv0 + Vec2::new(a, b) * span,
                ..DynVertex::new(p, n, Color::rgb(230, 210, 250))
            });
        }
    }
    for y in 0..cells {
        for x in 0..cells {
            let a = y * (cells + 1) + x;
            let (b, c) = (a + 1, a + cells + 1);
            is.extend_from_slice(&[a, c + 1, b, a, c, c + 1]);
        }
    }
    let mesh = DynamicMesh::new(&vs, &is).textured(TILES);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

fn upload(r: &mut PcRenderer) {
    let card = |uv0, span| sheet(Vec3::ZERO, [X, Y], 1.0, 4, uv0, span);
    r.upload_mesh(CARD, card(Vec2::ZERO, 2.0));
    r.upload_mesh(MOVED, card(SHIFT, 2.0));
    r.upload_mesh(WIDE, card(Vec2::new(-0.5, -0.5), 2.0));
    // Sixteen texels across that no shift under a repeat repeats.
    let texels = |alpha: bool| -> Vec<u8> {
        (0..256u32)
            .flat_map(|i| {
                let (x, y) = (i % 16, i / 16);
                let a = if alpha { 40 + x * 12 } else { 255 };
                [x * 17, y * 17, (x * 7 + y * 13) % 16 * 17, a].map(|v| v as u8)
            })
            .collect()
    };
    r.upload_sprite(TILES, 16, 16, &texels(false));
    r.upload_sprite(GLASS, 16, 16, &texels(true));
    // Red at the left and top edges, blue at the right and bottom ones.
    let edges: Vec<u8> = (0..256u32)
        .flat_map(|i| match (i % 16, i / 16) {
            (0, _) | (_, 0) => [255, 0, 0, 255],
            (15, _) | (_, 15) => [0, 0, 255, 255],
            _ => [0, 255, 0, 255],
        })
        .collect();
    r.upload_sprite(EDGES, 16, 16, &edges);
    r.upload_sprite(PLAIN, 8, 8, &[255; 256]);
}

const SUN: Light = Light {
    dir: Vec3::new(0.0, -0.2, 1.0),
    ambient: 0.4,
    color: Color::WHITE,
    ambient_color: Color::WHITE,
    fog: Fog::NONE,
    ..Light::DEFAULT
};

fn at(x: f32, y: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(
        Vec3::new(0.2, 0.3, 0.0),
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(x, y, 0.0),
    )
}

fn begin(r: &mut PcRenderer, light: &Light) {
    r.begin_frame(Color::rgb(10, 20, 30));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -3.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(light);
}

fn finish(r: &mut PcRenderer) -> Vec<u8> {
    r.end_frame();
    r.read_offscreen()
}

/// Every kind of textured draw: opaque, lit per pixel, translucent, added,
/// flat, unlit with a glow, with a detail layer, layered, with relief.
fn kinds(r: &mut PcRenderer) -> Vec<(&'static str, ModelParams)> {
    static SET: SurfaceLayers =
        SurfaceLayers::new(EDGES, 1.0).with(0, SurfaceLayer::new(GLASS, 3.0, LayerBlend::Multiply));
    static RELIEF: SurfaceLayers = SurfaceLayers::new(EDGES, 1.0)
        .with(
            0,
            SurfaceLayer::new(GLASS, 2.0, LayerBlend::Height { sharpness: 128 }),
        )
        .with_relief(20);
    let base = ModelParams {
        texture: Some(TILES),
        filter: TexFilter::Bilinear,
        ..ModelParams::DEFAULT
    };
    vec![
        ("plain", base),
        (
            "point",
            ModelParams {
                filter: TexFilter::Point,
                ..base
            },
        ),
        (
            "lit",
            ModelParams {
                gloss: 90,
                metal: 120,
                ..base
            },
        ),
        (
            "glass",
            ModelParams {
                texture: Some(GLASS),
                ..base
            },
        ),
        (
            "tint",
            ModelParams {
                tint: Color::rgba(255, 200, 255, 120),
                ..base
            },
        ),
        (
            "add",
            ModelParams {
                blend: Blend::Add,
                ..base
            },
        ),
        (
            "flat",
            ModelParams {
                shading: Shading::Flat,
                ..base
            },
        ),
        (
            "glow",
            ModelParams {
                shading: Shading::Unlit,
                emissive: Color::rgb(60, 20, 0),
                emissive_strength: trino_core::EmissiveStrength::new(3.0),
                ..base
            },
        ),
        (
            "detail",
            ModelParams {
                detail: Some(DetailTexture::new(EDGES, 2)),
                ..base
            },
        ),
        (
            "layers",
            ModelParams {
                layers: r.surface_layers(&SET),
                ..base
            },
        ),
        (
            "relief",
            ModelParams {
                layers: r.surface_layers(&RELIEF),
                ..base
            },
        ),
        (
            "decal",
            ModelParams {
                flags: DrawFlags::DECAL,
                ..base
            },
        ),
    ]
}

fn place(i: usize) -> Mat34 {
    at(i as f32 % 4.0 * 1.15 - 1.7, (i / 4) as f32 * 1.1 - 1.1)
}

/// Every kind, `model` drawn with `edit`ed params at the clock `time`.
fn all(
    r: &mut PcRenderer,
    kinds: &[(&str, ModelParams)],
    model: ModelId,
    light: &Light,
    time: Option<f32>,
    edit: impl Fn(ModelParams) -> ModelParams,
) -> Vec<u8> {
    begin(r, light);
    r.set_local_lights(&[LocalLight::point(
        Vec3::new(1.0, 0.4, -0.8),
        Color::rgb(255, 200, 120),
        1.6,
    )]);
    if let Some(t) = time {
        r.set_water(t, &[]);
    }
    for (i, (_, p)) in kinds.iter().enumerate() {
        r.draw_model_matrix(model, &place(i), Material::VertexLit, &edit(*p));
    }
    finish(r)
}

fn scrolling(p: ModelParams) -> ModelParams {
    ModelParams {
        uv_scroll: SCROLL,
        ..p
    }
}

fn foggy() -> Light {
    Light {
        fog: Fog {
            color: Color::rgb(80, 90, 120),
            near: 1.0,
            far: 8.0,
        },
        ..SUN
    }
}

fn worst(a: &[u8], b: &[u8]) -> (u8, usize) {
    let d = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    (d.clone().max().unwrap(), d.filter(|d| *d > 0).count())
}

#[test]
fn a_scrolled_draw_is_the_frame_of_coordinates_baked_that_far() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let kinds = kinds(&mut r);
    for (fog, light) in [("clear", SUN), ("fog", foggy())] {
        for (hw, path) in [(true, "gpu"), (false, "cpu")] {
            r.set_hw_tnl(hw);
            let baked = all(&mut r, &kinds, MOVED, &light, None, |p| p);
            let moved = all(&mut r, &kinds, CARD, &light, Some(TIME), scrolling);
            let still = all(&mut r, &kinds, CARD, &light, None, |p| p);
            evidence(&format!("scroll_{fog}_{path}"), W, H, &moved);
            assert_eq!(worst(&baked, &moved), (0, 0), "{fog}, {path}");
            assert!(worst(&still, &moved).1 > 10_000, "{fog}, {path}: it moved");
        }
        r.set_hw_tnl(true);
        // The two paths, with everything moving.
        let d = tnl_oracle::compare(&mut r, |r| {
            all(r, &kinds, CARD, &light, Some(TIME), scrolling)
        });
        if let Some(d) = d {
            // A texture with alpha keeps its draw on the CPU path.
            assert_eq!(d.gpu_draws, kinds.len() as u32 - 1);
            d.assert_within(fog);
            println!("{fog}: {d}");
        }
    }
}

/// Every texture of a material goes on where it was when the base's repeat
/// starts again: layers at a broken scale, turned, a control wider than a
/// repeat, the untiled second sample. A step of 1/4096 of a repeat may not
/// move a color more across the turn than in the middle, on either path,
/// seconds or hours in.
#[test]
fn no_material_jumps_where_a_repeat_ends() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // A soft texture that repeats without a seam: what moves is the scroll.
    let soft: Vec<u8> = (0..4096u32)
        .flat_map(|i| {
            let turn = |v: u32| v as f32 / 64.0 * core::f32::consts::TAU;
            let (x, y) = (turn(i % 64), turn(i / 64));
            [x.sin(), y.cos(), (x + y).sin(), (x - y).cos()].map(|v| (128.0 + 120.0 * v) as u8)
        })
        .collect();
    const SOFT: SpriteId = SpriteId(0x1879);
    const WAVES: SpriteId = SpriteId(0x187A);
    let opaque: Vec<u8> = soft
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|c| [c[0], c[1], c[2], 255])
        .collect();
    r.upload_sprite(SOFT, 64, 64, &opaque);
    r.upload_sprite(WAVES, 64, 64, &soft);
    let layer = |scale| SurfaceLayer::new(WAVES, scale, LayerBlend::Overlay);
    let bare = SurfaceLayers::new(SurfaceLayers::NO_MASK, 1.0);
    let height = LayerBlend::Height { sharpness: 60 };
    let sets = [
        ("layer x3", bare.with(0, layer(3.0))),
        ("layer x2.5", bare.with(0, layer(2.5))),
        ("turned layer", bare.with(0, layer(1.0).turned(0.13))),
        (
            "control over 4",
            SurfaceLayers::new(WAVES, 4.0).with(1, SurfaceLayer::new(WAVES, 1.0, height)),
        ),
        ("untiled", SurfaceLayers::new(WAVES, 7.0).untiled()),
        (
            "all of it",
            SurfaceLayers::new(WAVES, 5.5)
                .with(0, SurfaceLayer::new(WAVES, 0.37, height).turned(0.4))
                .with(1, layer(1.7))
                .with(2, SurfaceLayer::new(WAVES, 2.2, LayerBlend::Multiply))
                .untiled()
                .with_relief(15),
        ),
    ];
    let base = ModelParams {
        texture: Some(SOFT),
        filter: TexFilter::Bilinear,
        ..ModelParams::DEFAULT
    };
    let mut materials = vec![
        ("plain", base),
        (
            "detail",
            ModelParams {
                detail: Some(DetailTexture::new(SOFT, 2)),
                ..base
            },
        ),
    ];
    for (name, set) in &sets {
        let layers = r.surface_layers(set);
        materials.push((name, ModelParams { layers, ..base }));
    }
    println!("material, path: (most, mean) a color moves mid-repeat / where it ends");
    for (name, p) in &materials {
        for (hw, path) in [(true, "gpu"), (false, "cpu")] {
            r.set_hw_tnl(hw);
            let mut frame = |model, scroll, t: Option<f32>| {
                begin(&mut r, &SUN);
                if let Some(t) = t {
                    r.set_water(t, &[]);
                }
                let uv_scroll = scroll;
                let p = ModelParams { uv_scroll, ..*p };
                r.draw_model_matrix(model, &at(0.0, 0.0), Material::VertexLit, &p);
                finish(&mut r)
            };
            // (Rate, a step of 1/4096 repeat, the seconds of a repeat's end.)
            // An `f32` clock steps by 1/1024 s three hours in: a quarter of
            // a repeat a second takes that step to 1/4096 there too.
            for (rate, step, end) in [
                ([256, 0], 1.0 / 1024.0, 4.0f32),
                ([0, -256], 1.0 / 1024.0, 12.0),
                ([256, 256], 1.0 / 1024.0, 10800.0),
                ([8192, -4096], 1.0 / 32768.0, 101.0),
            ] {
                let scroll = UvScroll(rate);
                let mut step_at = |t: f32| {
                    assert!(t - step < t);
                    let (a, b) = (
                        frame(CARD, scroll, Some(t - step)),
                        frame(CARD, scroll, Some(t)),
                    );
                    let moved = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b) as f32);
                    (worst(&a, &b).0, moved.sum::<f32>() / a.len() as f32)
                };
                assert_eq!(scroll.offset(end), [0, 0], "a repeat ends at {end} s");
                let half = 512.0 / rate[0].max(-rate[1]) as f32;
                // The most over sixteen places of a repeat, none its end:
                // how far one step moves a color changes along the picture.
                let mid = (1..=16).map(|k| step_at(end + half * k as f32 * 2.0 / 17.0));
                let mid = mid.fold((0, 0.0f32), |m, s| (m.0.max(s.0), m.1.max(s.1)));
                let turn = step_at(end);
                println!("{name}, {path}, {rate:?} at {end} s: {mid:.3?} / {turn:.3?}");
                // One pixel may differ by a software sampler's rounding (9
                // against 7 on lavapipe); a jump moves the whole picture.
                assert!(
                    turn.0 <= mid.0.max(3) * 2 && turn.1 <= mid.1 * 1.25 + 0.002,
                    "{name}, {path}: {turn:?}, {mid:?} mid"
                );
                assert!(
                    mid.0 < 12,
                    "{name}, {path}: {mid:?}: the step is a small one"
                );
            }
            // And it is the picture of coordinates baked that far, whole
            // repeats and all (what the scroll means), not only a smooth one.
            r.upload_mesh(
                MARK,
                sheet(Vec3::ZERO, [X, Y], 1.0, 4, Vec2::new(3.375, -2.75), 2.0),
            );
            let mut frame = |model, scroll, t| {
                begin(&mut r, &SUN);
                r.set_water(t, &[]);
                let uv_scroll = scroll;
                let p = ModelParams { uv_scroll, ..*p };
                r.draw_model_matrix(model, &at(0.0, 0.0), Material::VertexLit, &p);
                finish(&mut r)
            };
            let far = frame(MARK, UvScroll::NONE, 0.0);
            let moved = frame(CARD, UvScroll([3456, -2816]), 1.0);
            let d = worst(&far, &moved).0;
            assert!(d <= 2, "{name}, {path}: {d} from the baked coordinates");
        }
    }
}

/// Two clocks in one frame, copies, and the frame after: each draw's layers
/// follow its own clock.
#[test]
fn draws_of_one_material_keep_their_own_clocks() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    static SET: SurfaceLayers = SurfaceLayers::new(SurfaceLayers::NO_MASK, 1.0)
        .with(0, SurfaceLayer::new(GLASS, 2.5, LayerBlend::Multiply));
    let p = ModelParams {
        texture: Some(TILES),
        filter: TexFilter::Bilinear,
        uv_scroll: UvScroll::new(1.0, 0.0),
        layers: r.surface_layers(&SET),
        ..ModelParams::DEFAULT
    };
    let (a, b) = (at(-0.8, 0.0), at(0.8, 0.0));
    let half = |img: &[u8], right: bool| -> Vec<u8> {
        let rows = img.as_chunks::<{ W as usize * 4 }>().0.iter();
        rows.flat_map(|row| {
            let (l, r) = row.split_at(W as usize * 2);
            if right { r } else { l }.to_vec()
        })
        .collect()
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut frame = |draws: &[(f32, &Mat34)], copies: bool| {
            begin(&mut r, &SUN);
            for (t, m) in draws {
                r.set_water(*t, &[]);
                if copies {
                    r.draw_model_instances(CARD, &[Instance::new(**m)], &p);
                } else {
                    r.draw_model_matrix(CARD, m, Material::VertexLit, &p);
                }
            }
            finish(&mut r)
        };
        let left = half(&frame(&[(1.25, &a)], false), false);
        let right = half(&frame(&[(2.25, &b)], false), true);
        assert_ne!(
            left,
            half(&frame(&[(2.25, &a)], false), false),
            "a layer ×2.5"
        );
        for copies in [false, true] {
            for _ in 0..2 {
                let both = frame(&[(1.25, &a), (2.25, &b)], copies);
                assert!(half(&both, false) == left, "hw {hw}, copies {copies}");
                assert!(half(&both, true) == right, "hw {hw}, copies {copies}");
            }
        }
    }
}

/// A texture with alpha blends whether it repeats or stops at its edges:
/// inside its edges the two are one picture, what is behind it shows, and it
/// hides nothing drawn after it.
#[test]
fn clamped_glass_blends_like_repeating_glass() {
    let _g = gpu();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        // Coordinates two texels inside: the wrap decides nothing.
        r.upload_mesh(
            MARK,
            sheet(Vec3::ZERO, [X, Y], 1.0, 4, Vec2::new(0.125, 0.125), 0.75),
        );
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for filter in [TexFilter::Point, TexFilter::Bilinear] {
                let mut frame = |flags, behind: Option<Color>| {
                    begin(&mut r, &SUN);
                    let glass = ModelParams {
                        shading: Shading::Unlit,
                        texture: Some(GLASS),
                        filter,
                        flags,
                        ..ModelParams::DEFAULT
                    };
                    // The glass first: drawn as opaque it would write its
                    // depth over what comes next.
                    r.draw_model_matrix(MARK, &at(0.0, 0.0), Material::VertexLit, &glass);
                    if let Some(tint) = behind {
                        let wall = ModelParams {
                            tint,
                            shading: Shading::Unlit,
                            texture: Some(PLAIN),
                            ..ModelParams::DEFAULT
                        };
                        let back = Mat34::from_rotation_scale_translation(
                            Vec3::ZERO,
                            Vec3::new(4.0, 4.0, 1.0),
                            Vec3::new(0.0, 0.0, 1.0),
                        );
                        r.draw_model_matrix(CARD, &back, Material::VertexLit, &wall);
                    }
                    finish(&mut r)
                };
                let what = format!("{profile:?} {filter:?} hw {hw}");
                let red = Some(Color::rgb(255, 0, 0));
                let clamped = frame(DrawFlags::CLAMP, red);
                assert_eq!(
                    worst(&clamped, &frame(DrawFlags::NONE, red)),
                    (0, 0),
                    "{what}"
                );
                // The N64 look keeps one bit of a texture's alpha: a texel
                // covers or it doesn't.
                let (w, h) = match profile {
                    SimProfile::Native => (W, H),
                    SimProfile::N64 => continue,
                    _ => (400, 240),
                };
                let other = frame(DrawFlags::CLAMP, Some(Color::rgb(0, 0, 255)));
                let i = ((h / 2 * w + w / 2) * 4) as usize;
                assert!(
                    clamped[i] > other[i] + 30 && other[i + 2] > clamped[i + 2] + 30,
                    "{what}: the wall shows through: {:?} {:?}",
                    &clamped[i..i + 3],
                    &other[i..i + 3]
                );
            }
        }
    }
}

#[test]
fn a_clock_with_nothing_scrolling_changes_no_byte() {
    let _g = gpu();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        let kinds = kinds(&mut r);
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let off = all(&mut r, &kinds, CARD, &SUN, None, |p| p);
            let on = all(&mut r, &kinds, CARD, &SUN, Some(7.3), |p| p);
            assert_eq!(worst(&off, &on), (0, 0), "{profile:?}, hw {hw}");
            // And a scroll whose clock the game never set stands still.
            let stopped = all(&mut r, &kinds, CARD, &SUN, None, scrolling);
            assert_eq!(worst(&off, &stopped), (0, 0), "{profile:?}, hw {hw}");
        }
    }
}

#[test]
fn the_console_profiles_scroll_by_the_same_offset() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        let kinds = kinds(&mut r);
        let baked = all(&mut r, &kinds, MOVED, &SUN, None, |p| p);
        let moved = all(&mut r, &kinds, CARD, &SUN, Some(TIME), scrolling);
        assert_eq!(worst(&baked, &moved), (0, 0), "{profile:?}");
        let still = all(&mut r, &kinds, CARD, &SUN, None, |p| p);
        assert!(worst(&still, &moved).1 > 10_000, "{profile:?}: it moved");
    }
}

#[test]
fn copies_carry_the_scroll_and_submeshes_the_calls() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let p = ModelParams {
        texture: Some(TILES),
        ..scrolling(ModelParams::DEFAULT)
    };
    let places = [at(-1.0, 0.0), at(0.4, 0.5), at(0.2, -0.7)];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut frame = |f: &dyn Fn(&mut PcRenderer)| {
            begin(&mut r, &SUN);
            r.set_water(TIME, &[]);
            f(&mut r);
            finish(&mut r)
        };
        let one_by_one = frame(&|r| {
            for m in &places {
                r.draw_model_matrix(CARD, m, Material::VertexLit, &p);
            }
        });
        let copies = frame(&|r| {
            r.draw_model_instances(CARD, &places.map(Instance::new), &p);
        });
        assert_eq!(worst(&one_by_one, &copies), (0, 0), "hw {hw}");
        // A surface per submesh keeps the call's scroll.
        let surfaces = frame(&|r| {
            for m in &places {
                r.draw_model_submeshes(CARD, m, Material::VertexLit, &p, &[SubmeshSurface::of(&p)]);
            }
        });
        assert_eq!(worst(&one_by_one, &surfaces), (0, 0), "hw {hw}");
        let clamped = SubmeshSurface {
            flags: DrawFlags::CLAMP,
            ..SubmeshSurface::of(&p)
        };
        let clamped = frame(&|r| {
            for m in &places {
                r.draw_model_submeshes(CARD, m, Material::VertexLit, &p, &[clamped]);
            }
        });
        assert!(worst(&one_by_one, &clamped).1 > 1000, "hw {hw}: its wrap");
    }
}

/// Pixels of `rgba` that are the mark's (red over white).
fn red(rgba: &[u8]) -> Vec<bool> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|c| c[0] > 150 && c[1] < 90)
        .collect()
}

#[test]
fn a_coplanar_decal_keeps_every_pixel_at_1_10_and_50_m() {
    let _g = gpu();
    let unlit = |tint, flags| ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        texture: Some(SpriteId(1)),
        tint,
        flags,
        ..ModelParams::DEFAULT
    };
    let white = unlit(Color::WHITE, DrawFlags::NONE);
    for (profile, size) in [
        (SimProfile::Native, (320, 180)),
        (SimProfile::Native, (1280, 720)),
        (SimProfile::N64, (320, 240)),
        (SimProfile::N3ds, (400, 240)),
    ] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        if profile == SimProfile::Native {
            r.set_internal_size(size.0, size.1);
        }
        let mut fought = 0;
        for d in [1.0f32, 10.0, 50.0] {
            for (name, plane, eye) in [
                ("floor", [X, Z], Vec3::new(0.13, 1.6 + d * 0.06, 0.0)),
                ("low", [X, Z], Vec3::new(0.13, 0.5 + d * 0.02, 0.0)),
                ("wall", [X, Y], Vec3::new(0.31, 0.17, 0.0)),
                ("aside", [Z, Y], Vec3::new(1.1 + d * 0.05, 0.4, 0.0)),
            ] {
                for turn in [0.0f32, 0.41] {
                    let (s, c) = turn.sin_cos();
                    let [u, v] = plane;
                    let at = Vec3::new(0.0, 0.0, d);
                    let side = 0.6 + d * if v == Z { 0.25 } else { 0.08 };
                    let sheet = |plane, side, cells| sheet(at, plane, side, cells, Vec2::ZERO, 1.0);
                    r.upload_mesh(SURFACE, sheet(plane, side * 7.0, 3));
                    r.upload_mesh(MARK, sheet([u * c + v * s, v * c - u * s], side, 1));
                    for hw in [true, false] {
                        r.set_hw_tnl(hw);
                        let mut frame = |under: bool, flags| {
                            r.begin_frame(Color::BLACK);
                            r.set_camera(&Camera3 {
                                eye,
                                target: at,
                                fov_y: 60f32.to_radians(),
                                ..Camera3::DEFAULT
                            });
                            r.set_light(&SUN);
                            let m = Mat34::IDENTITY;
                            // The mark first: drawn last it would win ties.
                            let mark = unlit(Color::rgb(255, 30, 30), flags);
                            r.draw_model_matrix(MARK, &m, Material::VertexLit, &mark);
                            if under {
                                r.draw_model_matrix(SURFACE, &m, Material::VertexLit, &white);
                            }
                            finish(&mut r)
                        };
                        // MSAA mixes the rim's pixels with what is under
                        // them: only those the mark fills count.
                        let alone = frame(false, DrawFlags::DECAL);
                        let over = frame(true, DrawFlags::DECAL);
                        let plain = frame(true, DrawFlags::NONE);
                        let what = format!("{profile:?} {size:?} {name} {d} m {turn} hw {hw}");
                        if d == 10.0 && turn > 0.0 && hw {
                            let (w, h) = size;
                            evidence(&format!("decal_{profile:?}_{w}_{name}_on"), w, h, &over);
                            evidence(&format!("decal_{profile:?}_{w}_{name}_off"), w, h, &plain);
                        }
                        let full = alone.as_chunks::<4>().0.iter().map(|c| c[0] > 210);
                        let full: Vec<bool> = full.collect();
                        let n = full.iter().filter(|f| **f).count();
                        let lost = |img: &[u8]| {
                            let r = red(img);
                            full.iter().zip(&r).filter(|(f, r)| **f && !**r).count()
                        };
                        assert!(n > 10, "{what}: {n} pixels");
                        assert_eq!(lost(&over), 0, "{what}: of {n}");
                        fought += lost(&plain);
                    }
                }
            }
        }
        println!("{profile:?} {size:?}: {fought} pixels lost without the flag");
        assert!(fought > 1000, "{profile:?}: the scene does fight");
    }
}

/// A wall a hair off facing the camera: its slope moves a decal by less than
/// a step of the depth buffer, so the fixed steps alone hold the mark over
/// what the two meshes' corners round apart.
#[test]
fn a_decal_on_a_wall_that_nearly_faces_the_camera_keeps_every_pixel() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let unlit = |tint, flags| ModelParams {
        shading: Shading::Unlit,
        texture: Some(PLAIN),
        double_sided: true,
        tint,
        flags,
        ..ModelParams::DEFAULT
    };
    r.upload_mesh(SURFACE, sheet(Vec3::ZERO, [X, Y], 7.0, 3, Vec2::ZERO, 1.0));
    let (s, c) = 0.41f32.sin_cos();
    let turned = [X * c + Y * s, Y * c - X * s];
    r.upload_mesh(MARK, sheet(Vec3::ZERO, turned, 1.0, 1, Vec2::ZERO, 1.0));
    let mut fought = 0;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for d in [3.0f32, 10.0, 30.0] {
            for tilt in [0.0005f32, 0.002, 0.005, 0.01] {
                let m = Mat34::from_rotation_scale_translation(
                    Vec3::new(tilt, tilt * 0.7, 0.0),
                    Vec3::ONE * (d * 0.3),
                    Vec3::new(0.013, 0.021, d),
                );
                let mut frame = |under: bool, flags| {
                    r.begin_frame(Color::BLACK);
                    r.set_camera(&Camera3 {
                        eye: Vec3::ZERO,
                        target: Z,
                        fov_y: 60f32.to_radians(),
                        ..Camera3::DEFAULT
                    });
                    let mark = unlit(Color::rgb(255, 30, 30), flags);
                    r.draw_model_matrix(MARK, &m, Material::VertexLit, &mark);
                    if under {
                        let white = unlit(Color::WHITE, DrawFlags::NONE);
                        r.draw_model_matrix(SURFACE, &m, Material::VertexLit, &white);
                    }
                    finish(&mut r)
                };
                let alone = frame(false, DrawFlags::DECAL);
                let (over, plain) = (frame(true, DrawFlags::DECAL), frame(true, DrawFlags::NONE));
                let lost = |img: &[u8]| {
                    let r = red(img);
                    alone
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(&r)
                        .filter(|(c, r)| c[0] > 210 && !**r)
                        .count()
                };
                assert_eq!(lost(&over), 0, "hw {hw} {d} m, tilt {tilt}");
                fought += lost(&plain);
            }
        }
    }
    assert!(fought > 1000, "the scene does fight: {fought}");
}

#[test]
fn a_clamped_texture_stops_at_its_edges_on_every_look() {
    let _g = gpu();
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut frame = |filter, flags| {
                r.begin_frame(Color::BLACK);
                r.set_camera(&Camera3 {
                    eye: Vec3::new(0.0, 0.0, -1.2),
                    target: Vec3::ZERO,
                    fov_y: 60f32.to_radians(),
                    ..Camera3::DEFAULT
                });
                r.set_light(&SUN);
                let p = ModelParams {
                    shading: Shading::Unlit,
                    double_sided: true,
                    texture: Some(EDGES),
                    filter,
                    flags,
                    ..ModelParams::DEFAULT
                };
                r.draw_model_matrix(WIDE, &Mat34::IDENTITY, Material::VertexLit, &p);
                finish(&mut r)
            };
            for filter in [TexFilter::Point, TexFilter::Bilinear] {
                let clamped = frame(filter, DrawFlags::CLAMP);
                let tiled = frame(filter, DrawFlags::NONE);
                let (w, h) = match profile {
                    SimProfile::Native => (W, H),
                    SimProfile::N64 => (320, 240),
                    _ => (400, 240),
                };
                evidence(
                    &format!("clamp_{profile:?}_{filter:?}_{hw}"),
                    w,
                    h,
                    &clamped,
                );
                // The quarter turned left of the picture holds the left
                // edge's color, the right one the right's: no green, and
                // not the other edge's.
                let px = |img: &[u8], x: f32| {
                    let y = h / 2 + 7;
                    // The card is 1 m wide at 1.2 m: `h / (1.2 · 2 tan 30°)`
                    // pixels, its coordinates −0.5 to 1.5.
                    let wide = h as f32 / (1.2 * 2.0 * 30f32.to_radians().tan());
                    let x = (w as f32 / 2.0 + (x - 0.5) * wide / 2.0) as u32;
                    let i = ((y * w + x) * 4) as usize;
                    [img[i], img[i + 1], img[i + 2]]
                };
                let what = format!("{profile:?} {filter:?} hw {hw}");
                let mut greens = 0;
                for k in 1..9 {
                    let past = k as f32 * 0.05;
                    let (a, b) = (px(&clamped, -past), px(&clamped, 1.0 + past));
                    let is =
                        |c: [u8; 3], on: usize| c[on] > 120 && (0..3).all(|i| i == on || c[i] < 30);
                    assert!(
                        is(a, 0) != is(a, 2) && is(b, 0) != is(b, 2),
                        "{what}: {a:?} {b:?}"
                    );
                    assert_ne!(is(a, 0), is(b, 0), "{what}: one edge each side");
                    greens += (px(&tiled, -past)[1] > 120) as u32;
                }
                assert!(greens > 4, "{what}: it tiles without the flag");
                // Inside, away from the edges, the two are one picture.
                assert_eq!(px(&clamped, 0.5), px(&tiled, 0.5), "{what}");
            }
        }
    }
}

/// What the fields cost a frame of 400 textured draws at 1080p: five pairs,
/// alternating which goes first. Run it alone, built with `--release`:
/// `cargo test --release -p trino-platform-pc --test scroll_decal_wrap --
/// --ignored --nocapture cost`.
#[test]
#[ignore = "a measurement"]
fn cost_of_the_fields_per_draw() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(1920, 1080);
    let plain = ModelParams {
        texture: Some(TILES),
        ..ModelParams::DEFAULT
    };
    const DRAWS: usize = 400;
    let block = |r: &mut PcRenderer, p: &ModelParams| {
        const FRAMES: u32 = 16;
        let mut cpu = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        for f in 0..FRAMES {
            let t = std::time::Instant::now();
            begin(r, &SUN);
            r.set_water(f as f32 / 60.0, &[]);
            for i in 0..DRAWS {
                let m = at((i % 25) as f32 * 0.2 - 2.4, (i / 25) as f32 * 0.2 - 1.6);
                r.draw_model_matrix(CARD, &m, Material::VertexLit, p);
            }
            r.end_frame();
            cpu += t.elapsed();
        }
        r.read_offscreen(); // waits for the GPU
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3 / FRAMES as f64;
        (ms(start.elapsed()), ms(cpu))
    };
    // The best of five short blocks: another program's work only ever adds.
    let run = |r: &mut PcRenderer, p: &ModelParams| {
        let mut best = (f64::MAX, f64::MAX);
        for _ in 0..5 {
            let (frame, cpu) = block(r, p);
            best = (best.0.min(frame), best.1.min(cpu));
        }
        best
    };
    for (what, set) in [
        ("scroll", scrolling(plain)),
        (
            "decal",
            ModelParams {
                flags: DrawFlags::DECAL,
                ..plain
            },
        ),
        (
            "clamp",
            ModelParams {
                flags: DrawFlags::CLAMP,
                ..plain
            },
        ),
    ] {
        for (hw, path) in [(true, "gpu T&L"), (false, "cpu T&L")] {
            r.set_hw_tnl(hw);
            run(&mut r, &plain);
            run(&mut r, &set);
            let (mut frame, mut cpu, mut base) = (Vec::new(), Vec::new(), Vec::new());
            for pair in 0..5 {
                let (a, b) = if pair % 2 == 0 {
                    let a = run(&mut r, &plain);
                    (a, run(&mut r, &set))
                } else {
                    let b = run(&mut r, &set);
                    (run(&mut r, &plain), b)
                };
                frame.push(b.0 - a.0);
                cpu.push(b.1 - a.1);
                base.push(a.0);
            }
            for d in [&mut frame, &mut cpu, &mut base] {
                d.sort_by(f64::total_cmp);
            }
            println!(
                "{what}, {path}: frame {:.3} ms {:+.3} ({:+.3}..{:+.3}), cpu {:+.3} ms = {:+.2} us per draw",
                base[2],
                frame[2],
                frame[0],
                frame[4],
                cpu[2],
                cpu[2] * 1e3 / DRAWS as f64
            );
        }
    }
}
