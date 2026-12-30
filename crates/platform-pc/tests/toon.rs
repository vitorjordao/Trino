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

use trino_asset_pipeline::model::MeshData;
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::lit::{self, LinearBlend, LinearLight};
use trino_core::math3d;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AnimRef, Blend, ClipId, Color, DEFAULT_LIGHT, DynVertex, DynamicMesh, EmissiveStrength, Fog,
    Instance, LocalLight, Mat34, Material, ModelId, ModelParams, PostSettings, PrecompileRequest,
    Ramp, RampBias, Renderer, Shading, ShadowCast, ShadowSettings, SpriteId, ToonSurface,
    Transform3, Vec2, Vec3,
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
