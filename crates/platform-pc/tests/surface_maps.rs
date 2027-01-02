//! Surfaces with maps (issue #365, ADR 0121) on the PC renderer: normal,
//! occlusion / roughness / metalness and height maps over a texture and its
//! layers read what `trino_core::surface_set` says, pixel by pixel, on both
//! T&L paths, in the base tier and in the linear one; a normal map made from a
//! height lights like that height's relief; mirrored and turned pictures light
//! the same bump; occlusion leaves the sun alone; a frame without surfaces
//! builds none of their pipelines; the quality level `Off` draws the layers'
//! frame. Evidence PNGs in `target/evidence/surface-maps`. GPU-gated like the
//! goldens.

mod common;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::path::PathBuf;

use common::{headless, model, sprite, write_png};
use surface_ref::{Panel, Picture, RefScene, blob_of, compare};
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::debug_view::{DebugProbe, DebugView, LodTag, density_of, depth_of, sample_value};
use trino_core::lit::{Ambient, LinearLight, Reflection};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Blend, Color, DEFAULT_LIGHT, DetailTexture, DrawFlags, DynVertex, DynamicMesh, Instance,
    LayerBlend, LayersId, LocalLight, LodFade, Mat34, Material, ModelId, ModelParams,
    QualitySettings, RenderTarget, Renderer, SpriteId, SubmeshSurface, Surface, SurfaceLayer,
    SurfaceLayers, SurfaceMaps, SurfaceSetting, TexFilter, Vec2, Vec3, Water,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const SIZE: (u32, u32) = (360, 240);
/// A texel of every picture.
const SIDE: u32 = 32;
/// How wide a panel is, in metres.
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

fn save(name: &str, frame: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/surface-maps");
    write_png(&dir.join(name), SIZE.0, SIZE.1, frame);
}

/// The mean and the largest difference of two frames' channels.
fn diff(a: &[u8], b: &[u8]) -> (f32, u8) {
    let each = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = each.clone().map(u64::from).sum();
    (sum as f32 / a.len() as f32, each.max().unwrap_or(0))
}

// --- the pictures ------------------------------------------------------------

const BASE: &str = "sprites/wall";
const NORMAL: &str = "sprites/wall_n";
const ORM: &str = "sprites/wall_orm";
const HEIGHT: &str = "sprites/wall_h";
const MASK: &str = "sprites/ctl";
const SAND: &str = "sprites/sand";
const SOOT: &str = "sprites/soot";
const GRAIN: &str = "sprites/grain";
/// The wall with holes in it.
const FENCE: &str = "sprites/fence";

/// A soft height, 0..=1, that repeats and is the same in no two directions.
fn hills(u: f32, v: f32) -> f32 {
    let w = |a: f32, b: f32, at: f32| ((a * u + b * v + at) * TAU).sin();
    0.5 + 0.22 * w(1.0, 0.0, 0.1) + 0.15 * w(1.0, 2.0, 0.35) + 0.1 * w(-2.0, 1.0, 0.7)
}

/// How far the hills stand out, in metres.
const RELIEF_MM: u8 = 120;

fn pictures() -> HashMap<SpriteId, Picture> {
    let wave = |a: f32, b: f32| 0.5 + 0.5 * (a * TAU).sin() * (b * TAU).cos();
    let of = |f: &dyn Fn(f32, f32) -> [f32; 4]| Picture::of(SIDE, f);
    let relief = f32::from(RELIEF_MM) / 1000.0;
    [
        (
            BASE,
            of(&|u, v| [0.45 + 0.3 * wave(u, v), 0.4 + 0.2 * wave(v, u), 0.35, 1.0]),
        ),
        (
            FENCE,
            of(&|u, v| {
                let a = 0.5 + 1.5 * (2.0 * u * TAU).sin() * (v * TAU).sin();
                [0.45 + 0.3 * wave(u, v), 0.5, 0.3, a]
            }),
        ),
        (NORMAL, Picture::normal_of(SIDE, hills, relief, WIDE)),
        (
            ORM,
            of(&|u, v| {
                [
                    0.3 + 0.7 * wave(u, 2.0 * v),
                    0.25 + 0.6 * wave(v, u),
                    0.8 * wave(2.0 * u, v),
                    1.0,
                ]
            }),
        ),
        (HEIGHT, of(&|u, v| [hills(u, v); 4])),
        (
            MASK,
            of(&|u, v| [wave(u, v), 1.0 - wave(v, u), 0.0, wave(u, 2.0 * v)]),
        ),
        (
            SAND,
            of(&|u, v| [0.8, 0.7, 0.45 + 0.1 * wave(u, v), hills(v, u)]),
        ),
        (SOOT, of(&|u, v| [0.4 + 0.3 * wave(v, u); 4])),
        (
            GRAIN,
            of(&|u, v| [0.8 + 0.2 * wave(u, v), 0.9, 0.8 + 0.2 * wave(v, u), 1.0]),
        ),
    ]
    .map(|(name, p)| (sprite(name), p))
    .into()
}

fn maps() -> SurfaceMaps {
    SurfaceMaps::new(sprite(NORMAL), sprite(ORM))
}

fn layers() -> SurfaceLayers {
    SurfaceLayers::new(sprite(MASK), 2.0)
        .with(
            0,
            SurfaceLayer::new(sprite(SAND), 1.5, LayerBlend::Height { sharpness: 90 }),
        )
        .with(
            1,
            SurfaceLayer::new(sprite(SOOT), 0.75, LayerBlend::Overlay).turned(0.2),
        )
        .untiled()
}

/// The sets the reference is asked about.
fn surfaces() -> Vec<(&'static str, Surface)> {
    let layered = Surface::of(maps()).with_layers(layers().with_relief(25));
    let plain = SurfaceMaps::NONE;
    vec![
        ("normal and orm", Surface::of(maps())),
        (
            "a strong normal alone",
            Surface::of(
                SurfaceMaps {
                    normal: sprite(NORMAL),
                    ..plain
                }
                .scaled(1.6),
            ),
        ),
        (
            "orm, its shine and metal halved",
            Surface::of(SurfaceMaps {
                orm: sprite(ORM),
                gloss: 128,
                metal: 128,
                ..plain
            }),
        ),
        (
            "height",
            Surface::of(plain.with_height(sprite(HEIGHT), RELIEF_MM)),
        ),
        ("maps and layers with relief", layered),
        (
            "maps, layers and a detail",
            Surface {
                detail: Some(DetailTexture::new(sprite(GRAIN), 1)),
                ..layered
            },
        ),
    ]
}

// --- the scene ---------------------------------------------------------------

/// Light from the left and above, skewed from every axis of the panels.
fn skew(ambient: f32) -> Light {
    Light {
        dir: Vec3::new(0.62, -0.55, 0.56),
        ambient,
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

/// A panel `WIDE` by `WIDE`, its bottom middle at `at`, turned by `yaw` and
/// leaning back by `lean`, with the picture's corner coordinates `uv` (top
/// left, top right, bottom right, bottom left as seen from its front).
fn panel(name: &str, at: Vec3, yaw: f32, lean: f32, uv: [Vec2; 4], surface: Surface) -> Panel {
    let (s, c) = yaw.sin_cos();
    let right = Vec3::new(c, 0.0, s);
    let back = Vec3::new(-s, 0.0, c);
    let (ls, lc) = lean.sin_cos();
    let up = Vec3::new(0.0, lc, 0.0) + back * ls;
    let (half, top) = (right * (WIDE * 0.5), up * WIDE);
    let corners = [at - half + top, at + half + top, at + half, at - half];
    // Counter-clockwise from the front: bottom left, top left, top right,
    // bottom right.
    let order = [3, 0, 1, 2];
    Panel {
        model: model(name),
        p: order.map(|i| corners[i]),
        uv: order.map(|i| uv[i]),
        base: sprite(BASE),
        surface,
        params: ModelParams {
            gloss: 120,
            filter: TexFilter::Bilinear,
            ..ModelParams::DEFAULT
        },
        march: [255; 4],
    }
}

const UPRIGHT: [Vec2; 4] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(1.0, 0.0),
    Vec2::new(1.0, 1.0),
    Vec2::new(0.0, 1.0),
];

/// One panel in the whole frame, in perspective.
fn one(surface: Surface, uv: [Vec2; 4]) -> RefScene {
    RefScene {
        camera: Camera3 {
            eye: Vec3::new(0.35, 1.35, -2.3),
            target: Vec3::new(0.0, 0.95, 0.0),
            fov_y: 52f32.to_radians(),
            ..Camera3::DEFAULT
        },
        light: skew(0.35),
        linear: None,
        lamps: Vec::new(),
        panels: vec![panel("models/panel", Vec3::ZERO, 0.15, 0.1, uv, surface)],
        pictures: pictures(),
    }
}

/// Off the texel's middle the GPU's filter and its rates of change are
/// approximations: a few pixels may be a step past the two the issue allows.
const FEW: f32 = 0.0005;

/// And how far the worst of them may be, in steps of 255.
const WORST: f32 = 4.0;

#[test]
fn the_gpu_matches_the_reference() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let lamp = LocalLight::point(Vec3::new(-0.5, 1.5, -0.9), Color::rgb(255, 170, 90), 3.0)
        .with_intensity(0.5);
    let mirror = LinearLight {
        reflection: Reflection {
            sky: Vec3::new(0.3, 0.5, 0.9),
            horizon: Vec3::new(0.6, 0.55, 0.5),
            ground: Vec3::new(0.12, 0.08, 0.05),
            strength: 0.8,
            grazing: 0.5,
        },
        metal_shine: 0.3,
        ..linear()
    };
    let lights = [
        ("base", None, vec![]),
        ("base with a lamp", None, vec![lamp]),
        ("linear", Some(linear()), vec![]),
        ("linear, a lamp and a mirror", Some(mirror), vec![lamp]),
    ];
    let mut failed = Vec::new();
    for (name, surface) in surfaces() {
        let mut scene = one(surface, UPRIGHT);
        scene.panels[0].params.metal = 60;
        scene.panels[0].params.tint = Color::rgb(240, 225, 250);
        scene.upload(&mut r);
        for (tier, linear, lamps) in &lights {
            scene.linear = *linear;
            scene.lamps.clone_from(lamps);
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                let frame = scene.draw(&mut r);
                assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw, "{name}, {tier}");
                let off = compare(&scene, r.internal_size(), &frame, 1);
                let path = if hw { "gpu" } else { "cpu" };
                eprintln!("{name}, {tier}, {path}: {off:?}");
                save(&format!("{name}, {tier}, {path}.png"), &frame);
                assert!(off.pixels > 20_000, "{name}: {off:?}");
                if off.over as f32 > FEW * off.pixels as f32 || off.worst > WORST {
                    failed.push(format!("{name}, {tier}, {path}: {off:?}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The views whose value is the surface's own, with what each may be off by.
const VIEWS: [(DebugView, f32); 8] = [
    (DebugView::Base, 2.0 / 255.0),
    (DebugView::Normals, 0.012),
    (DebugView::Depth, 0.004),
    (DebugView::Gloss, 2.0 / 255.0),
    (DebugView::Metal, 2.0 / 255.0),
    (DebugView::Occlusion, 2.0 / 255.0),
    (DebugView::Masks, 2.0 / 255.0),
    // (A share of the density, which is a number of texels.)
    (DebugView::Density, 0.004),
];

/// Every third pixel of the last frame against what the core says `view` has
/// of the reference's surface there, the holes of its picture and their edges
/// aside ([`holes`]): how many were read, those past `most`,
/// and the worst difference.
fn held(r: &PcRenderer, scene: &RefScene, view: DebugView, most: f32) -> (usize, usize, f32) {
    let size = r.internal_size();
    let values = r.read_view_values().unwrap();
    let (mut seen, mut over, mut worst) = (0, 0, 0.0f32);
    for y in (1..size.1 - 1).step_by(3) {
        for x in (1..size.0 - 1).step_by(3) {
            let Some(sample) = scene.sample(size, (x, y)) else {
                continue;
            };
            if scene.alpha(size, (x, y)).unwrap() < 0.6 {
                continue;
            }
            let got = values[(y * size.0 + x) as usize];
            let want = sample_value(view, &sample);
            assert_eq!(got[3], want[3], "{} at {x},{y}", view.key());
            let off = if view == DebugView::Depth {
                let meters = |v: [f32; 4]| depth_of([v[0], v[1], v[2]]);
                (meters(got) - meters(want)).abs()
            } else if view == DebugView::Density {
                assert_eq!(got[1], want[1], "a texture at {x},{y}");
                let texels = |v: [f32; 4]| density_of([v[0], v[1], v[2]]).unwrap_or(0.0);
                (texels(got) - texels(want)).abs() / texels(want).max(1.0)
            } else {
                (0..3).fold(0.0, |f, i| (got[i] - want[i]).abs().max(f))
            };
            seen += 1;
            over += (off > most) as usize;
            worst = worst.max(off);
        }
    }
    (seen, over, worst)
}

/// How many of those pixels are well inside a hole, where the picture's alpha
/// is under `from`, and how many of them the view shows a surface in.
fn holes(r: &PcRenderer, scene: &RefScene, from: f32) -> (usize, usize) {
    let size = r.internal_size();
    let values = r.read_view_values().unwrap();
    let at = (1..size.1 - 1).step_by(3);
    let at = at.flat_map(|y| (1..size.0 - 1).step_by(3).map(move |x| (x, y)));
    let open = at.filter(|p| {
        scene.sample(size, *p).is_some() && scene.alpha(size, *p).unwrap() < from - 0.05
    });
    open.fold((0, 0), |(all, filled), (x, y)| {
        let shown = values[(y * size.0 + x) as usize][3] != 0.0;
        (all + 1, filled + shown as usize)
    })
}

/// A debug view (ADR 0119) reads the maps as the light does: each value over
/// a mapped wall is the core's, and the views that read no map draw it too.
#[test]
fn every_view_reads_a_mapped_wall() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    eprintln!("drawn with {}", r.adapter_info());
    let mut failed = Vec::new();
    for (name, surface) in surfaces() {
        let mut scene = one(surface, UPRIGHT);
        scene.panels[0].params.metal = 60;
        scene.panels[0].params.tint = Color::rgb(240, 225, 250);
        scene.upload(&mut r);
        for linear in [None, Some(linear())] {
            scene.linear = linear;
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                for (view, most) in VIEWS {
                    assert!(r.set_debug_view(view));
                    scene.draw(&mut r);
                    assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw, "{name}");
                    let (seen, over, worst) = held(&r, &scene, view, most);
                    let tier = if scene.linear.is_some() {
                        "linear"
                    } else {
                        "base"
                    };
                    let what = format!(
                        "{name}, {}, {tier}, gpu {hw}: {over} of {seen}, worst {worst:.4}",
                        view.key()
                    );
                    eprintln!("{what}");
                    assert!(seen > 2_000, "{what}");
                    if over as f32 > FEW * seen as f32 || worst > 2.0 * most {
                        failed.push(what);
                    }
                }
                for view in DebugView::active() {
                    r.set_debug_view(view);
                    let frame = scene.draw(&mut r);
                    let at = r.read_view(SIZE.0 / 2, SIZE.1 / 2);
                    assert_ne!(at, Some(DebugProbe::Background), "{name}, {}", view.key());
                    if name == "maps, layers and a detail" && hw && scene.linear.is_none() {
                        save(&format!("view {}.png", view.key()), &frame);
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The same through wgpu's GL backend, whose shaders are GLSL as a browser's
/// on WebGL2 are (`native_gl.rs` says why a child process and why Linux).
#[test]
#[cfg(target_os = "linux")]
fn every_view_reads_a_mapped_wall_through_opengl() {
    let _g = gpu();
    if renderer().is_none() {
        return;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "every_view_reads_a_mapped_wall", "--nocapture"])
        .env("VK_DRIVER_FILES", "/dev/null")
        .env("VK_ICD_FILENAMES", "/dev/null")
        .env_remove("TRINO_REQUIRE_GPU")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "through OpenGL:\n{text}");
    if text.contains("skipping GPU test") {
        assert!(
            std::env::var("TRINO_REQUIRE_GPU").is_err(),
            "TRINO_REQUIRE_GPU set but there is no GL adapter (Mesa's EGL)"
        );
        return;
    }
    let with = text.lines().find(|l| l.contains("drawn with"));
    assert!(with.is_some_and(|l| l.contains("Gl")), "{text}");
}

/// Draws with maps and without in one frame, whole, blended and cut: each
/// takes its own group of textures. The mapped wall's picture has holes, and
/// nothing is drawn in them.
#[test]
fn a_view_draws_mapped_and_plain_walls_together() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let plain = Surface::of(SurfaceMaps::NONE).with_layers(layers().with_relief(25));
    let at = |x: f32| Vec3::new(x, 0.0, 1.2);
    let mut scene = one(Surface::of(maps()), UPRIGHT);
    scene.panels = vec![
        panel(
            "models/left",
            at(-1.05),
            0.1,
            0.0,
            UPRIGHT,
            Surface::of(maps()),
        ),
        panel("models/right", at(1.05), -0.1, 0.0, UPRIGHT, plain),
    ];
    scene.panels[0].base = sprite(FENCE);
    scene.upload(&mut r);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for way in ["whole", "blended", "cut"] {
                for (view, most) in VIEWS {
                    r.set_debug_view(view);
                    scene.draw_by(&mut r, |r| {
                        r.set_alpha_cutoff((way == "cut").then_some(0.5));
                        for p in &scene.panels {
                            let mut params = p.params_in(r);
                            if way == "blended" {
                                params.flags = params.flags.with(DrawFlags::BLEND);
                            }
                            let lit = Material::VertexLit;
                            r.draw_model_matrix(p.model, &Mat34::IDENTITY, lit, &params);
                        }
                    });
                    let (seen, over, worst) = held(&r, &scene, view, most);
                    let what = format!(
                        "{way}, {}, linear {}, gpu {hw}: {over} of {seen}, worst {worst:.4}",
                        view.key(),
                        scene.linear.is_some()
                    );
                    assert!(seen > 1_000, "{what}");
                    let few = over as f32 <= 0.002 * seen as f32;
                    assert!(few && worst <= 3.0 * most, "{what}");
                    // (What blends shows from a tenth on.)
                    let (open, filled) = holes(&r, &scene, if way == "cut" { 0.5 } else { 0.1 });
                    assert!(
                        open > 300 && filled == 0,
                        "{what}: {filled} of {open} holes"
                    );
                }
            }
        }
    }
}

/// The wall as a skin of two joints that `place` puts where the panel is.
fn skinned(p: &Panel, place: &Mat34) -> Vec<u8> {
    let mut skin = chain(2, 2, 3, 1.0, Binding::Rigid, 2);
    let back = place.inverse();
    let (o, n) = (back.transform_point(Vec3::ZERO), p.normal());
    let n = (back.transform_point(n) - o).normalized();
    let rest = p.p.map(|q| back.transform_point(q));
    skin.positions = rest.map(|q| [q.x, q.y, q.z]).to_vec();
    skin.normals = vec![[n.x, n.y, n.z]; 4];
    skin.colors = vec![[255; 4]; 4];
    skin.uvs = p.uv.map(|t| [t.x, t.y]).to_vec();
    skin.indices = vec![0, 1, 2, 0, 2, 3];
    skin.texture = Some(p.base.0);
    skin.skeleton.as_mut().unwrap().joint_of_vertex = vec![0, 1, 1, 0];
    skin.encode().unwrap()
}

/// How [`skinned`] is put down by its two joints.
fn skin_place() -> Mat34 {
    Mat34::from_rotation_scale_translation(
        Vec3::new(0.4, 1.1, -0.3),
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(0.5, -0.7, 0.2),
    )
}

/// [`skinned`] in the pose that puts it where the panel is.
fn draw_skin(r: &mut PcRenderer, skin: ModelId, params: &ModelParams) {
    let one = Vec3::new(1.0, 1.0, 1.0);
    let up = Vec3::new(0.0, 1.0, 0.0);
    let up = Mat34::from_rotation_scale_translation(Vec3::ZERO, one, up);
    let pose = [skin_place(), skin_place().mul(&up)];
    let anim = r.push_joint_pose(skin, &pose, None);
    assert!(anim.is_some());
    let params = ModelParams { anim, ..*params };
    r.draw_model_matrix(skin, &Mat34::IDENTITY, Material::VertexLit, &params);
}

/// Under a view too, a mapped wall is the reference's as a skin, as copies
/// and while one level of detail takes another's place, each pixel then of
/// the level that has it (ADR 0132).
#[test]
fn a_view_reads_a_mapped_wall_however_it_is_drawn() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let surface = Surface::of(maps()).with_layers(layers().with_relief(25));
    let mut scene = one(surface, UPRIGHT);
    scene.upload(&mut r);
    let skin = model("models/skin");
    r.upload_mesh(skin, skinned(&scene.panels[0], &skin_place()));
    let fade = LodFade {
        amount: 100,
        out: false,
    };
    let mut failed = Vec::new();
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for way in ["skin", "instances", "a change of detail"] {
                let draw = |r: &mut PcRenderer| {
                    let p = &scene.panels[0];
                    let params = p.params_in(r);
                    match way {
                        "skin" => draw_skin(r, skin, &params),
                        "instances" => {
                            // (The first copy is behind the camera.)
                            let away = Mat34::from_rotation_scale_translation(
                                Vec3::ZERO,
                                Vec3::ONE,
                                Vec3::new(0.0, 0.0, -9.0),
                            );
                            let copies = [away, Mat34::IDENTITY].map(Instance::new);
                            r.draw_model_instances(p.model, &copies, &params);
                        }
                        _ => {
                            for out in [true, false] {
                                assert!(r.set_lod_fade(Some(LodFade { out, ..fade })));
                                r.set_draw_lod(LodTag::level(if out { 1 } else { 2 }));
                                let lit = Material::VertexLit;
                                r.draw_model_matrix(p.model, &Mat34::IDENTITY, lit, &params);
                            }
                            r.set_lod_fade(None);
                        }
                    }
                };
                let what = format!("{way}, linear {}, gpu {hw}", scene.linear.is_some());
                for (view, most) in VIEWS {
                    assert!(r.set_debug_view(view));
                    scene.draw_by(&mut r, draw);
                    assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw, "{what}");
                    let (seen, over, worst) = held(&r, &scene, view, most);
                    let what =
                        format!("{what}, {}: {over} of {seen}, worst {worst:.4}", view.key());
                    eprintln!("{what}");
                    assert!(seen > 2_000, "{what}");
                    if over as f32 > FEW * seen as f32 || worst > 2.0 * most {
                        failed.push(what);
                    }
                }
                if way != "a change of detail" {
                    continue;
                }
                r.set_debug_view(DebugView::Lod);
                scene.draw_by(&mut r, draw);
                let values = r.read_view_values().unwrap();
                let mut of = [0, 0];
                for (x, y) in (1..SIZE.1 - 1).flat_map(|y| (1..SIZE.0 - 1).map(move |x| (x, y))) {
                    if scene.sample(SIZE, (x, y)).is_none() {
                        continue;
                    }
                    let has = fade.has(x, y);
                    let level = LodTag::level(1 + has as u8).slot();
                    let got = values[(y * SIZE.0 + x) as usize];
                    assert_eq!(got, [f32::from(level), 0.0, 0.0, 1.0], "{what}, {x},{y}");
                    of[has as usize] += 1;
                }
                assert!(of[0] > 5_000 && of[1] > 5_000, "{what}: {of:?}");
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Whatever way the wall is drawn it is the reference's wall, on both paths
/// and both tiers: a copy of several, a skin, a mesh of this frame, a blended
/// draw, light added to a black frame, a render target, a mesh mirrored by its
/// matrix, the back of a double-sided one.
#[test]
fn every_way_to_draw_matches_the_reference() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let surface = Surface::of(maps()).with_layers(layers().with_relief(25));
    let mut scene = one(surface, UPRIGHT);
    scene.upload(&mut r);
    let skin = model("models/skin");
    r.upload_mesh(skin, skinned(&scene.panels[0], &skin_place()));
    let screen = RenderTarget::new("targets/wall", SIZE.0 as u16, SIZE.1 as u16);
    let ways = [
        "instances",
        "skin",
        "dynamic",
        "blended",
        "additive",
        "target",
        "mirrored",
        "its back",
    ];
    let mut failed = Vec::new();
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for way in ways {
                r.begin_frame(Color::BLACK);
                if way == "target" {
                    assert!(r.begin_target(&screen, Color::BLACK));
                }
                scene.light(&mut r);
                let p = &scene.panels[0];
                let mut params = p.params_in(&mut r);
                let (id, lit) = (p.model, Material::VertexLit);
                match way {
                    "instances" => {
                        let copies = [Instance::new(Mat34::IDENTITY)];
                        r.draw_model_instances(id, &copies, &params);
                    }
                    "skin" => draw_skin(&mut r, skin, &params),
                    "dynamic" => {
                        let v = [0, 1, 2, 3].map(|k| DynVertex {
                            uv: p.uv[k],
                            ..DynVertex::new(p.p[k], p.normal(), Color::WHITE)
                        });
                        let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).textured(p.base);
                        r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
                    }
                    "mirrored" => {
                        let over = |v: Vec3| Vec3::new(-v.x, v.y, v.z);
                        let v = [0, 1, 2, 3].map(|k| DynVertex {
                            uv: p.uv[k],
                            ..DynVertex::new(over(p.p[k]), over(p.normal()), Color::WHITE)
                        });
                        let mesh = DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2]).textured(p.base);
                        let flip = Mat34::from_rotation_scale_translation(
                            Vec3::ZERO,
                            Vec3::new(-1.0, 1.0, 1.0),
                            Vec3::ZERO,
                        );
                        r.draw_mesh(&mesh, &flip, &params);
                    }
                    "its back" => {
                        let v = [0, 1, 2, 3].map(|k| DynVertex {
                            uv: p.uv[k],
                            ..DynVertex::new(p.p[k], p.normal(), Color::WHITE)
                        });
                        let mesh = DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2]).textured(p.base);
                        params.double_sided = true;
                        r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
                    }
                    _ => {
                        match way {
                            "blended" => params.flags = params.flags.with(DrawFlags::BLEND),
                            "additive" => params.blend = Blend::Add,
                            _ => {}
                        }
                        r.draw_model_matrix(id, &Mat34::IDENTITY, lit, &params);
                    }
                }
                if way == "target" {
                    r.end_target();
                }
                r.end_frame();
                let frame = match way {
                    "target" => r.read_target(&screen).unwrap(),
                    _ => r.read_offscreen(),
                };
                let what = format!("{way}, linear {}, gpu {hw}", linear.is_some());
                let off = compare(&scene, r.internal_size(), &frame, 1);
                eprintln!("{what}: {off:?}");
                save(&format!("{what}.png"), &frame);
                assert!(off.pixels > 20_000, "{what}: {off:?}");
                if off.over as f32 > FEW * off.pixels as f32 || off.worst > WORST {
                    failed.push(format!("{what}: {off:?}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// [`one`] seen so close that the panel is the whole picture, with no edge.
fn close_up(surface: Surface, uv: [Vec2; 4]) -> RefScene {
    let mut scene = one(surface, uv);
    scene.camera.fov_y = 26f32.to_radians();
    scene
}

/// The same picture with four samples a pixel, and drawn at half the size and
/// stretched (the reference stretched the same way).
#[test]
fn samples_and_a_render_scale_match_the_reference() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let quality = |msaa, render_scale| QualitySettings {
        msaa,
        render_scale,
        sharpen: 0.0,
        dynamic_resolution: None,
        ..QualitySettings::HIGH
    };
    let surface = Surface::of(maps()).with_layers(layers().with_relief(25));
    let mut scene = close_up(surface, UPRIGHT);
    scene.upload(&mut r);
    let (w, h) = SIZE;
    let mut failed = Vec::new();
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        let half = (w / 2, h / 2);
        let small: Vec<[f32; 3]> = (0..half.0 * half.1)
            .map(|i| scene.expect(half, (i % half.0, i / half.0)).unwrap())
            .collect();
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let what = |way: &str| format!("{way}, linear {}, gpu {hw}", linear.is_some());
            r.apply_quality(&quality(4, 1.0));
            let frame = scene.draw(&mut r);
            let off = compare(&scene, SIZE, &frame, 1);
            eprintln!("{}: {off:?}", what("4 samples"));
            assert_eq!(off.pixels, ((w - 2) * (h - 2)) as usize);
            if off.over as f32 > FEW * off.pixels as f32 || off.worst > WORST {
                failed.push(format!("{}: {off:?}", what("4 samples")));
            }

            r.apply_quality(&quality(1, 0.5));
            let frame = scene.draw(&mut r);
            save(&format!("{}.png", what("half size")), &frame);
            let (mut over, mut worst) = (0, 0.0f32);
            for (x, y) in (2..h - 2).flat_map(|y| (2..w - 2).map(move |x| (x, y))) {
                let (sx, sy) = (x as f32 * 0.5 - 0.25, y as f32 * 0.5 - 0.25);
                let (fx, fy) = (sx.fract(), sy.fract());
                let at =
                    |a: u32, b: u32| small[((sy as u32 + b) * half.0 + sx as u32 + a) as usize];
                let c = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                for k in 0..3 {
                    let top = c[0][k] + (c[1][k] - c[0][k]) * fx;
                    let low = c[2][k] + (c[3][k] - c[2][k]) * fx;
                    let want = ((top + (low - top) * fy) * 255.0).round();
                    let d = (f32::from(frame[((y * w + x) * 4) as usize + k]) - want).abs();
                    over += (d > 2.0) as usize;
                    worst = worst.max(d);
                }
            }
            eprintln!("{}: {over} over, worst {worst}", what("half size"));
            if over as f32 > FEW * (w * h) as f32 || worst > WORST {
                failed.push(format!("{}: {over} over, worst {worst}", what("half size")));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A map saved again shows in the next frame, as the reference has it.
#[test]
fn a_map_written_again_shows() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let mut scene = one(Surface::of(maps()), UPRIGHT);
    scene.upload(&mut r);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut last = scene.draw(&mut r);
        for name in [NORMAL, ORM] {
            let p = scene.pictures.get_mut(&sprite(name)).unwrap();
            p.rgba.rotate_left(4 * 5);
            r.upload_sprite(sprite(name), SIDE, SIDE, &p.rgba);
            let frame = scene.draw(&mut r);
            assert!(frame != last, "{name}, gpu {hw}");
            let off = compare(&scene, SIZE, &frame, 1);
            eprintln!("{name}, gpu {hw}: {off:?}");
            assert!(off.worst <= WORST, "{name}, gpu {hw}: {off:?}");
            assert!(off.over as f32 <= FEW * off.pixels as f32, "{off:?}");
            last = frame;
        }
    }
}

/// More lights in a frame than the base tier's table holds: the draws past it
/// are lit by their vertices, without the set, and are counted.
#[test]
fn a_draw_without_a_light_state_is_plain_and_counted() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    const STATES: u32 = 40;
    let scene = close_up(Surface::of(maps()), UPRIGHT);
    scene.upload(&mut r);
    let p = &scene.panels[0];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut draw = |from: u32, plain: bool| {
            let frame = scene.draw_by(&mut r, |r| {
                let mut params = p.params_in(r);
                if plain {
                    (params.layers, params.gloss) = (LayersId::NONE, 0);
                }
                for k in from..STATES {
                    r.set_light(&skew(0.2 + k as f32 * 0.01));
                    // The last one in front of the others.
                    let back = Vec3::new(0.0, 0.0, (STATES - 1 - k) as f32 * 0.1);
                    let one = Vec3::new(1.0, 1.0, 1.0);
                    let m = Mat34::from_rotation_scale_translation(Vec3::ZERO, one, back);
                    r.draw_model_matrix(p.model, &m, Material::VertexLit, &params);
                }
            });
            (frame, r.frame_times().surface_refused)
        };
        let (crowded, refused) = draw(0, false);
        assert!(refused > 0 && refused < STATES, "gpu {hw}: {refused}");
        let (with, none) = draw(STATES - 1, false);
        let (plain, _) = draw(STATES - 1, true);
        assert_eq!(none, 0, "gpu {hw}");
        // (One texel in a frame rounds another way among 40 draws than alone
        // on a software adapter, so not `==`: the maps themselves are far past
        // it.)
        let shown = diff(&with, &plain);
        assert!(shown.0 > 1.0 && shown.1 > 16, "gpu {hw}: {shown:?}");
        let off = diff(&crowded, &plain);
        assert!(off.0 < 0.001 && off.1 <= 1, "gpu {hw}: {off:?}");
    }
}

/// A picture of which the wall shows a ten-thousandth part has its normal map
/// all the same.
#[test]
fn a_picture_seen_from_very_close_keeps_its_slopes() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let speck = UPRIGHT.map(|t| Vec2::new(t.x * 1e-4, t.y * 1e-4));
    let mut scene = one(Surface::of(maps()), speck);
    // (Leaning one way all over: the speck is of one texel.)
    let leaning = Picture::of(SIDE, |_, _| [0.8, 0.3, 1.0, 1.0]);
    scene.pictures.insert(sprite(NORMAL), leaning);
    scene.upload(&mut r);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        scene.panels[0].surface = Surface::of(maps());
        let frame = scene.draw(&mut r);
        let off = compare(&scene, SIZE, &frame, 1);
        assert!(off.worst <= WORST, "gpu {hw}: {off:?}");
        scene.panels[0].surface = Surface::of(SurfaceMaps::new(SpriteId(0), sprite(ORM)));
        let flat = scene.draw(&mut r);
        let (mean, _) = diff(&frame, &flat);
        assert!(mean > 1.0, "gpu {hw}: {mean}");
    }
}

/// Layers weighed by the vertices on a mesh without texture coordinates keep
/// their relief when the set has maps too.
#[test]
fn relief_needs_no_texture_coordinates() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let mut scene = one(Surface::NONE, [Vec2::new(0.3, 0.3); 4]);
    let of = |c: [f32; 4]| Picture::of(SIDE, |_, _| c);
    let rough = 1.0 - f32::from(scene.panels[0].params.gloss) / 255.0;
    let flat = 128.0 / 255.0;
    (scene.pictures).insert(sprite(NORMAL), of([flat, flat, 1.0, 1.0]));
    (scene.pictures).insert(sprite(ORM), of([1.0, rough, 0.0, 1.0]));
    (scene.pictures).insert(sprite(SAND), of([0.8, 0.7, 0.5, 1.0]));
    (scene.pictures).insert(sprite(BASE), of([0.5, 0.4, 0.35, 1.0]));
    scene.upload(&mut r);
    let p = &scene.panels[0];
    let painted = |mm| {
        SurfaceLayers::painted()
            .with(
                0,
                SurfaceLayer::new(sprite(SAND), 1.0, LayerBlend::Height { sharpness: 90 }),
            )
            .with_relief(mm)
    };
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut draw = |mm, maps: SurfaceMaps| {
                let surface = Surface::of(maps).with_layers(painted(mm));
                scene.draw_by(&mut r, |r| {
                    let params = surface.over(r, &p.params);
                    let v = [0, 1, 2, 3].map(|k| DynVertex {
                        uv: p.uv[k],
                        ..DynVertex::new(p.p[k], p.normal(), Color::rgb([0, 255, 255, 0][k], 0, 0))
                    });
                    let mesh = DynamicMesh::new(&v, &[0, 1, 2, 0, 2, 3]).textured(p.base);
                    r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
                })
            };
            let what = format!("linear {}, gpu {hw}", linear.is_some());
            let want = draw(200, SurfaceMaps::NONE);
            save(&format!("painted, {what}.png"), &want);
            assert!(want != draw(0, SurfaceMaps::NONE), "{what}: no relief");
            let (mean, max) = diff(&want, &draw(200, maps()));
            assert!(max <= 1, "{what}: {mean} {max}");
        }
    }
}

/// Water takes no set, and a console's look none at all: byte for byte the
/// draw without one.
#[test]
fn water_and_the_console_looks_ignore_the_set() {
    let _g = gpu();
    let profiles = [SimProfile::Native, SimProfile::N64, SimProfile::N3ds];
    for profile in profiles {
        let Some(mut r) = headless(profile) else {
            return;
        };
        let scene = one(Surface::of(maps()), UPRIGHT);
        scene.upload(&mut r);
        let p = &scene.panels[0];
        let native = profile == SimProfile::Native;
        assert_eq!(r.surface(&p.surface) != LayersId::NONE, native);
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut frame = |set: bool, water: bool| {
                scene.draw_by(&mut r, |r| {
                    let mut params = p.params_in(r);
                    if !set {
                        params.layers = LayersId::NONE;
                    }
                    params.water = water.then_some(Water::DEFAULT);
                    r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
                })
            };
            let empty = {
                let bare = frame(false, false);
                assert_eq!(frame(true, false) != bare, native, "{profile:?}, gpu {hw}");
                bare
            };
            let water = frame(false, true);
            assert!(water != empty, "the water shows");
            assert!(frame(true, true) == water, "{profile:?}, gpu {hw}: water");
        }
    }
}

/// The same hills on the wall, whatever way its picture is laid: the picture
/// is made for the way it is laid, so the wall must look the same.
#[test]
fn mirrored_and_turned_uvs_light_the_same_bump() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    // From a place on the wall (right, down, 0..1) to the picture's, and back.
    type Lay = fn(f32, f32) -> (f32, f32);
    let ways: [(&str, Lay, Lay); 4] = [
        ("plain", |u, v| (u, v), |u, v| (u, v)),
        ("mirrored", |u, v| (1.0 - u, v), |u, v| (1.0 - u, v)),
        ("turned", |u, v| (v, 1.0 - u), |u, v| (1.0 - v, u)),
        ("both", |u, v| (v, u), |u, v| (v, u)),
    ];
    for linear in [None, Some(linear())] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut first: Option<Vec<u8>> = None;
            for (name, to, from) in ways {
                let uv = UPRIGHT.map(|c| {
                    let (u, v) = to(c.x, c.y);
                    Vec2::new(u, v)
                });
                let mut scene = one(
                    Surface::of(SurfaceMaps {
                        normal: sprite(NORMAL),
                        ..SurfaceMaps::NONE
                    }),
                    uv,
                );
                scene.linear = linear;
                let laid = |u: f32, v: f32| {
                    let (a, b) = from(u, v);
                    hills(a, b)
                };
                let relief = f32::from(RELIEF_MM) / 1000.0;
                let bump = Picture::normal_of(SIDE, laid, relief, WIDE);
                scene.pictures.insert(sprite(NORMAL), bump);
                let even = Picture::of(SIDE, |_, _| [0.6, 0.55, 0.5, 1.0]);
                scene.pictures.insert(sprite(BASE), even);
                scene.upload(&mut r);
                let frame = scene.draw(&mut r);
                save(&format!("laid {name}.png"), &frame);
                let Some(plain) = &first else {
                    // There is a bump to see: the wall isn't one color.
                    let flat = scene.panels[0].surface.maps.scaled(0.0);
                    scene.panels[0].surface.maps = flat;
                    let (mean, max) = diff(&scene.draw(&mut r), &frame);
                    assert!(mean > 1.5 && max > 20, "no bump: {mean} {max}");
                    first = Some(frame);
                    continue;
                };
                let (mean, max) = diff(plain, &frame);
                eprintln!(
                    "{name}, linear {}, hw {hw}: {mean:.3} {max}",
                    linear.is_some()
                );
                assert!(max <= 2, "{name}: mean {mean}, max {max}");
            }
        }
    }
}

/// The first criterion of the issue: a normal map baked from a height lights
/// like that height's own relief, under a light grazing the wall at 30
/// degrees.
#[test]
fn a_normal_map_from_a_height_lights_like_its_relief() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    for linear in [None, Some(linear())] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let relief = Surface::of(SurfaceMaps::NONE.with_height(sprite(HEIGHT), RELIEF_MM));
            let mut scene = one(relief, UPRIGHT);
            scene.linear = linear;
            scene.panels[0].params.gloss = 0;
            // 30 degrees off the wall's own plane, from the left and above.
            let n = scene.panels[0].normal();
            let along = Vec3::new(0.8, -0.6, 0.0);
            let along = (along - n * along.dot(n)).normalized();
            let (sin, cos) = 30f32.to_radians().sin_cos();
            scene.light.dir = along * cos - n * sin;
            scene.upload(&mut r);
            let want = scene.draw(&mut r);
            scene.panels[0].surface = Surface::of(SurfaceMaps {
                normal: sprite(NORMAL),
                ..SurfaceMaps::NONE
            });
            let got = scene.draw(&mut r);
            scene.panels[0].surface = Surface::NONE;
            let flat = scene.draw(&mut r);
            save("relief.png", &want);
            save("normal.png", &got);
            let (mean, max) = diff(&want, &got);
            let (seen, _) = diff(&want, &flat);
            eprintln!(
                "relief vs normal map, linear {}, hw {hw}: mean {mean:.3}, max {max}; \
                 the relief itself: {seen:.3}",
                linear.is_some()
            );
            // The layers' way takes a slope per texel, flat across it; the
            // map's is filtered. What is left is that stepping.
            assert!(seen > 1.5, "the relief shows: {seen}");
            assert!(mean < 0.12 * seen && max <= 6, "{mean} of {seen}, {max}");
        }
    }
}

#[test]
fn occlusion_darkens_the_ambient_only() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let mid = |f: &[u8]| {
        let i = ((SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) * 4) as usize;
        [f[i], f[i + 1], f[i + 2]].map(|v| trino_core::post::decode(f32::from(v) / 255.0))
    };
    let surface = Surface::of(SurfaceMaps {
        orm: sprite(ORM),
        ..SurfaceMaps::NONE
    });
    let mut scene = one(surface, UPRIGHT);
    let flat = |o: f32| Picture::of(SIDE, move |_, _| [o, 1.0, 0.0, 1.0]);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut at = |sun: f32, sky: f32, o: f32| {
            scene.linear = Some(LinearLight {
                sun: Vec3::new(sun, sun, sun),
                ambient: Ambient::Flat(Vec3::new(sky, sky, sky)),
                ..LinearLight::DEFAULT
            });
            scene.pictures.insert(sprite(ORM), flat(o));
            scene.upload(&mut r);
            mid(&scene.draw(&mut r))
        };
        // Under the sun alone a closed corner is as bright as an open one.
        assert_eq!(at(1.0, 0.0, 0.2), at(1.0, 0.0, 1.0));
        // Under the sky alone it keeps its share (of 255 steps, decoded).
        let (closed, open) = (at(0.0, 0.8, 0.4), at(0.0, 0.8, 1.0));
        let want = 102.0 / 255.0;
        for (c, o) in closed.iter().zip(open) {
            assert!((c / o - want).abs() < 0.02, "{closed:?} of {open:?}");
        }
        // And the two add up.
        let (sun, both) = (at(1.0, 0.0, 1.0), at(1.0, 0.8, 0.4));
        for i in 0..3 {
            let (got, want) = (both[i], sun[i] + closed[i]);
            assert!((got - want).abs() < 0.012, "{both:?} of {sun:?} {closed:?}");
        }
    }
}

/// One model of two submeshes, each panel of `scene` one of them.
fn two_in_one(r: &mut PcRenderer, scene: &RefScene) -> ModelId {
    let both = model("models/both");
    let mut blob = blob_of(&scene.panels);
    let mut ranges = 2u32.to_le_bytes().to_vec();
    for (i, x) in [(0u32, -1.05f32), (1, 1.05)] {
        for w in [i * 6, 6, sprite(BASE).0, i, 1] {
            ranges.extend_from_slice(&w.to_le_bytes());
        }
        for f in [x, 1.0, 0.6, 1.5] {
            ranges.extend_from_slice(&f.to_le_bytes());
        }
    }
    blob.extend_from_slice(b"SUBM");
    blob.extend_from_slice(&(ranges.len() as u32).to_le_bytes());
    blob.extend_from_slice(&ranges);
    r.upload_mesh(both, blob);
    both
}

/// The density view (issue #363) reads each submesh's own texture: a
/// material of its own on each, of textures of two sizes, and a normal map on
/// one, at the core's texels per meter on both T&L paths.
#[test]
fn the_density_view_reads_each_submeshs_own_texture() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let [rough, .., layered, _] = &surfaces()[..] else {
        unreachable!()
    };
    let at = |x: f32| Vec3::new(x, 0.0, 0.6);
    let mut scene = one(rough.1, UPRIGHT);
    scene.panels = vec![
        panel("models/left", at(-1.05), 0.2, 0.0, UPRIGHT, rough.1),
        panel("models/right", at(1.05), -0.2, 0.0, UPRIGHT, layered.1),
    ];
    // The right one's texture is a quarter of the left's, so its density is
    // half as much.
    let small = SpriteId(0x0dd5);
    let half = scene.pictures[&sprite(BASE)].side / 2;
    scene
        .pictures
        .insert(small, Picture::of(half, |u, v| [u, v, 0.5, 1.0]));
    scene.panels[1].base = small;
    scene.upload(&mut r);
    let both = two_in_one(&mut r, &scene);
    assert!(r.set_debug_view(DebugView::Density));
    r.set_debug_view_density(50.0, 0.25);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            scene.draw_by(&mut r, |r| {
                let of = [0, 1].map(|i| SubmeshSurface::of(&scene.panels[i].params_in(r)));
                let kind = Material::VertexLit;
                r.draw_model_submeshes(both, &Mat34::IDENTITY, kind, &ModelParams::DEFAULT, &of);
            });
            let size = r.internal_size();
            let values = r.read_view_values().unwrap();
            let mut seen = [0usize; 2];
            let mut densities = [0.0f32; 2];
            for y in (1..size.1 - 1).step_by(3) {
                for x in (1..size.0 - 1).step_by(3) {
                    let Some(want) = scene.sample(size, (x, y)) else {
                        continue;
                    };
                    let i = usize::from(scene.panel_at(size, (x, y)).unwrap());
                    let got = values[(y * size.0 + x) as usize];
                    let px = want.texels_per_m.unwrap();
                    assert_eq!([got[1], got[3]], [1.0, 1.0], "{x},{y}: {got:?}");
                    let texels = density_of([got[0], got[1], got[2]]).unwrap_or(0.0);
                    let off = (texels - px).abs() / px;
                    assert!(off <= 0.004, "panel {i} at {x},{y}: {texels} not {px}");
                    (seen[i], densities[i]) = (seen[i] + 1, px);
                }
            }
            assert!(seen[0] > 500 && seen[1] > 500, "{seen:?}");
            let ratio = densities[0] / densities[1];
            assert!((ratio - 2.0).abs() < 0.2, "{densities:?}");
        }
    }
}

/// Two panels side by side, each with its own set: one model of two submeshes
/// draws what two models draw.
#[test]
fn two_submeshes_two_sets() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let [rough, .., layered, _] = &surfaces()[..] else {
        unreachable!()
    };
    let at = |x: f32| Vec3::new(x, 0.0, 0.6);
    let mut scene = one(rough.1, UPRIGHT);
    scene.panels = vec![
        panel("models/left", at(-1.05), 0.2, 0.0, UPRIGHT, rough.1),
        panel("models/right", at(1.05), -0.2, 0.0, UPRIGHT, layered.1),
    ];
    scene.upload(&mut r);
    let both = two_in_one(&mut r, &scene);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let want = scene.draw(&mut r);
            let one_model = |r: &mut PcRenderer, order: [usize; 2]| {
                scene.draw_by(r, |r| {
                    let of = order.map(|i| SubmeshSurface::of(&scene.panels[i].params_in(r)));
                    let params = ModelParams::DEFAULT;
                    let (m, kind) = (Mat34::IDENTITY, Material::VertexLit);
                    r.draw_model_submeshes(both, &m, kind, &params, &of);
                })
            };
            let got = one_model(&mut r, [0, 1]);
            save("two submeshes.png", &got);
            let (mean, max) = diff(&want, &got);
            assert!(max <= 1, "hw {hw}: {mean} {max}");
            let (mean, _) = diff(&want, &one_model(&mut r, [1, 0]));
            assert!(mean > 1.0, "the two sets are two: {mean}");
        }
    }
}

const WALL: &str = r#"(
    version: 1,
    texture: Some("sprites/wall"),
    gloss: 120,
    filter: Bilinear,
    detail: Some((texture: "sprites/grain", scale_log2: 1)),
    maps: (normal: "sprites/wall_n", normal_scale: 1.25, orm: "sprites/wall_orm", gloss: 0.5),
    layers: (
        mask: "sprites/ctl",
        mask_repeats: 2.0,
        untile: true,
        relief_mm: 25,
        slots: [
            (texture: "sprites/sand", scale: 1.5, blend: Height(sharpness: 0.353)),
            (texture: "sprites/soot", scale: 0.75, turn: 0.2),
        ],
    ),
)"#;

/// A material's file, drawn as the editor does and from the baked scene as a
/// game does, is the set written in code.
#[test]
fn a_material_file_draws_as_the_set_in_code() {
    use trino_core::scene::{BakedScene, NodeAccess, NodeView, draw_nodes_surfaced};
    use trino_scene::{Entity, Library, MaterialDef, ModelComponent, Scene, Target, bake};

    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let code = Surface {
        maps: SurfaceMaps {
            gloss: 128,
            ..maps().scaled(1.25)
        },
        layers: Some(layers().with_relief(25)),
        detail: Some(DetailTexture::new(sprite(GRAIN), 1)),
        ..Surface::NONE
    };
    let mut want_scene = one(code, UPRIGHT);
    want_scene.upload(&mut r);

    let mut lib = Library::default();
    let wall = MaterialDef::from_ron(WALL).expect("the wall's file");
    assert_eq!(wall.problems(), Vec::<String>::new());
    lib.materials.insert("materials/wall".into(), wall);
    let mut scene = Scene::new("wall");
    scene.entities = vec![Entity::new("wall").with_model(ModelComponent {
        material: Some("materials/wall".into()),
        ..ModelComponent::new("models/panel")
    })];
    let item = trino_scene::resolve_for(&scene, &lib, 0.0, Target::Pc)
        .items
        .remove(0);
    let (blob, warnings) = bake::to_tscn_for(&scene, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let baked = BakedScene::parse(blob.leak()).unwrap();
    let nodes: Vec<_> = baked.nodes().collect();

    for linear in [None, Some(linear())] {
        want_scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let want = want_scene.draw(&mut r);
            save("material in code.png", &want);
            let file = want_scene.draw_by(&mut r, |r| {
                let params = item.params_for(&NodeAccess::NONE);
                let (m, at) = (model("models/panel"), Mat34::IDENTITY);
                item.draw_with(r, m, &at, &params, &NodeAccess::NONE);
            });
            save("material file.png", &file);
            let eye = want_scene.camera.eye;
            let game = want_scene.draw_by(&mut r, |r| {
                let view = NodeView {
                    root: &Mat34::IDENTITY,
                    time: 0.0,
                    eye,
                    visible: u64::MAX,
                    access: &NodeAccess::NONE,
                };
                draw_nodes_surfaced(r, &nodes, &view, baked.surface_sets());
            });
            let whole = want_scene.draw_by(&mut r, |r| {
                let view = NodeView {
                    root: &Mat34::IDENTITY,
                    time: 0.0,
                    eye,
                    visible: u64::MAX,
                    access: &NodeAccess::NONE,
                };
                baked.draw(r, &view);
            });
            assert!(whole == want, "its own draw: {:?}", diff(&whole, &want));
            let store = want_scene.draw_by(&mut r, |r| {
                let mut store = trino_core::EntityStore::<1>::new();
                store.spawn_surfaced(r, baked.nodes(), baked.surface_sets());
                store.draw(r, &Mat34::IDENTITY, 0.0, eye);
            });
            assert!(store == want, "as entities: {:?}", diff(&store, &want));
            // Without the table: the texture alone, as if there were no maps.
            let bare = want_scene.draw_by(&mut r, |r| {
                trino_core::scene::draw_nodes(r, &nodes, &Mat34::IDENTITY, 0.0, eye);
            });
            assert!(bare != want);
            assert!(file == want, "the file: {:?}", diff(&file, &want));
            assert!(game == want, "the baked scene: {:?}", diff(&game, &want));
        }
    }
}

/// Everything that turned on for the first surface stays off without one.
#[test]
fn a_frame_without_sets_builds_no_pipeline() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let built = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    let mut scene = one(Surface::NONE.with_layers(layers().with_relief(25)), UPRIGHT);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        scene.upload(&mut r);
        scene.panels[0].surface.maps = SurfaceMaps::NONE;
        let layered = scene.draw(&mut r);
        let before = built(&r);
        assert!(scene.draw(&mut r) == layered);
        // A surface of layers alone is the layers: the same id, the same
        // pipelines.
        let l = scene.panels[0].surface.layers.unwrap();
        let s = Surface::NONE.with_layers(l);
        assert_eq!(r.surface(&s), r.surface_layers(&l));
        assert_eq!(built(&r), before, "no pipeline for a surface of layers");
        scene.panels[0].surface.maps = maps();
        scene.draw(&mut r);
        assert!(built(&r) > before, "the first map builds its own");
    }
}

/// When the host hears of the first data map: before the warm-up or after.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Noted {
    Before,
    After,
}

/// A project with data maps has what draws them built at the load, and the
/// first wall costs the frame no pipeline.
#[test]
fn a_data_map_has_the_warm_up_build_its_pipelines() {
    let _g = gpu();
    use trino_core::{LinearPasses, PrecompileRequest};
    for lit in [None, Some(linear())] {
        let mut request = PrecompileRequest::CURRENT.blocking();
        if lit.is_some() {
            request = request.with_linear(LinearPasses::default());
        }
        // (A host may ask first and load after, as `apps/pc` does, and a
        // group comes later still.)
        let jobs = |noted: Option<Noted>| {
            let mut r = renderer()?;
            let mut scene = one(Surface::NONE, UPRIGHT);
            scene.linear = lit;
            scene.upload(&mut r);
            if noted == Some(Noted::Before) {
                r.note_data_map();
            }
            let mut jobs = r.precompile(&request).total;
            if noted == Some(Noted::After) {
                let built = r.pipeline_counts();
                r.note_data_map();
                assert_ne!(r.pipeline_counts(), built, "what was missing is built");
                let again = r.pipeline_counts();
                r.note_data_map();
                assert_eq!(r.pipeline_counts(), again, "the next map asks nothing");
                jobs += r.precompile_status().total;
            }
            // (What the frame itself builds at its first draw.)
            scene.draw(&mut r);
            let before = r.pipeline_counts().render_thread;
            scene.panels[0].surface = Surface::of(maps());
            scene.draw(&mut r);
            Some((jobs, r.pipeline_counts().render_thread - before))
        };
        let Some((without, late)) = jobs(None) else {
            return;
        };
        assert!(late > 0, "not asked for: built at the draw");
        for noted in [Noted::Before, Noted::After] {
            let (with, hitch) = jobs(Some(noted)).unwrap();
            assert!(with > without, "{with} jobs, {without} without maps");
            assert_eq!(hitch, 0, "linear {}, {noted:?}", lit.is_some());
        }
    }
}

/// A set nobody can tell from none: a flat normal map, a map of nothing
/// closed, the draw's own shine and no metal.
#[test]
fn layers_under_neutral_maps_draw_as_the_plain_layers() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let plain = Surface::NONE.with_layers(layers().with_relief(25));
    let mut scene = one(plain, UPRIGHT);
    let flat = [128.0 / 255.0, 128.0 / 255.0, 1.0, 1.0];
    scene
        .pictures
        .insert(sprite(NORMAL), Picture::of(SIDE, |_, _| flat));
    let gloss = scene.panels[0].params.gloss;
    let rough = 1.0 - f32::from(gloss) / 255.0;
    scene.pictures.insert(
        sprite(ORM),
        Picture::of(SIDE, |_, _| [1.0, rough, 0.0, 1.0]),
    );
    scene.upload(&mut r);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            scene.panels[0].surface = plain;
            let want = scene.draw(&mut r);
            scene.panels[0].surface.maps = maps();
            let (mean, max) = diff(&want, &scene.draw(&mut r));
            assert!(
                max <= 1,
                "linear {}, hw {hw}: {mean} {max}",
                linear.is_some()
            );
        }
    }
}

#[test]
fn quality_off_draws_the_layers_only_frame() {
    let _g = gpu();
    let Some(mut r) = renderer() else {
        return;
    };
    let quality = |surface| QualitySettings {
        surface,
        msaa: 1,
        ..QualitySettings::HIGH
    };
    let layered = Surface::NONE.with_layers(layers().with_relief(25));
    let mut scene = one(layered, UPRIGHT);
    scene.upload(&mut r);
    for linear in [None, Some(linear())] {
        scene.linear = linear;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            scene.panels[0].surface = layered;
            r.apply_quality(&quality(SurfaceSetting::High));
            let want = scene.draw(&mut r);
            scene.panels[0].surface.maps = maps();
            let with = scene.draw(&mut r);
            assert!(with != want, "the maps show");
            r.apply_quality(&quality(SurfaceSetting::Off));
            assert!(scene.draw(&mut r) == want, "Off: the layers alone");
            // The level can change from a frame to the next.
            r.apply_quality(&quality(SurfaceSetting::High));
            assert!(scene.draw(&mut r) == with);
        }
    }
}

/// What the maps cost the GPU: a wall over the whole 1080p picture, 4× MSAA
/// (the runner's), 1024² textures in the blocks a bake gives them, against
/// the same wall lit the same way without maps. Built with the trace, the
/// median of the `scene` pass's own time; always, the frame's wall time. The
/// cases take turns in blocks of ten frames, so that the clock's drift falls
/// on all of them. A measurement for ADR 0121, not a gate:
///
/// ```sh
/// TRINO_POWER=low cargo test --release -p trino-platform-pc --features trino-core/trace \
///     --test surface_maps -- --ignored --nocapture surface_maps_cost
/// ```
///
/// The table goes to `target/evidence/surface-maps/cost-<adapter>.md`.
#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn surface_maps_cost_at_1080p() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use trino_asset_pipeline::texture::BcFormat;
    use trino_core::mip::MipAlpha;
    use trino_core::trace::{self, TracePlatform, track};
    use trino_platform_pc::CompressedFormat as Gpu;
    use trino_platform_pc::trace_host::TraceHost;

    const TEXELS: u32 = 1024;
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(1920, 1080);
    r.set_msaa(true);
    r.set_hw_tnl(true);
    // The test's pictures with a grain of their own, as a bake writes them.
    let small = pictures();
    for (name, format, gpu, mean) in [
        (BASE, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Opacity),
        (NORMAL, BcFormat::Bc5, Gpu::Bc5, MipAlpha::Normal),
        (ORM, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Linear),
        (MASK, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Linear),
        (SAND, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Opacity),
        (SOOT, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Opacity),
        (GRAIN, BcFormat::Bc7, Gpu::Bc7, MipAlpha::Opacity),
    ] {
        let from = &small[&sprite(name)];
        let big = Picture::of(TEXELS, |u, v| {
            let c = from.at(Vec2::new(u, v));
            let n = ((u * 4096.0) as u32).wrapping_mul(0x9E37_79B1)
                ^ ((v * 4096.0) as u32).wrapping_mul(0x85EB_CA77);
            let n = ((n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D) >> 24) as f32 / 255.0;
            c.map(|c| c * 0.94 + n * 0.06)
        });
        let t = std::time::Instant::now();
        let blocks = format.encode_chain(TEXELS, TEXELS, &big.rgba, mean);
        println!(
            "{name}: {} in {:.2} s",
            format.name(),
            t.elapsed().as_secs_f64()
        );
        let levels = format.levels(TEXELS, TEXELS, &blocks).unwrap();
        let up =
            r.upload_sprite_compressed_levels(sprite(name), TEXELS, TEXELS, gpu, &levels, None);
        assert!(up, "{name}: this adapter has no BC");
    }
    let mut wall = one(Surface::NONE, UPRIGHT).panels.remove(0);
    // Past every edge of the picture, two repeats a metre.
    wall.p = wall
        .p
        .map(|p| Vec3::new(p.x * 8.0, (p.y - 1.0) * 8.0, p.z * 8.0));
    wall.uv = wall.uv.map(|t| Vec2::new(t.x * 32.0, t.y * 32.0));
    r.upload_mesh(wall.model, blob_of(std::slice::from_ref(&wall)));
    let layered = Surface::NONE.with_layers(layers());
    let cases = [
        ("no maps", Surface::NONE),
        (
            "normal",
            Surface::of(SurfaceMaps::new(maps().normal, SpriteId(0))),
        ),
        (
            "normal + orm",
            Surface::of(SurfaceMaps::new(maps().normal, maps().orm)),
        ),
        ("2 layers, untiled, no maps", layered),
        (
            "normal + orm + 2 layers, untiled",
            Surface::of(SurfaceMaps::new(maps().normal, maps().orm)).with_layers(layers()),
        ),
    ];
    let scene = one(Surface::NONE, UPRIGHT);
    let frame = |r: &mut PcRenderer, tier: bool, surface: Surface| {
        let p = Panel {
            surface,
            ..wall.clone()
        };
        r.begin_frame(Color::BLACK);
        r.set_camera(&scene.camera);
        r.set_light(&scene.light);
        r.set_linear_light(tier.then(linear).as_ref());
        let params = p.params_in(r);
        r.draw_model_matrix(p.model, &Mat34::IDENTITY, Material::VertexLit, &params);
        r.end_frame();
    };
    // (The wall is the whole picture, or this measures less of it.)
    frame(&mut r, false, Surface::NONE);
    let px = r.read_offscreen();
    for at in [0, 1919, 1079 * 1920, 1080 * 1920 - 1] {
        assert!(
            px[at * 4..at * 4 + 3] != [0, 0, 0],
            "a corner without the wall"
        );
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let zoned = trace::ENABLED && r.has_gpu_timer();
    let mut table = String::from(
        "| Tier | Surface | scene pass, GPU ms | over no maps | frame ms |\n|---|---|---|---|---|\n",
    );
    // (Both tiers in every round: a GPU that changes its clock halfway would
    // otherwise make one of them look dearer.)
    let both: Vec<_> = [false, true]
        .into_iter()
        .flat_map(|tier| cases.map(|(name, s)| (tier, name, s)))
        .collect();
    for &(tier, _, s) in &both {
        for _ in 0..30 {
            frame(&mut r, tier, s);
            r.wait_gpu();
        }
    }
    let mut wall_ms = vec![Vec::new(); both.len()];
    for _ in 0..16 {
        for (ms, &(tier, _, s)) in wall_ms.iter_mut().zip(&both) {
            let t = std::time::Instant::now();
            for _ in 0..10 {
                frame(&mut r, tier, s);
                r.wait_gpu();
            }
            ms.push(t.elapsed().as_secs_f64() * 100.0);
        }
    }
    let mut gpu_ms = vec![Vec::new(); both.len()];
    for round in 0..if zoned { 6 } else { 0 } {
        for (k, (ms, &(tier, _, s))) in gpu_ms.iter_mut().zip(&both).enumerate() {
            let lines = Rc::new(RefCell::new(String::new()));
            let sink = lines.clone();
            let name = format!("maps-{round}-{k}");
            let push = Box::new(move |l: &str| sink.borrow_mut().push_str(l));
            let mut host = TraceHost::start(TracePlatform::Pc, &name, push).unwrap();
            // (A wait every third frame: a GPU that idles drops its clock.)
            for i in 0..34 {
                frame(&mut r, tier, s);
                if i % 3 == 2 || i >= 30 {
                    r.wait_gpu();
                }
                host.frame();
            }
            host.finish();
            let t = trino_trace::collect(&lines.borrow()).unwrap();
            let session = t.session(&name).unwrap();
            let zones = session.zones.iter();
            let zones = zones
                // (In microseconds.)
                .filter(|z| z.track == track::GPU && session.name_of(z.name) == "scene")
                .map(|z| z.dur as f64 / 1e3);
            ms.extend(zones);
        }
    }
    for (k, (tier, name, _)) in both.iter().enumerate() {
        // (The tier's own row without maps comes first.)
        let none = k / cases.len() * cases.len();
        let pass = match zoned {
            true => {
                let mut of = |k: usize| median(&mut gpu_ms[k]);
                let (own, none) = (of(k), of(none));
                format!("{own:.3} | {:+.3}", own - none)
            }
            false => "- | -".into(),
        };
        let all = median(&mut wall_ms[k]);
        let tier = if *tier { "linear" } else { "base" };
        table += &format!("| {tier} | {name} | {pass} | {all:.2} |\n");
    }
    let adapter = r.adapter_info();
    let text = format!("Adapter: {adapter}\n1920x1080, 4x MSAA\n\n{table}");
    println!("{text}");
    let slug = adapter.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/surface-maps");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("cost-{slug}.md")), text).unwrap();
}
