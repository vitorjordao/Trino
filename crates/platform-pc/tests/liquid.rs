//! Stylized liquids (issue #259, ADR 0073) on the PC renderer against
//! `trino_core::liquid`: a ray through each pixel's center finds the point
//! of a flat piece it shows, the mask is read there as the GPU's sampler
//! reads it, and the core says the color. Both T&L paths, with the base
//! light and the linear tier, unlit and lit, with lamps, highlights, fog and
//! the sun's shadow; every plane, painted and not. Then what a liquid shares
//! with other draws: instances, tint alpha, the tables, a mask not loaded.
//!
//! Evidence: `target/evidence/liquid/`. GPU-gated like the goldens.

#[path = "common/surface_ref.rs"]
mod surface_ref;

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

use trino_core::debug_view::{DebugSample, DebugView, base_color, depth_of, sample_value};
use trino_core::layers::Texel;
use trino_core::liquid::LiquidVertex;
use trino_core::lit::{
    self, Ambient, LinearBlend, LinearLight, LinearScene, LinearSurface, Reflection,
};
use trino_core::math3d;
use trino_core::quality::{DynRes, QualityPreset, QualitySettings};
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, Cut, DEFAULT_LIGHT, DrawFlags, DynVertex, DynamicMesh, Fog, Instance, LayersId, Liquid,
    LiquidFoam, LiquidPlane, LiquidStreaks, LiquidSurface, LiquidWave, LocalLight, Mat34, Material,
    ModelId, ModelParams, Renderer, Shading, ShadowCast, ShadowSettings, SpriteId, Transform3,
    Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const PIECE: ModelId = ModelId(0x2590);
const ROOF: ModelId = ModelId(0x2591);
const BARE: ModelId = ModelId(0x2592);
const MASK: SpriteId = SpriteId(0x2593);
const SIDE: u32 = 64;
const W: u32 = 320;
const H: u32 = 180;
const CLEAR: Color = Color::rgb(10, 20, 30);

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let held = GPU.lock().unwrap_or_else(|e| e.into_inner());
    surface_ref::exact_filters();
    held
}

/// Whether the last renderer drew on Mesa's software rasterizer
/// (CI's Linux), a few levels off in more channels than a graphics card.
static LLVMPIPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The same for Windows' own (WARP, CI's Windows).
static WARP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            LLVMPIPE.store(r.adapter_info().contains("llvmpipe"), Relaxed);
            WARP.store(r.adapter_info().contains("Basic Render"), Relaxed);
            if profile == SimProfile::Native {
                r.set_internal_size(W, H);
            }
            r.upload_sprite(MASK, SIDE, SIDE, &mask());
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

/// Soft waves that repeat: a different one in each channel, and an alpha no
/// one must read.
fn mask() -> Vec<u8> {
    let turn = |v: f32| (v * core::f32::consts::TAU).sin() * 0.5 + 0.5;
    (0..SIDE * SIDE)
        .flat_map(|i| {
            let x = (i % SIDE) as f32 / SIDE as f32;
            let y = (i / SIDE) as f32 / SIDE as f32;
            let r = turn(x * 2.0 + 0.1) * turn(y * 3.0);
            let g = turn(x + turn(y) * 0.3) * 0.7 + turn(y * 2.0 - x) * 0.3;
            let b = turn(y * 4.0 + x) * 0.8;
            let q = |v: f32| (v * 255.0 + 0.5) as u8;
            [q(r), q(g), q(b), q(x)]
        })
        .collect()
}

/// The mask between its texels, as a repeating bilinear sampler reads it.
fn sample(m: &[u8], uv: Vec2) -> Texel {
    let (x, y) = (uv.x * SIDE as f32 - 0.5, uv.y * SIDE as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |dx: i32, dy: i32, c: usize| {
        let w = |v: i32| v.rem_euclid(SIDE as i32) as usize;
        let i = w(y0 as i32 + dy) * SIDE as usize + w(x0 as i32 + dx);
        m[i * 4 + c] as f32 / 255.0
    };
    let c = |c: usize| {
        let a = at(0, 0, c) + (at(1, 0, c) - at(0, 0, c)) * fx;
        let b = at(0, 1, c) + (at(1, 1, c) - at(0, 1, c)) * fx;
        a + (b - a) * fy
    };
    Texel::new(c(0), c(1), c(2), 1.0)
}

/// A flat piece: a corner, its two sides, and the paint at the corners (0,
/// 0), (1, 0) and (0, 1), linear between them.
#[derive(Clone, Copy)]
struct Piece {
    o: Vec3,
    u: Vec3,
    v: Vec3,
    paint: [[u8; 4]; 3],
}

const WHITE: [[u8; 4]; 3] = [[255; 4]; 3];
/// Foam along u, turbulence along v, the speed around the liquid's own.
const PAINT: [[u8; 4]; 3] = [[0, 0, 100, 255], [200, 0, 160, 255], [40, 220, 100, 255]];

/// The same, gone toward the far end of v.
const TORN: [[u8; 4]; 3] = [[0, 0, 100, 255], [200, 0, 160, 235], [40, 220, 100, 20]];

impl Piece {
    fn normal(&self) -> Vec3 {
        self.v.cross(self.u).normalized()
    }

    fn color(&self, s: f32, t: f32) -> [f32; 4] {
        core::array::from_fn(|c| {
            let [a, b, d] = self.paint.map(|p| p[c] as f32);
            (a + (b - a) * s + (d - a) * t) / 255.0
        })
    }

    fn mesh(&self, uvs: bool) -> Vec<u8> {
        let corner = |s: f32, t: f32| {
            let c = self.color(s, t).map(|v| (v * 255.0 + 0.5) as u8);
            DynVertex {
                uv: Vec2::new(s, t),
                ..DynVertex::new(
                    self.o + self.u * s + self.v * t,
                    self.normal(),
                    Color::rgba(c[0], c[1], c[2], c[3]),
                )
            }
        };
        let v = [
            corner(0.0, 0.0),
            corner(1.0, 0.0),
            corner(1.0, 1.0),
            corner(0.0, 1.0),
        ];
        let mesh = DynamicMesh {
            uvs,
            ..DynamicMesh::new(&v, &[0, 2, 1, 0, 3, 2])
        };
        let mut blob = vec![0; mesh.tmdl_len().unwrap()];
        mesh.write_tmdl(&mut blob).unwrap();
        blob
    }

    /// Where a ray meets the piece: the point and its place along the sides.
    fn hit(&self, eye: Vec3, d: Vec3) -> Option<(Vec3, f32, f32)> {
        let n = self.normal();
        let k = (self.o - eye).dot(n) / d.dot(n);
        let p = eye + d * k;
        let r = p - self.o;
        let (s, t) = (
            r.dot(self.u) / self.u.dot(self.u),
            r.dot(self.v) / self.v.dot(self.v),
        );
        let inside = |v: f32| (0.0..=1.0).contains(&v);
        (k > 0.0 && inside(s) && inside(t)).then_some((p, s, t))
    }
}

/// The 3 × 2.4 m floor most cases use, its uv one across.
fn floor(paint: [[u8; 4]; 3]) -> Piece {
    Piece {
        o: Vec3::new(-1.5, 0.0, -1.2),
        u: Vec3::new(3.0, 0.0, 0.0),
        v: Vec3::new(0.0, 0.0, 2.4),
        paint,
    }
}

/// A camera 2 m off the piece's middle, a little aslant.
fn camera(p: &Piece) -> Camera3 {
    let mid = p.o + p.u * 0.5 + p.v * 0.5;
    Camera3 {
        eye: mid + p.normal() * 2.0 - p.v * 0.18 + p.u * 0.05,
        target: mid,
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

/// Everything at once, every number away from its default.
fn busy() -> Liquid {
    Liquid {
        mask: MASK,
        repeat: 0.9,
        speed: 0.31,
        deep: Color::rgb(70, 12, 30),
        mid: Color::rgb(190, 60, 20),
        light: Color::rgb(250, 190, 90),
        body: [0.6, 0.45],
        veins: 0.4,
        churn: 0.2,
        cuts: [Cut::new(0.3, 0.2), Cut::new(0.6, 0.25)],
        streaks: LiquidStreaks {
            color: Color::rgb(90, 200, 250),
            amount: 0.8,
            cut: Cut::new(0.4, 0.3),
            gate: Cut::new(0.35, 0.3),
        },
        foam: LiquidFoam {
            color: Color::rgb(240, 250, 230),
            lines: 0.5,
            line_veins: 0.9,
            line_cut: Cut::new(0.5, 0.3),
            line_gate: Cut::new(0.3, 0.2),
            edge_cut: Cut::new(0.6, 0.2),
            rim_width: 0.1,
            churn_cut: Cut::new(0.4, 0.2),
            ..Liquid::DEFAULT.foam
        },
        relief: 0.6,
        ..Liquid::DEFAULT
    }
}

#[derive(Clone)]
struct Case {
    name: &'static str,
    piece: Piece,
    liquid: Liquid,
    tint: Color,
    emissive: Color,
    shading: Shading,
    gloss: u8,
    time: f32,
    light: Light,
    linear: Option<LinearLight>,
    lamps: Vec<LocalLight>,
    /// The piece without texture coordinates (a world plane needs none).
    bare: bool,
}

impl Case {
    fn new(name: &'static str, piece: Piece, liquid: Liquid) -> Case {
        Case {
            name,
            piece,
            liquid,
            tint: Color::WHITE,
            emissive: Color::BLACK,
            shading: Shading::Unlit,
            gloss: 0,
            time: 3.7,
            light: Light {
                dir: Vec3::new(0.35, -0.8, 0.3),
                ambient: 0.3,
                ..DEFAULT_LIGHT
            },
            linear: None,
            lamps: Vec::new(),
            bare: false,
        }
    }

    fn params(&self, r: &mut PcRenderer) -> ModelParams {
        let base = ModelParams {
            shading: self.shading,
            gloss: self.gloss,
            ..ModelParams::DEFAULT
        };
        LiquidSurface {
            liquid: self.liquid,
            tint: self.tint,
            emissive: self.emissive,
        }
        .over(r, &base)
    }

    fn begin(&self, r: &mut PcRenderer) {
        let model = if self.bare { BARE } else { PIECE };
        r.upload_mesh(model, self.piece.mesh(!self.bare));
        r.begin_frame(CLEAR);
        r.set_camera(&camera(&self.piece));
        r.set_light(&self.light);
        r.set_linear_light(self.linear.as_ref());
        r.set_water(self.time, &[]);
        r.set_local_lights(&self.lamps);
    }

    fn draw(&self, r: &mut PcRenderer) -> Vec<u8> {
        self.begin(r);
        let p = self.params(r);
        assert!(!p.layers.is_none(), "{}: the PC has liquids", self.name);
        let model = if self.bare { BARE } else { PIECE };
        r.draw_model_matrix(model, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        r.read_offscreen()
    }

    /// The point of the piece that a pixel shows, its place along the sides
    /// and its depth. `None` off the piece.
    fn hit(&self, x: u32, y: u32) -> Option<(Vec3, f32, f32, f32)> {
        let cam = camera(&self.piece);
        let view = cam.view();
        let half = cam.fov_y * 0.5;
        // The renderer's own focal length: the core's sine and cosine.
        let focal = math3d::cos(half) / math3d::sin(half) * H as f32 * 0.5;
        let row = |i: usize| Vec3::new(view.m[i][0], view.m[i][1], view.m[i][2]);
        let d = row(0) * ((x as f32 + 0.5 - W as f32 * 0.5) / focal)
            + row(1) * ((H as f32 * 0.5 - y as f32 - 0.5) / focal)
            + row(2);
        let (p, s, t) = self.piece.hit(cam.eye, d)?;
        // Off the edges, which the rasterizer rounds.
        let inside = s.min(t) >= 0.01 && s.max(t) <= 0.99;
        inside.then(|| (p, s, t, view.transform_point(p).z))
    }

    /// What a debug view (ADR 0119) finds at a pixel: `None` where
    /// [`pixel`](Self::pixel) says none, `Some(None)` where the piece is
    /// gone.
    fn seen(&self, m: &[u8], x: u32, y: u32) -> Option<Option<DebugSample>> {
        let (p, s, t, view_z) = self.hit(x, y)?;
        let l = self.liquid.quantized();
        let paint = self.piece.color(s, t);
        let v = if l.painted {
            LiquidVertex::of(paint)
        } else {
            LiquidVertex::PLAIN
        };
        let at = l.plane.at(Vec2::new(s, t), p);
        let coords = l.coords(&l.clock(self.time), at, &v);
        let mix = l.mix(&coords.map(|uv| sample(m, uv)), &v);
        if mix.keep.abs() < 0.02 {
            return None;
        } else if mix.keep < 0.0 {
            return Some(None);
        }
        let lit = self.shading != Shading::Unlit;
        let linear = lit && self.linear.is_some();
        let own = if l.painted { [1.0; 4] } else { paint };
        let tint = [self.tint.r, self.tint.g, self.tint.b].map(|c| c as f32 / 255.0);
        let mut color = l.color(&mix, linear);
        if linear {
            // (The tones met in linear light.)
            color = color.map(trino_core::post::encode);
        }
        Some(Some(DebugSample {
            base: base_color(&[tint, [own[0], own[1], own[2]], color], linear),
            normal: if lit {
                l.normal(self.piece.normal(), &mix)
            } else {
                Vec3::ZERO
            },
            view_z,
            gloss: Liquid::gloss(self.gloss as f32 / 255.0, &mix),
            masks: [paint[0], paint[1], paint[2]],
            ..DebugSample::default()
        }))
    }

    /// What the core says a pixel shows (0..=255), `visible` of the sun
    /// reaching it.
    /// `None` off the piece, and where its torn border passes too close to
    /// call.
    fn pixel(&self, m: &[u8], x: u32, y: u32, visible: f32) -> Option<[f32; 3]> {
        let cam = camera(&self.piece);
        let (p, s, t, z) = self.hit(x, y)?;
        let l = self.liquid.quantized();
        let paint = self.piece.color(s, t);
        let v = if l.painted {
            LiquidVertex::of(paint)
        } else {
            LiquidVertex::PLAIN
        };
        let clock = l.clock(self.time);
        let at = l.plane.at(Vec2::new(s, t), p);
        let mix = l.mix(&l.coords(&clock, at, &v).map(|uv| sample(m, uv)), &v);
        if mix.keep.abs() < 0.02 {
            return None;
        } else if mix.keep < 0.0 {
            return Some([CLEAR.r, CLEAR.g, CLEAR.b].map(f32::from));
        }
        let mul = |a: Vec3, b: Vec3| Vec3::new(a.x * b.x, a.y * b.y, a.z * b.z);
        let own = if l.painted {
            Vec3::new(1.0, 1.0, 1.0)
        } else {
            Vec3::new(paint[0], paint[1], paint[2])
        };
        let lit_draw = self.shading != Shading::Unlit;
        let n = self.piece.normal();
        let nh = l.normal(n, &mix);
        let gloss = Liquid::gloss(self.gloss as f32 / 255.0, &mix);
        let e = l.emissive(self.tint, self.emissive);
        if let Some(linear) = self.linear.as_ref().filter(|_| lit_draw) {
            let c = l.color(&mix, true);
            let c = Vec3::new(c[0], c[1], c[2]);
            let byte = |v: f32| (v * 255.0 + 0.5) as u8;
            let vertex = lit::linear(Color::rgb(byte(own.x), byte(own.y), byte(own.z)));
            // The surroundings belong to the highlights' share.
            let matte = LinearLight {
                reflection: Reflection::OFF,
                ..*linear
            };
            let shade = |normal: Vec3, gloss: f32, linear: &LinearLight| {
                lit::shade_linear(
                    &LinearSurface {
                        pos: p,
                        normal,
                        albedo: mul(mul(c, lit::linear(self.tint)), vertex),
                        emissive: mul(lit::linear(e), c),
                        gloss,
                        metal: 0.0,
                    },
                    &LinearScene {
                        linear,
                        sun_dir: self.light.dir,
                        locals: &self.lamps,
                        eye: cam.eye,
                        wetness: 0.0,
                    },
                    visible,
                )
            };
            // The diffuse keeps the piece's normal, the highlights take the
            // relief's.
            let sum = shade(n, 0.0, &matte) + shade(nh, gloss, linear) - shade(nh, 0.0, &matte);
            let c = lit::display(lit::fog_linear(sum, &self.light.fog, z));
            return Some([c.r, c.g, c.b].map(|v| v as f32));
        }
        // The base light: the vertex carries the sun's diffuse and the
        // emissive, stopped at white; the lamps and highlights are added.
        let c = l.color(&mix, false);
        let c = Vec3::new(c[0], c[1], c[2]);
        let rgb = |c: Color| Vec3::new(c.r as f32, c.g as f32, c.b as f32) * (1.0 / 255.0);
        let albedo = mul(rgb(self.tint), own);
        let to_sun = -self.light.dir.normalized();
        let k = if lit_draw {
            self.light.ambient + (1.0 - self.light.ambient) * n.dot(to_sun).max(0.0)
        } else {
            1.0
        };
        let vertex = albedo * k + rgb(e);
        let mut out = mul(
            Vec3::new(vertex.x.min(1.0), vertex.y.min(1.0), vertex.z.min(1.0)),
            c,
        );
        if lit_draw {
            let to_eye = (cam.eye - p).normalized();
            let shine = |dir: Vec3| {
                let h = (dir + to_eye).normalized();
                let e = 8.0 + 248.0 * gloss * gloss;
                nh.dot(h).max(0.0).powf(e) * gloss * (e + 8.0) / 64.0
            };
            if gloss > 0.0 {
                let s = shine(to_sun) * (1.0 - self.light.ambient);
                out += Vec3::new(s, s, s);
            }
            for lamp in &self.lamps {
                let to = lamp.pos - p;
                let d2 = to.dot(to);
                let q = 1.0 - d2 / (lamp.radius * lamp.radius);
                if q <= 0.0 {
                    continue;
                }
                let dir = to.normalized();
                let ndl = n.dot(dir).max(0.0);
                let color = rgb(lamp.color) * (lamp.intensity * q * q);
                out = out + mul(mul(albedo, c), color) * ndl + color * shine(dir);
            }
        }
        Some([out.x, out.y, out.z].map(|v| v.clamp(0.0, 1.0) * 255.0))
    }

    /// The whole picture against the core, in full sun.
    fn check(&self, img: &[u8], path: &str, tolerance: f32) {
        self.check_in(img, path, tolerance, 1.0);
    }

    /// The same with `visible` of the sun everywhere. On a graphics card no
    /// channel is past `tolerance`; the software rasterizer puts up to 1.1% of
    /// them past 2 levels, the worst at 5, and gets twice that share and 3
    /// times the tolerance.
    fn check_in(&self, img: &[u8], path: &str, tolerance: f32, visible: f32) {
        let m = mask();
        let (mut n, mut sum, mut worst) = (0u32, 0.0f32, (0.0f32, String::new()));
        let mut past = 0u32;
        let (mut lo, mut hi) = ([255.0f32; 3], [0.0f32; 3]);
        for y in 0..H {
            for x in 0..W {
                let Some(want) = self.pixel(&m, x, y, visible) else {
                    continue;
                };
                let i = ((y * W + x) * 4) as usize;
                n += 1;
                for c in 0..3 {
                    let d = (img[i + c] as f32 - want[c]).abs();
                    sum += d;
                    past += u32::from(d > tolerance);
                    if d > worst.0 {
                        worst = (d, format!("({x}, {y}): {:?} vs {want:?}", &img[i..i + 3]));
                    }
                    lo[c] = lo[c].min(want[c]);
                    hi[c] = hi[c].max(want[c]);
                }
            }
        }
        let mean = sum / (n * 3) as f32;
        println!("{} ({path}): mean {mean:.3}, max {:.2}", self.name, worst.0);
        assert!(n > 20_000, "{}: {n} pixels compared", self.name);
        assert!(
            (0..3).all(|c| hi[c] - lo[c] > 40.0),
            "{}: a flat picture proves nothing: {lo:?} {hi:?}",
            self.name
        );
        let within = if LLVMPIPE.load(Relaxed) {
            past * 50 <= n * 3 && worst.0 <= 3.0 * tolerance
        } else {
            past == 0
        };
        assert!(
            within && mean < 0.75,
            "{} ({path}): mean {mean}, {past} past {tolerance}, max {} at {}",
            self.name,
            worst.0,
            worst.1
        );
    }
}

fn save(name: &str, rgba: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/liquid");
    write_png(&dir.join(format!("{name}.png")), rgba);
}

fn write_png(path: &std::path::Path, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), W, H);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

const LINEAR: LinearLight = LinearLight {
    sun: Vec3::new(1.1, 1.0, 0.8),
    ambient: Ambient::Flat(Vec3::new(0.2, 0.25, 0.35)),
    ..LinearLight::DEFAULT
};

fn cases() -> Vec<Case> {
    let painted = Liquid {
        painted: true,
        ..busy()
    };
    let torn = Liquid {
        tear: [0.7, 0.5],
        ..painted
    };
    // On a world plane, scaled to the size the uv gives the others.
    let ground = Liquid {
        plane: LiquidPlane::Ground,
        repeat: 0.35,
        ..busy()
    };
    let wall = |plane: LiquidPlane, u: Vec3| {
        let piece = Piece {
            o: Vec3::new(-0.4, 2.2, 0.7),
            u,
            v: Vec3::new(0.0, -2.4, 0.0),
            paint: PAINT,
        };
        Case::new(
            "a wall",
            piece,
            Liquid {
                plane,
                repeat: 0.35,
                ..painted
            },
        )
    };
    let lamp = LocalLight::point(Vec3::new(0.5, 0.9, 0.2), Color::rgb(255, 210, 160), 2.6);
    let lit = |c: Case| Case {
        shading: Shading::Gouraud,
        tint: Color::rgb(230, 255, 210),
        ..c
    };
    let shiny = |c: Case| Case {
        gloss: 150,
        lamps: vec![lamp],
        ..lit(c)
    };
    vec![
        Case::new("uv", floor(WHITE), busy()),
        Case {
            tint: Color::rgb(200, 150, 255),
            ..Case::new("vertex colors tint", floor(PAINT), busy())
        },
        Case::new("painted", floor(PAINT), painted),
        // An hour in, where the vertex speed has run far.
        Case {
            time: 3600.0,
            ..Case::new("an hour in", floor(WHITE), busy())
        },
        Case::new("the ground", floor(WHITE), ground),
        Case {
            bare: true,
            ..Case::new("no coordinates", floor(WHITE), ground)
        },
        wall(LiquidPlane::WallXy, Vec3::new(3.0, 0.0, 0.0)),
        wall(LiquidPlane::WallZy, Vec3::new(0.0, 0.0, 3.0)),
        Case {
            emissive: Color::rgb(20, 0, 40),
            liquid: Liquid {
                glow: 0.35,
                ..painted
            },
            ..lit(Case::new("glowing under the sun", floor(PAINT), painted))
        },
        shiny(Case::new("a lamp and highlights", floor(PAINT), painted)),
        Case {
            linear: Some(LINEAR),
            ..lit(Case::new("linear light", floor(PAINT), painted))
        },
        Case {
            linear: Some(LINEAR),
            ..Case::new("unlit in the linear tier", floor(PAINT), painted)
        },
        Case {
            linear: Some(LINEAR),
            liquid: Liquid {
                glow: 0.35,
                ..painted
            },
            light: Light {
                fog: Fog {
                    color: Color::rgb(120, 140, 200),
                    near: 1.0,
                    far: 5.0,
                },
                ..Case::new("", floor(PAINT), painted).light
            },
            ..shiny(Case::new(
                "a lamp, highlights and fog in linear light",
                floor(PAINT),
                painted,
            ))
        },
        Case {
            linear: Some(LinearLight {
                reflection: Reflection {
                    sky: Vec3::new(0.2, 0.5, 1.0),
                    horizon: Vec3::new(0.9, 0.7, 0.4),
                    ground: Vec3::new(0.1, 0.05, 0.0),
                    strength: 1.0,
                    grazing: 0.0,
                },
                ..LINEAR
            }),
            ..shiny(Case::new("mirrored surroundings", floor(PAINT), painted))
        },
        shiny(Case::new("a torn border", floor(TORN), torn)),
        Case {
            linear: Some(LINEAR),
            ..shiny(Case::new(
                "a torn border in linear light",
                floor(TORN),
                torn,
            ))
        },
        // Whole vertices, and reads that tear by themselves.
        Case::new(
            "torn all over",
            floor(PAINT),
            Liquid {
                tear: [1.6, 0.9],
                ..torn
            },
        ),
    ]
}

#[test]
fn both_paths_draw_what_the_core_computes() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for case in cases() {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let img = case.draw(&mut r);
            assert_eq!(r.stats().tnl.pc_gpu_draws, hw as u32, "the path asked for");
            if hw {
                save(&case.name.replace(' ', "_"), &img);
            }
            case.check(&img, if hw { "gpu" } else { "cpu" }, 2.0);
        }
    }
}

/// A debug view (ADR 0119) finds the liquid the light does: its tones and not
/// its mask, its tilted normal, its foam without gloss, its border gone.
#[test]
fn every_view_of_a_liquid_is_what_the_core_computes() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let m = mask();
    let views = [
        (DebugView::Base, 2.0 / 255.0),
        (DebugView::Normals, 0.012),
        (DebugView::Gloss, 2.0 / 255.0),
        (DebugView::Masks, 2.0 / 255.0),
        (DebugView::Depth, 0.004),
    ];
    let mut failed = Vec::new();
    for case in cases() {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for (view, most) in views {
                assert!(r.set_debug_view(view));
                case.draw(&mut r);
                let values = r.read_view_values().unwrap();
                let (mut n, mut gone, mut over, mut worst) = (0, 0, 0, 0.0f32);
                for y in (0..H).step_by(3) {
                    for x in (0..W).step_by(3) {
                        let Some(want) = case.seen(&m, x, y) else {
                            continue;
                        };
                        let got = values[(y * W + x) as usize];
                        n += 1;
                        let Some(want) = want else {
                            gone += 1;
                            over += (got[3] != 0.0) as usize;
                            continue;
                        };
                        let want = sample_value(view, &want);
                        let off = if got[3] != want[3] {
                            1.0
                        } else if view == DebugView::Depth {
                            let z = |v: [f32; 4]| depth_of([v[0], v[1], v[2]]);
                            (z(got) - z(want)).abs()
                        } else {
                            (0..3).fold(0.0, |f, i| (got[i] - want[i]).abs().max(f))
                        };
                        over += (off > most) as usize;
                        worst = worst.max(off);
                    }
                }
                let what = format!(
                    "{}, {}, gpu {hw}: {over} of {n}, worst {worst:.4}, {gone} gone",
                    case.name,
                    view.key()
                );
                println!("{what}");
                assert!(n > 2_000, "{what}");
                assert_eq!(gone > 20, case.name.contains("torn"), "{what}");
                // (A torn border's pixels at the rasterizer's rounding.)
                if over * 500 > n || worst > 3.0 * most && over * 2000 > n {
                    failed.push(what);
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn px(img: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * W + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]].map(i32::from)
}

/// Liquids no lamp reaches share one light set, however many lamp lists the
/// frame has: none of them turns plain, and the model after them keeps its
/// lamp. One that a lamp does reach is lit by it, on the last of a frame's
/// sets; past them it is its mean color, and counted.
#[test]
fn far_lamps_take_no_light_set_from_a_liquid() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    const SETS: usize = 29;
    let case = Case {
        shading: Shading::Gouraud,
        light: Light {
            ambient: 0.4,
            ..DEFAULT_LIGHT
        },
        ..Case::new("far lamps", floor(WHITE), busy())
    };
    let near = LocalLight::point(Vec3::new(0.0, 0.6, 0.0), Color::rgb(255, 220, 160), 2.0);
    let far = |k: usize| {
        LocalLight::point(
            Vec3::new(40.0 + k as f32, 0.0, 0.0),
            Color::rgb(255, 0, 0),
            3.0,
        )
    };
    for (hw, linear, copies) in [
        (true, None, false),
        (false, None, false),
        (true, None, true),
        (true, Some(LINEAR), false),
        (true, Some(LINEAR), true),
        (false, Some(LINEAR), false),
    ] {
        let what = format!("gpu {hw}, linear {}, copies {copies}", linear.is_some());
        r.set_hw_tnl(hw);
        let case = Case {
            linear,
            ..case.clone()
        };
        // `lists` lamp lists with a liquid each, then `last` under its own.
        let mut shot = |lists: usize, lit: bool, last: &dyn Fn(&mut PcRenderer) -> ModelParams| {
            case.begin(&mut r);
            let p = case.params(&mut r);
            let draw = |r: &mut PcRenderer, at: Mat34, p: &ModelParams| {
                if copies {
                    r.draw_model_instances(PIECE, &[Instance::new(at)], p);
                } else {
                    r.draw_model_matrix(PIECE, &at, Material::VertexLit, p);
                }
            };
            for k in 0..lists {
                // Under the piece, each a little lower: hidden, not culled.
                // `lit`: a lamp of its own on each.
                let under = Vec3::new(0.0, -0.2 - k as f32 * 0.001, 0.0);
                let own = LocalLight::point(under, Color::WHITE, 0.01 + k as f32 * 0.001);
                r.set_local_lights(&[if lit { own } else { far(k) }]);
                draw(&mut r, moved(under), &p);
            }
            r.set_local_lights(&[near]);
            let p = last(&mut r);
            draw(&mut r, Mat34::IDENTITY, &p);
            r.end_frame();
            let t = r.frame_times();
            (r.read_offscreen(), t.light_refused, t.linear_states)
        };
        let liquid = |r: &mut PcRenderer| case.params(r);
        let model = |_: &mut PcRenderer| ModelParams {
            shading: Shading::Gouraud,
            ..ModelParams::DEFAULT
        };
        let flat = |_: &mut PcRenderer| {
            LiquidSurface::new(case.liquid.quantized()).flat(&ModelParams {
                shading: Shading::Gouraud,
                ..ModelParams::DEFAULT
            })
        };
        for last in [&liquid as &dyn Fn(&mut PcRenderer) -> ModelParams, &model] {
            let alone = shot(0, false, last);
            let crowded = shot(SETS + 11, false, last);
            same(
                &alone.0,
                &crowded.0,
                &format!("{what}: the last one changed"),
            );
            assert_eq!(crowded.1, 0, "{what}");
            if linear.is_some() {
                assert_eq!(crowded.2, 2, "{what}: the far ones' and the near one's");
            }
        }
        if linear.is_none() {
            // Lamps on all of them: 28 sets and the last one's, then 29.
            let alone = shot(0, true, &liquid);
            let full = shot(SETS - 1, true, &liquid);
            same(&alone.0, &full.0, &format!("{what}: the 29th set"));
            assert_eq!(full.1, 0, "{what}: the 29th set");
            let past = shot(SETS, true, &liquid);
            assert_eq!(past.1, 1, "{what}: one liquid without a set");
            assert!(diff(&past.0, &alone.0).0 > 2.0, "{what}");
            let at = |i: &[u8]| px(i, W / 2, H / 2);
            let (a, b) = (at(&past.0), at(&shot(SETS, true, &flat).0));
            let off = if WARP.load(Relaxed) { 2 } else { 0 };
            assert!(
                (0..3).all(|c| (a[c] - b[c]).abs() <= off),
                "{what}: {a:?} {b:?}"
            );
        }
    }
}

/// Two pictures are the same, byte for byte. On Windows' software rasterizer
/// (CI) they were seen to differ, and get a few levels.
fn same(a: &[u8], b: &[u8], what: &str) {
    let (mean, max) = diff(a, b);
    let within = WARP.load(Relaxed) && mean < 0.75 && max <= 6;
    assert!(a == b || within, "{what}: mean {mean}, max {max}");
}

/// Mean and greatest difference of two pictures.
fn diff(a: &[u8], b: &[u8]) -> (f32, i32) {
    assert_eq!(a.len(), b.len());
    let d = || a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as i32);
    (
        d().sum::<i32>() as f32 / a.len() as f32,
        d().max().unwrap_or(0),
    )
}

fn moved(position: Vec3) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    m.m[0][3] = position.x;
    m.m[1][3] = position.y;
    m.m[2][3] = position.z;
    m
}

fn painted_floor() -> Case {
    Case {
        shading: Shading::Gouraud,
        ..Case::new(
            "a floor",
            floor(PAINT),
            Liquid {
                painted: true,
                ..busy()
            },
        )
    }
}

/// The march's share of `relief_edges` (`RLFW`, issue #368) travels in the
/// weights' alpha, which a painted liquid's border is: a draw that marches
/// nothing keeps its paint.
#[test]
fn a_painted_liquid_keeps_its_border_on_a_mesh_with_march_weights() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let case = painted_floor();
    let mut blob = case.piece.mesh(true);
    blob.extend_from_slice(b"RLFW");
    blob.extend_from_slice(&4u32.to_le_bytes());
    blob.extend_from_slice(&[0; 4]);
    assert!(
        trino_core::Mesh::from_tmdl(&blob)
            .unwrap()
            .has_march_weights()
    );
    for hw in [false, true] {
        r.set_hw_tnl(hw);
        let plain = case.draw(&mut r);
        case.begin(&mut r);
        r.upload_mesh(PIECE, blob.clone());
        let p = case.params(&mut r);
        r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        same(&plain, &r.read_offscreen(), "with march weights");
    }
}

/// The two texture flags of a draw on a liquid, which `scene check` speaks of:
/// a decal is one (a puddle on its floor), and the mask repeats whatever the
/// draw's wrap says.
#[test]
fn a_decal_lies_on_its_floor_and_a_clamped_draw_still_tiles_its_mask() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let case = painted_floor();
    // The same plane, cut into other triangles: the depths of the two differ
    // by their rounding alone.
    let under = Piece {
        o: Vec3::new(-7.3, 0.0, -5.1),
        u: Vec3::new(16.1, 0.0, 1.7),
        v: Vec3::new(-1.3, 0.0, 12.9),
        paint: WHITE,
    };
    r.upload_mesh(ROOF, under.mesh(false));
    // `first`: the liquid is drawn before the floor.
    let mut draw = |hw: bool, flags: DrawFlags, floor: bool, first: bool| {
        r.set_hw_tnl(hw);
        case.begin(&mut r);
        let p = ModelParams {
            flags,
            ..case.params(&mut r)
        };
        for liquid in [first, !first] {
            if liquid {
                r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
            } else if floor {
                let p = ModelParams::DEFAULT;
                r.draw_model_matrix(ROOF, &Mat34::IDENTITY, Material::VertexLit, &p);
            }
        }
        r.end_frame();
        r.read_offscreen()
    };
    // The middle of the piece, away from its border.
    let middle = |img: &[u8]| -> Vec<[i32; 3]> {
        (0..40 * 40)
            .map(|i| px(img, 140 + i % 40, 70 + i / 40))
            .collect()
    };
    for hw in [true, false] {
        let alone = draw(hw, DrawFlags::NONE, false, true);
        assert!(
            draw(hw, DrawFlags::CLAMP, false, true) == alone,
            "hw {hw}: a clamped draw"
        );
        let want = middle(&alone);
        let lies = |img: Vec<u8>| middle(&img) == want;
        for first in [true, false] {
            let img = draw(hw, DrawFlags::DECAL, true, first);
            assert!(lies(img), "hw {hw}, drawn first: {first}");
        }
        // Without the flag one order at least shows the floor.
        let plain = [true, false].map(|first| lies(draw(hw, DrawFlags::NONE, true, first)));
        assert_ne!(plain, [true, true], "hw {hw}: the floor is not in the way");
    }
}

/// `case` under a roof that keeps the sun off all of it.
fn under_a_roof(case: &Case, r: &mut PcRenderer, color: Color) -> Vec<u8> {
    let roof = Piece {
        o: Vec3::new(-6.0, 3.0, -6.0),
        u: Vec3::new(12.0, 0.0, 0.0),
        v: Vec3::new(0.0, 0.0, 12.0),
        paint: WHITE,
    };
    r.upload_mesh(ROOF, roof.mesh(false));
    case.begin(r);
    r.set_shadows(Some(&ShadowSettings {
        map_size: 1024,
        distance: 24.0,
        color,
        ..ShadowSettings::DEFAULT
    }));
    let p = case.params(r);
    r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
    let roof = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(ROOF, &Mat34::IDENTITY, Material::VertexLit, &roof);
    r.end_frame();
    let img = r.read_offscreen();
    r.set_shadows(None);
    img
}

#[test]
fn a_shadow_takes_the_sun_from_a_liquid_as_from_any_model() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let linear = Case {
        name: "in the shade, in linear light",
        linear: Some(LINEAR),
        gloss: 150,
        ..painted_floor()
    };
    let base = painted_floor();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let path = if hw { "gpu" } else { "cpu" };
        let img = under_a_roof(&linear, &mut r, Color::BLACK);
        linear.check_in(&img, path, 2.0, 0.0);
        // The base light's shadow darkens what is drawn, by its alpha.
        let sunny = base.draw(&mut r);
        let img = under_a_roof(&base, &mut r, Color::rgba(0, 0, 0, 128));
        for (x, y) in [(160, 90), (120, 60), (200, 120)] {
            let (a, b) = (px(&sunny, x, y), px(&img, x, y));
            for c in 0..3 {
                let want = a[c] as f32 * (1.0 - 128.0 / 255.0);
                assert!(
                    (b[c] as f32 - want).abs() <= 2.0,
                    "{path} ({x}, {y}): {b:?} of {a:?}"
                );
            }
        }
    }
}

#[test]
fn the_tints_alpha_is_the_opacity_and_the_paints_is_not() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let opaque = painted_floor();
    let glass = Case {
        tint: Color::rgba(255, 255, 255, 100),
        ..opaque.clone()
    };
    let clear = [CLEAR.r, CLEAR.g, CLEAR.b].map(f32::from);
    for linear in [None, Some(LINEAR)] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let with = |c: &Case| Case {
                linear,
                ..c.clone()
            };
            let (a, b) = (with(&opaque).draw(&mut r), with(&glass).draw(&mut r));
            let mut n = 0;
            for y in (0..H).step_by(5) {
                for x in (0..W).step_by(5) {
                    let (a, b) = (px(&a, x, y), px(&b, x, y));
                    n += 1;
                    for c in 0..3 {
                        let want = clear[c] + (a[c] as f32 - clear[c]) * 100.0 / 255.0;
                        assert!(
                            (b[c] as f32 - want).abs() <= 2.0,
                            "gpu {hw} ({x}, {y}): {b:?} over {clear:?}, {a:?} alone"
                        );
                    }
                }
            }
            assert!(n > 1000);
        }
    }
}

/// Under linear blending (ADR 0068) a translucent liquid is a share of
/// light, on both paths and in both lights; an opaque one is what it was.
#[test]
fn a_translucent_liquid_blends_in_linear_light_when_asked() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let blend = LinearBlend {
        scene: true,
        ui: false,
        text: false,
    };
    for linear in [None, Some(LINEAR)] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            let mut shot = |alpha: u8, asked: bool| {
                let case = Case {
                    linear,
                    tint: Color::rgba(255, 255, 255, alpha),
                    ..painted_floor()
                };
                case.begin(&mut r);
                if asked {
                    r.set_linear_blend(Some(&blend));
                }
                let p = case.params(&mut r);
                r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
                r.end_frame();
                r.read_offscreen()
            };
            let opaque = shot(255, false);
            assert!(diff(&opaque, &shot(255, true)).1 <= 1, "gpu {hw}: opaque");
            let glass = shot(100, true);
            for y in (0..H).step_by(5) {
                for x in (0..W).step_by(5) {
                    let [red, green, blue] = px(&opaque, x, y).map(|v| v as u8);
                    let want = lit::over(CLEAR, Color::rgba(red, green, blue, 100));
                    let got = px(&glass, x, y);
                    for (a, b) in got.into_iter().zip([want.r, want.g, want.b]) {
                        assert!(
                            (a - b as i32).abs() <= 2,
                            "gpu {hw} ({x}, {y}): {got:?}, {want:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn copies_draw_what_as_many_draws_do() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let at = |x: f32, y: f32, tint: Color| Instance {
        tint,
        ..Instance::new(moved(Vec3::new(x, y, 0.0)))
    };
    let copies = [
        at(-1.0, 0.0, Color::WHITE),
        at(0.9, 0.2, Color::rgb(255, 120, 160)),
        at(0.3, 0.4, Color::rgba(200, 255, 200, 140)),
    ];
    for linear in [None, Some(LINEAR)] {
        // The torn piece's alpha says where it ends: no copy may take it for
        // opacity, the translucent one least of all.
        for (plane, repeat, paint) in [
            (LiquidPlane::Uv, 0.9, PAINT),
            (LiquidPlane::Ground, 0.35, PAINT),
            (LiquidPlane::Ground, 0.35, TORN),
        ] {
            let case = Case {
                linear,
                piece: floor(paint),
                liquid: Liquid {
                    plane,
                    repeat,
                    ..painted_floor().liquid
                },
                ..painted_floor()
            };
            let mut shot = |hw: bool, one_call: bool| {
                r.set_hw_tnl(hw);
                case.begin(&mut r);
                let p = case.params(&mut r);
                if one_call {
                    r.draw_model_instances(PIECE, &copies, &p);
                } else {
                    for i in &copies {
                        let p = i.params(&p, &[]);
                        r.draw_model_matrix(PIECE, &i.matrix, Material::VertexLit, &p);
                    }
                }
                r.end_frame();
                r.read_offscreen()
            };
            let one_by_one = shot(true, false);
            assert!(diff(&one_by_one, &shot(true, true)).1 <= 1, "{plane:?}");
            let cpu = shot(false, true);
            let (mean, max) = diff(&one_by_one, &cpu);
            // A border may fall a pixel aside on the other path.
            let max = if paint == TORN { 0 } else { max };
            assert!(mean < 0.5 && max <= 8, "{plane:?}: {mean} {max}");
        }
    }
}

#[test]
fn without_its_mask_a_liquid_is_its_mean_color() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let case = Case {
        shading: Shading::Unlit,
        liquid: Liquid {
            mask: SpriteId(0x25FF),
            ..busy()
        },
        ..painted_floor()
    };
    let m = case.liquid.quantized().mean();
    let mut case = Case {
        piece: floor(WHITE),
        ..case
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        case.emissive = Color::BLACK;
        let got = px(&case.draw(&mut r), W / 2, H / 2);
        assert_eq!(got, [m.r, m.g, m.b].map(i32::from), "gpu {hw}");
        // What it gives off too, times its color as on the liquid.
        case.emissive = Color::rgb(40, 90, 200);
        let got = px(&case.draw(&mut r), W / 2, H / 2);
        let off = |m: u8, e: i32| m as i32 + (m as i32 * e + 127) / 255;
        let want = [off(m.r, 40), off(m.g, 90), off(m.b, 200)];
        assert_eq!(got, want, "gpu {hw}");
    }
}

/// A mask loaded again while the game runs (an edited file) shows from the
/// next frame on.
#[test]
fn a_mask_loaded_again_is_the_one_drawn() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let case = Case {
        shading: Shading::Unlit,
        ..painted_floor()
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let old: Vec<u8> = mask().iter().map(|v| 255 - v).collect();
        r.upload_sprite(MASK, SIDE, SIDE, &old);
        let before = case.draw(&mut r);
        r.upload_sprite(MASK, SIDE, SIDE, &mask());
        let after = case.draw(&mut r);
        assert!(diff(&before, &after).0 > 5.0, "gpu {hw}: the old mask");
        case.check(&after, if hw { "gpu" } else { "cpu" }, 2.0);
    }
}

#[test]
fn console_profiles_draw_the_mean_color() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert_eq!(r.liquid(&busy()), LayersId::NONE, "{profile:?}");
        let shot = |r: &mut PcRenderer, p: &ModelParams| {
            r.upload_mesh(PIECE, floor(WHITE).mesh(true));
            r.begin_frame(CLEAR);
            r.set_camera(&camera(&floor(WHITE)));
            r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, p);
            r.end_frame();
            r.read_offscreen()
        };
        let base = ModelParams::DEFAULT;
        let liquid = LiquidSurface {
            liquid: busy(),
            tint: Color::WHITE,
            emissive: Color::BLACK,
        };
        let drawn = liquid.over(&mut r, &base);
        let plain = ModelParams {
            tint: busy().mean(),
            ..base
        };
        assert_eq!(shot(&mut r, &drawn), shot(&mut r, &plain), "{profile:?}");
    }
}

#[test]
fn the_renderer_interns_liquids_by_value() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let a = r.liquid(&busy());
    assert_eq!(a, r.liquid(&busy()));
    // A difference below a step is the same liquid.
    let near = Liquid {
        veins: busy().veins + 0.001,
        ..busy()
    };
    assert_eq!(a, r.liquid(&near));
    let other = Liquid {
        veins: busy().veins + 0.1,
        ..busy()
    };
    let b = r.liquid(&other);
    assert_ne!(a, b);
    assert!(a.liquid().is_some() && b.liquid().is_some());
    // An id this renderer never handed out draws the plain params.
    let case = Case::new("a stranger", floor(WHITE), busy());
    case.begin(&mut r);
    let p = ModelParams {
        layers: LayersId::of_liquid(900),
        tint: Color::rgb(9, 200, 90),
        shading: Shading::Unlit,
        ..ModelParams::DEFAULT
    };
    r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
    r.end_frame();
    let img = r.read_offscreen();
    assert_eq!(px(&img, W / 2, H / 2), [9, 200, 90]);
}

/// Two liquids and a plain piece in one frame, and the next frame at another
/// time: each keeps its own.
#[test]
fn a_frame_mixes_liquids_and_each_frame_has_its_moment() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let one = Case::new("one", floor(WHITE), busy());
    let other = Case {
        liquid: Liquid {
            deep: Color::rgb(0, 60, 0),
            speed: -0.7,
            ..busy()
        },
        ..one.clone()
    };
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for time in [0.0, 0.9, 0.9, 41.5] {
            let at = |c: &Case| Case { time, ..c.clone() };
            // The other one is wholly hidden under the first.
            let (a, b) = (at(&one), at(&other));
            a.begin(&mut r);
            for (c, y) in [(&a, 0.0), (&b, -0.5)] {
                let p = c.params(&mut r);
                let m = moved(Vec3::new(0.0, y, 0.0));
                r.draw_model_matrix(PIECE, &m, Material::VertexLit, &p);
            }
            r.end_frame();
            let img = r.read_offscreen();
            a.check(&img, if hw { "gpu" } else { "cpu" }, 2.0);
        }
    }
}

/// A torn piece hides what is behind it where it is, and only there,
/// whichever is drawn first, opaque or not.
#[test]
fn what_is_behind_shows_past_a_torn_border() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let torn = Case {
        piece: floor(TORN),
        liquid: Liquid {
            painted: true,
            tear: [0.7, 0.5],
            ..busy()
        },
        ..painted_floor()
    };
    let m = mask();
    for linear in [None, Some(LINEAR)] {
        for (hw, alpha, first) in [
            (true, 255, true),
            (true, 255, false),
            (false, 255, true),
            (false, 255, false),
            (true, 120, true),
            (false, 120, true),
        ] {
            r.set_hw_tnl(hw);
            let case = Case {
                linear,
                tint: Color::rgba(255, 255, 255, alpha),
                ..torn.clone()
            };
            let alone = case.draw(&mut r);
            r.upload_mesh(BARE, floor(WHITE).mesh(false));
            // A liquid too, seen from both sides: the renderer sorts it after
            // a piece that is not cut, so depth left in the holes would show.
            const BLUE: Color = Color::rgb(0, 0, 255);
            let blue = LiquidSurface {
                liquid: Liquid {
                    mask: MASK,
                    deep: BLUE,
                    mid: BLUE,
                    light: BLUE,
                    ..Liquid::DEFAULT
                },
                tint: Color::WHITE,
                emissive: Color::BLACK,
            }
            .over(
                &mut r,
                &ModelParams {
                    shading: Shading::Unlit,
                    double_sided: true,
                    ..ModelParams::DEFAULT
                },
            );
            let under = moved(Vec3::new(0.0, -0.3, 0.0));
            case.begin(&mut r);
            r.upload_mesh(BARE, floor(WHITE).mesh(false));
            let p = case.params(&mut r);
            let draws = [(PIECE, Mat34::IDENTITY, p), (BARE, under, blue)];
            for k in if first { [0, 1] } else { [1, 0] } {
                let (model, at, p) = &draws[k];
                r.draw_model_matrix(*model, at, Material::VertexLit, p);
            }
            r.end_frame();
            let img = r.read_offscreen();
            let (mut gone, mut there) = (0, 0);
            let clear = [CLEAR.r, CLEAR.g, CLEAR.b].map(i32::from);
            for y in (0..H).step_by(3) {
                for x in (0..W).step_by(3) {
                    let at = |img: &[u8]| px(img, x, y);
                    let blue = [0, 0, 255];
                    let what = format!("gpu {hw}, alpha {alpha}, first {first} ({x}, {y})");
                    if case.pixel(&m, x, y, 1.0).is_none() {
                        continue;
                    }
                    if at(&alone) == clear {
                        // Off the lower floor's edge the clear color stays.
                        gone += (at(&img) == blue) as u32;
                        assert!(at(&img) == blue || at(&img) == clear, "{what}");
                    } else if alpha == 255 {
                        there += 1;
                        assert_eq!(at(&img), at(&alone), "{what}");
                    }
                }
            }
            assert!(gone > 500, "{gone} pixels past the border");
            assert!(alpha < 255 || there > 500, "{there} pixels of the piece");
        }
    }
}

/// The swell moves the vertices as the core says: the same picture as a mesh
/// that already is where the core lifts it to.
#[test]
fn the_swell_lifts_the_vertices_as_the_core_does() {
    swell_against_the_core(false);
}

/// A painted piece whose red is 255 over its first quarter holds still there,
/// where it would touch a wall, and swells past it.
#[test]
fn a_painted_border_holds_still_while_the_middle_swells() {
    swell_against_the_core(true);
}

fn swell_against_the_core(painted: bool) {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let time = 5.3;
    let still = Liquid {
        repeat: 0.4,
        speed: 0.0,
        painted,
        ..busy()
    };
    let swelling = Liquid {
        waves: LiquidWave::deep_water(0.12, 0.6),
        ..still
    };
    // All foam up to the fourth column, then less, and none from the eighth.
    let foam = |i: u16| {
        if painted {
            (2.0 - i as f32 / 4.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let waves = swelling.quantized().swell(time);
    // Turned, stretched and moved: the lift is the world's.
    let mut matrix = Transform3 {
        position: Vec3::new(0.2, -0.1, 0.3),
        rotation: Vec3::new(0.12, 0.7, 0.08),
        scale: Vec3::new(1.3, 0.6, 0.9),
    }
    .matrix();
    let cells = 16u16;
    let clear = [CLEAR.r, CLEAR.g, CLEAR.b].map(i32::from);
    for linear in [None, Some(LINEAR)] {
        let mut most = 0.0f32;
        let mut mesh = |lift: bool, matrix: &Mat34, columns: u16| {
            let mut v = Vec::new();
            for j in 0..=cells {
                for i in 0..=cells {
                    let red = (foam(i) * 255.0 + 0.5) as u8;
                    let (s, t) = (i as f32 / cells as f32, j as f32 / cells as f32);
                    let p = Vec3::new(s * 3.0 - 1.5, 0.0, t * 2.4 - 1.2);
                    let mut at = matrix.transform_point(p);
                    let n = matrix.transform_dir(Vec3::new(0.0, 1.0, 0.0)).normalized();
                    if lift {
                        let vertex = LiquidVertex {
                            foam: red as f32 / 255.0,
                            ..LiquidVertex::PLAIN
                        };
                        let h = Liquid::lift(&waves, at, n, &vertex);
                        assert!(red < 255 || h == 0.0);
                        most = most.max(h.abs());
                        at.y += h;
                    }
                    v.push(DynVertex {
                        uv: Vec2::new(s, t),
                        ..DynVertex::new(
                            at,
                            n,
                            if painted {
                                Color::rgb(red, 0, 128)
                            } else {
                                Color::WHITE
                            },
                        )
                    });
                }
            }
            let mut indices = Vec::new();
            for j in 0..cells {
                for i in 0..columns {
                    let a = j * (cells + 1) + i;
                    let (b, c, d) = (a + 1, a + cells + 2, a + cells + 1);
                    indices.extend([a, c, b, a, d, c]);
                }
            }
            let mesh = DynamicMesh {
                uvs: true,
                ..DynamicMesh::new(&v, &indices)
            };
            let mut blob = vec![0; mesh.tmdl_len().unwrap()];
            mesh.write_tmdl(&mut blob).unwrap();
            blob
        };
        // The same piece three ways: lifted by the renderer from its own
        // space, lifted by the core in the world's, and at rest.
        let own = mesh(false, &Mat34::IDENTITY, cells);
        let core = mesh(true, &matrix, cells);
        // The part that is all foam, alone.
        let border = mesh(false, &Mat34::IDENTITY, 4);
        let cam = Camera3 {
            eye: Vec3::new(0.3, 1.1, 2.4),
            target: Vec3::new(0.2, -0.1, 0.3),
            fov_y: 50f32.to_radians(),
            ..Camera3::DEFAULT
        };
        let view = std::cell::Cell::new(DebugView::Off);
        r.set_debug_view_range(1.0, 5.0);
        let mut shot = |hw: bool, blob: &[u8], liquid: Liquid, at: &Mat34, copies: bool| {
            r.set_hw_tnl(hw);
            r.set_debug_view(view.get());
            r.upload_mesh(PIECE, blob.to_vec());
            r.begin_frame(CLEAR);
            r.set_camera(&cam);
            r.set_linear_light(linear.as_ref());
            r.set_water(time, &[]);
            let p = LiquidSurface {
                liquid,
                tint: Color::WHITE,
                emissive: Color::BLACK,
            }
            .over(&mut r, &ModelParams::DEFAULT);
            if copies {
                r.draw_model_instances(PIECE, &[Instance::new(*at)], &p);
            } else {
                r.draw_model_matrix(PIECE, at, Material::VertexLit, &p);
            }
            r.end_frame();
            r.read_offscreen()
        };
        for hw in [true, false] {
            let want = shot(hw, &core, still, &Mat34::IDENTITY, false);
            let rest = shot(hw, &own, still, &matrix, false);
            assert!(diff(&want, &rest).0 > 1.0, "the swell shows");
            let border = shot(hw, &border, still, &matrix, false);
            let on_border = |i: usize| px(&border, i as u32 % W, i as u32 / W) != clear;
            // And a debug view sees it where it stands.
            view.set(DebugView::Depth);
            let lifted = shot(hw, &core, still, &Mat34::IDENTITY, false);
            let low = shot(hw, &own, still, &matrix, false);
            assert!(diff(&lifted, &low).0 > 0.3, "the swell shows in the depth");
            for copies in [false, true] {
                let got = shot(hw, &own, swelling, &matrix, copies);
                let off = got.iter().zip(&lifted).filter(|(a, b)| a.abs_diff(**b) > 2);
                let (off, all) = (off.count(), got.len());
                assert!(off < all / 200, "gpu {hw}, {copies}: {off} of {all} off");
            }
            view.set(DebugView::Off);
            for copies in [false, true] {
                let got = shot(hw, &own, swelling, &matrix, copies);
                let off = got.iter().zip(&want).filter(|(a, b)| a.abs_diff(**b) > 6);
                let (off, all) = (off.count(), got.len());
                assert!(
                    off < all / 200,
                    "gpu {hw}, copies {copies}, linear {}: {off} of {all} off",
                    linear.is_some()
                );
                if painted {
                    // (Its last pixels blend with nothing: only the middle,
                    // risen, may pass before a few.)
                    let there: Vec<_> = (0..(W * H) as usize).filter(|i| on_border(*i)).collect();
                    let moved = |i: &&usize| {
                        let at = |img: &[u8]| px(img, **i as u32 % W, **i as u32 / W);
                        at(&got) != at(&rest)
                    };
                    let (n, moved) = (there.len(), there.iter().filter(moved).count());
                    assert!(n > 2000, "{n} pixels of the border");
                    assert!(
                        moved < n / 50,
                        "gpu {hw}: {moved} of the border's {n} moved"
                    );
                }
            }
        }
        assert!(most > 0.05, "{most}");
        matrix.m[1][3] += 0.05;
    }
}

/// A swelling piece whose rest is out of the view, and of a lamp's reach,
/// still shows its crests, and the lamp lights them.
#[test]
fn a_crest_is_drawn_and_lit_where_the_piece_at_rest_is_not() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let case = Case {
        liquid: Liquid {
            waves: LiquidWave::deep_water(1.5, 0.05),
            plane: LiquidPlane::Ground,
            ..busy()
        },
        shading: Shading::Gouraud,
        ..Case::new("crest", floor(WHITE), busy())
    };
    // The time of a crest over the piece.
    let l = case.liquid.quantized();
    let time = (0..400)
        .map(|i| i as f32 * 0.05)
        .max_by(|a, b| {
            let h = |t: f32| l.swell(t).sample(0.0, -3.2).0;
            h(*a).total_cmp(&h(*b))
        })
        .unwrap();
    assert!(l.swell(time).sample(0.0, -3.2).0 > 1.8);
    // Down to 2.5 m: the crest is at 2.9, the sphere at rest ends at 1.6, and
    // at 2.3 with the waves' height shrunk as the piece is.
    let lamp = LocalLight::point(Vec3::new(0.0, 3.3, -3.2), Color::WHITE, 0.8);
    // (The piece is flat: how thin it is changes nothing but the axes.)
    for (hw, thin) in [(true, 0.35), (false, 0.35), (true, 0.05), (false, 0.05)] {
        r.set_hw_tnl(hw);
        let mut shot = |lamps: &[LocalLight]| {
            case.begin(&mut r);
            r.set_local_lights(lamps);
            r.set_water(time, &[]);
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 3.6, 0.01),
                target: Vec3::new(0.0, 3.4, -1.0),
                fov_y: 30f32.to_radians(),
                ..Camera3::DEFAULT
            });
            let p = case.params(&mut r);
            // A small piece, whose sphere at rest is under the view.
            let mut at = moved(Vec3::new(0.0, 0.9, -3.2));
            (at.m[0][0], at.m[1][1], at.m[2][2]) = (0.35, thin, 0.35);
            r.draw_model_matrix(PIECE, &at, Material::VertexLit, &p);
            r.end_frame();
            r.read_offscreen()
        };
        let (dark, lit) = (shot(&[]), shot(&[lamp]));
        let clear = [CLEAR.r, CLEAR.g, CLEAR.b].map(i32::from);
        let count = |f: &dyn Fn(u32, u32) -> bool| (0..W * H).filter(|i| f(i % W, i / W)).count();
        let shown = count(&|x, y| px(&dark, x, y) != clear);
        assert!(shown > 200, "gpu {hw}, thin {thin}: {shown}");
        let lamplit = count(&|x, y| px(&dark, x, y) != px(&lit, x, y));
        assert!(lamplit > shown / 2, "gpu {hw}: {lamplit} of {shown} lit");
    }
    // Nor is it more than the crest's: lamps past it, a list to each copy,
    // are out of reach, so that all share one light set.
    for (hw, thin) in [(true, 0.35), (true, 0.05), (false, 0.05)] {
        r.set_hw_tnl(hw);
        case.begin(&mut r);
        r.set_water(time, &[]);
        let p = case.params(&mut r);
        let mut at = moved(Vec3::ZERO);
        (at.m[0][0], at.m[1][1], at.m[2][2]) = (0.35, thin, 0.35);
        for k in 0..35 {
            // The sphere ends at 0.7 + 2.2, the lamp starts at 4.
            let far = Vec3::new(0.0, 0.0, 5.0 + k as f32 * 0.01);
            r.set_local_lights(&[LocalLight::point(far, Color::WHITE, 1.0)]);
            r.draw_model_matrix(PIECE, &at, Material::VertexLit, &p);
        }
        r.end_frame();
        assert_eq!(r.frame_times().light_refused, 0, "gpu {hw}, thin {thin}");
    }
}

// --- goldens ---------------------------------------------------------------

/// Slime: round bubbles (G) between thin veins (R), and long drops (B).
fn slime_mask() -> Vec<u8> {
    const N: u32 = 128;
    let rnd = |x: i32, y: i32, k: u32| {
        let h = (x as u32)
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add((y as u32).wrapping_mul(0x85EB_CA77))
            .wrapping_add(k.wrapping_mul(0xC2B2_AE3D));
        let h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        ((h ^ (h >> 12)) & 0xFFFF) as f32 / 65535.0
    };
    // The nearest two points of a grid of one per cell, repeating.
    let near = |u: f32, v: f32, nx: i32, ny: i32, k: u32| {
        let (x, y) = (u * nx as f32, v * ny as f32);
        let mut best = [9.0f32; 2];
        for j in -1..=1 {
            for i in -1..=1 {
                let (cx, cy) = (x.floor() as i32 + i, y.floor() as i32 + j);
                let (wx, wy) = (cx.rem_euclid(nx), cy.rem_euclid(ny));
                let px = cx as f32 + 0.2 + 0.6 * rnd(wx, wy, k);
                let py = cy as f32 + 0.2 + 0.6 * rnd(wx, wy, k + 1);
                let d = (px - x).hypot(py - y);
                if d < best[0] {
                    best = [d, best[0]];
                } else if d < best[1] {
                    best[1] = d;
                }
            }
        }
        best
    };
    (0..N * N)
        .flat_map(|i| {
            let (u, v) = ((i % N) as f32 / N as f32, (i / N) as f32 / N as f32);
            let [a, b] = near(u, v, 5, 5, 1);
            let [c, _] = near(u, v, 16, 3, 7);
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            [
                q(1.0 - (b - a) * 3.5),
                q(1.1 - a * 1.3),
                q(1.2 - c * 1.8),
                255,
            ]
        })
        .collect()
}

const SLIME: SpriteId = SpriteId(0x2594);
const POOL: ModelId = ModelId(0x2595);

fn slime() -> Liquid {
    Liquid {
        mask: SLIME,
        painted: true,
        repeat: 1.0,
        speed: 0.25,
        deep: Color::rgb(28, 92, 34),
        mid: Color::rgb(66, 150, 40),
        light: Color::rgb(150, 210, 60),
        veins: 0.35,
        cuts: [Cut::new(0.42, 0.03), Cut::new(0.78, 0.03)],
        streaks: LiquidStreaks {
            color: Color::rgb(170, 225, 90),
            amount: 0.0,
            ..Liquid::DEFAULT.streaks
        },
        foam: LiquidFoam {
            color: Color::rgb(225, 245, 170),
            ..Liquid::DEFAULT.foam
        },
        relief: 0.5,
        ..Liquid::DEFAULT
    }
}

/// A grid of `nx` × `ny` cells over a corner and two sides, painted by its
/// place along them.
fn grid(o: Vec3, u: Vec3, v: Vec3, n: [u16; 2], paint: impl Fn(f32, f32) -> [f32; 4]) -> Vec<u8> {
    let normal = v.cross(u).normalized();
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut vertices = Vec::new();
    for j in 0..=n[1] {
        for i in 0..=n[0] {
            let (s, t) = (i as f32 / n[0] as f32, j as f32 / n[1] as f32);
            let [r, g, b, a] = paint(s, t).map(q);
            vertices.push(DynVertex {
                uv: Vec2::new(s * u.dot(u).sqrt(), t * v.dot(v).sqrt()),
                ..DynVertex::new(o + u * s + v * t, normal, Color::rgba(r, g, b, a))
            });
        }
    }
    let mut indices = Vec::new();
    for j in 0..n[1] {
        for i in 0..n[0] {
            let a = j * (n[0] + 1) + i;
            let (b, c, d) = (a + 1, a + n[0] + 2, a + n[0] + 1);
            indices.extend([a, c, b, a, d, c]);
        }
    }
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&vertices, &indices)
    };
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// The speed the liquid runs at, unchanged by the paint.
const OWN: f32 = 128.0 / 255.0;

/// `mesh` alone in a golden's frame, lit, both T&L paths against the file.
fn golden(name: &str, mesh: Vec<u8>, liquid: Liquid, cam: Camera3, gloss: u8) {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.upload_sprite(SLIME, 128, 128, &slime_mask());
    r.upload_mesh(POOL, mesh);
    let light = Light {
        dir: Vec3::new(0.35, -0.8, -0.3),
        ambient: 0.45,
        ..DEFAULT_LIGHT
    };
    let lamp = LocalLight::point(Vec3::new(-1.4, 0.8, 0.6), Color::rgb(255, 170, 90), 2.4);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |lamps: &[LocalLight]| {
            r.begin_frame(CLEAR);
            r.set_camera(&cam);
            r.set_light(&light);
            r.set_local_lights(lamps);
            r.set_water(4.0, &[]);
            let base = ModelParams {
                gloss,
                ..ModelParams::DEFAULT
            };
            let p = LiquidSurface {
                liquid,
                tint: Color::WHITE,
                emissive: Color::BLACK,
            }
            .over(&mut r, &base);
            r.draw_model_matrix(POOL, &Mat34::IDENTITY, Material::VertexLit, &p);
            r.end_frame();
            r.read_offscreen()
        };
        let img = shot(&[lamp]);
        assert!(diff(&img, &shot(&[])).0 > 0.5, "the lamp reaches it");
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/golden/pc")
            .join(format!("{name}.png"));
        if std::env::var("TRINO_BLESS").is_ok() {
            if hw {
                write_png(&path, &img);
            }
            continue;
        }
        save(name, &img);
        let mut reader = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&path).expect("the golden: run with TRINO_BLESS=1"),
        ))
        .read_info()
        .unwrap();
        let mut want = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut want).unwrap();
        assert_eq!(want.len(), img.len());
        // A hard tone's edge falls a pixel aside on another GPU.
        let bad = img
            .iter()
            .zip(&want)
            .filter(|(a, b)| a.abs_diff(**b) > 6)
            .count();
        assert!(
            bad < img.len() / 200,
            "{name} (gpu {hw}): {bad} channels off; see target/evidence/liquid"
        );
    }
}

#[test]
fn a_pool_matches_its_golden() {
    // Foam where the pool meets its rim, stirred in the middle.
    let mesh = grid(
        Vec3::new(-2.0, 0.0, -1.5),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 3.0),
        [24, 18],
        |s, t| {
            let edge = s.min(1.0 - s) * 4.0;
            let edge = edge.min(t.min(1.0 - t) * 3.0);
            let mid = (s - 0.62).hypot(t - 0.55);
            [1.0 - edge / 0.35, 1.0 - mid / 0.22, OWN, 1.0]
        },
    );
    let cam = Camera3 {
        eye: Vec3::new(0.0, 2.6, 2.7),
        target: Vec3::new(0.0, -0.2, 0.0),
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    };
    golden("liquid_pool", mesh, slime(), cam, 170);
}

#[test]
fn a_chute_that_speeds_up_matches_its_golden() {
    // Calm at the top, twice the liquid's speed at the bottom.
    let mesh = grid(
        Vec3::new(-1.6, 1.2, -1.4),
        Vec3::new(3.2, 0.0, 0.0),
        Vec3::new(0.0, -1.6, 2.6),
        [12, 24],
        |s, t| {
            let edge = s.min(1.0 - s) * 3.2;
            [1.0 - edge / 0.3, t * 0.5, OWN * (0.4 + 1.5 * t), 1.0]
        },
    );
    let liquid = Liquid {
        streaks: LiquidStreaks {
            amount: 0.9,
            ..slime().streaks
        },
        speed: -0.4,
        ..slime()
    };
    let cam = Camera3 {
        eye: Vec3::new(0.3, 2.0, 3.2),
        target: Vec3::new(0.0, 0.2, -0.1),
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    };
    golden("liquid_chute", mesh, liquid, cam, 90);
}

#[test]
fn a_fall_with_a_torn_end_matches_its_golden() {
    // Whole down to its last third, then gone in rags, drops first.
    let mesh = grid(
        Vec3::new(-1.3, 2.0, 0.0),
        Vec3::new(2.6, 0.0, 0.0),
        Vec3::new(0.0, -2.8, 0.25),
        [10, 24],
        |s, t| {
            let edge = s.min(1.0 - s) * 2.6;
            let end = ((1.0 - t) / 0.45).min(1.0);
            let side = (edge / 0.25).min(1.0) * 0.4 + 0.6;
            [(1.0 - end) * 0.7, 0.2, OWN, end * side]
        },
    );
    let liquid = Liquid {
        streaks: LiquidStreaks {
            amount: 1.0,
            ..slime().streaks
        },
        tear: [0.9, 0.35],
        speed: -0.6,
        ..slime()
    };
    let cam = Camera3 {
        eye: Vec3::new(0.6, 0.9, 3.9),
        target: Vec3::new(0.0, 0.6, 0.0),
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    };
    golden("liquid_fall", mesh, liquid, cam, 90);
}

/// `cargo test --release -p trino-platform-pc --test liquid bench -- --ignored
/// --nocapture`: 300 pieces of 1,333 vertices each, about 400 thousand in a
/// 1080p frame, as a liquid and as the plain draw it stands for.
#[test]
#[ignore = "a benchmark: run in release with --nocapture"]
fn bench_300_pieces_of_400_thousand_vertices() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // The GPU's timer runs for dynamic resolution: on, held at full size.
    r.apply_quality(&QualitySettings {
        dynamic_resolution: Some(DynRes {
            target_us: 1_000_000,
            min_scale: 1.0,
            max_scale: 1.0,
        }),
        ..QualitySettings::fixed(QualityPreset::High)
    });
    assert!(r.has_gpu_timer(), "the adapter times no frames");
    r.set_internal_size(1920, 1080);
    r.upload_sprite(SLIME, 128, 128, &slime_mask());
    // 43 x 31 vertices each.
    let paint = |s: f32, t: f32| {
        let edge = s.min(1.0 - s).min(t.min(1.0 - t)) * 6.0;
        [1.0 - edge, 0.3 * s, OWN, 1.0]
    };
    let torn = |s: f32, t: f32| {
        let [r, g, b, _] = paint(s, t);
        [r, g, b, 1.6 * (1.0 - t)]
    };
    let side = [Vec3::new(1.9, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.9)];
    let ids: Vec<ModelId> = (0..300).map(|i| ModelId(0x2600 + i)).collect();
    let cam = Camera3 {
        eye: Vec3::new(0.0, 14.0, 19.0),
        target: Vec3::new(0.0, 0.0, 1.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let lamps: Vec<LocalLight> = (0..4)
        .map(|i| {
            let at = Vec3::new(i as f32 * 8.0 - 12.0, 1.5, 0.0);
            LocalLight::point(at, Color::rgb(255, 180, 100), 7.0)
        })
        .collect();
    println!("| 300 pieces, 1080p | vertices | submit ms (CPU) | GPU ms |");
    println!("|---|---|---|---|");
    let swelling = Liquid {
        waves: LiquidWave::deep_water(0.05, 0.3),
        ..slime()
    };
    let cases = [
        ("plain", false, false, None),
        ("plain, linear light and lamps", false, true, None),
        ("liquid", false, false, Some(slime())),
        ("liquid, swell", false, false, Some(swelling)),
        ("liquid, linear light and lamps", false, true, Some(slime())),
        (
            "liquid, torn, linear light and lamps",
            true,
            true,
            Some(swelling),
        ),
    ];
    for (name, cut, rich, liquid) in cases {
        for id in &ids {
            let o = Vec3::new(-0.95, 0.0, -0.95);
            let mesh = if cut {
                grid(o, side[0], side[1], [42, 30], torn)
            } else {
                grid(o, side[0], side[1], [42, 30], paint)
            };
            r.upload_mesh(*id, mesh);
        }
        let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
        for f in 0..90 {
            let t = std::time::Instant::now();
            r.begin_frame(CLEAR);
            r.set_camera(&cam);
            r.set_linear_light(rich.then_some(&LINEAR));
            r.set_local_lights(if rich { &lamps } else { &[] });
            r.set_water(f as f32 / 60.0, &[]);
            let base = ModelParams {
                gloss: if rich { 120 } else { 0 },
                ..ModelParams::DEFAULT
            };
            let p = match liquid {
                Some(liquid) => LiquidSurface {
                    liquid,
                    tint: Color::WHITE,
                    emissive: Color::BLACK,
                }
                .over(&mut r, &base),
                None => base,
            };
            for (i, id) in ids.iter().enumerate() {
                let at = Vec3::new(
                    (i % 20) as f32 * 2.0 - 19.0,
                    0.0,
                    (i / 20) as f32 * 2.0 - 14.0,
                );
                r.draw_model_matrix(*id, &moved(at), Material::VertexLit, &p);
            }
            r.end_frame();
            let submitted = t.elapsed().as_secs_f64() * 1e3;
            r.wait_gpu();
            if f >= 30 {
                cpu.push(submitted);
                gpu.push(r.gpu_frame_us() as f64 / 1e3);
            }
        }
        assert_eq!(r.stats().tnl.pc_gpu_draws, 300, "{name}");
        assert_eq!(r.render_scale(), 1.0, "{name}");
        cpu.sort_by(f64::total_cmp);
        gpu.sort_by(f64::total_cmp);
        println!(
            "| {name} | {} | {:.2} | {:.2} |",
            300 * 43 * 31,
            cpu[cpu.len() / 2],
            gpu[gpu.len() / 2]
        );
    }
}
