//! The sun's map in cascades on the PC (ADR 0135, issue #379): a 220 m
//! street with a 10 cm beam near the camera and a tower 150 m away. The
//! GPU against the core's reference (`CascadeLookup`), a pan without
//! crawling, no seam where the maps meet, the kept maps, both T&L paths,
//! the linear tier, MSAA, the warm-up, and one cascade as one map.
//! Golden: `tests/golden/pc/cascades_street.png` (`cargo xtask test
//! --bless`).
//!
//! `TRINO_SHADOW_SHOTS=<dir>` also writes the frames, for review.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

use trino_asset_pipeline::{Pivot, Primitive, Shape};
use trino_core::lamp_shadow::LightShadow;
use trino_core::lit::{LinearLight, ShadowLookup};
use trino_core::render3d::{Camera3, Light};
use trino_core::shadow::{box_fit, caster_sphere, light_axes};
use trino_core::shadow_cascades::{CascadeLookup, MAX_CASCADES, Splits};
use trino_core::{
    Color, DynVertex, DynamicMesh, LinearPasses, LocalLight, Material, ModelId, ModelParams,
    PrecompileRequest, Renderer, ShadowCast, ShadowSettings, SpriteId, Surface, SurfaceMaps,
    TextureImage, Transform3, Vec2, Vec3, math3d, math3d::Mat34,
};
use trino_platform_pc::{PcRenderer, ShadowView, SimProfile};

/// One GPU test at a time in this binary (see `local_lights.rs`).
static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless() -> Option<PcRenderer> {
    // Lavapipe (CI's Linux GPU) filters in bytes by itself: held to the
    // reference only with that off, set before the first device.
    static EXACT: std::sync::Once = std::sync::Once::new();
    // SAFETY: every test holds `gpu()` here, so nothing reads the
    // environment beside it.
    EXACT.call_once(|| unsafe { std::env::set_var("GALLIVM_PERF", "no_aos_sampling") });
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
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

// --- the street ---------------------------------------------------------------

/// A box of the street, by its corners.
#[derive(Clone, Copy)]
struct Block {
    min: Vec3,
    max: Vec3,
    color: [u8; 4],
    casts: bool,
}

impl Block {
    fn new(center: [f32; 3], size: [f32; 3], color: [u8; 4], casts: bool) -> Block {
        let c = Vec3::new(center[0], center[1], center[2]);
        let half = Vec3::new(size[0], size[1], size[2]) * 0.5;
        Block {
            min: c - half,
            max: c + half,
            color,
            casts,
        }
    }

    fn size(&self) -> [f32; 3] {
        let s = self.max - self.min;
        [s.x, s.y, s.z]
    }

    fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Where the ray enters: the distance along `d` and the face's normal.
    fn hit(&self, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
        let (o, d) = ([o.x, o.y, o.z], [d.x, d.y, d.z]);
        let (lo, hi) = (
            [self.min.x, self.min.y, self.min.z],
            [self.max.x, self.max.y, self.max.z],
        );
        let (mut near, mut far, mut axis) = (f32::MIN, f32::MAX, 0);
        for i in 0..3 {
            if d[i].abs() < 1e-9 {
                if o[i] < lo[i] || o[i] > hi[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((lo[i] - o[i]) / d[i], (hi[i] - o[i]) / d[i]);
            if a.min(b) > near {
                (near, axis) = (a.min(b), i);
            }
            far = far.min(a.max(b));
        }
        let mut n = [0.0; 3];
        n[axis] = -d[axis].signum();
        (near <= far && far > 0.0).then_some((near, Vec3::new(n[0], n[1], n[2])))
    }
}

const GROUND: [u8; 4] = [210, 200, 175, 255];
const STONE: [u8; 4] = [170, 120, 100, 255];

/// The beam's middle: 5 m in front of the eye, 1.2 m up.
const BEAM: [f32; 3] = [0.0, 1.2, 3.0];
/// The tower's foot, 150 m from the eye.
const TOWER_Z: f32 = 148.0;
/// The wall behind the tower, that takes its shadow: its front face.
const WALL_Z: f32 = 150.5;

/// The ground (10 cm thick per meter of street is far under a texel, so one
/// box), the beam, posts every 12 m on both sides, the tower and the wall.
fn street() -> Vec<Block> {
    let mut out = vec![
        Block::new([0.0, -0.5, 95.0], [30.0, 1.0, 210.0], GROUND, false),
        Block::new(BEAM, [3.0, 0.1, 0.1], STONE, true),
        Block::new([0.0, 5.0, TOWER_Z], [3.0, 10.0, 3.0], STONE, true),
        Block::new([5.5, 5.0, WALL_Z + 0.25], [9.0, 10.0, 0.5], GROUND, false),
    ];
    for i in 0..11 {
        let z = 9.0 + 12.0 * i as f32;
        for x in [-6.0, 6.0] {
            out.push(Block::new([x, 1.5, z], [0.4, 3.0, 0.4], STONE, true));
        }
    }
    out
}

/// A person's height and a half, looking down the street: the beam and its
/// shadow are on screen.
const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 3.0, -2.0),
    target: Vec3::new(0.0, 1.0, 22.0),
    fov_y: 55.0 * core::f32::consts::PI / 180.0,
    ..Camera3::DEFAULT
};

fn sun(dir: [f32; 3]) -> Light {
    Light {
        dir: Vec3::new(dir[0], dir[1], dir[2]),
        ambient: 0.45,
        color: Color::rgb(255, 246, 228),
        ambient_color: Color::rgb(190, 205, 240),
        fog: trino_core::Fog::NONE,
        ..Light::DEFAULT
    }
}

const SUN: [f32; 3] = [0.35, -0.8, 0.45];

fn settings(cascades: u8) -> ShadowSettings {
    ShadowSettings {
        distance: 220.0,
        color: Color::rgba(0, 0, 0, 200),
        cascades,
        ..ShadowSettings::DEFAULT
    }
}

fn model(i: usize) -> ModelId {
    ModelId(0x6000 + i as u32)
}

fn upload(r: &mut PcRenderer, blocks: &[Block]) {
    for (i, b) in blocks.iter().enumerate() {
        let mesh = Primitive {
            shape: Shape::Box { size: b.size() },
            color: b.color,
            pivot: Pivot::Center,
            ..Primitive::default()
        }
        .build()
        .encode()
        .unwrap();
        r.upload_mesh(model(i), mesh);
    }
}

#[derive(Clone, Copy)]
struct Shot<'a> {
    camera: Camera3,
    sun: [f32; 3],
    shadows: Option<&'a ShadowSettings>,
    linear: bool,
    /// Lamps that light and cast (the linear tier).
    lamps: &'a [LocalLight],
}

impl<'a> Shot<'a> {
    fn with(shadows: Option<&'a ShadowSettings>) -> Shot<'a> {
        Shot {
            camera: CAMERA,
            sun: SUN,
            shadows,
            linear: false,
            lamps: &[],
        }
    }
}

fn draw(r: &mut PcRenderer, blocks: &[Block], s: Shot<'_>) {
    r.begin_frame(Color::rgb(140, 175, 220));
    r.set_camera(&s.camera);
    r.set_light(&sun(s.sun));
    r.set_shadows(s.shadows);
    if s.linear {
        r.set_linear_light(Some(&LinearLight::DEFAULT));
    }
    if !s.lamps.is_empty() {
        r.set_local_lights(s.lamps);
        let marks: Vec<LightShadow> = s.lamps.iter().map(LightShadow::of).collect();
        r.set_light_shadows(&marks);
    }
    for (i, b) in blocks.iter().enumerate() {
        let shadow = if b.casts {
            ShadowCast::Mesh
        } else {
            ShadowCast::None
        };
        let at = Transform3 {
            position: b.center(),
            ..Default::default()
        };
        let params = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        r.draw_model(model(i), &at, Material::VertexLit, &params);
    }
    r.end_frame();
}

fn frame(r: &mut PcRenderer, blocks: &[Block], s: Shot<'_>) -> Vec<u8> {
    draw(r, blocks, s);
    r.read_offscreen()
}

fn shot_out(r: &PcRenderer, img: &[u8], name: &str) {
    let Ok(dir) = std::env::var("TRINO_SHADOW_SHOTS") else {
        return;
    };
    let (w, h) = r.internal_size();
    save_png(&PathBuf::from(dir).join(format!("{name}.png")), img, w, h);
}

fn save_png(path: &std::path::Path, img: &[u8], w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

fn golden(r: &PcRenderer, img: &[u8], name: &str) {
    let (w, h) = r.internal_size();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/golden/pc")
        .join(format!("{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        save_png(&path, img, w, h);
        return;
    }
    let file = std::io::BufReader::new(
        std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    );
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (w, h), "{name}");
    // (A GPU's edges differ a little; a shadow that moved does not.)
    let far = img
        .as_chunks::<4>()
        .0
        .iter()
        .zip(buf.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
        .count();
    let limit = (w * h) as usize / 200;
    assert!(far <= limit, "{name}: {far} pixels differ (limit {limit})");
}

/// A ground cell's answer by (cascade, x, z): its value and whether it counts.
type Cells = HashMap<(usize, i32, i32), (f32, bool)>;

// --- geometry -----------------------------------------------------------------

/// The renderer's focal length (the core's sine and cosine).
fn focal(camera: &Camera3, h: u32) -> f32 {
    let half = camera.fov_y * 0.5;
    math3d::cos(half) / math3d::sin(half) * h as f32 * 0.5
}

/// The block and point each pixel shows, with its normal and view depth.
struct Seen {
    block: usize,
    pos: Vec3,
    n: Vec3,
    z: f32,
}

fn seen(camera: &Camera3, (w, h): (u32, u32), blocks: &[Block]) -> Vec<Option<Seen>> {
    let view = camera.view().m;
    let focal = focal(camera, h);
    let axis = |i: usize| Vec3::new(view[i][0], view[i][1], view[i][2]);
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let d = axis(0) * ((x as f32 + 0.5 - w as f32 * 0.5) / focal)
                + axis(1) * (-(y as f32 + 0.5 - h as f32 * 0.5) / focal)
                + axis(2);
            out.push(
                blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(i, b)| b.hit(camera.eye, d).map(|(t, n)| (i, t, n)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(block, t, n)| Seen {
                        block,
                        pos: camera.eye + d * t,
                        n,
                        z: t,
                    }),
            );
        }
    }
    out
}

/// The pixel of world point `p`.
fn project(camera: &Camera3, (w, h): (u32, u32), p: Vec3) -> (u32, u32) {
    let v = camera.view().transform_point(p);
    let f = focal(camera, h);
    let x = w as f32 * 0.5 + v.x * f / v.z;
    let y = h as f32 * 0.5 - v.y * f / v.z;
    (x as u32, y as u32)
}

fn luma(p: &[u8]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// How much darker than `lit` the point shows in `img`, 0..1 of what the
/// shadow color takes away.
fn shade(r: &PcRenderer, camera: &Camera3, lit: &[u8], img: &[u8], p: Vec3) -> f32 {
    let (w, h) = r.internal_size();
    let (x, y) = project(camera, (w, h), p);
    assert!(x < w && y < h, "{p:?} off screen");
    let i = ((y * w + x) * 4) as usize;
    (1.0 - luma(&img[i..i + 4]) / luma(&lit[i..i + 4])) / (200.0 / 255.0)
}

/// Where a point of a caster's shadow falls on the ground.
fn on_ground(p: Vec3, dir: [f32; 3]) -> Vec3 {
    let d = Vec3::new(dir[0], dir[1], dir[2]);
    p + d * (p.y / -d.y)
}

// --- the reference ------------------------------------------------------------

/// The shadows the core predicts for `shot`: each receiver pixel's expected
/// color and how many pixels are left out (a caster's edge crosses a texel
/// the rasterizer may round either way, or an outline).
fn reference(
    r: &mut PcRenderer,
    blocks: &[Block],
    camera: &Camera3,
    dir: [f32; 3],
    s: &ShadowSettings,
    lit: &[u8],
) -> (Vec<Option<[f32; 3]>>, u32) {
    let (w, h) = r.internal_size();
    let light = Vec3::new(dir[0], dir[1], dir[2]).normalized();
    let mut spheres = Vec::new();
    for (i, b) in blocks.iter().enumerate().filter(|(_, b)| b.casts) {
        let at = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 1.0),
            b.center(),
        );
        r.inspect_model(model(i), &mut |m| {
            spheres.push(caster_sphere(m.bounds(), &at));
        });
    }
    let tile = 2048u32;
    let aspect = w as f32 / h as f32;
    let splits = Splits::new(
        camera.near_plane(),
        s.distance,
        s.cascade_count(0),
        s.split_factor(),
    );
    let axes = light_axes(light).unwrap();
    let fits: Vec<_> = (0..splits.count)
        .map(|i| {
            let (c, radius) = splits.sphere(camera, aspect, i);
            box_fit(axes, c, radius * splits.margin(), tile as u16, &spheres)
        })
        .collect();
    let look = CascadeLookup {
        splits,
        look: core::array::from_fn(|i| {
            let fit = &fits[i.min(fits.len() - 1)];
            ShadowLookup::new(fit, tile, s.softness, 3, s.distance)
        }),
    };
    let casters: Vec<Block> = blocks.iter().copied().filter(|b| b.casts).collect();
    let cache: RefCell<Cells> = RefCell::default();
    let tie = Cell::new(false);
    let depth = |c: usize, x: i32, y: i32| {
        let (d, tied) = *cache.borrow_mut().entry((c, x, y)).or_insert_with(|| {
            let fit = &fits[c];
            let m = &fit.matrix.m;
            let row = |i: usize| Vec3::new(m[i][0], m[i][1], m[i][2]);
            // The world point at map depth 0 under a texel's center.
            let near = |x: f32, y: f32| {
                let mx = (x + 0.5) / tile as f32 * 2.0 - 1.0;
                let my = 1.0 - (y + 0.5) / tile as f32 * 2.0;
                [mx, my, 0.0]
                    .iter()
                    .enumerate()
                    .fold(Vec3::ZERO, |p, (i, v)| {
                        p + row(i) * ((v - m[i][3]) / row(i).dot(row(i)))
                    })
            };
            let o = near(x as f32, y as f32);
            let e = 1.0 / 128.0;
            let tied = casters.iter().any(|b| {
                let covers = |dx: f32, dy: f32| {
                    b.hit(near(x as f32 + dx * e, y as f32 + dy * e), light)
                        .is_some()
                };
                let c = covers(-1.0, -1.0);
                [(1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
                    .iter()
                    .any(|(dx, dy)| covers(*dx, *dy) != c)
            });
            // The pipeline's slope bias on top.
            let d = casters
                .iter()
                .filter_map(|b| {
                    let (t, n) = b.hit(o, light)?;
                    let face = o + light * t;
                    let plane = |o: Vec3| (face - o).dot(n) / light.dot(n);
                    let slope = (plane(near(x as f32 + 1.0, y as f32)) - t)
                        .abs()
                        .max((plane(near(x as f32, y as f32 + 1.0)) - t).abs());
                    Some((t + 1.5 * slope) / fit.depth)
                })
                .fold(1.0, f32::min);
            (d, tied)
        });
        tie.set(tie.get() || tied);
        d
    };
    let hits = seen(camera, (w, h), blocks);
    let mut want = vec![None; hits.len()];
    let mut left_out = 0;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let at = (y * w + x) as usize;
            let Some(p) = &hits[at] else { continue };
            if blocks[p.block].casts {
                continue;
            }
            // (The composite rebuilds the normal from the neighbors' depths.)
            let same = [at - 1, at + 1, at - w as usize, at + w as usize]
                .iter()
                .all(|&q| {
                    (hits[q].as_ref()).is_some_and(|q| q.block == p.block && q.n.dot(p.n) > 0.9)
                });
            tie.set(false);
            let vis = look.visibility(
                p.pos,
                p.n,
                light * -1.0,
                p.z,
                s.color.a as f32 / 255.0,
                &depth,
            );
            if !same || tie.get() {
                left_out += 1;
                continue;
            }
            let i = at * 4;
            want[at] = Some([0, 1, 2].map(|c| lit[i + c] as f32 * vis));
        }
    }
    (want, left_out)
}

/// Pixels farther than `tolerance` from the reference, and how many were
/// compared and shadowed.
fn compare(img: &[u8], want: &[Option<[f32; 3]>], lit: &[u8], tolerance: f32) -> (u32, u32, u32) {
    let (mut far, mut compared, mut shadowed) = (0, 0, 0);
    for (i, want) in want.iter().enumerate() {
        let Some(want) = want else { continue };
        compared += 1;
        shadowed += (want[0] < lit[i * 4] as f32 - 8.0) as u32;
        let off = (0..3).any(|c| (img[i * 4 + c] as f32 - want[c]).abs() > tolerance);
        far += off as u32;
    }
    (far, compared, shadowed)
}

// --- the tests ------------------------------------------------------------------

#[test]
fn the_street_is_the_core_s_cascades_on_both_tnl_paths() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let lit = frame(&mut r, &blocks, Shot::with(None));
    let s = settings(3);
    let mut frames = Vec::new();
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        // (A frame of one map lets the atlas go: every map is drawn anew.)
        frame(&mut r, &blocks, Shot::with(Some(&settings(1))));
        let img = frame(&mut r, &blocks, Shot::with(Some(&s)));
        let times = r.frame_times();
        assert_eq!((times.cascades_drawn, times.cascades_kept), (3, 0));
        let (want, left_out) = reference(&mut r, &blocks, &CAMERA, SUN, &s, &lit);
        let (far, compared, shadowed) = compare(&img, &want, &lit, 2.0);
        eprintln!(
            "hw tnl {hw}: {compared} compared, {shadowed} shadowed, {left_out} left out, {far} \
             past 2/255"
        );
        shot_out(&r, &img, &format!("cascades_street_hw{}", hw as u8));
        assert!(shadowed > 500, "{shadowed} shadowed pixels");
        assert!(far * 1000 <= compared, "{far} of {compared} past 2/255");
        frames.push(img);
    }
    r.set_hw_tnl(true);
    let differ = frames[0]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(frames[1].as_chunks::<4>().0.iter())
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
        .count();
    assert!(differ * 200 <= frames[0].len() / 4, "{differ} differ");
    golden(&r, &frames[0], "cascades_street");
}

/// The beam's shadow, a few texels of the first map wide, is whole: dark all
/// along, lit on both sides. The tower's, 150 m away, falls on the wall.
#[test]
fn a_thin_beam_and_a_far_tower_both_cast() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let lit = frame(&mut r, &blocks, Shot::with(None));
    for cascades in [1u8, 3] {
        let s = settings(cascades);
        let img = frame(&mut r, &blocks, Shot::with(Some(&s)));
        shot_out(&r, &img, &format!("cascades_beam_{cascades}"));
        // Along the beam's shadow: its bottom and far faces give its width.
        let row: Vec<f32> = (0..40)
            .map(|i| {
                let x = -1.3 + 2.6 * i as f32 / 39.0;
                let p = on_ground(Vec3::new(x, BEAM[1], BEAM[2]), SUN);
                shade(&r, &CAMERA, &lit, &img, p)
            })
            .collect();
        let dark = row.iter().filter(|s| **s > 0.6).count();
        eprintln!("{cascades} cascades: beam {dark}/40 dark, {row:.2?}");
        if cascades == 1 {
            continue;
        }
        assert_eq!(dark, 40, "the beam's shadow is broken: {row:?}");
        for dz in [-0.45, 0.45] {
            let p = on_ground(Vec3::new(0.0, BEAM[1], BEAM[2]), SUN) + Vec3::new(0.0, 0.0, dz);
            let s = shade(&r, &CAMERA, &lit, &img, p);
            assert!(s < 0.05, "beside the beam's shadow: {s}");
        }
        // The tower's shadow on the wall: a point its left half covers,
        // seen past the tower's right side, and one past it.
        let dir = Vec3::new(SUN[0], SUN[1], SUN[2]);
        let t = (WALL_Z - TOWER_Z) / dir.z;
        let cast = |x: f32, y: f32| Vec3::new(x, y, TOWER_Z) + dir * t;
        let inside = cast(0.9, 7.0);
        let beside = inside + Vec3::new(2.5, 0.0, 0.0);
        let (a, b) = (
            shade(&r, &CAMERA, &lit, &img, inside),
            shade(&r, &CAMERA, &lit, &img, beside),
        );
        assert!(
            a > 0.9 && b < 0.05,
            "the tower at 150 m: {a} in, {b} past it"
        );
    }
}

/// A camera sliding sideways past a wall facing it, one pixel a step: the
/// wall's shadows move a pixel a step and keep their edges.
#[test]
fn a_slow_pan_does_not_crawl() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let splits = Splits::new(CAMERA.near_plane(), s.distance, 3, s.split_factor());
    let mid = |a: f32, b: f32| (a + b) * 0.5;
    // A wall in each cascade and in each blend between two.
    for depth in [
        splits.end[0] * 0.75,
        mid(splits.start[1], splits.end[0]),
        mid(splits.end[0], splits.start[2]),
        mid(splits.start[2], splits.end[1]),
        mid(splits.end[1], s.distance * 0.6),
    ] {
        pan(&mut r, &s, depth);
    }
}

/// A wall `depth` ahead under casters, the camera sliding along it a pixel a
/// frame: the shadow slides with the wall and doesn't change.
fn pan(r: &mut PcRenderer, s: &ShadowSettings, depth: f32) {
    let (w, h) = r.internal_size();
    // The scene at 24 m, scaled to `depth`: the same picture at every depth.
    let k = depth / 24.0;
    let scaled = |v: [f32; 3]| v.map(|v| v * k);
    let camera = |x: f32| Camera3 {
        eye: Vec3::new(x, 4.0 * k, 0.0),
        target: Vec3::new(x, 4.0 * k, depth),
        ..CAMERA
    };
    let mut blocks = vec![Block::new(
        scaled([0.0, 5.0, 24.5]),
        scaled([60.0, 12.0, 1.0]),
        GROUND,
        false,
    )];
    // Beams and posts in front of the wall, out of the picture's top.
    for i in -8..=8 {
        let x = i as f32 * 2.3;
        blocks.push(Block::new(
            scaled([x, 9.5 + (i & 1) as f32, 19.0]),
            scaled([0.2, 0.2, 3.0]),
            STONE,
            true,
        ));
        blocks.push(Block::new(
            scaled([x + 1.0, 9.0, 20.0]),
            scaled([1.3, 0.07, 0.07]),
            STONE,
            true,
        ));
    }
    upload(r, &blocks);
    let light = [0.15, -0.8, 0.55];
    let step = depth / focal(&camera(0.0), h);
    let shot = |k: usize, shadows| Shot {
        camera: camera(k as f32 * step),
        sun: light,
        shadows,
        linear: false,
        lamps: &[],
    };
    // Lit first, all of them: a frame without shadows drops the kept maps,
    // and the pan is to move over them.
    let lit: Vec<_> = (0..24).map(|k| frame(r, &blocks, shot(k, None))).collect();
    let mut masks: Vec<Vec<u8>> = Vec::new();
    let mut drawn = 0;
    for (k, lit) in lit.iter().enumerate() {
        let img = frame(r, &blocks, shot(k, Some(s)));
        drawn += r.frame_times().cascades_drawn;
        if k == 0 {
            shot_out(r, &img, &format!("cascades_pan_{depth:.0}m"));
        }
        masks.push(
            img.as_chunks::<4>()
                .0
                .iter()
                .zip(lit.as_chunks::<4>().0.iter())
                .map(|(a, b)| (luma(b) - luma(a)).max(0.0) as u8)
                .collect(),
        );
    }
    // The wall fills the picture below the casters' heights.
    let (top, bottom) = (h / 4, h - 4);
    let shadowed = (top..bottom)
        .flat_map(|y| (0..w).map(move |x| (y * w + x) as usize))
        .filter(|&i| masks[0][i] > 60)
        .count();
    assert!(shadowed > 200, "{shadowed} shadowed pixels on the wall");
    // Fewer than fresh every frame.
    assert!(drawn < 24 * 3, "{drawn} maps");
    // Which way the wall slides on screen as the camera moves.
    let on_wall = Vec3::new(0.0, 4.0 * k, depth);
    let first = project(&camera(0.0), (w, h), on_wall).0;
    let later = project(&camera(20.0 * step), (w, h), on_wall).0;
    let way: i32 = if later < first { 1 } else { -1 };
    assert!(first.abs_diff(later).abs_diff(20) <= 1, "{first} {later}");
    let mut worst = (0u32, 0usize);
    for k in 1..masks.len() {
        let mut moved = 0;
        for y in top..bottom {
            for x in 28..w - 28 {
                let now = masks[k][(y * w + x) as usize];
                let from = x.saturating_add_signed(way * k as i32);
                let was = masks[0][(y * w + from) as usize];
                moved += (now.abs_diff(was) > 12) as u32;
            }
        }
        worst = worst.max((moved, k));
    }
    eprintln!("{depth:.1} m: {shadowed} shadowed, worst step {worst:?}");
    assert!(
        worst.0 as usize * 100 <= shadowed,
        "step {}: {} pixels of the shadow's mask changed",
        worst.1,
        worst.0
    );
}

/// The sun low at 15 degrees and turning a fiftieth of a degree a frame
/// (a day in five minutes), over kept maps: the picture is no further from
/// maps drawn anew than maps drawn two frames before are.
#[test]
fn a_low_turning_sun_shows_what_fresh_maps_show() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let blocks = street();
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(960, 540);
        upload(r, &blocks);
    }
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    let (sin_e, cos_e) = 15f32.to_radians().sin_cos();
    let shot = |f: u32, shadows| {
        let (sin, cos) = (0.9 + f as f32 * 0.02f32.to_radians()).sin_cos();
        Shot {
            sun: [cos_e * sin, -sin_e, cos_e * cos],
            ..Shot::with(shadows)
        }
    };
    let (mut kept_off, mut late_off) = (0, 0);
    let mut drawn = 0;
    for f in 0..96u32 {
        draw(&mut kept, &blocks, shot(f, Some(&s)));
        drawn += kept.frame_times().cascades_drawn;
        if f % 8 != 7 {
            continue;
        }
        let a = kept.read_offscreen();
        let mut anew = |at| {
            frame(&mut fresh, &blocks, shot(at, Some(&one)));
            frame(&mut fresh, &blocks, shot(at, Some(&s)))
        };
        let (b, late) = (anew(f), anew(f - 2));
        kept_off += past_8(&a, &b);
        late_off += past_8(&late, &b);
        if f == 63 {
            shot_out(&kept, &a, "cascades_low_sun");
        }
    }
    eprintln!("low sun: {drawn} maps in 96 frames, past 8/255: kept {kept_off}, late {late_off}");
    assert!(drawn <= 96 + 2, "{drawn} maps");
    assert!(kept_off <= late_off, "{kept_off} pixels against {late_off}");
}

/// The camera turning on its heels, half a degree a frame, over kept maps:
/// the picture is that of maps drawn anew.
#[test]
fn a_turning_camera_shows_what_fresh_maps_show() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let blocks = street();
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(960, 540);
        upload(r, &blocks);
    }
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    let reach = CAMERA.target - CAMERA.eye;
    let mut worst = 0;
    let mut drawn = 0;
    for f in 0..120u32 {
        let turn = (f as f32 * 0.5).to_radians();
        let (sin, cos) = turn.sin_cos();
        let shot = |shadows| Shot {
            camera: Camera3 {
                target: CAMERA.eye
                    + Vec3::new(
                        reach.x * cos + reach.z * sin,
                        reach.y,
                        reach.z * cos - reach.x * sin,
                    ),
                ..CAMERA
            },
            ..Shot::with(shadows)
        };
        draw(&mut kept, &blocks, shot(Some(&s)));
        drawn += kept.frame_times().cascades_drawn;
        if f % 8 != 7 {
            continue;
        }
        let a = kept.read_offscreen();
        frame(&mut fresh, &blocks, shot(Some(&one)));
        let b = frame(&mut fresh, &blocks, shot(Some(&s)));
        worst = worst.max(past_8(&a, &b));
    }
    eprintln!("turning: {drawn} maps in 120 frames, worst {worst} pixels past 8/255");
    assert!(drawn < 120 * 3, "{drawn} maps");
    assert!(worst * 500 <= 960 * 540, "{worst} pixels differ");
}

/// Under a low sun: open ground stays clean across the splits (no seam, no
/// acne), and a long shadow runs across them unbroken.
#[test]
fn no_seam_where_the_cascades_meet() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = vec![
        Block::new([0.0, -0.5, 60.0], [60.0, 1.0, 140.0], GROUND, false),
        // A long thin wall along the street, casting to its right.
        Block::new([-2.0, 0.75, 40.0], [0.3, 1.5, 76.0], STONE, true),
    ];
    upload(&mut r, &blocks);
    let camera = Camera3 {
        eye: Vec3::new(0.0, 7.0, -2.0),
        target: Vec3::new(0.0, 0.0, 20.0),
        ..CAMERA
    };
    // 14 degrees above the horizon, across the street.
    let light = [0.94, -0.25, 0.23];
    let shot = |shadows| Shot {
        camera,
        sun: light,
        shadows,
        linear: false,
        lamps: &[],
    };
    let lit = frame(&mut r, &blocks, shot(None));
    let s = ShadowSettings {
        distance: 70.0,
        ..settings(4)
    };
    let img = frame(&mut r, &blocks, shot(Some(&s)));
    shot_out(&r, &img, "cascades_seam");
    let splits = Splits::new(camera.near_plane(), s.distance, 4, s.split_factor());
    eprintln!("splits {:?}", &splits.end[..4]);
    let (w, h) = r.internal_size();
    let hits = seen(&camera, (w, h), &blocks);
    // The wall's shadow on the ground: x from its face to its top's.
    let reach = 1.5 * light[0] / -light[1] - 1.85;
    let mut acne = 0;
    let mut open = 0;
    let mut holes = 0;
    let mut inside = 0;
    for (i, p) in hits.iter().enumerate() {
        let Some(p) = p else { continue };
        if p.block != 0 || p.z >= 0.75 * s.distance || p.pos.z > 70.0 || p.pos.z < 6.0 {
            continue;
        }
        let dark = (luma(&lit[i * 4..]) - luma(&img[i * 4..])).max(0.0);
        if p.pos.x > reach + 0.5 {
            open += 1;
            acne += (dark > 2.0) as u32;
        } else if p.pos.x > -1.6 && p.pos.x < reach - 1.5 {
            // (Under a sun this low the filter's soft edge reaches 1.5
            // meters on the ground.)
            inside += 1;
            holes += (dark < 0.9 * luma(&lit[i * 4..]) * 200.0 / 255.0) as u32;
        }
    }
    eprintln!("open {open} with acne {acne}; shadow {inside} with holes {holes}");
    assert!(open > 5000 && inside > 2000);
    assert_eq!((acne, holes), (0, 0));
}

#[test]
fn far_maps_are_kept_and_drawn_one_a_frame() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let mut blocks = street();
    upload(&mut r, &blocks);
    let s = settings(4);
    let count = |r: &mut PcRenderer, blocks: &[Block], camera: Camera3| {
        draw(
            r,
            blocks,
            Shot {
                camera,
                ..Shot::with(Some(&s))
            },
        );
        let t = r.frame_times();
        assert_eq!(t.cascades_drawn + t.cascades_kept, 4);
        assert_eq!(t.shadow_maps, 1);
        t.cascades_drawn
    };
    assert_eq!(count(&mut r, &blocks, CAMERA), 4);
    // Standing still: none.
    for _ in 0..5 {
        assert_eq!(count(&mut r, &blocks, CAMERA), 0);
    }
    // Walking: at most one map a frame.
    let mut most = 0;
    for i in 1..200 {
        let d = Vec3::new(0.0, 0.0, i as f32 * 0.12);
        let camera = Camera3 {
            eye: CAMERA.eye + d,
            target: CAMERA.target + d,
            ..CAMERA
        };
        most = most.max(count(&mut r, &blocks, camera));
    }
    assert!(most <= 1, "{most} drawn in one frame");
    // Back, then a caster far away moves: it is drawn again, then kept.
    for _ in 0..8 {
        count(&mut r, &blocks, CAMERA);
    }
    assert_eq!(count(&mut r, &blocks, CAMERA), 0);
    let tower = &mut blocks[2];
    let d = Vec3::new(1.0, 0.0, 0.0);
    (tower.min, tower.max) = (tower.min + d, tower.max + d);
    let after: Vec<u32> = (0..6).map(|_| count(&mut r, &blocks, CAMERA)).collect();
    // The map of its part at once, then the others that hold it.
    assert!(
        after[0] >= 1 && after.iter().all(|&n| n <= 2) && after.ends_with(&[0]),
        "{after:?}"
    );
}

#[test]
fn one_cascade_is_one_map() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let as_before = ShadowSettings {
        distance: 220.0,
        color: Color::rgba(0, 0, 0, 200),
        ..ShadowSettings::DEFAULT
    };
    let plain = frame(&mut r, &blocks, Shot::with(Some(&as_before)));
    // The same through a run of cascades and back.
    frame(&mut r, &blocks, Shot::with(Some(&settings(3))));
    let after = frame(&mut r, &blocks, Shot::with(Some(&settings(1))));
    let t = r.frame_times();
    assert_eq!((t.cascades_drawn, t.cascades_kept), (0, 0));
    assert_eq!(plain, after);
}

/// The linear tier reads the same cascades: its shadows are where the base
/// tier's are, with and without MSAA.
#[test]
fn the_linear_tier_and_msaa_read_the_cascades() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let s = settings(3);
    for msaa in [false, true] {
        r.set_msaa(msaa);
        let mask = |r: &mut PcRenderer, linear: bool| {
            let shot = |shadows| Shot {
                linear,
                ..Shot::with(shadows)
            };
            let lit = frame(r, &blocks, shot(None));
            let img = frame(r, &blocks, shot(Some(&s)));
            let t = r.frame_times();
            let maps = t.cascades_drawn + t.cascades_kept;
            assert_eq!(maps, 3, "linear {linear} msaa {msaa}");
            shot_out(
                r,
                &img,
                &format!("cascades_linear{}_msaa{}", linear as u8, msaa as u8),
            );
            img.as_chunks::<4>()
                .0
                .iter()
                .zip(lit.as_chunks::<4>().0.iter())
                .map(|(a, b)| luma(b) - luma(a) > 12.0)
                .collect::<Vec<bool>>()
        };
        let base = mask(&mut r, false);
        let linear = mask(&mut r, true);
        let shadowed = base.iter().filter(|s| **s).count();
        // The two tiers filter edges their own way: a pixel counts when the
        // other has its answer nowhere around it.
        let (w, h) = r.internal_size();
        let (w, h) = (w as usize, h as usize);
        let found = |m: &[bool], i: usize, v: bool| {
            let (x, y) = (i % w, i / w);
            (y.saturating_sub(1)..=(y + 1).min(h - 1))
                .any(|y| (x.saturating_sub(1)..=(x + 1).min(w - 1)).any(|x| m[y * w + x] == v))
        };
        let differ = (0..w * h)
            .filter(|&i| !found(&base, i, linear[i]) || !found(&linear, i, base[i]))
            .count();
        eprintln!("msaa {msaa}: {shadowed} shadowed, {differ} differ");
        assert!(shadowed > 500);
        assert!(differ * 20 <= shadowed, "{differ} of {shadowed}");
    }
    r.set_msaa(false);
}

/// The debug view paints each map's part its own color, and the preset's
/// count caps the game's.
#[test]
fn the_debug_view_colors_the_cascades() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let s = settings(3);
    let plain = frame(&mut r, &blocks, Shot::with(Some(&s)));
    r.set_shadow_view(ShadowView::Debug);
    let debug = frame(&mut r, &blocks, Shot::with(Some(&s)));
    r.set_shadow_view(ShadowView::Game);
    shot_out(&r, &debug, "cascades_debug");
    let dim = r.internal_size();
    let splits = Splits::new(CAMERA.near_plane(), s.distance, 3, s.split_factor());
    let mut channels = Vec::new();
    // A lit ground point in the middle of each map's part.
    for i in 0..3 {
        let z = (splits.start[i] + splits.end[i]) * 0.5;
        let p = Vec3::new(3.0, 0.0, CAMERA.eye.z + z);
        let (x, y) = project(&CAMERA, dim, p);
        let at = ((y * dim.0 + x) * 4) as usize;
        let gain: Vec<i32> = (0..3)
            .map(|c| debug[at + c] as i32 - plain[at + c] as i32)
            .collect();
        channels.push((0..3).max_by_key(|&c| gain[c]).unwrap());
    }
    assert_eq!(channels, [0, 1, 2], "red, green, blue");
    assert_eq!(MAX_CASCADES, 4);
}

/// The street walked at 1080p with thin casters, posts passing behind the
/// camera and casting forward, and contact hardening or lamps that cast: the
/// kept maps show what maps drawn anew show.
#[test]
fn a_walk_at_1080p_shows_what_fresh_maps_show() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let mut blocks = street();
    // Thin casters: cables over the street and railings beside it.
    for i in 0..8 {
        let z = 2.0 + 5.0 * i as f32;
        blocks.push(Block::new([0.0, 3.4, z], [12.0, 0.06, 0.06], STONE, true));
        blocks.push(Block::new(
            [-3.0, 0.5, z + 1.0],
            [0.08, 1.0, 0.08],
            STONE,
            true,
        ));
    }
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(1920, 1080);
        upload(r, &blocks);
    }
    let lamps = [
        LocalLight::point(Vec3::new(-2.0, 2.5, 12.0), Color::rgb(255, 214, 170), 9.0)
            .with_intensity(3.0),
        LocalLight::point(Vec3::new(3.0, 2.5, 22.0), Color::rgb(170, 214, 255), 9.0)
            .with_intensity(3.0),
    ];
    let s = ShadowSettings {
        soft_growth: 0.15,
        fade_distance: 30.0,
        ..settings(3)
    };
    let one = settings(1);
    for (lamps, linear) in [(&[][..], false), (&lamps[..], true)] {
        let (mut drawn, mut frames, mut worst, mut faces) = (0, 0, 0, 0);
        for f in 0..192u32 {
            // 6 m/s at 60 frames a second.
            let d = Vec3::new(0.0, 0.0, f as f32 * 0.1);
            let shot = |shadows| Shot {
                camera: Camera3 {
                    eye: CAMERA.eye + d,
                    target: CAMERA.target + d,
                    ..CAMERA
                },
                linear,
                lamps,
                ..Shot::with(shadows)
            };
            draw(&mut kept, &blocks, shot(Some(&s)));
            drawn += kept.frame_times().cascades_drawn;
            faces += kept.frame_times().lamp_faces;
            frames += 1;
            if f % 16 != 15 {
                continue;
            }
            let a = kept.read_offscreen();
            frame(&mut fresh, &blocks, shot(Some(&one)));
            let b = frame(&mut fresh, &blocks, shot(Some(&s)));
            assert_eq!(fresh.frame_times().cascades_drawn, 3);
            let far = a
                .as_chunks::<4>()
                .0
                .iter()
                .zip(b.as_chunks::<4>().0.iter())
                .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
                .count();
            worst = worst.max(far);
            if f == 127 {
                shot_out(&kept, &a, &format!("cascades_walk_linear{}", linear as u8));
            }
        }
        let mean = drawn as f32 / frames as f32;
        eprintln!("linear {linear}: {mean:.2} maps a frame, worst {worst} pixels past 8/255");
        assert!(mean < 2.0, "{mean} maps a frame");
        assert!(lamps.is_empty() || faces > 0, "no lamp cast");
        assert!(worst * 500 <= 1920 * 1080, "{worst} pixels differ");
    }
}

/// Pixels of `a` more than 8/255 from `b`.
fn past_8(a: &[u8], b: &[u8]) -> usize {
    (a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
        .count()
}

/// A runner 8 m ahead of a camera that follows, past where the first map
/// ends: its shadow stays under its feet, as with maps drawn anew.
#[test]
fn a_runner_keeps_its_shadow_at_its_feet() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let mut blocks = street();
    let runner = blocks.len();
    blocks.push(Block::new([1.0, 0.9, 6.0], [0.5, 1.8, 0.5], STONE, true));
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(960, 540);
        upload(r, &blocks);
    }
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    let mut worst = 0;
    for f in 0..48u32 {
        // 6 m/s at 60 frames a second, camera and runner together.
        let d = Vec3::new(0.0, 0.0, f as f32 * 0.1);
        let home = Block::new([1.0, 0.9, 6.0], [0.5, 1.8, 0.5], STONE, true);
        (blocks[runner].min, blocks[runner].max) = (home.min + d, home.max + d);
        let shot = |shadows| Shot {
            camera: Camera3 {
                eye: CAMERA.eye + d,
                target: CAMERA.target + d,
                ..CAMERA
            },
            ..Shot::with(shadows)
        };
        let a = frame(&mut kept, &blocks, shot(Some(&s)));
        frame(&mut fresh, &blocks, shot(Some(&one)));
        let b = frame(&mut fresh, &blocks, shot(Some(&s)));
        worst = worst.max(past_8(&a, &b));
        if f == 31 {
            shot_out(&kept, &a, "cascades_runner");
        }
    }
    eprintln!("runner: worst {worst} pixels past 8/255");
    assert!(worst <= 20, "{worst} pixels differ");
}

/// Movers behind the camera whose shadows fall in front of it, under a sun
/// from behind: a bird 45 degrees high, a companion 8 degrees. Their shadows
/// are where maps drawn anew have them, every frame.
#[test]
fn a_mover_behind_the_camera_casts_where_it_is() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    for (name, elevation, size, home) in [
        ("bird", 45f32, [0.9, 0.2, 0.6], [-1.5, 12.0, -8.0]),
        ("companion", 8.0, [0.6, 1.8, 0.6], [-1.0, 0.9, -6.0]),
    ] {
        let mut blocks = street();
        let mover = blocks.len();
        blocks.push(Block::new(home, size, STONE, true));
        for r in [&mut kept, &mut fresh] {
            r.set_internal_size(960, 540);
            upload(r, &blocks);
        }
        let (sin, cos) = elevation.to_radians().sin_cos();
        let mut worst = 0;
        for f in 0..24u32 {
            // 9 m/s across at 60 frames a second.
            let d = Vec3::new(f as f32 * 0.15, 0.0, 0.0);
            let from = Block::new(home, size, STONE, true);
            (blocks[mover].min, blocks[mover].max) = (from.min + d, from.max + d);
            let shot = |shadows| Shot {
                sun: [0.0, -sin, cos],
                ..Shot::with(shadows)
            };
            let a = frame(&mut kept, &blocks, shot(Some(&s)));
            frame(&mut fresh, &blocks, shot(Some(&one)));
            let b = frame(&mut fresh, &blocks, shot(Some(&s)));
            worst = worst.max(past_8(&a, &b));
            if f == 11 {
                shot_out(&kept, &a, &format!("cascades_behind_{name}"));
            }
        }
        eprintln!("{name}: worst {worst} pixels past 8/255");
        assert!(worst <= 20, "{name}: {worst} pixels differ");
    }
}

/// Above Low a map that movers cast into keeps the still casters apart:
/// movers that walk, stop until they count as still, walk again and stop
/// casting show what maps drawn anew show.
#[test]
fn movers_over_the_still_casters_show_what_fresh_maps_show() {
    let _gpu = gpu();
    // Without and with the casters' pull along their normals, which keeps
    // their triangles a map at a time.
    for normal_bias in [0.0, 2.0] {
        movers_over_the_still_ones(normal_bias);
    }
}

fn movers_over_the_still_ones(normal_bias: f32) {
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let s = ShadowSettings {
        distance: 60.0,
        map_size: 1024,
        normal_bias,
        ..settings(3)
    };
    let one = ShadowSettings {
        normal_bias,
        ..settings(1)
    };
    let mut blocks = street();
    // One that walks and stops near, one that never stops far away, one that
    // stops casting.
    let homes = [
        ([-1.0, 0.9, 4.0], [0.6, 1.8, 0.6]),
        ([1.5, 0.9, 24.0], [0.6, 1.8, 0.6]),
        ([1.2, 0.5, 7.0], [0.8, 1.0, 0.8]),
    ];
    let first = blocks.len();
    for (home, size) in homes {
        blocks.push(Block::new(home, size, STONE, true));
    }
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(960, 540);
        upload(r, &blocks);
    }
    let mut worst = (0, 0);
    // How far the near one has walked.
    let mut steps = 0u32;
    for f in 0..90u32 {
        // It stands for longer than the 30 frames it takes to settle.
        steps += u32::from(f < 10 || (55..70).contains(&f));
        let walked = [
            Vec3::new(steps as f32 * 0.08, 0.0, 0.0),
            Vec3::new(0.0, 0.0, (f % 20) as f32 * 0.1),
            Vec3::new(-(f.min(20) as f32) * 0.06, 0.0, 0.0),
        ];
        for (k, (home, size)) in homes.into_iter().enumerate() {
            let from = Block::new(home, size, STONE, true);
            let b = &mut blocks[first + k];
            (b.min, b.max) = (from.min + walked[k], from.max + walked[k]);
        }
        blocks[first + 2].casts = f < 20;
        let a = frame(&mut kept, &blocks, Shot::with(Some(&s)));
        frame(&mut fresh, &blocks, Shot::with(Some(&one)));
        let b = frame(&mut fresh, &blocks, Shot::with(Some(&s)));
        let far = past_8(&a, &b);
        if far > worst.0 {
            worst = (far, f);
        }
        if f == 8 {
            shot_out(&kept, &a, "cascades_movers");
        }
    }
    eprintln!(
        "movers, bias {normal_bias}: worst {} pixels past 8/255 (frame {})",
        worst.0, worst.1
    );
    assert!(worst.0 <= 20, "bias {normal_bias}: {worst:?}");
    // The still layers are there, and counted: maps of 1024, 4 bytes a texel.
    let layers = kept.video_memory().targets - fresh.video_memory().targets;
    assert!(layers > 0 && layers % (1024 * 1024 * 4) == 0, "{layers}");
}

/// A bird that comes in high over a character that idles, the camera still:
/// it is past the near side of the kept box, which is fitted again, so its
/// shadow is where maps drawn anew have it.
#[test]
fn a_mover_that_enters_high_up_casts() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    let mut blocks = street();
    let home = ([-1.0, 0.9, 5.0], [0.6, 1.8, 0.6]);
    // 45 degrees down from 30 m up: its shadow lands 30 m ahead of it.
    let high = ([1.0, 30.0, -25.0], [1.6, 0.2, 1.6]);
    let first = blocks.len();
    for (at, size) in [home, high] {
        blocks.push(Block::new(at, size, STONE, true));
    }
    for r in [&mut kept, &mut fresh] {
        r.set_internal_size(960, 540);
        upload(r, &blocks);
    }
    let (sin, cos) = 45f32.to_radians().sin_cos();
    let mut worst = 0;
    for f in 0..12u32 {
        let from = Block::new(home.0, home.1, STONE, true);
        let d = Vec3::new((f % 2) as f32 * 0.02, 0.0, 0.0);
        (blocks[first].min, blocks[first].max) = (from.min + d, from.max + d);
        blocks[first + 1].casts = f >= 6;
        let shot = |shadows| Shot {
            sun: [0.0, -sin, cos],
            ..Shot::with(shadows)
        };
        let a = frame(&mut kept, &blocks, shot(Some(&s)));
        frame(&mut fresh, &blocks, shot(Some(&one)));
        let b = frame(&mut fresh, &blocks, shot(Some(&s)));
        worst = worst.max(past_8(&a, &b));
        if f == 9 {
            shot_out(&kept, &a, "cascades_bird_enters");
        }
    }
    eprintln!("bird entering: worst {worst} pixels past 8/255");
    assert!(worst <= 20, "{worst} pixels differ");
}

/// The atlas is counted once, is at most the preset's maps, and goes when the
/// shadows do.
#[test]
fn the_atlas_is_counted_once_and_goes_with_the_shadows() {
    let _gpu = gpu();
    let (Some(mut one), Some(mut three)) = (headless(), headless()) else {
        return;
    };
    let blocks = street();
    for r in [&mut one, &mut three] {
        upload(r, &blocks);
    }
    // A map of 4 bytes a texel.
    let map = |side: u64| side * side * 4;
    let s = ShadowSettings {
        map_size: 1024,
        distance: 60.0,
        ..settings(3)
    };
    let single = ShadowSettings { cascades: 1, ..s };
    draw(&mut one, &blocks, Shot::with(Some(&single)));
    draw(&mut three, &blocks, Shot::with(Some(&s)));
    // Three maps in two by two tiles against one.
    let with = three.video_memory().targets;
    assert_eq!(with - one.video_memory().targets, map(2048) - map(1024));
    draw(&mut three, &blocks, Shot::with(None));
    assert_eq!(with - three.video_memory().targets, map(2048));
    // Nothing bound holds the atlas that went.
    assert!(!three.cascade_atlas_bound());
    // Casting plants size in steps under cascades alone.
    draw(&mut one, &blocks, Shot::with(Some(&single)));
    assert_eq!(one.plant_size_step(), 0.0);
    draw(&mut three, &blocks, Shot::with(Some(&s)));
    assert!(three.cascade_atlas_bound());
    assert_eq!(three.plant_size_step(), 1.0 / 16.0);
    draw(&mut three, &blocks, Shot::with(None));
    // A game's own 4096 takes the preset's 2048 a cascade.
    let wide = ShadowSettings {
        map_size: 4096,
        ..s
    };
    let off = three.video_memory().targets;
    draw(&mut three, &blocks, Shot::with(Some(&wide)));
    assert_eq!(three.video_memory().targets - off, map(4096));
}

/// Another level under the same camera and sun: its first frame shows its
/// own shadows.
#[test]
fn a_level_change_shows_no_old_shadows() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    let first = street();
    // Every post and the tower somewhere else.
    let mut second = street();
    for b in second.iter_mut().skip(2) {
        let d = Vec3::new(2.0, 0.0, 4.0);
        (b.min, b.max) = (b.min + d, b.max + d);
    }
    for r in [&mut kept, &mut fresh] {
        upload(r, &first);
    }
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    for _ in 0..3 {
        draw(&mut kept, &first, Shot::with(Some(&s)));
    }
    let a = frame(&mut kept, &second, Shot::with(Some(&s)));
    assert_eq!(kept.frame_times().cascades_drawn, 3);
    let b = frame(&mut fresh, &second, Shot::with(Some(&s)));
    let far = past_8(&a, &b);
    assert!(far <= 20, "{far} pixels of the old level");
}

/// A render scale rounds the scene's sides apart, as dynamic resolution does
/// step by step: the kept maps stay.
#[test]
fn a_render_scale_step_keeps_the_maps() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    r.set_internal_size(1920, 1080);
    let blocks = street();
    upload(&mut r, &blocks);
    let s = settings(3);
    draw(&mut r, &blocks, Shot::with(Some(&s)));
    for scale in [0.99, 0.87, 0.73, 0.5] {
        r.set_render_scale(scale);
        draw(&mut r, &blocks, Shot::with(Some(&s)));
        assert!(r.frame_times().cascades_drawn < 3, "scale {scale}");
    }
}

/// The linear tier against the core: its white sun of 1 and no ambient, so
/// a shadowed pixel is the unshadowed one's light times the reference's
/// visibility, in linear light.
#[test]
fn the_linear_tier_is_the_core_s_visibility() {
    use trino_core::post::{decode, encode};
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    // (The tier's strength is `LinearLight::shadow_strength`, 1, whatever
    // the color's alpha.)
    let s = ShadowSettings {
        color: Color::BLACK,
        ..settings(3)
    };
    let shot = |shadows| Shot {
        linear: true,
        ..Shot::with(shadows)
    };
    let lit = frame(&mut r, &blocks, shot(None));
    let img = frame(&mut r, &blocks, shot(Some(&s)));
    let white = vec![255; lit.len()];
    let (visible, left_out) = reference(&mut r, &blocks, &CAMERA, SUN, &s, &white);
    let want: Vec<Option<[f32; 3]>> = visible
        .iter()
        .enumerate()
        .map(|(at, v)| {
            v.map(|v| {
                [0, 1, 2].map(|c| {
                    let light = decode(lit[at * 4 + c] as f32 / 255.0);
                    encode(light * v[c] / 255.0) * 255.0
                })
            })
        })
        .collect();
    let (far, compared, shadowed) = compare(&img, &want, &lit, 2.0);
    eprintln!(
        "linear: {compared} compared, {shadowed} shadowed, {left_out} left out, {far} past 2/255"
    );
    shot_out(&r, &img, "cascades_linear_ref");
    assert!(shadowed > 500, "{shadowed} shadowed pixels");
    assert!(far * 1000 <= compared, "{far} of {compared} past 2/255");
}

/// A linear world, then a model drawn with linear light off (a HUD's): the
/// frame ends outside the linear tier.
fn linear_then_hud(r: &mut PcRenderer, blocks: &[Block], shadows: &ShadowSettings) {
    r.begin_frame(Color::rgb(140, 175, 220));
    r.set_camera(&CAMERA);
    r.set_light(&sun(SUN));
    r.set_shadows(Some(shadows));
    r.set_linear_light(Some(&LinearLight::DEFAULT));
    for (i, b) in blocks.iter().enumerate() {
        let shadow = if b.casts {
            ShadowCast::Mesh
        } else {
            ShadowCast::None
        };
        let at = Transform3 {
            position: b.center(),
            ..Default::default()
        };
        let params = ModelParams {
            shadow,
            ..ModelParams::DEFAULT
        };
        r.draw_model(model(i), &at, Material::VertexLit, &params);
    }
    r.set_linear_light(None);
    let at = Transform3::default();
    r.draw_model(model(0), &at, Material::VertexLit, &ModelParams::DEFAULT);
    r.end_frame();
}

/// A ground with a normal map reads the cascades as a plain one does: its
/// pipelines bind the atlas too (ADR 0121 over 0135), and the warm-up takes
/// them. A flat map changes nothing; a tilted one does, so the map is read.
#[test]
fn a_mapped_ground_takes_the_cascades_as_a_plain_one_does() {
    let _g = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    const GRID: ModelId = ModelId(0x6200);
    let white = SpriteId::from_path("sprites/cascade-white");
    let flat = SpriteId::from_path("sprites/cascade-flat");
    let tilted = SpriteId::from_path("sprites/cascade-tilted");
    r.upload_sprite(white, 4, 4, &[255; 64]);
    r.upload_sprite(flat, 4, 4, &[128, 128, 255, 255].repeat(16));
    r.upload_sprite(tilted, 4, 4, &[220, 128, 200, 255].repeat(16));
    // The ground's top, 5 m cells, with texture coordinates in metres.
    let (cols, rows) = (6u16, 42u16);
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for j in 0..=rows {
        for i in 0..=cols {
            let (x, z) = (-15.0 + 5.0 * f32::from(i), -10.0 + 5.0 * f32::from(j));
            let color = Color::rgb(GROUND[0], GROUND[1], GROUND[2]);
            v.push(DynVertex {
                uv: Vec2::new(x, z),
                ..DynVertex::new(Vec3::new(x, 0.0, z), Vec3::new(0.0, 1.0, 0.0), color)
            });
        }
    }
    for j in 0..rows {
        for i in 0..cols {
            let a = j * (cols + 1) + i;
            let b = a + cols + 1;
            idx.extend([a, b, b + 1, a, b + 1, a + 1]);
        }
    }
    let mesh = DynamicMesh::new(&v, &idx).textured(white);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut blob).unwrap();
    r.upload_mesh(GRID, blob);
    r.precompile(
        &PrecompileRequest::EVERYTHING
            .with_linear(LinearPasses::default())
            .with_surfaces()
            .with_cascades()
            .blocking(),
    );
    let shadows = settings(3);
    let mapped = |normal| {
        Surface::of(SurfaceMaps {
            normal,
            ..SurfaceMaps::NONE
        })
    };
    let shot = |r: &mut PcRenderer, linear: bool, surface: Surface| {
        r.begin_frame(Color::rgb(140, 175, 220));
        r.set_camera(&CAMERA);
        r.set_light(&sun(SUN));
        r.set_shadows(Some(&shadows));
        if linear {
            r.set_linear_light(Some(&LinearLight::DEFAULT));
        }
        let params = surface.over(r, &ModelParams::DEFAULT);
        r.draw_model(GRID, &Transform3::default(), Material::VertexLit, &params);
        for (i, b) in blocks.iter().enumerate().skip(1) {
            let shadow = if b.casts {
                ShadowCast::Mesh
            } else {
                ShadowCast::None
            };
            let at = Transform3 {
                position: b.center(),
                ..Default::default()
            };
            let params = ModelParams {
                shadow,
                ..ModelParams::DEFAULT
            };
            r.draw_model(model(i), &at, Material::VertexLit, &params);
        }
        r.end_frame();
        (r.read_offscreen(), r.frame_times())
    };
    for linear in [false, true] {
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            shot(&mut r, linear, Surface::NONE);
            let (plain, _) = shot(&mut r, linear, Surface::NONE);
            let (got, times) = shot(&mut r, linear, mapped(flat));
            assert_eq!(times.cascades_drawn, 0, "kept");
            assert_eq!(times.pipelines, 0, "linear {linear}, hw {hw}");
            let worst = plain.iter().zip(&got).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(1), "linear {linear}, hw {hw}: {worst:?}");
            let (bent, _) = shot(&mut r, linear, mapped(tilted));
            let far = plain.iter().zip(&bent).filter(|(a, b)| a.abs_diff(**b) > 8);
            assert!(far.count() > 1000, "linear {linear}, hw {hw}: map unread");
        }
    }
}

/// A game whose cascades are the preset's, on a preset of one map, then
/// raised: the warm-up took their pipelines in, and no frame compiles. With
/// the linear tier too, and with frames that end outside it.
#[test]
fn cascades_asked_of_a_frame_are_warmed() {
    let _gpu = gpu();
    for (linear, hud) in [(false, false), (true, false), (true, true)] {
        let Some(mut r) = headless() else { return };
        let blocks = street();
        upload(&mut r, &blocks);
        let mut request = PrecompileRequest::EVERYTHING;
        if linear {
            request = request.with_linear(Default::default());
        }
        r.precompile(&request.blocking());
        let shown = |r: &mut PcRenderer, s: &ShadowSettings| {
            if hud {
                return linear_then_hud(r, &blocks, s);
            }
            let shot = Shot {
                linear,
                ..Shot::with(Some(s))
            };
            draw(r, &blocks, shot);
        };
        let preset = settings(0);
        shown(&mut r, &preset);
        assert_eq!(r.frame_times().cascades_drawn, 0, "one map on this preset");
        for _ in 0..4000 {
            shown(&mut r, &preset);
            if r.precompile_status().is_done() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(r.precompile_status().is_done());
        shown(&mut r, &settings(3));
        let t = r.frame_times();
        assert_eq!(
            (t.cascades_drawn, t.pipelines),
            (3, 0),
            "linear {linear}, hud {hud}"
        );
    }
}

/// A sheet of holes in a far map, and a see-through pane that takes shadows
/// (the linear tier): the holes cast as holes, new holes reach a kept map,
/// and the pane is shaded.
#[test]
fn cutouts_and_translucent_receivers_read_the_cascades() {
    let _gpu = gpu();
    let (Some(mut kept), Some(mut fresh)) = (headless(), headless()) else {
        return;
    };
    const SHEET: ModelId = ModelId(0x6100);
    const PANE: ModelId = ModelId(0x6101);
    let holes = SpriteId::from_path("runtime/cascade-holes");
    let flat = |size: f32, textured: bool| {
        let v = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)].map(|(a, b)| DynVertex {
            uv: Vec2::new(a, b),
            ..DynVertex::new(
                Vec3::new((a - 0.5) * size, 0.0, (b - 0.5) * size),
                Vec3::new(0.0, 1.0, 0.0),
                Color::WHITE,
            )
        });
        let i = [0u16, 1, 2, 0, 2, 3];
        let mesh = DynamicMesh::new(&v, &i);
        let mesh = if textured { mesh.textured(holes) } else { mesh };
        let mut blob = vec![0; mesh.tmdl_len().unwrap()];
        mesh.write_tmdl(&mut blob).unwrap();
        blob
    };
    // Columns of holes, `bits` of eight open.
    let write = |r: &mut PcRenderer, bits: u8, version: u64| {
        let rgba: Vec<u8> = (0..64u32)
            .flat_map(|k| [90, 160, 60, if bits >> (k % 8) & 1 == 1 { 255 } else { 0 }])
            .collect();
        let image = TextureImage {
            width: 8,
            height: 8,
            rgba: &rgba,
        };
        r.write_texture(holes, &image, version).unwrap();
    };
    let ground = [Block::new(
        [0.0, -0.5, 30.0],
        [30.0, 1.0, 70.0],
        GROUND,
        false,
    )];
    for r in [&mut kept, &mut fresh] {
        upload(r, &ground);
        r.upload_mesh(SHEET, flat(4.0, true));
        r.upload_mesh(PANE, flat(4.0, false));
        write(r, 0b0000_1111, 1);
    }
    let camera = Camera3 {
        eye: Vec3::new(0.0, 9.0, 0.0),
        target: Vec3::new(0.0, 0.0, 14.0),
        ..CAMERA
    };
    let at = |x: f32, y: f32, z: f32| {
        Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(x, y, z),
        )
    };
    let shot = |r: &mut PcRenderer, s: Option<&ShadowSettings>, linear: bool| {
        r.begin_frame(Color::BLACK);
        r.set_camera(&camera);
        // A low sun across the street: the shadows fall beside the sheets.
        r.set_light(&sun([1.5, -1.0, 0.0]));
        r.set_shadows(s);
        if linear {
            r.set_linear_light(Some(&LinearLight::DEFAULT));
            r.set_translucent_shadows(true);
        }
        let v = Material::VertexLit;
        let b = &ground[0];
        r.draw_model_matrix(
            model(0),
            &at(b.center().x, b.center().y, b.center().z),
            v,
            &ModelParams::DEFAULT,
        );
        r.set_alpha_cutoff(Some(0.5));
        let leaf = ModelParams {
            texture: Some(holes),
            filter: trino_core::TexFilter::Point,
            shadow: ShadowCast::Mesh,
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(SHEET, &at(-3.0, 4.0, 16.0), v, &leaf);
        r.set_alpha_cutoff(None);
        // A glass floor with a solid sheet over it.
        let solid = ModelParams {
            shadow: ShadowCast::Mesh,
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(PANE, &at(-9.0, 2.0, 22.0), v, &solid);
        let glass = ModelParams {
            tint: Color::rgba(160, 200, 255, 160),
            ..ModelParams::DEFAULT
        };
        r.draw_model_matrix(PANE, &at(-6.0, 0.05, 22.0), v, &glass);
        r.end_frame();
        r.read_offscreen()
    };
    let s = ShadowSettings {
        distance: 60.0,
        ..settings(3)
    };
    let one = settings(1);
    let splits = Splits::new(camera.near_plane(), s.distance, 3, s.split_factor());
    assert!(splits.end[0] < 14.0, "the sheet is past the first map");
    let (w, h) = kept.internal_size();
    // Ground points in the sheet's shadow: shaded under a solid column, lit
    // under a hole.
    let under = |img: &[u8]| -> Vec<f32> {
        (0..32)
            .map(|i| {
                let x = 1.0 + 4.0 * (i as f32 + 0.5) / 32.0;
                let (x, y) = project(&camera, (w, h), Vec3::new(x, 0.0, 16.0));
                luma(&img[((y * w + x) * 4) as usize..])
            })
            .collect()
    };
    let mut before = Vec::new();
    for _ in 0..3 {
        before = shot(&mut kept, Some(&s), false);
    }
    write(&mut kept, 0b1010_0101, 2);
    write(&mut fresh, 0b1010_0101, 2);
    let mut after = Vec::new();
    for _ in 0..4 {
        after = shot(&mut kept, Some(&s), false);
    }
    shot(&mut fresh, Some(&one), false);
    let want = shot(&mut fresh, Some(&s), false);
    shot_out(&kept, &after, "cascades_cutout");
    let (a, b, c) = (under(&before), under(&after), under(&want));
    let moved = a
        .iter()
        .zip(&b)
        .filter(|(a, b)| (**a - **b).abs() > 20.0)
        .count();
    let wrong = b
        .iter()
        .zip(&c)
        .filter(|(a, b)| (**a - **b).abs() > 8.0)
        .count();
    let spread = |v: &[f32]| {
        v.iter().fold(0.0f32, |m, &x| m.max(x)) - v.iter().fold(255.0f32, |m, &x| m.min(x))
    };
    eprintln!(
        "cutout: holes {:.0} apart, {moved} changed, {wrong} stale",
        spread(&b)
    );
    assert!(spread(&b) > 40.0, "no hole shows: {b:?}");
    assert!(
        moved >= 4,
        "the new holes did not reach the map: {a:?} {b:?}"
    );
    assert_eq!(wrong, 0, "{b:?} {c:?}");
    // The glass in the solid sheet's shadow.
    let (x, y) = project(&camera, (w, h), Vec3::new(-6.0, 0.05, 22.0));
    let i = ((y * w + x) * 4) as usize;
    let lit = shot(&mut fresh, None, true);
    let shaded = shot(&mut fresh, Some(&s), true);
    shot_out(&fresh, &shaded, "cascades_glass");
    let drop = luma(&lit[i..]) - luma(&shaded[i..]);
    eprintln!("glass: {drop:.0} darker in shade");
    assert!(drop > 20.0, "the glass takes no shadow: {drop}");
}

#[test]
fn a_warm_up_with_cascades_leaves_nothing_to_compile() {
    let _gpu = gpu();
    let Some(mut r) = headless() else { return };
    let blocks = street();
    upload(&mut r, &blocks);
    let status = r.precompile(
        &PrecompileRequest::EVERYTHING
            .with_linear(LinearPasses::default())
            .with_cascades()
            .blocking(),
    );
    assert!(status.is_done() && status.total > 0, "{status:?}");
    let built = r.pipeline_counts().render_thread;
    let s = settings(3);
    for linear in [false, true] {
        for msaa in [false, true] {
            r.set_msaa(msaa);
            let shot = Shot {
                linear,
                ..Shot::with(Some(&s))
            };
            draw(&mut r, &blocks, shot);
            assert_eq!(
                r.frame_times().cascades_drawn + r.frame_times().cascades_kept,
                3
            );
        }
    }
    r.set_msaa(false);
    assert_eq!(
        r.pipeline_counts().render_thread,
        built,
        "compiled during frames"
    );
}

// --- the cost -----------------------------------------------------------------

/// A street to time: a block and a round prop every 3 m on both sides, out
/// to 200 m.
fn busy_street(r: &mut PcRenderer) -> Vec<(ModelId, Vec3)> {
    let mesh = |shape, color, pivot| {
        Primitive {
            shape,
            color,
            pivot,
            segments: 24,
            ..Primitive::default()
        }
        .build()
        .encode()
        .unwrap()
    };
    let (ground, block, prop) = (ModelId(0x6100), ModelId(0x6101), ModelId(0x6102));
    let size = [40.0, 1.0, 220.0];
    r.upload_mesh(ground, mesh(Shape::Box { size }, GROUND, Pivot::Center));
    let size = [4.0, 7.0, 2.4];
    r.upload_mesh(block, mesh(Shape::Box { size }, STONE, Pivot::Bottom));
    r.upload_mesh(
        prop,
        mesh(Shape::Sphere { radius: 0.5 }, STONE, Pivot::Bottom),
    );
    let mut out = vec![(ground, Vec3::new(0.0, -0.5, 100.0))];
    for i in 0..66 {
        let z = 3.0 * i as f32;
        for side in [-1.0, 1.0] {
            out.push((block, Vec3::new(9.0 * side, 0.0, z)));
            out.push((prop, Vec3::new(4.0 * side, 0.0, z + 1.5)));
        }
    }
    out
}

/// ```text
/// cargo test --release -p trino-platform-pc --features trino-core/trace \
///     --test cascades -- --ignored --nocapture
/// ```
/// `TRINO_POWER=low` for the integrated GPU. The shadow's cost by zone, one
/// map and 2, 3 and 4 cascades, walking and standing, in turns.
#[test]
#[ignore = "a measurement: run it by hand, in release"]
fn cascades_by_zone() {
    use trino_core::trace::{TracePlatform, track};
    use trino_platform_pc::trace_host::TraceHost;
    let _gpu = gpu();
    if !trino_core::trace::ENABLED {
        println!("no zones: build with --features trino-core/trace");
        return;
    }
    let Some(mut r) = headless() else { return };
    r.set_internal_size(1920, 1080);
    r.set_hw_tnl(true);
    let street = busy_street(&mut r);
    println!("{} at 1920x1080", r.adapter_info());
    const FRAMES: usize = 120;
    const ROUNDS: usize = 5;
    let turns: Vec<(u8, bool)> = [1u8, 2, 3, 4]
        .into_iter()
        .flat_map(|n| [(n, true), (n, false)])
        .collect();
    // Per turn: each frame's zones (ms) and wall time (ms).
    let mut zones: Vec<Vec<(String, f64)>> = vec![Vec::new(); turns.len()];
    let mut wall: Vec<Vec<f64>> = vec![Vec::new(); turns.len()];
    let mut drawn = vec![0u32; turns.len()];
    for round in 0..ROUNDS {
        for k in 0..turns.len() {
            let k = if round % 2 == 0 {
                k
            } else {
                turns.len() - 1 - k
            };
            let (cascades, walking) = turns[k];
            let s = settings(cascades);
            let lines = std::rc::Rc::new(RefCell::new(String::new()));
            let sink = lines.clone();
            let mut host = TraceHost::start(
                TracePlatform::Pc,
                "cascades",
                Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
            )
            .expect("the ring installs");
            for f in 0..FRAMES {
                // 3 m/s at 60 frames a second.
                let d = if walking { f as f32 * 0.05 } else { 0.0 };
                let camera = Camera3 {
                    eye: Vec3::new(0.0, 1.7, d),
                    target: Vec3::new(0.0, 1.4, d + 10.0),
                    fov_y: CAMERA.fov_y,
                    ..Camera3::DEFAULT
                };
                let t0 = std::time::Instant::now();
                r.begin_frame(Color::rgb(140, 175, 220));
                r.set_camera(&camera);
                r.set_light(&sun(SUN));
                r.set_shadows(Some(&s));
                for &(id, at) in &street {
                    let at = Transform3 {
                        position: at,
                        ..Default::default()
                    };
                    let params = ModelParams {
                        shadow: if id.0 == 0x6100 {
                            ShadowCast::None
                        } else {
                            ShadowCast::Mesh
                        },
                        ..ModelParams::DEFAULT
                    };
                    r.draw_model(id, &at, Material::VertexLit, &params);
                }
                r.end_frame();
                r.wait_gpu();
                // (The first round and each turn's first frames warm up.)
                if round > 0 && f >= 10 {
                    wall[k].push(t0.elapsed().as_secs_f64() * 1000.0);
                    drawn[k] += r.frame_times().cascades_drawn;
                }
                host.frame();
            }
            host.finish();
            if round == 0 {
                continue;
            }
            let t = trino_trace::collect(&lines.borrow()).unwrap();
            let session = t.session("cascades").unwrap();
            for z in session.zones.iter().filter(|z| z.track == track::GPU) {
                zones[k].push((session.name_of(z.name).to_string(), z.dur as f64 / 1000.0));
            }
        }
    }
    println!(
        "{:<22}{:>10}{:>10}{:>10}{:>10}{:>8}",
        "ms a frame (mean)", "maps", "apply", "all GPU", "wall p50", "drawn"
    );
    for (k, (cascades, walking)) in turns.iter().enumerate() {
        let frames = wall[k].len() as f64;
        let sum = |want: &dyn Fn(&str) -> bool| {
            let total: f64 = zones[k].iter().filter(|z| want(&z.0)).map(|z| z.1).sum();
            // (The zones of the warm-up frames of each turn are in too.)
            total / ((ROUNDS - 1) * FRAMES) as f64
        };
        wall[k].sort_by(f64::total_cmp);
        println!(
            "{:<22}{:>10.3}{:>10.3}{:>10.3}{:>10.3}{:>8.2}",
            format!(
                "{cascades} {}",
                if *walking { "walking" } else { "standing" }
            ),
            sum(&|n| n == "sun map" || n.starts_with("cascade ")),
            sum(&|n| n == "shadow apply"),
            sum(&|_| true),
            wall[k][wall[k].len() / 2],
            drawn[k] as f64 / frames,
        );
    }
}
