//! Bands of light (issue #400, ADR 0115) on the PC renderer. A ray through
//! each pixel's center finds what a flat piece with bent normals shows, and
//! the core's `Ramp` says its color from a diffuse summed by hand here: both
//! T&L paths, the base light and the linear tier, lamps, fog, the sun's
//! shadow, a bias per vertex. Then the GPU path against the CPU path for
//! everything a banded draw shares with others, and that a frame without a
//! toon surface is the one it was.
//!
//! Evidence: `target/evidence/toon/`. GPU-gated like the goldens.

use std::path::PathBuf;

use trino_asset_pipeline::model::{ClipData, JointData, MeshData, SkeletonData, SubmeshData, Trs};
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::access::{Outline, draw_outlined};
use trino_core::lit::{self, LinearBlend, LinearLight};
use trino_core::math3d;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AnimRef, Blend, ClipId, Color, DEFAULT_LIGHT, DynVertex, DynamicMesh, EmissiveStrength, Fog,
    HullOutline, Instance, LocalLight, Mat34, Material, ModelId, ModelParams, OutlineWidth,
    PostSettings, PrecompileRequest, Ramp, RampBias, Renderer, Shading, ShadowCast, ShadowSettings,
    SpriteId, SubmeshSurface, ToonSurface, Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const PIECE: ModelId = ModelId(0x4001);
const FLOOR: ModelId = ModelId(0x4002);
const ROOF: ModelId = ModelId(0x4003);
const RIG: ModelId = ModelId(0x4004);
const BALL: ModelId = ModelId(0x4005);
const TILES: SpriteId = SpriteId(0x4010);
const HOLES: SpriteId = SpriteId(0x4011);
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
            if profile.is_native() {
                r.set_internal_size(W, H);
            }
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

/// Against `tests/golden/pc/<name>.png` (`TRINO_BLESS=1` rewrites it).
fn golden(r: &PcRenderer, img: &[u8], name: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/pc");
    let path = dir.join(format!("{name}.png"));
    let (w, h) = r.internal_size();
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, w, h, img);
        return;
    }
    assert!(path.exists(), "missing {}: bless it", path.display());
    let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), (w, h));
    let off = (img.iter().zip(&want)).filter(|(a, b)| a.abs_diff(**b) > 3);
    let bad = off.count();
    if bad > 400 {
        write_png(&dir.join(format!("actual/{name}.png")), w, h, img);
        panic!("{name}: {bad} channel values are over 3 off");
    }
}

fn evidence(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/toon");
    write_png(&dir.join(format!("{name}.png")), w, h, rgba);
}

fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut enc = enc.write_header().unwrap();
    enc.write_image_data(rgba).unwrap();
}

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    Transform3 {
        position: Vec3::new(x, y, z),
        ..Transform3::default()
    }
    .matrix()
}

// --- a piece whose light goes from dark to bright ---------------------------

/// Half the piece's sides.
const HALF: Vec2 = Vec2::new(1.5, 0.9);
/// How far its normals lean, along x, at its sides.
const LEAN: f32 = 1.6;
const COLOR: Color = Color::rgb(210, 170, 120);

/// The normal `s` (0..=1) across the piece, before it is made unit length.
fn lean(s: f32) -> Vec3 {
    Vec3::new((s * 2.0 - 1.0) * LEAN, 1.0, 0.0)
}

/// The ramp's bias byte at the near and the far side (`t` 0 and 1).
const BIAS: [u8; 2] = [96, 168];

/// Flat, 3 x 1.8 m on the ground, in strips whose normals bend along x (each
/// strip's are linear between its sides); `biased`: a `TOON` section too.
fn piece(biased: bool) -> Vec<u8> {
    let mut d = MeshData::default();
    for (s, t) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let n = lean(s);
        d.positions
            .push([(s * 2.0 - 1.0) * HALF.x, 0.0, (t * 2.0 - 1.0) * HALF.y]);
        // (Not unit length: what is between two of them is `lean` then.)
        d.normals.push([n.x, n.y, n.z]);
        d.colors.push([COLOR.r, COLOR.g, COLOR.b, 255]);
        if biased {
            d.toon_attrs.push([BIAS[t as usize], 255]);
        }
    }
    d.indices = vec![0, 2, 1, 1, 2, 3];
    d.encode().unwrap()
}

/// A flat square of `side` m around the origin, `y` up.
/// (In tiles of a meter: the fog is per vertex, on both paths.)
fn slab(side: u32, y: f32) -> Vec<u8> {
    let mut d = MeshData::default();
    let row = side + 1;
    for i in 0..row * row {
        let at = |k: u32| k as f32 - side as f32 * 0.5;
        d.positions.push([at(i % row), y, at(i / row)]);
        d.normals.push([0.0, 1.0, 0.0]);
        d.colors.push([COLOR.r, COLOR.g, COLOR.b, 255]);
    }
    for i in (0..side * row).filter(|i| i % row != side) {
        let q = [i, i + 1, i + row, i + row + 1];
        d.indices.extend([q[0], q[2], q[1], q[1], q[2], q[3]]);
    }
    d.encode().unwrap()
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.1, 2.2, -0.9),
        target: Vec3::ZERO,
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

/// Where the ray through a pixel's center meets the ground, and how deep.
fn ground(x: u32, y: u32) -> (Vec3, f32) {
    let cam = camera();
    let view = cam.view();
    let half = cam.fov_y * 0.5;
    let focal = math3d::cos(half) / math3d::sin(half) * H as f32 * 0.5;
    let row = |i: usize| Vec3::new(view.m[i][0], view.m[i][1], view.m[i][2]);
    let d = row(0) * ((x as f32 + 0.5 - W as f32 * 0.5) / focal)
        + row(1) * ((H as f32 * 0.5 - y as f32 - 0.5) / focal)
        + row(2);
    // (`d` is one deep: its length along the view's axis is the depth.)
    let k = -cam.eye.y / d.y;
    (cam.eye + d * k, k)
}

#[derive(Clone)]
struct Case {
    name: &'static str,
    ramp: Ramp,
    biased: bool,
    light: Light,
    linear: Option<LinearLight>,
    lamps: Vec<LocalLight>,
    tint: Color,
    emissive: Color,
    strength: EmissiveStrength,
}

fn sun() -> Light {
    Light {
        dir: Vec3::new(-0.75, -0.65, 0.1),
        ..DEFAULT_LIGHT
    }
}

fn lamps() -> Vec<LocalLight> {
    vec![
        LocalLight::point(Vec3::new(-0.7, 0.6, 0.2), Color::rgb(255, 180, 90), 1.6),
        LocalLight {
            intensity: 0.7,
            ..LocalLight::point(Vec3::new(0.2, 0.5, -0.5), Color::rgb(120, 160, 255), 1.2)
        },
    ]
}

impl Case {
    fn new(name: &'static str, ramp: Ramp) -> Case {
        Case {
            name,
            ramp,
            biased: false,
            light: sun(),
            linear: None,
            lamps: Vec::new(),
            tint: Color::WHITE,
            emissive: Color::BLACK,
            strength: EmissiveStrength::ONE,
        }
    }

    fn params(&self, r: &mut PcRenderer) -> ModelParams {
        let base = ModelParams {
            tint: self.tint,
            emissive: self.emissive,
            emissive_strength: self.strength,
            ..ModelParams::DEFAULT
        };
        ToonSurface::with_ramp(self.ramp).over(r, &base)
    }

    fn draw(&self, r: &mut PcRenderer) -> Vec<u8> {
        r.upload_mesh(PIECE, piece(self.biased));
        r.begin_frame(CLEAR);
        r.set_camera(&camera());
        r.set_light(&self.light);
        r.set_linear_light(self.linear.as_ref());
        r.set_local_lights(&self.lamps);
        let p = self.params(r);
        assert!(!p.layers.is_none(), "{}: the PC has bands", self.name);
        r.draw_model_matrix(PIECE, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        r.read_offscreen()
    }

    /// The sun's and the lamps' diffuse at `p`, summed.
    fn diffuse(&self, p: Vec3, n: Vec3) -> f32 {
        let mut sum = n.dot(self.light.dir.normalized() * -1.0).max(0.0);
        for l in &self.lamps {
            let to = l.pos - p;
            let d2 = to.dot(to);
            let q = 1.0 - d2 / (l.radius * l.radius);
            if q > 0.0 {
                let brightest = l.color.r.max(l.color.g).max(l.color.b) as f32 / 255.0;
                let ndl = n.dot(to.normalized()).max(0.0);
                sum += q * q * ndl * brightest * l.intensity;
            }
        }
        sum
    }

    /// What the core says a pixel shows (0..=255); `None` off the piece.
    fn pixel(&self, x: u32, y: u32) -> Option<[f32; 3]> {
        let (p, z) = ground(x, y);
        let (s, t) = ((p.x / HALF.x + 1.0) * 0.5, (p.z / HALF.y + 1.0) * 0.5);
        if s.min(t) < 0.01 || s.max(t) > 0.99 {
            return None;
        }
        let diffuse = self.diffuse(p, lean(s).normalized());
        let bias = if self.biased {
            Ramp::bias_from_byte(BIAS[0]) * (1.0 - t) + Ramp::bias_from_byte(BIAS[1]) * t
        } else {
            0.0
        };
        let unit = |c: Color| [c.r, c.g, c.b].map(|c| c as f32 / 255.0);
        let (base, tint, glow) = (unit(COLOR), unit(self.tint), unit(self.emissive));
        let k = self.strength.get();
        let fog = &self.light.fog;
        let f = if fog.enabled() {
            ((z - fog.near) / (fog.far - fog.near)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fogged =
            |c: [f32; 3], to: [f32; 3]| core::array::from_fn(|i| c[i] + (to[i] - c[i]) * f);
        let out: [f32; 3] = if self.linear.is_some() {
            let dec = |c: [f32; 3]| c.map(trino_core::post::decode);
            let (b, t) = (dec(base), dec(tint));
            let banded =
                (self.ramp).shade_linear(core::array::from_fn(|i| b[i] * t[i]), diffuse, bias);
            let g = dec(glow.map(|g| g * k));
            let lit = core::array::from_fn(|i| banded[i] + g[i]);
            let fog = lit::linear(fog.color);
            fogged(lit, [fog.x, fog.y, fog.z]).map(|c| trino_core::post::encode(c.min(1.0)))
        } else {
            let color = core::array::from_fn(|i| base[i] * tint[i]);
            let banded = self.ramp.shade_biased(color, diffuse, bias);
            fogged(
                core::array::from_fn(|i| banded[i] + glow[i] * k),
                unit(fog.color),
            )
        };
        Some(out.map(|c| c.clamp(0.0, 1.0) * 255.0))
    }

    /// Both paths' frames within 2/255 of the core, but for the few pixels
    /// a hard step may fall in either way.
    fn check(&self, r: &mut PcRenderer) {
        for on_gpu in [true, false] {
            r.set_hw_tnl(on_gpu);
            let got = self.draw(r);
            assert_eq!(r.stats().tnl.pc_gpu_draws, on_gpu as u32, "{}", self.name);
            let path = if on_gpu { "gpu" } else { "cpu" };
            evidence(&format!("{}_{path}", self.name), W, H, &got);
            let (mut n, mut worst, mut sides) = (0, (0.0f32, 0, 0), [0u32; 2]);
            for (i, g) in got.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i as u32 % W, i as u32 / W);
                let Some(want) = self.pixel(x, y) else {
                    continue;
                };
                let off = (0..3)
                    .map(|c| (g[c] as f32 - want[c]).abs())
                    .fold(0.0, f32::max);
                if off > worst.0 {
                    worst = (off, x, y);
                }
                let (p, _) = ground(x, y);
                let d = self.diffuse(p, lean((p.x / HALF.x + 1.0) * 0.5).normalized());
                sides[(d > self.ramp.at) as usize] += 1;
                n += 1;
            }
            assert!(n > 15_000, "{} {path}: {n} pixels compared", self.name);
            assert!(
                sides[0].min(sides[1]) > 1500,
                "{}: both bands show {sides:?}",
                self.name
            );
            assert!(
                worst.0 <= 2.0,
                "{} {path}: {worst:?} off the core",
                self.name
            );
        }
        r.set_hw_tnl(true);
    }
}

fn cases() -> Vec<Case> {
    let soft = Ramp {
        soft: 0.12,
        ..Ramp::DEFAULT
    };
    let fog = Light {
        fog: Fog {
            color: Color::rgb(90, 120, 170),
            near: 1.6,
            far: 3.4,
        },
        ..sun()
    };
    vec![
        Case::new("plain", soft),
        Case {
            biased: true,
            ..Case::new(
                "bias",
                Ramp {
                    bias: RampBias::Vertex,
                    ..soft
                },
            )
        },
        // (The attributes are there, the ramp doesn't ask for them.)
        Case {
            biased: true,
            ..Case::new("bias_off", soft)
        },
        Case {
            lamps: lamps(),
            ..Case::new("lamps", soft)
        },
        Case {
            light: fog,
            ..Case::new("fog", soft)
        },
        Case {
            light: fog,
            lamps: lamps(),
            biased: true,
            tint: Color::rgb(230, 200, 255),
            emissive: Color::rgb(30, 60, 20),
            strength: EmissiveStrength::new(1.5),
            ..Case::new(
                "all",
                Ramp {
                    shade: Color::rgb(90, 110, 180),
                    at: 0.6,
                    soft: 0.15,
                    bias: RampBias::Vertex,
                },
            )
        },
    ]
}

/// The base light: both paths are the core's bands.
#[test]
fn both_paths_draw_the_cores_bands() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for case in cases() {
        case.check(&mut r);
    }
}

/// The linear tier: the shade meets the color in linear light.
#[test]
fn both_paths_draw_the_cores_bands_in_linear_light() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for case in cases() {
        let linear = LinearLight::from_light(&case.light);
        Case {
            linear: Some(linear),
            ..case
        }
        .check(&mut r);
    }
}

// --- one edge ---------------------------------------------------------------

/// The sun's shadow and a lamp's light are summed before the ramp cuts them:
/// where they meet a floor shows two tones and nothing between, or beside.
#[test]
fn a_shadow_and_a_lamp_meet_in_one_edge() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let ramp = Ramp {
        at: 0.7,
        soft: 0.0,
        ..Ramp::DEFAULT
    };
    let light = Light {
        dir: Vec3::new(-0.35, -1.0, 0.0),
        ..DEFAULT_LIGHT
    };
    let lamp = LocalLight::point(Vec3::new(-0.2, 0.5, 0.1), Color::WHITE, 1.8);
    r.upload_mesh(FLOOR, slab(8, 0.0));
    r.upload_mesh(ROOF, slab(2, 0.0));
    // (Over the camera's head: only its shadow is in the picture.)
    let roof = at(0.2, 3.0, 0.0);
    let mut draw = |on_gpu, roofed: bool, lit: bool| {
        r.set_hw_tnl(on_gpu);
        r.begin_frame(CLEAR);
        r.set_camera(&camera());
        r.set_light(&light);
        r.set_linear_light(Some(&LinearLight::from_light(&light)));
        r.set_shadows(Some(&ShadowSettings {
            map_size: 1024,
            distance: 12.0,
            ..ShadowSettings::DEFAULT
        }));
        r.set_local_lights(if lit {
            std::slice::from_ref(&lamp)
        } else {
            &[]
        });
        let p = ToonSurface::with_ramp(ramp).over(&mut r, &ModelParams::DEFAULT);
        r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, Material::VertexLit, &p);
        if roofed {
            let casts = ModelParams {
                shadow: ShadowCast::Mesh,
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(ROOF, &roof, Material::VertexLit, &casts);
        }
        r.end_frame();
        r.read_offscreen()
    };
    let unit = [COLOR.r, COLOR.g, COLOR.b].map(|c| trino_core::post::decode(c as f32 / 255.0));
    let tone = |diffuse: f32| {
        ramp.shade_linear(unit, diffuse, 0.0)
            .map(|c| trino_core::post::encode(c) * 255.0)
    };
    let tones = [tone(0.0), tone(1.0)];
    // How many pixels are the shade's, the color's and no band's.
    let count = |img: &[u8]| {
        let mut n = [0u32; 3];
        for px in img.as_chunks::<4>().0 {
            let is = |t: &[f32; 3]| (0..3).all(|c| (px[c] as f32 - t[c]).abs() <= 2.0);
            n[tones.iter().position(is).unwrap_or(2)] += 1;
        }
        n
    };
    for on_gpu in [true, false] {
        let open = count(&draw(on_gpu, false, false));
        let shadow = count(&draw(on_gpu, true, false));
        let img = draw(on_gpu, true, true);
        evidence(
            &format!("one_edge_{}", if on_gpu { "gpu" } else { "cpu" }),
            W,
            H,
            &img,
        );
        let both = count(&img);
        println!("{open:?} {shadow:?} {both:?}");
        assert_eq!(open, [0, W * H, 0], "the sun alone lights it all");
        assert!(shadow[0] > 15_000 && shadow[1] > 5_000, "{shadow:?}");
        assert!(both[0] > 2_000 && both[0] + 2_000 < shadow[0], "{both:?}");
        assert_eq!([shadow[2], both[2]], [0; 2], "a tone of neither band");
    }
}

// --- the GPU path against the CPU's, and the rest of a frame ----------------

/// A round thing with UVs (`toon`: a bias that falls from its top down).
fn ball(toon: bool) -> Vec<u8> {
    let (rows, sides) = (16usize, 24usize);
    let mut d = MeshData::default();
    for i in 0..=rows {
        let (a, v) = (
            std::f32::consts::PI * i as f32 / rows as f32,
            i as f32 / rows as f32,
        );
        for k in 0..=sides {
            let u = k as f32 / sides as f32;
            let b = std::f32::consts::TAU * u;
            let n = [a.sin() * b.cos(), a.cos(), a.sin() * b.sin()];
            d.positions.push(n.map(|c| c * 0.5));
            d.normals.push(n);
            d.colors.push([230, 190, 160, 255]);
            d.uvs.push([u * 4.0, v * 2.0]);
            if toon {
                d.toon_attrs.push([(170.0 - 90.0 * v) as u8, 255]);
            }
        }
    }
    let at = |i: usize, k: usize| (i * (sides + 1) + k) as u32;
    for i in 0..rows {
        for k in 0..sides {
            let q = [at(i, k), at(i, k + 1), at(i + 1, k), at(i + 1, k + 1)];
            d.indices.extend([q[0], q[1], q[2], q[1], q[3], q[2]]);
        }
    }
    d.encode().unwrap()
}

/// Two tones of texels; `holes`: one of them has none.
fn checks(holes: bool) -> Vec<u8> {
    (0..64)
        .flat_map(|i| match (i % 8 / 4 + i / 32) % 2 {
            0 => [255, 255, 255, 255],
            _ => [150, 170, 190, if holes { 0 } else { 255 }],
        })
        .collect()
}

fn upload(r: &mut PcRenderer) {
    r.upload_mesh(BALL, ball(true));
    r.upload_mesh(FLOOR, slab(12, -0.6));
    let rig = chain(6, 24, 14, 1.8, Binding::Two, 12);
    r.upload_mesh(RIG, rig.encode().unwrap());
    r.upload_sprite(TILES, 8, 8, &checks(false));
    r.upload_sprite(HOLES, 8, 8, &checks(true));
}

/// How a frame of [`mixed`] is lit and finished.
#[derive(Clone, Copy, Default, Debug)]
struct Look {
    linear: bool,
    lamps: bool,
    fog: bool,
    post: bool,
    blend: bool,
}

const SKIN: Ramp = Ramp {
    bias: RampBias::Vertex,
    ..Ramp::DEFAULT
};

/// Banded draws of every kind that other draws come in (`ramp`: `None` for
/// the same frame without bands).
fn mixed(r: &mut PcRenderer, look: Look, ramp: Option<Ramp>) -> Vec<u8> {
    let light = Light {
        dir: Vec3::new(-0.6, -0.7, 0.5),
        fog: if look.fog {
            Fog {
                color: Color::rgb(90, 120, 170),
                near: 3.0,
                far: 9.0,
            }
        } else {
            DEFAULT_LIGHT.fog
        },
        ..DEFAULT_LIGHT
    };
    r.begin_frame(Color::rgb(70, 90, 120));
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 1.4, -5.0),
        target: Vec3::new(0.0, 0.3, 0.0),
        ..Camera3::DEFAULT
    });
    r.set_light(&light);
    if look.linear {
        r.set_linear_light(Some(&LinearLight::from_light(&light)));
    }
    if look.blend {
        r.set_linear_blend(Some(&LinearBlend {
            scene: true,
            ..LinearBlend::OFF
        }));
    }
    if look.post {
        r.set_post(Some(&PostSettings::default()));
    }
    if look.lamps {
        r.set_local_lights(&[
            LocalLight::point(Vec3::new(-1.0, 1.0, -1.5), Color::rgb(255, 170, 90), 3.0),
            LocalLight::point(Vec3::new(1.6, 0.4, -1.0), Color::rgb(90, 140, 255), 2.0),
        ]);
    }
    let base = ModelParams::DEFAULT;
    let on = |r: &mut PcRenderer, p: ModelParams| match ramp {
        Some(ramp) => ToonSurface::with_ramp(ramp).over(r, &p),
        None => p,
    };
    let vl = Material::VertexLit;
    let p = on(r, base);
    r.draw_model_matrix(FLOOR, &Mat34::IDENTITY, vl, &p);
    let anim = Some(AnimRef::new(ClipId(0), 0.35));
    let p = on(r, ModelParams { anim, ..base });
    r.draw_model_matrix(RIG, &at(0.0, -0.6, 0.6), vl, &p);
    let tint = Color::rgb(255, 210, 200);
    let row = [
        ModelParams {
            texture: Some(TILES),
            ..base
        },
        ModelParams {
            gloss: 180,
            metal: 120,
            ..base
        },
        ModelParams {
            emissive: Color::rgb(60, 20, 0),
            emissive_strength: EmissiveStrength::new(1.5),
            tint,
            ..base
        },
        ModelParams {
            shading: Shading::Flat,
            double_sided: true,
            ..base
        },
        ModelParams {
            shading: Shading::Unlit,
            tint,
            ..base
        },
    ];
    for (i, p) in row.into_iter().enumerate() {
        let p = on(r, p);
        r.draw_model_matrix(BALL, &at(i as f32 * 1.1 - 2.2, 1.2, 0.5), vl, &p);
    }
    r.set_alpha_cutoff(Some(0.5));
    let holes = ModelParams {
        texture: Some(HOLES),
        double_sided: true,
        ..base
    };
    let p = on(r, holes);
    r.draw_model_matrix(BALL, &at(-2.2, 0.1, 0.0), vl, &p);
    r.set_alpha_cutoff(None);
    r.set_back_faces(true);
    let p = on(r, base);
    r.draw_model_matrix(BALL, &at(-1.1, 0.1, 0.0), vl, &p);
    r.set_back_faces(false);
    // Stretched, and mirrored.
    let mut m = at(1.1, 0.1, 0.0);
    (m.m[0][0], m.m[1][1]) = (-0.7, 1.4);
    r.draw_model_matrix(BALL, &m, vl, &p);
    // Vertices the game wrote.
    let up = Vec3::new(0.4, 0.8, -0.4).normalized();
    let v = [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)]
        .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), up, Color::rgb(200, 120, 90)));
    r.draw_mesh(
        &DynamicMesh::new(&v, &[0, 2, 1, 1, 2, 3]),
        &at(2.2, 0.1, 0.0),
        &ModelParams {
            double_sided: true,
            ..p
        },
    );
    // What blends, last.
    let clear = Color::rgba(180, 255, 200, 150);
    for (i, blend) in [Blend::Alpha, Blend::Add, Blend::Multiply]
        .into_iter()
        .enumerate()
    {
        let p = ModelParams {
            blend,
            tint: clear,
            ..base
        };
        let p = on(r, p);
        r.draw_model_matrix(BALL, &at(i as f32 * 1.1 - 1.1, 0.4, -1.4), vl, &p);
    }
    r.end_frame();
    r.read_offscreen()
}

fn looks() -> Vec<(&'static str, Look)> {
    let base = Look::default();
    let all = Look {
        lamps: true,
        fog: true,
        ..base
    };
    vec![
        ("base", base),
        ("base_all", all),
        ("base_post", Look { post: true, ..all }),
        ("base_blend", Look { blend: true, ..all }),
        (
            "base_blend_post",
            Look {
                post: true,
                blend: true,
                ..all
            },
        ),
        (
            "linear",
            Look {
                linear: true,
                ..base
            },
        ),
        (
            "linear_all",
            Look {
                linear: true,
                ..all
            },
        ),
        (
            "linear_post",
            Look {
                linear: true,
                post: true,
                ..all
            },
        ),
        (
            "linear_blend_post",
            Look {
                linear: true,
                post: true,
                blend: true,
                ..all
            },
        ),
    ]
}

/// What banded draws share with others (textures, gloss, poses, flat faces,
/// holes, mirrors, meshes of the game's, blending) under every kind of frame.
#[test]
fn the_paths_agree_on_every_kind_of_draw() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r);
    for ms in [false, true] {
        r.set_msaa(ms);
        for (name, look) in looks() {
            let d = tnl_oracle::compare(&mut r, |r| mixed(r, look, Some(SKIN))).unwrap();
            println!("{name} (msaa {ms}): {d}");
            let (w, h, img) = d.side_by_side();
            evidence(
                &format!("paths_{name}{}", if ms { "_ms" } else { "" }),
                w,
                h,
                &img,
            );
            assert!(d.gpu_draws >= 12, "{name}: {} on the GPU", d.gpu_draws);
            assert!(d.passes(), "{name} (msaa {ms}): {d}");
            assert!(d.gpu != mixed(&mut r, look, None), "{name}: no bands");
        }
    }
}

/// Lamps over the base light, and the linear tier's.
#[test]
fn the_goldens_of_the_bands() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r);
    for (name, linear) in [("toon_bands", false), ("toon_bands_linear", true)] {
        let look = Look {
            lamps: true,
            linear,
            ..Look::default()
        };
        let img = mixed(&mut r, look, Some(SKIN));
        golden(&r, &img, name);
    }
}

/// Copies in one call are the separate draws, byte for byte.
#[test]
fn copies_are_the_separate_draws() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // (On the GPU path whatever `TRINO_PC_TNL` says: the draws are counted.)
    r.set_hw_tnl(true);
    upload(&mut r);
    let tints = [
        Color::WHITE,
        Color::rgb(255, 150, 120),
        Color::rgb(120, 200, 255),
    ];
    let copies = tints.map(|tint| {
        let x = tint.r as f32 / 80.0 - 2.2;
        let m = at(x, 0.0, 0.0);
        Instance {
            tint,
            ..Instance::new(m)
        }
    });
    let mut frame = |linear: bool, one_call: bool| {
        r.begin_frame(CLEAR);
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.5, -4.0),
            ..Camera3::DEFAULT
        });
        r.set_light(&sun());
        if linear {
            r.set_linear_light(Some(&LinearLight::from_light(&sun())));
        }
        let p = ToonSurface::with_ramp(SKIN).over(&mut r, &ModelParams::DEFAULT);
        if one_call {
            r.draw_model_instances(BALL, &copies, &p);
        } else {
            for c in &copies {
                let p = ModelParams { tint: c.tint, ..p };
                r.draw_model_matrix(BALL, &c.matrix, Material::VertexLit, &p);
            }
        }
        r.end_frame();
        (r.read_offscreen(), r.stats().tnl.pc_gpu_draws)
    };
    for linear in [false, true] {
        let (one, apart) = (frame(linear, true), frame(linear, false));
        assert_eq!((one.1, apart.1), (3, 3));
        assert!(one.0 == apart.0, "linear {linear}");
    }
}

// --- without one ------------------------------------------------------------

/// A frame without a toon surface is the frame it was, before and after one
/// was drawn, and no pipeline of theirs is there until then.
#[test]
fn a_frame_without_bands_is_the_one_it_was() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r);
    let look = Look {
        linear: true,
        ..Look::default()
    };
    let was = [
        mixed(&mut r, Look::default(), None),
        mixed(&mut r, look, None),
    ];
    let built = r.pipeline_counts().render_thread;
    // (Asked for, and an empty one: nothing is drawn with them.)
    assert!(!r.toon(&ToonSurface::with_ramp(SKIN)).is_none());
    assert!(r.toon(&ToonSurface::NONE).is_none());
    assert!(mixed(&mut r, Look::default(), None) == was[0]);
    assert!(mixed(&mut r, look, None) == was[1]);
    assert_eq!(r.pipeline_counts().render_thread, built);
    assert!(mixed(&mut r, look, Some(SKIN)) != was[1]);
    assert!(r.pipeline_counts().render_thread > built);
    assert!(mixed(&mut r, Look::default(), None) == was[0]);
    assert!(mixed(&mut r, look, None) == was[1]);
}

/// The console profiles draw the plain frame.
#[test]
fn a_console_draws_none() {
    let _gpu = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        upload(&mut r);
        assert!(r.toon(&ToonSurface::with_ramp(SKIN)).is_none());
        let plain = mixed(&mut r, Look::default(), None);
        assert!(mixed(&mut r, Look::default(), Some(SKIN)) == plain);
    }
}

/// `PrecompileRequest::with_toon` leaves no pipeline of the bands' for the
/// frame that first draws them.
#[test]
fn a_warmed_renderer_builds_none_in_the_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload(&mut r);
    let look = Look {
        fog: true,
        ..Look::default()
    };
    let cold = mixed(&mut r, look, Some(SKIN));
    drop(r);
    let mut r = headless(SimProfile::Native).unwrap();
    upload(&mut r);
    r.precompile(&PrecompileRequest::CURRENT.with_toon().blocking());
    let built = r.pipeline_counts().render_thread;
    assert!(mixed(&mut r, look, Some(SKIN)) == cold);
    assert_eq!(r.pipeline_counts().render_thread, built);
}

// ============================================================================
// Part C: inverted-hull outline along smooth normals (issue #400, ADR 0115)
// and #190 item 2 (skinned model mid-clip outline with per-frame color)
// ============================================================================

const PERSON: ModelId = ModelId(0x4020);
const MASKED_BALL: ModelId = ModelId(0x4021);
const SUB_PAIR: ModelId = ModelId(0x4022);

/// Append a closed UV-capsule between `a` and `b` of radius `r`, bound rigidly
/// to `joint`, with vertex `color` and optional per-vertex `(ramp_bias, line)`.
#[allow(clippy::too_many_arguments)]
fn add_capsule(
    d: &mut MeshData,
    joints: &mut Vec<u8>,
    a: Vec3,
    b: Vec3,
    r: f32,
    joint: u8,
    color: [u8; 4],
    attr_fn: impl Fn(Vec3, Vec3) -> [u8; 2],
) {
    let axis = b - a;
    let len = (axis.dot(axis)).sqrt().max(1e-5);
    let dir = axis * (1.0 / len);
    let ref_v = if dir.y.abs() < 0.9 {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let u_ax = dir.cross(ref_v).normalized();
    let v_ax = dir.cross(u_ax).normalized();

    let (hemi, sides) = (5usize, 16usize);
    let base = d.positions.len() as u32;
    let rings = hemi * 2 + 2;
    for ring in 0..rings {
        let (center, theta) = if ring <= hemi {
            let t = ring as f32 / hemi as f32;
            (a, -std::f32::consts::FRAC_PI_2 * (1.0 - t))
        } else {
            let t = (ring - hemi - 1) as f32 / hemi as f32;
            (b, std::f32::consts::FRAC_PI_2 * t)
        };
        let (st, ct) = theta.sin_cos();
        for s in 0..=sides {
            let phi = std::f32::consts::TAU * s as f32 / sides as f32;
            let (sp, cp) = phi.sin_cos();
            let n = u_ax * (ct * cp) + v_ax * (ct * sp) + dir * st;
            let p = center + n * r;
            d.positions.push([p.x, p.y, p.z]);
            d.normals.push([n.x, n.y, n.z]);
            d.colors.push(color);
            d.toon_attrs.push(attr_fn(p, n));
            joints.push(joint);
        }
    }
    let stride = (sides + 1) as u32;
    for ring in 0..(rings as u32 - 1) {
        for s in 0..sides as u32 {
            let q0 = base + ring * stride + s;
            let q1 = q0 + 1;
            let q2 = q0 + stride;
            let q3 = q2 + 1;
            d.indices.extend([q0, q1, q2, q1, q3, q2]);
        }
    }
}

/// A 6-joint skinned capsule person with outstretched right arm, neck ramp
/// bias, zero `_LINE` on the face front (eyes/mouth), welded smooth normals,
/// and a `reach` clip posing arms and legs.
fn capsule_person() -> MeshData {
    let mut d = MeshData::default();
    let mut jv = Vec::new();
    let skin = [235, 195, 170, 255];
    let coat = [110, 145, 200, 255];
    let pants = [85, 95, 125, 255];
    let plain = |_: Vec3, _: Vec3| [128, 255];
    // 0: torso
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(0.0, 0.72, 0.0),
        Vec3::new(0.0, 1.24, 0.0),
        0.18,
        0,
        coat,
        |p, _| [if p.y > 1.18 { 60 } else { 128 }, 255],
    );
    // 1: head (zero line width on front face, shaded under chin)
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(0.0, 1.46, 0.0),
        Vec3::new(0.0, 1.56, 0.0),
        0.15,
        1,
        skin,
        |p, n| {
            let bias = if p.y < 1.38 { 48 } else { 128 };
            let line = if n.z < -0.55 && p.y > 1.38 && p.y < 1.58 {
                0
            } else {
                255
            };
            [bias, line]
        },
    );
    // 2: right arm reaching out along +X
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(0.22, 1.18, 0.0),
        Vec3::new(0.86, 1.18, 0.0),
        0.075,
        2,
        coat,
        plain,
    );
    // 3: left arm reaching out along -X
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(-0.22, 1.18, 0.0),
        Vec3::new(-0.72, 1.10, 0.0),
        0.075,
        3,
        coat,
        plain,
    );
    // 4 & 5: legs
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(0.10, 0.10, 0.0),
        Vec3::new(0.10, 0.72, 0.0),
        0.085,
        4,
        pants,
        plain,
    );
    add_capsule(
        &mut d,
        &mut jv,
        Vec3::new(-0.10, 0.10, 0.0),
        Vec3::new(-0.10, 0.72, 0.0),
        0.085,
        5,
        pants,
        plain,
    );

    // Joint origins in model space.
    let origins: [(i32, [f32; 3], &str); 6] = [
        (-1, [0.0, 0.85, 0.0], "hips"),
        (0, [0.0, 1.35, 0.0], "head"),
        (0, [0.22, 1.18, 0.0], "arm_r"),
        (0, [-0.22, 1.18, 0.0], "arm_l"),
        (0, [0.10, 0.75, 0.0], "leg_r"),
        (0, [-0.10, 0.75, 0.0], "leg_l"),
    ];
    let joint_data: Vec<JointData> = origins
        .iter()
        .map(|&(parent, pos, _)| {
            let p_pos = if parent < 0 {
                [0.0; 3]
            } else {
                origins[parent as usize].1
            };
            JointData {
                parent,
                inverse_bind: [
                    [1.0, 0.0, 0.0, -pos[0]],
                    [0.0, 1.0, 0.0, -pos[1]],
                    [0.0, 0.0, 1.0, -pos[2]],
                ],
                rest: Trs {
                    t: [pos[0] - p_pos[0], pos[1] - p_pos[1], pos[2] - p_pos[2]],
                    r: [0.0, 0.0, 0.0, 1.0],
                    s: [1.0, 1.0, 1.0],
                },
            }
        })
        .collect();

    let frames = 12usize;
    let qz = |rad: f32| {
        let (s, c) = (rad * 0.5).sin_cos();
        [0.0, 0.0, s, c]
    };
    let qx = |rad: f32| {
        let (s, c) = (rad * 0.5).sin_cos();
        [s, 0.0, 0.0, c]
    };
    let clip_frames: Vec<Vec<Trs>> = (0..frames)
        .map(|f| {
            let t = f as f32 / (frames - 1) as f32;
            let wave = (t * std::f32::consts::TAU).sin();
            (0..6)
                .map(|j| {
                    let r = match j {
                        1 => qz(0.12 * wave),
                        2 => qz(0.45 * (0.5 + 0.5 * wave)), // right arm waves up/out
                        3 => qz(-0.35 * (0.5 + 0.5 * wave)),
                        4 => qx(0.35 * wave),
                        5 => qx(-0.35 * wave),
                        _ => [0.0, 0.0, 0.0, 1.0],
                    };
                    Trs {
                        t: joint_data[j].rest.t,
                        r,
                        s: [1.0, 1.0, 1.0],
                    }
                })
                .collect()
        })
        .collect();

    d.joint_names = origins.iter().map(|o| o.2.to_string()).collect();
    d.skeleton = Some(SkeletonData {
        joint_of_vertex: jv,
        joints: joint_data,
        clips: vec![ClipData {
            name: "reach".into(),
            fps: 12.0,
            looping: true,
            frames: clip_frames,
            ..ClipData::default()
        }],
    });
    d.compute_outline_normals();
    d
}

/// A ball whose right half (`x > 0`) has `_LINE = 0` and left half has `255`.
fn half_outlined_ball() -> Vec<u8> {
    let (rows, sides) = (16usize, 24usize);
    let mut d = MeshData::default();
    for i in 0..=rows {
        let a = std::f32::consts::PI * i as f32 / rows as f32;
        for k in 0..=sides {
            let b = std::f32::consts::TAU * k as f32 / sides as f32;
            let n = [a.sin() * b.cos(), a.cos(), a.sin() * b.sin()];
            d.positions.push(n.map(|c| c * 0.5));
            d.normals.push(n);
            d.colors.push([210, 175, 145, 255]);
            d.toon_attrs.push([128, if n[0] > 0.05 { 0 } else { 255 }]);
        }
    }
    let at = |i: usize, k: usize| (i * (sides + 1) + k) as u32;
    for i in 0..rows {
        for k in 0..sides {
            let q = [at(i, k), at(i, k + 1), at(i + 1, k), at(i + 1, k + 1)];
            d.indices.extend([q[0], q[1], q[2], q[1], q[3], q[2]]);
        }
    }
    d.compute_outline_normals();
    d.encode().unwrap()
}

/// Two balls side-by-side in one `SUBM` model (submeshes 0 and 1).
fn submesh_pair() -> Vec<u8> {
    let mut d = MeshData::default();
    for (sub, cx) in [(0u32, -0.55f32), (1u32, 0.55f32)] {
        let first_idx = d.indices.len() as u32;
        let base_v = d.positions.len() as u32;
        let (rows, sides) = (12usize, 18usize);
        for i in 0..=rows {
            let a = std::f32::consts::PI * i as f32 / rows as f32;
            for k in 0..=sides {
                let b = std::f32::consts::TAU * k as f32 / sides as f32;
                let n = [a.sin() * b.cos(), a.cos(), a.sin() * b.sin()];
                d.positions.push([n[0] * 0.4 + cx, n[1] * 0.4, n[2] * 0.4]);
                d.normals.push(n);
                d.colors.push(if sub == 0 {
                    [230, 170, 140, 255]
                } else {
                    [140, 190, 230, 255]
                });
            }
        }
        let at = |i: usize, k: usize| base_v + (i * (sides + 1) + k) as u32;
        for i in 0..rows {
            for k in 0..sides {
                let q = [at(i, k), at(i, k + 1), at(i + 1, k), at(i + 1, k + 1)];
                d.indices.extend([q[0], q[1], q[2], q[1], q[3], q[2]]);
            }
        }
        d.submeshes.push(SubmeshData {
            first_index: first_idx,
            index_count: d.indices.len() as u32 - first_idx,
            texture: None,
            material: sub,
            name: Some(format!("part{sub}")),
        });
    }
    d.compute_outline_normals();
    d.encode().unwrap()
}

/// Inverted-hull outline: GPU vs CPU agreement (oracle), per-vertex `_LINE=0`,
/// fog, base & linear + HDR + MSAA + linear blend, instancing, submeshes,
/// off = byte-equal, console draws none, precompile builds none.
#[test]
fn outline_gpu_and_cpu_agree_with_pose_fog_mask_instancing_and_submeshes() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let person_blob = capsule_person().encode().unwrap();
    r.upload_mesh(PERSON, person_blob);
    r.upload_mesh(MASKED_BALL, half_outlined_ball());
    r.upload_mesh(SUB_PAIR, submesh_pair());

    let line_c = Color::rgb(35, 22, 28);
    let hull = HullOutline {
        color: line_c,
        px: 6.0,
        width: OutlineWidth::Vertex,
        min_px: 1.5,
        max_px: 12.0,
    };
    let both_surf = ToonSurface {
        ramp: Some(SKIN),
        outline: Some(hull),
    };
    let outline_only = ToonSurface::with_outline(hull);

    let cam = Camera3 {
        eye: Vec3::new(0.0, 1.0, -3.6),
        target: Vec3::new(0.0, 0.85, 0.0),
        ..Camera3::DEFAULT
    };
    let draw_scene = |r: &mut PcRenderer, look: Look, surf: Option<ToonSurface>| -> Vec<u8> {
        let light = Light {
            dir: Vec3::new(-0.6, -0.7, 0.5),
            fog: if look.fog {
                Fog {
                    color: Color::rgb(120, 145, 185),
                    near: 2.0,
                    far: 6.5,
                }
            } else {
                DEFAULT_LIGHT.fog
            },
            ..DEFAULT_LIGHT
        };
        r.begin_frame(Color::rgb(90, 110, 140));
        r.set_camera(&cam);
        r.set_light(&light);
        if look.linear {
            r.set_linear_light(Some(&LinearLight::from_light(&light)));
        }
        if look.post {
            r.set_post(Some(&PostSettings::default()));
        }
        if look.blend {
            r.set_linear_blend(Some(&LinearBlend {
                scene: true,
                ..LinearBlend::OFF
            }));
        }
        let apply = |r: &mut PcRenderer, base: ModelParams| match surf {
            Some(s) => s.over(r, &base),
            None => base,
        };
        // Posed skinned capsule person.
        let p = apply(
            r,
            ModelParams {
                anim: Some(AnimRef::new(ClipId::from_name("reach"), 0.30)),
                ..ModelParams::DEFAULT
            },
        );
        r.draw_model_matrix(PERSON, &Mat34::IDENTITY, Material::VertexLit, &p);
        // Submesh pair drawn with `draw_model_submeshes` (left outlined, right plain).
        let p_sub = apply(r, ModelParams::DEFAULT);
        let subs = [
            SubmeshSurface::of(&p_sub),
            SubmeshSurface::of(&ModelParams::DEFAULT),
        ];
        r.draw_model_submeshes(
            SUB_PAIR,
            &at(0.0, 0.35, 1.2),
            Material::VertexLit,
            &p_sub,
            &subs,
        );
        // Instanced half-masked balls.
        let copies = [
            Instance::new(at(-1.35, 0.9, 0.2)),
            Instance::new(at(1.35, 0.9, 0.2)),
        ];
        r.draw_model_instances(MASKED_BALL, &copies, &p_sub);
        r.end_frame();
        r.read_offscreen()
    };

    // 1. Off = byte-equal before and after outline draws; no pipelines until used.
    let plain_before = draw_scene(&mut r, Look::default(), None);
    let pipes_before = r.pipeline_counts().render_thread;
    assert_eq!(draw_scene(&mut r, Look::default(), None), plain_before);
    assert_eq!(r.pipeline_counts().render_thread, pipes_before);

    // 2. GPU vs CPU oracle across base, fog, linear, post, linear-blend, MSAA.
    let variants = [
        ("outline_only", Look::default(), outline_only),
        ("both_base", Look::default(), both_surf),
        (
            "both_fog",
            Look {
                fog: true,
                ..Look::default()
            },
            both_surf,
        ),
        (
            "both_linear_fog",
            Look {
                linear: true,
                fog: true,
                ..Look::default()
            },
            both_surf,
        ),
        (
            "both_linear_post_blend",
            Look {
                linear: true,
                fog: true,
                post: true,
                blend: true,
                ..Look::default()
            },
            both_surf,
        ),
    ];
    for ms in [false, true] {
        r.set_msaa(ms);
        for &(name, look, surf) in &variants {
            let d = tnl_oracle::compare(&mut r, |r| draw_scene(r, look, Some(surf))).unwrap();
            println!("outline {name} (msaa {ms}): {d}");
            assert!(d.gpu_draws >= 4, "{name}: {} gpu draws", d.gpu_draws);
            assert!(d.passes(), "outline {name} (msaa {ms}): {d}");
            assert!(
                d.gpu != draw_scene(&mut r, look, None),
                "{name}: no outline"
            );
        }
    }
    r.set_msaa(false);
    // Off again after outline draws is byte-equal to before.
    assert_eq!(draw_scene(&mut r, Look::default(), None), plain_before);

    // 3. Per-vertex `_LINE = 0` produces zero outline pixels on the right side
    //    of `MASKED_BALL` and visible outline pixels on the left side.
    let bright = Color::rgb(20, 240, 60);
    let mask_hull = ToonSurface::with_outline(HullOutline {
        color: bright,
        px: 12.0,
        width: OutlineWidth::Vertex,
        min_px: 4.0,
        max_px: 20.0,
    });
    for on_gpu in [true, false] {
        r.set_hw_tnl(on_gpu);
        r.begin_frame(CLEAR);
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.0, -2.2),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        });
        r.set_light(&sun());
        let p = mask_hull.over(&mut r, &ModelParams::DEFAULT);
        r.draw_model_matrix(MASKED_BALL, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        let img = r.read_offscreen();
        let is_line = |px: &[u8]| {
            px[0].abs_diff(bright.r) <= 3
                && px[1].abs_diff(bright.g) <= 3
                && px[2].abs_diff(bright.b) <= 3
        };
        let (mut left_n, mut right_n) = (0u32, 0u32);
        for y in (H / 3)..(2 * H / 3) {
            for x in 0..W {
                let px = &img[((y * W + x) * 4) as usize..][..4];
                if is_line(px) {
                    if x < W / 2 {
                        left_n += 1;
                    } else {
                        right_n += 1;
                    }
                }
            }
        }
        assert!(
            left_n > 100 && right_n == 0,
            "gpu={on_gpu}: left_n={left_n} right_n={right_n}"
        );
    }
    r.set_hw_tnl(true);

    // 4. Bless/check goldens `toon_outline` and `toon_character`.
    let out_img = draw_scene(&mut r, Look::default(), Some(outline_only));
    golden(&r, &out_img, "toon_outline");
    let char_img = draw_scene(&mut r, Look::default(), Some(both_surf));
    golden(&r, &char_img, "toon_character");

    // 5. Warmed renderer builds zero pipelines on first outline + ramp draw.
    drop(r);
    let mut r = headless(SimProfile::Native).unwrap();
    r.upload_mesh(PERSON, capsule_person().encode().unwrap());
    r.upload_mesh(MASKED_BALL, half_outlined_ball());
    r.upload_mesh(SUB_PAIR, submesh_pair());
    r.precompile(&PrecompileRequest::CURRENT.with_toon().blocking());
    let built = r.pipeline_counts().render_thread;
    let warmed = draw_scene(&mut r, Look::default(), Some(both_surf));
    assert_eq!(warmed, char_img);
    assert_eq!(r.pipeline_counts().render_thread, built);
}

/// Measure the silhouette outline width (in screen pixels) across a posed
/// arm-out skinned capsule person from 2 m to 20 m: `HullOutline` stays within
/// 25 % spread across the whole distance range, compared side-by-side with
/// `access::Outline` (printed).
#[test]
fn outline_width_stays_within_25_percent_from_2m_to_20m_beside_access_outline() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // 1080-line height so `px` is measured in real 1080p pixels without
    // sub-pixel quantization noise at 20 m.
    let (w, h) = (640u32, 1080u32);
    r.set_internal_size(w, h);
    r.upload_mesh(PERSON, capsule_person().encode().unwrap());

    let line_c = Color::rgb(255, 0, 220);
    let hull = HullOutline {
        color: line_c,
        px: 4.0,
        width: OutlineWidth::Even,
        min_px: 0.75,
        max_px: 8.0,
    };
    let pose = Some(AnimRef::new(ClipId::from_name("reach"), 0.25));
    let bg = Color::rgb(10, 10, 20);
    let is_line = |px: &[u8]| {
        px[0].abs_diff(line_c.r) <= 4
            && px[1].abs_diff(line_c.g) <= 4
            && px[2].abs_diff(line_c.b) <= 4
    };
    let is_bg = |px: &[u8]| {
        px[0].abs_diff(bg.r) <= 3 && px[1].abs_diff(bg.g) <= 3 && px[2].abs_diff(bg.b) <= 3
    };

    // Mean outline pixel thickness across rows that hit the character silhouette
    // (left and right outer edges of the character).
    let measure_width = |img: &[u8]| -> (f32, f32, f32) {
        let mut widths = Vec::new();
        for y in 0..h {
            // Find leftmost and rightmost non-bg pixel on this row.
            let row = |x: u32| &img[((y * w + x) * 4) as usize..][..4];
            let Some(first) = (0..w).find(|&x| !is_bg(row(x))) else {
                continue;
            };
            let Some(last) = (0..w).rev().find(|&x| !is_bg(row(x))) else {
                continue;
            };
            if last <= first + 4 {
                continue;
            }
            let left_run = (first..=last).take_while(|&x| is_line(row(x))).count();
            let right_run = (first..=last)
                .rev()
                .take_while(|&x| is_line(row(x)))
                .count();
            if left_run > 0 && left_run < ((last - first) as usize / 2) {
                widths.push(left_run as f32);
            }
            if right_run > 0 && right_run < ((last - first) as usize / 2) {
                widths.push(right_run as f32);
            }
        }
        assert!(!widths.is_empty(), "no outline edges measured");
        widths.sort_by(|a, b| a.total_cmp(b));
        let median = widths[widths.len() / 2];
        let min = widths[widths.len() / 10];
        let max = widths[(widths.len() * 9) / 10];
        (median, min, max)
    };

    let distances = [2.0f32, 4.0, 8.0, 14.0, 20.0];
    let mut hull_medians = Vec::new();
    println!("dist(m) | HullOutline median (p10..p90) px | access::Outline median (p10..p90) px");
    for dist in distances {
        let cam = Camera3 {
            eye: Vec3::new(0.0, 1.0, -dist),
            target: Vec3::new(0.0, 1.0, 0.0),
            fov_y: 45f32.to_radians(),
            ..Camera3::DEFAULT
        };
        // HullOutline
        r.begin_frame(bg);
        r.set_camera(&cam);
        r.set_light(&sun());
        let p = ToonSurface::with_outline(hull).over(
            &mut r,
            &ModelParams {
                anim: pose,
                ..ModelParams::DEFAULT
            },
        );
        r.draw_model_matrix(PERSON, &Mat34::IDENTITY, Material::VertexLit, &p);
        r.end_frame();
        let hull_img = r.read_offscreen();
        let hm = measure_width(&hull_img);
        hull_medians.push(hm.0);

        // access::Outline beside it (scaled about bounding sphere center).
        let ring = Outline::new(line_c, Vec3::new(0.0, 0.9, 0.0), 0.95).with_pixels(1.0);
        r.begin_frame(bg);
        r.set_camera(&cam);
        r.set_light(&sun());
        let ap = ModelParams {
            anim: pose,
            ..ModelParams::DEFAULT
        };
        draw_outlined(
            &mut r,
            &cam,
            PERSON,
            &Transform3::default(),
            Material::VertexLit,
            &ap,
            Some(&ring),
        );
        r.end_frame();
        let acc_img = r.read_offscreen();
        let am = measure_width(&acc_img);
        println!(
            "{dist:6.1}  | {:5.2} ({:4.1}..{:4.1})               | {:5.2} ({:4.1}..{:4.1})",
            hm.0, hm.1, hm.2, am.0, am.1, am.2
        );
    }

    let lo = hull_medians.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = hull_medians
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let spread = (hi - lo) / lo.max(1e-3);
    println!(
        "HullOutline 2m..20m medians={hull_medians:?}, spread={:.1}%",
        spread * 100.0
    );
    assert!(
        spread < 0.25,
        "HullOutline width spread {:.1}% >= 25%: {hull_medians:?}",
        spread * 100.0
    );
}

/// Issue #190 item 2: outline on a posed skinned model mid-clip with a color
/// changing per frame — for both `HullOutline` (PC) and `access::draw_outlined`
/// (PC native and N64 profile, proving the pose is NOT dropped and goldens).
#[test]
fn skinned_model_mid_clip_outline_pulses_color_pc_and_n64() {
    let _gpu = gpu();
    let person_blob = capsule_person().encode().unwrap();
    let cam = Camera3 {
        eye: Vec3::new(0.0, 1.0, -3.2),
        target: Vec3::new(0.0, 0.9, 0.0),
        ..Camera3::DEFAULT
    };
    let mid_clip = Some(AnimRef::new(ClipId::from_name("reach"), 0.35));
    let colors = [Color::rgb(255, 230, 0), Color::rgb(0, 230, 255)];

    // 1. HullOutline on PC native: mid-clip pose + changing outline color per frame.
    {
        let Some(mut r) = headless(SimProfile::Native) else {
            return;
        };
        r.upload_mesh(PERSON, person_blob.clone());
        let mut draw_hull = |anim: Option<AnimRef>, c: Color| {
            r.begin_frame(CLEAR);
            r.set_camera(&cam);
            r.set_light(&sun());
            let p = ToonSurface {
                ramp: Some(SKIN),
                outline: Some(HullOutline {
                    color: c,
                    px: 4.0,
                    ..HullOutline::DEFAULT
                }),
            }
            .over(
                &mut r,
                &ModelParams {
                    anim,
                    ..ModelParams::DEFAULT
                },
            );
            r.draw_model_matrix(PERSON, &Mat34::IDENTITY, Material::VertexLit, &p);
            r.end_frame();
            r.read_offscreen()
        };
        let rest = draw_hull(None, colors[0]);
        let f0 = draw_hull(mid_clip, colors[0]);
        let f1 = draw_hull(mid_clip, colors[1]);
        assert!(f0 != rest, "mid-clip pose must differ from rest pose");
        assert!(f0 != f1, "outline color must change between frames");
        let count_c = |img: &[u8], c: Color| {
            img.as_chunks::<4>()
                .0
                .iter()
                .filter(|px| {
                    px[0].abs_diff(c.r) <= 4 && px[1].abs_diff(c.g) <= 4 && px[2].abs_diff(c.b) <= 4
                })
                .count()
        };
        assert!(count_c(&f0, colors[0]) > 200 && count_c(&f0, colors[1]) == 0);
        assert!(count_c(&f1, colors[1]) > 200 && count_c(&f1, colors[0]) == 0);
    }

    // 2. `access::draw_outlined` on PC native and N64 profile (#190 item 2).
    for (profile, golden_name) in [
        (SimProfile::Native, "access_outlined_skinned_pc"),
        (SimProfile::N64, "access_outlined_skinned_n64"),
    ] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        r.upload_mesh(PERSON, person_blob.clone());
        let mut draw_acc = |anim: Option<AnimRef>, c: Color| {
            r.begin_frame(CLEAR);
            r.set_camera(&cam);
            r.set_light(&sun());
            let ring = Outline::new(c, Vec3::new(0.0, 0.9, 0.0), 0.95).with_pixels(2.0);
            let p = ModelParams {
                anim,
                ..ModelParams::DEFAULT
            };
            draw_outlined(
                &mut r,
                &cam,
                PERSON,
                &Transform3::default(),
                Material::VertexLit,
                &p,
                Some(&ring),
            );
            r.end_frame();
            r.read_offscreen()
        };
        let rest = draw_acc(None, colors[0]);
        let f0 = draw_acc(mid_clip, colors[0]);
        let f1 = draw_acc(mid_clip, colors[1]);
        assert!(f0 != rest, "{profile:?}: draw_outlined dropped the pose");
        assert!(f0 != f1, "{profile:?}: draw_outlined color did not change");
        // Verify the outline color pixels actually follow the posed body.
        let count_c = |img: &[u8], c: Color| {
            img.as_chunks::<4>()
                .0
                .iter()
                .filter(|px| {
                    px[0].abs_diff(c.r) <= 16
                        && px[1].abs_diff(c.g) <= 16
                        && px[2].abs_diff(c.b) <= 16
                })
                .count()
        };
        assert!(
            count_c(&f0, colors[0]) > 150 && count_c(&f1, colors[1]) > 150,
            "{profile:?}: f0={} f1={}",
            count_c(&f0, colors[0]),
            count_c(&f1, colors[1])
        );
        golden(&r, &f0, golden_name);
    }
}

/// Ignored benchmark: milliseconds per frame for 20 skinned capsule characters
/// drawn with both `Ramp` and `HullOutline` on the PC GPU path.
#[test]
#[ignore]
fn bench_20_toon_characters() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.set_internal_size(1280, 720);
    r.upload_mesh(PERSON, capsule_person().encode().unwrap());
    let cam = Camera3 {
        eye: Vec3::new(0.0, 2.5, -9.0),
        target: Vec3::new(0.0, 1.0, 0.0),
        ..Camera3::DEFAULT
    };
    let surf = ToonSurface {
        ramp: Some(SKIN),
        outline: Some(HullOutline {
            width: OutlineWidth::Vertex,
            ..HullOutline::DEFAULT
        }),
    };
    let mats: Vec<Mat34> = (0..20)
        .map(|i| at((i % 5) as f32 * 1.6 - 3.2, 0.0, (i / 5) as f32 * 1.8 - 2.0))
        .collect();
    let draw_frame = |r: &mut PcRenderer, t: f32, on: bool| {
        r.begin_frame(CLEAR);
        r.set_camera(&cam);
        r.set_light(&sun());
        for (i, m) in mats.iter().enumerate() {
            let base = ModelParams {
                anim: Some(AnimRef::new(
                    ClipId::from_name("reach"),
                    t + i as f32 * 0.05,
                )),
                ..ModelParams::DEFAULT
            };
            let p = if on { surf.over(r, &base) } else { base };
            r.draw_model_matrix(PERSON, m, Material::VertexLit, &p);
        }
        r.end_frame();
    };
    // Warm up pipelines and caches.
    for k in 0..5 {
        draw_frame(&mut r, k as f32 * 0.05, true);
        draw_frame(&mut r, k as f32 * 0.05, false);
    }
    let _ = r.read_offscreen();
    let frames = 60u32;
    let t0 = std::time::Instant::now();
    for k in 0..frames {
        draw_frame(&mut r, k as f32 * 0.03, false);
    }
    let _ = r.read_offscreen();
    let plain_ms = t0.elapsed().as_secs_f64() * 1000.0 / frames as f64;

    let t1 = std::time::Instant::now();
    for k in 0..frames {
        draw_frame(&mut r, k as f32 * 0.03, true);
    }
    let _ = r.read_offscreen();
    let toon_ms = t1.elapsed().as_secs_f64() * 1000.0 / frames as f64;
    println!(
        "20 skinned capsule characters @ 1280x720 ({frames} frames): plain={plain_ms:.2} ms/frame, ramp+outline={toon_ms:.2} ms/frame (delta={:+.2} ms)",
        toon_ms - plain_ms
    );
}

/// A cut out draw keeps its bands and takes no hull (ADR 0115 §5): the hull has
/// no texture, so it would outline a hair card's rectangle.
#[test]
fn a_cut_out_draw_takes_no_hull() {
    let _gpu = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    r.upload_mesh(SUB_PAIR, submesh_pair());
    let ramp = ToonSurface {
        ramp: Some(SKIN),
        outline: None,
    };
    let outlined = ToonSurface {
        outline: Some(HullOutline {
            color: Color::rgb(35, 22, 28),
            px: 6.0,
            ..HullOutline::DEFAULT
        }),
        ..ramp
    };
    for gpu_tnl in [true, false] {
        r.set_hw_tnl(gpu_tnl);
        let mut frame = |surf: ToonSurface, cutoff: Option<f32>| {
            r.begin_frame(Color::rgb(90, 110, 140));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 0.0, -3.0),
                target: Vec3::ZERO,
                ..Camera3::DEFAULT
            });
            r.set_light(&DEFAULT_LIGHT);
            r.set_alpha_cutoff(cutoff);
            let p = surf.over(&mut r, &ModelParams::DEFAULT);
            r.draw_model_matrix(SUB_PAIR, &Mat34::IDENTITY, Material::VertexLit, &p);
            r.end_frame();
            r.read_offscreen()
        };
        let bands = frame(ramp, Some(0.5));
        assert_ne!(frame(outlined, None), bands, "the hull draws without one");
        assert_eq!(frame(outlined, Some(0.5)), bands, "gpu {gpu_tnl}");
    }
}
