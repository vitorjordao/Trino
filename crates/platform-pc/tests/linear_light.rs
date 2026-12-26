//! The linear-light tier on the PC renderer (issue #185, ADR 0067) against
//! the core's reference. A ray caster here finds what each pixel shows and
//! asks `trino_core::lit` for its color, shadow map texel by texel; both
//! T&L paths must draw that within 2/255. Then what the shadow leaves
//! alone, and that a frame without the tier is byte for byte the old one.
//!
//! Evidence: `target/evidence/linear-light/`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

use trino_core::lit::{
    self, Ambient, AmbientSh, ConeFade, LinearLight, LinearScene, LinearSurface, LocalFalloff,
    Reflection, ShadowLookup, SkyId, SkyTable,
};
use trino_core::math3d;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Blend, Bloom, Color, DEFAULT_LIGHT, DetailTexture, DrawFlags, DynVertex, DynamicMesh,
    EmissiveStrength, Fog, Instance, LayerBlend, LightShadow, LocalLight, Mat34, Material, ModelId,
    ModelParams, PostSettings, RenderTarget, Renderer, Shading, ShadowCast, ShadowSettings,
    SpriteId, SurfaceLayer, SurfaceLayers, TexFilter, Tonemap, Transform3, UvScroll, Vec2, Vec3,
};
use trino_platform_pc::renderer::ShadowView;
use trino_platform_pc::{PcRenderer, SimProfile};

/// One GPU test at a time in this binary (see `local_lights.rs`).
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(r) => Some(r),
        Err(e) => {
            if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                panic!("TRINO_REQUIRE_GPU set but no adapter: {e}");
            }
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
    }
}

// --- the scene --------------------------------------------------------------

const FLOOR: ModelId = ModelId(0x6501);
const WALL: ModelId = ModelId(0x6502);
const BOX: ModelId = ModelId(0x6503);
const BRICKS: SpriteId = SpriteId(0x6510);
const GRAIN: SpriteId = SpriteId(0x6511);
const TEX: u32 = 8;

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 3.4, -6.0),
    target: Vec3::new(0.2, 0.7, 0.6),
    fov_y: 55.0 * core::f32::consts::PI / 180.0,
    ..Camera3::DEFAULT
};

fn sun() -> Light {
    Light {
        dir: Vec3::new(0.5, -0.8, 0.45),
        ..DEFAULT_LIGHT
    }
}

/// Four corners, counter-clockwise from outside, and their UVs.
type Quad = ([Vec3; 4], [Vec2; 4]);

fn quad_mesh(quads: &[Quad], color: Color) -> Vec<u8> {
    let (mut verts, mut idx) = (Vec::new(), Vec::new());
    for (p, uv) in quads {
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
        let at = verts.len() as u16;
        for k in 0..4 {
            verts.push(DynVertex {
                uv: uv[k],
                ..DynVertex::new(p[k], n, color)
            });
        }
        idx.extend([at, at + 1, at + 2, at, at + 2, at + 3]);
    }
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&verts, &idx)
    };
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

fn floor_quads() -> Vec<Quad> {
    let s = 7.0;
    let v = |x, z| Vec3::new(x, 0.0, z);
    vec![([v(-s, -s), v(-s, s), v(s, s), v(s, -s)], [Vec2::ZERO; 4])]
}

/// A wall facing the camera, its texture twice across.
fn wall_quads() -> Vec<Quad> {
    let v = |x, y| Vec3::new(x, y, 0.0);
    vec![(
        [v(-2.0, 0.0), v(-2.0, 2.0), v(2.0, 2.0), v(2.0, 0.0)],
        [
            Vec2::new(0.0, 1.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(2.0, 0.0),
            Vec2::new(2.0, 1.0),
        ],
    )]
}

/// A unit box standing on its base.
fn box_quads() -> Vec<Quad> {
    let v = |x: f32, y: f32, z: f32| Vec3::new(x - 0.5, y, z - 0.5);
    [
        [v(0., 1., 0.), v(0., 1., 1.), v(1., 1., 1.), v(1., 1., 0.)],
        [v(0., 0., 0.), v(0., 1., 0.), v(1., 1., 0.), v(1., 0., 0.)],
        [v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.), v(0., 0., 1.)],
        [v(0., 0., 1.), v(0., 1., 1.), v(0., 1., 0.), v(0., 0., 0.)],
        [v(1., 0., 0.), v(1., 1., 0.), v(1., 1., 1.), v(1., 0., 1.)],
        [v(0., 0., 1.), v(0., 0., 0.), v(1., 0., 0.), v(1., 0., 1.)],
    ]
    .map(|p| (p, [Vec2::ZERO; 4]))
    .to_vec()
}

fn bricks() -> Vec<u8> {
    (0..TEX * TEX)
        .flat_map(|i| {
            let (x, y) = (i % TEX, i / TEX);
            let k = ((x * 5 + y * 3) % 8) as u8;
            [150 + k * 9, 120 + k * 7, 100 + (x as u8) * 8, 255]
        })
        .collect()
}

/// The wall's detail layer: a pattern the bricks don't repeat.
fn grain() -> Vec<u8> {
    (0..TEX * TEX)
        .flat_map(|i| {
            let k = ((i * 7 + i / TEX * 3) % 5) as u8;
            [255 - k * 22, 180 + k * 15, 210 - k * 9, 255]
        })
        .collect()
}

const FLOOR_COLOR: Color = Color::rgb(170, 160, 140);
const BOX_COLOR: Color = Color::rgb(220, 220, 220);

fn setup(r: &mut PcRenderer) {
    r.upload_mesh(FLOOR, quad_mesh(&floor_quads(), FLOOR_COLOR));
    r.upload_mesh(WALL, quad_mesh(&wall_quads(), Color::WHITE));
    r.upload_mesh(BOX, quad_mesh(&box_quads(), BOX_COLOR));
    r.upload_sprite(BRICKS, TEX, TEX, &bricks());
    r.upload_sprite(GRAIN, TEX, TEX, &grain());
}

/// One draw of the scene.
#[derive(Clone)]
struct Obj {
    model: ModelId,
    matrix: Mat34,
    params: ModelParams,
}

fn obj(model: ModelId, at: [f32; 3], yaw: f32, size: [f32; 3], params: ModelParams) -> Obj {
    let matrix = Transform3 {
        position: Vec3::new(at[0], at[1], at[2]),
        rotation: Vec3::new(0.0, yaw, 0.0),
        scale: Vec3::new(size[0], size[1], size[2]),
    }
    .matrix();
    Obj {
        model,
        matrix,
        params,
    }
}

const CASTS: ModelParams = ModelParams {
    shadow: ShadowCast::Mesh,
    ..ModelParams::DEFAULT
};

/// The reference scene: flat colors, a textured wall with a detail layer
/// that glows through its texture, shadow edges (one of a caster behind the
/// camera) and a plain emissive.
fn objects(s: &Setup) -> Vec<Obj> {
    let (gloss, metal, emissive_strength) = (s.gloss, s.metal, s.strength);
    let p = |tint, emissive| ModelParams {
        tint,
        emissive,
        gloss,
        metal,
        emissive_strength,
        ..CASTS
    };
    let black = Color::rgb(0, 0, 0);
    vec![
        obj(
            FLOOR,
            [0.0; 3],
            0.0,
            [1.0; 3],
            ModelParams {
                gloss,
                metal,
                ..ModelParams::DEFAULT
            },
        ),
        obj(
            WALL,
            [0.6, 0.0, 2.6],
            0.2,
            [1.0; 3],
            ModelParams {
                texture: Some(BRICKS),
                filter: TexFilter::Bilinear,
                detail: Some(DetailTexture::new(GRAIN, 1)),
                ..p(Color::rgb(230, 240, 255), Color::rgb(70, 30, 110))
            },
        ),
        obj(
            BOX,
            [-1.6, 0.0, 0.4],
            0.5,
            [0.8, 1.7, 0.8],
            p(Color::rgb(230, 90, 70), black),
        ),
        obj(
            BOX,
            [1.5, 0.0, -0.3],
            -0.9,
            [0.9, 0.7, 0.7],
            p(Color::rgb(60, 80, 120), Color::rgb(180, 90, 20)),
        ),
        obj(
            BOX,
            [-2.4, 6.5, -5.4],
            0.0,
            [1.2, 0.3, 1.2],
            p(Color::WHITE, black),
        ),
    ]
}

/// A lighting state of the scene.
struct Setup {
    light: Light,
    linear: LinearLight,
    locals: Vec<LocalLight>,
    wetness: f32,
    gloss: u8,
    metal: u8,
    strength: EmissiveStrength,
}

fn draw_objects(r: &mut PcRenderer, objects: &[Obj]) {
    for o in objects {
        r.draw_model_matrix(o.model, &o.matrix, Material::VertexLit, &o.params);
    }
}

fn frame(r: &mut PcRenderer, s: &Setup, linear: bool) -> Vec<u8> {
    r.begin_frame(Color::rgb(40, 60, 90));
    r.set_camera(&CAMERA);
    r.set_light(&s.light);
    r.set_shadows(Some(&SHADOWS));
    r.set_local_lights(&s.locals);
    r.set_wetness(s.wetness);
    if linear {
        r.set_linear_light(Some(&s.linear));
    }
    draw_objects(r, &objects(s));
    r.end_frame();
    r.read_offscreen()
}

const SHADOWS: ShadowSettings = ShadowSettings {
    map_size: 1024,
    distance: 24.0,
    ..ShadowSettings::DEFAULT
};

// --- the reference ----------------------------------------------------------

/// A world triangle pair's plane and what it shows.
struct Face {
    p: [Vec3; 4],
    uv: [Vec2; 4],
    n: Vec3,
    obj: usize,
}

impl Face {
    /// Where the ray meets the face: the distance along `d`, and the UV.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec2)> {
        let dn = d.dot(self.n);
        if dn.abs() < 1e-7 {
            return None;
        }
        let t = (self.p[0] - o).dot(self.n) / dn;
        let q = o + d * t - self.p[0];
        // Every face here is a parallelogram: its edges are the axes.
        let (a, b) = (self.p[1] - self.p[0], self.p[3] - self.p[0]);
        let (u, v) = (q.dot(a) / a.dot(a), q.dot(b) / b.dot(b));
        let inside = t > 0.0 && (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);
        let (ua, ub) = (self.uv[1] - self.uv[0], self.uv[3] - self.uv[0]);
        inside.then(|| {
            (
                t,
                Vec2::new(
                    self.uv[0].x + ua.x * u + ub.x * v,
                    self.uv[0].y + ua.y * u + ub.y * v,
                ),
            )
        })
    }
}

fn faces(objects: &[Obj]) -> Vec<Face> {
    let mut out = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        let quads = match o.model {
            FLOOR => floor_quads(),
            WALL => wall_quads(),
            _ => box_quads(),
        };
        for (p, uv) in quads {
            let p = p.map(|p| o.matrix.transform_point(p));
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            out.push(Face { p, uv, n, obj: i });
        }
    }
    out
}

/// A texture at `uv`: bilinear over the encoded texels, wrapping.
fn texel(tex: &[u8], uv: Vec2) -> Vec3 {
    let at = |x: i32, y: i32| {
        let i = (y.rem_euclid(TEX as i32) * TEX as i32 + x.rem_euclid(TEX as i32)) as usize * 4;
        Vec3::new(tex[i] as f32, tex[i + 1] as f32, tex[i + 2] as f32) * (1.0 / 255.0)
    };
    let (x, y) = (uv.x * TEX as f32 - 0.5, uv.y * TEX as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    let row = |y| at(x0, y) * (1.0 - fx) + at(x0 + 1, y) * fx;
    let c = row(y0) * (1.0 - fy) + row(y0 + 1) * fy;
    Vec3::new(
        trino_core::post::decode(c.x),
        trino_core::post::decode(c.y),
        trino_core::post::decode(c.z),
    )
}

fn mul(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x * b.x, a.y * b.y, a.z * b.z)
}

/// The frame the core predicts.
struct Reference {
    /// Each pixel's color; `None` for the background and what is left out.
    want: Vec<Option<Color>>,
    /// Left out: pixels of a face with a neighbor of another (antialiasing
    /// mixes them).
    outline: u32,
    /// Left out: their shadow reads a texel the rasterizer may round either
    /// way.
    ties: u32,
    /// Kept, on a shadow's edge.
    penumbra: u32,
}

fn reference(r: &PcRenderer, s: &Setup) -> Reference {
    let (w, h) = r.internal_size();
    let objects = objects(s);
    let faces = faces(&objects);
    let (tex, detail) = (bricks(), grain());
    let dir = s.light.dir.normalized();

    // The map as the light pass rasterizes it: the first caster behind each
    // texel's center, pushed back by the pipeline's slope bias.
    let mut spheres = Vec::new();
    for o in objects.iter().filter(|o| o.params.shadow.casts()) {
        r.inspect_model(o.model, &mut |m| {
            spheres.push(trino_core::shadow::caster_sphere(m.bounds(), &o.matrix));
        });
    }
    let size = SHADOWS.map_size as u32;
    let aspect = w as f32 / h as f32;
    let fit = trino_core::shadow::map_fit(
        &CAMERA,
        aspect,
        s.light.dir,
        SHADOWS.distance,
        SHADOWS.map_size,
        &spheres,
    )
    .unwrap();
    let look = ShadowLookup::new(&fit, size, SHADOWS.softness, 3, SHADOWS.distance);
    let m = &fit.matrix.m;
    let row = |i: usize| Vec3::new(m[i][0], m[i][1], m[i][2]);
    let cache: RefCell<HashMap<(i32, i32), (f32, bool)>> = RefCell::default();
    // Set when a lookup reads a texel whose center a caster's edge crosses:
    // the rasterizer (1/256 of a texel) may fill it or not.
    let tie = Cell::new(false);
    let compared = Cell::new(0.0f32);
    let depth = |x: i32, y: i32| {
        let (d, tied) = *cache.borrow_mut().entry((x, y)).or_insert_with(|| {
            // The world point at map depth 0 under a texel's center.
            let near = |x: f32, y: f32| {
                let mx = (x + 0.5) / size as f32 * 2.0 - 1.0;
                let my = 1.0 - (y + 0.5) / size as f32 * 2.0;
                [mx, my, 0.0]
                    .iter()
                    .enumerate()
                    .fold(Vec3::ZERO, |p, (i, v)| {
                        p + row(i) * ((v - m[i][3]) / row(i).dot(row(i)))
                    })
            };
            let o = near(x as f32, y as f32);
            let casters = || {
                faces
                    .iter()
                    .filter(|f| objects[f.obj].params.shadow.casts())
            };
            let covers = |f: &Face, dx: f32, dy: f32| {
                let e = 1.0 / 256.0;
                f.hit(near(x as f32 + dx * e, y as f32 + dy * e), dir)
                    .is_some()
            };
            let tied = casters().any(|f| {
                let c = covers(f, -1.0, -1.0);
                [(1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
                    .iter()
                    .any(|(dx, dy)| covers(f, *dx, *dy) != c)
            });
            let d = casters()
                .filter_map(|f| {
                    let (t, _) = f.hit(o, dir)?;
                    let plane = |o: Vec3| (f.p[0] - o).dot(f.n) / dir.dot(f.n);
                    let slope = (plane(near(x as f32 + 1.0, y as f32)) - t)
                        .abs()
                        .max((plane(near(x as f32, y as f32 + 1.0)) - t).abs());
                    Some((t + 1.5 * slope) / fit.depth)
                })
                .fold(1.0, f32::min);
            (d, tied)
        });
        // Or a caster within half a millimeter of what it may shadow, at
        // the foot of the wall: the compare's own tie.
        let close = (d - compared.get()).abs() * fit.depth < 5e-4;
        tie.set(tie.get() || tied || close);
        d
    };

    let view = CAMERA.view().m;
    let half = CAMERA.fov_y * 0.5;
    // The renderer's own focal length: the core's sine and cosine.
    let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
    let axis = |i: usize| Vec3::new(view[i][0], view[i][1], view[i][2]);
    let mut hits = vec![None; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            // View depth 1 along the ray: its length is the view depth.
            let d = axis(0) * ((x as f32 + 0.5 - w as f32 * 0.5) / focal)
                + axis(1) * (-(y as f32 + 0.5 - h as f32 * 0.5) / focal)
                + axis(2);
            hits[(y * w + x) as usize] = faces
                .iter()
                .enumerate()
                .filter(|(_, f)| f.n.dot(d) < 0.0)
                .filter_map(|(i, f)| f.hit(CAMERA.eye, d).map(|(t, uv)| (i, t, uv, d)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
        }
    }
    let scene = LinearScene {
        linear: &s.linear,
        sun_dir: s.light.dir,
        locals: &s.locals,
        wetness: s.wetness,
        eye: CAMERA.eye,
    };
    let mut out = vec![None; hits.len()];
    let (mut outline, mut ties, mut penumbra) = (0, 0, 0);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = (y * w + x) as usize;
            let Some((face, z, uv, d)) = hits[i] else {
                continue;
            };
            let edge = [-1i64, 0, 1].iter().any(|dy| {
                [-1i64, 0, 1].iter().any(|dx| {
                    let n = (i as i64 + dy * w as i64 + dx) as usize;
                    hits[n].is_none_or(|h| h.0 != face)
                })
            });
            if edge {
                outline += 1;
                continue;
            }
            let f = &faces[face];
            let o = &objects[f.obj];
            let (color, texture) = match o.model {
                FLOOR => (FLOOR_COLOR, Vec3::ONE),
                WALL => (
                    Color::WHITE,
                    mul(
                        texel(&tex, uv),
                        texel(&detail, Vec2::new(uv.x * 2.0, uv.y * 2.0)),
                    ),
                ),
                _ => (BOX_COLOR, Vec3::ONE),
            };
            let base = mul(lit::linear(color), texture);
            let surface = LinearSurface {
                pos: CAMERA.eye + d * z,
                normal: f.n,
                albedo: mul(base, lit::linear(o.params.tint)),
                emissive: mul(
                    lit::emission(o.params.emissive, o.params.emissive_strength),
                    texture,
                ),
                gloss: o.params.gloss as f32 / 255.0,
                metal: o.params.metal as f32 / 255.0,
            };
            tie.set(false);
            let off = look.offset * (2.0 - f.n.dot(-dir));
            compared.set(fit.matrix.transform_point(surface.pos + f.n * off).z - look.bias);
            let visible =
                look.visibility(surface.pos, f.n, -dir, z, s.linear.shadow_strength, &depth);
            if tie.get() {
                ties += 1;
                continue;
            }
            penumbra += (visible > 1.0 - s.linear.shadow_strength && visible < 1.0) as u32;
            let c = lit::shade_linear(&surface, &scene, visible);
            out[i] = Some(lit::display(lit::fog_linear(c, &s.light.fog, z)));
        }
    }
    Reference {
        want: out,
        outline,
        ties,
        penumbra,
    }
}

fn setups() -> Vec<(&'static str, Setup)> {
    let v = |x, y, z| Vec3::new(x, y, z);
    let lamps = |k: f32| {
        vec![
            LocalLight::point(v(-0.2, 1.3, 1.6), Color::rgb(255, 150, 60), 3.5).with_intensity(k),
            LocalLight::spot(
                v(2.8, 3.0, -1.5),
                v(-0.4, -1.0, 0.3),
                0.3,
                0.6,
                Color::rgb(90, 160, 255),
                6.0,
            )
            .with_intensity(4.0 * k),
        ]
    };
    let probe = AmbientSh::from_radiance(12, &|d| {
        let up = d.y.max(0.0);
        v(0.15 + 0.2 * d.x.max(0.0), 0.2 + 0.1 * up, 0.25 + 0.3 * up)
    });
    vec![
        (
            "sun",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(1.9, 1.7, 1.3),
                    ambient: Ambient::Flat(v(0.12, 0.16, 0.25)),
                    ..LinearLight::DEFAULT
                },
                locals: vec![],
                wetness: 0.0,
                gloss: 0,
                metal: 0,
                strength: EmissiveStrength::ONE,
            },
        ),
        (
            "lamps",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(0.9, 0.8, 0.7),
                    ambient: Ambient::Trilight {
                        sky: v(0.1, 0.2, 0.4),
                        equator: v(0.2, 0.15, 0.1),
                        ground: v(0.05, 0.04, 0.02),
                    },
                    ..LinearLight::DEFAULT
                },
                locals: lamps(0.8),
                wetness: 0.0,
                gloss: 110,
                metal: 0,
                strength: EmissiveStrength::ONE,
            },
        ),
        // Issue #186's fields: a metal gives up the sun's and the lamps'
        // diffuse and colors their highlights, an emissive shines more.
        (
            "metal",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(1.4, 1.3, 1.1),
                    ambient: Ambient::Flat(v(0.15, 0.17, 0.2)),
                    ..LinearLight::DEFAULT
                },
                locals: lamps(0.8),
                wetness: 0.3,
                gloss: 150,
                metal: 200,
                strength: EmissiveStrength::new(1.625),
            },
        ),
        // Issue #237: everything mirrors its surroundings, a half metal and
        // the wet parts more.
        (
            "mirrored",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(0.8, 0.7, 0.6),
                    ambient: Ambient::Flat(v(0.1, 0.12, 0.15)),
                    diffuse: 0.96,
                    reflection: Reflection {
                        sky: v(0.3, 0.5, 1.1),
                        horizon: v(0.9, 0.8, 0.7),
                        ground: v(0.12, 0.08, 0.05),
                        strength: 0.8,
                        grazing: 0.0,
                    },
                    ..LinearLight::DEFAULT
                },
                locals: lamps(0.5),
                // Past the material's own gloss.
                wetness: 0.95,
                gloss: 170,
                metal: 128,
                strength: EmissiveStrength::ONE,
            },
        ),
        // Issue #247's terms on top: the measured rim and the metal's own
        // highlights, both partway.
        (
            "measured",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(0.4, 0.35, 0.3),
                    ambient: Ambient::Flat(v(0.1, 0.12, 0.15)),
                    diffuse: 0.96,
                    reflection: Reflection {
                        sky: v(0.3, 0.5, 1.1),
                        horizon: v(0.9, 0.8, 0.7),
                        ground: v(0.12, 0.08, 0.05),
                        strength: 0.8,
                        grazing: 0.9,
                    },
                    metal_shine: 0.3,
                    ..LinearLight::DEFAULT
                },
                locals: lamps(0.3),
                wetness: 0.4,
                gloss: 90,
                metal: 110,
                strength: EmissiveStrength::ONE,
            },
        ),
        // A metal past the cap of its highlight.
        (
            "polished",
            Setup {
                light: sun(),
                linear: LinearLight {
                    sun: v(0.4, 0.35, 0.3),
                    ambient: Ambient::Flat(v(0.1, 0.12, 0.15)),
                    metal_shine: 1.0,
                    ..LinearLight::DEFAULT
                },
                locals: lamps(0.3),
                wetness: 0.0,
                gloss: 250,
                metal: 230,
                strength: EmissiveStrength::ONE,
            },
        ),
        (
            "physical",
            Setup {
                light: Light {
                    fog: Fog {
                        color: Color::rgb(150, 170, 200),
                        near: 5.0,
                        far: 16.0,
                    },
                    ..sun()
                },
                linear: LinearLight {
                    sun: v(1.6, 1.4, 1.1),
                    ambient: Ambient::Sh(probe),
                    falloff: LocalFalloff::InverseSquare,
                    diffuse: 0.96,
                    shadow_strength: 0.7,
                    ..LinearLight::DEFAULT
                },
                locals: lamps(1.2),
                wetness: 0.5,
                gloss: 0,
                metal: 0,
                strength: EmissiveStrength::ONE,
            },
        ),
    ]
}

fn save(r: &PcRenderer, name: &str, img: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/linear-light");
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = r.internal_size();
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(img).unwrap();
}

/// The acceptance of issue #185: the reference scene within 2/255 of the
/// core, on the GPU T&L and on the CPU T&L.
#[test]
fn both_paths_draw_what_the_core_computes() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    for (name, s) in setups() {
        let Reference {
            want,
            outline,
            ties,
            penumbra,
        } = reference(&r, &s);
        assert!(
            penumbra > 4 * ties,
            "{name}: {penumbra} edge pixels, {ties} ties"
        );
        let checked = want.iter().flatten().count();
        assert!(checked * 2 > want.len(), "{name}: {checked} pixels checked");
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let img = frame(&mut r, &s, true);
            let path = if hw { "gpu" } else { "cpu" };
            save(&r, &format!("{name}_{path}"), &img);
            let (mut worst, mut at, mut sum, mut over) = (0u8, 0, 0u64, 0);
            let mut diff = vec![0u8; img.len()];
            for (i, c) in want.iter().enumerate() {
                diff[i * 4 + 3] = 255;
                let Some(c) = c else { continue };
                let d = [c.r, c.g, c.b]
                    .iter()
                    .zip(&img[i * 4..])
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                diff[i * 4..i * 4 + 3].fill(d.saturating_mul(40));
                sum += d as u64;
                over += (d > 2) as u32;
                if d > worst {
                    (worst, at) = (d, i);
                }
            }
            save(&r, &format!("{name}_{path}_diff"), &diff);
            let w = r.internal_size().0 as usize;
            println!(
                "{name} {path}: worst {worst}/255 at ({}, {}), mean {:.3}, {over} of {checked} over 2, \
                 {penumbra} of them on a shadow's edge, {ties} ties and {outline} outline pixels left out",
                at % w,
                at / w,
                sum as f64 / checked as f64
            );
            assert!(
                worst <= 2,
                "{name} on the {path} path: {worst}/255 at ({}, {}): {:?} vs {:?}",
                at % w,
                at / w,
                &img[at * 4..at * 4 + 3],
                want[at]
            );
        }
    }
}

/// Without the tier nothing changes: a frame drawn after linear ones, or
/// with the light set and taken back, is the old frame byte for byte.
#[test]
fn a_frame_without_the_tier_is_the_old_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    for (name, s) in setups() {
        let before = frame(&mut r, &s, false);
        let linear = frame(&mut r, &s, true);
        assert!(before != linear, "{name}: the tier drew nothing new");
        assert!(before == frame(&mut r, &s, false), "{name}: the tier stays");
    }
}

/// Looks at a ball of radius 1 at the origin from far along −z, so every
/// point of it is seen from very nearly −z.
const FAR: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -60.0),
    target: Vec3::ZERO,
    fov_y: 0.045,
    ..Camera3::DEFAULT
};

/// A white ball in the shade (a sun of 0), and the linear light of its
/// pixels at the given unit normals.
fn ball(r: &mut PcRenderer, linear: &LinearLight, params: ModelParams, at: &[Vec3]) -> Vec<Vec3> {
    let id = ModelId(0x6505);
    let shape = trino_asset_pipeline::Primitive {
        shape: trino_asset_pipeline::Shape::Sphere { radius: 1.0 },
        color: [255; 4],
        segments: 48,
        ..Default::default()
    };
    r.upload_mesh(id, shape.build().encode().unwrap());
    r.begin_frame(Color::BLACK);
    r.set_camera(&FAR);
    r.set_light(&sun());
    r.set_linear_light(Some(linear));
    r.draw_model_matrix(id, &Mat34::IDENTITY, Material::VertexLit, &params);
    r.end_frame();
    let img = r.read_offscreen();
    at.iter()
        .map(|n| {
            let c = px_from(&FAR, r.internal_size(), &img, *n);
            lit::linear(Color::rgb(c[0] as u8, c[1] as u8, c[2] as u8))
        })
        .collect()
}

/// Issue #237's acceptance: a white metal ball in the shade shows the sky it
/// is given, at three gloss values, on both paths. The sky is red above,
/// green across and blue below, so a channel is the share that came from
/// each. Polished, the share is worked out by hand: a normal tilted by t
/// mirrors the height sin 2t, 2 · 0.6 · 0.8 = 0.96 here. At the other two
/// glosses it is the glTF specification's microfacet integral, summed over a
/// million directions outside the engine.
#[test]
fn a_white_metal_ball_in_the_shade_shows_the_sky() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let sky = Reflection {
        sky: Vec3::new(1.0, 0.0, 0.0),
        horizon: Vec3::new(0.0, 1.0, 0.0),
        ground: Vec3::new(0.0, 0.0, 1.0),
        strength: 1.0,
        grazing: 0.0,
    };
    let linear = LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(Vec3::new(0.3, 0.3, 0.3)),
        reflection: sky,
        ..LinearLight::DEFAULT
    };
    let v = Vec3::new;
    let normals = [v(0.0, 0.6, -0.8), v(0.0, -0.6, -0.8), v(0.0, 0.0, -1.0)];
    for (gloss, close, want) in [
        // A mirror doubles what the mesh's packed normals are off by.
        (
            255,
            0.02,
            [v(0.96, 0.04, 0.0), v(0.0, 0.04, 0.96), v(0.0, 1.0, 0.0)],
        ),
        (
            128,
            0.04,
            [
                v(0.712, 0.180, 0.007),
                v(0.007, 0.180, 0.712),
                v(0.136, 0.645, 0.136),
            ],
        ),
        (
            0,
            0.04,
            [
                v(0.150, 0.170, 0.021),
                v(0.021, 0.170, 0.150),
                v(0.068, 0.170, 0.068),
            ],
        ),
    ] {
        let metal = ModelParams {
            gloss,
            metal: 255,
            ..ModelParams::DEFAULT
        };
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let got = ball(&mut r, &linear, metal, &normals);
            save_ball(
                &r,
                &format!("metal_ball_{gloss}_{}", if hw { "gpu" } else { "cpu" }),
            );
            for (got, want) in got.iter().zip(want) {
                let d = *got - want;
                let worst = d.x.abs().max(d.y.abs()).max(d.z.abs());
                println!("gloss {gloss}, GPU {hw}: {got:?} for {want:?}");
                assert!(
                    worst <= close,
                    "gloss {gloss}, GPU {hw}: {got:?} vs {want:?}"
                );
            }
        }
    }
    // Without it the same ball is the ambient alone, gray all over.
    let bare = LinearLight {
        reflection: Reflection::OFF,
        ..linear
    };
    let metal = ModelParams {
        gloss: 255,
        metal: 255,
        ..ModelParams::DEFAULT
    };
    for c in ball(&mut r, &bare, metal, &normals) {
        assert!((c.x - 0.3).abs() < 0.01 && c.x == c.z, "{c:?}");
    }
}

fn save_ball(r: &PcRenderer, name: &str) {
    save(r, name, &r.read_offscreen());
}

/// The other half of the acceptance: what is no metal gains the reflection
/// at grazing angles and almost nothing facing the camera.
#[test]
fn a_ball_that_is_no_metal_mirrors_at_its_edge() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let one = Vec3::ONE;
    let on = LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(one * 0.1),
        reflection: Reflection {
            sky: one,
            horizon: one,
            ground: one,
            strength: 1.0,
            grazing: 0.0,
        },
        ..LinearLight::DEFAULT
    };
    let off = LinearLight {
        reflection: Reflection::OFF,
        ..on
    };
    // Facing the camera, at 60 degrees, and at a cosine of 0.3.
    let edge = (1.0f32 - 0.09).sqrt();
    let normals = [
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.75f32.sqrt(), 0.0, -0.5),
        Vec3::new(edge, 0.0, -0.3),
    ];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut gain = |gloss| {
            let p = ModelParams {
                gloss,
                ..ModelParams::DEFAULT
            };
            let a = ball(&mut r, &on, p, &normals);
            let b = ball(&mut r, &off, p, &normals);
            [0, 1, 2].map(|i| a[i].x - b[i].x)
        };
        // Schlick by hand: 0.04 + 0.96 · (1 − c)⁵ = 0.04, 0.07, 0.201.
        let polished = gain(255);
        for (got, want) in polished.iter().zip([0.04, 0.07, 0.201]) {
            assert!((got - want).abs() < 0.03, "GPU {hw}: {polished:?}");
        }
        assert!(polished[0] < 0.05, "GPU {hw}: {polished:?}");
        // Matte: 1 to 5 % everywhere.
        let matte = gain(0);
        assert!(
            matte.iter().all(|g| (0.005..0.05).contains(g)),
            "GPU {hw}: {matte:?}"
        );
    }
}

/// Issue #247's rim on a ball of gloss 128, by hand: the share is
/// (0.04 + 0.502·(1 − c)⁴) / (1 + 0.248²) = 0.0377 facing the camera, 0.0672
/// at 60 degrees and 0.0990 at a cosine of 0.4.
#[test]
fn a_ball_shows_the_measured_rim() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let one = Vec3::ONE;
    let linear = |strength, grazing| LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(one * 0.1),
        reflection: Reflection {
            sky: one,
            horizon: one,
            ground: one,
            strength,
            grazing,
        },
        ..LinearLight::DEFAULT
    };
    let normals = [
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.75f32.sqrt(), 0.0, -0.5),
        Vec3::new(0.84f32.sqrt(), 0.0, -0.4),
    ];
    let p = ModelParams {
        gloss: 128,
        ..ModelParams::DEFAULT
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let bare = ball(&mut r, &linear(0.0, 1.0), p, &normals);
        let rim = ball(&mut r, &linear(1.0, 1.0), p, &normals);
        save_ball(&r, &format!("rim_ball_{}", if hw { "gpu" } else { "cpu" }));
        for ((a, b), want) in rim.iter().zip(bare).zip([0.0377, 0.0672, 0.0990]) {
            let got = a.x - b.x;
            // (A pixel at the rim spans 0.01 of it.)
            assert!((got - want).abs() < 0.015, "GPU {hw}: {got}, not {want}");
        }
    }
}

/// A strength of 0 is the frame without the field, byte for byte, whatever
/// its colors, and shares its lighting state.
#[test]
fn a_reflection_of_no_strength_draws_nothing() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    for (name, mut s) in setups() {
        let on = s.linear.reflection;
        s.linear.reflection = Reflection::OFF;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let plain = frame(&mut r, &s, true);
            s.linear.reflection = Reflection {
                sky: Vec3::ONE,
                strength: 0.0,
                ..on
            };
            assert!(plain == frame(&mut r, &s, true), "{name}, GPU {hw}");
            s.linear.reflection.strength = 0.5;
            assert!(plain != frame(&mut r, &s, true), "{name}, GPU {hw}");
            s.linear.reflection = Reflection::OFF;
        }
    }
    r.begin_frame(Color::BLACK);
    r.set_camera(&CAMERA);
    r.set_light(&sun());
    let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
    for sky in [0.0, 1.0, f32::NAN] {
        r.set_linear_light(Some(&LinearLight {
            reflection: Reflection {
                sky: Vec3::ONE * sky,
                ..Reflection::OFF
            },
            ..LIN
        }));
        draw_objects(&mut r, std::slice::from_ref(&floor));
    }
    r.end_frame();
    assert_eq!(r.frame_times().linear_states, 1);
}

/// Surroundings whose three colors tell up, across and down apart, some of
/// them past white at `k` over 1.
fn surroundings(k: f32, strength: f32) -> Reflection {
    Reflection {
        sky: Vec3::new(0.2, 0.5, 1.0) * k,
        horizon: Vec3::new(0.9, 0.7, 0.5) * k,
        ground: Vec3::new(0.1, 0.05, 0.02) * k,
        strength,
        grazing: 0.0,
    }
}

/// The light the core gives a point seen from [`CAMERA`],
/// before the tonemap.
fn core_light(linear: &LinearLight, light: &Light, surface: LinearSurface) -> Vec3 {
    seen_light(&CAMERA, linear, light, surface)
}

/// [`core_light`] from any camera.
fn seen_light(
    camera: &Camera3,
    linear: &LinearLight,
    light: &Light,
    surface: LinearSurface,
) -> Vec3 {
    let scene = LinearScene {
        linear,
        sun_dir: light.dir,
        locals: &[],
        wetness: 0.0,
        eye: camera.eye,
    };
    let z = camera.view().transform_point(surface.pos).z;
    lit::fog_linear(lit::shade_linear(&surface, &scene, 1.0), &light.fog, z)
}

/// A point of a surface facing up, polished by `p`.
fn facing_up(pos: Vec3, color: Color, p: &ModelParams) -> LinearSurface {
    LinearSurface {
        pos,
        normal: Vec3::new(0.0, 1.0, 0.0),
        albedo: lit::linear(color),
        emissive: Vec3::ZERO,
        gloss: p.gloss as f32 / 255.0,
        metal: p.metal as f32 / 255.0,
    }
}

#[track_caller]
fn close(got: [i32; 3], want: Color, tolerance: i32, what: &str) {
    let off = [want.r, want.g, want.b]
        .iter()
        .zip(got)
        .map(|(a, b)| (*a as i32 - b).abs())
        .max();
    assert!(off <= Some(tolerance), "{what}: {got:?}, not {want:?}");
}

/// Lighting states that differ in nothing but what they mirror, in one
/// frame: each draw keeps its own, and one that mirrors nothing doesn't
/// turn the others' off, first or last.
#[test]
fn every_draw_mirrors_its_own_surroundings() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let mirrors = [
        Reflection::OFF,
        surroundings(1.0, 1.0),
        surroundings(1.0, 0.5),
        surroundings(0.4, 1.0),
    ]
    .map(|reflection| LinearLight { reflection, ..LIN });
    // And in nothing but the terms of issue #247, one, the other and none.
    let rim = Reflection {
        grazing: 1.0,
        ..mirrors[1].reflection
    };
    let measured = [
        mirrors[1],
        LinearLight {
            reflection: rim,
            ..LIN
        },
        LinearLight {
            metal_shine: 1.0,
            ..mirrors[1]
        },
        LinearLight {
            metal_shine: 1.0,
            ..LIN
        },
    ];
    let p = ModelParams {
        gloss: 200,
        metal: 180,
        ..ModelParams::DEFAULT
    };
    // Rougher and seen nearly edge-on, where the two shares part; the sun
    // across from the camera, for the highlight.
    let low = Camera3 {
        eye: Vec3::new(0.0, 1.6, -5.0),
        target: Vec3::ZERO,
        ..CAMERA
    };
    let across = Light {
        dir: Vec3::new(0.0, -0.3, -0.95),
        ..slab_light()
    };
    let rough = ModelParams { gloss: 110, ..p };
    every_state(&mut r, &CAMERA, &slab_light(), &mirrors, p);
    every_state(&mut r, &low, &across, &measured, rough);
}

/// Four states in one frame, in both orders, each slab the core's color; no
/// two of them the same.
fn every_state(
    r: &mut PcRenderer,
    camera: &Camera3,
    light: &Light,
    states: &[LinearLight; 4],
    p: ModelParams,
) {
    let x = |i: usize| i as f32 - 1.5;
    let want = |i: usize| {
        let top = facing_up(Vec3::new(x(i), 0.2, 0.0), BOX_COLOR, &p);
        let light = seen_light(camera, &states[i], light, top);
        (top.pos, lit::display(light))
    };
    for i in 0..4 {
        for j in 0..i {
            let (a, b) = (want(i).1, want(j).1);
            let off = a.g.abs_diff(b.g).max(a.b.abs_diff(b.b));
            assert!(off > 8, "{j} and {i}: {a:?}, {b:?}");
        }
    }
    for (hw, msaa) in [(true, false), (true, true), (false, false), (false, true)] {
        r.set_hw_tnl(hw);
        r.set_msaa(msaa);
        for order in [[0, 1, 2, 3], [3, 2, 1, 0]] {
            r.begin_frame(Color::BLACK);
            r.set_camera(camera);
            r.set_light(light);
            for i in order {
                r.set_linear_light(Some(&states[i]));
                let slab = obj(BOX, [x(i), 0.0, 0.0], 0.0, [0.8, 0.2, 0.8], p);
                draw_objects(r, &[slab]);
            }
            r.end_frame();
            assert_eq!(r.frame_times().linear_states, 4);
            let img = r.read_offscreen();
            for i in 0..4 {
                let (at, want) = want(i);
                let what = format!("state {i} of {order:?}, gpu {hw}, msaa {msaa}");
                close(px_from(camera, r.internal_size(), &img, at), want, 2, &what);
            }
        }
    }
}

/// Under the post stack (the HDR target's own pipelines) a reflection past
/// white reaches the tonemap whole.
#[test]
fn a_reflection_past_white_reaches_the_tonemap() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let post = PostSettings {
        tonemap: Tonemap::Reinhard,
        ..PostSettings::DEFAULT
    };
    let plain = LinearLight {
        reflection: surroundings(8.0, 1.0),
        ..LIN
    };
    let measured = LinearLight {
        reflection: Reflection {
            grazing: 1.0,
            ..plain.reflection
        },
        metal_shine: 1.0,
        ..plain
    };
    for (linear, gloss) in [(plain, 220), (measured, 60)] {
        past_white(&mut r, &post, linear, gloss);
    }
}

fn past_white(r: &mut PcRenderer, post: &PostSettings, linear: LinearLight, gloss: u8) {
    let p = ModelParams {
        gloss,
        metal: 255,
        ..ModelParams::DEFAULT
    };
    let point = facing_up(Vec3::ZERO, FLOOR_COLOR, &p);
    let light = core_light(&linear, &sun(), point);
    assert!(light.x > 1.0, "{light:?}");
    let want = trino_core::post::tonemap(Tonemap::Reinhard, [light.x, light.y, light.z]);
    let want = lit::display(Vec3::new(want[0], want[1], want[2]));
    for (hw, msaa) in [(true, false), (true, true), (false, false), (false, true)] {
        r.set_hw_tnl(hw);
        r.set_msaa(msaa);
        r.begin_frame(Color::BLACK);
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        r.set_post(Some(post));
        r.set_linear_light(Some(&linear));
        draw_objects(r, &[obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], p)]);
        r.end_frame();
        let img = r.read_offscreen();
        close(
            px(r, &img, Vec3::ZERO),
            want,
            2,
            &format!("gpu {hw}, msaa {msaa}"),
        );
    }
}

/// The surface layers' relief tilts what is mirrored: a wall whose heights
/// rise downward leans up and shows more of the sky, by the angle the
/// heights give.
#[test]
fn a_layers_relief_tilts_the_reflection() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    // A step of 32/255 a texel, down the picture; the wall shows its 8
    // texels over 2 units.
    let heights = SpriteId(0x6512);
    let ramp: Vec<u8> = (0..TEX * TEX)
        .flat_map(|i| [240, 240, 240, (i / TEX * 32) as u8])
        .collect();
    r.upload_sprite(heights, TEX, TEX, &ramp);
    let layer = SurfaceLayer::new(heights, 1.0, LayerBlend::Height { sharpness: 255 });
    let bare = SurfaceLayers::painted().with(0, layer);
    let relief = bare.with_relief(250);
    let slope = 0.25 * (32.0 / 255.0) / (2.0 / TEX as f32);
    let linear = LinearLight {
        sun: Vec3::ZERO,
        ambient: Ambient::Flat(Vec3::ONE * 0.1),
        reflection: surroundings(1.0, 1.0),
        ..LinearLight::DEFAULT
    };
    // Between the centers of two rows, away from the ramp's wrap.
    let pos = Vec3::new(0.3, 1.0, 0.0);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |set: &SurfaceLayers, shading| {
            let params = ModelParams {
                texture: Some(BRICKS),
                filter: TexFilter::Bilinear,
                layers: r.surface_layers(set),
                gloss: 160,
                metal: 255,
                shading,
                ..ModelParams::DEFAULT
            };
            let img = small(
                &mut r,
                &linear,
                &[obj(WALL, [0.0; 3], 0.0, [1.0; 3], params)],
            );
            px(&r, &img, pos)
        };
        // The layers' color, as an unlit draw shows it.
        let c = shot(&bare, Shading::Unlit);
        let albedo = lit::linear(Color::rgb(c[0] as u8, c[1] as u8, c[2] as u8));
        let want = |tilt: f32| {
            let surface = LinearSurface {
                pos,
                normal: Vec3::new(0.0, tilt, -1.0).normalized(),
                albedo,
                emissive: Vec3::ZERO,
                gloss: 160.0 / 255.0,
                metal: 1.0,
            };
            lit::display(core_light(&linear, &sun(), surface))
        };
        let (flat, tilted) = (want(0.0), want(slope));
        assert!(
            flat.r.abs_diff(tilted.r) > 8,
            "the tilt shows: {flat:?} {tilted:?}"
        );
        close(
            shot(&bare, Shading::Gouraud),
            flat,
            3,
            &format!("flat, gpu {hw}"),
        );
        close(
            shot(&relief, Shading::Gouraud),
            tilted,
            3,
            &format!("tilted, gpu {hw}"),
        );
    }
}

/// Colors and strengths whose product no float holds mirror white, not
/// black, with the post stack and without.
#[test]
fn absurd_surroundings_are_white() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let post = PostSettings {
        tonemap: Tonemap::Aces,
        bloom: Some(Bloom::DEFAULT),
        ..PostSettings::DEFAULT
    };
    let p = ModelParams {
        gloss: 200,
        metal: 255,
        ..ModelParams::DEFAULT
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (color, strength) in [(100.0, 1e38), (3e38, 2.0), (0.5, f32::MAX), (1e30, 1.0)] {
            let all = Vec3::ONE * color;
            let linear = LinearLight {
                reflection: Reflection {
                    sky: all,
                    horizon: all,
                    ground: all,
                    strength,
                    grazing: 0.0,
                },
                ..LIN
            };
            for post in [None, Some(&post)] {
                r.begin_frame(Color::BLACK);
                r.set_camera(&CAMERA);
                r.set_light(&sun());
                r.set_post(post);
                r.set_linear_light(Some(&linear));
                draw_objects(&mut r, &[obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], p)]);
                r.end_frame();
                let img = r.read_offscreen();
                let what = format!("{color} x {strength}, gpu {hw}, post {}", post.is_some());
                close(px(&r, &img, Vec3::ZERO), Color::WHITE, 2, &what);
            }
        }
    }
}

/// The console profiles have no such tier and ignore the call.
#[test]
fn console_profiles_ignore_it() {
    let _gpu = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert!(!r.caps().linear_light);
        setup(&mut r);
        let (_, s) = setups().remove(0);
        assert!(frame(&mut r, &s, false) == frame(&mut r, &s, true));
    }
}

/// A floor, and `extra` draws over it.
fn small(r: &mut PcRenderer, linear: &LinearLight, extra: &[Obj]) -> Vec<u8> {
    r.begin_frame(Color::rgb(0, 0, 0));
    r.set_camera(&CAMERA);
    r.set_light(&sun());
    r.set_shadows(Some(&SHADOWS));
    r.set_linear_light(Some(linear));
    draw_objects(r, extra);
    r.end_frame();
    r.read_offscreen()
}

fn px(r: &PcRenderer, img: &[u8], p: Vec3) -> [i32; 3] {
    px_from(&CAMERA, r.internal_size(), img, p)
}

/// The pixel that shows the world point `p` from `camera`.
fn px_from(camera: &Camera3, (w, h): (u32, u32), img: &[u8], p: Vec3) -> [i32; 3] {
    let v = camera.view().transform_point(p);
    let half = camera.fov_y * 0.5;
    // The renderer's own focal length: the core's sine and cosine.
    let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
    let x = (w as f32 * 0.5 + v.x * focal / v.z) as u32;
    let y = (h as f32 * 0.5 - v.y * focal / v.z) as u32;
    let i = ((y * w + x) * 4) as usize;
    [img[i] as i32, img[i + 1] as i32, img[i + 2] as i32]
}

const LIN: LinearLight = LinearLight {
    sun: Vec3::new(1.0, 1.0, 1.0),
    ambient: Ambient::Flat(Vec3::new(0.2, 0.2, 0.2)),
    ..LinearLight::DEFAULT
};

/// The caster over the floor at the origin's shadow, out of the view.
fn roof(params: ModelParams) -> Obj {
    // The sun's ray through the origin, 8 up.
    let d = sun().dir;
    let k = -8.0 / d.y;
    obj(BOX, [-d.x * k, 8.0, -d.z * k], 0.0, [3.0, 0.2, 3.0], params)
}

/// The shadow takes the sun from lit, opaque draws that receive, by its
/// strength; unlit, translucent and additive draws, and those told not to,
/// keep theirs. The caster is outside the view.
#[test]
fn the_shadow_touches_only_what_receives_the_sun() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let floor = |params| obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], params);
    let plain = ModelParams::DEFAULT;
    let at = Vec3::ZERO;
    let v = CAMERA
        .view()
        .transform_point(roof(CASTS).matrix.transform_point(at));
    assert!(v.z < 0.0, "the caster is in view");
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shaded = |linear: &LinearLight, receiver: ModelParams, caster: ModelParams| {
            let lit = small(&mut r, linear, &[floor(receiver)]);
            let dark = small(&mut r, linear, &[floor(receiver), roof(caster)]);
            (px(&r, &lit, at), px(&r, &dark, at))
        };
        let (lit, dark) = shaded(&LIN, plain, CASTS);
        // The ambient alone: 0.2 of the floor's light, encoded.
        let want = lit::display(lit::linear(FLOOR_COLOR) * 0.2);
        assert!((dark[0] - want.r as i32).abs() <= 1, "{dark:?} vs {want:?}");
        assert!(lit[0] > dark[0] + 60, "{lit:?} vs {dark:?}");
        // Half a shadow is half the sun, in linear light.
        let half = LinearLight {
            shadow_strength: 0.5,
            ..LIN
        };
        let (_, soft) = shaded(&half, plain, CASTS);
        let k = 0.2 + 0.5 * -sun().dir.normalized().y;
        let want = lit::display(lit::linear(FLOOR_COLOR) * k);
        assert!((soft[0] - want.r as i32).abs() <= 1, "{soft:?} vs {want:?}");
        for (what, receiver, caster) in [
            (
                "a draw told not to receive",
                ModelParams {
                    flags: DrawFlags::NO_SHADOW_RECEIVE,
                    ..plain
                },
                CASTS,
            ),
            (
                "an unlit draw",
                ModelParams {
                    shading: Shading::Unlit,
                    ..plain
                },
                CASTS,
            ),
            (
                "a translucent draw",
                ModelParams {
                    tint: Color::rgba(255, 255, 255, 128),
                    ..plain
                },
                CASTS,
            ),
            (
                "an additive draw",
                ModelParams {
                    blend: Blend::Add,
                    ..plain
                },
                CASTS,
            ),
            ("under a draw that doesn't cast", plain, plain),
        ] {
            let (lit, dark) = shaded(&LIN, receiver, caster);
            assert!(lit[0] > 20, "{what} drew nothing: {lit:?}");
            assert_eq!(lit, dark, "{what} was shadowed (gpu: {hw})");
        }
    }
}

/// Curved, blended and additive draws, whose normals the reference above
/// doesn't cover: both paths agree.
#[test]
fn both_paths_agree_on_curved_and_blended_draws() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let ball = ModelId(0x6504);
    let shape = trino_asset_pipeline::Primitive {
        shape: trino_asset_pipeline::Shape::Sphere { radius: 0.8 },
        color: [220, 200, 180, 255],
        segments: 24,
        ..Default::default()
    };
    r.upload_mesh(ball, shape.build().encode().unwrap());
    for (name, mut s) in setups() {
        s.gloss = 140;
        let at = |x, tint, blend| {
            let p = ModelParams {
                tint,
                blend,
                gloss: s.gloss,
                metal: s.metal,
                ..CASTS
            };
            obj(ball, [x, 1.0, -1.0], 0.3, [1.0; 3], p)
        };
        let balls = [
            at(-1.8, Color::WHITE, Blend::Alpha),
            at(0.0, Color::rgba(200, 255, 220, 140), Blend::Alpha),
            at(1.8, Color::rgba(120, 90, 60, 255), Blend::Add),
        ];
        let d = trino_platform_pc::tnl_oracle::compare(&mut r, |r| {
            r.begin_frame(Color::rgb(40, 60, 90));
            r.set_camera(&CAMERA);
            r.set_light(&s.light);
            r.set_shadows(Some(&SHADOWS));
            r.set_local_lights(&s.locals);
            r.set_wetness(s.wetness);
            r.set_linear_light(Some(&s.linear));
            draw_objects(r, &objects(&s));
            draw_objects(r, &balls);
            r.end_frame();
            r.read_offscreen()
        })
        .unwrap();
        println!("{name}: {d}");
        save(&r, &format!("{name}_curved"), &d.gpu);
        // All but the caster behind the camera.
        assert_eq!(d.gpu_draws, 7);
        assert!(d.mean < 0.1 && d.far_share < 0.0005, "{name}: {d}");
    }
}

/// `draw_model_instances` draws the separate draws' picture on both paths,
/// under a roof's shadow, receiving it or told not to.
#[test]
fn instances_match_separate_draws() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
    let shielded = ModelParams {
        flags: DrawFlags::NO_SHADOW_RECEIVE,
        ..CASTS
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut pictures = Vec::new();
        for params in [CASTS, shielded] {
            let boxes: Vec<Obj> = (0..5)
                .map(|i| {
                    let at = [i as f32 * 1.2 - 2.4, 0.0, 0.5 * i as f32 - 1.0];
                    obj(BOX, at, i as f32, [0.7; 3], params)
                })
                .collect();
            let few = [floor.clone(), roof(CASTS)];
            let mut all = few.to_vec();
            all.extend(boxes.iter().cloned());
            let one = small(&mut r, &LIN, &all);
            r.begin_frame(Color::rgb(0, 0, 0));
            r.set_camera(&CAMERA);
            r.set_light(&sun());
            r.set_shadows(Some(&SHADOWS));
            r.set_linear_light(Some(&LIN));
            draw_objects(&mut r, &few);
            let copies: Vec<Instance> = boxes.iter().map(|b| Instance::new(b.matrix)).collect();
            r.draw_model_instances(BOX, &copies, &params);
            r.end_frame();
            assert!(r.read_offscreen() == one, "GPU path {hw}");
            pictures.push(one);
        }
        assert!(
            pictures[0] != pictures[1],
            "GPU path {hw}: the shadow shows"
        );
    }
}

/// With the post stack the light past white reaches the tonemap: the same
/// scene under twice the sun is brighter where a clamp had made both white.
#[test]
fn light_past_white_reaches_the_tonemap() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let post = PostSettings {
        tonemap: Tonemap::Reinhard,
        ..PostSettings::DEFAULT
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for msaa in [false, true] {
            r.set_msaa(msaa);
            let mut at = |sun_k: f32, post: Option<&PostSettings>| {
                r.begin_frame(Color::rgb(0, 0, 0));
                r.set_camera(&CAMERA);
                r.set_light(&sun());
                r.set_post(post);
                r.set_linear_light(Some(&LinearLight {
                    sun: Vec3::ONE * sun_k,
                    ..LIN
                }));
                draw_objects(
                    &mut r,
                    &[obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT)],
                );
                r.end_frame();
                let img = r.read_offscreen();
                px(&r, &img, Vec3::ZERO)
            };
            assert_eq!((at(6.0, None)[0], at(12.0, None)[0]), (255, 255));
            let (a, b) = (at(6.0, Some(&post)), at(12.0, Some(&post)));
            assert!(a[0] < b[0] && b[0] < 255, "{a:?} {b:?}");
            // Exactly the core's: shade, then `post::tone`.
            let k = 0.2 + 6.0 * -sun().dir.normalized().y;
            let l = lit::linear(FLOOR_COLOR) * k;
            let want = trino_core::post::tonemap(Tonemap::Reinhard, [l.x, l.y, l.z]);
            let want = lit::display(Vec3::new(want[0], want[1], want[2]));
            assert!((a[0] - want.r as i32).abs() <= 2, "{a:?} vs {want:?}");
        }
    }
}

/// A render target's draws take the tier too, without the screen's shadow.
#[test]
fn a_render_target_is_lit_without_shadows() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let target = RenderTarget::new("targets/linear", 64, 64);
    let mut shot = |caster: bool| {
        r.begin_frame(Color::rgb(0, 0, 0));
        assert!(r.begin_target(&target, Color::rgb(0, 0, 0)));
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        r.set_shadows(Some(&SHADOWS));
        r.set_linear_light(Some(&LIN));
        let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
        draw_objects(&mut r, &[floor]);
        if caster {
            draw_objects(&mut r, &[roof(CASTS)]);
        }
        r.end_target();
        r.end_frame();
        r.read_target(&target).unwrap()
    };
    let (a, b) = (shot(false), shot(true));
    assert!(a.iter().any(|v| *v > 100 && *v < 255));
    assert!(a == b, "the target took a shadow");
}

/// The pixels two paths draw more than 2/255 apart, a line each: where, both
/// colors, and whether the pixel is on an outline (the black background
/// within a pixel of it, in either picture) or inside the surface.
fn far_apart((w, h): (u32, u32), gpu: &[u8], cpu: &[u8]) -> Vec<((u32, u32), String)> {
    let at = |x: u32, y: u32| ((y * w + x) * 4) as usize;
    let outline = |x: u32, y: u32| {
        (y.saturating_sub(1)..=(y + 1).min(h - 1)).any(|y| {
            (x.saturating_sub(1)..=(x + 1).min(w - 1))
                .any(|x| [gpu, cpu].iter().any(|p| p[at(x, y)..][..3] == [0, 0, 0]))
        })
    };
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (&gpu[at(x, y)..][..4], &cpu[at(x, y)..][..4]);
            if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 2) {
                let place = if outline(x, y) { "outline" } else { "inside" };
                let line = format!("({x}, {y}) of {w}x{h}, {place}: gpu {a:?}, cpu {b:?}");
                out.push(((x, y), line));
            }
        }
    }
    out
}

/// How far, in pixels, a pixel's center is from the nearest line between two
/// texels of the wall standing at z = 1 (`None` off the wall).
fn texel_line((w, h): (u32, u32), (x, y): (u32, u32)) -> Option<f32> {
    let front = (CAMERA.target - CAMERA.eye).normalized();
    let right = Vec3::new(0.0, 1.0, 0.0).cross(front).normalized();
    let up = front.cross(right);
    // The renderer's own focal length: the core's sine and cosine.
    let half = CAMERA.fov_y * 0.5;
    let tan = math3d::sin(half) / math3d::cos(half) / (h as f32 * 0.5);
    let texel = |x: f32, y: f32| {
        let (sx, sy) = (x - w as f32 * 0.5, h as f32 * 0.5 - y);
        let dir = front + right * (sx * tan) + up * (sy * tan);
        let p = CAMERA.eye + dir * ((1.0 - CAMERA.eye.z) / dir.z);
        // `wall_quads`: two repeats over 4 units, one over 2.
        [(p.x + 2.0) * 0.5, 1.0 - p.y * 0.5].map(|uv| uv * TEX as f32)
    };
    let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
    let (at, dx, dy) = (texel(cx, cy), texel(cx + 1.0, cy), texel(cx, cy + 1.0));
    let on = (0.0..=16.0).contains(&at[0]) && (0.0..=8.0).contains(&at[1]);
    let away = |i: usize| {
        let per_pixel = (dx[i] - at[i]).hypot(dy[i] - at[i]);
        (at[i] - at[i].round()).abs() / per_pixel
    };
    on.then(|| away(0).min(away(1)))
}

/// A mesh painted with surface-layer weights (ADR 0047 §7): the layers are
/// the lit color on both paths, and an emissive with a byte in each channel
/// arrives whole beside the layers' data.
#[test]
fn painted_layers_are_lit_on_both_paths() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let painted = ModelId(0x6505);
    r.upload_mesh(painted, quad_mesh(&wall_quads(), Color::rgb(200, 0, 0)));
    let layer = SurfaceLayer::new(BRICKS, 1.0, LayerBlend::Multiply);
    let layers = SurfaceLayers::painted().with(0, layer);
    let size = r.internal_size();
    let mut draw = |set: &SurfaceLayers, hw: bool| {
        r.set_hw_tnl(hw);
        let params = ModelParams {
            layers: r.surface_layers(set),
            texture: Some(BRICKS),
            emissive: Color::rgb(9, 40, 90),
            ..ModelParams::DEFAULT
        };
        let wall = obj(painted, [0.0, 0.0, 1.0], 0.0, [1.0; 3], params);
        small(&mut r, &LIN, &[wall])
    };
    let (gpu_px, cpu_px) = (draw(&layers, true), draw(&layers, false));
    let far = far_apart(size, &gpu_px, &cpu_px);
    // The bricks are point sampled. A pixel whose center is on the line
    // between two texels takes either one: the paths put it there through
    // different vertices, and the last bits decide. macOS on Apple silicon
    // reads the other texel at (255, 228) and (194, 257), under 1/1000 of a
    // pixel from a line; moving the wall 1/500 of a pixel in one path does
    // the same elsewhere. Past 1/256 of a pixel, the rasterizer's own step,
    // nothing may differ, on the outline or inside.
    let on_line = |at| texel_line(size, at).is_some_and(|d| d < 1.0 / 256.0);
    assert!(on_line((255, 228)) && on_line((194, 257)));
    let (ties, far): (Vec<_>, Vec<_>) = far.into_iter().partition(|(at, _)| on_line(*at));
    let lines = |v: &[(_, String)]| {
        v.iter()
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    println!("on a texel line: {}", lines(&ties));
    assert!(far.is_empty(), "the paths differ:\n{}", lines(&far));
    assert!(ties.len() <= 8, "too many ties:\n{}", lines(&ties));
    let all = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
    let (wall, excused) = all.fold((0, 0), |(n, e), at| {
        let on = texel_line(size, at).is_some();
        (n + on as u32, e + on_line(at) as u32)
    });
    println!("{excused} of the wall's {wall} pixels are on a line");
    assert!(excused * 500 < wall, "the lines excuse {excused} of {wall}");
    let unweighted = SurfaceLayers {
        vertex_weights: false,
        ..layers
    };
    assert!(draw(&unweighted, true) != gpu_px, "the weights show");
}

// --- lighting states ----------------------------------------------------------

/// A lighting state of its own for every `i`.
fn state(i: usize) -> LinearLight {
    let c = |m: usize, k: f32| 0.15 + (i % m) as f32 * k;
    LinearLight {
        sun: Vec3::new(c(7, 0.1), c(11, 0.06), c(13, 0.05)),
        ambient: Ambient::Flat(Vec3::new(0.05, 0.08, 0.12)),
        ..LinearLight::DEFAULT
    }
}

/// Small slabs on the ground, one lighting state each, drawn as every kind
/// of draw in turn. `at` moves them (and the camera that looks at them).
struct Slabs {
    camera: Camera3,
    at: Vec3,
    /// The states they take: `first..first + n`.
    first: usize,
    n: usize,
}

const SLAB: Vec3 = Vec3::new(0.12, 0.02, 0.14);

/// Fog and gloss: both read the camera the state carries.
fn slab_light() -> Light {
    Light {
        fog: Fog {
            color: Color::rgb(90, 140, 200),
            near: 4.0,
            far: 18.0,
        },
        ..sun()
    }
}

const SLAB_GLOSS: u8 = 60;

impl Slabs {
    fn seen_at(x: f32, first: usize, n: usize) -> Slabs {
        let at = Vec3::new(x, 0.0, 0.0);
        Slabs {
            camera: Camera3 {
                eye: CAMERA.eye + at,
                target: CAMERA.target + at,
                ..CAMERA
            },
            at,
            first,
            n,
        }
    }

    /// The center of slab `k`'s top: 26 to a row.
    fn top(&self, k: usize) -> Vec3 {
        let (x, z) = ((k % 26) as f32, (k / 26) as f32);
        self.at + Vec3::new(x * 0.17 - 2.1, SLAB.y, z * 0.24 - 1.2)
    }

    fn draw(&self, r: &mut PcRenderer, linear: bool) {
        r.set_camera(&self.camera);
        r.set_light(&slab_light());
        for k in 0..self.n {
            r.set_linear_light(linear.then_some(&state(self.first + k)));
            let p = self.top(k);
            let mut params = ModelParams {
                gloss: SLAB_GLOSS,
                ..ModelParams::DEFAULT
            };
            // Over the black background every kind shows the same color.
            match k % 4 {
                1 => params.tint = Color::rgba(255, 255, 255, 254),
                2 => params.blend = Blend::Add,
                _ => {}
            }
            let m = obj(BOX, [p.x, 0.0, p.z], 0.0, [SLAB.x, SLAB.y, SLAB.z], params).matrix;
            if k % 4 == 3 {
                r.draw_model_instances(BOX, &[Instance::new(m)], &params);
            } else {
                r.draw_model_matrix(BOX, &m, Material::VertexLit, &params);
            }
        }
    }

    /// Slab `k`'s top as the core lights it.
    fn want(&self, k: usize) -> Color {
        let (light, linear, pos) = (slab_light(), state(self.first + k), self.top(k));
        let surface = LinearSurface {
            pos,
            normal: Vec3::new(0.0, 1.0, 0.0),
            albedo: lit::linear(BOX_COLOR),
            emissive: Vec3::ZERO,
            gloss: SLAB_GLOSS as f32 / 255.0,
            metal: 0.0,
        };
        let scene = LinearScene {
            linear: &linear,
            sun_dir: light.dir,
            locals: &[],
            wetness: 0.0,
            eye: self.camera.eye,
        };
        let c = lit::shade_linear(&surface, &scene, 1.0);
        let z = self.camera.view().transform_point(pos).z;
        lit::display(lit::fog_linear(c, &light.fog, z))
    }

    #[track_caller]
    fn check(&self, size: (u32, u32), img: &[u8], range: std::ops::Range<usize>, what: &str) {
        for k in range {
            let got = px_from(&self.camera, size, img, self.top(k));
            let w = self.want(k);
            let off = [w.r, w.g, w.b]
                .iter()
                .zip(got)
                .map(|(a, b)| (*a as i32 - b).abs())
                .max();
            assert!(off <= Some(2), "{what}: slab {k} is {got:?}, not {w:?}");
        }
    }
}

/// The states a frame holds (`linear.rs`: 16 blocks of 20).
const MAX_STATES: usize = 320;

/// Every draw takes its own lighting state, whatever their number: within a
/// block, on its edge, in the next ones. Past the last block a draw takes
/// the base light, whole and counted, never another draw's state.
#[test]
fn every_draw_keeps_its_own_lighting_state() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let size = r.internal_size();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        // Many first: a later frame reuses the buffer that grew.
        for n in [8, 9, 20, 21, 45, MAX_STATES + 9, 21] {
            let slabs = Slabs::seen_at(0.0, 0, n);
            let mut shot = |linear| {
                r.begin_frame(Color::BLACK);
                slabs.draw(&mut r, linear);
                r.end_frame();
                (r.read_offscreen(), r.frame_times())
            };
            let (img, times) = shot(true);
            let held = n.min(MAX_STATES);
            let what = format!("{n} states, gpu {hw}");
            slabs.check(size, &img, 0..held, &what);
            assert_eq!(
                (times.linear_states, times.linear_refused),
                (held as u32, (n - held) as u32),
                "{what}"
            );
            if n > held {
                let (base, _) = shot(false);
                for k in held..n {
                    let at = |img| px_from(&slabs.camera, size, img, slabs.top(k));
                    assert_eq!(at(&img), at(&base), "{what}: slab {k} past the last state");
                }
            }
        }
    }
}

/// Split screen: two cameras in one picture, and two render targets shown
/// before a third view. Each view's draws keep its camera (the highlight
/// and the fog read it) and their own suns.
#[test]
fn split_views_keep_their_cameras_and_suns() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let size = r.internal_size();
    // The same place seen from two sides: the left half's slabs from one
    // camera, the right half's from another.
    let left = Slabs::seen_at(0.0, 0, 12);
    let mut right = Slabs::seen_at(50.0, 12, 12);
    right.at.x += 2.2;
    right.camera.eye.y += 1.5;
    let views = [Slabs::seen_at(0.0, 40, 11), Slabs::seen_at(-30.0, 60, 11)];
    let targets = [
        RenderTarget::new("targets/left", 320, 240),
        RenderTarget::new("targets/right", 320, 240),
    ];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        r.begin_frame(Color::BLACK);
        for (v, t) in views.iter().zip(&targets) {
            assert!(r.begin_target(t, Color::BLACK));
            v.draw(&mut r, true);
            r.end_target();
        }
        left.draw(&mut r, true);
        right.draw(&mut r, true);
        r.end_frame();
        assert_eq!(r.frame_times().linear_states, 46);
        for (v, t) in views.iter().zip(&targets) {
            let img = r.read_target(t).unwrap();
            v.check((320, 240), &img, 0..v.n, &format!("a target, gpu {hw}"));
        }
        let img = r.read_offscreen();
        left.check(size, &img, 0..left.n, &format!("left, gpu {hw}"));
        right.check(size, &img, 0..right.n, &format!("right, gpu {hw}"));
    }
}

// --- what the shadow and the texture do ---------------------------------------

/// The sun's highlight is the sun's: a mirror-like floor under a roof shows
/// the ambient alone where it dazzled.
#[test]
fn the_highlight_goes_with_the_sun_in_a_shadow() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    // Where the floor's origin mirrors the sun.
    let d = sun().dir.normalized();
    let camera = Camera3 {
        eye: Vec3::new(d.x, -d.y, d.z) * 6.0,
        target: Vec3::ZERO,
        ..CAMERA
    };
    let size = r.internal_size();
    let glossy = ModelParams {
        gloss: 160,
        tint: Color::rgb(60, 60, 60),
        ..ModelParams::DEFAULT
    };
    let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], glossy);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut at = |objects: &[Obj]| {
            r.begin_frame(Color::BLACK);
            r.set_camera(&camera);
            r.set_light(&sun());
            r.set_shadows(Some(&SHADOWS));
            r.set_linear_light(Some(&LIN));
            draw_objects(&mut r, objects);
            r.end_frame();
            px_from(&camera, size, &r.read_offscreen(), Vec3::ZERO)
        };
        let (lit, dark) = (
            at(std::slice::from_ref(&floor)),
            at(&[floor.clone(), roof(CASTS)]),
        );
        assert!(lit[0] > 200, "no highlight to lose: {lit:?} (gpu {hw})");
        let albedo = mul(lit::linear(FLOOR_COLOR), lit::linear(glossy.tint));
        let want = lit::display(albedo * 0.2);
        assert!(
            (dark[0] - want.r as i32).abs() <= 1,
            "the shadow shines: {dark:?} vs {want:?} (gpu {hw})"
        );
    }
}

/// A texture whose alpha is a mask is cut: its holes show what is behind,
/// drawn before or after it.
#[test]
fn a_masked_texture_is_cut() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    // Left half solid, right half a hole; the wall repeats it twice.
    let fence = SpriteId(0x6512);
    let mask: Vec<u8> = (0..TEX * TEX)
        .flat_map(|i| [255, 255, 255, if i % TEX < TEX / 2 { 255 } else { 0 }])
        .collect();
    r.upload_sprite(fence, TEX, TEX, &mask);
    let wall = |z, tint, texture| {
        let params = ModelParams {
            tint,
            texture,
            filter: TexFilter::Point,
            ..ModelParams::DEFAULT
        };
        obj(WALL, [0.0, 0.0, z], 0.0, [1.0; 3], params)
    };
    let front = wall(0.0, Color::rgb(255, 40, 40), Some(fence));
    let back = wall(0.4, Color::rgb(40, 255, 40), None);
    let (solid, hole) = (Vec3::new(-1.5, 1.0, 0.0), Vec3::new(-0.5, 1.0, 0.0));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for order in [[&front, &back], [&back, &front]] {
            let img = small(&mut r, &LIN, &order.map(|o| o.clone()));
            let (s, h) = (px(&r, &img, solid), px(&r, &img, hole));
            assert!(s[0] > s[1] + 60, "the mask's solid part: {s:?} (gpu {hw})");
            assert!(h[1] > h[0] + 60, "the mask's hole: {h:?} (gpu {hw})");
        }
    }
}

/// Scroll, clamp and decal (ADR 0066) under the linear tier: a scrolled wall
/// is the wall whose coordinates were moved, a clamped one holds its last
/// column, and a mark lying on the wall covers it whatever the order.
#[test]
fn a_scroll_a_clamp_and_a_decal_work_in_linear_light() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    const MOVED: ModelId = ModelId(0x6506);
    const PINNED: ModelId = ModelId(0x6507);
    let with_uv = |f: &dyn Fn(Vec2) -> Vec2| {
        let quads: Vec<Quad> = wall_quads()
            .into_iter()
            .map(|(p, uv)| (p, uv.map(f)))
            .collect();
        quad_mesh(&quads, Color::WHITE)
    };
    // Three texels along u, two along v.
    let (du, dv) = (3.0 / TEX as f32, 2.0 / TEX as f32);
    r.upload_mesh(MOVED, with_uv(&|uv| Vec2::new(uv.x + du, uv.y + dv)));
    // Every point of the last column.
    r.upload_mesh(
        PINNED,
        with_uv(&|uv| Vec2::new(1.0 - 0.5 / TEX as f32, uv.y)),
    );
    let base = ModelParams {
        texture: Some(BRICKS),
        filter: TexFilter::Point,
        ..ModelParams::DEFAULT
    };
    let wall = |model, params| obj(model, [0.0, 0.0, 0.0], 0.0, [1.0; 3], params);
    let mut draw = |hw: bool, extra: &[Obj]| {
        r.set_hw_tnl(hw);
        r.begin_frame(Color::rgb(0, 0, 0));
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        r.set_water(2.0, &[]);
        r.set_linear_light(Some(&LIN));
        draw_objects(&mut r, extra);
        r.end_frame();
        let img = r.read_offscreen();
        // The middle of each of the wall's 16 x 8 texels.
        let at = |i: usize| {
            let (x, y) = ((i % 16) as f32 + 0.5, (i / 16) as f32 + 0.5);
            Vec3::new(x / 4.0 - 2.0, y / 4.0, 0.0)
        };
        (0..128)
            .map(|i| px(&r, &img, at(i)))
            .collect::<Vec<[i32; 3]>>()
    };
    let close = |a: &[[i32; 3]], b: &[[i32; 3]]| {
        a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .all(|(a, b)| (a - b).abs() <= 1)
    };
    for hw in [true, false] {
        let still = draw(hw, &[wall(WALL, base)]);
        let scrolled = ModelParams {
            uv_scroll: UvScroll::new(du * 0.5, dv * 0.5),
            ..base
        };
        let moving = draw(hw, &[wall(WALL, scrolled)]);
        assert!(!close(&moving, &still), "nothing moved (gpu {hw})");
        let moved = draw(hw, &[wall(MOVED, base)]);
        assert!(close(&moving, &moved), "the scroll (gpu {hw})");

        let clamped = ModelParams {
            flags: DrawFlags::CLAMP,
            ..base
        };
        let clamped = draw(hw, &[wall(WALL, clamped)]);
        let pinned = draw(hw, &[wall(PINNED, base)]);
        for (i, got) in clamped.iter().enumerate() {
            let want = if i % 16 < 8 { still[i] } else { pinned[i] };
            assert!(close(&[*got], &[want]), "texel {i}: {got:?}, {want:?}");
        }

        let mark = wall(
            WALL,
            ModelParams {
                tint: Color::rgb(255, 30, 30),
                flags: DrawFlags::DECAL,
                ..ModelParams::DEFAULT
            },
        );
        let alone = draw(hw, std::slice::from_ref(&mark));
        for order in [
            [wall(WALL, base), mark.clone()],
            [mark.clone(), wall(WALL, base)],
        ] {
            assert!(close(&draw(hw, &order), &alone), "the mark (gpu {hw})");
        }
    }
}

/// The map's size changes while the game runs: each frame reads its own
/// map, not the one an earlier size left bound.
#[test]
fn a_new_map_size_binds_the_new_map() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    setup(&mut kept);
    setup(&mut fresh);
    let shot = |r: &mut PcRenderer, map_size: u16, x: f32| {
        r.begin_frame(Color::BLACK);
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        r.set_shadows(Some(&ShadowSettings {
            map_size,
            ..SHADOWS
        }));
        r.set_linear_light(Some(&LIN));
        let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
        let mut roof = roof(CASTS);
        roof.matrix.m[0][3] += x;
        draw_objects(r, &[floor, roof]);
        r.end_frame();
        r.read_offscreen()
    };
    // The roof moves with every size, so a stale map shows a stale shadow.
    let mut last = Vec::new();
    for (map_size, x) in [(1024, -1.5), (512, 0.0), (2048, 1.5), (512, -0.8)] {
        let img = shot(&mut kept, map_size, x);
        assert!(img != last, "the roof moved");
        // `fresh` only ever sees one size: a renderer that never changed.
        let mut one = |size| shot(&mut fresh, size, x);
        if map_size == 512 {
            assert!(img == one(512), "a {map_size} map at {x} reads another map");
        }
        // The floor under the roof, whatever the size.
        let in_shadow = px(&kept, &img, Vec3::new(x, 0.0, 0.0));
        let want = lit::display(lit::linear(FLOOR_COLOR) * 0.2);
        assert!(
            (in_shadow[0] - want.r as i32).abs() <= 1,
            "{map_size}: {in_shadow:?} vs {want:?}"
        );
        last = img;
    }
}

/// A texture multiplies the emissive, as the base light's does: a black
/// one hides it, and the detail layer weighs it too.
#[test]
fn the_emissive_shows_through_the_texture() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let (black, half) = (SpriteId(0x6513), SpriteId(0x6514));
    r.upload_sprite(black, 4, 4, &[0, 0, 0, 255].repeat(16));
    r.upload_sprite(half, 4, 4, &[188, 188, 188, 255].repeat(16));
    let dark = LinearLight {
        sun: Vec3::ZERO,
        ..LinearLight::DEFAULT
    };
    let glow = Color::rgb(200, 100, 50);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut at = |texture, detail| {
            let params = ModelParams {
                texture: Some(texture),
                detail: Some(detail).map(|d| DetailTexture::new(d, 0)),
                emissive: glow,
                ..ModelParams::DEFAULT
            };
            let wall = obj(WALL, [0.0; 3], 0.0, [1.0; 3], params);
            let img = small(&mut r, &dark, &[wall]);
            px(&r, &img, Vec3::new(0.3, 1.0, 0.0))
        };
        assert_eq!(at(black, half), [0, 0, 0], "gpu {hw}");
        let k = lit::linear(Color::rgb(188, 188, 188));
        let want = lit::display(mul(lit::linear(glow), mul(k, k)));
        let got = at(half, half);
        assert!(
            (got[0] - want.r as i32).abs() <= 1 && (got[2] - want.b as i32).abs() <= 1,
            "{got:?} vs {want:?} (gpu {hw})"
        );
    }
}

// --- bad input, mixed frames, the debug view -----------------------------------

/// A mesh whose normals are zero shows the ambient's average, not black.
#[test]
fn a_mesh_without_normals_takes_the_mean_ambient() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let gray = Color::rgb(180, 170, 150);
    let quad = [(-1.0, 0.0), (-1.0, 2.0), (1.0, 2.0), (1.0, 0.0)]
        .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), Vec3::ZERO, gray));
    let linear = LinearLight {
        sun: Vec3::ONE * 2.0,
        ambient: Ambient::Trilight {
            sky: Vec3::new(0.2, 0.4, 0.9),
            equator: Vec3::new(0.3, 0.2, 0.2),
            ground: Vec3::new(0.5, 0.1, 0.0),
        },
        diffuse: 0.9,
        ..LinearLight::DEFAULT
    };
    let want = lit::display(mul(lit::linear(gray), linear.ambient.mean()) * 0.9);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        r.begin_frame(Color::BLACK);
        r.set_camera(&CAMERA);
        r.set_light(&sun());
        r.set_local_lights(&[LocalLight::point(
            Vec3::new(0.0, 1.0, -1.0),
            Color::WHITE,
            4.0,
        )]);
        r.set_linear_light(Some(&linear));
        r.draw_mesh(
            &DynamicMesh::new(&quad, &[0, 1, 2, 0, 2, 3]),
            &Mat34::IDENTITY,
            &ModelParams {
                gloss: 200,
                ..ModelParams::DEFAULT
            },
        );
        r.end_frame();
        let got = px(&r, &r.read_offscreen(), Vec3::new(0.2, 1.0, 0.0));
        let near = |a: i32, b: u8| (a - b as i32).abs() <= 1;
        assert!(
            near(got[0], want.r) && near(got[1], want.g) && near(got[2], want.b),
            "{got:?} vs {want:?} (gpu {hw})"
        );
    }
}

/// A lamp of negative or `NaN` intensity is a lamp that is off, as in the
/// core, and a `NaN` sun is no sun.
#[test]
fn bad_numbers_leave_the_rest_of_the_light() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let (_, good) = setups().remove(1);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |sun: Vec3, k: f32| {
            let mut s = Setup {
                linear: LinearLight { sun, ..good.linear },
                locals: good.locals.clone(),
                ..good
            };
            s.locals[1] = s.locals[1].with_intensity(k);
            frame(&mut r, &s, true)
        };
        let sun = good.linear.sun;
        let off = shot(sun, 0.0);
        for bad in [-4.0, f32::NAN] {
            assert!(shot(sun, bad) == off, "a lamp of {bad} (gpu {hw})");
        }
        let no_sun = shot(Vec3::ZERO, 0.0);
        assert!(shot(Vec3::ONE * f32::NAN, 0.0) == no_sun, "gpu {hw}");
        assert!(no_sun != off);
    }
}

/// The linear light is the frame's: a draw lit by the base light beside it
/// has no mapped shadow, and the renderer counts such draws.
#[test]
fn a_mixed_frame_is_counted() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut mixed = |before: bool, linear: bool| {
            r.begin_frame(Color::BLACK);
            r.set_camera(&CAMERA);
            r.set_light(&sun());
            r.set_shadows(Some(&SHADOWS));
            r.set_linear_light((linear && !before).then_some(&LIN));
            draw_objects(&mut r, std::slice::from_ref(&floor));
            r.set_linear_light(linear.then_some(&LIN));
            draw_objects(&mut r, &[roof(CASTS), objects(&setups()[0].1).remove(2)]);
            r.end_frame();
            r.frame_times().linear_mixed
        };
        assert_eq!(mixed(true, true), 1, "gpu {hw}");
        assert_eq!(mixed(false, true), 0, "gpu {hw}");
        assert_eq!(mixed(true, false), 0, "gpu {hw}");
    }
}

/// The shadow's debug view paints where the sun doesn't reach, on what
/// receives; off takes the shadow away.
#[test]
fn the_shadow_views_work_in_linear_light() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let shielded = ModelParams {
        flags: DrawFlags::NO_SHADOW_RECEIVE,
        ..ModelParams::DEFAULT
    };
    let soft = LinearLight {
        shadow_strength: 0.3,
        ..LIN
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut at = |view, params, p| {
            r.set_shadow_view(view);
            let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], params);
            let img = small(&mut r, &soft, &[floor, roof(CASTS)]);
            px(&r, &img, p)
        };
        let plain = ModelParams::DEFAULT;
        let (shade, open) = (Vec3::ZERO, Vec3::new(-3.0, 0.0, 1.0));
        let debug = at(ShadowView::Debug, plain, shade);
        // The debug color at 230/255 over the shadowed floor.
        assert!(
            debug[0] > 225 && debug[1] < 20 && debug[2] > 170,
            "{debug:?} (gpu {hw})"
        );
        let game = at(ShadowView::Game, plain, shade);
        let off = at(ShadowView::Off, plain, shade);
        assert!(off[1] > game[1] + 5, "{off:?} vs {game:?}");
        assert_eq!(
            at(ShadowView::Debug, plain, open),
            at(ShadowView::Game, plain, open)
        );
        assert_eq!(at(ShadowView::Debug, shielded, shade), off);
    }
}

/// The tier's cost at 1080p: the same frame, map and lamps, without and
/// with it, in five alternating pairs. Run it in release:
/// `cargo test --release -p trino-platform-pc --test linear_light -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn linear_light_cost_at_1080p() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // `TRINO_BENCH_SCALE=4` draws 4x the lines and columns: on a fast GPU
    // a 1080p frame is shorter than its clocks take to settle, and the
    // cost per pixel only shows on more pixels.
    let scale: u32 = std::env::var("TRINO_BENCH_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    r.set_internal_size(1920 * scale, 1080 * scale);
    setup(&mut r);
    println!("adapter: {}, {:?}", r.adapter_info(), r.internal_size());
    let mut crowd = objects(&setups()[0].1);
    for i in 0..400 {
        let at = [
            (i % 20) as f32 * 0.6 - 6.0,
            0.0,
            (i / 20) as f32 * 0.6 - 5.0,
        ];
        crowd.push(obj(BOX, at, i as f32, [0.3; 3], CASTS));
    }
    let lamps = setups().pop().unwrap().1.locals;
    for (scene, draws) in [
        ("few draws", objects(&setups()[0].1)),
        ("400 more boxes", crowd),
    ] {
        for (lights, locals) in [("sun", &[][..]), ("sun and lamps", &lamps[..])] {
            for hw in [true, false] {
                r.set_hw_tnl(hw);
                let mut block = |linear: Option<&LinearLight>| {
                    let frames = 120;
                    let mut ms: Vec<f64> = (0..frames)
                        .map(|_| {
                            let t = std::time::Instant::now();
                            r.begin_frame(Color::rgb(40, 60, 90));
                            r.set_camera(&CAMERA);
                            r.set_light(&sun());
                            r.set_shadows(Some(&SHADOWS));
                            r.set_local_lights(locals);
                            r.set_linear_light(linear);
                            draw_objects(&mut r, &draws);
                            r.end_frame();
                            r.wait_gpu();
                            t.elapsed().as_secs_f64() * 1000.0
                        })
                        .collect();
                    ms.sort_by(f64::total_cmp);
                    ms[frames / 2]
                };
                block(None);
                block(Some(&LIN));
                let pairs: Vec<(f64, f64)> =
                    (0..5).map(|_| (block(None), block(Some(&LIN)))).collect();
                let median = |f: &dyn Fn(&(f64, f64)) -> f64| {
                    let mut v: Vec<f64> = pairs.iter().map(f).collect();
                    v.sort_by(f64::total_cmp);
                    (v[0], v[2], v[4])
                };
                let (off, on) = (median(&|p| p.0).1, median(&|p| p.1).1);
                let (lo, mid, hi) = median(&|p| p.1 - p.0);
                println!(
                    "| {scene} | {lights} | {} T&L | {off:.3} | {on:.3} | {mid:+.3} ({lo:+.3}..{hi:+.3}) |",
                    if hw { "GPU" } else { "CPU" }
                );
            }
        }
    }
}

/// What the reflection costs per 1080p frame (ADR 0069): a floor filling the
/// picture, without and with it, in alternating pairs. In release:
/// `TRINO_BENCH_SCALE=4 cargo test --release -p trino-platform-pc --test linear_light reflection_cost -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn reflection_cost_at_1080p() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // As in `linear_light_cost_at_1080p`: more pixels on a fast GPU.
    let scale: u32 = std::env::var("TRINO_BENCH_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    r.set_internal_size(1920 * scale, 1080 * scale);
    setup(&mut r);
    println!("adapter: {}, {:?}", r.adapter_info(), r.internal_size());
    let on = LinearLight {
        reflection: Reflection {
            sky: Vec3::new(0.3, 0.5, 1.0),
            horizon: Vec3::ONE,
            ground: Vec3::ONE * 0.1,
            strength: 1.0,
            grazing: 0.0,
        },
        ..LIN
    };
    // Straight down on the floor: every pixel is shaded once.
    let camera = Camera3 {
        eye: Vec3::new(0.0, 2.0, -0.01),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let floor = obj(
        FLOOR,
        [0.0; 3],
        0.0,
        [1.0; 3],
        ModelParams {
            gloss: 128,
            metal: 128,
            ..ModelParams::DEFAULT
        },
    );
    let mut block = |linear: &LinearLight| {
        let mut ms: Vec<f64> = (0..60)
            .map(|_| {
                let t = std::time::Instant::now();
                r.begin_frame(Color::BLACK);
                r.set_camera(&camera);
                r.set_light(&sun());
                r.set_linear_light(Some(linear));
                draw_objects(&mut r, std::slice::from_ref(&floor));
                r.end_frame();
                r.wait_gpu();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 4]
    };
    let grazing = LinearLight {
        reflection: Reflection {
            grazing: 1.0,
            ..on.reflection
        },
        ..on
    };
    let measured = LinearLight {
        metal_shine: 1.0,
        ..grazing
    };
    let per_1080p = |ms: f64| ms / (scale * scale) as f64;
    for (name, linear) in [
        ("the reflection", on),
        ("with grazing", grazing),
        ("with grazing and metal shine", measured),
    ] {
        block(&LIN);
        block(&linear);
        let mut pairs: Vec<(f64, f64)> = (0..15).map(|_| (block(&LIN), block(&linear))).collect();
        pairs.sort_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)));
        let (off, with) = pairs[pairs.len() / 2];
        let d = |i: usize| per_1080p(pairs[i].1 - pairs[i].0);
        println!(
            "{name}: a frame of {scale}x{scale} 1080p: {off:.3} -> {with:.3} ms; per 1080p frame \
             {:+.4} ms (quartiles {:+.4}..{:+.4})",
            d(7),
            d(3),
            d(11)
        );
    }
}

/// A sky bright in a thin band at the horizon: a tenth of the height above
/// it, a twenty-fifth below (issue #299).
fn band(y: f32) -> Vec3 {
    let (far, thin) = if y > 0.0 {
        (Vec3::new(0.10, 0.18, 0.40), 0.10)
    } else {
        (Vec3::new(0.06, 0.05, 0.04), 0.04)
    };
    far + (Vec3::new(1.0, 0.85, 0.65) - far) * (-y.abs() / thin).exp()
}

/// `band` around height `y` as the GGX lobe of `gloss` gathers it, the
/// normal and the eye along it: summed here, apart from the engine's bake.
fn band_around(y: f32, gloss: f32) -> Vec3 {
    let a2 = (1.0 - gloss).powi(4);
    let across = (1.0 - y * y).max(0.0).sqrt();
    let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
    for i in 0..96 {
        let u = (i as f32 + 0.5) / 96.0;
        let c = ((1.0 - u) / (1.0 + (a2 - 1.0) * u)).sqrt();
        let nl = 2.0 * c * c - 1.0;
        for j in 0..40 {
            let p = std::f32::consts::PI * (j as f32 + 0.5) / 40.0;
            let h = (1.0 - c * c).sqrt() * p.cos() * across + c * y;
            sum += band((2.0 * c * h - y).clamp(-1.0, 1.0)) * nl.max(0.0);
            weight += nl.max(0.0);
        }
    }
    sum * (1.0 / weight)
}

/// A ball of radius 1 with exact normals.
fn fine_ball() -> (Vec<DynVertex>, Vec<u16>) {
    let (rings, turns) = (120u16, 160u16);
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    for i in 0..=rings {
        let a = std::f32::consts::PI * i as f32 / rings as f32;
        for j in 0..=turns {
            let b = std::f32::consts::TAU * j as f32 / turns as f32;
            let n = Vec3::new(a.sin() * b.cos(), a.cos(), a.sin() * b.sin());
            verts.push(DynVertex::new(n, n, Color::WHITE));
            if i < rings && j < turns {
                let at = i * (turns + 1) + j;
                let below = at + turns + 1;
                idx.extend([at, at + 1, below, at + 1, below + 1, below]);
            }
        }
    }
    (verts, idx)
}

/// Issue #299's acceptance: a white metal sphere in the shade under a banded
/// sky, at five glosses, pixel by pixel on both paths, against the GGX
/// integral of the sky times the rim's law: 2/255 on average and 6 at the
/// worst. The three colors nearest to the sky are printed beside it. Without
/// the law the table is read where the core says, which is not there.
#[test]
fn metal_spheres_show_a_banded_sky() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let table = SkyTable::bake(&band);
    let (verts, idx) = fine_ball();
    let ball = DynamicMesh::new(&verts, &idx);
    // (Least squares over even heights, as in `crates/core/tests/sky_table.rs`.)
    let three = Reflection {
        sky: Vec3::new(0.0251, 0.1456, 0.4533),
        horizon: Vec3::new(0.3037, 0.2891, 0.3084),
        ground: Vec3::new(-0.0573, -0.0657, -0.0913),
        strength: 1.0,
        grazing: 1.0,
    };
    for gloss in [51u8, 102, 153, 204, 242] {
        let g = gloss as f32 / 255.0;
        let blurred: Vec<Vec3> = (0..=400)
            .map(|i| band_around(i as f32 / 200.0 - 1.0, g))
            .collect();
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut shown = [(0.0f32, 0u32, 0u32); 3];
            for (shot, shown) in shown.iter_mut().enumerate() {
                let (tabled, law) = (shot > 0, shot < 2);
                let plain = Reflection {
                    grazing: 0.0,
                    ..three
                };
                r.begin_frame(Color::BLACK);
                r.set_camera(&FAR);
                r.set_light(&sun());
                let id = r.push_sky(&table);
                r.set_linear_light(Some(&LinearLight {
                    sun: Vec3::ZERO,
                    reflection: if law { three } else { plain },
                    sky_table: if tabled { id } else { SkyId::NONE },
                    ..LinearLight::DEFAULT
                }));
                r.draw_mesh(
                    &ball,
                    &Mat34::IDENTITY,
                    &ModelParams {
                        gloss,
                        metal: 255,
                        ..ModelParams::DEFAULT
                    },
                );
                r.end_frame();
                let img = r.read_offscreen();
                if tabled && law {
                    save_ball(
                        &r,
                        &format!("sky_table_{gloss}_{}", if hw { "gpu" } else { "cpu" }),
                    );
                }
                let (w, h) = r.internal_size();
                // The renderer's own focal length (`px_from`).
                let half = FAR.fov_y * 0.5;
                let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
                for (i, p) in img.as_chunks::<4>().0.iter().enumerate() {
                    let i = i as u32;
                    // The ray through the pixel's middle, against the ball.
                    let d = Vec3::new(
                        ((i % w) as f32 + 0.5 - w as f32 * 0.5) / focal,
                        (h as f32 * 0.5 - (i / w) as f32 - 0.5) / focal,
                        1.0,
                    )
                    .normalized();
                    let along = -FAR.eye.dot(d);
                    let nearest = FAR.eye + d * along;
                    let q = nearest.dot(nearest);
                    if q > 0.98 {
                        continue;
                    }
                    let n = FAR.eye + d * (along - (1.0 - q).sqrt());
                    let nv = -n.dot(d);
                    let x = (2.0 * nv * n.y + d.y + 1.0).clamp(0.0, 2.0) * 200.0;
                    let k = (x as usize).min(399);
                    let light = blurred[k] + (blurred[k + 1] - blurred[k]) * (x - k as f32);
                    let want = lit::display(if law {
                        light * (1.0 / (1.0 + (1.0 - g).powi(4)))
                    } else {
                        plain.mirrored_by(Some(&table), n, d * -1.0, g, Vec3::ONE, 1.0)
                    });
                    for (a, b) in p.iter().zip([want.r, want.g, want.b]) {
                        let off = a.abs_diff(b) as u32;
                        shown.0 += off as f32;
                        shown.1 += 1;
                        shown.2 = shown.2.max(off);
                    }
                }
            }
            let [(was, n, before), (is, _, worst), (core, _, far)] = shown;
            let core = core / n as f32;
            assert!(
                core < 0.6 && far <= 3,
                "gloss {gloss}: {core}/{far} from the core"
            );
            let (was, is) = (was / n as f32, is / n as f32);
            println!("gloss {gloss}, GPU {hw}: {was:.2}/{before} -> {is:.2}/{worst} over {n}");
            assert!(n > 100_000, "the ball is small: {n}");
            assert!(is <= 2.0 && worst <= 6, "gloss {gloss}, GPU {hw}");
            assert!(was > 4.0, "gloss {gloss}: three colors do as well");
        }
    }
}

/// A frame's draws each mirror their own sky: eight tables, a ninth refused
/// (the three colors then), an id kept from another frame refused too, one
/// light without a table among them, and a table rewritten in the next
/// frame. On both paths, straight, under the post stack and blended linear.
#[test]
fn every_draw_mirrors_its_own_table() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let green = Reflection {
        sky: Vec3::new(0.0, 0.5, 0.0),
        horizon: Vec3::new(0.0, 0.5, 0.0),
        ground: Vec3::new(0.0, 0.5, 0.0),
        strength: 1.0,
        grazing: 0.0,
    };
    // Rows that differ, so a wrong one shows: the polished holds the color.
    let sky = |k: f32| {
        let mut t = SkyTable::bake(&|_| Vec3::ZERO);
        t.cells[0] = [Vec3::new(k, 0.0, 1.0 - k); SkyTable::HEIGHTS];
        t
    };
    let mirror = ModelParams {
        gloss: 255,
        metal: 255,
        shadow: ShadowCast::None,
        ..ModelParams::DEFAULT
    };
    let mut stale = SkyId::NONE;
    for round in 0..2 {
        for (hw, post, blend) in [
            (true, false, false),
            (false, false, false),
            (true, true, false),
            (false, true, false),
            (true, false, true),
            (false, true, true),
        ] {
            r.set_hw_tnl(hw);
            r.begin_frame(Color::BLACK);
            r.set_camera(&CAMERA);
            r.set_light(&sun());
            if post {
                r.set_post(Some(&PostSettings {
                    tonemap: Tonemap::None,
                    ..PostSettings::DEFAULT
                }));
            }
            r.set_linear_blend(Some(&lit::LinearBlend {
                scene: blend,
                ..Default::default()
            }));
            let draw = |r: &mut PcRenderer, i: usize, id: SkyId| {
                let light = LinearLight {
                    sun: Vec3::ZERO,
                    reflection: green,
                    sky_table: id,
                    ..LinearLight::DEFAULT
                };
                r.set_linear_light(Some(&light));
                let at = [(i % 6) as f32 * 0.7 - 1.75, 0.0, (i / 6) as f32];
                // (White where the color of the box counts.)
                let p = ModelParams {
                    tint: Color::WHITE,
                    ..mirror
                };
                draw_objects(r, &[obj(BOX, at, 0.0, [0.5, 0.2, 0.5], p)]);
                Vec3::new(at[0], 0.2, at[2])
            };
            let mut want = Vec::new();
            for i in 0..8 {
                let k = 0.1 + 0.1 * i as f32 + 0.05 * round as f32;
                let id = r.push_sky(&sky(k));
                assert_eq!(id.slot(), Some(i));
                want.push((draw(&mut r, i, id), Vec3::new(k, 0.0, 1.0 - k)));
            }
            let ninth = r.push_sky(&sky(0.99));
            assert_eq!(ninth, SkyId::NONE);
            want.push((draw(&mut r, 8, ninth), green.sky));
            want.push((draw(&mut r, 9, stale), green.sky));
            want.push((draw(&mut r, 10, SkyId::NONE), green.sky));
            // The first again: equal tables are one.
            let first = r.push_sky(&sky(0.1 + 0.05 * round as f32));
            assert_eq!(first.slot(), Some(0));
            stale = first;
            r.end_frame();
            let img = r.read_offscreen();
            let box_light = lit::linear(BOX_COLOR).x;
            for (i, (at, c)) in want.into_iter().enumerate() {
                let what = format!("{i}, round {round}, GPU {hw}, post {post}, linear {blend}");
                close(px(&r, &img, at), lit::display(c * box_light), 3, &what);
            }
        }
    }
}

/// Asked for, a translucent, additive or multiplying draw loses the sun the
/// shadow takes, as the core works out; not asked, told not to receive, or in
/// the next frame, it keeps it. It is never written to the map, and what is
/// opaque looks the same either way.
#[test]
fn a_translucent_draw_receives_the_shadow_it_asks_for() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let floor = |params| obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], params);
    let glass = ModelParams {
        tint: Color::rgba(255, 255, 255, 128),
        ..ModelParams::DEFAULT
    };
    let blend = |blend| ModelParams { blend, ..glass };
    let at = Vec3::ZERO;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |on: bool, params: ModelParams, caster: bool, post: bool| {
            r.begin_frame(Color::rgb(90, 90, 90));
            r.set_camera(&CAMERA);
            r.set_light(&sun());
            r.set_shadows(Some(&SHADOWS));
            r.set_linear_light(Some(&LIN));
            if post {
                r.set_post(Some(&PostSettings::DEFAULT));
            }
            // Off without a word: a frame before it had asked.
            if on {
                r.set_translucent_shadows(true);
            }
            draw_objects(&mut r, &[floor(params)]);
            if caster {
                draw_objects(&mut r, &[roof(CASTS)]);
            }
            r.end_frame();
            let img = r.read_offscreen();
            (px(&r, &img, at), img)
        };
        let light = lit::linear(FLOOR_COLOR);
        let sunny = 0.2 - sun().dir.normalized().y;
        for post in [false, true] {
            for (mix, params) in [
                (Blend::Alpha, glass),
                (Blend::Add, blend(Blend::Add)),
                (Blend::Multiply, blend(Blend::Multiply)),
            ] {
                let want = |k: f32| {
                    let c = lit::display(light * k);
                    let a = 128.0 / 255.0;
                    let f = |c: u8| match mix {
                        Blend::Alpha => c as f32 * a + 90.0 * (1.0 - a),
                        Blend::Add => (90.0 + c as f32 * a).min(255.0),
                        Blend::Multiply => 90.0 * (c as f32 / 255.0 * a + 1.0 - a),
                    };
                    Color::rgb(f(c.r) as u8, f(c.g) as u8, f(c.b) as u8)
                };
                let what = format!("{mix:?}, GPU {hw}, post {post}");
                close(shot(true, params, true, post).0, want(0.2), 2, &what);
                close(shot(false, params, true, post).0, want(sunny), 2, &what);
                close(shot(true, params, false, post).0, want(sunny), 2, &what);
                let never = ModelParams {
                    flags: DrawFlags::NO_SHADOW_RECEIVE,
                    ..params
                };
                close(shot(true, never, true, post).0, want(sunny), 2, &what);
            }
        }
        let mut opaque = |on| shot(on, ModelParams::DEFAULT, true, false).1;
        assert!(
            opaque(true) == opaque(false),
            "GPU {hw}: opaque draws moved"
        );
        // Its own shadow is not cast: a translucent roof leaves the floor lit.
        let roofed = |on: bool, r: &mut PcRenderer| {
            r.begin_frame(Color::BLACK);
            r.set_camera(&CAMERA);
            r.set_light(&sun());
            r.set_shadows(Some(&SHADOWS));
            r.set_linear_light(Some(&LIN));
            r.set_translucent_shadows(on);
            let see_through = ModelParams {
                tint: glass.tint,
                ..CASTS
            };
            draw_objects(r, &[floor(ModelParams::DEFAULT), roof(see_through)]);
            r.end_frame();
            r.read_offscreen()
        };
        assert!(
            roofed(true, &mut r) == roofed(false, &mut r),
            "GPU {hw}: it casts"
        );
    }
}

/// The same under a marked lamp, no sun: asked for, a translucent draw loses
/// the lamp a wall hides; not asked, told not to, or with no mark, it keeps
/// it.
#[test]
fn a_translucent_draw_receives_a_marked_lamps_shadow() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let lamp = LocalLight::point(Vec3::new(1.5, 3.0, -0.6), Color::rgb(255, 230, 200), 8.0);
    let linear = LinearLight {
        sun: Vec3::ZERO,
        ..LIN
    };
    // Between the lamp and the origin.
    let blocker = obj(BOX, [0.9, 1.75, -0.36], 0.0, [0.4, 0.1, 0.4], CASTS);
    let glass = ModelParams {
        tint: Color::rgba(255, 255, 255, 128),
        ..ModelParams::DEFAULT
    };
    let (hidden, open) = (Vec3::ZERO, Vec3::new(-1.2, 0.0, -0.8));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for blend in [Blend::Alpha, Blend::Add, Blend::Multiply] {
            let mut shot = |on: bool, marked: bool, flags: DrawFlags| {
                r.begin_frame(Color::rgb(90, 90, 90));
                r.set_camera(&CAMERA);
                r.set_light(&sun());
                r.set_local_lights(&[lamp]);
                if marked {
                    r.set_light_shadows(&[LightShadow::of(&lamp)]);
                }
                r.set_linear_light(Some(&linear));
                r.set_translucent_shadows(on);
                let params = ModelParams {
                    blend,
                    flags,
                    ..glass
                };
                draw_objects(&mut r, &[obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], params)]);
                draw_objects(&mut r, std::slice::from_ref(&blocker));
                r.end_frame();
                let img = r.read_offscreen();
                [hidden, open].map(|at| px(&r, &img, at))
            };
            let want = |at: Vec3, seen: f32| {
                let scene = LinearScene {
                    linear: &linear,
                    sun_dir: sun().dir,
                    locals: &[lamp],
                    wetness: 0.0,
                    eye: CAMERA.eye,
                };
                let s = facing_up(at, FLOOR_COLOR, &ModelParams::DEFAULT);
                let c = lit::display(lit::shade_linear_lamps(&s, &scene, 1.0, &|_| seen));
                let a = 128.0 / 255.0;
                let f = |c: u8| match blend {
                    Blend::Alpha => c as f32 * a + 90.0 * (1.0 - a),
                    Blend::Add => (90.0 + c as f32 * a).min(255.0),
                    Blend::Multiply => 90.0 * (c as f32 / 255.0 * a + 1.0 - a),
                };
                Color::rgb(f(c.r) as u8, f(c.g) as u8, f(c.b) as u8)
            };
            for (on, marked, flags, seen) in [
                (true, true, DrawFlags::NONE, 0.0),
                (false, true, DrawFlags::NONE, 1.0),
                (true, true, DrawFlags::NO_SHADOW_RECEIVE, 1.0),
                (true, false, DrawFlags::NONE, 1.0),
            ] {
                let what = format!("{blend:?}, GPU {hw}, on {on}, marked {marked}, {flags:?}");
                let [a, b] = shot(on, marked, flags);
                close(a, want(hidden, seen), 3, &what);
                close(b, want(open, 1.0), 3, &format!("{what}, in the open"));
            }
        }
    }
}

/// Copies of one call that blend take the shadows separate draws take, the
/// sun's and a marked lamp's, asked for or not.
#[test]
fn translucent_instances_receive_as_separate_draws() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let lamp = LocalLight::point(Vec3::new(1.5, 3.0, -0.6), Color::rgb(255, 230, 200), 8.0);
    let lamps_only = LinearLight {
        sun: Vec3::ZERO,
        ..LIN
    };
    // Under the roof's shadow and out of it, under the lamp's and out of it.
    let panes: Vec<Obj> = [-1.6, -0.5, 0.6, 1.7]
        .map(|x| {
            obj(
                BOX,
                [x, 0.0, 0.0],
                0.0,
                [0.8, 0.05, 0.8],
                ModelParams::DEFAULT,
            )
        })
        .to_vec();
    let sun_case = (LIN, roof(CASTS), false);
    let blocker = obj(BOX, [0.9, 1.75, -0.36], 0.0, [0.4, 0.1, 0.4], CASTS);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (linear, caster, lamp_lit) in [sun_case.clone(), (lamps_only, blocker.clone(), true)] {
            for blend in [Blend::Alpha, Blend::Add, Blend::Multiply] {
                let params = ModelParams {
                    tint: Color::rgba(255, 255, 255, 128),
                    blend,
                    ..ModelParams::DEFAULT
                };
                let mut shot = |on: bool, copies: bool| {
                    r.begin_frame(Color::rgb(90, 90, 90));
                    r.set_camera(&CAMERA);
                    r.set_light(&sun());
                    if lamp_lit {
                        r.set_local_lights(&[lamp]);
                        r.set_light_shadows(&[LightShadow::of(&lamp)]);
                    } else {
                        r.set_shadows(Some(&SHADOWS));
                    }
                    r.set_linear_light(Some(&linear));
                    draw_objects(&mut r, std::slice::from_ref(&caster));
                    r.set_translucent_shadows(on);
                    if copies {
                        let all: Vec<_> = panes.iter().map(|p| Instance::new(p.matrix)).collect();
                        r.draw_model_instances(BOX, &all, &params);
                    } else {
                        for p in &panes {
                            r.draw_model_matrix(BOX, &p.matrix, Material::VertexLit, &params);
                        }
                    }
                    r.end_frame();
                    r.read_offscreen()
                };
                let what = format!("{blend:?}, GPU {hw}, lamp {lamp_lit}");
                let (on, off) = (shot(true, true), shot(false, true));
                assert!(on == shot(true, false), "{what}: asked");
                assert!(off == shot(false, false), "{what}: not asked");
                let moved = on.iter().zip(&off).filter(|(a, b)| a.abs_diff(**b) > 5);
                assert!(moved.count() > 500, "{what}: no shadow on the copies");
            }
        }
    }
}

/// A spot faded by each curve over the floor, both falloffs, both paths,
/// against the core along a line from its middle out.
#[test]
fn a_cone_draws_the_curve_it_is_told() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    setup(&mut r);
    let lamp = LocalLight::spot(
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        0.1,
        0.8,
        Color::rgb(255, 230, 200),
        6.0,
    )
    .with_intensity(3.0);
    let floor = obj(FLOOR, [0.0; 3], 0.0, [1.0; 3], ModelParams::DEFAULT);
    for falloff in [LocalFalloff::Smooth, LocalFalloff::InverseSquare] {
        let lamp = match falloff {
            LocalFalloff::Smooth => lamp.with_intensity(0.8),
            _ => lamp,
        };
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut images = Vec::new();
            for cone in [ConeFade::Falloff, ConeFade::Smooth, ConeFade::Squared] {
                let linear = LinearLight {
                    sun: Vec3::ZERO,
                    falloff,
                    cone,
                    ..LinearLight::DEFAULT
                };
                r.begin_frame(Color::BLACK);
                r.set_camera(&CAMERA);
                r.set_light(&sun());
                r.set_local_lights(&[lamp]);
                r.set_linear_light(Some(&linear));
                draw_objects(&mut r, std::slice::from_ref(&floor));
                r.end_frame();
                let img = r.read_offscreen();
                for i in 0..10 {
                    let at = Vec3::new(i as f32 * 0.2, 0.0, 0.0);
                    let want = lit::shade_linear(
                        &facing_up(at, FLOOR_COLOR, &ModelParams::DEFAULT),
                        &LinearScene {
                            linear: &linear,
                            sun_dir: sun().dir,
                            locals: &[lamp],
                            wetness: 0.0,
                            eye: CAMERA.eye,
                        },
                        1.0,
                    );
                    let what = format!("{falloff:?}, {cone:?}, {i}, GPU {hw}");
                    close(px(&r, &img, at), lit::display(want), 3, &what);
                }
                images.push(img);
            }
            let own = if falloff == LocalFalloff::Smooth {
                1
            } else {
                2
            };
            assert!(images[0] == images[own], "{falloff:?}: the default moved");
            assert!(images[1] != images[2], "{falloff:?}: one curve");
        }
    }
}

/// What each of issue #299's four costs per 1080p frame, against the same
/// frame without it: a floor filling the picture, in alternating pairs. In
/// release: `TRINO_BENCH_SCALE=4 cargo test --release -p trino-platform-pc
/// --test linear_light sky_cost -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn sky_cost_at_1080p() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let scale: u32 = std::env::var("TRINO_BENCH_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    r.set_internal_size(1920 * scale, 1080 * scale);
    setup(&mut r);
    println!("adapter: {}, {:?}", r.adapter_info(), r.internal_size());
    let camera = Camera3 {
        eye: Vec3::new(0.0, 2.0, -0.01),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let table = SkyTable::bake(&band);
    let mirror = LinearLight {
        reflection: Reflection {
            sky: Vec3::new(0.3, 0.5, 1.0),
            horizon: Vec3::ONE,
            ground: Vec3::ONE * 0.1,
            strength: 1.0,
            grazing: 1.0,
        },
        ..LIN
    };
    let shiny = LinearLight {
        metal_shine: 1.0,
        ..mirror
    };
    let ambient = |ambient| LinearLight { ambient, ..LIN };
    let (sky, ground) = (Vec3::new(0.3, 0.5, 1.0), Vec3::ONE * 0.1);
    let cone = |cone| LinearLight { cone, ..LIN };
    #[derive(Clone, Copy)]
    struct Case {
        linear: LinearLight,
        table: bool,
        lamp: bool,
        /// A pane over the whole picture; does it take the shadow?
        pane: Option<bool>,
    }
    let case = |linear| Case {
        linear,
        table: false,
        lamp: false,
        pane: None,
    };
    let lamp = LocalLight::spot(
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        0.2,
        1.0,
        Color::WHITE,
        9.0,
    );
    let floor = |alpha: u8, y: f32| {
        obj(
            FLOOR,
            [0.0, y, 0.0],
            0.0,
            [1.0; 3],
            ModelParams {
                gloss: 128,
                metal: 128,
                ..ModelParams::tinted(Color::rgba(255, 255, 255, alpha))
            },
        )
    };
    let (ground_slab, pane) = (floor(255, 0.0), floor(128, 0.5));
    let mut block = |c: &Case| {
        let mut ms: Vec<f64> = (0..60)
            .map(|_| {
                let t = std::time::Instant::now();
                r.begin_frame(Color::BLACK);
                r.set_camera(&camera);
                r.set_light(&sun());
                if c.lamp {
                    r.set_local_lights(&[lamp]);
                }
                if c.pane.is_some() {
                    r.set_shadows(Some(&SHADOWS));
                    r.set_translucent_shadows(c.pane == Some(true));
                }
                let mut linear = c.linear;
                if c.table {
                    linear.sky_table = r.push_sky(&table);
                }
                r.set_linear_light(Some(&linear));
                draw_objects(&mut r, std::slice::from_ref(&ground_slab));
                if c.pane.is_some() {
                    draw_objects(&mut r, std::slice::from_ref(&pane));
                }
                r.end_frame();
                r.wait_gpu();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 4]
    };
    let per_1080p = |ms: f64| ms / (scale * scale) as f64;
    let tabled = |linear| Case {
        table: true,
        ..case(linear)
    };
    let lit = |linear| Case {
        lamp: true,
        ..case(linear)
    };
    let paned = |on| Case {
        pane: Some(on),
        ..case(LIN)
    };
    for (name, off, on) in [
        ("the same frame twice", case(LIN), case(LIN)),
        ("a table over three colors", case(shiny), tabled(shiny)),
        ("the whole reflection by table", case(LIN), tabled(shiny)),
        (
            "an equator over sky and ground",
            case(ambient(Ambient::Trilight {
                sky,
                equator: (sky + ground) * 0.5,
                ground,
            })),
            case(ambient(Ambient::Trilight {
                sky,
                equator: Vec3::ONE,
                ground,
            })),
        ),
        (
            "a cone's ramp squared over the S",
            lit(cone(ConeFade::Smooth)),
            lit(cone(ConeFade::Squared)),
        ),
        ("a pane that takes the shadow", paned(false), paned(true)),
    ] {
        block(&off);
        block(&on);
        let mut pairs: Vec<(f64, f64)> = (0..11).map(|_| (block(&off), block(&on))).collect();
        pairs.sort_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)));
        let d = |i: usize| per_1080p(pairs[i].1 - pairs[i].0);
        println!(
            "{name}: {:.3} -> {:.3} ms; per 1080p frame {:+.4} ms (quartiles {:+.4}..{:+.4})",
            pairs[5].0,
            pairs[5].1,
            d(5),
            d(2),
            d(8)
        );
    }
}
