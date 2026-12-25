//! Stylized liquids (issue #259, ADR 0073) on the PC renderer against
//! `trino_core::liquid`: a ray through each pixel's center finds the point
//! of a flat piece it shows, the mask is read there as the GPU's sampler
//! reads it, and the core says the color. Both T&L paths, with the base
//! light and the linear tier, unlit and lit, with lamps, highlights, fog and
//! the sun's shadow; every plane, painted and not. Then what a liquid shares
//! with other draws: instances, tint alpha, the tables, a mask not loaded.
//!
//! Evidence: `target/evidence/liquid/`. GPU-gated like the goldens.

use std::path::PathBuf;

use trino_core::layers::Texel;
use trino_core::liquid::LiquidVertex;
use trino_core::lit::{self, Ambient, LinearLight, LinearScene, LinearSurface};
use trino_core::math3d;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    Color, Cut, DEFAULT_LIGHT, DynVertex, DynamicMesh, Fog, Instance, LayersId, Liquid, LiquidFoam,
    LiquidPlane, LiquidStreaks, LiquidSurface, LocalLight, Mat34, Material, ModelId, ModelParams,
    Renderer, Shading, ShadowCast, ShadowSettings, SpriteId, Transform3, Vec2, Vec3,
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
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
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

    /// What the core says a pixel shows (0..=255), `visible` of the sun
    /// reaching it.
    fn pixel(&self, m: &[u8], x: u32, y: u32, visible: f32) -> Option<[f32; 3]> {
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
        if s.min(t) < 0.01 || s.max(t) > 0.99 {
            return None;
        }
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
        let z = view.transform_point(p).z;
        if let Some(linear) = self.linear.as_ref().filter(|_| lit_draw) {
            let c = l.color(&mix, true);
            let c = Vec3::new(c[0], c[1], c[2]);
            let byte = |v: f32| (v * 255.0 + 0.5) as u8;
            let vertex = lit::linear(Color::rgb(byte(own.x), byte(own.y), byte(own.z)));
            let shade = |normal: Vec3, gloss: f32| {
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
            let sum = shade(n, 0.0) + shade(nh, gloss) - shade(nh, 0.0);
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
                out = out + Vec3::new(s, s, s);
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

    /// The whole picture against the core, `visible` of the sun everywhere.
    fn check(&self, img: &[u8], path: &str, tolerance: f32) {
        let m = mask();
        let (mut n, mut sum, mut worst) = (0u32, 0.0f32, (0.0f32, String::new()));
        let (mut lo, mut hi) = ([255.0f32; 3], [0.0f32; 3]);
        for y in 0..H {
            for x in 0..W {
                let Some(want) = self.pixel(&m, x, y, 1.0) else {
                    continue;
                };
                let i = ((y * W + x) * 4) as usize;
                n += 1;
                for c in 0..3 {
                    let d = (img[i + c] as f32 - want[c]).abs();
                    sum += d;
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
        assert!(
            worst.0 <= tolerance && mean < 0.75,
            "{} ({path}): mean {mean}, max {} at {}",
            self.name,
            worst.0, worst.1
        );
    }
}

fn save(name: &str, rgba: &[u8]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/liquid")
        .join(format!("{name}.png"));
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
