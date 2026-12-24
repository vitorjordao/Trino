//! Texture scroll, decals and clamped textures (issue #186, ADR 0066) in
//! the core: what every backend asks for. A decal is held to a model of
//! each target's rasterizer (vertices rounded to its grid, depths to its
//! buffer) at 1, 10 and 50 m, on floors and walls seen from close to flat.

mod common;

use common::*;
use trino_core::memo::MemoKey;
use trino_core::render3d::{
    self, Camera3, DEFAULT_LIGHT, GpuReject, Mesh, RspReject, ScreenTri, TexBind, TexWrap,
    TnlContext,
};
use trino_core::surface::{place, uv_shift};
use trino_core::water::Water;
use trino_core::{
    Caps, Color, DrawFlags, DynVertex, DynamicMesh, Mat34, ModelParams, TexFilter, UvScroll, Vec2,
    Vec3,
};

/// `side` meters square in the plane of `u` and `v` around `at`, facing
/// `u × v`'s other side both ways (drawn double-sided), `cells` a side.
fn sheet(at: Vec3, u: Vec3, v: Vec3, side: f32, cells: u16) -> Vec<u8> {
    let (mut vs, mut is) = (Vec::new(), Vec::new());
    for y in 0..=cells {
        for x in 0..=cells {
            let (a, b) = (x as f32 / cells as f32, y as f32 / cells as f32);
            let p = at + u * ((a - 0.5) * side) + v * ((b - 0.5) * side);
            vs.push(DynVertex {
                uv: Vec2::new(a, b),
                ..DynVertex::new(p, Vec3::new(0.0, 1.0, 0.0), Color::WHITE)
            });
        }
    }
    for y in 0..cells {
        for x in 0..cells {
            let a = y * (cells + 1) + x;
            let (b, c) = (a + 1, a + cells + 1);
            is.extend_from_slice(&[a, c + 1, b, a, c, c + 1]);
        }
    }
    let mesh = DynamicMesh::new(&vs, &is);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

/// What a target's rasterizer rounds: vertices to `1 / grid` of a pixel,
/// their depth to `1 / z_units` (0: a float), a pixel's to its buffer.
struct Raster {
    caps: Caps,
    screen: Vec2,
    grid: f64,
    z_units: f64,
}

fn rasters() -> Vec<(&'static str, Raster)> {
    let r = |caps, screen, grid, z_units| Raster {
        caps,
        screen,
        grid,
        z_units,
    };
    let (n64, n3ds) = (Vec2::new(320.0, 240.0), Vec2::new(400.0, 240.0));
    vec![
        ("n64", r(Caps::N64, n64, 4.0, 32767.0)),
        ("n64x", r(Caps::N64_EXPANDED, n64, 4.0, 32767.0)),
        ("3ds", r(Caps::N3DS, n3ds, 16.0, 0.0)),
        ("new 3ds", r(Caps::N3DS_NEW, n3ds, 16.0, 0.0)),
        ("pc 180p", r(Caps::PC, Vec2::new(320.0, 180.0), 256.0, 0.0)),
        (
            "pc 1080p",
            r(Caps::PC, Vec2::new(1920.0, 1080.0), 256.0, 0.0),
        ),
        ("web", r(Caps::WEB, Vec2::new(1280.0, 720.0), 256.0, 0.0)),
    ]
}

impl Raster {
    /// A stored depth: the RDP keeps the leading ones of its 18 bits apart
    /// and 11 bits after them; the PC's buffer is a float.
    fn store(&self, z: f64) -> f64 {
        if self.caps.depth_mantissa > 0 {
            let full = (z * 262_144.0).clamp(0.0, 262_143.0) as u32;
            let lead = (full << 14).leading_ones().min(6);
            let drop = 6 - lead;
            return ((full >> drop) << drop) as f64 / 262_144.0;
        }
        if self.caps.family == trino_core::Family::N3ds {
            return (z * 16_777_216.0).floor() / 16_777_216.0;
        }
        z as f32 as f64
    }

    /// The nearest depth `tris` put at each pixel's center.
    fn depths(&self, tris: &[ScreenTri]) -> Vec<Option<f64>> {
        let (w, h) = (self.screen.x as usize, self.screen.y as usize);
        let mut out = vec![None; w * h];
        for t in tris {
            let snap = |v: f32| (v as f64 * self.grid).round() / self.grid;
            let p = t.pts.map(|p| (snap(p.x), snap(p.y)));
            let z = t.z.map(|z| match self.z_units {
                0.0 => z as f64,
                n => (z as f64 * n).floor() / n,
            });
            let (e, f) = (
                (p[1].0 - p[0].0, p[1].1 - p[0].1),
                (p[2].0 - p[0].0, p[2].1 - p[0].1),
            );
            let area = e.0 * f.1 - e.1 * f.0;
            if area.abs() < 1e-9 {
                continue;
            }
            let lo = |a: [f64; 3]| a.iter().cloned().fold(f64::MAX, f64::min).max(0.0) as usize;
            let hi = |a: [f64; 3], n: usize| {
                (a.iter().cloned().fold(0.0, f64::max).ceil() as usize).min(n)
            };
            let (xs, ys) = (p.map(|p| p.0), p.map(|p| p.1));
            for y in lo(ys)..hi(ys, h) {
                for x in lo(xs)..hi(xs, w) {
                    let q = (x as f64 + 0.5 - p[0].0, y as f64 + 0.5 - p[0].1);
                    let a = (q.0 * f.1 - q.1 * f.0) / area;
                    let b = (e.0 * q.1 - e.1 * q.0) / area;
                    if a < 0.0 || b < 0.0 || a + b > 1.0 {
                        continue;
                    }
                    let d = self.store(z[0] + a * (z[1] - z[0]) + b * (z[2] - z[0]));
                    let at: &mut Option<f64> = &mut out[y * w + x];
                    *at = Some(at.map_or(d, |v| v.min(d)));
                }
            }
        }
        out
    }

    fn draw(&self, blob: &[u8], camera: &Camera3, flags: DrawFlags) -> Vec<Option<f64>> {
        let mesh = Mesh::from_tmdl(blob).unwrap();
        let params = ModelParams {
            double_sided: true,
            flags,
            ..ModelParams::DEFAULT
        };
        let mut tris = Vec::new();
        let (at, light) = (Mat34::IDENTITY, DEFAULT_LIGHT);
        render3d::tessellate(&mesh, &at, camera, &light, &params, self.screen, &mut |t| {
            tris.push(t)
        });
        place(&self.caps, &params, [0, 0], &mut tris);
        self.depths(&tris)
    }
}

/// Pixels a mark covers, and those of them its surface takes back.
fn lost(r: &Raster, surface: &[u8], mark: &[u8], cam: &Camera3, flags: DrawFlags) -> (u32, u32) {
    let (under, over) = (
        r.draw(surface, cam, DrawFlags::NONE),
        r.draw(mark, cam, flags),
    );
    let mut n = (0, 0);
    for (u, o) in under.iter().zip(&over) {
        if let (Some(u), Some(o)) = (u, o) {
            n.0 += 1;
            // Drawn after its surface: the test passes on equal depths.
            n.1 += (o > u) as u32;
        }
    }
    n
}

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// A mark `d` meters away on a surface around it, seen from over (floors)
/// or beside (walls) it, a few turns and offsets of the mark each.
fn views(d: f32) -> Vec<(String, Vec<u8>, Vec<u8>, Camera3)> {
    let mut out = Vec::new();
    for (name, u, v, eye) in [
        (
            "floor from above",
            X,
            Z,
            Vec3::new(0.13, 1.6 + d * 0.06, 0.0),
        ),
        ("floor from low", X, Z, Vec3::new(0.13, 0.5 + d * 0.02, 0.0)),
        ("wall ahead", X, Y, Vec3::new(0.31, 0.17, 0.0)),
        ("wall aside", Z, Y, Vec3::new(1.1 + d * 0.05, 0.4, 0.0)),
    ] {
        for (k, turn) in [0.0f32, 0.41, 1.17].into_iter().enumerate() {
            let at = Vec3::new(0.0, 0.0, d) + u * (0.07 * k as f32) + v * (0.037 * k as f32);
            let (s, c) = turn.sin_cos();
            let (a, b) = (u * c + v * s, v * c - u * s);
            let side = 0.6 + d * if v == Z { 0.25 } else { 0.08 };
            out.push((
                format!("{name}, {d} m, turn {turn}"),
                sheet(Vec3::new(0.0, 0.0, d), u, v, side * 7.0, 3),
                sheet(at, a, b, side, 1),
                Camera3 {
                    eye,
                    target: at,
                    fov_y: 60f32.to_radians(),
                    ..Camera3::DEFAULT
                },
            ));
        }
    }
    out
}

#[test]
fn a_decal_covers_its_surface_at_1_10_and_50_m_on_every_targets_depth() {
    for (target, r) in rasters() {
        let (mut fought, mut seen) = (0, 0);
        for d in [1.0, 10.0, 50.0] {
            for (view, surface, mark, cam) in views(d) {
                let (n, bad) = lost(&r, &surface, &mark, &cam, DrawFlags::DECAL);
                assert!(n > 10, "{target}, {view}: {n} pixels");
                assert_eq!(bad, 0, "{target}, {view}: {bad} of {n} pixels lost");
                let (n, bad) = lost(&r, &surface, &mark, &cam, DrawFlags::NONE);
                (seen, fought) = (seen + n, fought + bad);
            }
        }
        // The model does fight without the flag.
        println!("{target}: {fought} of {seen} pixels lost without the flag");
        assert!(fought * 50 > seen, "{target}: {fought} of {seen}");
    }
}

#[test]
fn what_stands_in_front_of_a_decal_hides_it() {
    // How far in front, at 1, 10 and 50 m: a hand's width up close, and
    // what the target's depth buffer can still tell far away.
    for (target, r) in rasters() {
        let front: [f32; 3] = match r.caps.family {
            trino_core::Family::N64 => [0.05, 0.8, 16.0],
            trino_core::Family::N3ds => [0.02, 0.05, 0.4],
            _ => [0.02, 0.02, 0.2],
        };
        for (d, front) in [1.0f32, 10.0, 50.0].into_iter().zip(front) {
            let cam = Camera3 {
                eye: Vec3::ZERO,
                target: Z,
                fov_y: 60f32.to_radians(),
                ..Camera3::DEFAULT
            };
            let side = 0.6 + d * 0.08;
            let mark = sheet(Vec3::new(0.0, 0.0, d), X, Y, side, 1);
            let board = sheet(Vec3::new(0.0, 0.0, d - front), X, Y, side * 2.0, 1);
            let (over, under) = (
                r.draw(&board, &cam, DrawFlags::NONE),
                r.draw(&mark, &cam, DrawFlags::DECAL),
            );
            let both = over.iter().zip(&under).filter_map(|(o, u)| o.zip(*u));
            let mut n = 0;
            for (o, u) in both {
                n += 1;
                assert!(
                    o < u,
                    "{target}: {front} m in front at {d} m does not hide it"
                );
            }
            assert!(n > 10, "{target}, {d} m");
        }
    }
}

#[test]
fn the_offset_is_exact_wraps_and_never_drifts() {
    let s = UvScroll::new(0.5, -0.25);
    assert_eq!(s.get(), [0.5, -0.25]);
    assert_eq!(s.offset(0.0), [0, 0]);
    assert_eq!(s.offset(1.0), [0x8000, 0xC000]);
    assert_eq!(s.offset(2.0), [0, 0x8000]);
    assert_eq!(uv_shift(s.offset(1.0)), [0.5, 0.75]);
    // Hours in, a frame still moves it by a frame's worth.
    for hours in [1.0f32, 5.0] {
        let t = hours * 3600.0;
        let (a, b) = (s.offset(t), s.offset(t + 1.0 / 64.0));
        assert_eq!(b[0].wrapping_sub(a[0]), 512, "{hours} h");
        assert_eq!(b[1].wrapping_sub(a[1]), 65536u32.wrapping_sub(256) as u16);
    }
    // The same number 64-bit integers give, and the whole repeats beside it,
    // for any clock a game reaches (the consoles' code has only 32).
    let mut t = 1.0f32 / 65536.0;
    while t < 1e6 {
        for s in [s, UvScroll([i16::MAX, -i16::MAX]), UvScroll([1, -1])] {
            for t in [t, -t] {
                let (offset, whole) = (s.offset(t), s.repeats(t));
                for k in 0..2 {
                    let all = s.0[k] as i64 * (t as f64 * 65536.0) as i64;
                    assert_eq!(offset[k], (all >> 10) as u16, "{s:?} at {t}");
                    assert_eq!(whole[k], all >> 26, "{s:?} at {t}");
                }
            }
        }
        t *= 1.37;
    }
    for t in [f32::NAN, f32::INFINITY, f32::MAX, -1e30, -3.5] {
        s.offset(t);
    }
    assert_eq!(s.offset(-1.0), [0x8000, 0x4000]);
    // The ends and what is not a number.
    assert_eq!(UvScroll::new(99.0, -99.0), UvScroll([i16::MAX, -i16::MAX]));
    assert_eq!(UvScroll::new(f32::NAN, 0.0), UvScroll::NONE);
    assert!(UvScroll::NONE.is_none() && !s.is_none());
}

#[test]
fn a_draw_with_neither_field_is_not_touched() {
    let blob = sheet(Vec3::new(0.0, 0.0, 3.0), X, Y, 1.0, 2);
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let mut tris = Vec::new();
    let (cam, at) = (Camera3::DEFAULT, Mat34::IDENTITY);
    let plain = ModelParams {
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    render3d::tessellate(&mesh, &at, &cam, &DEFAULT_LIGHT, &plain, SCREEN, &mut |t| {
        tris.push(t)
    });
    let text = |t: &[ScreenTri]| format!("{t:?}");
    let before = text(&tris);
    for caps in [Caps::PC, Caps::N64, Caps::N3DS, Caps::WEB] {
        place(&caps, &plain, UvScroll::NONE.offset(9.7), &mut tris);
        // A clamp is the sampler's, and water keeps its own flow and depth.
        let clamp = ModelParams {
            flags: DrawFlags::CLAMP,
            ..plain
        };
        place(&caps, &clamp, [0, 0], &mut tris);
        let water = ModelParams {
            water: Some(Water::DEFAULT),
            flags: DrawFlags::DECAL,
            ..plain
        };
        place(&caps, &water, [77, 99], &mut tris);
        assert_eq!(text(&tris), before);
    }
    // And one with them moves by just that.
    let mut moved = tris.clone();
    place(&Caps::PC, &plain, [0x4000, 0x8000], &mut moved);
    for (a, b) in tris.iter().zip(&moved) {
        for i in 0..3 {
            assert_eq!(b.uv[i], a.uv[i] + Vec2::new(0.25, 0.5));
        }
        assert_eq!((a.pts, a.z, a.w), (b.pts, b.z, b.w));
    }
}

#[test]
fn the_consoles_send_each_draw_down_the_path_that_can_draw_it() {
    let blob = bounded_cube();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let ctx = TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, SCREEN);
    let at = Mat34::IDENTITY;
    let with = |flags, uv_scroll| ModelParams {
        flags,
        uv_scroll,
        ..ModelParams::DEFAULT
    };
    let plain = ModelParams::DEFAULT;
    assert!(render3d::rsp_check(&ctx, &mesh, &at, &plain).is_ok());
    assert!(render3d::gpu_check(&ctx, &mesh, &at, &plain).is_ok());
    // A decal's depth is moved on the CPU.
    let decal = with(DrawFlags::DECAL, UvScroll::NONE);
    assert_eq!(
        render3d::rsp_check(&ctx, &mesh, &at, &decal),
        Err(RspReject::Decal)
    );
    assert_eq!(
        render3d::gpu_check(&ctx, &mesh, &at, &decal).unwrap_err(),
        GpuReject::Decal
    );
    // A scroll and a clamp are the texture's: the RSP keeps its draw, as is.
    for p in [
        with(DrawFlags::NONE, UvScroll::new(0.3, 0.0)),
        with(DrawFlags::CLAMP, UvScroll::NONE),
    ] {
        assert_eq!(
            render3d::rsp_check(&ctx, &mesh, &at, &p),
            render3d::rsp_check(&ctx, &mesh, &at, &plain)
        );
        // Their command is never remembered under the plain draw's key.
        assert_ne!(MemoKey::new(1, 0, &at, &p), MemoKey::new(1, 0, &at, &plain));
    }
    assert_eq!(MemoKey::new(1, 0, &at, &decal), None);
    assert!(MemoKey::new(1, 0, &at, &plain).is_some());
}

#[test]
fn a_clamped_draw_binds_its_texture_apart() {
    let bind = |p: &ModelParams| TexBind::model(7, p, TexFilter::Bilinear);
    let clamp = ModelParams {
        flags: DrawFlags::CLAMP,
        ..ModelParams::DEFAULT
    };
    let (tiled, clamped) = (bind(&ModelParams::DEFAULT), bind(&clamp));
    let board = TexBind::billboard(7, TexFilter::Bilinear);
    assert_eq!(
        [tiled.wrap, clamped.wrap, board.wrap],
        [TexWrap::Repeat, TexWrap::Clamp, TexWrap::Cutout]
    );
    let mut groups = [tiled.group(), clamped.group(), board.group()];
    groups.sort();
    assert!(groups[0] != groups[1] && groups[1] != groups[2]);
    // Water has two tiling layers.
    let water = ModelParams {
        water: Some(Water::DEFAULT),
        ..clamp
    };
    assert_eq!(bind(&water).wrap, TexWrap::Repeat);
    // The batch list of the N64 holds one per triangle.
    assert_eq!(size_of::<TexBind>(), 24);
}

/// Whether a draw receives the sun's shadow is the draw's, not a material's:
/// a submesh's surface neither carries it nor drops it, and the consoles'
/// commands don't know it.
#[test]
fn the_shadow_mark_is_the_whole_draws() {
    let shielded = ModelParams {
        flags: DrawFlags::NO_SHADOW_RECEIVE.with(DrawFlags::CLAMP),
        ..ModelParams::DEFAULT
    };
    let surface = trino_core::SubmeshSurface::of(&shielded);
    assert_eq!(surface.flags, DrawFlags::CLAMP);
    assert_eq!(surface.over(&ModelParams::DEFAULT).flags, DrawFlags::CLAMP);
    let decal = trino_core::SubmeshSurface {
        flags: DrawFlags::DECAL,
        ..surface
    };
    assert_eq!(
        decal.over(&shielded).flags,
        DrawFlags::DECAL.with(DrawFlags::NO_SHADOW_RECEIVE)
    );
    let key = |flags| {
        let p = ModelParams {
            flags,
            ..ModelParams::DEFAULT
        };
        trino_core::memo::MemoKey::new(1, 1, &trino_core::Mat34::IDENTITY, &p)
    };
    assert!(key(DrawFlags::NONE).is_some());
    assert!(key(DrawFlags::NONE) == key(DrawFlags::NO_SHADOW_RECEIVE));
}
