//! The atmosphere (ADR 0048, Bongo-Kart #84, #91) on the PC renderer: a
//! floor, a wall and the sky seen through height fog lit by the sun read
//! the colors `trino_core::atmosphere::Atmosphere::apply` predicts on both
//! T&L paths (the oracle); far fogs more than near, low more than high at
//! the same distance, toward the sun warmer than away, and the sky gains a
//! halo around the sun; the HUD drawn after the 3D stays clear; MSAA, the
//! post stack and the render scale draw the same air; without it (or on
//! the N64 and 3DS profiles) the frame is the old one byte for byte; the
//! sun shafts show with the sun on the screen and fade out without a jump
//! as it leaves, and at a quarter of the resolution above 540 lines draw
//! the half-resolution ones; render targets never get the air. Evidence
//! PNGs in `target/evidence/atmosphere`. GPU-gated like the goldens.

use std::path::{Path, PathBuf};

use trino_core::atmosphere::{Atmosphere, sun_on_screen};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Color, DynVertex, DynamicMesh, Light, Mat34, Material, ModelId, ModelParams, PostSettings,
    Rect, RenderTarget, Renderer, Shading, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

const FLOOR: ModelId = ModelId(71);
const WALL: ModelId = ModelId(72);
const COMB: ModelId = ModelId(73);
const RIDGE: ModelId = ModelId(74);
/// The sky (the clear color: nothing drawn there).
const SKY: Color = Color::rgb(70, 112, 176);
const FLOOR_RGB: Color = Color::rgb(92, 116, 70);
const WALL_RGB: Color = Color::rgb(40, 44, 54);
const COMB_RGB: Color = Color::rgb(30, 26, 24);
const RIDGE_RGB: Color = Color::rgb(58, 66, 60);
const W: u32 = 320;
const H: u32 = 180;
const EYE: Vec3 = Vec3::new(0.0, 6.0, 0.0);
const FOV_DEG: f32 = 60.0;

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless_sized(profile: SimProfile, w: u32, h: u32) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(profile)) {
        Ok(mut r) => {
            if profile == SimProfile::Native {
                r.set_internal_size(w, h);
            }
            r.set_hw_tnl(true);
            upload(&mut r);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn headless(profile: SimProfile) -> Option<PcRenderer> {
    headless_sized(profile, W, H)
}

fn evidence(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/atmosphere")
        .join(name)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// A mesh of flat quads (each split `cells` × `cells`), one color each.
fn quads(list: &[([Vec3; 4], Color)], cells: u16) -> Vec<u8> {
    let mut v = Vec::new();
    let mut i: Vec<u16> = Vec::new();
    for (corners, color) in list {
        let [a, b, c, d] = *corners;
        let base = v.len() as u16;
        for yi in 0..=cells {
            for xi in 0..=cells {
                let (u, t) = (xi as f32 / cells as f32, yi as f32 / cells as f32);
                // Bilinear between the corners a (0,0), b (1,0), d (0,1), c (1,1).
                let p = a * ((1.0 - u) * (1.0 - t))
                    + b * (u * (1.0 - t))
                    + c * (u * t)
                    + d * ((1.0 - u) * t);
                v.push(DynVertex::new(p, Vec3::new(0.0, 1.0, 0.0), *color));
            }
        }
        for yi in 0..cells {
            for xi in 0..cells {
                let q = base + yi * (cells + 1) + xi;
                let (r, s, t) = (q + 1, q + cells + 1, q + cells + 2);
                i.extend_from_slice(&[q, s, r, r, s, t]);
            }
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mut blob = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut blob), Ok(blob.len()));
    blob
}

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn upload(r: &mut PcRenderer) {
    // 4 × 4 km of ground in front of the eye.
    r.upload_mesh(
        FLOOR,
        quads(
            &[(
                [
                    v(-2000.0, 0.0, -200.0),
                    v(2000.0, 0.0, -200.0),
                    v(2000.0, 0.0, 3800.0),
                    v(-2000.0, 0.0, 3800.0),
                ],
                FLOOR_RGB,
            )],
            16,
        ),
    );
    // A cliff 200 m out on the left, 120 m tall.
    r.upload_mesh(
        WALL,
        quads(
            &[(
                [
                    v(-150.0, 0.0, 200.0),
                    v(-40.0, 0.0, 200.0),
                    v(-40.0, 120.0, 200.0),
                    v(-150.0, 120.0, 200.0),
                ],
                WALL_RGB,
            )],
            4,
        ),
    );
    // A row of posts 150 m out, in front of a low sun: the shafts' gaps.
    let posts: Vec<_> = (0..12)
        .map(|k| {
            let x = -66.0 + k as f32 * 12.0;
            (
                [
                    v(x, 0.0, 150.0),
                    v(x + 5.0, 0.0, 150.0),
                    v(x + 5.0, 32.0 + (k % 3) as f32 * 6.0, 150.0),
                    v(x, 32.0 + (k % 3) as f32 * 6.0, 150.0),
                ],
                COMB_RGB,
            )
        })
        .collect();
    r.upload_mesh(COMB, quads(&posts, 2));
    // Far hills: a jagged ridge 900 m out (the evidence's horizon).
    let ridge: Vec<_> = (0..24)
        .map(|k| {
            let x = -1200.0 + k as f32 * 100.0;
            let h0 = 40.0 + ((k * 37) % 11) as f32 * 9.0;
            let h1 = 40.0 + (((k + 1) * 37) % 11) as f32 * 9.0;
            (
                [
                    v(x, 0.0, 900.0),
                    v(x + 100.0, 0.0, 900.0),
                    v(x + 100.0, h1, 900.0),
                    v(x, h0, 900.0),
                ],
                RIDGE_RGB,
            )
        })
        .collect();
    r.upload_mesh(RIDGE, quads(&ridge, 1));
}

#[derive(Clone, Copy)]
struct Shot {
    /// Camera turn (radians, 0: looking down +z) and pitch (up +).
    yaw: f32,
    pitch: f32,
    /// Toward the sun (world).
    to_sun: Vec3,
    wall: bool,
    comb: bool,
    ridge: bool,
    /// A HUD rectangle after the 3D.
    hud: bool,
    /// The post stack with neutral settings (the 3D into the HDR scene).
    post: bool,
}

impl Default for Shot {
    fn default() -> Self {
        Shot {
            yaw: 0.0,
            pitch: 0.0,
            to_sun: v(0.3, 0.15, 1.0),
            wall: false,
            comb: false,
            ridge: false,
            hud: false,
            post: false,
        }
    }
}

const HUD_RECT: Rect = Rect::new(8.0, 8.0, 40.0, 20.0);
const HUD_RGB: Color = Color::rgb(250, 30, 140);

fn camera(s: &Shot) -> Camera3 {
    let (sy, cy) = (s.yaw.sin(), s.yaw.cos());
    let (sp, cp) = (s.pitch.sin(), s.pitch.cos());
    Camera3 {
        eye: EYE,
        target: EYE + v(sy * cp, sp, cy * cp) * 100.0,
        fov_y: FOV_DEG.to_radians(),
        ..Camera3::DEFAULT
    }
}

fn frame(r: &mut PcRenderer, s: &Shot, air: Option<&Atmosphere>) -> Vec<u8> {
    draw(r, s, air);
    r.read_offscreen()
}

fn draw(r: &mut PcRenderer, s: &Shot, air: Option<&Atmosphere>) {
    r.begin_frame(SKY);
    r.set_atmosphere(air);
    r.set_post(s.post.then_some(&PostSettings::DEFAULT));
    draw_3d(r, s);
    if s.hud {
        r.fill_rect(HUD_RECT, HUD_RGB);
    }
    r.end_frame();
}

/// The shot's camera, sun and models (the screen's or a target's).
fn draw_3d(r: &mut PcRenderer, s: &Shot) {
    r.set_camera(&camera(s));
    r.set_light(&Light {
        dir: -s.to_sun,
        ..DEFAULT_LIGHT
    });
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    let mut draw = |m| r.draw_model_matrix(m, &Mat34::IDENTITY, Material::VertexLit, &params);
    draw(FLOOR);
    if s.wall {
        draw(WALL);
    }
    if s.comb {
        draw(COMB);
    }
    if s.ridge {
        draw(RIDGE);
    }
}

fn at(px: &[u8], w: u32, x: u32, y: u32) -> [f32; 3] {
    let i = ((y * w + x) * 4) as usize;
    [px[i] as f32, px[i + 1] as f32, px[i + 2] as f32]
}

/// Mean absolute difference per channel and the largest one.
fn diff(a: &[u8], b: &[u8]) -> (f32, u8) {
    let mut sum = 0u64;
    let mut max = 0u8;
    for (x, y) in a.iter().zip(b) {
        let d = x.abs_diff(*y);
        sum += d as u64;
        max = max.max(d);
    }
    (sum as f32 / a.len() as f32, max)
}

fn focal(h: u32) -> f32 {
    (FOV_DEG.to_radians() * 0.5).cos() / (FOV_DEG.to_radians() * 0.5).sin() * h as f32 * 0.5
}

/// The world ray through pixel (x, y) of a level camera looking down +z
/// (right +x, up +y), not normalized.
fn ray(x: u32, y: u32, w: u32, h: u32) -> Vec3 {
    let f = focal(h);
    v(
        (x as f32 + 0.5 - w as f32 * 0.5) / f,
        -(y as f32 + 0.5 - h as f32 * 0.5) / f,
        1.0,
    )
}

fn len(p: Vec3) -> f32 {
    p.dot(p).sqrt()
}

/// How far a pixel moved from the scene toward the fog's color there:
/// 0 (clear) to 1 (all fog), by projection onto the line between them.
fn fog_fraction(scene: [f32; 3], fogged: [f32; 3], fog: [f32; 3]) -> f32 {
    let d: [f32; 3] = core::array::from_fn(|k| fog[k] - scene[k]);
    let m: [f32; 3] = core::array::from_fn(|k| fogged[k] - scene[k]);
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    (m[0] * d[0] + m[1] * d[1] + m[2] * d[2]) / dd
}

fn rgb255(c: [f32; 3]) -> [f32; 3] {
    c.map(|x| x * 255.0)
}

#[test]
fn no_atmosphere_draws_exactly_what_the_renderer_drew_before() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    for msaa in [false, true] {
        r.set_msaa(msaa);
        let s = Shot {
            wall: true,
            comb: true,
            hud: true,
            ..Shot::default()
        };
        let before = frame(&mut r, &s, None);
        assert_eq!(r.frame_times().atmospheres, 0);
        let fogged = frame(
            &mut r,
            &s,
            Some(&Atmosphere {
                shafts: 0.5,
                ..Atmosphere::DEFAULT
            }),
        );
        assert_eq!(r.frame_times().atmospheres, 1);
        assert_ne!(before, fogged, "msaa {msaa}: the air shows");
        // Off again: the frame before it, byte for byte.
        let after = frame(&mut r, &s, None);
        assert_eq!(after, before, "msaa {msaa}: a frame after the air");
        // Air with neither fog nor shafts runs nothing.
        let none = Atmosphere {
            density: 0.0,
            shafts: 0.0,
            ..Atmosphere::DEFAULT
        };
        let empty = frame(&mut r, &s, Some(&none));
        assert_eq!(r.frame_times().atmospheres, 0);
        assert_eq!(empty, before, "msaa {msaa}: air without fog or shafts");
    }
}

/// The air the oracle checks: denser than the default, the sun ahead and
/// to the right (the halo on screen).
fn oracle_air() -> Atmosphere {
    Atmosphere {
        density: 0.006,
        falloff: 0.02,
        start: 20.0,
        sky_distance: 1200.0,
        ..Atmosphere::DEFAULT
    }
}

#[test]
fn the_fog_matches_the_cpu_reference_on_both_paths() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let s = Shot::default();
    // And with the sky held back (`sky_opacity`): a painted sky kept, the
    // floor fogged as before. And a sun of its own (`sun`), on the other
    // side of the light's: the halo follows it, not the light.
    let skies = [
        oracle_air(),
        Atmosphere {
            sky_opacity: 0.3,
            ..oracle_air()
        },
        oracle_air().with_sun(v(-0.4, 0.1, 1.0)),
    ];
    for (air, hw) in skies.iter().flat_map(|a| [(a, true), (a, false)]) {
        r.set_hw_tnl(hw);
        let scene = frame(&mut r, &s, None);
        let fogged = frame(&mut r, &s, Some(air));
        let mut worst = (0.0f32, 0, 0);
        let mut checked = 0;
        for y in (0..H).step_by(5) {
            // The horizon's rows mix floor and sky within a pixel.
            if (y as i32 - H as i32 / 2).abs() < 3 {
                continue;
            }
            for x in (2..W).step_by(9) {
                let dir = ray(x, y, W, H);
                let dist = (dir.y < 0.0).then(|| EYE.y / -dir.y * len(dir));
                let want = rgb255(air.apply(
                    at(&scene, W, x, y).map(|c| c / 255.0),
                    EYE,
                    dir,
                    dist,
                    air.to_sun(-s.to_sun),
                ));
                let got = at(&fogged, W, x, y);
                for k in 0..3 {
                    let d = (got[k] - want[k]).abs();
                    if d > worst.0 {
                        worst = (d, x, y);
                    }
                }
                checked += 1;
            }
        }
        assert!(checked > 500);
        assert!(
            worst.0 <= 2.5,
            "hw {hw}, sky {}, sun {:?}: off by {} at ({}, {})",
            air.sky_opacity,
            air.sun,
            worst.0,
            worst.1,
            worst.2
        );
    }
    // And the two paths against each other, the posts and the wall in.
    let s = Shot {
        wall: true,
        comb: true,
        ..Shot::default()
    };
    let air = Atmosphere {
        shafts: 0.6,
        ..oracle_air()
    };
    r.set_hw_tnl(true);
    let gpu_px = frame(&mut r, &s, Some(&air));
    r.set_hw_tnl(false);
    let cpu_px = frame(&mut r, &s, Some(&air));
    let (mean, max) = diff(&gpu_px, &cpu_px);
    assert!(mean < 0.25 && max <= 8, "paths: mean {mean}, max {max}");
    write_png(&evidence("paths_gpu.png"), W, H, &gpu_px);
    write_png(&evidence("paths_cpu.png"), W, H, &cpu_px);
}

#[test]
fn far_fogs_more_than_near_and_the_near_ground_stays_clear() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let air = oracle_air();
    let s = Shot::default();
    let scene = frame(&mut r, &s, None);
    let fogged = frame(&mut r, &s, Some(&air));
    let x = W / 4;
    // Floor rows from the bottom (nearest) to just under the horizon.
    let mut prev = -1.0f32;
    let mut fractions = Vec::new();
    for y in (H / 2 + 4..H).rev().step_by(4) {
        let dir = ray(x, y, W, H);
        let dist = EYE.y / -dir.y * len(dir);
        let fog = rgb255(air.fog_rgb(dir, s.to_sun));
        let f = fog_fraction(at(&scene, W, x, y), at(&fogged, W, x, y), fog);
        if dist < air.start {
            assert_eq!(
                at(&scene, W, x, y),
                at(&fogged, W, x, y),
                "row {y}: {dist} m, before the start"
            );
        }
        assert!(f >= prev - 0.01, "row {y} ({dist} m): {f} after {prev}");
        prev = f;
        fractions.push((dist, f));
    }
    let (near, far) = (fractions[0], *fractions.last().unwrap());
    assert!(near.0 < air.start && far.0 > 150.0, "{fractions:?}");
    assert!(far.1 > 0.5 && near.1 < 0.01, "{fractions:?}");
}

#[test]
fn valleys_fill_and_peaks_stay_clear() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let air = Atmosphere {
        density: 0.02,
        falloff: 0.08,
        start: 8.0,
        ..Atmosphere::DEFAULT
    };
    let s = Shot {
        wall: true,
        ..Shot::default()
    };
    let scene = frame(&mut r, &s, None);
    let fogged = frame(&mut r, &s, Some(&air));
    let f = focal(H);
    // The cliff 200 m out, at x = -95 m: a pixel 15 m up and one 100 m up,
    // the same column (the high one a little farther away).
    let col = (W as f32 * 0.5 - 95.0 * f / 200.0) as u32;
    let row = |h: f32| (H as f32 * 0.5 - (h - EYE.y) * f / 200.0) as u32;
    let frac = |h: f32| {
        let y = row(h);
        let dir = ray(col, y, W, H);
        let fog = rgb255(air.fog_rgb(dir, s.to_sun));
        assert_eq!(
            at(&scene, W, col, y),
            [WALL_RGB.r, WALL_RGB.g, WALL_RGB.b].map(|c| c as f32),
            "the cliff at {h} m"
        );
        fog_fraction(at(&scene, W, col, y), at(&fogged, W, col, y), fog)
    };
    let (low, high) = (frac(15.0), frac(100.0));
    assert!(
        low > 0.6 && high < 0.35 && low > high + 0.35,
        "low {low}, high {high}"
    );
    write_png(&evidence("valley_before.png"), W, H, &scene);
    write_png(&evidence("valley_after.png"), W, H, &fogged);
}

/// Red minus blue: how warm a pixel is.
fn warmth(c: [f32; 3]) -> f32 {
    c[0] - c[2]
}

#[test]
fn toward_the_sun_the_fog_is_warmer_and_the_sky_has_a_halo() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let air = oracle_air();
    let ahead = Shot {
        to_sun: v(0.0, 0.12, 1.0),
        ..Shot::default()
    };
    let behind = Shot {
        to_sun: v(0.0, 0.12, -1.0),
        ..Shot::default()
    };
    let front = frame(&mut r, &ahead, Some(&air));
    let back = frame(&mut r, &behind, Some(&air));
    // Far floor and the low sky, a little off the sun's column.
    for y in [H / 2 + 6, H / 2 - 12] {
        let (a, b) = (at(&front, W, W / 2 + 30, y), at(&back, W, W / 2 + 30, y));
        assert!(
            warmth(a) > warmth(b) + 20.0,
            "row {y}: toward {a:?}, away {b:?}"
        );
    }
    // The halo: the sky beside the sun against the sky as high but 40°
    // off to the side; nearer the sun's color and brighter.
    let halo = Shot {
        to_sun: v(0.25, 0.2, 1.0),
        ..Shot::default()
    };
    let plain = frame(&mut r, &halo, None);
    let fogged = frame(&mut r, &halo, Some(&air));
    let f = focal(H);
    let sx = (W as f32 * 0.5 + 0.25 * f) as u32;
    let sy = (H as f32 * 0.5 - 0.2 * f) as u32;
    let near = at(&fogged, W, sx + 4, sy);
    let far = at(&fogged, W, 4, sy);
    let sky = [SKY.r, SKY.g, SKY.b].map(|c| c as f32);
    assert_eq!(at(&plain, W, sx + 4, sy), sky);
    assert_eq!(at(&plain, W, 4, sy), sky);
    let sun = [air.sun_color.r, air.sun_color.g, air.sun_color.b].map(|c| c as f32);
    let toward = |c: [f32; 3]| fog_fraction(sky, c, sun);
    assert!(
        toward(near) > toward(far) + 0.1 && warmth(near) > warmth(far) + 25.0,
        "near the sun {near:?}, 40° off {far:?}"
    );
    write_png(&evidence("sun_ahead.png"), W, H, &front);
    write_png(&evidence("sun_behind.png"), W, H, &back);
    write_png(&evidence("halo_before.png"), W, H, &plain);
    write_png(&evidence("halo_after.png"), W, H, &fogged);
}

#[test]
fn the_hud_drawn_after_the_3d_is_not_fogged() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let s = Shot {
        hud: true,
        ..Shot::default()
    };
    let fogged = frame(
        &mut r,
        &s,
        Some(&Atmosphere {
            density: 0.05,
            shafts: 1.0,
            ..Atmosphere::DEFAULT
        }),
    );
    let hud = [HUD_RGB.r, HUD_RGB.g, HUD_RGB.b].map(|c| c as f32);
    for (x, y) in [(10, 10), (40, 20), (47, 27)] {
        assert_eq!(at(&fogged, W, x, y), hud, "({x}, {y})");
    }
}

#[test]
fn msaa_post_and_render_scale_draw_the_same_air() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let s = Shot {
        to_sun: v(0.0, 0.1, 1.0),
        comb: true,
        ..Shot::default()
    };
    // The fog alone, then with the shafts: under MSAA the passes read each
    // pixel's first sample, a little off its center, so the posts' edges
    // in the shafts' mask move by a fraction of a pixel and the blur
    // spreads that along the rays; at half the render scale the mask has
    // a quarter of the texels (looser bounds with the shafts).
    for (shafts, msaa_slack, scale_slack) in [(0.0, 0.1, 0.5), (0.5, 0.6, 1.2)] {
        let air = Atmosphere {
            shafts,
            ..oracle_air()
        };
        let lit = (shafts > 0.0) as u32;
        r.set_msaa(false);
        let reference = frame(&mut r, &s, Some(&air));
        assert_eq!(r.frame_times().sun_shafts, lit);
        let plain = frame(&mut r, &s, None);
        // A mode's frame against the reference, the air's part only: the
        // same mode without the air moves the edges too (MSAA smooths them,
        // the scale's upscale softens them), so that difference is taken
        // off.
        let check = |r: &mut PcRenderer, what: &str, slack: f32| {
            let img = frame(r, &s, Some(&air));
            assert_eq!(r.frame_times().atmospheres, 1, "{what}");
            assert_eq!(r.frame_times().sun_shafts, lit, "{what}");
            let base = frame(r, &s, None);
            let (with_air, _) = diff(&reference, &img);
            let (without, _) = diff(&plain, &base);
            assert!(
                with_air <= without + slack,
                "{what}, shafts {shafts}: mean {with_air} with the air, {without} without"
            );
            img
        };
        // Neutral post: the air goes in before the stack (HDR scene).
        let post = frame(&mut r, &Shot { post: true, ..s }, Some(&air));
        assert_eq!(r.frame_times().post_passes, 1);
        assert_eq!(r.frame_times().atmospheres, 1);
        assert_eq!(r.frame_times().sun_shafts, lit);
        let (mean, max) = diff(&reference, &post);
        assert!(
            mean < 0.3 && max <= 3,
            "neutral post, shafts {shafts}: mean {mean}, max {max}"
        );
        r.set_msaa(true);
        let msaa = check(&mut r, "msaa", msaa_slack);
        let msaa_post = frame(&mut r, &Shot { post: true, ..s }, Some(&air));
        assert_eq!(r.frame_times().atmospheres, 1);
        let (mean, _) = diff(&msaa, &msaa_post);
        assert!(mean < 0.3, "msaa + post, shafts {shafts}: mean {mean}");
        r.set_msaa(false);
        r.set_render_scale(0.5);
        let scaled = check(&mut r, "render scale 0.5", scale_slack);
        r.set_render_scale(1.0);
        if shafts > 0.0 {
            write_png(&evidence("modes_reference.png"), W, H, &reference);
            write_png(&evidence("modes_post.png"), W, H, &post);
            write_png(&evidence("modes_msaa.png"), W, H, &msaa);
            write_png(&evidence("modes_scale_half.png"), W, H, &scaled);
        }
    }
}

#[test]
fn console_profiles_ignore_it() {
    let _g = gpu();
    for profile in [SimProfile::N64, SimProfile::N3ds] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        assert!(!r.caps().atmosphere);
        let s = Shot {
            wall: true,
            ..Shot::default()
        };
        let plain = frame(&mut r, &s, None);
        let with = frame(
            &mut r,
            &s,
            Some(&Atmosphere {
                shafts: 1.0,
                ..Atmosphere::VALLEY_MIST
            }),
        );
        assert_eq!(r.frame_times().atmospheres, 0);
        assert!(plain == with, "{profile:?}: the frame changed");
    }
}

/// The light the shafts add: the mean over the picture of the frame with
/// shafts minus the same frame without them.
fn shaft_light(r: &mut PcRenderer, s: &Shot, air: &Atmosphere) -> f32 {
    let with = frame(r, s, Some(air));
    let shafts = r.frame_times().sun_shafts;
    let without = frame(
        r,
        s,
        Some(&Atmosphere {
            shafts: 0.0,
            ..*air
        }),
    );
    let sum: i64 = with
        .iter()
        .zip(&without)
        .map(|(a, b)| *a as i64 - *b as i64)
        .sum();
    let light = sum as f32 / with.len() as f32;
    if shafts == 0 {
        assert_eq!(with, without, "no shaft passes, no change");
    }
    light
}

#[test]
fn shafts_show_with_the_sun_on_screen_and_fade_out_without_a_jump() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let air = Atmosphere {
        shafts: 0.7,
        ..Atmosphere::DUSK
    };
    let to_sun = v(0.0, 0.09, 1.0);
    // The camera turns away from the sun, one degree a frame, past the
    // screen's edge and on until the sun is behind it.
    let mut lights = Vec::new();
    for deg in (0..=100).chain([140, 180]) {
        let s = Shot {
            yaw: (deg as f32).to_radians(),
            to_sun,
            comb: true,
            ..Shot::default()
        };
        let light = shaft_light(&mut r, &s, &air);
        let sun_view = {
            let y = (deg as f32).to_radians();
            // The sun in view space for a camera turned by `y`.
            v(
                to_sun.x * y.cos() - to_sun.z * y.sin(),
                to_sun.y,
                to_sun.x * y.sin() + to_sun.z * y.cos(),
            )
        };
        let fade = sun_on_screen(sun_view, focal(H), (W as f32, H as f32)).1;
        if fade == 0.0 {
            assert_eq!(r.frame_times().sun_shafts, 0, "{deg}°");
            assert!(light.abs() < 1e-6, "{deg}°: {light} with the sun gone");
        }
        lights.push((deg, light, fade));
        if deg == 0 || deg == 30 {
            let img = frame(&mut r, &s, Some(&air));
            write_png(&evidence(&format!("shafts_{deg}deg.png")), W, H, &img);
        }
    }
    let peak = lights.iter().map(|l| l.1).fold(0.0f32, f32::max);
    assert!(lights[0].1 > 0.5 && peak > 0.5, "{lights:?}");
    // Never a jump between two frames a degree apart: the light changes
    // as the posts slide a pixel (8% of the peak) and as the fade does
    // (a smoothstep, `trino_core::atmosphere::sun_on_screen`), no more.
    for pair in lights[..=100].windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(
            (b.1 - a.1).abs() <= peak * (0.08 + 1.2 * (b.2 - a.2).abs()),
            "{}° → {}°: {} → {} (peak {peak}, fade {} → {})",
            a.0,
            b.0,
            a.1,
            b.1,
            a.2,
            b.2
        );
    }
    // The fade takes a few frames, not one.
    let fading = lights.iter().filter(|l| l.2 > 0.0 && l.2 < 1.0).count();
    assert!(fading >= 8, "{lights:?}");
    // Off the screen and behind the camera: nothing.
    let gone = lights.iter().filter(|l| l.0 >= 80).all(|l| l.1 == 0.0);
    assert!(gone, "{lights:?}");
}

/// A frame's shaft light (what the shafts add, 0..255 per channel) summed
/// over `n × n` blocks: the picture of the shafts at a lower resolution.
fn shaft_blocks(with: &[u8], without: &[u8], w: u32, h: u32, n: u32) -> Vec<f32> {
    let (bw, bh) = (w / n, h / n);
    let mut out = vec![0.0; (bw * bh) as usize];
    for y in 0..bh * n {
        for x in 0..bw * n {
            let i = ((y * w + x) * 4) as usize;
            let add: i32 = (0..3)
                .map(|c| with[i + c] as i32 - without[i + c] as i32)
                .sum();
            out[((y / n) * bw + x / n) as usize] += add as f32 / (3 * n * n) as f32;
        }
    }
    out
}

#[test]
fn quarter_resolution_shafts_draw_the_half_resolution_ones() {
    let _g = gpu();
    // Above 540 lines the shafts run at a quarter of the picture's
    // resolution (ADR 0048 §5): the same light, in the same places, as at
    // half resolution on a picture half as large.
    let air = Atmosphere {
        shafts: 0.6,
        ..Atmosphere::DUSK
    };
    let s = Shot {
        to_sun: v(0.0, 0.09, 1.0),
        comb: true,
        ridge: true,
        ..Shot::default()
    };
    let mut shots = Vec::new();
    for (w, h, n) in [(640, 360, 8), (1280, 720, 16)] {
        let Some(mut r) = headless_sized(SimProfile::Native, w, h) else {
            return;
        };
        let with = frame(&mut r, &s, Some(&air));
        assert_eq!(r.frame_times().sun_shafts, 1);
        let without = frame(&mut r, &s, Some(&Atmosphere { shafts: 0.0, ..air }));
        // 80 × 45 blocks either way.
        shots.push(shaft_blocks(&with, &without, w, h, n));
        if w == 1280 {
            write_png(&evidence("shafts_quarter_720p.png"), w, h, &with);
        }
    }
    let (half, quarter) = (&shots[0], &shots[1]);
    let total = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (a, b) = (total(half), total(quarter));
    assert!(a > 2.0, "the shafts light the picture: {a}");
    assert!(
        (b - a).abs() <= 0.1 * a,
        "the same light: {a} at half, {b} at a quarter"
    );
    let off = half
        .iter()
        .zip(quarter)
        .map(|(x, y)| (x - y).abs())
        .sum::<f32>()
        / half.len() as f32;
    assert!(off <= 0.1 * a, "in the same places: {off} off of {a}");
}

#[test]
fn render_targets_draw_without_the_air() {
    let _g = gpu();
    // A render target (ADR 0046) is a plain scene: the frame's air fogs
    // the screen's 3D only, never a mirror drawn before it.
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let target = RenderTarget::new("targets/air", 160, 90);
    let s = Shot {
        wall: true,
        comb: true,
        ..Shot::default()
    };
    let air = Atmosphere {
        shafts: 0.5,
        ..Atmosphere::VALLEY_MIST
    };
    let mut drawn = Vec::new();
    for air in [None, Some(&air)] {
        r.begin_frame(SKY);
        r.set_atmosphere(air);
        assert!(r.begin_target(&target, SKY));
        draw_3d(&mut r, &s);
        r.end_target();
        draw_3d(&mut r, &s);
        r.end_frame();
        assert_eq!(r.frame_times().atmospheres, air.is_some() as u32);
        drawn.push((r.read_target(&target).unwrap(), r.read_offscreen()));
    }
    assert_eq!(
        drawn[0].0, drawn[1].0,
        "the target is the same with the air"
    );
    assert_ne!(drawn[0].1, drawn[1].1, "the screen has it");
}

#[test]
fn evidence_the_air_before_and_after() {
    let _g = gpu();
    let (w, h) = (640, 360);
    let Some(mut r) = headless_sized(SimProfile::Native, w, h) else {
        return;
    };
    let scenes = [
        (
            "clear_day",
            Shot {
                to_sun: v(0.4, 0.18, 1.0),
                wall: true,
                ridge: true,
                ..Shot::default()
            },
            Atmosphere::DEFAULT,
        ),
        (
            "sun_behind",
            Shot {
                to_sun: v(0.4, 0.18, -1.0),
                wall: true,
                ridge: true,
                ..Shot::default()
            },
            Atmosphere::DEFAULT,
        ),
        (
            "valley_mist",
            Shot {
                to_sun: v(0.4, 0.3, 1.0),
                wall: true,
                ridge: true,
                ..Shot::default()
            },
            Atmosphere::VALLEY_MIST,
        ),
        (
            "dusk_shafts",
            Shot {
                to_sun: v(0.0, 0.09, 1.0),
                comb: true,
                ridge: true,
                ..Shot::default()
            },
            Atmosphere::DUSK,
        ),
    ];
    for (name, s, air) in scenes {
        let before = frame(&mut r, &s, None);
        let after = frame(&mut r, &s, Some(&air));
        assert_ne!(before, after, "{name}");
        write_png(&evidence(&format!("{name}_before.png")), w, h, &before);
        write_png(&evidence(&format!("{name}_after.png")), w, h, &after);
        if air.shafts > 0.0 {
            let no_shafts = frame(&mut r, &s, Some(&Atmosphere { shafts: 0.0, ..air }));
            write_png(
                &evidence(&format!("{name}_no_shafts.png")),
                w,
                h,
                &no_shafts,
            );
        }
    }
}

/// What the pass costs at 1080p, with the runner's 4× MSAA (with and
/// without the post stack) and without MSAA. Built with the trace, the GPU
/// time of the pass itself: the median of its `atmosphere` zone (timestamps
/// around its passes, issue #62). Always, the frame's wall time with and
/// without it: the two alternate in blocks of 10 frames (the iGPU's clock
/// drift falls on both) and the cost is the median of the paired blocks'
/// differences (noisier: a whole frame's drift). A measurement for ADR
/// 0048, not a gate:
///
/// ```sh
/// cargo test --release -p trino-platform-pc --features trino-core/trace \
///     --test atmosphere -- --ignored --nocapture atmosphere_cost
/// ```
///
/// The table goes to `target/evidence/atmosphere/cost-<adapter>.md`.
#[test]
#[ignore = "a measurement: run alone in release with --ignored --nocapture"]
fn atmosphere_cost_at_1080p() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use trino_core::trace::{self, TracePlatform, track};
    use trino_platform_pc::trace_host::TraceHost;

    let _g = gpu();
    let frames: usize = std::env::var("TRINO_BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240);
    let Some(mut r) = headless_sized(SimProfile::Native, 1920, 1080) else {
        return;
    };
    let zoned = trace::ENABLED && r.has_gpu_timer();
    let block = 10;
    let pairs = (frames / block).max(4);
    let mut table = String::from(
        "| MSAA | Post | Air | composite GPU ms (median / p95) | shafts GPU ms (median / p95) | post GPU ms | scene GPU ms | frame off ms | frame on ms | Δ frame ms (median of pairs) |\n|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (msaa, post) in [(true, false), (true, true), (false, false)] {
        r.set_msaa(msaa);
        let s = Shot {
            to_sun: v(0.0, 0.09, 1.0),
            wall: true,
            comb: true,
            ridge: true,
            post,
            ..Shot::default()
        };
        for (name, air) in [
            ("fog", Atmosphere::DEFAULT),
            (
                "fog + shafts",
                Atmosphere {
                    shafts: 0.6,
                    ..Atmosphere::DUSK
                },
            ),
        ] {
            let run = |r: &mut PcRenderer, air: Option<&Atmosphere>, n: usize| {
                let t = std::time::Instant::now();
                for _ in 0..n {
                    draw(r, &s, air);
                    r.wait_gpu();
                }
                t.elapsed().as_secs_f64() * 1000.0 / n as f64
            };
            run(&mut r, None, 20);
            run(&mut r, Some(&air), 20);
            assert_eq!(r.frame_times().atmospheres, 1);
            let (mut offs, mut ons, mut deltas) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..pairs {
                let off = run(&mut r, None, block);
                let on = run(&mut r, Some(&air), block);
                offs.push(off);
                ons.push(on);
                deltas.push(on - off);
            }
            let median = |v: &mut Vec<f64>| {
                v.sort_by(|a, b| a.total_cmp(b));
                v[v.len() / 2]
            };
            // Each pass's own GPU time, from the trace's zones.
            let mut zones = [
                "-".to_string(),
                "-".to_string(),
                "-".to_string(),
                "-".to_string(),
            ];
            if zoned {
                let lines = Rc::new(RefCell::new(String::new()));
                let sink = lines.clone();
                let mut host = TraceHost::start(
                    TracePlatform::Pc,
                    "atmosphere-cost",
                    Box::new(move |l: &str| sink.borrow_mut().push_str(l)),
                )
                .expect("the ring installs");
                // The GPU kept busy (a wait every third frame only), at the
                // clock a game's frames hold it at: an idle iGPU between
                // frames drops its clock and doubles the times.
                for i in 0..frames {
                    draw(&mut r, &s, Some(&air));
                    if i % 3 == 2 {
                        r.wait_gpu();
                    }
                    host.frame();
                }
                // The last frames' timestamps read back on later frames.
                for _ in 0..4 {
                    draw(&mut r, &s, None);
                    r.wait_gpu();
                    host.frame();
                }
                host.finish();
                let t = trino_trace::collect(&lines.borrow()).unwrap();
                let session = t.session("atmosphere-cost").unwrap();
                let zone = |name: &str| {
                    let mut us: Vec<f64> = session
                        .zones
                        .iter()
                        .filter(|z| z.track == track::GPU && session.name_of(z.name) == name)
                        .map(|z| z.dur as f64 / 1000.0)
                        .collect();
                    us.sort_by(|a, b| a.total_cmp(b));
                    us
                };
                let composite = zone("atmosphere");
                assert!(
                    composite.len() * 2 >= frames,
                    "{} zones of {frames}",
                    composite.len()
                );
                for (k, name) in ["atmosphere", "sun shafts", "composite", "scene"]
                    .iter()
                    .enumerate()
                {
                    let v = zone(name);
                    if !v.is_empty() {
                        zones[k] = if k < 2 {
                            format!("{:.3} / {:.3}", v[v.len() / 2], v[v.len() * 95 / 100])
                        } else {
                            format!("{:.3}", v[v.len() / 2])
                        };
                    }
                }
            }
            let [composite, shafts, post_ms, scene] = &zones;
            table.push_str(&format!(
                "| {} | {} | {name} | {composite} | {shafts} | {post_ms} | {scene} | {:.3} | {:.3} | {:+.3} |\n",
                if msaa { "4x" } else { "off" },
                if post { "neutral" } else { "none" },
                median(&mut offs),
                median(&mut ons),
                median(&mut deltas),
            ));
        }
    }
    let adapter = r.adapter_info();
    let text = format!(
        "Adapter: {adapter}\n1920x1080, {frames} frames a row{}\n\n{table}",
        if zoned {
            ""
        } else {
            " (no GPU zones: build with --features trino-core/trace on an adapter with timestamps)"
        }
    );
    println!("{text}");
    let slug: String = adapter
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let path = evidence(&format!("cost-{slug}.md"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
