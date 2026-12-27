//! Shadows of the lamps a game marks (issue #265, ADR 0084) on the PC
//! renderer, against the core's reference: a ray caster here finds what
//! each pixel shows and what each texel of a lamp's map holds, and asks
//! `trino_core` for the color. Then what the shadow takes, what it leaves
//! alone, and when a map is drawn again.
//!
//! Evidence: `target/evidence/lamp-shadows/`.

use std::path::PathBuf;

use trino_core::lamp_shadow::LampMap;
use trino_core::lit::{self, Ambient, LinearLight, LinearScene, LinearSurface, LocalFalloff};
use trino_core::math3d;
use trino_core::reflection::Reflection;
use trino_core::render3d::{Camera3, Light};
use trino_core::{
    AnimRef, ClipId, Color, DEFAULT_LIGHT, DrawFlags, DynVertex, DynamicMesh, LightShadow,
    LocalLight, Mat34, Material, ModelId, ModelParams, RenderTarget, Renderer, ShadowCast,
    ShadowSettings, Transform3, Vec3,
};
use trino_platform_pc::renderer::ShadowView;
use trino_platform_pc::{PcRenderer, SimProfile};

static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            r.upload_mesh(BOX, box_mesh());
            Some(r)
        }
        Err(e) => {
            if std::env::var("TRINO_REQUIRE_GPU").is_ok() {
                panic!("TRINO_REQUIRE_GPU set but no adapter: {e}");
            }
            eprintln!("skipping: no GPU adapter ({e})");
            None
        }
    }
}

const BOX: ModelId = ModelId(0x8401);

/// A white unit cube around the origin.
fn box_mesh() -> Vec<u8> {
    let (mut verts, mut idx) = (Vec::new(), Vec::new());
    for axis in 0..3 {
        for side in [-0.5f32, 0.5] {
            let at = |a: f32, b: f32| {
                let mut p = [0.0; 3];
                (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, a, b);
                Vec3::new(p[0], p[1], p[2])
            };
            let mut n = [0.0; 3];
            n[axis] = side.signum();
            let mut quad = [at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
            if side < 0.0 {
                quad.reverse();
            }
            let first = verts.len() as u16;
            verts
                .extend(quad.map(|p| DynVertex::new(p, Vec3::new(n[0], n[1], n[2]), Color::WHITE)));
            idx.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
    }
    let mesh = DynamicMesh::new(&verts, &idx);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    blob
}

/// An axis-aligned box of the scene.
#[derive(Clone, Copy)]
struct Slab {
    at: Vec3,
    size: Vec3,
    params: ModelParams,
}

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn slab(at: Vec3, size: Vec3, tint: Color) -> Slab {
    let params = ModelParams {
        tint,
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    Slab { at, size, params }
}

impl Slab {
    fn with(self, f: impl FnOnce(&mut ModelParams)) -> Slab {
        let mut s = self;
        f(&mut s.params);
        s
    }

    fn matrix(&self) -> Mat34 {
        Transform3 {
            position: self.at,
            rotation: Vec3::ZERO,
            scale: self.size,
        }
        .matrix()
    }

    /// Where the ray enters the box, and the face's normal.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        let a = |v: Vec3| [v.x, v.y, v.z];
        let (o, d, c, s) = (a(o), a(d), a(self.at), a(self.size));
        let (mut enter, mut leave, mut n) = (f32::MIN, f32::MAX, [0.0; 3]);
        for i in 0..3 {
            let (lo, hi) = (c[i] - s[i] * 0.5 - o[i], c[i] + s[i] * 0.5 - o[i]);
            if d[i].abs() < 1e-9 {
                if lo > 0.0 || hi < 0.0 {
                    return None;
                }
                continue;
            }
            let (t0, t1) = (lo / d[i], hi / d[i]);
            if t0.min(t1) > enter {
                enter = t0.min(t1);
                n = [0.0; 3];
                n[i] = -d[i].signum();
            }
            leave = leave.min(t0.max(t1));
        }
        (enter < leave && enter > 0.0).then_some((enter, v(n[0], n[1], n[2])))
    }
}

/// A floor, a wall behind and a box between them and the lamp; a beam above
/// it and a post on the lamp's other side, so every face of a point light
/// has something on it.
fn room() -> Vec<Slab> {
    vec![
        slab(
            v(0.0, -0.1, 0.0),
            v(9.0, 0.2, 9.0),
            Color::rgb(200, 200, 200),
        ),
        slab(
            v(0.0, 1.5, 2.6),
            v(9.0, 3.2, 0.2),
            Color::rgb(210, 190, 170),
        ),
        slab(v(0.5, 0.5, 0.9), v(1.0, 1.0, 1.0), Color::rgb(220, 120, 90)).with(|p| p.gloss = 150),
        slab(
            v(-1.4, 2.4, 0.4),
            v(0.3, 0.2, 3.0),
            Color::rgb(150, 150, 220),
        ),
        slab(
            v(-2.4, 0.9, 0.9),
            v(0.3, 1.8, 0.3),
            Color::rgb(140, 210, 140),
        ),
    ]
}

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.3, 3.6, -5.6),
    target: Vec3::new(-0.1, 0.8, 1.0),
    fov_y: 0.9,
    ..Camera3::DEFAULT
};

const LAMP: LocalLight =
    LocalLight::point(Vec3::new(-0.75, 1.45, -0.2), Color::rgb(255, 214, 170), 7.0)
        .with_intensity(3.0);

/// Lamps only: no sun, a little ambient.
const DIM: LinearLight = LinearLight {
    sun: Vec3::ZERO,
    ambient: Ambient::Flat(Vec3::new(0.04, 0.05, 0.07)),
    falloff: LocalFalloff::Smooth,
    ..LinearLight::DEFAULT
};

struct View<'a> {
    slabs: &'a [Slab],
    lamps: &'a [LocalLight],
    shadows: &'a [LightShadow],
    linear: LinearLight,
}

const NIGHT: Light = Light {
    dir: Vec3::new(0.3, -0.8, 0.5),
    ..DEFAULT_LIGHT
};

fn start(r: &mut PcRenderer, f: &View) {
    r.begin_frame(Color::BLACK);
    r.set_camera(&CAMERA);
    r.set_light(&NIGHT);
    r.set_linear_light(Some(&f.linear));
    r.set_local_lights(f.lamps);
    r.set_light_shadows(f.shadows);
}

fn draw(r: &mut PcRenderer, slabs: &[Slab]) {
    for s in slabs {
        r.draw_model_matrix(BOX, &s.matrix(), Material::VertexLit, &s.params);
    }
}

fn frame(r: &mut PcRenderer, f: &View) -> Vec<u8> {
    start(r, f);
    draw(r, f.slabs);
    r.end_frame();
    r.read_offscreen()
}

fn faces_drawn(r: &PcRenderer) -> u32 {
    r.frame_times().lamp_faces
}

fn save(r: &PcRenderer, name: &str, img: &[u8]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/evidence/lamp-shadows");
    std::fs::create_dir_all(&dir).unwrap();
    write_png(&dir.join(format!("{name}.png")), r.internal_size(), img);
}

fn write_png(path: &std::path::Path, (w, h): (u32, u32), img: &[u8]) {
    let file = std::fs::File::create(path).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(img).unwrap();
}

// --- the reference ----------------------------------------------------------

/// The nearest slab along a ray.
fn trace(slabs: &[Slab], o: Vec3, d: Vec3) -> Option<(usize, f32, Vec3)> {
    slabs
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.hit(o, d).map(|(t, n)| (i, t, n)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

fn ray(r: &PcRenderer, x: u32, y: u32) -> Vec3 {
    let (w, h) = r.internal_size();
    let view = CAMERA.view().m;
    let axis = |i: usize| v(view[i][0], view[i][1], view[i][2]);
    let half = CAMERA.fov_y * 0.5;
    let focal = math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5;
    axis(0) * ((x as f32 + 0.5 - w as f32 * 0.5) / focal)
        + axis(1) * (-(y as f32 + 0.5 - h as f32 * 0.5) / focal)
        + axis(2)
}

/// Each pixel as the core draws it; `None`: background, a pixel beside
/// another face, or one whose shadow reads a texel on a caster's edge.
/// Then the pixels left out for that last reason, and those in a penumbra.
fn reference(r: &PcRenderer, f: &View) -> (Vec<Option<Color>>, u32, u32) {
    let (w, h) = r.internal_size();
    let casters: Vec<Slab> = f
        .slabs
        .iter()
        .filter(|s| s.params.shadow.casts())
        .copied()
        .collect();
    let marks: Vec<LightShadow> = f.shadows.iter().filter_map(|s| s.checked()).collect();
    let maps: Vec<LampMap> = marks.iter().map(|m| LampMap::new(m, 512, 3)).collect();
    let tie = std::cell::Cell::new(false);
    let texel = |map: &LampMap, face: usize, x: i32, y: i32| {
        let g = &map.faces[face];
        let at = |x: f32, y: f32| {
            let u = (x / map.size as f32 * 2.0 - 1.0) * map.tan;
            let t = (1.0 - y / map.size as f32 * 2.0) * map.tan;
            let d = g.forward + g.right * u + g.up * t;
            // Nothing nearer than the near plane is drawn.
            trace(&casters, map.pos + d * map.near, d).map(|(i, t, n)| (i, t + map.near, n))
        };
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let mid = at(x, y);
        // A caster's edge crosses the texel's middle: the rasterizer (1/256
        // of a texel) may fill it or not.
        let e = 1.0 / 200.0;
        let same = |h: Option<(usize, f32, Vec3)>| h.map(|h| h.0) == mid.map(|h| h.0);
        for (dx, dy) in [(-e, -e), (e, -e), (-e, e), (e, e)] {
            tie.set(tie.get() || !same(at(x + dx, y + dy)));
        }
        mid.map_or(1.0, |(_, z, _)| map.depth(z).min(1.0))
    };
    let hits: Vec<_> = (0..w * h)
        .map(|i| trace(f.slabs, CAMERA.eye, ray(r, i % w, i / w)))
        .collect();
    let scene = LinearScene {
        linear: &f.linear,
        sun_dir: NIGHT.dir,
        locals: f.lamps,
        wetness: 0.0,
        eye: CAMERA.eye,
    };
    let mut out = vec![None; hits.len()];
    let (mut ties, mut penumbra) = (0, 0);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = (y * w + x) as usize;
            let Some((s, t, n)) = hits[i] else { continue };
            let inside = (0..9).all(|k| {
                let j = i + (k / 3) * w as usize + k % 3 - w as usize - 1;
                hits[j].is_some_and(|h| h.0 == s && h.2 == n)
            });
            if !inside {
                continue;
            }
            let p = &f.slabs[s].params;
            let pos = CAMERA.eye + ray(r, x, y) * t;
            let surface = LinearSurface {
                pos,
                normal: n,
                albedo: lit::linear(p.tint),
                emissive: Vec3::ZERO,
                gloss: p.gloss as f32 / 255.0,
                metal: p.metal as f32 / 255.0,
            };
            tie.set(false);
            let soft = std::cell::Cell::new(false);
            let visible = |l: usize| {
                let Some(m) = marks.iter().position(|m| m.is_of(&f.lamps[l])) else {
                    return 1.0;
                };
                if p.flags.no_shadow_receive() {
                    return 1.0;
                }
                let map = &maps[m];
                let got = map.visibility(pos, n, &|face, x, y| texel(map, face, x, y));
                soft.set(soft.get() || got > 1.0 - map.strength + 1e-3 && got < 0.999);
                got
            };
            let c = lit::shade_linear_lamps(&surface, &scene, 1.0, &visible);
            if tie.get() {
                ties += 1;
                continue;
            }
            penumbra += soft.get() as u32;
            out[i] = Some(lit::display(c));
        }
    }
    (out, ties, penumbra)
}

/// Both T&L paths within 2/255 of the core over the whole frame.
fn hold(r: &mut PcRenderer, name: &str, f: &View) -> Vec<u8> {
    let (want, ties, penumbra) = reference(r, f);
    let checked = want.iter().flatten().count();
    assert!(checked * 10 > want.len() * 6, "{name}: {checked} checked");
    assert!(penumbra > 100, "{name}: {penumbra} pixels in a penumbra");
    let mut first = Vec::new();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let img = frame(r, f);
        let path = if hw { "gpu" } else { "cpu" };
        save(r, &format!("{name}_{path}"), &img);
        let off = |i: usize, c: &Color| {
            let got = &img[i * 4..];
            [c.r, c.g, c.b]
                .iter()
                .zip(got)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap()
        };
        let (worst, at) = want
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.as_ref().map(|c| (off(i, c), i)))
            .max()
            .unwrap();
        println!(
            "{name} {path}: worst {worst}/255, {checked} checked, {ties} ties, {penumbra} soft"
        );
        let w = r.internal_size().0 as usize;
        assert!(
            worst <= 2,
            "{name} {path}: {worst}/255 at ({}, {}): {:?}, not {:?}",
            at % w,
            at / w,
            &img[at * 4..at * 4 + 3],
            want[at]
        );
        if hw {
            first = img;
        }
    }
    r.set_hw_tnl(true);
    first
}

const SPOT: LocalLight = LocalLight::spot(
    Vec3::new(2.6, 3.4, -1.8),
    Vec3::new(-0.62, -0.95, 0.8),
    0.35,
    0.62,
    Color::rgb(130, 170, 255),
    9.0,
)
.with_intensity(3.0);

/// The acceptance of issue #265 and more: a point light, a box and a wall;
/// a spot; the two at once with their own strength, bias and softness; a
/// spot too wide for one face.
#[test]
fn both_paths_draw_what_the_core_computes() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let point = [LightShadow::of(&LAMP)];
    let img = hold(
        &mut r,
        "point",
        &View {
            slabs: &slabs,
            lamps: &[LAMP],
            shadows: &point,
            linear: DIM,
        },
    );
    golden(&r, &img, "lamp_shadow_point");
    hold(
        &mut r,
        "spot",
        &View {
            slabs: &slabs,
            lamps: &[SPOT],
            shadows: &[LightShadow::of(&SPOT).with_softness(0)],
            linear: LinearLight {
                falloff: LocalFalloff::InverseSquare,
                ..DIM
            },
        },
    );
    // Marked in another order than the lamps', and an unmarked one between.
    // The floor and the wall shine: a shadow takes the highlight too.
    let mut shiny = room();
    for s in &mut shiny[..2] {
        s.params.gloss = 70;
    }
    let fill = LocalLight::point(v(2.0, 2.0, -2.0), Color::rgb(90, 60, 60), 6.0);
    hold(
        &mut r,
        "two",
        &View {
            slabs: &shiny,
            lamps: &[LAMP, fill, SPOT],
            shadows: &[
                LightShadow::of(&SPOT).with_strength(0.4).with_bias(0.05),
                LightShadow::of(&LAMP).with_strength(0.7).with_softness(255),
            ],
            linear: DIM,
        },
    );
    let wide = LocalLight::spot(LAMP.pos, v(0.4, -0.7, 0.6), 0.9, 1.35, LAMP.color, 7.0)
        .with_intensity(3.0);
    hold(
        &mut r,
        "wide_spot",
        &View {
            slabs: &slabs,
            lamps: &[wide],
            shadows: &[LightShadow::of(&wide)],
            linear: DIM,
        },
    );
    // A long low wall whose middle is out of the lamp's reach, and off most
    // of the faces its end is on.
    let mut long = room();
    long[2] = slab(
        v(-9.9, 0.25, 0.5),
        v(20.0, 0.5, 0.3),
        Color::rgb(220, 120, 90),
    );
    hold(
        &mut r,
        "long_wall",
        &View {
            slabs: &long,
            lamps: &[LAMP],
            shadows: &point,
            linear: DIM,
        },
    );
    // The modules of ADR 0069 and ADR 0083: what mirrors its surroundings,
    // and metals whose own highlight the shadow takes too.
    for (i, s) in shiny.iter_mut().enumerate() {
        (s.params.gloss, s.params.metal) = (110, if i == 0 { 255 } else { 130 });
    }
    for (name, grazing, metal_shine) in [("mirrors", 0.0, 0.0), ("measured", 1.0, 1.0)] {
        hold(
            &mut r,
            name,
            &View {
                slabs: &shiny,
                lamps: &[LAMP],
                shadows: &[LightShadow::of(&LAMP).with_strength(0.8)],
                linear: LinearLight {
                    metal_shine,
                    reflection: Reflection {
                        sky: v(0.10, 0.14, 0.22),
                        horizon: v(0.12, 0.10, 0.08),
                        ground: v(0.05, 0.04, 0.03),
                        strength: 1.0,
                        grazing,
                    },
                    ..DIM
                },
            },
        );
    }
}

fn golden(r: &PcRenderer, img: &[u8], name: &str) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, r.internal_size(), img);
        return;
    }
    let file = std::fs::File::open(&path).expect("TRINO_BLESS=1 writes the golden");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut want).unwrap();
    assert_eq!(want.len(), img.len(), "{name}: another size");
    let far = want.iter().zip(img).filter(|(a, b)| a.abs_diff(**b) > 3);
    let far = far.count();
    // Shadow edges may land a texel's rounding apart on another driver.
    assert!(far <= img.len() / 500, "{name}: {far} values off");
}

/// The linear light of a pixel.
fn light(img: &[u8], i: usize) -> Vec3 {
    lit::linear(Color::rgb(img[i * 4], img[i * 4 + 1], img[i * 4 + 2]))
}

/// A strength of 0.7 takes 70 % of that lamp's light, measured in linear
/// light on the frames alone, and nothing of the other lamp's or the
/// ambient's.
#[test]
fn a_strength_of_seven_tenths_takes_seventy_percent() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let other = LocalLight::point(v(2.0, 3.0, -2.0), Color::rgb(120, 130, 200), 8.0);
    let mark = LightShadow::of(&LAMP);
    let mut shot = |lamps: &[LocalLight], shadows: &[LightShadow]| {
        let f = View {
            slabs: &slabs,
            lamps,
            shadows,
            linear: DIM,
        };
        frame(&mut r, &f)
    };
    let without = shot(&[other], &[]);
    let lit = shot(&[LAMP, other], &[]);
    let whole = shot(&[LAMP, other], &[mark]);
    let most = shot(&[LAMP, other], &[mark.with_strength(0.7)]);
    let (mut umbra, mut sum) = (0, 0.0);
    for i in 0..whole.len() / 4 {
        let lamp = light(&lit, i).x - light(&without, i).x;
        // In the umbra, where the lamp shone enough to measure and no more
        // than a pixel holds.
        if lit[i * 4] == 255 || whole[i * 4..i * 4 + 4] != without[i * 4..i * 4 + 4] || lamp < 0.1 {
            continue;
        }
        umbra += 1;
        let taken = light(&lit, i).x - light(&most, i).x;
        sum += taken / lamp;
        // Three frames rounded to 8 bits: a step and a half of the brightest.
        let red = lit[i * 4];
        let step = light(&[red, 0, 0], 0).x - light(&[red - 1, 0, 0], 0).x;
        let off = (taken - 0.7 * lamp).abs();
        assert!(off < 1.5 * step, "pixel {i}: {} taken", taken / lamp);
    }
    assert!(umbra > 300, "{umbra} pixels in the umbra");
    let mean = sum / umbra as f32;
    println!("{umbra} pixels in the umbra, {mean:.4} of the lamp taken");
    assert!((mean - 0.7).abs() < 0.005, "{mean} taken");
}

/// A frame that marks no lamp is the frame without the call, byte for byte,
/// before and after frames that did, and draws no map.
#[test]
fn a_frame_without_a_marked_lamp_is_the_old_frame() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let on = [LightShadow::of(&LAMP)];
    let elsewhere = [LightShadow {
        pos: v(5.0, 1.0, 0.0),
        ..on[0]
    }];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut view = View {
            slabs: &slabs,
            lamps: &[LAMP, SPOT],
            shadows: &[],
            linear: DIM,
        };
        let old = frame(&mut r, &view);
        view.shadows = &on;
        assert!(frame(&mut r, &view) != old, "the mark draws nothing");
        let none = [on[0].with_strength(0.0)];
        let nan = [LightShadow {
            radius: f32::NAN,
            ..on[0]
        }];
        for (name, shadows) in [
            ("no mark", &[][..]),
            ("a strength of 0", &none),
            ("a radius that is no number", &nan),
            ("a mark of no lamp", &elsewhere),
        ] {
            view.shadows = shadows;
            assert!(frame(&mut r, &view) == old, "{name}, {hw}");
            assert_eq!(faces_drawn(&r), 0, "{name}");
        }
    }
}

/// A map is kept while nothing it shows changes, and drawn again when the
/// lamp or a caster moves: only the faces that see the caster.
#[test]
fn a_still_map_is_kept_and_a_moved_one_drawn_again() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(mut r), Some(mut fresh)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    // Every frame against a renderer that never drew one before.
    let mut step =
        |what: &str, slabs: &[Slab], lamps: &[LocalLight], want: &dyn Fn(u32) -> bool| {
            let shadows: Vec<_> = lamps.iter().map(LightShadow::of).collect();
            let f = View {
                slabs,
                lamps,
                shadows: &shadows,
                linear: DIM,
            };
            let img = frame(&mut r, &f);
            let n = faces_drawn(&r);
            assert!(want(n), "{what}: {n} faces drawn");
            // (Forget what the other one kept: another lamp, then this one.)
            let away = LocalLight::point(v(90.0, 0.0, 0.0), Color::WHITE, 1.0);
            frame(
                &mut fresh,
                &View {
                    slabs,
                    lamps: &[away, away],
                    shadows: &[LightShadow::of(&away)],
                    linear: DIM,
                },
            );
            assert!(img == frame(&mut fresh, &f), "{what}: a stale map");
            img
        };
    let still = room();
    let all = |n: u32| n == 6;
    let none = |n: u32| n == 0;
    let first = step("first", &still, &[LAMP], &all);
    assert!(step("still", &still, &[LAMP], &none) == first);
    // A flicker is no move.
    step("flicker", &still, &[LAMP.with_intensity(2.0)], &none);
    let mut lamp = LAMP;
    lamp.pos.x += 0.01;
    step("lamp moved", &still, &[lamp], &all);
    step("lamp still", &still, &[lamp], &none);
    let mut moved = room();
    moved[2].at.x += 0.02;
    step("box moved", &moved, &[lamp], &|n| (1..6).contains(&n));
    step("box still", &moved, &[lamp], &none);
    // What casts nothing, or is out of reach, redraws nothing.
    moved.push(
        slab(v(0.6, 0.3, -1.2), v(0.3, 0.3, 0.3), Color::WHITE)
            .with(|p| p.shadow = ShadowCast::None),
    );
    step("no caster", &moved, &[lamp], &none);
    moved.push(slab(v(40.0, 0.0, 0.0), v(1.0, 1.0, 1.0), Color::WHITE));
    step("far caster", &moved, &[lamp], &none);
    moved.pop();
    moved.remove(2);
    step("box gone", &moved, &[lamp], &|n| (1..6).contains(&n));
    // A second lamp's map is its own; the first one's stays.
    step("second lamp", &moved, &[lamp, SPOT], &|n| n >= 1);
    step("two still", &moved, &[lamp, SPOT], &none);
    let mut spot = SPOT;
    spot.pos.x -= 0.05;
    step("spot moved", &moved, &[lamp, spot], &|n| n == 1);
}

/// A mesh of vertices and no triangle, marked as a caster, casts nothing:
/// alone in the faces to draw it once had wgpu refuse an empty vertex buffer.
#[test]
fn a_caster_without_triangles_casts_nothing() {
    const POINTS: ModelId = ModelId(0x8402);
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let points = [v(-0.5, 0.0, 0.0), v(0.5, 0.0, 0.0), v(0.0, 0.5, 0.0)]
        .map(|p| DynVertex::new(p, v(0.0, 0.0, -1.0), Color::WHITE));
    let points = DynamicMesh::new(&points, &[]);
    let mut blob = vec![0; points.tmdl_len().unwrap()];
    points.write_tmdl(&mut blob).unwrap();
    r.upload_mesh(POINTS, blob);
    let caster = ModelParams {
        shadow: ShadowCast::Mesh,
        ..ModelParams::DEFAULT
    };
    let floor = [room()[0].with(|p| p.shadow = ShadowCast::None)];
    let shadows = [LightShadow::of(&LAMP)];
    let f = View {
        slabs: &floor,
        lamps: &[LAMP],
        shadows: &shadows,
        linear: DIM,
    };
    let near = |x: f32, mirror: f32| {
        Transform3 {
            position: v(LAMP.pos.x + x, LAMP.pos.y - 0.6, LAMP.pos.z),
            rotation: Vec3::ZERO,
            scale: v(mirror, 1.0, 1.0),
        }
        .matrix()
    };
    for gpu in [true, false] {
        r.set_hw_tnl(gpu);
        let bare = frame(&mut r, &f);
        // Alone, as a model and as a dynamic mesh, then beside a real caster:
        // under the lamp's map and under the sun's.
        for sun in [false, true] {
            for beside in [false, true] {
                let mut shot = |empty: bool, x: f32| {
                    start(&mut r, &f);
                    r.set_shadows(sun.then_some(&ShadowSettings::DEFAULT));
                    draw(&mut r, f.slabs);
                    if empty {
                        for mirror in [1.0, -1.0] {
                            let at = near(x, mirror);
                            r.draw_model_matrix(POINTS, &at, Material::VertexLit, &caster);
                            r.draw_mesh(&points, &at, &caster);
                        }
                    }
                    if beside {
                        draw(&mut r, &room()[2..3]);
                    }
                    r.end_frame();
                    (faces_drawn(&r), r.read_offscreen())
                };
                let (_, want) = shot(false, 0.0);
                let (faces, got) = shot(true, 0.1);
                let what = format!("GPU path {gpu}, sun {sun}, beside {beside}");
                assert!(faces > 0, "{what}: the maps were kept, nothing tested");
                assert!(got == want, "{what}: something was cast");
                assert!(beside || got == bare || sun, "{what}: another picture");
            }
        }
    }
}

/// A mesh written again under the same handle casts its new shape.
#[test]
fn a_rewritten_mesh_casts_its_new_shape() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let shadows = [LightShadow::of(&LAMP)];
    let f = View {
        slabs: &slabs[..2],
        lamps: &[LAMP],
        shadows: &shadows,
        linear: DIM,
    };
    let mut with = |size: f32| {
        let p = |x: f32, y: f32| v(x * size, 0.6 + y * size, 0.7);
        let n = v(0.0, 0.0, -1.0);
        let verts = [p(-1.0, -1.0), p(-1.0, 1.0), p(1.0, 1.0), p(1.0, -1.0)]
            .map(|p| DynVertex::new(p, n, Color::WHITE));
        start(&mut r, &f);
        draw(&mut r, f.slabs);
        let mesh = DynamicMesh::new(&verts, &[0, 1, 2, 0, 2, 3]);
        let params = ModelParams {
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        r.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
        r.end_frame();
        (r.read_offscreen(), faces_drawn(&r))
    };
    let (small, _) = with(0.2);
    let (big, drawn) = with(0.5);
    assert!(drawn > 0 && small != big);
    // The same shape again is no change, though the game wrote it again.
    let (again, drawn) = with(0.5);
    assert!(drawn == 0 && again == big, "{drawn} faces for a still mesh");
    assert!(with(0.2).0 == small);
}

/// `r`'s frame against one of a renderer that kept nothing (`fresh`, whose
/// maps are of another lamp by then).
fn hold_fresh(r: &mut PcRenderer, fresh: &mut PcRenderer, what: &str, f: &View) -> (Vec<u8>, u32) {
    let img = frame(r, f);
    let faces = faces_drawn(r);
    let away = LocalLight::point(v(90.0, 0.0, 0.0), Color::WHITE, 1.0);
    let other = View {
        lamps: &[away],
        shadows: &[LightShadow::of(&away)],
        ..*f
    };
    frame(fresh, &other);
    assert!(img == frame(fresh, f), "{what}: a stale map");
    (img, faces)
}

/// What a map is drawn from beside its casters' places: the `near` and the
/// reach of its lamp, which its faces' matrices don't hold, and the shape
/// under a handle. A caster's place in the frame's draws is no part of it.
#[test]
fn a_kept_map_knows_what_it_was_drawn_from() {
    const SHAPE: ModelId = ModelId(0x8405);
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(mut r), Some(mut fresh)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    let slabs = room();
    let near = LocalLight {
        radius: 5.0,
        ..LAMP
    };
    let mark = LightShadow::of(&LAMP);
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for (what, lamp, mark) in [
        ("first", LAMP, mark),
        // Past the whole box: a part of it would cast the same shadow.
        ("another near", LAMP, mark.with_near(1.8)),
        ("another reach", near, LightShadow::of(&near).with_near(1.8)),
    ] {
        let f = View {
            slabs: &slabs,
            lamps: &[lamp],
            shadows: &[mark],
            linear: DIM,
        };
        let (img, faces) = hold_fresh(&mut r, &mut fresh, what, &f);
        assert_eq!(faces, 6, "{what}");
        assert!(!seen.contains(&img), "{what} changes nothing");
        assert_eq!(hold_fresh(&mut r, &mut fresh, what, &f).1, 0, "{what}");
        seen.push(img);
    }

    // The same draws from last to first.
    let mut f = View {
        slabs: &slabs,
        lamps: &[LAMP],
        shadows: &[mark],
        linear: DIM,
    };
    hold_fresh(&mut r, &mut fresh, "again", &f);
    let mut back = room();
    back.reverse();
    f.slabs = &back;
    let (_, faces) = hold_fresh(&mut r, &mut fresh, "reversed", &f);
    assert_eq!(faces, 0, "the casters' order drew them again");

    // A model loaded again under its handle, its draw as it was.
    let quad = |s: f32| {
        let n = v(0.0, 0.0, -1.0);
        let verts = [(-s, -1.0), (-s, 1.0), (s, 1.0), (s, -1.0)]
            .map(|(x, y)| DynVertex::new(v(x, y, 0.0), n, Color::WHITE));
        let mesh = DynamicMesh::new(&verts, &[0, 1, 2, 0, 2, 3]);
        let mut blob = vec![0; mesh.tmdl_len().unwrap()];
        mesh.write_tmdl(&mut blob).unwrap();
        blob
    };
    f.slabs = &slabs[..2];
    let shot = |r: &mut PcRenderer| {
        start(r, &f);
        draw(r, f.slabs);
        let at = Transform3 {
            position: v(0.2, 0.6, 0.7),
            rotation: Vec3::ZERO,
            scale: Vec3::ONE * 0.5,
        };
        let params = ModelParams {
            shadow: ShadowCast::Mesh,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(SHAPE, &at.matrix(), Material::VertexLit, &params);
        r.end_frame();
        (r.read_offscreen(), faces_drawn(r))
    };
    r.upload_mesh(SHAPE, quad(0.3));
    let (narrow, _) = shot(&mut r);
    assert_eq!(shot(&mut r).1, 0);
    r.upload_mesh(SHAPE, quad(1.0));
    let (wide, faces) = shot(&mut r);
    assert!(faces > 0 && wide != narrow, "{faces} faces");
    fresh.upload_mesh(SHAPE, quad(1.0));
    assert!(wide == shot(&mut fresh).0, "the shape before the reload");
}

/// The two places are for the marks some draw's light list has: a mark of a
/// lamp nothing is lit by, or of one named twice, takes none, and of three
/// that show the first two are taken.
#[test]
fn only_marks_a_draw_uses_take_a_place() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let off = |x: f32| LocalLight::point(v(x, 2.0, -2.0), Color::WHITE, 5.0);
    let third = LocalLight::point(v(2.4, 1.6, -0.6), Color::rgb(120, 200, 140), 6.0);
    let mark = |l: &LocalLight| LightShadow::of(l);
    // Each slab has its own list: only the last one's has the third lamp.
    let lists: [&[LocalLight]; 2] = [&[LAMP, SPOT], &[LAMP, third, SPOT]];
    let mut shot = |marks: &[LightShadow]| {
        let f = View {
            slabs: &slabs,
            lamps: lists[0],
            shadows: marks,
            linear: DIM,
        };
        start(&mut r, &f);
        for (i, s) in slabs.iter().enumerate() {
            r.set_local_lights(lists[(i == 0) as usize]);
            draw(&mut r, std::slice::from_ref(s));
        }
        r.end_frame();
        r.read_offscreen()
    };
    let none = shot(&[]);
    let one = shot(&[mark(&LAMP)]);
    let two = shot(&[mark(&LAMP), mark(&third)]);
    assert!(one != none && two != one);
    let unused = [off(-3.0), off(0.0), off(3.0)];
    let [a, b, c] = unused.each_ref().map(mark);
    assert!(shot(&[a, b, mark(&LAMP)]) == one, "two unused marks first");
    assert!(shot(&[a, mark(&LAMP), b, c, mark(&third)]) == two);
    assert!(
        shot(&[mark(&LAMP), mark(&LAMP), mark(&third)]) == two,
        "a mark given twice"
    );
    let three = shot(&[mark(&LAMP), mark(&third), mark(&SPOT)]);
    assert!(three == two, "the first two, not the third");
}

/// A mirrored, stretched and leaning caster (ADR 0081) casts what the mesh
/// baked in that place does, on both T&L paths.
#[test]
fn a_mirrored_and_stretched_caster_casts_as_the_baked_one() {
    const WEDGE: ModelId = ModelId(0x8406);
    const PLACED: ModelId = ModelId(0x8407);
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // A corner of a box, like none of its mirror images.
    let p = [
        v(0.0, 0.0, 0.0),
        v(1.0, 0.0, 0.0),
        v(0.0, 0.5, 0.0),
        v(0.0, 0.0, 0.7),
    ];
    let blob = |m: &Mat34| {
        let mut verts = Vec::new();
        for f in [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]] {
            let [a, b, c] = f.map(|i| p[i]);
            let n = (b - a).cross(c - a).normalized();
            let mut tri = [a, b, c]
                .map(|q| DynVertex::new(m.transform_point(q), m.transform_normal(n), Color::WHITE));
            if m.mirrors() {
                tri.swap(1, 2);
            }
            verts.extend(tri);
        }
        let idx: Vec<u16> = (0..12).collect();
        let mesh = DynamicMesh::new(&verts, &idx);
        let mut blob = vec![0; mesh.tmdl_len().unwrap()];
        mesh.write_tmdl(&mut blob).unwrap();
        blob
    };
    let mut lean = Transform3 {
        position: v(0.7, 0.3, 0.6),
        rotation: v(0.0, 0.4, 0.2),
        scale: v(-0.8, 1.7, 0.6),
    }
    .matrix();
    lean.m[0][1] += 0.3;
    assert!(lean.mirrors());
    r.upload_mesh(WEDGE, blob(&Mat34::IDENTITY));
    r.upload_mesh(PLACED, blob(&lean));
    let slabs = room();
    let mark = [LightShadow::of(&LAMP)];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        let mut shot = |id: ModelId, m: &Mat34, shadow: ShadowCast| {
            let f = View {
                slabs: &slabs[..2],
                lamps: &[LAMP],
                shadows: &mark,
                linear: DIM,
            };
            start(&mut r, &f);
            draw(&mut r, f.slabs);
            let params = ModelParams {
                shadow,
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(id, m, Material::VertexLit, &params);
            r.end_frame();
            (r.read_offscreen(), faces_drawn(&r))
        };
        let baked = shot(PLACED, &Mat34::IDENTITY, ShadowCast::Mesh).0;
        let (got, faces) = shot(WEDGE, &lean, ShadowCast::Mesh);
        let none = shot(WEDGE, &lean, ShadowCast::None).0;
        let far = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert!(faces > 0);
        assert!(far(&got, &none) > 2000, "no shadow: {}", far(&got, &none));
        assert!(far(&got, &baked) < 40, "hw {hw}: {}", far(&got, &baked));
    }
}

/// `precompile` with the linear tier asked for: a room's first marked frame
/// builds no pipeline, single-sampled or not, under the post stack or not,
/// and is the frame a cold renderer draws. Without it that frame builds them.
#[test]
fn a_warmed_first_marked_frame_builds_nothing() {
    use trino_core::{LinearPasses, PrecompileRequest};
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(mut cold), Some(mut warm)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    let slabs = room();
    let mark = [LightShadow::of(&LAMP)];
    let linear = LinearLight {
        metal_shine: 1.0,
        ..DIM
    };
    let passes = LinearPasses::of(&linear).with_lamp_shadows();
    let s = warm.precompile(&PrecompileRequest::EVERYTHING.with_linear(passes).blocking());
    assert!(s.is_done() && s.total > 0, "{s:?}");
    let again = warm.precompile(&PrecompileRequest::EVERYTHING.with_linear(passes).blocking());
    assert_eq!(again.total, 0, "{again:?}");
    // What the uploads and the request itself built counts in the first
    // frame: an empty one.
    for r in [&mut cold, &mut warm] {
        r.begin_frame(Color::BLACK);
        r.end_frame();
    }
    let mut built = 0;
    for msaa in [false, true] {
        for post in [false, true] {
            for marks in [&mark[..], &[]] {
                let shot = |r: &mut PcRenderer| {
                    r.set_msaa(msaa);
                    let f = View {
                        slabs: &slabs,
                        lamps: &[LAMP],
                        shadows: marks,
                        linear,
                    };
                    start(r, &f);
                    r.set_post(post.then_some(&trino_core::PostSettings::DEFAULT));
                    draw(r, f.slabs);
                    r.end_frame();
                    (r.read_offscreen(), r.frame_times().pipelines)
                };
                let (want, n) = shot(&mut cold);
                built += n;
                let (got, n) = shot(&mut warm);
                let what = format!("msaa {msaa}, post {post}, {} marks", marks.len());
                assert_eq!(n, 0, "{what}: pipelines built in the frame");
                assert!(got == want, "{what}: another picture");
            }
        }
    }
    assert!(built > 0, "a cold renderer builds them in its frames");
}

/// The same for a frame that mirrors a sky by table (ADR 0089): the request
/// names it, builds as many pipelines as one without a table (a rung, never
/// another set beside it), and the frame then builds none.
#[test]
fn a_warmed_first_tabled_frame_builds_nothing() {
    use trino_core::{LinearPasses, PrecompileRequest};
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let linear = LinearLight {
        reflection: trino_core::lit::Reflection {
            strength: 1.0,
            grazing: 1.0,
            ..trino_core::lit::Reflection::OFF
        },
        metal_shine: 1.0,
        ..DIM
    };
    let marks = LinearPasses::of(&linear).with_lamp_shadows();
    let mut totals = Vec::new();
    for passes in [marks, marks.with_sky_table()] {
        let Some(mut r) = headless(SimProfile::Native) else {
            return;
        };
        let s = r.precompile(&PrecompileRequest::EVERYTHING.with_linear(passes).blocking());
        assert!(s.is_done(), "{s:?}");
        totals.push(s.total);
        r.begin_frame(Color::BLACK);
        r.end_frame();
        if passes == marks {
            continue;
        }
        let slabs = room();
        let table = trino_core::lit::SkyTable::bake(&|y| trino_core::Vec3::ONE * (y + 1.0));
        for msaa in [false, true] {
            for post in [false, true] {
                for shadows in [&[LightShadow::of(&LAMP)][..], &[]] {
                    r.set_msaa(msaa);
                    let f = View {
                        slabs: &slabs,
                        lamps: &[LAMP],
                        shadows,
                        linear,
                    };
                    start(&mut r, &f);
                    let sky_table = r.push_sky(&table);
                    assert!(sky_table.is_some());
                    r.set_linear_light(Some(&LinearLight {
                        sky_table,
                        ..linear
                    }));
                    r.set_post(post.then_some(&trino_core::PostSettings::DEFAULT));
                    draw(&mut r, f.slabs);
                    r.end_frame();
                    let n = r.frame_times().pipelines;
                    assert_eq!(n, 0, "msaa {msaa}, post {post}, {} marks", shadows.len());
                }
            }
        }
    }
    assert_eq!(totals[0], totals[1], "a table is a rung, not one more set");
}

/// A game that precompiled for its tables alone: the frames without one (no
/// reflection, three colors, the measured terms, an id of another frame)
/// build nothing, single-sampled or not, under the post stack or not, marked
/// or not, and draw a cold renderer's picture. So does one that comes while
/// the request still runs.
///
/// One renderer at a time: the three together hold some 1,290 pipelines, and
/// the GPU of a virtual Mac (`Apple Paravirtual device`, CI's) refuses the
/// next with about 1,200 alive.
#[test]
fn a_frame_without_a_table_takes_the_tables_modules() {
    use trino_core::lit::{Reflection, SkyTable};
    use trino_core::{LinearPasses, PrecompileRequest};
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let mirrors = LinearLight {
        reflection: Reflection {
            sky: Vec3::new(0.2, 0.4, 0.9),
            strength: 1.0,
            ..Reflection::OFF
        },
        ..DIM
    };
    let measured = LinearLight {
        metal_shine: 1.0,
        ..mirrors
    };
    let passes = LinearPasses::of(&measured)
        .with_sky_table()
        .with_lamp_shadows();
    let request = PrecompileRequest::EVERYTHING.with_linear(passes);
    // An id that is another frame's by the time it is drawn with.
    let old_id = |r: &mut PcRenderer| {
        r.begin_frame(Color::BLACK);
        let id = r.push_sky(&SkyTable::bake(&|_| Vec3::ONE));
        r.end_frame();
        id
    };
    let mut slabs = room();
    for s in &mut slabs {
        (s.params.gloss, s.params.metal) = (150, 180);
    }
    let mark = [LightShadow::of(&LAMP)];
    let shot = |r: &mut PcRenderer, linear, shadows: &[LightShadow], post: bool| {
        let f = View {
            slabs: &slabs,
            lamps: &[LAMP],
            shadows,
            linear,
        };
        start(r, &f);
        r.set_post(post.then_some(&trino_core::PostSettings::DEFAULT));
        draw(r, f.slabs);
        r.end_frame();
        (r.read_offscreen(), r.frame_times().pipelines)
    };
    // Every frame of one renderer: what it is, its picture, what it built.
    let all = |r: &mut PcRenderer, sky_table| {
        r.begin_frame(Color::BLACK);
        r.end_frame();
        let stale = LinearLight {
            sky_table,
            ..measured
        };
        let mut out = Vec::new();
        for msaa in [false, true] {
            r.set_msaa(msaa);
            for post in [false, true] {
                for marks in [&mark[..], &[]] {
                    for (name, linear) in [
                        ("plain", DIM),
                        ("mirrors", mirrors),
                        ("measured", measured),
                        ("an old id", stale),
                    ] {
                        let (picture, n) = shot(r, linear, marks, post);
                        let what =
                            format!("{name}, msaa {msaa}, post {post}, {} marks", marks.len());
                        out.push((what, picture, n));
                    }
                }
            }
        }
        out
    };
    let Some(mut cold) = headless(SimProfile::Native) else {
        return;
    };
    let id = old_id(&mut cold);
    let wants = all(&mut cold, id);
    drop(cold);
    let built: u32 = wants.iter().map(|w| w.2).sum();
    assert!(built > 0, "a cold renderer builds them in its frames");

    let Some(mut warm) = headless(SimProfile::Native) else {
        return;
    };
    let id = old_id(&mut warm);
    let s = warm.precompile(&request.blocking());
    assert!(s.is_done() && s.total > 0, "{s:?}");
    let gots = all(&mut warm, id);
    assert_eq!(gots.len(), wants.len());
    for ((what, got, n), (_, want, _)) in gots.iter().zip(&wants) {
        assert_eq!(*n, 0, "{what}: pipelines built in the frame");
        let off = want.iter().zip(got).map(|(a, b)| a.abs_diff(*b)).max();
        // (Another module: its sums may round apart.)
        assert!(off <= Some(1), "{what}: {off:?} apart");
    }
    let plain = PrecompileRequest::EVERYTHING.with_linear(LinearPasses::default());
    let missing = warm.precompile(&plain).total;
    assert!(missing > 0);
    drop(warm);

    // While the request runs the frame takes the job it needs from it; the
    // plain rung is never built.
    let Some(mut busy) = headless(SimProfile::Native) else {
        return;
    };
    assert!(busy.precompile(&request).total > 0);
    shot(&mut busy, DIM, &[], false);
    while !busy.precompile_status().is_done() {
        busy.begin_frame(Color::BLACK);
        busy.end_frame();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(busy.precompile(&request).total, 0, "all of it is there");
    let left = busy.precompile(&plain).total;
    assert_eq!(missing, left, "the frame built a plain one");
}

/// What the first marked frame of a room costs the CPU, cold and after the
/// request at the load. In release: `MESA_SHADER_CACHE_DISABLE=true cargo
/// test --release -p trino-platform-pc --test lamp_shadows first_frame --
/// --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn first_frame_cost() {
    use trino_core::{LinearPasses, PrecompileRequest};
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let slabs = room();
    let mark = [LightShadow::of(&LAMP)];
    let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
    for warm in [false, true] {
        // A renderer each: what one built stays built.
        for _ in 0..3 {
            let Some(mut r) = headless(SimProfile::Native) else {
                return;
            };
            println!("adapter: {}", r.adapter_info());
            // The room without the mark first: that is the hitch in a match.
            let passes = LinearPasses::of(&DIM);
            let base = PrecompileRequest::EVERYTHING.with_linear(passes).blocking();
            r.precompile(&base);
            let shot = |shadows: &[LightShadow], r: &mut PcRenderer| {
                let f = View {
                    slabs: &slabs,
                    lamps: &[LAMP],
                    shadows,
                    linear: DIM,
                };
                let t = std::time::Instant::now();
                start(r, &f);
                draw(r, f.slabs);
                r.end_frame();
                ms(t)
            };
            for _ in 0..3 {
                shot(&[], &mut r);
            }
            let mut asked = 0.0;
            if warm {
                let t = std::time::Instant::now();
                r.precompile(&base.with_linear(passes.with_lamp_shadows()));
                asked = ms(t);
            }
            let (first, second) = (shot(&mark, &mut r), shot(&mark, &mut r));
            println!(
                "warm {warm}: the request {asked:.1} ms, first marked frame {first:.1} ms, the next {second:.2} ms"
            );
        }
    }
}

/// A mesh the game writes each frame casts what the same mesh baked does, on
/// both T&L paths, beside the sun's map or alone, and with another one
/// before it in the frame's buffers.
#[test]
fn a_dynamic_mesh_casts_as_the_baked_one() {
    const BAKED: ModelId = ModelId(0x8403);
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let n = v(0.0, 0.0, -1.0);
    let quad = |at: Vec3, s: f32| {
        [(-s, -s), (-s, s), (s, s), (s, -s)]
            .map(|(x, y)| DynVertex::new(at + v(x, y, 0.0), n, Color::WHITE))
    };
    let (small, big) = (quad(v(1.6, 0.8, 0.9), 0.2), quad(v(-0.2, 0.7, 0.7), 0.4));
    let idx = [0, 1, 2, 0, 2, 3];
    let meshes = [DynamicMesh::new(&small, &idx), DynamicMesh::new(&big, &idx)];
    for (i, m) in meshes.iter().enumerate() {
        let mut blob = vec![0; m.tmdl_len().unwrap()];
        m.write_tmdl(&mut blob).unwrap();
        r.upload_mesh(ModelId(BAKED.0 + i as u32), blob);
    }
    let slabs = room();
    let mark = [LightShadow::of(&LAMP)];
    let sun = ShadowSettings::DEFAULT;
    // Leaning and stretched: the caster's place is its matrix's.
    let mut lean = Transform3 {
        position: v(0.1, 0.1, 0.0),
        rotation: Vec3::ZERO,
        scale: v(1.0, 1.5, 1.0),
    }
    .matrix();
    lean.m[0][1] = 0.4;
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for sun in [None, Some(&sun)] {
            let mut shot = |dynamic: bool, shadow: ShadowCast| {
                let f = View {
                    slabs: &slabs[..2],
                    lamps: &[LAMP],
                    shadows: &mark,
                    linear: LinearLight {
                        sun: Vec3::ONE * 0.3,
                        ..DIM
                    },
                };
                start(&mut r, &f);
                r.set_shadows(sun);
                draw(&mut r, f.slabs);
                let params = ModelParams {
                    shadow,
                    ..ModelParams::DEFAULT
                };
                for (i, m) in meshes.iter().enumerate() {
                    if dynamic {
                        r.draw_mesh(m, &lean, &params);
                    } else {
                        let id = ModelId(BAKED.0 + i as u32);
                        r.draw_model_matrix(id, &lean, Material::VertexLit, &params);
                    }
                }
                r.end_frame();
                r.read_offscreen()
            };
            let baked = shot(false, ShadowCast::Mesh);
            assert!(baked != shot(false, ShadowCast::None), "no shadow, {hw}");
            let what = format!("hw {hw}, sun {}", sun.is_some());
            assert!(shot(true, ShadowCast::Mesh) == baked, "{what}");
        }
    }
}

/// A character's map follows its pose, not only its matrix: a clip at
/// another time casts what a renderer that never saw the first one draws,
/// and the same moment again draws nothing.
#[test]
fn a_walking_character_casts_its_pose() {
    use trino_asset_pipeline::rig::{Binding, chain};
    const COLUMN: ModelId = ModelId(0x8402);
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(mut r), Some(mut fresh)) =
        (headless(SimProfile::Native), headless(SimProfile::Native))
    else {
        return;
    };
    let rig = chain(8, 40, 8, 2.0, Binding::Two, 20).encode().unwrap();
    r.upload_mesh(COLUMN, rig.clone());
    fresh.upload_mesh(COLUMN, rig);
    let slabs = room();
    let shadows = [LightShadow::of(&LAMP)];
    let f = View {
        slabs: &slabs[..2],
        lamps: &[LAMP],
        shadows: &shadows,
        linear: DIM,
    };
    let at = Transform3 {
        position: v(0.8, 0.0, 1.0),
        rotation: Vec3::ZERO,
        scale: Vec3::ONE,
    }
    .matrix();
    let shot = |r: &mut PcRenderer, time: f32| {
        start(r, &f);
        draw(r, f.slabs);
        let params = ModelParams {
            shadow: ShadowCast::Mesh,
            anim: Some(AnimRef::new(ClipId::from_name("sway"), time)),
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(COLUMN, &at, Material::VertexLit, &params);
        r.end_frame();
        (r.read_offscreen(), faces_drawn(r))
    };
    let (first, _) = shot(&mut r, 0.1);
    assert_eq!(shot(&mut r, 0.1).1, 0, "the same pose");
    let (later, faces) = shot(&mut r, 0.6);
    assert!(faces > 0 && later != first);
    assert!(later == shot(&mut fresh, 0.6).0, "a stale pose");
    // The same poses as matrices (`push_joint_pose`): the same shadows, and
    // a map kept while they stay.
    let mut given = |time: f32| {
        let mut joints = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
        let clip = AnimRef::new(ClipId::from_name("sway"), time);
        let n = r.pose_joints(COLUMN, &clip, &mut joints);
        start(&mut r, &f);
        draw(&mut r, f.slabs);
        let anim = r.push_joint_pose(COLUMN, &joints[..n], None);
        assert!(anim.is_some());
        let params = ModelParams {
            shadow: ShadowCast::Mesh,
            anim,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(COLUMN, &at, Material::VertexLit, &params);
        r.end_frame();
        (r.read_offscreen(), faces_drawn(&r))
    };
    let far = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 1).count();
    let one = given(0.1);
    assert!(far(&one.0, &first) < 40, "{} values", far(&one.0, &first));
    assert_eq!(given(0.1).1, 0, "the same joints");
    let two = given(0.6);
    assert!(two.1 > 0, "another pose, a kept map");
    assert!(far(&two.0, &later) < 40, "{} values", far(&two.0, &later));
}

/// The sun's shadow and a lamp's in one frame each take their own light;
/// what doesn't receive, translucent draws and the unlit keep theirs.
#[test]
fn it_lives_with_the_suns_and_leaves_the_rest_alone() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let mark = [LightShadow::of(&LAMP)];
    let linear = LinearLight {
        sun: Vec3::ONE * 0.5,
        ..DIM
    };
    let sun = ShadowSettings::DEFAULT;
    let mut shot = |slabs: &[Slab], sun: Option<&ShadowSettings>, marks: &[LightShadow], view| {
        r.set_shadow_view(view);
        let f = View {
            slabs,
            lamps: &[LAMP],
            shadows: marks,
            linear,
        };
        start(&mut r, &f);
        r.set_shadows(sun);
        draw(&mut r, slabs);
        r.end_frame();
        r.read_offscreen()
    };
    let game = ShadowView::Game;
    let slabs = room();
    let none = shot(&slabs, None, &[], game);
    let suns = shot(&slabs, Some(&sun), &[], game);
    let lamps = shot(&slabs, None, &mark, game);
    let both = shot(&slabs, Some(&sun), &mark, game);
    let mut seen = 0;
    for i in 0..none.len() / 4 {
        let l = |img: &[u8]| light(img, i).y;
        if l(&none) > 0.8 {
            continue;
        }
        let want = l(&none) - (l(&none) - l(&suns)) - (l(&none) - l(&lamps));
        assert!((l(&both) - want).abs() < 0.02, "pixel {i}");
        seen += (l(&suns) < l(&none) - 0.05 && l(&lamps) < l(&none) - 0.05) as u32;
    }
    assert!(seen > 20, "{seen} pixels in both shadows");
    assert!(shot(&slabs, None, &mark, ShadowView::Off) == none);
    // Floor and wall refuse the shadow: only the rest can change.
    let refuse = |s: &Slab| s.with(|p| p.flags = DrawFlags::NO_SHADOW_RECEIVE);
    let all: Vec<Slab> = slabs.iter().map(refuse).collect();
    assert!(shot(&all, None, &mark, game) == none);
    for f in [
        (|p: &mut ModelParams| p.shading = trino_core::Shading::Unlit) as fn(&mut ModelParams),
        |p| p.tint.a = 120,
    ] {
        let all: Vec<Slab> = slabs.iter().map(|s| s.with(f)).collect();
        assert!(shot(&all, None, &mark, game) == shot(&all, None, &[], game));
    }
}

/// Render targets have no shadows, and drawing one leaves the screen's.
#[test]
fn a_render_target_is_lit_without_them() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let target = RenderTarget::new("targets/lamp", 160, 120);
    let mark = [LightShadow::of(&LAMP)];
    let plain = frame(
        &mut r,
        &View {
            slabs: &slabs,
            lamps: &[LAMP],
            shadows: &mark,
            linear: DIM,
        },
    );
    let mut shot = |shadows: &[LightShadow]| {
        let f = View {
            slabs: &slabs,
            lamps: &[LAMP],
            shadows,
            linear: DIM,
        };
        start(&mut r, &f);
        assert!(r.begin_target(&target, Color::BLACK));
        r.set_camera(&CAMERA);
        draw(&mut r, &slabs);
        r.end_target();
        r.set_camera(&CAMERA);
        draw(&mut r, &slabs);
        r.end_frame();
        (r.read_target(&target), r.read_offscreen())
    };
    let (off, _) = shot(&[]);
    let (on, screen) = shot(&mark);
    assert!(on == off, "a target shows a shadow");
    assert!(screen == plain, "the target changed the screen");
}

/// Every pipeline of a marked frame: the post stack's float scene, linear
/// blending over it and MSAA draw the shadow a plain frame draws.
#[test]
fn the_shadow_is_there_under_post_msaa_and_linear_blending() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let slabs = room();
    let blend = lit::LinearBlend {
        scene: true,
        ui: false,
        text: false,
    };
    let mark = [LightShadow::of(&LAMP)];
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for msaa in [false, true] {
            r.set_msaa(msaa);
            for (post, linear) in [(false, true), (true, false), (true, true)] {
                let mut shot = |shadows: &[LightShadow], extra: bool| {
                    let f = View {
                        slabs: &slabs,
                        lamps: &[LAMP],
                        shadows,
                        linear: DIM,
                    };
                    start(&mut r, &f);
                    if extra && post {
                        r.set_post(Some(&trino_core::PostSettings::DEFAULT));
                    }
                    if extra && linear {
                        r.set_linear_blend(Some(&blend));
                    }
                    draw(&mut r, &slabs);
                    r.end_frame();
                    r.read_offscreen()
                };
                let (plain, off) = (shot(&mark, false), shot(&[], true));
                let on = shot(&mark, true);
                assert!(on != off);
                let far = |a: &[u8], b: &[u8]| {
                    let d = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 2);
                    d.count()
                };
                // Antialiased edges may average light another way.
                let room = if msaa { on.len() / 50 } else { 0 };
                let n = far(&on, &plain);
                assert!(
                    n <= room,
                    "hw {hw} msaa {msaa} post {post} linear {linear}: {n}"
                );
            }
        }
    }
}

/// The consoles' looks have no such maps: the call changes nothing.
#[test]
fn console_profiles_ignore_it() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert_eq!(r.caps().max_shadowed_lights, 0);
        let slabs = room();
        let mut view = View {
            slabs: &slabs,
            lamps: &[LAMP],
            shadows: &[],
            linear: DIM,
        };
        let old = frame(&mut r, &view);
        let mark = [LightShadow::of(&LAMP)];
        view.shadows = &mark;
        assert!(frame(&mut r, &view) == old);
    }
}

/// What one marked point light costs per 1080p frame: kept, and with its six
/// faces drawn again every frame. In release: `TRINO_BENCH_SCALE=4 cargo test
/// --release -p trino-platform-pc --test lamp_shadows cost -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn lamp_shadow_cost_at_1080p() {
    let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let scale: u32 = std::env::var("TRINO_BENCH_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    r.set_internal_size(1920 * scale, 1080 * scale);
    println!("adapter: {}, {:?}", r.adapter_info(), r.internal_size());
    let mut slabs = room();
    for i in 0..200 {
        let at = v(
            (i % 20) as f32 * 0.4 - 4.0,
            0.1,
            (i / 20) as f32 * 0.4 - 2.0,
        );
        slabs.push(slab(at, v(0.15, 0.2, 0.15), Color::WHITE));
    }
    let mark = [LightShadow::of(&LAMP)];
    let mut block = |marks: &[LightShadow], moving: bool| {
        let mut ms: Vec<f64> = (0..60)
            .map(|i| {
                let mut lamp = LAMP;
                lamp.pos.y += if moving { (i % 7) as f32 * 1e-3 } else { 0.0 };
                let marks: Vec<_> = marks.iter().map(|_| LightShadow::of(&lamp)).collect();
                let f = View {
                    slabs: &slabs,
                    lamps: &[lamp],
                    shadows: &marks,
                    linear: DIM,
                };
                let t = std::time::Instant::now();
                start(&mut r, &f);
                draw(&mut r, &slabs);
                r.end_frame();
                r.wait_gpu();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 4]
    };
    let modes: [(&str, &[LightShadow], bool); 3] = [
        ("no mark", &[], false),
        ("kept", &mark, false),
        ("drawn again", &mark, true),
    ];
    for (_, marks, moving) in modes {
        block(marks, moving);
    }
    let rounds: Vec<[f64; 3]> = (0..11)
        .map(|_| modes.map(|(_, marks, moving)| block(marks, moving)))
        .collect();
    for (k, (name, ..)) in modes.iter().enumerate() {
        let mut d: Vec<f64> = rounds.iter().map(|r| r[k] - r[0]).collect();
        d.sort_by(f64::total_cmp);
        let mut t: Vec<f64> = rounds.iter().map(|r| r[k]).collect();
        t.sort_by(f64::total_cmp);
        println!(
            "{name}: {:.3} ms, {:+.3} ({:+.3}..{:+.3})",
            t[5], d[5], d[2], d[8]
        );
    }
}
