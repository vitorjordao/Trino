//! Surface palettes (issue #367, ADR 0123) as content draws them: textured
//! surfaces with real normals, roughness and height, dirt, variation,
//! occlusion, each entry's own scale, untiling and a world projection, lit by
//! a colored sun, a lamp and the linear tier's terms. Every pixel is worked
//! out by `trino_core::palette` and the core's light, on both T&L paths, and
//! ten instanced copies each keep their own tint.

mod common;
#[path = "common/surface_ref.rs"]
mod surface_ref;

use common::{headless, model, sprite};
use surface_ref::{Hit, Panel, Picture, RefScene, decoded};
use trino_core::lit::{Ambient, LinearLight, Reflection};
use trino_core::math3d;
use trino_core::palette::{
    DIRT_PROJECT, ENTRY_PROJECT, ENTRY_UNTILE, ENTRY_USED, PaletteId, PalettePoint, PaletteShade,
    PaletteTexel, SurfacePalette, array_layers, nearest_plane,
};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Light};
use trino_core::surface_set as set;
use trino_core::{
    Color, Instance, LocalLight, Mat34, Material, ModelParams, Renderer, SpriteId, Surface, Vec2,
    Vec3,
};
use trino_platform_pc::{PaletteArray, PcRenderer, SimProfile};

const SIZE: (u32, u32) = (320, 200);
const SIDE: u32 = 16;
const SURFACES: usize = 3;
const TAU: f32 = core::f32::consts::TAU;
const DIRT: SpriteId = SpriteId(4000);

fn id() -> PaletteId {
    PaletteId::from_name("surfaces/oracle")
}

/// One surface's numbers in the table.
struct Entry {
    tint: u8,
    uv_scale: f32,
    gloss: f32,
    flags: u8,
}

/// Plain plaster, tinted and untiled brick at half scale, and stone read on a
/// world plane.
const ENTRIES: [Entry; SURFACES] = [
    Entry {
        tint: 0,
        uv_scale: 1.0,
        gloss: 0.7,
        flags: 0,
    },
    Entry {
        tint: 1,
        uv_scale: 0.75,
        gloss: 1.6,
        flags: ENTRY_UNTILE,
    },
    Entry {
        tint: 2,
        uv_scale: 1.5,
        gloss: 1.0,
        flags: ENTRY_PROJECT,
    },
];

const TINTS: [[u8; 4]; 4] = [
    [230, 240, 255, 255],
    [255, 214, 190, 255],
    [255, 255, 255, 255],
    [255, 255, 255, 255],
];

fn table() -> Vec<u8> {
    let layers = array_layers(SURFACES);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, SURFACES as u8, layers as u8, DIRT_PROJECT]);
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    // Span, blend, dirt scale, and the variation's size, brightness and hue.
    for v in [2.0f32, 0.35, 0.6, 1.3, 0.35, 0.12] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&DIRT.0.to_le_bytes());
    out.extend_from_slice(TINTS.as_flattened());
    for (i, e) in ENTRIES.iter().enumerate() {
        out.extend_from_slice(&[128, 128, 128, e.tint]);
        out.extend_from_slice(&e.uv_scale.to_le_bytes());
        out.extend_from_slice(&e.gloss.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED | e.flags, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(SURFACES - 1) as u32).to_le_bytes());
        }
    }
    out
}

fn wave(turns: f32) -> f32 {
    0.5 + 0.5 * (turns * TAU).sin()
}

fn color_of(surface: usize) -> Picture {
    Picture::of(SIDE, |u, v| match surface {
        0 => [0.75 + 0.15 * wave(u), 0.7, 0.55 + 0.2 * wave(v), 1.0],
        1 => [0.5 + 0.35 * wave(u) * wave(v), 0.22, 0.18, 1.0],
        _ => [0.3, 0.4 + 0.2 * wave(u + v), 0.55, 1.0],
    })
}

/// Normal x and y, roughness, height.
fn maps_of(surface: usize) -> Picture {
    let s = surface as f32 * 0.21;
    let height = move |u: f32, v: f32| 0.15 + 0.7 * wave(u + s) * wave(v * 2.0 - s);
    let mut out = Picture::normal_of(SIDE, height, 0.09, 1.0);
    let rest = Picture::of(SIDE, |u, v| {
        [0.0, 0.0, 0.25 + 0.5 * wave(u - v + s), height(u, v)]
    });
    for (px, rest) in out.rgba.chunks_mut(4).zip(rest.rgba.chunks(4)) {
        px[2..].copy_from_slice(&rest[2..]);
    }
    out
}

fn dirt_picture() -> Picture {
    Picture::of(SIDE, |u, v| {
        [0.28, 0.2, 0.1 + 0.15 * wave(u), wave(u + 0.3) * wave(v)]
    })
}

/// A triangle of the scene, as a vertex shader places it, and what it is
/// drawn with.
struct Tri {
    p: [Vec3; 3],
    uv: [Vec2; 3],
    entries: [u8; 3],
    dirt: [f32; 3],
    occlusion: [f32; 3],
    tints: [Color; 4],
}

impl Tri {
    fn normal(&self) -> Vec3 {
        (self.p[1] - self.p[0])
            .cross(self.p[2] - self.p[0])
            .normalized()
    }

    /// Where the ray from `o` along `d` meets it: how far, and its weights.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, [f32; 3])> {
        let n = self.normal();
        let dn = d.dot(n);
        if dn > -1e-7 {
            return None;
        }
        let t = (self.p[0] - o).dot(n) / dn;
        let q = o + d * t - self.p[0];
        let (a, b) = (self.p[1] - self.p[0], self.p[2] - self.p[0]);
        let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
        let (qa, qb) = (q.dot(a), q.dot(b));
        let det = aa * bb - ab * ab;
        let (s, r) = ((qa * bb - qb * ab) / det, (qb * aa - qa * ab) / det);
        let w = [1.0 - s - r, s, r];
        (t > 0.0 && w.iter().all(|&w| w >= 0.0)).then_some((t, w))
    }
}

/// A quad of the model: corners bottom left, top left, top right, bottom
/// right as seen from its front, and what each vertex says.
#[derive(Clone, Copy)]
struct Quad {
    p: [Vec3; 4],
    uv: [Vec2; 4],
    entries: [u8; 4],
    dirt: [u8; 4],
    occlusion: [u8; 4],
}

const SPLIT: [[usize; 3]; 2] = [[0, 1, 2], [0, 2, 3]];

/// A TMDL of `quads` with UVs and `SURF`.
fn mesh(quads: &[Quad]) -> Vec<u8> {
    let verts = quads.len() * 4;
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&(verts as u32).to_le_bytes());
    out.extend_from_slice(&((quads.len() * 6) as u32).to_le_bytes());
    let floats = |values: Vec<f32>, out: &mut Vec<u8>| {
        for v in values {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    let each = |f: &dyn Fn(&Quad, usize) -> Vec<f32>| -> Vec<f32> {
        quads
            .iter()
            .flat_map(|q| (0..4).flat_map(move |k| f(q, k)))
            .collect()
    };
    floats(each(&|q, k| vec![q.p[k].x, q.p[k].y, q.p[k].z]), &mut out);
    let normal = |q: &Quad| (q.p[1] - q.p[0]).cross(q.p[2] - q.p[0]).normalized();
    floats(
        each(&|q, _| {
            let n = normal(q);
            vec![n.x, n.y, n.z]
        }),
        &mut out,
    );
    out.extend(core::iter::repeat_n(255, verts * 4));
    for q in 0..quads.len() {
        for i in SPLIT.as_flattened() {
            out.extend_from_slice(&((q * 4 + i) as u16).to_le_bytes());
        }
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&((verts * 8) as u32).to_le_bytes());
    floats(each(&|q, k| vec![q.uv[k].x, q.uv[k].y]), &mut out);
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&((8 + verts * 4) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id().0.to_le_bytes());
    for q in quads {
        for k in 0..4 {
            out.extend_from_slice(&[q.entries[k], q.dirt[k], q.occlusion[k], 0]);
        }
    }
    out
}

/// The triangles of `quads`, moved by `at`, drawn with `tints`.
fn triangles(quads: &[Quad], at: Vec3, tints: [Color; 4]) -> impl Iterator<Item = Tri> {
    quads.iter().flat_map(move |q| {
        SPLIT.map(|t| Tri {
            p: t.map(|k| q.p[k] + at),
            uv: t.map(|k| q.uv[k]),
            entries: t.map(|k| q.entries[k]),
            dirt: t.map(|k| f32::from(q.dirt[k]) / 255.0),
            occlusion: t.map(|k| f32::from(q.occlusion[k]) / 255.0),
            tints,
        })
    })
}

fn uvs(u: f32, v: f32) -> [Vec2; 4] {
    [(0.0, v), (0.0, 0.0), (u, 0.0), (u, v)].map(|(u, v)| Vec2::new(u, v))
}

/// A wall leaning back and a floor before it.
fn room() -> [Quad; 2] {
    let v = Vec3::new;
    [
        Quad {
            p: [
                v(-1.3, 0.0, 0.0),
                v(-1.3, 1.5, 0.25),
                v(1.3, 1.5, 0.25),
                v(1.3, 0.0, 0.0),
            ],
            uv: uvs(1.6, 1.0),
            entries: [0, 1, 2, 1],
            dirt: [255, 20, 140, 200],
            occlusion: [120, 255, 200, 90],
        },
        Quad {
            p: [
                v(-1.3, 0.0, -1.2),
                v(-1.3, 0.0, 0.0),
                v(1.3, 0.0, 0.0),
                v(1.3, 0.0, -1.2),
            ],
            uv: uvs(1.6, 0.8),
            entries: [2, 0, 0, 1],
            dirt: [60, 255, 255, 0],
            occlusion: [255, 110, 140, 255],
        },
    ]
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.3, 1.5, -2.9),
        target: Vec3::new(0.0, 0.55, 0.0),
        fov_y: 52f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn sun() -> Light {
    Light {
        dir: Vec3::new(0.52, -0.55, 0.66),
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

fn lit_params() -> ModelParams {
    ModelParams {
        tint: Color::rgb(240, 230, 250),
        metal: 50,
        ..ModelParams::DEFAULT
    }
}

/// The reference: the scene's light, triangles and pictures.
struct Oracle {
    scene: RefScene,
    /// The draw's own numbers, as `surface_ref` takes them.
    panel: Panel,
    table: Vec<u8>,
    colors: [Picture; SURFACES],
    maps: [Picture; SURFACES],
    dirt: Picture,
    triangles: Vec<Tri>,
}

#[derive(Clone, Copy)]
struct At {
    triangle: usize,
    weights: [f32; 3],
    world: Vec3,
    uv: Vec2,
    dirt: f32,
    occlusion: f32,
}

impl Oracle {
    fn new(triangles: Vec<Tri>, camera: Camera3) -> Oracle {
        Oracle {
            scene: RefScene {
                camera,
                light: sun(),
                linear: None,
                lamps: Vec::new(),
                panels: Vec::new(),
                pictures: Default::default(),
            },
            panel: Panel {
                model: model("models/none"),
                p: [Vec3::ZERO; 4],
                uv: [Vec2::new(0.0, 0.0); 4],
                base: sprite("sprites/none"),
                surface: Surface::NONE,
                params: lit_params(),
                march: [255; 4],
            },
            table: table(),
            colors: core::array::from_fn(color_of),
            maps: core::array::from_fn(maps_of),
            dirt: dirt_picture(),
            triangles,
        }
    }

    fn hit(&self, x: u32, y: u32) -> Option<At> {
        self.ray(x as f32 + 0.5, y as f32 + 0.5)
    }

    /// What the ray through the point (`px`, `py`) of the picture meets.
    fn ray(&self, px: f32, py: f32) -> Option<At> {
        let camera = &self.scene.camera;
        let view = camera.view().m;
        let axis = |i: usize| Vec3::new(view[i][0], view[i][1], view[i][2]);
        let half = camera.fov_y * 0.5;
        let focal = math3d::cos(half) / math3d::sin(half) * SIZE.1 as f32 * 0.5;
        let d = axis(0) * ((px - SIZE.0 as f32 * 0.5) / focal)
            + axis(1) * (-(py - SIZE.1 as f32 * 0.5) / focal)
            + axis(2);
        let hits = self.triangles.iter().enumerate();
        let hits = hits.filter_map(|(i, t)| t.hit(camera.eye, d).map(|(k, w)| (i, k, w)));
        let (triangle, k, weights) = hits.min_by(|a, b| a.1.total_cmp(&b.1))?;
        let t = &self.triangles[triangle];
        let mix = |v: [f32; 3]| v[0] * weights[0] + v[1] * weights[1] + v[2] * weights[2];
        Some(At {
            triangle,
            weights,
            world: camera.eye + d * k,
            uv: Vec2::new(mix(t.uv.map(|v| v.x)), mix(t.uv.map(|v| v.y))),
            dirt: mix(t.dirt),
            occlusion: mix(t.occlusion),
        })
    }

    fn shade(&self, t: &Tri, at: &At) -> PaletteShade {
        let palette = SurfacePalette::parse(&self.table).expect("a whole table");
        let n = t.normal();
        let point = PalettePoint {
            entries: t.entries,
            bary: at.weights,
            uv: [at.uv.x, at.uv.y],
            world: [at.world.x, at.world.y, at.world.z],
            normal: [n.x, n.y, n.z],
            dirt: at.dirt,
            occlusion: at.occlusion,
        };
        let sample = |e: u8, uv: [f32; 2]| {
            let uv = Vec2::new(uv[0], uv[1]);
            let [r, g, b, _] = self.colors[e as usize].at(uv);
            PaletteTexel {
                color: [r, g, b],
                maps: self.maps[e as usize].at(uv),
            }
        };
        let dirt = |uv: [f32; 2]| self.dirt.at(Vec2::new(uv[0], uv[1]));
        palette.shade(&point, t.tints, sample, dirt)
    }

    /// What pixel (`x`, `y`) shows, or `None` where the two by two pixels
    /// around it don't all see one triangle.
    fn expect(&self, (x, y): (u32, u32)) -> Option<[f32; 3]> {
        let at = self.hit(x, y)?;
        let (left, top) = (x & !1, y & !1);
        let block = |x, y| self.hit(x, y).filter(|h| h.triangle == at.triangle);
        let (x0, x1) = (block(left, y)?, block(left + 1, y)?);
        let (y0, y1) = (block(x, top)?, block(x, top + 1)?);
        block(left + 1, top + 1).and(block(left, top))?;
        // A center on an edge is either side's by the rasterizer's rounding.
        for (dx, dy) in [(0.3, 0.3), (0.3, 0.7), (0.7, 0.3), (0.7, 0.7)] {
            self.ray(x as f32 + dx, y as f32 + dy)
                .filter(|h| h.triangle == at.triangle)?;
        }
        let t = &self.triangles[at.triangle];
        let n = t.normal();
        let got = self.shade(t, &at);

        // The directions of the surface that counts for most.
        let w = got.weights;
        // Two that count the same to a rounding take turns.
        let mut by_weight = w;
        by_weight.sort_by(f32::total_cmp);
        if by_weight[2] - by_weight[1] < 1e-3 {
            return None;
        }
        let most = if w[1] > w[0] && w[1] >= w[2] {
            1
        } else if w[2] > w[0] && w[2] > w[1] {
            2
        } else {
            0
        };
        let e = &ENTRIES[t.entries[most] as usize];
        let (dpx, dpy) = (x1.world - x0.world, y1.world - y0.world);
        let along = |d: Vec2, dp: Vec3| {
            if e.flags & ENTRY_PROJECT == 0 {
                return Vec2::new(d.x * e.uv_scale, d.y * e.uv_scale);
            }
            let p = nearest_plane([dp.x, dp.y, dp.z], [n.x, n.y, n.z]);
            let k = e.uv_scale / 2.0;
            Vec2::new(p[0] * k, p[1] * k)
        };
        let frame = set::frame_from(
            dpx,
            dpy,
            along(x1.uv - x0.uv, dpx),
            along(y1.uv - y0.uv, dpy),
            n,
        );
        let slope = set::normal_gradient(got.normal, 1.0, &frame);
        let nr = set::normal(n, &[slope]);
        let s = set::Shaded {
            gloss: got.gloss,
            metal: f32::from(self.panel.params.metal) / 255.0,
            occlusion: got.occlusion,
        };
        let texel = Vec3::new(got.color[0], got.color[1], got.color[2]);
        let hit = Hit {
            panel: 0,
            world: at.world,
            uv: at.uv,
            left: 1.0,
        };
        Some(match &self.scene.linear {
            Some(l) => self
                .scene
                .linear_pixel(l, &self.panel, &hit, nr, decoded(texel), &s, 1.0),
            None => self
                .scene
                .base_pixel(&self.panel, &hit, n, nr, texel, &s, false, 1.0),
        })
    }

    /// Hold every pixel of `frame` to the reference: at most 2 steps of 255.
    fn check(&self, frame: &[u8], pixels: usize, what: &str) -> Result<(), String> {
        let (mut seen, mut over, mut worst) = (0usize, 0usize, 0.0f32);
        let mut at = (0, 0, [0.0f32; 3], [0u8; 3]);
        // Where it differs, for a person to look at: red past 2 steps.
        let mut off = frame.to_vec();
        for y in 1..SIZE.1 - 1 {
            for x in 1..SIZE.0 - 1 {
                let Some(want) = self.expect((x, y)) else {
                    continue;
                };
                let i = ((y * SIZE.0 + x) * 4) as usize;
                let d = (0..3)
                    .map(|c| (f32::from(frame[i + c]) - (want[c] * 255.0).round()).abs())
                    .fold(0.0, f32::max);
                seen += 1;
                over += usize::from(d > 2.0);
                if d > 2.0 {
                    off[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
                }
                if d > worst {
                    worst = d;
                    let got = [frame[i], frame[i + 1], frame[i + 2]];
                    at = (x, y, want.map(|v| (v * 255.0).round()), got);
                }
            }
        }
        let said = format!("{what}: {seen} pixels, {over} over 2, worst {worst} at {at:?}");
        eprintln!("{said}");
        if over > 0 {
            save(&format!("{what}, off"), &off);
        }
        assert!(seen > pixels, "{said}");
        // A pixel on a crease of the filtered pictures may be a step past.
        if over * 2000 > seen || worst > 4.0 {
            return Err(said);
        }
        Ok(())
    }
}

/// One GPU test at a time, and Mesa's software filter exact (CI's Linux).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

fn renderer(oracle: &Oracle) -> Option<PcRenderer> {
    let mut r = headless(SimProfile::Native)?;
    r.set_internal_size(SIZE.0, SIZE.1);
    r.upload_sprite(DIRT, SIDE, SIDE, &oracle.dirt.rgba);
    r.upload_palette(id(), &oracle.table)
        .expect("a whole table");
    let layers = array_layers(SURFACES);
    for (which, pictures) in [
        (PaletteArray::Color, &oracle.colors),
        (PaletteArray::Maps, &oracle.maps),
    ] {
        let levels: Vec<[&[u8]; 1]> = (0..layers)
            .map(|i| [pictures[i.min(SURFACES - 1)].rgba.as_slice()])
            .collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
    Some(r)
}

/// The light sets every case is drawn under.
fn lights() -> [(&'static str, Option<LinearLight>, Vec<LocalLight>); 4] {
    let lamp = LocalLight::point(Vec3::new(-0.5, 1.2, -0.9), Color::rgb(255, 170, 90), 3.0)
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
    [
        ("base", None, vec![]),
        ("base with a lamp", None, vec![lamp]),
        ("linear", Some(linear()), vec![]),
        ("linear, a lamp and a mirror", Some(mirror), vec![lamp]),
    ]
}

#[test]
fn a_lit_textured_room_is_the_reference_on_both_paths_and_tiers() {
    let _gpu = gpu();
    let tints = TINTS.map(|c| Color::rgb(c[0], c[1], c[2]));
    let quads = room();
    let mut oracle = Oracle::new(triangles(&quads, Vec3::ZERO, tints).collect(), camera());
    let Some(mut r) = renderer(&oracle) else {
        return;
    };
    let room = model("models/room");
    r.upload_mesh(room, mesh(&quads));
    let params = lit_params();
    let mut failed = Vec::new();
    for (name, linear, lamps) in lights() {
        oracle.scene.linear = linear;
        oracle.scene.lamps = lamps;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let frame = oracle.scene.draw_by(&mut r, |r| {
                r.draw_model_matrix(room, &Mat34::IDENTITY, Material::VertexLit, &params);
            });
            assert_eq!(r.stats().tnl.pc_gpu_draws > 0, hw, "{name}");
            let path = if hw { "gpu" } else { "cpu" };
            save(&format!("{name}, {path}"), &frame);
            failed.extend(
                oracle
                    .check(&frame, 20_000, &format!("{name}, {path}"))
                    .err(),
            );
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn ten_instanced_copies_each_keep_their_tint() {
    let _gpu = gpu();
    let v = Vec3::new;
    let narrow = [Quad {
        p: [
            v(-0.14, 0.0, 0.0),
            v(-0.14, 0.9, 0.0),
            v(0.14, 0.9, 0.0),
            v(0.14, 0.0, 0.0),
        ],
        uv: uvs(0.4, 1.0),
        entries: [1, 1, 0, 2],
        dirt: [200, 0, 90, 255],
        occlusion: [255, 180, 255, 140],
    }];
    let tint = |i: u8| {
        [
            Color::rgb(250 - i * 20, 60 + i * 19, 90),
            Color::rgb(70 + i * 18, 110, 240 - i * 17),
            Color::WHITE,
            Color::WHITE,
        ]
    };
    let place = |i: u8| Vec3::new((f32::from(i) - 4.5) * 0.31, 0.1, 0.0);
    let straight = Camera3 {
        eye: Vec3::new(0.0, 0.55, -2.5),
        target: Vec3::new(0.0, 0.55, 0.0),
        fov_y: 52f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let mut oracle = Oracle::new(
        (0..10)
            .flat_map(|i| triangles(&narrow, place(i), tint(i)))
            .collect(),
        straight,
    );
    let Some(mut r) = renderer(&oracle) else {
        return;
    };
    let copy = model("models/copy");
    r.upload_mesh(copy, mesh(&narrow));
    let instances: Vec<Instance> = (0..10)
        .map(|i| {
            let p = place(i);
            Instance {
                palette_index: i + 1,
                ..Instance::new(Mat34 {
                    m: [
                        [1.0, 0.0, 0.0, p.x],
                        [0.0, 1.0, 0.0, p.y],
                        [0.0, 0.0, 1.0, p.z],
                    ],
                })
            }
        })
        .collect();
    let palettes: Vec<[Color; 4]> = (0..10).map(tint).collect();
    let params = lit_params();
    let mut failed = Vec::new();
    for (name, linear, lamps) in lights() {
        oracle.scene.linear = linear;
        oracle.scene.lamps = lamps;
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let frame = oracle.scene.draw_by(&mut r, |r| {
                r.draw_model_instances_with(copy, &instances, &palettes, &params);
            });
            let path = if hw { "gpu" } else { "cpu" };
            if hw {
                assert_eq!(r.frame_times().draw_calls, 1, "{name}: ten tints, one draw");
            }
            save(&format!("copies, {name}, {path}"), &frame);
            let what = format!("copies, {name}, {path}");
            failed.extend(oracle.check(&frame, 8_000, &what).err());
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn save(name: &str, frame: &[u8]) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/evidence/palette/{name}.png"));
    common::write_png(&path, SIZE.0, SIZE.1, frame);
}
