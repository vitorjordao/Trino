//! Parallax occlusion mapping (issue #366, ADR 0122) on the PC renderer,
//! against `trino_core::surface_set`'s march pixel by pixel on both T&L
//! paths, in the base tier and in the linear one, at every `surface` level;
//! no terraces at a grazing angle against a 256-step march; nothing pops
//! across the fade and nothing marches past it; mirrored pictures keep their
//! depth and their shadow's side; `write_depth` lets what lies in a hollow
//! show. Goldens `tests/golden/pc/parallax_*`, evidence in
//! `target/evidence/parallax`. GPU-gated like the goldens.

mod common;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use std::collections::{BTreeSet, HashMap};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::path::PathBuf;

use common::{headless, model, sprite, write_png};
use surface_ref::{Panel, Picture, RefScene, blob_of, compare_to};
use trino_asset_pipeline::BcFormat;
use trino_core::debug_view::DebugView;
use trino_core::lit::{Ambient, LinearLight};
use trino_core::mip::MipAlpha;
use trino_core::render3d::{Camera3, Light};
use trino_core::surface_set as set;
use trino_core::{
    Color, DEFAULT_LIGHT, DrawFlags, Instance, LayerBlend, LightShadow, LocalLight, Mat34,
    Material, ModelParams, Parallax, PrecompileMode, PrecompileRequest, QualitySettings, Renderer,
    ShadowCast, ShadowSettings, SpriteId, Surface, SurfaceLayer, SurfaceLayers, SurfaceMaps,
    SurfaceSetting, TexFilter, Vec2, Vec3,
};
use trino_platform_pc::CompressedFormat;
use trino_platform_pc::{PcRenderer, SimProfile};

const SIZE: (u32, u32) = (360, 240);
const SIDE: u32 = 64;
const WIDE: f32 = 2.0;

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

fn renderer() -> Option<PcRenderer> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(SIZE.0, SIZE.1);
    r.set_hw_tnl(true);
    Some(r)
}

fn level(r: &mut PcRenderer, surface: SurfaceSetting) {
    r.apply_quality(&QualitySettings {
        surface,
        msaa: 1,
        ..QualitySettings::HIGH
    });
}

fn save(name: &str, frame: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/parallax");
    write_png(&dir.join(format!("{name}.png")), SIZE.0, SIZE.1, frame);
}

fn read_png(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

/// Compare with `tests/golden/pc/<name>.png` (or bless it).
fn golden(name: &str, img: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/pc");
    let path = dir.join(format!("{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, SIZE.0, SIZE.1, img);
        eprintln!("blessed golden: {}", path.display());
        return;
    }
    assert!(path.exists(), "missing {}: bless it", path.display());
    let (w, h, want) = read_png(&path);
    assert_eq!((w, h), SIZE);
    // (Edges of a march on a cliff differ by a driver's filter weights.)
    let far = img.iter().zip(&want).filter(|(a, b)| a.abs_diff(**b) > 4);
    let bad = far.count();
    if bad > img.len() / 200 {
        write_png(&dir.join(format!("actual/{name}.png")), SIZE.0, SIZE.1, img);
        panic!("{name}: {bad} channel values differ by more than 4");
    }
}

// --- the pictures ------------------------------------------------------------

const BASE: &str = "sprites/bricks";
const STEPPED: &str = "sprites/steps_h";
const SMOOTH: &str = "sprites/hills_h";
const NORMAL: &str = "sprites/hills_n";
const ORM: &str = "sprites/hills_orm";
const MASK: &str = "sprites/ctl";
const SAND: &str = "sprites/sand";
const SOOT: &str = "sprites/soot";

/// Bricks of different heights: cliffs between them.
fn stepped(u: f32, v: f32) -> f32 {
    let (col, row) = ((u * 4.0) as usize, (v * 4.0) as usize);
    [0.15, 0.9, 0.45, 0.7, 1.0, 0.3][(col * 3 + row * 5) % 6]
}

/// Slopes only, repeating.
fn hills(u: f32, v: f32) -> f32 {
    let w = |a: f32, b: f32, at: f32| ((a * u + b * v + at) * TAU).sin();
    0.5 + 0.25 * w(2.0, 0.0, 0.1) + 0.15 * w(1.0, 2.0, 0.35) + 0.1 * w(-2.0, 1.0, 0.7)
}

/// A brick pattern, so that a shift shows.
fn bricks(u: f32, v: f32) -> [f32; 4] {
    let row = (v * 8.0).floor();
    let across = (u * 4.0 + 0.5 * row).fract();
    let joint = across < 0.08 || (v * 8.0).fract() < 0.12;
    let tone = 0.75 + 0.2 * ((u * 5.0 + row) * TAU).sin() * ((v * 3.0) * TAU).cos();
    if joint {
        [0.25, 0.24, 0.23, 1.0]
    } else {
        [0.75 * tone, 0.4 * tone, 0.3 * tone, 1.0]
    }
}

fn pictures() -> HashMap<SpriteId, Picture> {
    let wave = |a: f32, b: f32| 0.5 + 0.5 * (a * TAU).sin() * (b * TAU).cos();
    let of = |f: &dyn Fn(f32, f32) -> [f32; 4]| Picture::of(SIDE, f);
    [
        (BASE, of(&bricks)),
        (STEPPED, of(&|u, v| [stepped(u, v); 4])),
        (SMOOTH, of(&|u, v| [hills(u, v); 4])),
        (NORMAL, Picture::normal_of(SIDE, hills, 0.08, WIDE)),
        (
            ORM,
            of(&|u, v| [0.4 + 0.6 * wave(u, v), 0.6, 0.2 * wave(v, u), 1.0]),
        ),
        (MASK, of(&|u, v| [wave(u, v), wave(v, u), 0.0, 0.0])),
        (SAND, of(&|u, v| [0.8, 0.7, 0.45, hills(v, u)])),
        (SOOT, of(&|u, v| [0.4, 0.4, 0.4, 0.5 + 0.3 * wave(u, v)])),
    ]
    .map(|(name, p)| (sprite(name), p))
    .into()
}

fn height_only(height: &str) -> SurfaceMaps {
    SurfaceMaps::NONE.with_height(sprite(height), 0)
}

fn parallax(depth_mm: u16, steps: u8) -> Parallax {
    Parallax {
        depth_mm,
        steps,
        fade_dm: [120, 180],
        flags: Parallax::SHADOW,
    }
}

fn with(mut surface: Surface, p: Parallax) -> Surface {
    surface.parallax = Some(p);
    surface
}

fn layered() -> Surface {
    Surface::NONE.with_layers(
        SurfaceLayers::new(sprite(MASK), 1.0)
            .with(
                0,
                SurfaceLayer::new(sprite(SAND), 1.5, LayerBlend::Height { sharpness: 90 }),
            )
            .with(
                1,
                SurfaceLayer::new(sprite(SOOT), 0.75, LayerBlend::Overlay).turned(0.2),
            )
            .with_relief(25),
    )
}

// --- the scenes --------------------------------------------------------------

fn skew() -> Light {
    Light {
        dir: Vec3::new(0.62, -0.55, 0.56),
        ambient: 0.35,
        color: Color::rgb(255, 240, 215),
        ambient_color: Color::rgb(190, 210, 255),
        ..DEFAULT_LIGHT
    }
}

fn linear() -> LinearLight {
    LinearLight {
        sun: Vec3::new(1.1, 1.0, 0.85),
        ambient: Ambient::Trilight {
            sky: Vec3::new(0.16, 0.22, 0.34),
            equator: Vec3::new(0.18, 0.17, 0.15),
            ground: Vec3::new(0.08, 0.06, 0.05),
        },
        ..LinearLight::DEFAULT
    }
}

const UPRIGHT: [Vec2; 4] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(1.0, 0.0),
    Vec2::new(1.0, 1.0),
    Vec2::new(0.0, 1.0),
];

/// A panel `WIDE` by `WIDE`, its bottom middle at `at`, turned by `yaw` and
/// leaning back by `lean`.
fn panel(name: &str, at: Vec3, yaw: f32, lean: f32, uv: [Vec2; 4], surface: Surface) -> Panel {
    let (s, c) = yaw.sin_cos();
    let right = Vec3::new(c, 0.0, s);
    let back = Vec3::new(-s, 0.0, c);
    let (ls, lc) = lean.sin_cos();
    let up = Vec3::new(0.0, lc, 0.0) + back * ls;
    let (half, top) = (right * (WIDE * 0.5), up * WIDE);
    let corners = [at - half + top, at + half + top, at + half, at - half];
    let order = [3, 0, 1, 2];
    Panel {
        model: model(name),
        p: order.map(|i| corners[i]),
        uv: order.map(|i| uv[i]),
        base: sprite(BASE),
        surface,
        params: ModelParams {
            gloss: 90,
            filter: TexFilter::Bilinear,
            ..ModelParams::DEFAULT
        },
        march: [255; 4],
    }
}

fn scene(panels: Vec<Panel>, eye: Vec3, target: Vec3) -> RefScene {
    RefScene {
        camera: Camera3 {
            eye,
            target,
            fov_y: 50f32.to_radians(),
            ..Camera3::DEFAULT
        },
        light: skew(),
        linear: None,
        lamps: Vec::new(),
        panels,
        pictures: pictures(),
    }
}

/// The wall, seen at a slant.
fn wall(surface: Surface) -> RefScene {
    scene(
        vec![panel("models/wall", Vec3::ZERO, 0.0, 0.0, UPRIGHT, surface)],
        Vec3::new(1.5, 1.4, -1.9),
        Vec3::new(0.0, 0.95, 0.0),
    )
}

/// The floor, seen from a person's height.
fn floor(surface: Surface) -> RefScene {
    scene(
        vec![panel(
            "models/floor",
            Vec3::new(0.0, 0.0, -1.0),
            0.0,
            FRAC_PI_2,
            UPRIGHT,
            surface,
        )],
        Vec3::new(0.4, 1.1, -2.0),
        Vec3::new(0.0, 0.0, 0.1),
    )
}

/// Two walls meeting.
fn corner(surface: Surface) -> RefScene {
    let turned = |name, at: Vec3, yaw| panel(name, at, yaw, 0.0, UPRIGHT, surface);
    scene(
        vec![
            turned("models/corner-a", Vec3::new(-1.0, 0.0, 0.0), 0.0),
            turned("models/corner-b", Vec3::new(0.0, 0.0, -1.0), -FRAC_PI_2),
        ],
        Vec3::new(-2.2, 1.5, -2.4),
        Vec3::new(-0.3, 0.9, -0.3),
    )
}

/// The wall at 75 degrees from its normal.
fn grazing(surface: Surface) -> RefScene {
    // Close: the strip a grazed wall makes is narrow.
    let away = 1.3;
    let angle = 75f32.to_radians();
    scene(
        vec![panel("models/wall", Vec3::ZERO, 0.0, 0.0, UPRIGHT, surface)],
        Vec3::new(away * angle.sin(), 1.0, -away * angle.cos()),
        Vec3::new(0.0, 1.0, 0.0),
    )
}

/// A frame of `s` under shadow maps, its panels casting where `casts` says,
/// the sun's map in `cascades`.
fn shadowed(r: &mut PcRenderer, s: &RefScene, casts: &[bool], cascades: u8) -> Vec<u8> {
    s.upload(r);
    s.draw_by(r, |r| {
        r.set_shadows(Some(&ShadowSettings {
            cascades,
            ..ShadowSettings::DEFAULT
        }));
        for (p, &casts) in s.panels.iter().zip(casts) {
            let mut params = p.params_in(r);
            params.shadow = if casts {
                ShadowCast::Mesh
            } else {
                ShadowCast::None
            };
            r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
        }
    })
}

/// A small panel between the sun and the wall.
fn occluder() -> Panel {
    let mut p = panel(
        "models/occluder",
        Vec3::ZERO,
        0.0,
        0.0,
        UPRIGHT,
        Surface::NONE,
    );
    let at = Vec3::new(-0.5, 1.3, -0.4);
    p.p =
        p.p.map(|c| (c - Vec3::new(0.0, WIDE * 0.5, 0.0)) * 0.2 + at);
    p
}

/// The pixels whose channels differ by more than `by`.
fn apart(a: &[u8], b: &[u8], by: u8) -> Vec<bool> {
    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    pixels
        .map(|(a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > by))
        .collect()
}

fn count(mask: &[bool]) -> usize {
    mask.iter().filter(|&&m| m).count()
}

// --- the tests ---------------------------------------------------------------

#[test]
fn the_march_matches_the_reference() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let p = parallax(80, 32);
    let surfaces = [
        ("stepped", with(Surface::of(height_only(STEPPED)), p)),
        ("smooth", with(Surface::of(height_only(SMOOTH)), p)),
        (
            "normal and orm",
            with(
                Surface::of(SurfaceMaps {
                    height: sprite(SMOOTH),
                    ..SurfaceMaps::new(sprite(NORMAL), sprite(ORM))
                }),
                p,
            ),
        ),
        ("layers", with(layered(), p)),
    ];
    let levels = [
        SurfaceSetting::Low,
        SurfaceSetting::Medium,
        SurfaceSetting::High,
    ];
    let mut failed = Vec::new();
    for (name, surface) in surfaces {
        let mut s = wall(surface);
        s.upload(&mut r);
        for surface in levels {
            level(&mut r, surface);
            for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
                s.linear = linear;
                for hw in [true, false] {
                    r.set_hw_tnl(hw);
                    let frame = s.draw(&mut r);
                    let off = compare_to(r.internal_size(), &frame, 1, |at| {
                        s.expect_at(SIZE, at, surface)
                    });
                    let path = if hw { "gpu" } else { "cpu" };
                    let what = format!("{name}, {}, {tier}, {path}", surface.key());
                    eprintln!("{what}: {off:?}");
                    save(&what, &frame);
                    assert!(off.pixels > 20_000, "{what}: {off:?}");
                    // Within 2/255 (`over` counts what is past it), where
                    // the stepped map's cliffs let the GPU's filter weights
                    // put a sample on the other side.
                    let share = off.over as f32 / off.pixels as f32;
                    if off.mean > 1.0 || share > 0.005 {
                        failed.push(format!("{what}: {off:?}"));
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `relief_edges` (ADR 0124) leaves the march the share of the depth its
/// strip did not move the surface by (`RLFW`): the frame is the core's march
/// at that share pixel by pixel, on both T&L paths and in both tiers, from
/// none of it at one edge of the wall to all of it at the other.
#[test]
fn the_march_takes_only_what_the_strip_left_it() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    let mut s = wall(with(Surface::of(height_only(SMOOTH)), parallax(80, 32)));
    s.upload(&mut r);
    let whole = s.draw(&mut r);
    s.panels[0].model = model("models/wall-of-a-strip");
    s.panels[0].march = [0, 0, 255, 255];
    s.upload(&mut r);
    let mut failed = Vec::new();
    for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
        let base = linear.is_none();
        s.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let frame = s.draw(&mut r);
            let off = compare_to(r.internal_size(), &frame, 1, |at| {
                s.expect_at(SIZE, at, SurfaceSetting::High)
            });
            let path = if hw { "gpu" } else { "cpu" };
            let what = format!("share, {tier}, {path}");
            eprintln!("{what}: {off:?}");
            save(&what, &frame);
            assert!(off.pixels > 20_000, "{what}: {off:?}");
            let share = off.over as f32 / off.pixels as f32;
            if off.mean > 1.0 || share > 0.005 {
                failed.push(format!("{what}: {off:?}"));
            }
            // And the share is seen: it is not the whole march's frame.
            if base {
                assert!(count(&apart(&frame, &whole, 8)) > 2_000, "{what}");
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The march of 1024 samples, then the secant: what the surface's ray truly
/// meets.
fn fine(
    height: &dyn Fn(Vec2) -> f32,
    uv: Vec2,
    f: &set::Frame,
    v: Vec3,
    p: &Parallax,
    left: f32,
    dist: f32,
) -> set::Hit {
    let t = set::fade_of(p, dist);
    let depth = p.depth() * (1.0 - t) * left;
    let z = v.dot(f.n).abs().max(Parallax::MIN_VIEW_Z);
    let full = Vec2::new(
        -v.dot(f.t) * f.per_m.x * depth / z,
        v.dot(f.b) * f.per_m.y * depth / z,
    );
    let at = |d: f32| Vec2::new(uv.x + full.x * d, uv.y + full.y * d);
    const N: u32 = 1024;
    let mut d = 0.0;
    for i in 0..=N {
        d = i as f32 / N as f32;
        if d >= 1.0 - height(at(d)) {
            break;
        }
    }
    set::Hit {
        uv: at(d),
        height: 1.0 - d,
        steps: N,
        lift: d * depth / z,
    }
}

#[test]
fn sheared_uvs_read_where_the_reference_says() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    let mut s = wall(with(Surface::of(height_only(SMOOTH)), parallax(80, 32)));
    s.panels[0].uv = s.panels[0].uv.map(|t| Vec2::new(t.x + 0.6 * t.y, t.y));
    s.upload(&mut r);
    for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
        s.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let frame = s.draw(&mut r);
            let off = compare_to(r.internal_size(), &frame, 1, |at| {
                s.expect_at(SIZE, at, SurfaceSetting::High)
            });
            let what = format!("sheared, {tier}, hw {hw}");
            eprintln!("{what}: {off:?}");
            save(&what, &frame);
            assert!(off.pixels > 20_000, "{what}: {off:?}");
            assert!(
                off.mean < 1.0 && off.over * 200 < off.pixels,
                "{what}: {off:?}"
            );
        }
    }
}

#[test]
fn no_terracing_at_high() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    // Deep, so that a step is long along the wall.
    let surface = with(Surface::of(height_only(SMOOTH)), parallax(200, 48));
    let mut s = grazing(surface);
    s.upload(&mut r);
    level(&mut r, SurfaceSetting::High);
    for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
        s.linear = linear;
        let frame = s.draw(&mut r);
        let off = compare_to(r.internal_size(), &frame, 1, |at| {
            s.expect_with(SIZE, at, SurfaceSetting::High, &fine)
        });
        // And the same wall with as few steps as a march takes.
        let mut few = grazing(with(surface, parallax(200, 4)));
        few.linear = linear;
        let coarse = few.draw(&mut r);
        let bad = compare_to(r.internal_size(), &coarse, 1, |at| {
            s.expect_with(SIZE, at, SurfaceSetting::High, &fine)
        });
        eprintln!("grazing, {tier}: 48 steps {off:?}; 4 steps {bad:?}");
        save(&format!("grazing {tier}, 48 steps"), &frame);
        save(&format!("grazing {tier}, 4 steps"), &coarse);
        assert!(off.pixels > 5_000, "{off:?}");
        // Under 2% of the pixels are visibly off the brute-force march (the
        // edges where a crest hides the joint behind), and four steps get
        // eight times as many wrong. (Not `over`: a GPU's own filter moves a
        // highlight on a 20 cm relief by 3/255, 1% of the pixels on an AMD
        // and 7% on an Apple, with the same picture.)
        assert!(off.mean < 1.25 && off.far * 50 < off.pixels, "{off:?}");
        assert!(bad.far > off.far * 8, "{off:?} {bad:?}");
        golden(&format!("parallax_grazing_{tier}"), &frame);
        // Cliffs, where a march can step over a thin top: stated, and held
        // to more than the slopes.
        let mut cliffs = grazing(with(Surface::of(height_only(STEPPED)), parallax(200, 48)));
        cliffs.linear = linear;
        cliffs.upload(&mut r);
        let frame = cliffs.draw(&mut r);
        let off = compare_to(r.internal_size(), &frame, 1, |at| {
            cliffs.expect_with(SIZE, at, SurfaceSetting::High, &fine)
        });
        eprintln!("grazing, {tier}, stepped: 48 steps {off:?}");
        assert!(off.over * 20 < off.pixels, "{off:?}");
        s.upload(&mut r);
    }
}

/// A scene built around one surface.
type Build = fn(Surface) -> RefScene;

#[test]
fn a_wall_a_floor_and_a_corner() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let surface = with(Surface::of(height_only(STEPPED)), parallax(100, 48));
    level(&mut r, SurfaceSetting::High);
    let scenes: [(&str, Build); 3] = [("wall", wall), ("floor", floor), ("corner", corner)];
    for (name, make) in scenes {
        let mut s = make(surface);
        s.upload(&mut r);
        for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
            s.linear = linear;
            let frame = s.draw(&mut r);
            let off = compare_to(r.internal_size(), &frame, 1, |at| {
                s.expect_at(SIZE, at, SurfaceSetting::High)
            });
            eprintln!("{name}, {tier}: {off:?}");
            // (At most 0.44 on RADV and on the Mesa of CI; 0.56 on lavapipe 26.3.)
            assert!(off.mean < 1.0, "{name}, {tier}: {off:?}");
            golden(&format!("parallax_{name}_{tier}"), &frame);
        }
    }
}

/// The steps view's counts at every pixel: red is the count over 64.
fn counts(r: &mut PcRenderer, s: &RefScene) -> Vec<u32> {
    assert!(r.set_debug_view(DebugView::Steps));
    s.draw(r);
    let values = r.read_view_values().expect("a view reads back");
    r.set_debug_view(DebugView::Off);
    let size = r.internal_size();
    let mut out = Vec::new();
    for y in 0..size.1 {
        for x in 0..size.0 {
            // (Only the panel: the background has no count.)
            if s.expect(size, (x, y)).is_some() {
                out.push((values[(y * size.0 + x) as usize][0] + 0.5) as u32);
            }
        }
    }
    out
}

#[test]
fn past_the_fade_no_step_runs() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let faded = |fade_dm| {
        let p = Parallax {
            fade_dm,
            ..parallax(80, 40)
        };
        with(Surface::of(height_only(SMOOTH)), p)
    };
    level(&mut r, SurfaceSetting::High);
    for linear in [None, Some(linear())] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            // The eye is about 2.6 m off: the fade ends at 1 m.
            let mut gone = wall(faded([1, 10]));
            gone.linear = linear;
            gone.upload(&mut r);
            let none = counts(&mut r, &gone);
            assert!(none.len() > 20_000);
            assert!(none.iter().all(|c| *c == 0), "{:?}", none.iter().max());
            let mut near = wall(faded([120, 180]));
            near.linear = linear;
            let some = counts(&mut r, &near);
            let most = *some.iter().max().unwrap();
            assert!(some.iter().all(|c| *c > 0 && *c <= 41), "{most}");
            // Facing the wall takes fewer than grazing it.
            let mut flat = grazing(faded([120, 180]));
            flat.linear = linear;
            let slant = counts(&mut r, &flat);
            let mean = |v: &[u32]| v.iter().sum::<u32>() as f32 / v.len() as f32;
            eprintln!(
                "steps: mean {:.1} at the slant, {:.1} grazing; most {most}",
                mean(&some),
                mean(&slant)
            );
            assert!(mean(&slant) > mean(&some));
        }
    }
    // One shift at Low: one sample where it draws at all.
    level(&mut r, SurfaceSetting::Low);
    let s = wall(faded([120, 180]));
    s.upload(&mut r);
    assert!(counts(&mut r, &s).iter().all(|c| *c == 1));
}

#[test]
fn the_fade_does_not_pop() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    // A smooth picture: a shift of a texel changes a pixel by little.
    let soft = |u: f32, v: f32| {
        let w = |a: f32, b: f32| ((a * u + b * v) * TAU).sin();
        [0.5 + 0.2 * w(2.0, 1.0), 0.5 + 0.2 * w(1.0, -2.0), 0.5, 1.0]
    };
    // And the worst picture for it: cliffs and brick joints, whose edges
    // move a whole pixel from one step to the next.
    for (what, height, linear) in [
        ("smooth", SMOOTH, None),
        ("smooth", SMOOTH, Some(linear())),
        ("stepped", STEPPED, None),
        ("stepped", STEPPED, Some(linear())),
    ] {
        // The fade window slides past a still eye (a set each frame), from
        // the full depth to past the end, which is what walking away does,
        // with nothing else moving.
        let at = |i: u32| {
            // The eye is about 2.6 m off: t goes from 0 to past 1.
            let start = 30 - i.min(29) as u16;
            let p = Parallax {
                fade_dm: [start, start + 10],
                ..parallax(60, 32)
            };
            let mut s = wall(with(Surface::of(height_only(height)), p));
            if height == SMOOTH {
                s.pictures.insert(sprite(BASE), Picture::of(SIDE, soft));
            }
            s.linear = linear;
            s
        };
        at(0).upload(&mut r);
        let mut last: Option<Vec<u8>> = None;
        let (mut worst, mut far) = (0, 0.0f32);
        for i in 0..30 {
            let frame = at(i).draw(&mut r);
            if let Some(last) = last {
                let each = frame.iter().zip(&last).map(|(a, b)| a.abs_diff(*b));
                let max = each.clone().max().unwrap();
                let over = each.filter(|d| *d > 4).count() as f32 / frame.len() as f32;
                worst = worst.max(max);
                far = far.max(over);
            }
            last = Some(frame);
        }
        eprintln!(
            "fade, {what}, linear {}: worst {worst}, over 4: {far:.4}",
            linear.is_some()
        );
        // The stated amounts (ADR 0122 §2).
        if height == SMOOTH {
            assert!(worst <= 8 && far == 0.0, "{worst} {far}");
        } else {
            assert!(far < 0.02, "{far}");
        }
    }
}

/// One wall painted as it is, then with its pictures and its coordinates
/// changed together (mirrored, turned), so that each point of the
/// wall has the same texel: the depth and the shadow stay where they were.
#[test]
fn mirrored_and_turned_uvs_keep_the_depth_and_the_shadow_side() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    // The new picture's texel `(x, y)` is the old one's `from(x, y)`.
    let repainted = |p: &Picture, from: &dyn Fn(usize, usize, usize) -> (usize, usize)| {
        let mut out = p.clone();
        let n = p.side as usize;
        for y in 0..n {
            for x in 0..n {
                let (fx, fy) = from(x, y, n);
                let (to, from) = ((y * n + x) * 4, (fy * n + fx) * 4);
                out.rgba[to..to + 4].copy_from_slice(&p.rgba[from..from + 4]);
            }
        }
        out
    };
    type From = fn(usize, usize, usize) -> (usize, usize);
    type Coordinate = fn(Vec2) -> Vec2;
    let cases: [(&str, From, Coordinate); 2] = [
        (
            "mirrored",
            |x, y, n| (n - 1 - x, y),
            |t| Vec2::new(1.0 - t.x, t.y),
        ),
        (
            "turned",
            |x, y, n| (n - 1 - y, x),
            |t| Vec2::new(t.y, 1.0 - t.x),
        ),
    ];
    let surface = with(Surface::of(height_only(STEPPED)), parallax(100, 48));
    for linear in [None, Some(linear())] {
        let mut a = wall(surface);
        a.linear = linear;
        a.upload(&mut r);
        let one = a.draw(&mut r);
        save(&format!("upright {}", linear.is_some()), &one);
        for (what, from, coordinate) in cases {
            let mut b = wall(surface);
            b.panels[0].uv = b.panels[0].uv.map(coordinate);
            b.panels[0].model = model("models/wall-repainted");
            for p in b.pictures.values_mut() {
                *p = repainted(p, &from);
            }
            b.linear = linear;
            b.upload(&mut r);
            let other = b.draw(&mut r);
            let each = one.iter().zip(&other).map(|(a, b)| a.abs_diff(*b));
            let over = each.filter(|d| *d > 4).count() as f32 / one.len() as f32;
            eprintln!("{what}, linear {}: {over:.5} over 4", linear.is_some());
            save(&format!("{what} {}", linear.is_some()), &other);
            assert!(over < 0.005, "{what}: {over}");
        }
    }
}

/// A floor with a red sheet 5 cm under its face.
fn sheet_under(s: &RefScene) -> RefScene {
    let mut under = panel(
        "models/under",
        Vec3::new(0.0, -0.05, -1.0),
        0.0,
        FRAC_PI_2,
        UPRIGHT,
        Surface::NONE,
    );
    under.params.tint = Color::rgb(255, 0, 0);
    under.params.emissive = Color::rgb(255, 0, 0);
    // Inset, so that no strip of it shows past the floor's edges.
    let middle = (under.p[0] + under.p[2]) * 0.5;
    under.p = under.p.map(|v| middle + (v - middle) * 0.85);
    let mut out = floor(Surface::NONE);
    out.panels = vec![s.panels[0].clone(), under];
    out.linear = s.linear;
    out
}

#[test]
fn write_depth_moves_what_stands_in_it() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::Medium);
    // A floor 10 cm deep, and a red sheet 5 cm under its face.
    let sheet = |r: &mut PcRenderer, s: &RefScene| {
        let s = sheet_under(s);
        s.upload(r);
        s.draw(r)
    };
    let red = |frame: &[u8]| {
        let (pixels, _) = frame.as_chunks::<4>();
        pixels.iter().filter(|p| p[0] > 100 && p[1] < 30).count()
    };
    for linear in [None, Some(linear())] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut seen = [0; 2];
            for (i, flags) in [0, Parallax::WRITE_DEPTH].into_iter().enumerate() {
                let p = Parallax {
                    flags,
                    ..parallax(100, 48)
                };
                let mut s = floor(with(Surface::of(height_only(STEPPED)), p));
                s.linear = linear;
                let frame = sheet(&mut r, &s);
                save(
                    &format!("write depth {i} {hw} {}", linear.is_some()),
                    &frame,
                );
                seen[i] = red(&frame);
            }
            eprintln!("red pixels: without {}, with {}", seen[0], seen[1]);
            assert!(seen[0] < 50, "{seen:?}");
            assert!(seen[1] > 2_000, "{seen:?}");
        }
    }
}

/// The march reads three slots by the mesh's UVs: over a fourth or a
/// projected one the surface is drawn without the parallax, byte for byte,
/// where three slots by UVs are marched.
#[test]
fn a_fourth_or_a_projected_slot_is_drawn_without_the_parallax() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    let slot = SurfaceLayer::new(sprite(SOOT), 1.0, LayerBlend::Multiply);
    let three = SurfaceLayers::new(sprite(MASK), 1.0)
        .with(0, slot)
        .with_relief(25);
    let cases = [
        ("three slots by UVs", three, true),
        ("a fourth", three.with(3, slot), false),
        ("a projected one", three.with(1, slot.world(1.0)), false),
    ];
    for (what, layers, marched) in cases {
        let surface = Surface::NONE.with_layers(layers);
        let flat = wall(surface);
        flat.upload(&mut r);
        let flat = flat.draw(&mut r);
        let deep = wall(with(surface, parallax(80, 32)));
        deep.upload(&mut r);
        let deep = deep.draw(&mut r);
        let moved = count(&apart(&flat, &deep, 4));
        match marched {
            true => assert!(moved > 2_000, "{what}: {moved} pixels moved"),
            false => assert_eq!(deep, flat, "{what}"),
        }
    }
}

/// The debug views (#362) see what the lit frame shows: what stands in a
/// surface that writes depth is drawn, counted and read where it shows, and
/// the depth view reads the point the parallax shows.
#[test]
fn the_views_read_what_the_parallax_shows() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::Medium);
    let view = |r: &mut PcRenderer, s: &RefScene, view| {
        assert!(r.set_debug_view(view));
        s.draw(r);
        let values = r.read_view_values().expect("a view reads back");
        r.set_debug_view(DebugView::Off);
        values
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut flat_depth = Vec::new();
        for flags in [0, Parallax::WRITE_DEPTH] {
            let p = Parallax {
                flags,
                ..parallax(100, 48)
            };
            let s = sheet_under(&floor(with(Surface::of(height_only(STEPPED)), p)));
            s.upload(&mut r);
            let lit = s.draw(&mut r);
            let red: Vec<bool> = (lit.as_chunks::<4>().0.iter())
                .map(|p| p[0] > 40 && p[1] < 12 && p[2] < 12)
                .collect();
            // Each draw has its number: those seen where the frame shows
            // red are the sheet's, and are seen nowhere else. (The CPU path
            // sorts triangles, so the sheet and the floor are several each.)
            let batches = view(&mut r, &s, DebugView::Batches);
            let sheet: BTreeSet<u32> = (batches.iter().zip(&red))
                .filter(|(v, red)| **red && v[3] > 0.0)
                .map(|(v, _)| v[0] as u32)
                .collect();
            let off = (batches.iter().zip(&red))
                .filter(|(v, red)| v[3] > 0.0 && sheet.contains(&(v[0] as u32)) != **red)
                .count();
            assert!(off <= 40, "the views draw what the frame shows: {off}");
            let shows = red.iter().any(|&x| x);
            assert_eq!(
                shows,
                flags != 0,
                "the floor's face hides the sheet, its relief does not"
            );
            // And the sheet is counted where it shows, over the floor that
            // wrote a depth behind it: one floor, then, so once where the
            // sheet was drawn first (number 0), twice where the floor was.
            let over = view(&mut r, &s, DebugView::Overdraw);
            if shows {
                let off = (over.iter().zip(&red))
                    .filter(|(v, red)| **red && !(v[0] == 1.0 || v[0] == 2.0))
                    .count();
                assert!(off <= 40, "{off}");
                if hw {
                    let shaded = if sheet.contains(&0) { 1.0 } else { 2.0 };
                    let off = (over.iter().zip(&red))
                        .filter(|(v, red)| **red && v[0] != shaded)
                        .count();
                    assert!(off <= 40, "{off}");
                }
            }
            let normals = view(&mut r, &s, DebugView::Normals);
            let up = (normals.iter().zip(&red))
                .filter(|(v, red)| **red && v[1] > 0.999)
                .count();
            let floor_tilted = (normals.iter().zip(&red))
                .filter(|(v, red)| !**red && v[3] > 0.0 && v[1] < 0.99)
                .count();
            let occlusion = view(&mut r, &s, DebugView::Occlusion);
            assert!(occlusion.iter().all(|v| (0.0..=1.0).contains(&v[0])));
            let depth: Vec<f32> = view(&mut r, &s, DebugView::Depth)
                .iter()
                .map(|v| trino_core::debug_view::depth_of([v[0], v[1], v[2]]))
                .collect();
            let reds = red.iter().filter(|&&x| x).count();
            eprintln!(
                "hw {hw}, flags {flags}: {reds} red, the sheet's draws {sheet:?}, \
                 {up} up, {floor_tilted} tilted"
            );
            assert!(floor_tilted > 2_000, "the floor's normals are the relief's");
            assert!(up * 10 >= reds * 9);
            if flags == 0 {
                flat_depth = depth;
            } else {
                // On the floor the shown point is as far or farther, the
                // same point as without writing depth.
                let moved = (depth.iter().zip(&flat_depth).zip(&red))
                    .filter(|((a, b), red)| !**red && (**a - **b).abs() > 0.002)
                    .count();
                assert!(moved <= 40, "{moved} floor pixels read another depth");
            }
        }
        // And farther than the flat face it was marched from.
        let s = floor(Surface::of(height_only(STEPPED)));
        s.upload(&mut r);
        let face: Vec<f32> = view(&mut r, &s, DebugView::Depth)
            .iter()
            .map(|v| trino_core::debug_view::depth_of([v[0], v[1], v[2]]))
            .collect();
        let farther = (flat_depth.iter().zip(&face))
            .filter(|(a, b)| **a > **b + 0.01)
            .count();
        let nearer = (flat_depth.iter().zip(&face))
            .filter(|(a, b)| **a < **b - 0.002)
            .count();
        eprintln!("hw {hw}: {farther} pixels farther than the face, {nearer} nearer");
        assert!(farther > 2_000 && nearer <= 40);
    }
}

/// A surface with no layers and no shadow of its own marches with a module
/// that has neither (ADR 0122): fewer registers, and the same bytes as the
/// whole march on both T&L paths, over walls, a floor and a corner, at every
/// level that marches, in both tiers, at 1x and 4x MSAA.
#[test]
fn the_plain_march_draws_the_whole_marchs_bytes() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let plain = |depth, steps| Parallax {
        flags: 0,
        ..parallax(depth, steps)
    };
    let maps = SurfaceMaps::new(sprite(NORMAL), sprite(ORM)).with_height(sprite(STEPPED), 0);
    let surfaces = [
        (
            "height",
            with(Surface::of(height_only(STEPPED)), plain(100, 48)),
        ),
        ("maps", with(Surface::of(maps), plain(80, 24))),
    ];
    let levels = [SurfaceSetting::Medium, SurfaceSetting::High];
    for preset in levels {
        level(&mut r, preset);
        for msaa in [false, true] {
            r.set_msaa(msaa);
            for linear in [None, Some(linear())] {
                for (name, surface) in surfaces {
                    let scenes = [
                        ("wall", wall(surface)),
                        ("floor", floor(surface)),
                        ("corner", corner(surface)),
                        ("grazing", grazing(surface)),
                    ];
                    for (place, mut s) in scenes {
                        s.linear = linear;
                        s.upload(&mut r);
                        for hw in [true, false] {
                            r.set_hw_tnl(hw);
                            r.set_plain_march(false);
                            let whole = s.draw(&mut r);
                            r.set_plain_march(true);
                            let cut = s.draw(&mut r);
                            assert_eq!(
                                count(&apart(&whole, &cut, 0)),
                                0,
                                "{name} {place}, {preset:?}, msaa {msaa}, hardware {hw}, \
                                 linear {}",
                                linear.is_some()
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A warm-up builds the plain march where a surface without a shadow or
/// layers was seen and the whole one where another was: as many for either
/// alone, and one of each march more where both were.
#[test]
fn a_warm_up_plans_the_march_its_surfaces_take() {
    let _g = gpu();
    let shadowed = Surface::of(height_only(SMOOTH));
    let shadowed = with(shadowed, parallax(60, 24));
    let plain = Parallax {
        flags: 0,
        ..parallax(60, 24)
    };
    let plain = with(Surface::of(height_only(SMOOTH)), plain);
    let planned = |surfaces: &[Surface]| {
        let mut r = renderer()?;
        for s in surfaces {
            s.over(&mut r, &ModelParams::DEFAULT);
        }
        let request = PrecompileRequest::EVERYTHING.with_surfaces();
        Some(r.precompile(&request).total)
    };
    let (Some(flat), Some(a), Some(b), Some(both)) = (
        planned(&[Surface::of(height_only(SMOOTH))]),
        planned(&[plain]),
        planned(&[shadowed]),
        planned(&[plain, shadowed]),
    ) else {
        return;
    };
    eprintln!("warm-up jobs: {flat} flat, {a} plain, {b} shadowed, {both} both");
    assert!(a > flat);
    assert_eq!(a, b);
    assert_eq!(both, a + (b - flat));
}

/// A warm-up plans what the surfaces seen need and no more: none of the
/// march's pipelines without a parallax, and the depth ones only for a
/// surface that writes it.
#[test]
fn only_a_parallax_plans_the_march_and_write_depth() {
    let _g = gpu();
    // `Some(None)`: a surface with maps and no parallax.
    let planned = |surface: Option<Option<u8>>| {
        let mut r = renderer()?;
        if let Some(flags) = surface {
            let mut s = Surface::of(height_only(SMOOTH));
            if let Some(flags) = flags {
                s = with(
                    s,
                    Parallax {
                        flags,
                        ..parallax(60, 24)
                    },
                );
            }
            s.over(&mut r, &ModelParams::DEFAULT);
        }
        let request = PrecompileRequest::EVERYTHING.with_surfaces();
        Some(r.precompile(&request).total)
    };
    let (Some(none), Some(plain), Some(marched), Some(deep)) = (
        planned(None),
        planned(Some(None)),
        planned(Some(Some(0))),
        planned(Some(Some(Parallax::WRITE_DEPTH))),
    ) else {
        return;
    };
    eprintln!(
        "warm-up jobs: {none} with no surface, {plain} without a parallax, \
         {marched} with one, {deep} writing depth"
    );
    assert_eq!(none, plain);
    assert!(marched > plain);
    assert!(deep > marched);
}

/// The march is in no pipeline a warm-up built before a parallax was seen.
/// With the flat pipelines there, its first frame waits for nothing and shows
/// the surface flat; a warm-up asked to block shows the relief from that
/// frame.
#[test]
fn a_parallax_first_drawn_after_the_warm_up_does_not_stall() {
    let _g = gpu();
    // The whole march, and the plain one of a surface without a shadow.
    for flags in [Parallax::SHADOW, 0] {
        let p = Parallax {
            flags,
            ..parallax(100, 48)
        };
        stands_in_flat_until_built(p);
    }
}

fn stands_in_flat_until_built(p: Parallax) {
    let scene = floor(with(Surface::of(height_only(STEPPED)), p));
    let flat = floor(Surface::of(height_only(STEPPED)));
    let warmed = |mode| {
        let mut r = renderer()?;
        level(&mut r, SurfaceSetting::Medium);
        scene.upload(&mut r);
        flat.upload(&mut r);
        let mut request = PrecompileRequest::EVERYTHING.with_surfaces();
        request.mode = mode;
        r.precompile(&request);
        let t0 = std::time::Instant::now();
        while !r.precompile_status().is_done() {
            assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
            flat.draw(&mut r);
        }
        Some(r)
    };
    let (Some(mut lazy), Some(mut r)) = (renderer(), warmed(PrecompileMode::Background)) else {
        return;
    };
    level(&mut lazy, SurfaceSetting::Medium);
    scene.upload(&mut lazy);
    let want = scene.draw(&mut lazy);
    let plain = flat.draw(&mut r);
    assert!(count(&apart(&want, &plain, 24)) > 2_000, "no relief to see");
    let gate = r.hold_precompile();
    let late = gate.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        late.release();
    });
    let before = r.pipeline_counts().render_thread;
    let first = scene.draw(&mut r);
    assert_eq!(r.pipeline_counts().render_thread - before, 0);
    assert!(!gate.is_open(), "the frame waited for the warm-up");
    assert!(
        count(&apart(&first, &want, 24)) > 2_000,
        "marched already: nothing was held"
    );
    gate.release();
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        scene.draw(&mut r);
    }
    assert_eq!(scene.draw(&mut r), want);
    assert_eq!(r.pipeline_counts().render_thread - before, 0);

    let Some(mut r) = warmed(PrecompileMode::Blocking) else {
        return;
    };
    assert_eq!(scene.draw(&mut r), want);
    let Some(mut r) = warmed(PrecompileMode::Blocking) else {
        return;
    };
    let p = Parallax {
        flags: Parallax::WRITE_DEPTH,
        ..parallax(100, 48)
    };
    let deep = floor(with(Surface::of(height_only(STEPPED)), p));
    let first = deep.draw(&mut r);
    assert!(
        count(&apart(&first, &plain, 24)) > 2_000,
        "flat under a blocking warm-up"
    );
}

/// Layers alone bring no texture of numbers, so a warm-up of everything built
/// no pipeline of a surface: a parallax over them shows from its first frame,
/// and nothing flat is compiled to be thrown away.
#[test]
fn a_parallax_over_layers_alone_shows_from_its_first_frame() {
    let _g = gpu();
    let scene = floor(with(layered(), parallax(100, 48)));
    let bare = floor(Surface::NONE);
    let (Some(mut lazy), Some(mut r)) = (renderer(), renderer()) else {
        return;
    };
    level(&mut lazy, SurfaceSetting::Medium);
    level(&mut r, SurfaceSetting::Medium);
    scene.upload(&mut lazy);
    let want = scene.draw(&mut lazy);
    scene.upload(&mut r);
    r.precompile(&PrecompileRequest::EVERYTHING);
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        bare.draw(&mut r);
    }
    assert_eq!(scene.draw(&mut r), want);
}

/// A game warms up before it draws: the depth pipelines of a surface first
/// seen afterwards are warmed too, and its first frame builds none of them.
/// A scene shows its surfaces as it draws them. The first frame of one that
/// writes depth, after a whole background warm-up, builds nothing and waits
/// for nothing: it draws without the written depth until its pipelines are
/// in.
#[test]
fn a_depth_surface_first_drawn_after_the_warm_up_does_not_stall() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::Medium);
    let p = Parallax {
        flags: Parallax::WRITE_DEPTH,
        ..parallax(100, 48)
    };
    let s = sheet_under(&floor(with(Surface::of(height_only(STEPPED)), p)));
    s.upload(&mut r);
    let flat = floor(Surface::of(height_only(STEPPED)));
    flat.upload(&mut r);
    r.precompile(&PrecompileRequest::EVERYTHING.with_surfaces());
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        flat.draw(&mut r);
    }
    flat.draw(&mut r);
    // The workers hold what the first sight of the surface has them build.
    let gate = r.hold_precompile();
    let late = gate.clone();
    std::thread::spawn(move || {
        // (A frame that waited for a held job would never come back.)
        std::thread::sleep(std::time::Duration::from_secs(30));
        late.release();
    });
    let red = |frame: &[u8]| {
        let (pixels, _) = frame.as_chunks::<4>();
        pixels.iter().filter(|p| p[0] > 100 && p[1] < 30).count()
    };
    let before = r.pipeline_counts().render_thread;
    let first = s.draw(&mut r);
    assert_eq!(r.pipeline_counts().render_thread - before, 0);
    assert!(!gate.is_open(), "the frame waited for the warm-up");
    assert!(!r.precompile_status().is_done());
    assert!(
        red(&first) < 50,
        "drawn without the written depth: {}",
        red(&first)
    );
    gate.release();
    let t0 = std::time::Instant::now();
    while !r.precompile_status().is_done() {
        assert!(t0.elapsed().as_secs() < 300, "{:?}", r.precompile_status());
        s.draw(&mut r);
    }
    let then = s.draw(&mut r);
    assert_eq!(r.pipeline_counts().render_thread - before, 0);
    assert!(red(&then) > 2_000, "{}", red(&then));
}

/// The lamps' half of a caster not shadowing itself (ADR 0122 §6).
#[test]
fn a_casting_parallax_wall_does_not_shadow_itself_under_a_lamp() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    for (depth, write_depth) in [(20, false), (100, false), (100, true)] {
        let mut p = parallax(depth, 24);
        if write_depth {
            p.flags |= Parallax::WRITE_DEPTH;
        }
        let mut s = wall(with(Surface::of(height_only(STEPPED)), p));
        // No sun: the lamp is the only light that casts.
        s.linear = Some(LinearLight {
            sun: Vec3::ZERO,
            ..linear()
        });
        let lamp = LocalLight::point(Vec3::new(-0.7, 1.3, -1.6), Color::WHITE, 6.0);
        s.lamps = vec![lamp];
        s.upload(&mut r);
        let mut go = |cast: ShadowCast| {
            s.draw_by(&mut r, |r| {
                r.set_shadows(Some(&ShadowSettings::DEFAULT));
                r.set_light_shadows(&[LightShadow::of(&lamp)]);
                let mut params = s.panels[0].params_in(r);
                params.shadow = cast;
                r.draw_model_matrix(
                    s.panels[0].model,
                    &Mat34::IDENTITY,
                    Material::VertexLit,
                    &params,
                );
            })
        };
        let plain = go(ShadowCast::None);
        let cast = go(ShadowCast::Mesh);
        save(&format!("self-lamp-{depth}-{write_depth}"), &cast);
        let off = count(&apart(&plain, &cast, 2));
        assert!(
            off <= 40,
            "{depth} mm, write_depth {write_depth}: {off} pixels shadowed"
        );
    }
}

/// The march reads its heights at a level it works out itself (`surf_lod`):
/// a height map seen small is read from the level its pixels cover, by the
/// base's coordinate and by a layer's own repeats. Levels 1 to 4 hold one
/// height and the others another, so a wrong level moves the picture.
#[test]
fn the_march_reads_the_level_the_pixels_cover() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    level(&mut r, SurfaceSetting::High);
    // One height (or a slot's alpha) for a level, as a block of its format.
    let block = |format: CompressedFormat, v: u8| -> Vec<u8> {
        match format {
            CompressedFormat::Bc4 => vec![v, v, 0, 0, 0, 0, 0, 0],
            // Alpha, then a middle grey (an overlay leaves the color).
            _ => vec![v, v, 0, 0, 0, 0, 0, 0, 0x10, 0x84, 0x10, 0x84, 0, 0, 0, 0],
        }
    };
    let upload = |r: &mut PcRenderer, name: &str, side: u32, format, mipped: bool| {
        let levels = if mipped {
            trino_core::mip::levels(side, side)
        } else {
            1
        };
        let chain: Vec<Vec<u8>> = (0..levels)
            .map(|l| {
                let v = if !mipped || (1..=4).contains(&l) {
                    40
                } else {
                    255
                };
                let (w, h) = trino_core::mip::level_size(side, side, l);
                block(format, v).repeat((w / 4 * (h / 4)) as usize)
            })
            .collect();
        let levels: Vec<&[u8]> = chain.iter().map(Vec::as_slice).collect();
        r.upload_sprite_compressed_levels(sprite(name), side, side, format, &levels, None)
    };
    let deep = parallax(100, 32);
    let by_height = with(Surface::of(height_only("sprites/mips-height")), deep);
    let by_layer = with(
        Surface::NONE.with_layers(SurfaceLayers::new(sprite("sprites/mips-mask"), 1.0).with(
            0,
            SurfaceLayer::new(sprite("sprites/mips-slot"), 8.0, LayerBlend::Overlay),
        )),
        Parallax {
            depth_mm: 100,
            ..deep
        },
    );
    for (what, surface, name, side, format) in [
        (
            "height",
            by_height,
            "sprites/mips-height",
            1024,
            CompressedFormat::Bc4,
        ),
        (
            "layer",
            by_layer,
            "sprites/mips-slot",
            128,
            CompressedFormat::Bc3,
        ),
    ] {
        let mut s = wall(surface);
        s.pictures.insert(
            sprite("sprites/mips-mask"),
            Picture::of(SIDE, |_, _| [1.0, 0.0, 0.0, 0.0]),
        );
        s.upload(&mut r);
        let mut frame = |mipped| {
            if !upload(&mut r, name, side, format, mipped) {
                return None;
            }
            Some(s.draw(&mut r))
        };
        let (Some(flat), Some(mipped)) = (frame(false), frame(true)) else {
            eprintln!("no {format:?} on this adapter");
            return;
        };
        let off = count(&apart(&flat, &mipped, 3));
        save(&format!("mips-{what}"), &mipped);
        eprintln!("{what}: {off} pixels read another level");
        assert!(off <= 40, "{what}: {off} pixels");
    }
}

// --- the cost ------------------------------------------------------------

/// A flat quad: corners left-below, left-above, right-above, right-below, the
/// picture repeating every `tile` metres.
fn quad(name: &str, c: [Vec3; 4], tile: f32, surface: Surface) -> Panel {
    let long = |v: Vec3| v.dot(v).sqrt();
    let w = long(c[3] - c[0]) / tile;
    let h = long(c[1] - c[0]) / tile;
    Panel {
        model: model(name),
        p: c,
        uv: [
            Vec2::new(0.0, h),
            Vec2::new(0.0, 0.0),
            Vec2::new(w, 0.0),
            Vec2::new(w, h),
        ],
        base: sprite(BASE),
        surface,
        params: ModelParams {
            gloss: 90,
            filter: TexFilter::Bilinear,
            ..ModelParams::DEFAULT
        },
        march: [255; 4],
    }
}

/// A street: a paved floor and a stone wall with parallax, and a plain wall
/// opposite. `bare`: the surfaces are a height map alone, whose slopes the
/// march reads with three samples more.
fn street(parallax_of: Option<Parallax>, bare: bool) -> RefScene {
    let plain = if bare {
        Surface::of(height_only(SMOOTH))
    } else {
        Surface::of(SurfaceMaps {
            height: sprite(SMOOTH),
            ..SurfaceMaps::new(sprite(NORMAL), sprite(ORM))
        })
    };
    let paved = Surface {
        parallax: parallax_of,
        ..plain
    };
    let v = Vec3::new;
    let (x, top, far) = (2.5, 4.0, 40.0);
    let mut s = scene(
        vec![
            quad(
                "models/street-floor",
                [
                    v(-x, 0.0, -2.0),
                    v(-x, 0.0, far),
                    v(x, 0.0, far),
                    v(x, 0.0, -2.0),
                ],
                2.0,
                paved,
            ),
            quad(
                "models/street-left",
                [
                    v(-x, 0.0, -2.0),
                    v(-x, top, -2.0),
                    v(-x, top, far),
                    v(-x, 0.0, far),
                ],
                2.0,
                paved,
            ),
            quad(
                "models/street-right",
                [
                    v(x, 0.0, far),
                    v(x, top, far),
                    v(x, top, -2.0),
                    v(x, 0.0, -2.0),
                ],
                2.0,
                plain,
            ),
        ],
        v(0.6, 1.6, -1.0),
        v(-0.4, 1.2, 8.0),
    );
    let big = |f: &dyn Fn(f32, f32) -> [f32; 4]| Picture::of(512, f);
    s.pictures.insert(sprite(BASE), big(&bricks));
    s.pictures
        .insert(sprite(SMOOTH), big(&|u, v| [hills(u, v); 4]));
    s.pictures
        .insert(sprite(NORMAL), Picture::normal_of(512, hills, 0.08, WIDE));
    s.linear = Some(linear());
    s
}

/// The pictures as the PC bake uploads them: block compressed (a height is
/// one channel, BC4), with their mipmap chains.
fn upload_baked(r: &mut PcRenderer, s: &RefScene) {
    for (id, p) in &s.pictures {
        let (bake, format, mean) = if *id == sprite(SMOOTH) {
            (BcFormat::Bc4, CompressedFormat::Bc4, MipAlpha::Linear)
        } else if *id == sprite(NORMAL) {
            (BcFormat::Bc5, CompressedFormat::Bc5, MipAlpha::Normal)
        } else if *id == sprite(ORM) {
            (BcFormat::Bc7, CompressedFormat::Bc7, MipAlpha::Linear)
        } else {
            (BcFormat::Bc7, CompressedFormat::Bc7, MipAlpha::Opacity)
        };
        let chain = bake.encode_chain(p.side, p.side, &p.rgba, mean);
        let levels = bake.levels(p.side, p.side, &chain).expect("the chain");
        assert!(r.upload_sprite_compressed_levels(*id, p.side, p.side, format, &levels, None));
    }
    for p in &s.panels {
        r.upload_mesh(p.model, blob_of(std::slice::from_ref(p)));
    }
}

/// The shader clock the card is at.
fn clock() -> String {
    let all = std::fs::read_to_string("/sys/class/drm/card1/device/pp_dpm_sclk");
    let all = all.unwrap_or_default();
    let now = all.lines().find(|l| l.ends_with('*'));
    now.unwrap_or("unknown").to_string()
}

#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn cost_of_parallax_at_1080p() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let size = (1920, 1080);
    r.set_internal_size(size.0, size.1);
    eprintln!("adapter: {}", r.adapter_info());
    let p = Parallax {
        depth_mm: 40,
        steps: 24,
        fade_dm: [120, 180],
        flags: Parallax::SHADOW,
    };
    let quality = |surface| {
        let mut q = QualitySettings {
            surface,
            msaa: 4,
            ..QualitySettings::HIGH
        };
        // Pinned at 1: the renderer times each frame on the GPU.
        q.dynamic_resolution = Some(trino_core::DynRes {
            target_us: 1_000_000,
            min_scale: 1.0,
            max_scale: 1.0,
        });
        q
    };
    let block = |r: &mut PcRenderer, s: &RefScene, surface, n: usize| {
        r.apply_quality(&quality(surface));
        let mut times = Vec::new();
        for i in 0..n + 4 {
            // (One frame of a pass with the timer's read-back.)
            s.draw_only(r);
            r.wait_gpu();
            if i >= 4 {
                times.push(r.gpu_frame_us() as f64 / 1000.0);
            }
        }
        median(&mut times)
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/parallax");
    let tag = std::env::var("PARALLAX_BENCH_TAG").unwrap_or_default();
    for (kind, bare) in [("normal map", false), ("height only", true)] {
        let flat = street(None, bare);
        let deep = street(Some(p), bare);
        let writes = street(
            Some(Parallax {
                flags: Parallax::SHADOW | Parallax::WRITE_DEPTH,
                ..p
            }),
            bare,
        );
        upload_baked(&mut r, &flat);
        upload_baked(&mut r, &deep);
        upload_baked(&mut r, &writes);
        r.apply_quality(&quality(SurfaceSetting::Medium));
        // How much of the frame marches.
        assert!(r.set_debug_view(DebugView::Steps));
        deep.draw(&mut r);
        let values = r.read_view_values().expect("a view reads back");
        r.set_debug_view(DebugView::Off);
        let marched: Vec<u32> = values
            .iter()
            .filter(|v| v[3] > 0.0 && v[0] > 0.0)
            .map(|v| (v[0] + 0.5) as u32)
            .collect();
        let share = marched.len() as f32 / values.len() as f32;
        let mean = marched.iter().sum::<u32>() as f32 / marched.len().max(1) as f32;
        eprintln!(
            "{kind}: marched {:.0}% of the frame, {mean:.1} samples a pixel",
            share * 100.0
        );
        let frame = deep.draw(&mut r);
        write_png(
            &dir.join(format!("cost{tag}, {kind}.png")),
            size.0,
            size.1,
            &frame,
        );
        // The clock warmed first.
        for _ in 0..8 {
            block(&mut r, &deep, SurfaceSetting::High, 60);
        }
        let cases: [(&str, &RefScene, SurfaceSetting); 4] = [
            ("one shift (Low)", &deep, SurfaceSetting::Low),
            ("march (Medium)", &deep, SurfaceSetting::Medium),
            ("march and shadow (High)", &deep, SurfaceSetting::High),
            ("High, writing depth", &writes, SurfaceSetting::High),
        ];
        for (name, s, level) in cases {
            let (mut base, mut with, mut deltas) = (Vec::new(), Vec::new(), Vec::new());
            for pair in 0..24 {
                let (a, b) = if pair % 2 == 0 {
                    let a = block(&mut r, &flat, level, 10);
                    (a, block(&mut r, s, level, 10))
                } else {
                    let b = block(&mut r, s, level, 10);
                    (block(&mut r, &flat, level, 10), b)
                };
                base.push(a);
                with.push(b);
                deltas.push(b - a);
            }
            eprintln!(
                "{kind}, {name}: maps {:.2} ms, with parallax {:.2} ms, difference {:.2} ms at {}",
                median(&mut base),
                median(&mut with),
                median(&mut deltas),
                clock()
            );
        }
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

/// A caster is asked about where the sun's ray through the point shown
/// crosses its face (in a composited frame it is cast from the bottom of its
/// relief): its relief is not in its own shadow.
#[test]
fn a_casting_parallax_wall_does_not_shadow_itself() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let surface = with(Surface::of(height_only(STEPPED)), parallax(100, 24));
    for (lit, write_depth) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut surface = surface;
        if write_depth {
            surface.parallax.as_mut().unwrap().flags |= Parallax::WRITE_DEPTH;
        }
        for (name, mut s) in [("wall", wall(surface)), ("grazing", grazing(surface))] {
            s.linear = lit.then(linear);
            for at in [SurfaceSetting::Low, SurfaceSetting::High] {
                level(&mut r, at);
                // One map, then the sun's in cascades: both sink the casters.
                for cascades in [1, 3] {
                    let plain = shadowed(&mut r, &s, &[false], cascades);
                    let cast = shadowed(&mut r, &s, &[true], cascades);
                    let off = apart(&plain, &cast, 2);
                    let name = format!("self-{name}-{lit}-{write_depth}-{at:?}-{cascades}");
                    save(&name, &cast);
                    assert!(count(&off) <= 40, "{name}: {} pixels shadowed", count(&off));
                }
            }
        }
    }
}

/// Another object's shadow lands on the surface shown, not on its face: over a
/// relief of one depth, where it lands on a wall that far back. Composited
/// without `write_depth` it stays on the face, as the depth there says.
#[test]
fn a_shadow_lands_on_the_surface_the_parallax_shows() {
    let _gpu = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    const FLOOR: &str = "sprites/flat_h";
    let depth = 200;
    // (One map, then the sun's in cascades.)
    let ways = [(false, false), (false, true), (true, false), (true, true)];
    for ((lit, write_depth), cascades) in ways.into_iter().flat_map(|w| [(w, 1), (w, 3)]) {
        let mut p = parallax(depth, 24);
        if write_depth {
            p.flags |= Parallax::WRITE_DEPTH;
        }
        let shown = with(Surface::of(height_only(FLOOR)), p);
        let scene_of = |surface: Surface, back: f32| {
            let mut s = wall(surface);
            s.panels[0].p = s.panels[0].p.map(|c| c + Vec3::new(0.0, 0.0, back));
            s.panels.push(occluder());
            s.pictures
                .insert(sprite(FLOOR), Picture::of(SIDE, |_, _| [0.0; 4]));
            s.linear = lit.then(linear);
            s
        };
        level(&mut r, SurfaceSetting::High);
        // The shadow's pixels, and the pixels the wall is lit on.
        let shadow = |r: &mut PcRenderer, s: &RefScene| {
            let without = shadowed(r, s, &[false, false], cascades);
            let with = shadowed(r, s, &[false, true], cascades);
            (apart(&without, &with, 8), without, with)
        };
        let far = depth as f32 * 1e-3;
        let (on_face, ..) = shadow(&mut r, &scene_of(Surface::NONE, 0.0));
        let (behind, behind_lit, _) = shadow(&mut r, &scene_of(Surface::NONE, far));
        let (got, got_lit, got_frame) = shadow(&mut r, &scene_of(shown, 0.0));
        let name = format!("shadow-on-{lit}-{write_depth}-{cascades}");
        save(&name, &got_frame);
        // (Only where both walls show the same: the outlines differ.)
        let same = apart(&got_lit, &behind_lit, 2);
        let differ = |want: &[bool]| {
            let all = got.iter().zip(want).zip(&same);
            all.filter(|((g, w), s)| !**s && g != w).count()
        };
        let size = count(&got);
        eprintln!(
            "{name}: {size} shadowed pixels, {} off the back wall's, {} off the face's",
            differ(&behind),
            differ(&on_face)
        );
        assert!(size > 500, "{name}: no shadow");
        let (home, away) = if lit || write_depth {
            (differ(&behind), differ(&on_face))
        } else {
            let all = got.iter().zip(&on_face);
            (all.filter(|(g, w)| g != w).count(), differ(&behind))
        };
        assert!(home * 8 < size, "{name}: {home} of {size} off");
        assert!(away > home * 3, "{name}: {away} against {home}");
    }
}

// --- the march's shares under what a player's settings turn on ---------------

/// `scene`'s first panel as it is, or (`share`) with the strip fixture's
/// shares: none of the march at one edge, all of it at the other.
fn with_share(mut scene: RefScene, share: bool, strip: &str) -> RefScene {
    if share {
        scene.panels[0].model = model(strip);
        scene.panels[0].march = [0, 0, 255, 255];
    }
    scene
}

/// `scene`'s first panel with an `RLFW` that leaves the march everything
/// (which `blob_of` does not write: appended here).
fn with_whole_shares(r: &mut PcRenderer, mut scene: RefScene, name: &str) -> RefScene {
    let mut blob = blob_of(std::slice::from_ref(&scene.panels[0]));
    blob.extend_from_slice(b"RLFW");
    blob.extend(4u32.to_le_bytes());
    blob.extend([255u8; 4]);
    scene.upload(r);
    scene.panels[0].model = model(name);
    r.upload_mesh(scene.panels[0].model, blob);
    scene
}

/// Pixels that are not the clear color's (a frame of `begin_frame` alone).
fn drawn(r: &mut PcRenderer, s: &RefScene, frame: &[u8]) -> usize {
    let clear = s.draw_by(r, |_| {});
    count(&apart(frame, &clear, 8))
}

/// Why `a` is not `b` within the file's limit, if it is not: 1/255 mean, and
/// 0.5 % of the `of` drawn pixels past 2/255 (a cliff's sample, and under
/// MSAA an edge's coverage, on the other side).
fn unlike(what: &str, a: &[u8], b: &[u8], of: usize) -> Option<String> {
    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    let sum: u64 = pixels
        .flat_map(|(a, b)| (0..3).map(|c| u64::from(a[c].abs_diff(b[c]))))
        .sum();
    let mean = sum as f64 / (a.len() / 4 * 3) as f64;
    let past = count(&apart(a, b, 2));
    eprintln!("{what}: mean {mean:.3}, {past} of {of} past 2/255");
    (mean > 1.0 || past * 200 > of).then(|| format!("{what}: mean {mean}, {past} of {of}"))
}

/// With 4x MSAA, the parallax's own shadow, `write_depth` and all three, a
/// mesh with march shares is drawn on the GPU path as the CPU path draws it,
/// as the same mesh without them is. A wall, and a floor with a red sheet
/// under it (what `write_depth` moves). Shares that leave the march
/// everything are the mesh without the section, byte for byte.
#[test]
fn the_share_holds_under_msaa_self_shadow_and_write_depth() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let cases = [
        ("msaa", 4, 0),
        ("self shadow", 1, Parallax::SHADOW),
        ("write depth", 1, Parallax::WRITE_DEPTH),
        ("all three", 4, Parallax::SHADOW | Parallax::WRITE_DEPTH),
    ];
    let red = |frame: &[u8]| {
        let (pixels, _) = frame.as_chunks::<4>();
        pixels.iter().filter(|p| p[0] > 100 && p[1] < 30).count()
    };
    let mut failed = Vec::new();
    for (case, msaa, flags) in cases {
        r.apply_quality(&QualitySettings {
            surface: SurfaceSetting::High,
            msaa,
            ..QualitySettings::HIGH
        });
        assert_eq!(r.msaa(), u32::from(msaa), "{case}");
        let surface = with(
            Surface::of(height_only(STEPPED)),
            Parallax {
                flags,
                ..parallax(100, 48)
            },
        );
        for (tier, lit) in [("base", false), ("linear", true)] {
            // The wall with the shadow flag and without: the flag is on.
            let mut seen_red = [0; 2];
            for share in [false, true] {
                let kind = if share { "shares" } else { "control" };
                let mut walls = with_share(wall(surface), share, "models/wall-of-a-strip");
                walls.linear = lit.then(linear);
                let mut under = with_share(floor(surface), share, "models/floor-of-a-strip");
                under.linear = lit.then(linear);
                let under = sheet_under(&under);
                for (place, s) in [("wall", &walls), ("floor", &under)] {
                    s.upload(&mut r);
                    r.set_hw_tnl(false);
                    let cpu = s.draw(&mut r);
                    assert_eq!(r.stats().tnl.pc_gpu_draws, 0, "{case}, {place}");
                    r.set_hw_tnl(true);
                    let gpu = s.draw(&mut r);
                    assert!(r.stats().tnl.pc_gpu_draws > 0, "{case}, {place}");
                    let what = format!("share {case}, {place}, {tier}, {kind}");
                    save(&what, &gpu);
                    let of = drawn(&mut r, s, &cpu);
                    assert!(of > 20_000, "{what}: {of}");
                    failed.extend(unlike(&what, &gpu, &cpu, of));
                    if place == "floor" {
                        seen_red[share as usize] = red(&gpu);
                    }
                }
            }
            // The sheet shows through only where depth is written, and less
            // of it where the share leaves the march less depth.
            if flags & Parallax::WRITE_DEPTH != 0 {
                let [whole, part] = seen_red;
                assert!(part > 500 && whole > part + 500, "{case}: {seen_red:?}");
            } else {
                assert!(seen_red.iter().all(|&n| n < 50), "{case}: {seen_red:?}");
            }
            // Shares are seen; whole shares are no shares.
            let mut plain = wall(surface);
            plain.linear = lit.then(linear);
            let mut strip = with_share(wall(surface), true, "models/wall-of-a-strip");
            strip.linear = lit.then(linear);
            let mut whole = wall(surface);
            whole.linear = lit.then(linear);
            let whole = with_whole_shares(&mut r, whole, "models/wall-whole");
            plain.upload(&mut r);
            strip.upload(&mut r);
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                let (a, b) = (plain.draw(&mut r), whole.draw(&mut r));
                assert!(
                    a == b,
                    "{case}, {tier}, gpu {hw}: whole shares moved pixels"
                );
                let moved = count(&apart(&a, &strip.draw(&mut r), 8));
                assert!(moved > 2_000, "{case}, {tier}, gpu {hw}: {moved}");
            }
        }
        if flags & Parallax::SHADOW != 0 {
            let s = with_share(wall(surface), true, "models/wall-of-a-strip");
            let mut off = surface;
            off.parallax.as_mut().unwrap().flags &= !Parallax::SHADOW;
            let plain = with_share(wall(off), true, "models/wall-of-a-strip");
            r.set_hw_tnl(true);
            plain.upload(&mut r);
            let a = plain.draw(&mut r);
            s.upload(&mut r);
            let moved = count(&apart(&a, &s.draw(&mut r), 8));
            assert!(moved > 200, "{case}: the shadow shades {moved} pixels");
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The Low and the Medium presets: a mesh with march shares draws, and a
/// share moves no pixel where no march runs (the Low preset, a surface with
/// no parallax or no depth, a wall past the fade), byte for byte, on both
/// paths. The Medium preset marches one shift: the GPU path is the CPU's.
#[test]
fn at_low_and_medium_a_share_is_nothing_without_a_march() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let heights = Surface::of(height_only(STEPPED));
    let deep = parallax(100, 48);
    let surfaces = [
        ("marched", with(heights, deep)),
        ("no parallax", heights),
        (
            "no depth",
            with(
                heights,
                Parallax {
                    depth_mm: 0,
                    ..deep
                },
            ),
        ),
        (
            "past the fade",
            with(
                heights,
                Parallax {
                    fade_dm: [1, 2],
                    ..deep
                },
            ),
        ),
    ];
    let presets = [QualitySettings::LOW, QualitySettings::MEDIUM];
    let mut failed = Vec::new();
    for preset in presets {
        r.apply_quality(&QualitySettings {
            // A scale that follows the frame's time is not two equal frames.
            dynamic_resolution: None,
            ..preset
        });
        let key = preset.surface.key();
        for (name, surface) in surfaces {
            let marches = name == "marched" && preset.surface != SurfaceSetting::Off;
            for (tier, lit) in [("base", false), ("linear", true)] {
                let mut plain = wall(surface);
                plain.linear = lit.then(linear);
                let mut strip = with_share(wall(surface), true, "models/wall-of-a-strip");
                strip.linear = lit.then(linear);
                plain.upload(&mut r);
                strip.upload(&mut r);
                let mut of_paths = Vec::new();
                for hw in [false, true] {
                    r.set_hw_tnl(hw);
                    let (a, b) = (plain.draw(&mut r), strip.draw(&mut r));
                    let what = format!("surface {key}, {name}, {tier}, gpu {hw}");
                    save(&format!("share {what}"), &b);
                    let of = drawn(&mut r, &strip, &b);
                    assert!(of > 20_000, "{what}: {of}");
                    let moved = count(&apart(&a, &b, 8));
                    if marches {
                        assert!(moved > 500, "{what}: the share moved {moved}");
                    } else if a != b {
                        failed.push(format!("{what}: the share moved pixels ({moved} past 8)"));
                    }
                    of_paths.push((b, of));
                }
                let what = format!("surface {key}, {name}, {tier}, paths");
                failed.extend(unlike(&what, &of_paths[1].0, &of_paths[0].0, of_paths[0].1));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A run whose every copy is past the fade's end takes the pipeline without
/// the parallax, and that changes no byte: at every step of a walk from
/// inside the fade to past it, with the cut and without, at High and Medium,
/// in the base tier and the linear one, at 1x and 4x MSAA. One near copy
/// keeps a run marched, and a surface that writes depth keeps its pipeline.
#[test]
fn past_the_fade_the_pipeline_without_the_march_draws_the_same() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    // The march ends 3 m from the eye.
    let faded = |p: Parallax| Parallax {
        fade_dm: [20, 30],
        ..p
    };
    let deep = faded(parallax(80, 24));
    let maps = SurfaceMaps::new(sprite(NORMAL), sprite(ORM)).with_height(sprite(STEPPED), 0);
    let plain = Parallax { flags: 0, ..deep };
    let surfaces = [
        ("height", with(Surface::of(height_only(SMOOTH)), deep)),
        ("plain", with(Surface::of(height_only(SMOOTH)), plain)),
        ("maps", with(Surface::of(maps), deep)),
        ("layers", with(layered(), deep)),
    ];
    // From the eye to the panel's middle, its sphere 1.4 m around it: the
    // whole of it passes 3 m at 4.4 m.
    let walk = [2.6, 3.9, 4.3, 4.5, 4.8, 6.0];
    let from = |s: &mut RefScene, away: f32| {
        let toward = Vec3::new(0.55, 0.25, -0.8);
        let len = toward.dot(toward).sqrt();
        s.camera.target = Vec3::new(0.0, WIDE * 0.5, 0.0);
        s.camera.eye = s.camera.target + toward * (away / len);
    };
    for preset in [SurfaceSetting::High, SurfaceSetting::Medium] {
        level(&mut r, preset);
        for msaa in [false, true] {
            r.set_msaa(msaa);
            for linear in [None, Some(linear())] {
                for (name, surface) in surfaces {
                    let mut s = wall(surface);
                    s.linear = linear;
                    s.upload(&mut r);
                    let mut cuts = Vec::new();
                    for away in walk {
                        from(&mut s, away);
                        r.set_march_cut(false);
                        let marched = s.draw(&mut r);
                        assert_eq!(r.marches_cut(), 0);
                        r.set_march_cut(true);
                        let cut = s.draw(&mut r);
                        cuts.push(r.marches_cut());
                        let apart = count(&apart(&marched, &cut, 0));
                        assert_eq!(
                            apart,
                            0,
                            "{name} at {away} m, {preset:?}, msaa {msaa}, linear {}",
                            linear.is_some()
                        );
                    }
                    assert_eq!(cuts, [0, 0, 0, 1, 1, 1], "{name}");
                }
            }
        }
    }
    r.set_msaa(false);
    level(&mut r, SurfaceSetting::High);

    // Copies of one call: one near keeps them all marched.
    let mut s = wall(surfaces[0].1);
    s.upload(&mut r);
    from(&mut s, 5.0);
    let away = Vec3::new(-0.55, -0.25, 0.8) * 3.0;
    let copy = |at: Vec3| {
        let mut m = Mat34::IDENTITY;
        (m.m[0][3], m.m[1][3], m.m[2][3]) = (at.x, at.y, at.z);
        Instance::new(m)
    };
    for (copies, cut) in [
        ([copy(Vec3::ZERO), copy(away * -0.8)], 0),
        ([copy(Vec3::ZERO), copy(away)], 1),
    ] {
        s.draw_by(&mut r, |r| {
            let p = &s.panels[0];
            let params = p.params_in(r);
            r.draw_model_instances(p.model, &copies, &params);
        });
        assert_eq!(r.marches_cut(), cut);
    }

    // A depth of its own is written by the march's pipeline alone.
    let writes = Parallax {
        flags: Parallax::SHADOW | Parallax::WRITE_DEPTH,
        ..deep
    };
    let mut s = wall(with(Surface::of(height_only(SMOOTH)), writes));
    s.upload(&mut r);
    from(&mut s, 6.0);
    s.draw(&mut r);
    assert_eq!(r.marches_cut(), 0);

    // A decal that marches the wall under it keeps its pipeline.
    let mut s = wall(with(Surface::of(height_only(SMOOTH)), deep));
    s.upload(&mut r);
    from(&mut s, 6.0);
    r.set_march_cut(false);
    let marched = marked(&mut r, &s, Some(deep));
    r.set_march_cut(true);
    let cut = marked(&mut r, &s, Some(deep));
    assert_eq!(r.marches_cut(), 1, "the wall's alone");
    assert_eq!(count(&apart(&marched, &cut, 0)), 0);
}

// --- a decal over a marched wall (ADR 0129 §8) -------------------------------

const TURNED: &str = "sprites/bricks_turned";

/// The part of `wall` between the coordinates `lo` and `hi` as a projected
/// decal of it: the same bricks in a picture of its own, turned a quarter,
/// its coordinates turned with it, and the wall's in `UV2 `.
fn mark(wall: &Panel, lo: f32, hi: f32, under: Option<Parallax>) -> (Panel, Vec<u8>) {
    mark_from(wall, lo, hi, under, Vec2::ZERO)
}

/// [`mark`] with the wall's coordinates `shift` whole repeats away: the same
/// picture of the wall.
fn mark_from(
    wall: &Panel,
    lo: f32,
    hi: f32,
    under: Option<Parallax>,
    shift: Vec2,
) -> (Panel, Vec<u8>) {
    // The wall's place of a coordinate, by the corners that have (0, 0),
    // (1, 0) and (0, 1): the decal's triangles are cut as the wall's.
    let corner = |u: f32, v: f32| {
        let has = wall.uv.iter().position(|&c| c == Vec2::new(u, v));
        wall.p[has.expect("an upright wall")]
    };
    let o = corner(0.0, 0.0);
    let (across, down) = (corner(1.0, 0.0) - o, corner(0.0, 1.0) - o);
    let at = |uv: Vec2| o + across * uv.x + down * uv.y;
    let wall_uv = wall
        .uv
        .map(|c| Vec2::new(lo + (hi - lo) * c.x, lo + (hi - lo) * c.y));
    let mut decal = wall.clone();
    decal.model = model("models/mark");
    decal.p = wall_uv.map(at);
    decal.uv = wall_uv.map(|uv| Vec2::new(uv.y, 1.0 - uv.x));
    decal.base = sprite(TURNED);
    decal.surface = match under {
        Some(p) => {
            let flags = p.flags | Parallax::UNDER;
            with(Surface::of(wall.surface.maps), Parallax { flags, ..p })
        }
        None => Surface::NONE,
    };
    decal.params.flags = (decal.params.flags)
        .with(DrawFlags::DECAL)
        .with(DrawFlags::BLEND)
        .with(DrawFlags::CLAMP);
    let mut blob = blob_of(std::slice::from_ref(&decal));
    blob.extend_from_slice(b"UV2 ");
    blob.extend(32u32.to_le_bytes());
    let pairs = wall_uv
        .iter()
        .flat_map(|uv| [uv.x + shift.x, uv.y + shift.y]);
    blob.extend(pairs.flat_map(f32::to_le_bytes));
    (decal, blob)
}

/// `wall` and a decal of part of it.
fn marked(r: &mut PcRenderer, wall: &RefScene, under: Option<Parallax>) -> Vec<u8> {
    marked_from(r, wall, under, Vec2::ZERO)
}

fn marked_from(
    r: &mut PcRenderer,
    wall: &RefScene,
    under: Option<Parallax>,
    shift: Vec2,
) -> Vec<u8> {
    let (decal, blob) = mark_from(&wall.panels[0], 0.2, 0.8, under, shift);
    let turned = Picture::of(SIDE, |a, b| bricks(1.0 - b, a));
    r.upload_sprite(decal.base, SIDE, SIDE, &turned.rgba);
    r.upload_mesh(decal.model, blob);
    wall.draw_by(r, |r| {
        for p in [&wall.panels[0], &decal] {
            let params = p.params_in(r);
            r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
        }
    })
}

#[test]
fn a_decal_over_a_marched_wall_stays_on_its_stones() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let mut failed = Vec::new();
    let levels = [
        SurfaceSetting::Low,
        SurfaceSetting::Medium,
        SurfaceSetting::High,
    ];
    let writes = Parallax::SHADOW | Parallax::WRITE_DEPTH;
    for (name, flags) in [("flat depth", Parallax::SHADOW), ("its depth", writes)] {
        let p = Parallax {
            flags,
            ..parallax(80, 32)
        };
        let surface = with(Surface::of(height_only(STEPPED)), p);
        let mut s = grazing(surface);
        s.upload(&mut r);
        // The camera steps around the wall: the march moves the stones by
        // another amount in each place, and the decal with them.
        let eye = s.camera.eye;
        let moves = [
            Vec3::ZERO,
            Vec3::new(0.0, 0.07, -0.09),
            Vec3::new(-0.35, 0.3, -0.5),
        ];
        for (step, by) in moves.into_iter().enumerate() {
            s.camera.eye = eye + by;
            for surface in levels {
                level(&mut r, surface);
                for (tier, linear) in [("base", None), ("linear", Some(linear()))] {
                    s.linear = linear;
                    for hw in [true, false] {
                        r.set_hw_tnl(hw);
                        let frame = marked(&mut r, &s, Some(p));
                        // Against the CPU's march of the wall alone: the
                        // decal shows the wall's own bricks where they are.
                        let off = compare_to(r.internal_size(), &frame, 1, |at| {
                            s.expect_at(SIZE, at, surface)
                        });
                        let path = if hw { "gpu" } else { "cpu" };
                        let what =
                            format!("mark, {name}, {step}, {}, {tier}, {path}", surface.key());
                        save(&what, &frame);
                        assert!(off.pixels > 5_000, "{what}: {off:?}");
                        // (The bound of a grazed stepped wall, as in
                        // `no_terracing_at_high`: the wall alone has the
                        // same cliffs.)
                        if off.mean > 1.0 || off.over * 50 > off.pixels {
                            failed.push(format!("{what}: {off:?}"));
                        }
                        // And the wall's own frame, pixel for pixel but
                        // the edges of its bricks.
                        let alone = s.draw(&mut r);
                        let near = count(&apart(&alone, &frame, 2));
                        let far = count(&apart(&alone, &frame, 24));
                        if near * 100 > off.pixels || far > 32 {
                            failed.push(format!("{what}: {near} and {far} from the wall alone"));
                        }
                        // The wall's coordinates below zero and past the
                        // sixteen repeats of the CPU path's vertex.
                        let away = marked_from(&mut r, &s, Some(p), Vec2::new(-21.0, 37.0));
                        // (By 8: the GPU path's coordinate is rounded coarser
                        // at 37 repeats, which a march at a grazing angle
                        // shows on a few pixels at the stones' edges.)
                        let moved = count(&apart(&frame, &away, 8));
                        if moved * 1000 > off.pixels {
                            failed.push(format!("{what}: {moved} move whole repeats away"));
                        }
                        // A flat decal floats over the same wall.
                        let flat = marked(&mut r, &s, None);
                        let slid = count(&apart(&flat, &frame, 24));
                        eprintln!("{what}: {off:?}, a flat decal differs in {slid}");
                        assert!(slid > 600, "{what}: a flat decal differs in {slid}");
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A draw's `order` wins over the place a mark over a march is drawn at.
#[test]
fn a_mark_over_a_march_keeps_its_order_on_both_paths() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let p = parallax(80, 32);
    let s = grazing(with(Surface::of(height_only(STEPPED)), p));
    s.upload(&mut r);
    let turned = Picture::of(SIDE, |a, b| bricks(1.0 - b, a));
    r.upload_sprite(sprite(TURNED), SIDE, SIDE, &turned.rgba);
    let (mut marched, blob) = mark(&s.panels[0], 0.2, 0.8, Some(p));
    r.upload_mesh(marched.model, blob);
    let (mut plain, blob) = mark(&s.panels[0], 0.2, 0.8, None);
    plain.model = model("models/mark-plain");
    r.upload_mesh(plain.model, blob);
    marched.params.tint = Color::rgb(255, 60, 60);
    plain.params.tint = Color::rgb(60, 60, 255);
    let draw = |r: &mut PcRenderer, marks: &[&Panel]| {
        s.draw_by(r, |r| {
            for p in std::iter::once(&s.panels[0]).chain(marks.iter().copied()) {
                let params = p.params_in(r);
                r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
            }
        })
    };
    let at = |p: &Panel, order| {
        let mut p = p.clone();
        p.params.flags = p.params.flags.with_order(order);
        p
    };
    for (under, over) in [(5, 0), (0, 5)] {
        let (a, b) = (at(&marched, under), at(&plain, over));
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let top = if under > over { &a } else { &b };
            let only = draw(&mut r, &[top]);
            let other = draw(&mut r, &[if under > over { &b } else { &a }]);
            assert!(count(&apart(&only, &other, 24)) > 5_000);
            for both in [[&a, &b], [&b, &a]] {
                let frame = draw(&mut r, &both);
                let off = count(&apart(&only, &frame, 2));
                assert!(off < 16, "{under} over {over}, hw {hw}: {off} pixels");
            }
        }
    }
}

#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn cost_of_a_decal_over_parallax_at_1080p() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let size = (1920, 1080);
    r.set_internal_size(size.0, size.1);
    eprintln!("adapter: {}", r.adapter_info());
    let p = parallax(40, 24);
    let mut s = wall(with(Surface::of(height_only(SMOOTH)), p));
    // Close: the wall fills the picture.
    s.camera.eye = Vec3::new(0.55, 1.15, -1.15);
    s.camera.target = Vec3::new(0.0, 1.0, 0.0);
    s.upload(&mut r);
    let turned = Picture::of(SIDE, |a, b| bricks(1.0 - b, a));
    r.upload_sprite(sprite(TURNED), SIDE, SIDE, &turned.rgba);
    let (flat, blob) = mark(&s.panels[0], 0.25, 0.75, None);
    r.upload_mesh(flat.model, blob.clone());
    let (mut over, _) = mark(&s.panels[0], 0.25, 0.75, Some(p));
    over.model = model("models/mark-over");
    r.upload_mesh(over.model, blob);
    let draw = |r: &mut PcRenderer, decal: Option<&Panel>| {
        s.draw_by(r, |r| {
            for p in std::iter::once(&s.panels[0]).chain(decal) {
                let params = p.params_in(r);
                r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
            }
        })
    };
    let quality = |surface| {
        let mut q = QualitySettings {
            surface,
            msaa: 4,
            ..QualitySettings::HIGH
        };
        // Pinned at 1: the renderer times each frame on the GPU.
        q.dynamic_resolution = Some(trino_core::DynRes {
            target_us: 1_000_000,
            min_scale: 1.0,
            max_scale: 1.0,
        });
        q
    };
    let block = |r: &mut PcRenderer, decal, surface, n: usize| {
        r.apply_quality(&quality(surface));
        let mut times = Vec::new();
        for i in 0..n + 4 {
            draw(r, decal);
            r.wait_gpu();
            if i >= 4 {
                times.push(r.gpu_frame_us() as f64 / 1000.0);
            }
        }
        median(&mut times)
    };
    r.apply_quality(&quality(SurfaceSetting::High));
    let mut red = over.clone();
    red.params.tint = Color::rgb(255, 0, 0);
    let (alone, marked) = (draw(&mut r, None), draw(&mut r, Some(&red)));
    let covered = count(&apart(&alone, &marked, 24)) as f32 / (size.0 * size.1) as f32;
    eprintln!("the decal covers {:.0}% of the frame", covered * 100.0);
    // The clock warmed first.
    for _ in 0..8 {
        block(&mut r, Some(&over), SurfaceSetting::High, 60);
    }
    for (name, level) in [
        ("one shift (Low)", SurfaceSetting::Low),
        ("march (Medium)", SurfaceSetting::Medium),
        ("march and shadow (High)", SurfaceSetting::High),
    ] {
        let (mut base, mut with, mut deltas) = (Vec::new(), Vec::new(), Vec::new());
        for pair in 0..24 {
            let (a, b) = if pair % 2 == 0 {
                let a = block(&mut r, Some(&flat), level, 10);
                (a, block(&mut r, Some(&over), level, 10))
            } else {
                let b = block(&mut r, Some(&over), level, 10);
                (block(&mut r, Some(&flat), level, 10), b)
            };
            base.push(a);
            with.push(b);
            deltas.push(b - a);
        }
        eprintln!(
            "decal, {name}: flat {:.2} ms, marched {:.2} ms, difference {:.2} ms at {}",
            median(&mut base),
            median(&mut with),
            median(&mut deltas),
            clock()
        );
    }
}
