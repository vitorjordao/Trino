//! The linear-light tier on the PC renderer (issue #185, ADR 0065) against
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
    self, Ambient, AmbientSh, LinearLight, LinearScene, LinearSurface, LocalFalloff, ShadowLookup,
};
use trino_core::math3d;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Blend, Color, DEFAULT_LIGHT, DynVertex, DynamicMesh, Fog, Instance, LayerBlend, LocalLight,
    Mat34, Material, ModelId, ModelParams, PostSettings, RenderTarget, Renderer, Shading,
    ShadowCast, ShadowSettings, SpriteId, SurfaceLayer, SurfaceLayers, TexFilter, Tonemap,
    Transform3, Vec2, Vec3,
};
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

const FLOOR_COLOR: Color = Color::rgb(170, 160, 140);
const BOX_COLOR: Color = Color::rgb(220, 220, 220);

fn setup(r: &mut PcRenderer) {
    r.upload_mesh(FLOOR, quad_mesh(&floor_quads(), FLOOR_COLOR));
    r.upload_mesh(WALL, quad_mesh(&wall_quads(), Color::WHITE));
    r.upload_mesh(BOX, quad_mesh(&box_quads(), BOX_COLOR));
    r.upload_sprite(BRICKS, TEX, TEX, &bricks());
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

/// The reference scene: flat colors, a textured wall, shadow edges (one of
/// a caster behind the camera) and an emissive.
fn objects(gloss: u8) -> Vec<Obj> {
    let p = |tint, emissive| ModelParams {
        tint,
        emissive,
        gloss,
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
                ..p(Color::rgb(230, 240, 255), black)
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
    draw_objects(r, &objects(s.gloss));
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

/// The bricks at `uv`: bilinear over the encoded texels, wrapping.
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

/// The frame the core predicts: each pixel's color, `None` for the
/// background and for pixels on a silhouette (their neighbors show another
/// face: antialiasing mixes them); and how many more it leaves out because
/// their shadow reads a texel the rasterizer may round either way, and how
/// many of those kept lie on a shadow's edge.
fn reference(r: &PcRenderer, s: &Setup) -> (Vec<Option<Color>>, u32, u32) {
    let (w, h) = r.internal_size();
    let objects = objects(s.gloss);
    let faces = faces(&objects);
    let tex = bricks();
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
    let (mut ties, mut penumbra) = (0, 0);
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
                continue;
            }
            let f = &faces[face];
            let o = &objects[f.obj];
            let base = match o.model {
                FLOOR => lit::linear(FLOOR_COLOR),
                WALL => texel(&tex, uv),
                _ => lit::linear(BOX_COLOR),
            };
            let surface = LinearSurface {
                pos: CAMERA.eye + d * z,
                normal: f.n,
                albedo: mul(base, lit::linear(o.params.tint)),
                emissive: lit::linear(o.params.emissive),
                gloss: o.params.gloss as f32 / 255.0,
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
    (out, ties, penumbra)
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
                },
                locals: lamps(1.2),
                wetness: 0.5,
                gloss: 0,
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
        let (want, ties, penumbra) = reference(&r, &s);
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
                 {penumbra} of them on a shadow's edge, {ties} ties left out",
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
    let (w, h) = r.internal_size();
    let v = CAMERA.view().transform_point(p);
    let half = CAMERA.fov_y * 0.5;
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
                    no_shadow_receive: true,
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
            draw_objects(r, &objects(s.gloss));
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
        no_shadow_receive: true,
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
fn far_apart((w, h): (u32, u32), gpu: &[u8], cpu: &[u8]) -> Vec<String> {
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
                out.push(format!(
                    "({x}, {y}) of {w}x{h}, {place}: gpu {a:?}, cpu {b:?}"
                ));
            }
        }
    }
    out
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
    assert!(far.is_empty(), "the paths differ:\n{}", far.join("\n"));
    let unweighted = SurfaceLayers {
        vertex_weights: false,
        ..layers
    };
    assert!(draw(&unweighted, true) != gpu_px, "the weights show");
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
    let mut crowd = objects(0);
    for i in 0..400 {
        let at = [
            (i % 20) as f32 * 0.6 - 6.0,
            0.0,
            (i / 20) as f32 * 0.6 - 5.0,
        ];
        crowd.push(obj(BOX, at, i as f32, [0.3; 3], CASTS));
    }
    let lamps = setups().pop().unwrap().1.locals;
    for (scene, draws) in [("few draws", objects(0)), ("400 more boxes", crowd)] {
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
