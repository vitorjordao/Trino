//! The debug views on the PC renderer (issue #362, ADR 0119) against the
//! core's reference: a ray caster here finds the surface at each probed pixel
//! and `trino_core::debug_view::sample_value` says what every view must write
//! there, on both T&L paths and under the base and the linear light. Then a
//! golden per view, the counts of draw calls and of fragments, and what a
//! view leaves alone: the lit frame, its pipelines, render targets, the HUD.
//!
//! GPU-gated like the goldens; `TRINO_BLESS=1` rewrites them.

mod common;

use std::path::PathBuf;

use trino_core::debug_view::{self as reference, DebugProbe, DebugSample, DebugView, LodTag};
use trino_core::layers::{self, Texel};
use trino_core::lit::LinearLight;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Light};
use trino_core::texel_density;
use trino_core::water::{Ripple, WaveSet};
use trino_core::{
    AmbientOcclusion, BillboardParams, Blend, Color, DetailTexture, DrawFlags, DynVertex,
    DynamicMesh, LayerBlend, LocalLight, LodFade, Mat34, Material, ModelId, ModelParams, Rect,
    RenderTarget, Renderer, Shading, ShadowCast, ShadowPlane, ShadowSettings, SpriteId,
    StereoSettings, SurfaceLayer, SurfaceLayers, TexFilter, Vec2, Vec3, Water,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const W: u32 = 320;
const H: u32 = 180;

const FLOOR: ModelId = ModelId(0x3621);
const BOX: ModelId = ModelId(0x3622);
const LEAF: ModelId = ModelId(0x3623);
const PANE: ModelId = ModelId(0x3624);
const POOL: ModelId = ModelId(0x3625);
const CHECKS: SpriteId = SpriteId(0x3631);
const HOLES: SpriteId = SpriteId(0x3632);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

// --- the scene --------------------------------------------------------------

/// A corner of a mesh here: place, normal, color, UV.
type Corner = (Vec3, Vec3, Color, Vec2);

/// Two triangles of four corners in order around it, all of one normal but
/// where `bend` leans the last two.
fn quad(p: [Vec3; 4], colors: [Color; 4], bend: Vec3) -> Vec<[Corner; 3]> {
    let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
    let uv = [(0.0, 1.0), (0.0, 0.0), (1.0, 0.0), (1.0, 1.0)];
    let c: [Corner; 4] = std::array::from_fn(|i| {
        let n = if i < 2 { n } else { (n + bend).normalized() };
        (p[i], n, colors[i], Vec2::new(uv[i].0, uv[i].1))
    });
    vec![[c[0], c[1], c[2]], [c[0], c[2], c[3]]]
}

const ORANGE: Color = Color::rgb(230, 150, 60);

fn tris(model: ModelId) -> Vec<[Corner; 3]> {
    let v = Vec3::new;
    let flat = [Color::WHITE; 4];
    match model {
        FLOOR => {
            let p = [
                v(-6., 0., -4.),
                v(-6., 0., 8.),
                v(6., 0., 8.),
                v(6., 0., -4.),
            ];
            // Its colors are weights under a layered material.
            let c = [
                Color::rgb(255, 40, 40),
                Color::rgb(40, 255, 40),
                Color::rgb(40, 40, 255),
                Color::rgb(200, 200, 40),
            ];
            quad(p, c, Vec3::ZERO)
        }
        BOX => [
            [v(0., 1., 0.), v(0., 1., 1.), v(1., 1., 1.), v(1., 1., 0.)],
            [v(0., 0., 0.), v(0., 1., 0.), v(1., 1., 0.), v(1., 0., 0.)],
            [v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.), v(0., 0., 1.)],
            [v(0., 0., 1.), v(0., 1., 1.), v(0., 1., 0.), v(0., 0., 0.)],
            [v(1., 0., 0.), v(1., 1., 0.), v(1., 1., 1.), v(1., 0., 1.)],
        ]
        .into_iter()
        .flat_map(|p| {
            let p = p.map(|p| p - v(0.5, 0.0, 0.5));
            quad(p, [ORANGE; 4], v(0.3, 0.2, -0.1))
        })
        .collect(),
        LEAF | PANE => {
            let p = [v(-1., 0., 0.), v(-1., 2., 0.), v(1., 2., 0.), v(1., 0., 0.)];
            quad(p, flat, Vec3::ZERO)
        }
        _ => {
            let p = [
                v(-1., 0., -1.),
                v(-1., 0., 1.),
                v(1., 0., 1.),
                v(1., 0., -1.),
            ];
            quad(p, [Color::rgb(40, 130, 220); 4], Vec3::ZERO)
        }
    }
}

fn blob(model: ModelId) -> Vec<u8> {
    let mut verts = Vec::new();
    for t in tris(model) {
        for (p, n, c, uv) in t {
            verts.push(DynVertex {
                uv,
                ..DynVertex::new(p, n, c)
            });
        }
    }
    let idx: Vec<u16> = (0..verts.len() as u16).collect();
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&verts, &idx)
    };
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

const TEX: u32 = 4;

fn checks() -> Vec<u8> {
    (0..TEX * TEX)
        .flat_map(|i| {
            let on = (i % TEX + i / TEX).is_multiple_of(2);
            if on {
                [250, 240, 230, 255]
            } else {
                [120, 130, 140, 255]
            }
        })
        .collect()
}

/// A hole in every other texel: a mask.
fn holes() -> Vec<u8> {
    (0..TEX * TEX)
        .flat_map(|i| {
            let on = (i % TEX + i / TEX).is_multiple_of(2);
            if on { [90, 200, 70, 255] } else { [0, 0, 0, 0] }
        })
        .collect()
}

/// The density view's target in these scenes and its tolerance: the
/// textures here are 4 texels over one to four meters, so the boxes are on
/// it, the leaf under it and what has none a third thing.
const DENSITY: (f32, f32) = (3.0, 0.25);

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 2.6, -5.5),
    target: Vec3::new(0.0, 0.7, 0.5),
    fov_y: 55.0 * core::f32::consts::PI / 180.0,
    ..Camera3::DEFAULT
};

fn sun() -> Light {
    Light {
        dir: Vec3::new(0.5, -0.8, 0.45),
        ..DEFAULT_LIGHT
    }
}

struct Item {
    model: ModelId,
    matrix: Mat34,
    params: ModelParams,
    lod: LodTag,
}

fn item(model: ModelId, at: [f32; 3], yaw: f32, scale: [f32; 3], params: ModelParams) -> Item {
    let v = |a: [f32; 3]| Vec3::new(a[0], a[1], a[2]);
    let turn = Vec3::new(0.0, yaw, 0.0);
    Item {
        model,
        matrix: Mat34::from_rotation_scale_translation(turn, v(scale), v(at)),
        params,
        lod: LodTag::BASE,
    }
}

/// What the ray caster knows: textures read by the nearest texel, a mask, one
/// pane that blends over the rest, boxes of two levels.
fn items() -> Vec<Item> {
    let point = ModelParams {
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    let boxed = ModelParams {
        gloss: 200,
        metal: 128,
        tint: Color::rgb(255, 200, 180),
        ..ModelParams::DEFAULT
    };
    vec![
        item(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT),
        item(BOX, [-1.7, 0.0, 0.6], 0.5, [1.0, 1.6, 1.0], boxed),
        Item {
            lod: LodTag::level(2),
            ..item(
                BOX,
                [0.4, 0.0, 2.6],
                -0.4,
                [1.3; 3],
                ModelParams {
                    texture: Some(CHECKS),
                    gloss: 60,
                    ..point
                },
            )
        },
        item(
            LEAF,
            [2.2, 0.0, 1.0],
            0.3,
            [1.0; 3],
            ModelParams {
                texture: Some(HOLES),
                double_sided: true,
                ..point
            },
        ),
        item(
            PANE,
            [0.2, 0.0, -1.0],
            0.0,
            [0.4, 0.5, 1.0],
            ModelParams {
                tint: Color::rgba(90, 160, 250, 110),
                gloss: 255,
                ..ModelParams::DEFAULT
            },
        ),
    ]
}

fn renderer(profile: SimProfile) -> Option<PcRenderer> {
    let mut r = common::headless(profile)?;
    if profile.is_native() {
        r.set_internal_size(W, H);
    }
    for m in [FLOOR, BOX, LEAF, PANE, POOL] {
        r.upload_mesh(m, blob(m));
    }
    r.upload_sprite(CHECKS, TEX, TEX, &checks());
    r.upload_sprite(HOLES, TEX, TEX, &holes());
    Some(r)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tier {
    Base,
    Linear,
}

fn begin(r: &mut PcRenderer, tier: Tier) {
    r.begin_frame(Color::rgb(60, 80, 110));
    r.set_camera(&CAMERA);
    r.set_light(&sun());
    if tier == Tier::Linear {
        r.set_linear_light(Some(&LinearLight::from_light(&sun())));
    }
}

fn draw(r: &mut PcRenderer, items: &[Item]) {
    for i in items {
        r.set_draw_lod(i.lod);
        r.draw_model_matrix(i.model, &i.matrix, Material::VertexLit, &i.params);
    }
    r.set_draw_lod(LodTag::BASE);
}

fn frame(r: &mut PcRenderer, tier: Tier) -> Vec<u8> {
    begin(r, tier);
    draw(r, &items());
    r.end_frame();
    r.read_offscreen()
}

/// The scene of the goldens: what the ray caster does not know too (layers
/// weighed by colors, water, a card, a shadow, occlusion, a HUD).
fn full_frame(r: &mut PcRenderer) -> Vec<u8> {
    begin(r, Tier::Base);
    r.set_shadows(Some(&ShadowSettings {
        tier_max: trino_core::ShadowTier::Planar,
        ..ShadowSettings::DEFAULT
    }));
    r.set_shadow_receivers(&[ShadowPlane::ground(0.0)]);
    r.set_ambient_occlusion(Some(&AmbientOcclusion::DEFAULT));
    r.set_water(0.5, &[]);
    static PAINT: SurfaceLayers = SurfaceLayers::painted();
    let layers = r.surface_layers(&PAINT);
    let mut items = items();
    items[0].params.layers = layers;
    for i in &mut items[1..3] {
        i.params.shadow = ShadowCast::Mesh;
    }
    draw(r, &items);
    let water = ModelParams {
        gloss: 170,
        water: Some(Water::DEFAULT),
        ..ModelParams::DEFAULT
    };
    let pool = Mat34::from_rotation_scale_translation(
        Vec3::ZERO,
        Vec3::new(1.0, 1.0, 0.7),
        Vec3::new(-0.6, 0.05, -1.9),
    );
    r.draw_model_matrix(POOL, &pool, Material::VertexLit, &water);
    r.set_draw_lod(LodTag::impostor(0));
    let card = BillboardParams {
        size: Vec2::new(1.2, 1.2),
        ..BillboardParams::DEFAULT
    };
    r.draw_billboard(HOLES, Vec3::new(-3.4, 0.7, 2.0), &card);
    r.set_draw_lod(LodTag::BASE);
    r.fill_rect(Rect::new(4.0, 4.0, 40.0, 10.0), Color::rgb(250, 220, 40));
    r.end_frame();
    r.read_offscreen()
}

// --- the reference ----------------------------------------------------------

struct Hit {
    /// Its base color under the base light.
    sample: DebugSample,
    /// What multiplies into it: vertex color, tint, texel.
    factors: [[f32; 3]; 3],
    /// What must be the same all over a pixel for a probe to be fair: the
    /// triangle and the texel.
    place: (usize, usize, u32),
}

/// From the eye through the point (`x`, `y`) of the picture, in pixels: one
/// meter deep.
fn ray(camera: &Camera3, x: f32, y: f32) -> Vec3 {
    let front = (camera.target - camera.eye).normalized();
    let right = Vec3::new(0.0, 1.0, 0.0).cross(front).normalized();
    let up = front.cross(right);
    let half = camera.fov_y * 0.5;
    // (The core's own sine and cosine: they set the focal length.)
    let tan = trino_core::math3d::sin(half) / trino_core::math3d::cos(half);
    let (sx, sy) = (x / W as f32 * 2.0 - 1.0, 1.0 - y / H as f32 * 2.0);
    front + right * (sx * tan * W as f32 / H as f32) + up * (sy * tan)
}

/// The nearest surface through the point (`x`, `y`) of the picture, in
/// pixels.
fn cast(items: &[Item], x: f32, y: f32) -> Option<Hit> {
    let ray = ray(&CAMERA, x, y);
    let mut best: Option<Hit> = None;
    for (i, it) in items.iter().enumerate() {
        for (t, tri) in tris(it.model).iter().enumerate() {
            let p = tri.map(|c| it.matrix.transform_point(c.0));
            let n = (p[1] - p[0]).cross(p[2] - p[0]);
            let facing = ray.dot(n);
            if facing == 0.0 || facing > 0.0 && !it.params.double_sided {
                continue;
            }
            // `ray` is one meter deep, so the distance is the view depth.
            let z = (p[0] - CAMERA.eye).dot(n) / facing;
            let q = CAMERA.eye + ray * z;
            let area = n.dot(n);
            let weigh = |a: Vec3, b: Vec3| (b - a).cross(q - a).dot(n) / area;
            let w = [weigh(p[1], p[2]), weigh(p[2], p[0]), weigh(p[0], p[1])];
            if z <= 0.0 || w.iter().any(|w| *w < 0.0) {
                continue;
            }
            if best.as_ref().is_some_and(|b| b.sample.view_z <= z) {
                continue;
            }
            let mix = |f: &dyn Fn(&Corner) -> f32| (0..3).map(|k| f(&tri[k]) * w[k]).sum::<f32>();
            let (u, v) = (mix(&|c| c.3.x), mix(&|c| c.3.y));
            let cell = |u: f32| (u * TEX as f32).floor().rem_euclid(TEX as f32) as u32;
            let at = cell(v) * TEX + cell(u);
            let texels = match it.params.texture {
                Some(HOLES) => holes(),
                Some(_) => checks(),
                None => vec![255; (TEX * TEX * 4) as usize],
            };
            let texel = &texels[at as usize * 4..][..4];
            if texel[3] < 128 {
                continue;
            }
            let tint = it.params.tint;
            let color = [
                mix(&|c| c.2.r as f32) / 255.0,
                mix(&|c| c.2.g as f32) / 255.0,
                mix(&|c| c.2.b as f32) / 255.0,
            ];
            let tint = [tint.r, tint.g, tint.b].map(|c| c as f32 / 255.0);
            // Each corner's goes to the world, of length one, and then mixes.
            let turned = |k: usize| it.matrix.transform_normal(tri[k].1).normalized() * w[k];
            let normal = turned(0) + turned(1) + turned(2);
            let drawn = it.params.texture.is_some();
            let texels_per_m = drawn
                .then(|| {
                    let size = (TEX, TEX);
                    texel_density::triangle(p, tri.map(|c| c.3), size).map(|d| d.px_per_m)
                })
                .flatten();
            let factors = [color, tint, [0, 1, 2].map(|k| texel[k] as f32 / 255.0)];
            best = Some(Hit {
                factors,
                sample: DebugSample {
                    base: reference::base_color(&factors, false),
                    normal,
                    view_z: z,
                    gloss: it.params.gloss as f32 / 255.0,
                    metal: it.params.metal as f32 / 255.0,
                    masks: color,
                    lod: it.lod,
                    texels_per_m,
                    ..DebugSample::default()
                },
                place: (i, t, if drawn { at } else { 0 }),
            });
        }
    }
    best
}

/// The pixels to probe, with the surface at each one's center: a grid, less
/// those an edge or a texel's border crosses.
fn probes(items: &[Item]) -> Vec<(u32, u32, Option<Hit>)> {
    let mut out = Vec::new();
    for y in (4..H).step_by(7) {
        for x in (5..W).step_by(9) {
            let at = |dx: f32, dy: f32| cast(items, x as f32 + dx, y as f32 + dy);
            let center = at(0.5, 0.5);
            let place = center.as_ref().map(|h| h.place);
            let clear = [(-0.1, -0.1), (1.1, -0.1), (-0.1, 1.1), (1.1, 1.1)]
                .iter()
                .all(|&(dx, dy)| at(dx, dy).map(|h| h.place) == place);
            if clear {
                out.push((x, y, center));
            }
        }
    }
    out
}

/// The texels per meter of a pixel's value.
fn density(v: [f32; 4]) -> Option<f32> {
    reference::density_of([v[0], v[1], v[2]])
}

/// How far a value may be from the reference, of a surface of `texels` per
/// meter.
fn tolerance(view: DebugView, z: f32, texels: f32) -> f32 {
    match view {
        // Half floats, and the derivatives of two by two pixels.
        DebugView::Density => 0.004 * texels.max(1.0),
        // Half floats, and the rasterizer's sub-pixel grid on a floor seen
        // at a low angle.
        DebugView::Depth => 0.004 * z.max(1.0),
        DebugView::Normals => 0.006,
        _ => 2.0 / 255.0,
    }
}

#[test]
fn every_view_writes_what_the_core_says_on_both_paths_and_tiers() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    eprintln!("drawn with {}", r.adapter_info());
    let items = items();
    let probes = probes(&items);
    let hit = |i: usize| {
        let on = |h: &Option<Hit>| h.as_ref().is_some_and(|h| h.place.0 == i);
        probes.iter().filter(|p| on(&p.2)).count()
    };
    for i in 0..items.len() {
        assert!(hit(i) >= 3, "item {i} has {} probes", hit(i));
    }
    let sky = probes.iter().filter(|p| p.2.is_none()).count();
    assert!(sky > 10, "{sky} probes of the sky");
    let views = [
        DebugView::Base,
        DebugView::Normals,
        DebugView::Depth,
        DebugView::Gloss,
        DebugView::Metal,
        DebugView::Occlusion,
        DebugView::Masks,
        DebugView::Lod,
        DebugView::Density,
    ];
    // (The textures of the scene: 4 texels over meters.)
    r.set_debug_view_density(DENSITY.0, DENSITY.1);
    for tier in [Tier::Base, Tier::Linear] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for view in views {
                assert!(r.set_debug_view(view));
                let picture = frame(&mut r, tier);
                let stats = r.stats().tnl;
                assert_eq!(stats.pc_gpu_draws > 0, hw, "{tier:?}: the path asked for");
                let values = r.read_view_values().unwrap();
                assert_eq!(values.len(), (W * H) as usize);
                let one = r.read_view_value(W - 1, H - 1);
                assert_eq!(one.as_ref(), values.last());
                let mut worst = 0.0f32;
                for (x, y, hit) in &probes {
                    let got = values[(y * W + x) as usize];
                    let want = match hit {
                        Some(h) => {
                            let base = reference::base_color(&h.factors, tier == Tier::Linear);
                            reference::sample_value(view, &DebugSample { base, ..h.sample })
                        }
                        None => [0.0; 4],
                    };
                    let z = hit.as_ref().map_or(1.0, |h| h.sample.view_z);
                    let far = match view {
                        // The three floats are one number.
                        DebugView::Depth => {
                            let meters = |v: [f32; 4]| reference::depth_of([v[0], v[1], v[2]]);
                            (meters(got) - meters(want)).abs()
                        }
                        // So are a density's.
                        DebugView::Density => {
                            let (got, want) = (density(got), density(want));
                            assert_eq!(got.is_some(), want.is_some(), "a texture or none");
                            (got.unwrap_or(0.0) - want.unwrap_or(0.0)).abs()
                        }
                        _ => (0..3).fold(0.0, |f, i| (got[i] - want[i]).abs().max(f)),
                    };
                    let most = tolerance(view, z, density(want).unwrap_or(0.0));
                    worst = worst.max(far / most);
                    assert!(
                        far <= most && got[3] == want[3],
                        "{} at {x},{y} ({tier:?}, gpu path {hw}): {got:?}, the core says \
                         {want:?} of {:?}",
                        view.key(),
                        hit.as_ref().map(|h| h.place)
                    );
                    // And what the screen shows of it.
                    let range = r.debug_view_spread(view);
                    let shown = reference::view_color(view, got, range, [0.0; 3]);
                    let shown = reference::to_bytes(shown);
                    let at = ((y * W + x) * 4) as usize;
                    for (a, b) in picture[at..at + 3].iter().zip(shown) {
                        let off = a.abs_diff(b);
                        assert!(off <= 1, "{} shows {a}, not {b}", view.key());
                    }
                }
                eprintln!(
                    "{:<10} {tier:?} gpu={hw}: {} probes, worst {:.0}% of the tolerance",
                    view.key(),
                    probes.len(),
                    worst * 100.0
                );
            }
        }
    }
}

/// The same through wgpu's GL backend, whose shaders are GLSL as a browser's
/// on WebGL2 are (`native_gl.rs` says why a child process and why Linux).
#[test]
#[cfg(target_os = "linux")]
fn every_view_writes_the_same_through_opengl() {
    let _one = gpu();
    if renderer(SimProfile::Native).is_none() {
        return;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "every_view_writes_what_the_core_says_on_both_paths_and_tiers",
            "--nocapture",
        ])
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

// --- goldens ----------------------------------------------------------------

fn golden(name: &str, size: (u32, u32), rgba: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/pc");
    let path = dir.join(format!("{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok_and(|v| v == "1") {
        common::write_png(&path, size.0, size.1, rgba);
        return;
    }
    let file = std::fs::File::open(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; TRINO_BLESS=1 writes it", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), size, "{name}");
    // An edge may fall on the next pixel on another GPU.
    let far = |a: &[u8], b: &[u8]| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 8);
    let off = rgba.chunks(4).zip(want.chunks(4));
    let off = off.filter(|(a, b)| far(a, b)).count();
    let most = (size.0 * size.1) as usize / 100;
    if off > most {
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/evidence/debug-view")
            .join(format!("{name}.png"));
        common::write_png(&out, size.0, size.1, rgba);
        panic!("{name}: {off} pixels differ (at most {most}), see {out:?}");
    }
}

/// The value `view` has where a world point of `full_frame` shows.
fn value_at(r: &PcRenderer, p: Vec3) -> [f32; 4] {
    let (w, h) = r.internal_size();
    let at = CAMERA.world_to_screen(p, Vec2::new(w as f32, h as f32));
    let at = at.expect("a point in sight");
    r.read_view_value(at.x as u32, at.y as u32).unwrap()
}

/// What `full_frame` has beside the ray caster's scene, by what each view
/// must write there: a golden lets a pixel in a hundred be anything, and a
/// card is no more than that.
fn exact(r: &PcRenderer, view: DebugView, what: &str) {
    let rgb = |r: u8, g: u8, b: u8| [r, g, b].map(|c| c as f32 / 255.0);
    let plain = DebugSample::default();
    let water = DebugSample {
        base: rgb(40, 130, 220),
        masks: rgb(40, 130, 220),
        gloss: 170.0 / 255.0,
        ..plain
    };
    // (A texel the card's mask keeps.)
    let card = DebugSample {
        base: rgb(90, 200, 70),
        lod: LodTag::impostor(0),
        ..plain
    };
    let places = [
        ("the water", Vec3::new(-0.5, 0.05, -1.9), water),
        ("the card", Vec3::new(-3.55, 0.85, 2.0), card),
    ];
    for (name, p, sample) in places {
        let same = |v| {
            let (got, mut want) = (value_at(r, p), reference::sample_value(v, &sample));
            if v == DebugView::Base && name == "the card" && what == "3ds" {
                // (That look is bilinear: a little of the hole beside it.)
                let kept = got[1] / want[1];
                assert!(kept > 0.8, "{what}: {got:?} of {name}");
                (0..3).for_each(|i| want[i] *= kept);
            }
            let off = (0..4).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
            assert!(
                off <= 2.0 / 255.0,
                "{what}: {} of {name} is {got:?}, not {want:?}",
                v.key()
            );
        };
        match view {
            DebugView::Base | DebugView::Masks | DebugView::Lod => same(view),
            DebugView::Gloss | DebugView::Metal => same(view),
            // Neither of the two reads a texture it can be measured by.
            DebugView::Density => {
                let got = value_at(r, p);
                assert_eq!(got[1..], [0.0, 0.0, 1.0], "{what}: {name}: {got:?}");
            }
            _ => {}
        }
    }
    // The boxes and the pane are the ray caster's, and the floor's masks: the
    // vertex colors that weigh its layers. (Theirs are the picture's own size.)
    if r.internal_size() != (W, H) {
        return;
    }
    let (mut seen, mut floor) = (0, 0);
    for (x, y, hit) in probes(&items()) {
        let Some(hit) = hit else { continue };
        let value = match (hit.place.0, view) {
            (0, DebugView::Masks) if y > 60 => reference::sample_value(view, &hit.sample),
            (
                1..,
                DebugView::Base
                | DebugView::Masks
                | DebugView::Lod
                | DebugView::Metal
                | DebugView::Density,
            ) => reference::sample_value(view, &hit.sample),
            _ => continue,
        };
        let got = r.read_view_value(x, y).unwrap();
        // (The pool and the card lie over some of the floor.)
        let water = reference::sample_value(view, &water);
        // (A density is a number of texels, not a share of one.)
        let near = |want: [f32; 4]| match (view, density(got), density(want)) {
            (DebugView::Density, Some(g), Some(w)) => {
                (g - w).abs() <= 0.004 * w.max(1.0) && got[3] == want[3]
            }
            _ => (0..4).all(|i| (got[i] - want[i]).abs() <= 2.0 / 255.0),
        };
        if hit.place.0 == 0 {
            floor += near(value) as usize;
            assert!(
                near(value) || near(water) || got[..3] == [1.0; 3],
                "{what}: the floor's masks at {x},{y}: {got:?}, not {value:?}"
            );
        } else {
            seen += 1;
            assert!(near(value), "{what}: {} at {x},{y}", view.key());
        }
    }
    if view == DebugView::Masks {
        assert!(
            seen > 20 && floor > 100,
            "{seen} probes, {floor} of the floor"
        );
    }
}

#[test]
fn every_view_has_its_golden() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for (hw, view) in [true, false]
        .into_iter()
        .flat_map(|hw| DebugView::all().map(move |v| (hw, v)))
    {
        r.set_hw_tnl(hw);
        r.set_debug_view_range(0.0, 15.0);
        r.set_debug_view_density(DENSITY.0, DENSITY.1);
        assert!(r.set_debug_view(view));
        let picture = full_frame(&mut r);
        // The lit frame's light differs a little between the two paths, the CPU
        // path makes other draw calls and splits triangles, and it blends the
        // leaf with its holes, which then writes no depth for the occlusion:
        // the goldens that show those are the GPU path's.
        let paths_differ = [
            DebugView::Off,
            DebugView::Batches,
            DebugView::Wire,
            DebugView::Occlusion,
        ];
        if hw || !paths_differ.contains(&view) {
            golden(&format!("view_{}", view.key()), (W, H), &picture);
        }
        if view.is_active() {
            exact(&r, view, if hw { "GPU path" } else { "CPU path" });
        }
        // Every kind of draw is in it: the floor, a box, the water, the card.
        for (x, y) in [(20, 150), (105, 90), (140, 150), (74, 69)] {
            let value = r.read_view(x, y);
            let drawn = value.is_some_and(|v| v != DebugProbe::Background);
            assert_eq!(drawn, view.is_active(), "{} at {x},{y}", view.key());
        }
        // The HUD stays on top.
        let hud = ((8 * W + 10) * 4) as usize;
        assert_eq!(picture[hud..hud + 3], [250, 220, 40], "{}", view.key());
    }
}

/// The editor's near-orthographic Scene view draws the world at a scale of one
/// over its far eye's distance, 1/2000 and less, and a texel density there is
/// that many times the world's: more than a half float holds.
#[test]
fn a_density_reads_in_a_world_drawn_small() {
    const FINE: SpriteId = SpriteId(0x3633);
    const SIZE: u32 = 256;
    const SCALE: f32 = 1.0 / 2000.0;
    const TARGET: f32 = 512.0;
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.upload_sprite(FINE, SIZE, SIZE, &vec![200; (SIZE * SIZE * 4) as usize]);
    // A card half a meter wide with 256 texels across: 512 a meter.
    let at = Vec3::new(0.0, 0.5, 0.0);
    let params = ModelParams {
        texture: Some(FINE),
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let middle = at + Vec3::new(0.0, 0.25, 0.0);
    // `RenderCam`'s: the eye one unit off the target with the field of view
    // that keeps the target's size, and the world shrunk around it.
    let eye = CAMERA.eye - CAMERA.target;
    let far = eye.dot(eye).sqrt();
    let narrow = 2.0 * ((CAMERA.fov_y * 0.5).tan() * far * SCALE).atan();
    let small = Camera3 {
        eye: eye * (1.0 / far),
        target: Vec3::ZERO,
        fov_y: narrow,
        ..CAMERA
    };
    let spaces = [
        (1.0, CAMERA, at, middle),
        (
            SCALE,
            small,
            (at - CAMERA.target) * SCALE,
            (middle - CAMERA.target) * SCALE,
        ),
    ];
    assert!(r.set_debug_view(DebugView::Density));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shown = Vec::new();
        for (scale, camera, at, middle) in spaces {
            r.set_debug_view_density(TARGET / scale, 0.25);
            r.begin_frame(Color::BLACK);
            r.set_camera(&camera);
            let size = Vec3::new(0.25, 0.25, 0.25) * scale;
            let matrix = Mat34::from_rotation_scale_translation(Vec3::ZERO, size, at);
            r.draw_model_matrix(LEAF, &matrix, Material::VertexLit, &params);
            r.end_frame();
            let picture = r.read_offscreen();
            let p = camera.world_to_screen(middle, Vec2::new(W as f32, H as f32));
            let p = p.expect("in sight");
            let (x, y) = (p.x as u32, p.y as u32);
            let read = r.read_view(x, y).unwrap();
            let DebugProbe::Density(Some(px)) = read else {
                panic!("{read:?} at a scale of {scale}, gpu path {hw}");
            };
            let world = px * scale;
            assert!(
                (world / TARGET - 1.0).abs() < 0.01,
                "{px} at a scale of {scale}, gpu path {hw}"
            );
            let i = ((y * W + x) * 4) as usize;
            shown.push([picture[i], picture[i + 1], picture[i + 2]]);
        }
        let grey = texel_density::VIEW_ON_TARGET;
        assert_eq!(shown, [[grey.r, grey.g, grey.b]; 2], "gpu path {hw}");
    }
}

/// A console's look has the views its console has, drawn from the triangles
/// its own T&L made.
#[test]
fn a_consoles_look_offers_the_views_it_has() {
    let _one = gpu();
    for (profile, name) in [(SimProfile::N64, "n64"), (SimProfile::N3ds, "3ds")] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        for view in DebugView::active() {
            assert_eq!(r.set_debug_view(view), view.on_consoles(), "{}", view.key());
            if !view.on_consoles() {
                assert_eq!(r.debug_view(), DebugView::Off);
                continue;
            }
            let picture = frame(&mut r, Tier::Base);
            let (w, h) = r.internal_size();
            golden(&format!("view_{}_{name}", view.key()), (w, h), &picture);
            // With water and a card too, whose triangles are made elsewhere.
            full_frame(&mut r);
            exact(&r, view, name);
        }
        // Its own picture is the one it was.
        r.set_debug_view(DebugView::Lod);
        frame(&mut r, Tier::Base);
        r.set_debug_view(DebugView::Off);
        let after = frame(&mut r, Tier::Base);
        let Some(mut other) = renderer(profile) else {
            return;
        };
        assert!(after == frame(&mut other, Tier::Base), "{name}");
    }
}

/// A river longer than the T&L leaves whole, textured: three meters of depth
/// and more are split, and every piece is still the river's.
fn river() -> Item {
    let params = ModelParams {
        texture: Some(CHECKS),
        water: Some(Water::DEFAULT),
        ..ModelParams::DEFAULT
    };
    Item {
        lod: LodTag::level(2),
        ..item(POOL, [0.0, 0.0, 9.0], 0.0, [2.5, 1.0, 11.0], params)
    }
}

#[test]
fn a_split_river_is_all_river_in_a_consoles_look() {
    let _one = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        for view in [DebugView::Lod, DebugView::Masks] {
            r.set_debug_view(view);
            // The rings of a ripple lie over it: the water is still what is
            // looked at.
            let mut calm = 0;
            for rippled in [false, true] {
                begin(&mut r, Tier::Base);
                let ripples = [Ripple {
                    pos: Vec2::new(0.0, 2.0),
                    age: 0.5,
                    strength: 0.1,
                }];
                r.set_water(0.5, &ripples[..rippled as usize]);
                draw(&mut r, &[river()]);
                r.end_frame();
                let emitted = r.stats().tnl.emitted;
                assert!(emitted > 10, "split: {:?}", r.stats().tnl);
                if rippled {
                    assert!(emitted > calm + 10, "no ring: {emitted} after {calm}");
                }
                calm = emitted;
                let blue = [40, 130, 220].map(|c| c as f32 / 255.0);
                let sample = DebugSample {
                    masks: blue,
                    lod: LodTag::level(2),
                    ..DebugSample::default()
                };
                let want = reference::sample_value(view, &sample);
                let values = r.read_view_values().unwrap();
                let mut pixels = 0;
                for got in values.iter().filter(|v| v[3] > 0.0) {
                    pixels += 1;
                    let off = (0..3).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
                    assert!(off <= 2.0 / 255.0, "{profile:?} {}: {got:?}", view.key());
                }
                assert!(pixels > 2000, "{pixels} pixels of river");
            }
        }
    }
}

/// The normals of water are the swell's, the ripples' and the short waves'
/// (`water.wgsl`), worked out here by the core's functions.
#[test]
fn water_has_the_normals_its_light_reads() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // Near enough that no wave is finer than a pixel can show.
    let camera = Camera3 {
        eye: Vec3::new(0.1, 1.5, -1.1),
        target: Vec3::new(0.0, 0.0, 0.0),
        ..CAMERA
    };
    let water = Water {
        wave_amplitude: 0.06,
        wave_frequency: 0.8,
        ..Water::DEFAULT
    };
    let time = 0.7;
    let ripples = [Ripple {
        pos: Vec2::new(0.3, 0.1),
        age: 0.4,
        strength: 0.05,
    }];
    let waves = WaveSet::new(&water, time);
    let response = water.ripple_responsiveness;
    let lift = |x: f32, z: f32| {
        waves.sample(x, z).0 + trino_core::water::ripple_sample(&ripples, response, x, z).0
    };
    let normal = |x: f32, z: f32| {
        let swell = waves.sample(x, z).1;
        let rings = trino_core::water::ripple_sample(&ripples, response, x, z).1;
        let fine = |d: Vec2, a: f32, k: f32, hz: f32| {
            let t = std::f32::consts::TAU;
            d * (a * t * k * (t * (k * (d.x * x + d.y * z) - hz * time)).cos())
        };
        let g = swell
            + rings
            + fine(Vec2::new(0.83, 0.56), 0.012, 2.3, 1.3)
            + fine(Vec2::new(-0.42, 0.91), 0.008, 3.7, 1.7);
        trino_core::water::normal_of(g)
    };
    let pool: Vec<[Vec3; 3]> = tris(POOL)
        .iter()
        .map(|t| t.map(|c| c.0 + Vec3::new(0.0, lift(c.0.x, c.0.z), 0.0)))
        .collect();
    // Where a pixel's ray meets the lifted triangles.
    let meets = |x: u32, y: u32| {
        let ray = ray(&camera, x as f32 + 0.5, y as f32 + 0.5);
        pool.iter().find_map(|p| {
            let n = (p[1] - p[0]).cross(p[2] - p[0]);
            let q = camera.eye + ray * ((p[0] - camera.eye).dot(n) / ray.dot(n));
            let inside = |a: Vec3, b: Vec3| (b - a).cross(q - a).dot(n) > 0.0;
            (inside(p[0], p[1]) && inside(p[1], p[2]) && inside(p[2], p[0])).then_some(q)
        })
    };
    r.set_debug_view(DebugView::Normals);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        begin(&mut r, Tier::Base);
        r.set_camera(&camera);
        r.set_water(time, &ripples);
        let params = ModelParams {
            water: Some(water),
            ..ModelParams::DEFAULT
        };
        draw(&mut r, &[item(POOL, [0.0; 3], 0.0, [1.0; 3], params)]);
        r.end_frame();
        let values = r.read_view_values().unwrap();
        let (mut seen, mut worst, mut steep) = (0, 0.0f32, 0.0f32);
        for y in (2..H).step_by(5) {
            for x in (2..W).step_by(5) {
                let Some(q) = meets(x, y) else { continue };
                let got = values[(y * W + x) as usize];
                let n = normal(q.x, q.z);
                let want = reference::sample_value(
                    DebugView::Normals,
                    &DebugSample {
                        normal: n,
                        ..DebugSample::default()
                    },
                );
                let off = (0..4).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
                assert!(off < 0.02, "{x},{y} (gpu {hw}): {got:?}, not {want:?}");
                seen += 1;
                worst = worst.max(off);
                steep = steep.max(1.0 - n.y);
            }
        }
        eprintln!("water, gpu {hw}: {seen} probes, worst {worst:.4}");
        assert!(seen > 500 && steep > 0.05, "{seen} probes, {steep}");
    }
}

/// The floor's vertices weigh two layers of one color each: its base is the
/// blend the core works out, and its masks are the weights.
#[test]
fn a_layered_floor_shows_the_blend_and_its_weights() {
    const SAND: SpriteId = SpriteId(0x3635);
    const MOSS: SpriteId = SpriteId(0x3636);
    const WHITE: SpriteId = SpriteId(0x3637);
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let (sand, moss) = ([210, 170, 110, 200], [60, 110, 50, 140]);
    r.upload_sprite(WHITE, TEX, TEX, &common::solid(TEX, TEX, [255; 4]));
    r.upload_sprite(SAND, TEX, TEX, &common::solid(TEX, TEX, sand));
    r.upload_sprite(MOSS, TEX, TEX, &common::solid(TEX, TEX, moss));
    let set = SurfaceLayers::painted()
        .with(
            0,
            SurfaceLayer::new(SAND, 1.0, LayerBlend::Height { sharpness: 60 }),
        )
        .with(1, SurfaceLayer::new(MOSS, 1.0, LayerBlend::Overlay));
    let texel = |c: [u8; 4]| {
        let [r, g, b, a] = c.map(|v| v as f32 / 255.0);
        Texel::new(r, g, b, a)
    };
    let (white, none) = (texel([255; 4]), texel([0; 4]));
    for tier in [Tier::Base, Tier::Linear] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for view in [DebugView::Base, DebugView::Masks] {
                r.set_debug_view(view);
                begin(&mut r, tier);
                let mut items = items();
                // (Layers lie over a texture: a draw without one has none.)
                items[0].params.texture = Some(WHITE);
                items[0].params.layers = r.surface_layers(&set);
                draw(&mut r, &items);
                r.end_frame();
                let (mut seen, mut low, mut high) = (0, 1.0f32, 0.0f32);
                for (x, y, hit) in probes(&items) {
                    let Some(hit) = hit.filter(|h| h.place.0 == 0) else {
                        continue;
                    };
                    let weights = hit.sample.masks;
                    let texels = [texel(sand), texel(moss), none];
                    let blend = layers::shade_weighted(&set, white, white, none, weights, texels);
                    let sample = DebugSample {
                        base: blend.rgb,
                        ..hit.sample
                    };
                    let want = reference::sample_value(view, &sample);
                    let got = r.read_view_value(x, y).unwrap();
                    let off = (0..4).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
                    let what = format!("{} at {x},{y} ({tier:?}, gpu {hw})", view.key());
                    assert!(off <= 2.0 / 255.0, "{what}: {got:?}, not {want:?}");
                    seen += 1;
                    (low, high) = (low.min(got[0]), high.max(got[0]));
                }
                assert!(seen > 100 && high - low > 0.1, "{seen}: {low} to {high}");
            }
        }
    }
}

/// Water in a render target is shaded per vertex on the PC too.
#[test]
fn a_river_in_a_render_target_is_left_alone_by_a_view() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let target = RenderTarget::new("targets/view-river", 96, 64);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let [lit, under] = [DebugView::Off, DebugView::Lod].map(|view| {
            r.set_debug_view(view);
            begin(&mut r, Tier::Base);
            r.set_water(0.5, &[]);
            assert!(r.begin_target(&target, Color::rgb(10, 20, 30)));
            r.set_camera(&CAMERA);
            draw(&mut r, &[river()]);
            r.end_target();
            r.set_camera(&CAMERA);
            draw(&mut r, &items());
            r.end_frame();
            r.read_target(&target).unwrap()
        });
        assert!(lit == under, "gpu {hw}");
        let boxed = items()[2].matrix.transform_point(Vec3::new(0.1, 1.0, 0.0));
        let slot = LodTag::level(2).slot() as f32;
        assert_eq!(value_at(&r, boxed)[0], slot, "gpu {hw}");
    }
}

/// Every other way to draw 3D: a small pane of each side by side, read for
/// its color and its level.
#[test]
fn every_kind_of_draw_says_what_it_is() {
    const FLAT: SpriteId = SpriteId(0x3633);
    const GREY: SpriteId = SpriteId(0x3634);
    const SKIN: ModelId = ModelId(0x3626);
    let _one = gpu();
    let tint = Color::rgb(200, 90, 50);
    let plain = ModelParams::tinted(tint);
    let kinds: [(&str, ModelParams); 9] = [
        ("opaque", plain),
        (
            "unlit",
            ModelParams {
                shading: Shading::Unlit,
                ..plain
            },
        ),
        (
            "flat",
            ModelParams {
                shading: Shading::Flat,
                ..plain
            },
        ),
        (
            "blended",
            ModelParams::tinted(Color::rgba(tint.r, tint.g, tint.b, 128)),
        ),
        (
            "additive",
            ModelParams {
                blend: Blend::Add,
                ..plain
            },
        ),
        (
            "multiplied",
            ModelParams {
                blend: Blend::Multiply,
                ..plain
            },
        ),
        (
            "a decal",
            ModelParams {
                flags: DrawFlags::DECAL,
                ..plain
            },
        ),
        (
            "detailed",
            ModelParams {
                texture: Some(FLAT),
                detail: Some(DetailTexture::new(GREY, 1)),
                filter: TexFilter::Point,
                ..plain
            },
        ),
        ("a skin", plain),
    ];
    let rgb = |c: Color| [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
    let (flat, grey) = (Color::rgb(180, 120, 90), Color::rgb(140, 130, 120));
    for profile in [SimProfile::Native, SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = renderer(profile) else {
            return;
        };
        let solid = |c: Color| common::solid(TEX, TEX, [c.r, c.g, c.b, 255]);
        r.upload_sprite(FLAT, TEX, TEX, &solid(flat));
        r.upload_sprite(GREY, TEX, TEX, &solid(grey));
        let bones = trino_asset_pipeline::rig::chain(
            12,
            90,
            12,
            3.0,
            trino_asset_pipeline::rig::Binding::Rigid,
            20,
        );
        r.upload_mesh(SKIN, bones.encode().unwrap());
        let native = profile.is_native();
        let ways: &[(Tier, bool, bool)] = if native {
            &[
                (Tier::Base, true, false),
                (Tier::Base, false, false),
                (Tier::Base, true, true),
                (Tier::Base, false, true),
                (Tier::Linear, true, false),
                (Tier::Linear, false, false),
            ]
        } else {
            &[(Tier::Base, false, false), (Tier::Base, false, true)]
        };
        for &(tier, hw, lamp) in ways {
            r.set_hw_tnl(hw);
            for view in [DebugView::Base, DebugView::Lod] {
                r.set_debug_view(view);
                begin(&mut r, tier);
                if lamp {
                    let at = Vec3::new(0.0, 1.0, -1.5);
                    r.set_local_lights(&[LocalLight::point(at, Color::rgb(255, 180, 90), 6.0)]);
                }
                let place = |k: usize| (k as f32 - 4.0) * 0.65;
                for (k, (name, params)) in kinds.iter().enumerate() {
                    let (model, scale) = match *name {
                        "a skin" => (SKIN, [0.25; 3]),
                        _ => (PANE, [0.25; 3]),
                    };
                    let it = item(model, [place(k), 0.4, 0.0], 0.0, scale, *params);
                    let lod = LodTag::level(1 + (k % 3) as u8);
                    draw(&mut r, &[Item { lod, ..it }]);
                }
                r.end_frame();
                for (k, (name, _)) in kinds.iter().enumerate() {
                    let got = value_at(&r, Vec3::new(place(k) + 0.03, 0.6, 0.0));
                    let what = format!("{name}, {profile:?} {tier:?} gpu {hw} lamp {lamp}");
                    if view == DebugView::Lod {
                        let want = LodTag::level(1 + (k % 3) as u8).slot() as f32;
                        assert_eq!(got, [want, 0.0, 0.0, 1.0], "{what}");
                        continue;
                    }
                    assert_eq!(got[3], 1.0, "{what}");
                    let linear = tier == Tier::Linear && *name != "unlit";
                    let want = match *name {
                        // (Its vertex colors are the fixture's.)
                        "a skin" => continue,
                        "detailed" => {
                            reference::base_color(&[rgb(tint), rgb(flat), rgb(grey)], linear)
                        }
                        _ => rgb(tint),
                    };
                    let off = (0..3).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
                    assert!(off <= 2.0 / 255.0, "{what}: {got:?}, not {want:?}");
                }
            }
        }
    }
}

/// While one level of detail takes another's place (ADR 0132) a view shows
/// both as the frame does: each pixel of the one that has it.
#[test]
fn a_change_of_level_shows_both_levels() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let fade = LodFade {
        amount: 100,
        out: false,
    };
    let textured = |texture| ModelParams {
        texture: Some(texture),
        double_sided: true,
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    let things = [
        (BOX, [-1.7, 0.0, 0.6], ModelParams::DEFAULT),
        (BOX, [0.4, 0.0, 1.6], textured(CHECKS)),
        (LEAF, [2.2, 0.0, 1.0], textured(HOLES)),
    ];
    for (gpu_path, tier) in [
        (true, Tier::Base),
        (true, Tier::Linear),
        (false, Tier::Base),
        (false, Tier::Linear),
    ] {
        r.set_hw_tnl(gpu_path);
        for view in [DebugView::Lod, DebugView::Base] {
            assert!(r.set_debug_view(view));
            // The level that goes is 1, the one that comes 2, of another tint.
            let mut shot = |levels: &[(u8, Option<LodFade>)]| {
                begin(&mut r, tier);
                for &(level, fade) in levels {
                    let tint = [Color::rgb(230, 60, 40), Color::rgb(40, 90, 220)];
                    let tint = tint[level as usize - 1];
                    r.set_lod_fade(fade);
                    r.set_draw_lod(LodTag::level(level));
                    for &(model, at, params) in &things {
                        let i = item(model, at, 0.4, [1.0; 3], ModelParams { tint, ..params });
                        r.draw_model_matrix(model, &i.matrix, Material::VertexLit, &i.params);
                    }
                    r.set_draw_lod(LodTag::impostor(level));
                    let card = BillboardParams {
                        size: Vec2::new(1.2, 1.2),
                        tint,
                        ..BillboardParams::DEFAULT
                    };
                    r.draw_billboard(HOLES, Vec3::new(-3.4, 0.7, 2.0), &card);
                }
                r.set_lod_fade(None);
                r.set_draw_lod(LodTag::BASE);
                r.end_frame();
                r.read_offscreen()
            };
            let (old, new) = (shot(&[(1, None)]), shot(&[(2, None)]));
            let both = shot(&[(1, Some(LodFade { out: true, ..fade })), (2, Some(fade))]);
            let (mut of_old, mut of_new) = (0, 0);
            for (i, p) in both.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i as u32 % W, i as u32 / W);
                let (a, b) = (&old[i * 4..i * 4 + 4], &new[i * 4..i * 4 + 4]);
                let has = fade.has(x, y);
                let what = format!("{view:?}, GPU {gpu_path}, {tier:?}, at {x}, {y}");
                assert_eq!(p, if has { b } else { a }, "{what}");
                if a != b {
                    *(if has { &mut of_new } else { &mut of_old }) += 1;
                }
            }
            assert!(of_old > 900 && of_new > 600, "{view:?}: {of_old}, {of_new}");
        }
    }
}

/// What blends fades by its opacity while its level changes (ADR 0132), and a
/// view shows it by the one it had before: thin glass does not go out of
/// sight, and what was too thin to show does not come into it.
#[test]
fn a_change_of_level_keeps_thin_glass_in_sight() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    // (Alphas on both sides of a tenth, 26, far enough for the faded one's
    // rounding to a byte.)
    let panes = [
        (38, [-1.5, 0.3, 0.0]),
        (30, [0.0, 0.3, 0.0]),
        (8, [1.5, 0.3, 0.0]),
    ];
    let tints = [(230, 60, 40), (40, 90, 220)];
    for (gpu_path, tier) in [
        (true, Tier::Base),
        (true, Tier::Linear),
        (false, Tier::Base),
        (false, Tier::Linear),
    ] {
        r.set_hw_tnl(gpu_path);
        for amount in [10, 60, 128, 200, 245] {
            for view in [DebugView::Lod, DebugView::Base] {
                assert!(r.set_debug_view(view));
                begin(&mut r, tier);
                for (k, out) in [true, false].into_iter().enumerate() {
                    assert!(r.set_lod_fade(Some(LodFade { amount, out })));
                    let (red, green, blue) = tints[k];
                    for (a, at) in panes {
                        let params = ModelParams::tinted(Color::rgba(red, green, blue, a));
                        let lod = LodTag::level(1 + k as u8);
                        let it = item(PANE, at, 0.0, [0.5; 3], params);
                        draw(&mut r, &[Item { lod, ..it }]);
                    }
                }
                r.set_lod_fade(None);
                r.end_frame();
                for (a, at) in panes {
                    let got = value_at(&r, Vec3::new(at[0] + 0.05, 0.8, 0.0));
                    let what = format!("alpha {a} at {amount}, {view:?}, GPU {gpu_path}, {tier:?}");
                    if a < 26 {
                        assert_eq!(got[3], 0.0, "{what}");
                        continue;
                    }
                    // The level that comes is drawn last, over the other.
                    let (red, green, blue) = tints[1];
                    let want = match view {
                        DebugView::Lod => [LodTag::level(2).slot() as f32, 0.0, 0.0],
                        _ => [red, green, blue].map(|c: u8| c as f32 / 255.0),
                    };
                    let off = (0..3).fold(0.0f32, |f, i| (got[i] - want[i]).abs().max(f));
                    assert!(got[3] == 1.0 && off <= 2.0 / 255.0, "{what}: {got:?}");
                }
            }
        }
    }
}

// --- counts -----------------------------------------------------------------

/// Three panes one behind the other over a floor, and a mask in front.
#[test]
fn overdraw_counts_what_was_shaded_whatever_it_hid() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let pane = |z: f32| {
        let glass = ModelParams::tinted(Color::rgba(90, 160, 250, 110));
        item(PANE, [0.0, 0.0, z], 0.0, [1.0; 3], glass)
    };
    let holed = items().remove(3).params;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        r.set_debug_view(DebugView::Overdraw);
        begin(&mut r, Tier::Base);
        draw(&mut r, &[pane(0.0), pane(1.0), pane(2.0)]);
        draw(&mut r, &[item(LEAF, [3.0, 0.0, 0.0], 0.0, [1.0; 3], holed)]);
        r.end_frame();
        let count = |r: &PcRenderer, x, y| r.read_view(x, y).unwrap();
        // The middle of the panes, one of them beside the others, and the sky.
        assert_eq!(count(&r, W / 2, H / 2), DebugProbe::Count(3), "gpu {hw}");
        assert_eq!(count(&r, 4, 4), DebugProbe::Background, "gpu {hw}");
        // A hole was shaded as much as a leaf: no gap in the mask's square.
        let (at, _) = CAMERA
            .world_to_screen(Vec3::new(3.0, 1.0, 0.0), Vec2::new(W as f32, H as f32))
            .map(|p| ((p.x as u32, p.y as u32), ()))
            .unwrap();
        for dx in 0..24 {
            let got = count(&r, at.0 - 12 + dx, at.1);
            assert_eq!(got, DebugProbe::Count(1), "gpu {hw}, {dx}");
        }
    }
}

#[test]
fn batches_gives_each_draw_call_its_own_number() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_debug_view(DebugView::Batches);
    let boxed = |x: f32, params| item(BOX, [x, 0.0, 0.0], 0.0, [1.0; 3], params);
    let textured = ModelParams {
        texture: Some(CHECKS),
        ..ModelParams::DEFAULT
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        begin(&mut r, Tier::Base);
        draw(
            &mut r,
            &[
                boxed(-2.0, ModelParams::DEFAULT),
                boxed(0.0, ModelParams::DEFAULT),
                boxed(2.0, textured),
            ],
        );
        r.end_frame();
        let calls = r.frame_times().draw_calls;
        let screen = Vec2::new(W as f32, H as f32);
        let id = |x: f32| {
            let p = CAMERA.world_to_screen(Vec3::new(x, 0.5, -0.5), screen);
            let p = p.unwrap();
            match r.read_view(p.x as u32, p.y as u32) {
                Some(DebugProbe::Batch(id)) => id,
                other => panic!("{other:?}"),
            }
        };
        let (a, b, c) = (id(-2.0), id(0.0), id(2.0));
        assert_eq!(a, b, "two copies of a mesh are one call (gpu {hw})");
        assert_ne!(a, c, "another texture is another call (gpu {hw})");
        assert!(a < calls && c < calls, "{a} and {c} of {calls}");
    }
}

/// The edges of the wire view are where the triangles' edges are.
#[test]
fn wire_draws_the_edges_over_the_lit_frame() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        r.set_debug_view(DebugView::Off);
        let lit = frame(&mut r, Tier::Base);
        r.set_debug_view(DebugView::Wire);
        let wire = frame(&mut r, Tier::Base);
        let values = r.read_view_values().unwrap();
        let (mut on, mut off) = (0, 0);
        for (x, y, hit) in probes(&items()) {
            let Some(hit) = hit else { continue };
            let edge = values[(y * W + x) as usize][0];
            let at = ((y * W + x) * 4) as usize;
            let (a, b) = (&lit[at..at + 3], &wire[at..at + 3]);
            if edge == 0.0 {
                assert_eq!(a, b, "{x},{y} is {:?}", hit.place);
                off += 1;
            } else {
                on += 1;
            }
        }
        assert!(off > 40, "{off} probes off the edges, {on} on them");
        // The floor's diagonal, and the near side of a box's top.
        let screen = Vec2::new(W as f32, H as f32);
        let corner = items()[1].matrix.transform_point(Vec3::new(0.0, 1.0, -0.5));
        for p in [Vec3::new(-2.5, 0.0, -0.5), corner] {
            let p = CAMERA.world_to_screen(p, screen).unwrap();
            let near = (-1..=1).any(|dy| {
                let value = r.read_view_value(p.x as u32, (p.y as i32 + dy) as u32);
                value.unwrap()[0] > 0.5
            });
            assert!(near, "no edge at {p:?} (gpu {hw})");
        }
    }
}

// --- what a view leaves alone -----------------------------------------------

/// The pipelines `main` (88fe6c0c, before there were views) builds for
/// `full_frame`, and `view_off.png` is the picture it draws of it: this file's
/// scene run there, without `set_draw_lod`.
const MAINS_PIPELINES: u32 = 16;

#[test]
fn no_view_is_the_old_frame_and_not_one_pipeline_more() {
    let _one = gpu();
    let (Some(mut never), Some(mut r)) =
        (renderer(SimProfile::Native), renderer(SimProfile::Native))
    else {
        return;
    };
    let built = |r: &PcRenderer| {
        let c = r.pipeline_counts();
        c.render_thread + c.precompiled
    };
    let plain = full_frame(&mut never);
    full_frame(&mut r);
    assert_eq!(built(&r), built(&never));
    assert_eq!(built(&r), MAINS_PIPELINES, "main's count");
    let before = built(&r);
    for view in DebugView::active() {
        r.set_debug_view(view);
        full_frame(&mut r);
    }
    assert!(built(&r) > before, "a view builds its own");
    r.set_debug_view(DebugView::Off);
    let off = built(&r);
    assert!(full_frame(&mut r) == plain, "the frame after the views");
    assert_eq!(built(&r), off);
    assert_eq!(r.read_view(W / 2, H / 2), None);
}

/// A mirror's picture is the game's under any view, and the screen's view is
/// of the screen's own triangles.
#[test]
fn a_render_target_keeps_its_picture() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let target = RenderTarget::new("targets/view-test", 96, 64);
    let both = |r: &mut PcRenderer| {
        begin(r, Tier::Base);
        assert!(r.begin_target(&target, Color::rgb(10, 20, 30)));
        r.set_camera(&CAMERA);
        draw(r, &items());
        r.end_target();
        r.set_camera(&CAMERA);
        draw(r, &items());
        r.end_frame();
        (r.read_target(&target).unwrap(), r.read_offscreen())
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        r.set_debug_view(DebugView::Off);
        let (mirror, _) = both(&mut r);
        r.set_debug_view(DebugView::Normals);
        let (under, screen) = both(&mut r);
        assert!(mirror == under, "the target under a view (gpu {hw})");
        assert!(screen == frame(&mut r, Tier::Base), "the screen (gpu {hw})");
    }
}

/// MSAA, a render scale, the post stack and the sun's map are the lit
/// frame's: the view is the same picture with them.
#[test]
fn a_view_is_the_same_whatever_lights_the_frame() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_debug_view(DebugView::Normals);
    let want = frame(&mut r, Tier::Base);
    r.set_msaa(true);
    assert!(frame(&mut r, Tier::Base) == want, "MSAA");
    for tier in [Tier::Base, Tier::Linear] {
        begin(&mut r, tier);
        r.set_post(Some(&trino_core::PostSettings::default()));
        r.set_shadows(Some(&ShadowSettings::DEFAULT));
        let mut items = items();
        items[1].params.shadow = ShadowCast::Mesh;
        draw(&mut r, &items);
        r.end_frame();
        assert!(r.read_offscreen() == want, "post and shadows, {tier:?}");
    }
    r.set_msaa(false);
    let mut quality = trino_core::QualitySettings::HIGH;
    quality.render_scale = 0.5;
    r.apply_quality(&quality);
    assert!(frame(&mut r, Tier::Base) == want, "half the scale");
}

/// What a view says is the last frame's: none of it is left for a frame
/// without 3D (a menu, an empty scene).
#[test]
fn a_frame_without_3d_has_no_surface_to_read() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_debug_view(DebugView::Lod);
    frame(&mut r, Tier::Base);
    assert!(r.read_view(W / 2, H / 2).is_some());
    begin(&mut r, Tier::Base);
    r.fill_rect(Rect::new(0.0, 0.0, 300.0, 170.0), Color::WHITE);
    r.end_frame();
    assert_eq!(r.read_view(W / 2, H / 2), None);
}

/// The player's color filter would take the colors away from their legend.
#[test]
fn a_color_filter_leaves_a_view_its_colors() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    let lit = frame(&mut r, Tier::Base);
    r.set_debug_view(DebugView::Lod);
    let want = frame(&mut r, Tier::Base);
    r.set_cvd_filter(trino_core::CvdMode::Deuteranopia);
    assert!(frame(&mut r, Tier::Base) == want);
    r.set_debug_view(DebugView::Off);
    assert!(frame(&mut r, Tier::Base) != lit, "the filter is on");
}

/// A view is one picture, a slider fixed by the game's settings or not.
#[test]
fn a_view_has_one_eye() {
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::N3ds) else {
        return;
    };
    let eyes = |r: &mut PcRenderer, view| {
        r.set_debug_view(view);
        r.begin_frame(Color::BLACK);
        r.set_stereo(Some(&StereoSettings {
            slider: Some(1.0),
            ..StereoSettings::new(0.2, 5.0)
        }));
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        draw(r, &items());
        r.end_frame();
        r.stats().stereo.eyes
    };
    assert_eq!(eyes(&mut r, DebugView::Off), 2);
    assert_eq!(eyes(&mut r, DebugView::Lod), 1);
}

// --- a measurement ----------------------------------------------------------

/// What a view adds to the lit frame, which is drawn with one too: the scene
/// above with 2,000 boxes more, at 1080p with 4x MSAA. Blocks of frames with
/// and without the view in turn, in both orders, the median of the pairs. A
/// graphics card slows its clock when it has little to do: before each pair it
/// draws without a pause until the clock is up, and each row says its clock.
/// Run it alone:
///
/// ```sh
/// cargo test -p trino-platform-pc --test debug_view -- --ignored --nocapture what_a_view_costs
/// ```
///
/// `VK_DRIVER_FILES=/dev/null` measures OpenGL. `TRINO_VIEW_COST=overdraw,wire`
/// measures those views alone.
#[test]
#[ignore = "a measurement: run alone with --ignored --nocapture"]
fn what_a_view_costs_at_1080p() {
    /// The clock an AMD card runs at now and its highest, in MHz (`None`:
    /// another system).
    fn clock() -> Option<(u32, u32)> {
        let cards = std::fs::read_dir("/sys/class/drm").ok()?;
        let table = cards
            .flatten()
            .find_map(|c| std::fs::read_to_string(c.path().join("device/pp_dpm_sclk")).ok())?;
        let mhz = |line: &str| {
            let word = line.split_whitespace().nth(1)?.to_lowercase();
            word.trim_end_matches("mhz").parse().ok()
        };
        let now = table.lines().find(|l| l.trim_end().ends_with('*'))?;
        Some((mhz(now)?, table.lines().filter_map(mhz).max()?))
    }
    const BLOCK: usize = 6;
    const PAIRS: usize = 8;
    let _one = gpu();
    let Some(mut r) = renderer(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(1920, 1080);
    r.set_msaa(true);
    let mut scene = items();
    for i in 0..2000 {
        let (x, z) = ((i % 50) as f32, (i / 50) as f32);
        let at = [x * 0.24 - 6.0, 0.0, z * 0.2];
        let params = ModelParams {
            texture: Some(CHECKS),
            ..ModelParams::DEFAULT
        };
        scene.push(item(BOX, at, x, [0.1, 0.3, 0.1], params));
    }
    let run = |r: &mut PcRenderer, view: DebugView, n: usize| {
        r.set_debug_view(view);
        let t = std::time::Instant::now();
        for _ in 0..n {
            begin(r, Tier::Base);
            draw(r, &scene);
            r.end_frame();
            r.wait_gpu();
        }
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    println!("{}", r.adapter_info());
    // Frames on top of one another, until the clock is up (3 s at most).
    let warm = |r: &mut PcRenderer| {
        let started = std::time::Instant::now();
        r.set_hw_tnl(true);
        r.set_debug_view(DebugView::Normals);
        let up = || clock().is_none_or(|(now, top)| now * 10 >= top * 9);
        while started.elapsed().as_secs_f32() < 0.1
            || started.elapsed().as_secs_f32() < 3.0 && !up()
        {
            for _ in 0..4 {
                begin(r, Tier::Base);
                draw(r, &scene);
                r.end_frame();
            }
        }
        r.wait_gpu();
    };
    println!(
        "| T&L | view | lit frame ms | with the view ms | added ms | MHz, lowest and median |\n|---|---|---|---|---|---|"
    );
    for gpu_path in [true, false] {
        r.set_hw_tnl(gpu_path);
        let only = std::env::var("TRINO_VIEW_COST").ok();
        let asked = |view: &DebugView| {
            (only.as_deref()).is_none_or(|o| o.split(',').any(|k| k == view.key()))
        };
        for view in DebugView::active().filter(asked) {
            let (mut off, mut on, mut added) = (Vec::new(), Vec::new(), Vec::new());
            // (A view's first frame builds its pipelines.)
            run(&mut r, view, 2);
            let mut clocks = Vec::new();
            for pair in 0..PAIRS {
                let mut of = |view| {
                    warm(&mut r);
                    r.set_hw_tnl(gpu_path);
                    run(&mut r, view, 2);
                    let ms = run(&mut r, view, BLOCK);
                    clocks.extend(clock().map(|c| c.0));
                    ms
                };
                let (a, b) = if pair % 2 == 0 {
                    let a = of(DebugView::Off);
                    (a, of(view))
                } else {
                    let b = of(view);
                    (of(DebugView::Off), b)
                };
                off.push(a);
                on.push(b);
                added.push(b - a);
            }
            clocks.sort_unstable();
            println!(
                "| {} | {} | {:.2} | {:.2} | {:+.2} | {:?}, {:?} |",
                if gpu_path { "GPU" } else { "CPU" },
                view.key(),
                median(off),
                median(on),
                median(added),
                clocks.first(),
                clocks.get(clocks.len() / 2)
            );
        }
    }
}
