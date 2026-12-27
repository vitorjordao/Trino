//! Additive draws (`ModelParams::blend = Blend::Add`, Bongo-Kart #179,
//! ADR 0043 §2) on the PC renderer: a spark adds its light to what is
//! behind it instead of covering it; two sparks give the same pixel in
//! either depth order; an additive draw writes no depth; the GPU T&L takes
//! it and the frame is the CPU path's (plain, textured, lit, fogged,
//! instanced); its place among translucent draws is its depth's on both
//! paths, whatever the submission order (level with a CPU triangle it goes
//! after it); a double-sided one shows from behind; its CPU cost doesn't grow with its
//! vertices (issue #226); the console profiles add too. Evidence PNGs (sparks with and without additive, per
//! profile) in `target/evidence/additive`. GPU-gated like the goldens.

use std::path::{Path, PathBuf};

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::render3d::{Fog, PcGpuReject};
use trino_core::{
    BillboardParams, Blend, Color, DynVertex, DynamicMesh, Instance, LocalLight, Mat34, Material,
    ModelId, ModelParams, Renderer, Screen, Shading, SpriteId, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const WALL: ModelId = ModelId(51);
const SPARK: ModelId = ModelId(52);
const BURST: ModelId = ModelId(53);
const BLOCK: ModelId = ModelId(54);
const TILE: ModelId = ModelId(55);
const GRID: ModelId = ModelId(56);
const CHECKER: SpriteId = SpriteId(61);
const PUFF: SpriteId = SpriteId(62);
const W: u32 = 320;
const H: u32 = 240;
const WALL_RGB: [u8; 3] = [30, 30, 50];
const SPARK_RGB: [u8; 3] = [200, 100, 20];
const BLOCK_RGB: [u8; 3] = [60, 160, 60];

/// One GPU test at a time (parallel headless devices crash some drivers).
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

fn evidence(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/evidence/additive")
        .join(name)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn blob(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

/// A `side` square facing the camera (−z), one color.
fn quad(side: f32, rgb: [u8; 3]) -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let c = Color::rgb(rgb[0], rgb[1], rgb[2]);
    let h = side / 2.0;
    let v = [
        DynVertex::new(Vec3::new(-h, -h, 0.0), n, c),
        DynVertex::new(Vec3::new(h, -h, 0.0), n, c),
        DynVertex::new(Vec3::new(h, h, 0.0), n, c),
        DynVertex::new(Vec3::new(-h, h, 0.0), n, c),
    ];
    blob(&v, &[0, 2, 1, 0, 3, 2])
}

/// A spark: twelve thin rays from a hot center to transparent tips.
fn burst() -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let mut v = vec![DynVertex::new(
        Vec3::ZERO,
        n,
        Color::rgba(255, 220, 120, 255),
    )];
    let mut i = Vec::new();
    for k in 0..12u16 {
        let a = k as f32 * std::f32::consts::TAU / 12.0;
        let len = if k % 2 == 0 { 1.0 } else { 0.6 };
        let tip = |da: f32| {
            Vec3::new(
                (a + da).cos() * len * if da == 0.0 { 1.0 } else { 0.25 },
                (a + da).sin() * len * if da == 0.0 { 1.0 } else { 0.25 },
                0.0,
            )
        };
        let base = v.len() as u16;
        v.push(DynVertex::new(tip(0.0), n, Color::rgba(255, 90, 20, 0)));
        v.push(DynVertex::new(tip(0.35), n, Color::rgba(255, 160, 60, 160)));
        v.push(DynVertex::new(
            tip(-0.35),
            n,
            Color::rgba(255, 160, 60, 160),
        ));
        i.extend_from_slice(&[0, base + 1, base, 0, base, base + 2]);
    }
    blob(&v, &i)
}

fn upload(r: &mut PcRenderer) {
    r.upload_mesh(WALL, quad(20.0, WALL_RGB));
    r.upload_mesh(SPARK, quad(1.0, SPARK_RGB));
    r.upload_mesh(BURST, burst());
    r.upload_mesh(BLOCK, quad(0.6, BLOCK_RGB));
}

fn at(x: f32, y: f32, z: f32) -> Mat34 {
    scaled(x, y, z, 1.0)
}

fn scaled(x: f32, y: f32, z: f32, s: f32) -> Mat34 {
    Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::new(s, s, s), Vec3::new(x, y, z))
}

fn params(blend: Blend) -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        blend,
        ..ModelParams::DEFAULT
    }
}

fn begin(r: &mut PcRenderer) {
    r.begin_frame(Color::BLACK);
    r.set_camera(&Camera3 {
        eye: Vec3::new(0.0, 0.0, -4.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    r.draw_model_matrix(
        WALL,
        &at(0.0, 0.0, 3.0),
        Material::VertexLit,
        &params(Blend::Alpha),
    );
}

fn finish(r: &mut PcRenderer) -> (Vec<u8>, u32, u32) {
    r.end_frame();
    let size = r.screen_size(Screen::Top).unwrap();
    (r.read_offscreen(), size.x as u32, size.y as u32)
}

/// Two sparks side by side, overlapping in the middle; `near_left` puts
/// the left one in front.
fn pair(r: &mut PcRenderer, blend: Blend, near_left: bool) -> (Vec<u8>, u32, u32) {
    begin(r);
    let (zl, zr) = if near_left { (-0.1, 0.0) } else { (0.0, -0.1) };
    r.draw_model_matrix(
        SPARK,
        &at(-0.3, 0.0, zl),
        Material::VertexLit,
        &params(blend),
    );
    r.draw_model_matrix(
        SPARK,
        &at(0.3, 0.0, zr),
        Material::VertexLit,
        &params(blend),
    );
    finish(r)
}

fn px(img: &(Vec<u8>, u32, u32), fx: f32, fy: f32) -> [u8; 3] {
    let (x, y) = ((fx * img.1 as f32) as usize, (fy * img.2 as f32) as usize);
    let i = (y * img.1 as usize + x) * 4;
    [img.0[i], img.0[i + 1], img.0[i + 2]]
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter()
        .zip(b)
        .all(|(&x, y)| (x as i32 - y as i32).abs() <= tol)
}

fn add(a: [u8; 3], b: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|i| a[i].saturating_add(b[i]))
}

/// The left spark alone (x = −0.6 m), the overlap (center).
const LEFT: (f32, f32) = (0.40, 0.5);
const MIDDLE: (f32, f32) = (0.5, 0.5);

/// A spark shower over the wall, for the eye.
fn shower(r: &mut PcRenderer, blend: Blend) -> (Vec<u8>, u32, u32) {
    begin(r);
    let spots = [
        (-1.4, 0.6, 0.0, 1.0),
        (-0.4, 0.2, -0.2, 1.3),
        (0.2, 0.5, 0.1, 0.9),
        (1.1, -0.2, 0.0, 1.2),
        (-0.9, -0.6, -0.1, 0.8),
        (0.6, -0.7, 0.2, 1.0),
        (0.0, -0.1, -0.3, 0.7),
    ];
    for (x, y, z, s) in spots {
        let m = scaled(x, y, z, s);
        r.draw_model_matrix(BURST, &m, Material::VertexLit, &params(blend));
    }
    finish(r)
}

#[test]
fn additive_sparks_add_their_light_and_alpha_ones_cover() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let alpha = pair(&mut r, Blend::Alpha, true);
    let added = pair(&mut r, Blend::Add, true);
    assert!(near(px(&alpha, LEFT.0, LEFT.1), SPARK_RGB, 1));
    assert!(near(px(&alpha, MIDDLE.0, MIDDLE.1), SPARK_RGB, 1));
    let one = add(WALL_RGB, SPARK_RGB);
    let two = add(one, SPARK_RGB);
    assert!(
        near(px(&added, LEFT.0, LEFT.1), one, 2),
        "{:?} vs {one:?}",
        px(&added, LEFT.0, LEFT.1)
    );
    assert!(
        near(px(&added, MIDDLE.0, MIDDLE.1), two, 2),
        "{:?} vs {two:?} (saturated)",
        px(&added, MIDDLE.0, MIDDLE.1)
    );
    // Away from the sparks, the wall as it was.
    assert!(near(px(&added, 0.1, 0.1), WALL_RGB, 1));
    // Evidence: the pair, and a shower of sparks with and without.
    write_png(&evidence("pair_alpha.png"), alpha.1, alpha.2, &alpha.0);
    write_png(&evidence("pair_add.png"), added.1, added.2, &added.0);
    for (name, blend) in [
        ("sparks_alpha.png", Blend::Alpha),
        ("sparks_add.png", Blend::Add),
    ] {
        let img = shower(&mut r, blend);
        write_png(&evidence(name), img.1, img.2, &img.0);
    }
    let a = shower(&mut r, Blend::Alpha);
    let b = shower(&mut r, Blend::Add);
    let light = |img: &(Vec<u8>, u32, u32)| img.0.iter().map(|&v| v as u64).sum::<u64>();
    assert!(light(&b) > light(&a), "adding never darkens the frame");
}

#[test]
fn additive_sparks_ignore_their_depth_order() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // (The nearer spark is a little bigger on screen, so compare inside.)
    let a = pair(&mut r, Blend::Add, true);
    let b = pair(&mut r, Blend::Add, false);
    for (x, y) in [MIDDLE, LEFT, (0.55, 0.45), (0.47, 0.52)] {
        assert_eq!(px(&a, x, y), px(&b, x, y), "adding commutes at {x}, {y}");
    }
    // Translucent alpha sparks do depend on which is in front.
    let half = |r: &mut PcRenderer, near_left: bool| {
        begin(r);
        let (zl, zr) = if near_left { (-0.1, 0.0) } else { (0.0, -0.1) };
        let p = |c: Color| ModelParams {
            tint: c,
            ..params(Blend::Alpha)
        };
        let red = Color::rgba(255, 40, 40, 160);
        let blue = Color::rgba(40, 40, 255, 160);
        r.draw_model_matrix(SPARK, &at(-0.3, 0.0, zl), Material::VertexLit, &p(red));
        r.draw_model_matrix(SPARK, &at(0.3, 0.0, zr), Material::VertexLit, &p(blue));
        finish(r)
    };
    let c = half(&mut r, true);
    let d = half(&mut r, false);
    assert_ne!(px(&c, MIDDLE.0, MIDDLE.1), px(&d, MIDDLE.0, MIDDLE.1));
}

#[test]
fn additive_draws_write_no_depth_and_hide_behind_walls() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let frame = |r: &mut PcRenderer, blend: Blend, block_z: f32| {
        begin(r);
        r.draw_model_matrix(
            SPARK,
            &at(-0.3, 0.0, 0.0),
            Material::VertexLit,
            &params(blend),
        );
        // A camera change flushes the batch: the block comes after the
        // spark, whatever its depth.
        r.set_camera(&Camera3 {
            eye: Vec3::new(0.0, 0.0, -4.0),
            target: Vec3::ZERO,
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.draw_model_matrix(
            BLOCK,
            &at(-0.6, 0.0, block_z),
            Material::VertexLit,
            &params(Blend::Alpha),
        );
        finish(r)
    };
    // Behind the spark: hidden by an opaque spark, drawn over an additive
    // one (it wrote no depth).
    let opaque = frame(&mut r, Blend::Alpha, 1.0);
    assert!(near(px(&opaque, LEFT.0, LEFT.1), SPARK_RGB, 1));
    let added = frame(&mut r, Blend::Add, 1.0);
    assert!(near(px(&added, LEFT.0, LEFT.1), BLOCK_RGB, 1));
    // In front of it: the block covers either.
    for blend in [Blend::Alpha, Blend::Add] {
        let img = frame(&mut r, blend, -1.0);
        assert!(near(px(&img, LEFT.0, LEFT.1), BLOCK_RGB, 1), "{blend:?}");
    }
    // An additive spark behind an opaque block drawn first adds nothing
    // there (depth tested).
    begin(&mut r);
    r.draw_model_matrix(
        BLOCK,
        &at(-0.6, 0.0, -1.0),
        Material::VertexLit,
        &params(Blend::Alpha),
    );
    r.draw_model_matrix(
        SPARK,
        &at(-0.3, 0.0, 0.0),
        Material::VertexLit,
        &params(Blend::Add),
    );
    let img = finish(&mut r);
    assert!(near(px(&img, LEFT.0, LEFT.1), BLOCK_RGB, 1));
}

/// A `cells` × `cells` grid facing the camera, bulging toward it, with UVs.
fn grid(side: f32, cells: u16, rgba: Color, texture: Option<SpriteId>) -> Vec<u8> {
    let mut v = Vec::new();
    let mut i = Vec::new();
    for y in 0..=cells {
        for x in 0..=cells {
            let (u, w) = (x as f32 / cells as f32, y as f32 / cells as f32);
            let p = Vec3::new((u - 0.5) * side, (w - 0.5) * side, 0.0);
            let n = Vec3::new(p.x * 0.8, p.y * 0.8, -1.0).normalized();
            v.push(DynVertex {
                uv: Vec2::new(u * 2.0, w * 2.0),
                ..DynVertex::new(p, n, rgba)
            });
        }
    }
    for y in 0..cells {
        for x in 0..cells {
            let a = y * (cells + 1) + x;
            let (b, c) = (a + 1, a + cells + 1);
            i.extend_from_slice(&[a, c + 1, b, a, c, c + 1]);
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mesh = match texture {
        Some(t) => mesh.textured(t),
        None => mesh,
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

fn upload_more(r: &mut PcRenderer) {
    let checker: Vec<u8> = (0..64u32)
        .flat_map(|i| {
            let on = (i % 8 / 4 + i / 8 / 4) % 2 == 0;
            if on {
                [255, 220, 160, 255]
            } else {
                [40, 60, 90, 255]
            }
        })
        .collect();
    r.upload_sprite(CHECKER, 8, 8, &checker);
    r.upload_sprite(PUFF, 4, 4, &[255; 64]);
    let dim = Color::rgba(120, 90, 60, 200);
    r.upload_mesh(TILE, grid(1.0, 4, dim, Some(CHECKER)));
    r.upload_mesh(GRID, grid(1.0, 6, Color::rgb(70, 110, 150), None));
}

#[test]
fn the_gpu_path_draws_additive_models_like_the_cpu_path() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload_more(&mut r);
    let d = tnl_oracle::compare(&mut r, |r| shower(r, Blend::Add).0).unwrap();
    d.assert_within("additive shower");
    assert_eq!(d.gpu_draws, 8, "the wall and the seven sparks");
    let far = d
        .gpu
        .iter()
        .zip(&d.cpu)
        .filter(|(a, b)| a.abs_diff(**b) > 1);
    assert_eq!(far.count(), 0, "the same frame on both paths");
    // Textured, a tint below 255, lit per pixel (a lamp, gloss), culled and
    // double-sided, in fog, with and without MSAA, and instanced copies.
    let lamp = [LocalLight::point(
        Vec3::new(0.8, 0.4, -1.0),
        Color::rgb(255, 190, 120),
        2.5,
    )];
    let copies: Vec<Instance> = (0..5)
        .map(|i| Instance::new(at(i as f32 * 0.5 - 1.0, 0.9, i as f32 * 0.2)))
        .collect();
    let mut mixed = |r: &mut PcRenderer| {
        begin(r);
        r.set_light(&trino_core::Light {
            fog: Fog {
                color: Color::rgb(30, 40, 60),
                near: 3.0,
                far: 9.0,
            },
            ..DEFAULT_LIGHT
        });
        r.set_local_lights(&lamp);
        let add = ModelParams {
            blend: Blend::Add,
            ..ModelParams::DEFAULT
        };
        let tinted = ModelParams {
            tint: Color::rgba(255, 200, 255, 140),
            double_sided: true,
            ..add
        };
        let glossy = ModelParams { gloss: 160, ..add };
        let v = Material::VertexLit;
        r.draw_model_matrix(TILE, &at(-0.9, -0.2, 0.0), v, &add);
        r.draw_model_matrix(TILE, &at(-0.5, -0.4, 0.4), v, &tinted);
        r.draw_model_matrix(GRID, &at(0.6, 0.0, -0.3), v, &glossy);
        r.draw_model_instances(GRID, &copies, &add);
        r.end_frame();
        r.read_offscreen()
    };
    for msaa in [false, true] {
        r.set_msaa(msaa);
        let d = tnl_oracle::compare(&mut r, &mut mixed).unwrap();
        eprintln!("additive mixed, msaa {msaa}: {d}");
        d.assert_within("additive mixed");
        assert_eq!(d.gpu_draws, 9);
        r.set_hw_tnl(true);
        mixed(&mut r);
        assert_eq!(r.pc_gpu_rejects().iter().sum::<u32>(), 0);
        let (w, h, img) = d.side_by_side();
        write_png(&evidence(&format!("paths_msaa_{msaa}.png")), w, h, &img);
    }
}

/// A texture whose alpha blends keeps its own reason (`TextureAlpha`),
/// whatever the draw's blend, where its place among others shows; a glow
/// alone has none (ADR 0016 §15).
#[test]
fn an_additive_draw_keeps_its_other_reasons() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload_more(&mut r);
    r.upload_sprite(CHECKER, 1, 1, &[255, 255, 255, 128]);
    let mut stay = |blends: &[Blend]| {
        begin(&mut r);
        for blend in blends {
            let at = at(0.0, 0.0, 0.0);
            r.draw_model_matrix(TILE, &at, Material::VertexLit, &params(*blend));
        }
        r.end_frame();
        r.pc_gpu_rejects()[PcGpuReject::TextureAlpha.index()]
    };
    assert_eq!(stay(&[Blend::Add]), 0);
    assert_eq!(stay(&[Blend::Add, Blend::Add]), 0);
    assert_eq!(stay(&[Blend::Add, Blend::Alpha]), 2);
}

/// Where a spark stands among translucent draws is its depth's business:
/// behind a half-transparent pane it is dimmed by it, before the pane it
/// adds in full; the same on both T&L paths, in any submission order, and
/// against a blended billboard (always the CPU path's triangles).
#[test]
fn a_spark_keeps_its_place_among_translucent_draws() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload_more(&mut r);
    let pane = Color::rgba(0, 0, 200, 128);
    let frame = |r: &mut PcRenderer, spark_z: f32, spark_first: bool, billboard: bool| {
        begin(r);
        let spark = |r: &mut PcRenderer| {
            r.draw_model_matrix(
                SPARK,
                &at(0.0, 0.0, spark_z),
                Material::VertexLit,
                &params(Blend::Add),
            )
        };
        if spark_first {
            spark(r);
        }
        if billboard {
            r.draw_billboard(
                PUFF,
                Vec3::ZERO,
                &BillboardParams {
                    size: Vec2::new(2.0, 2.0),
                    tint: pane,
                    ..BillboardParams::DEFAULT
                },
            );
        } else {
            let glass = ModelParams {
                texture: None,
                tint: pane,
                ..params(Blend::Alpha)
            };
            let m = scaled(0.0, 0.0, 0.0, 3.0);
            r.draw_model_matrix(BLOCK, &m, Material::VertexLit, &glass);
        }
        if !spark_first {
            spark(r);
        }
        px(&finish(r), MIDDLE.0, MIDDLE.1)
    };
    for billboard in [false, true] {
        let over = |under: [u8; 3]| -> [u8; 3] {
            // (The mesh pane's own color multiplies its tint.)
            let own = if billboard { [255; 3] } else { BLOCK_RGB };
            let c = [pane.r, pane.g, pane.b];
            std::array::from_fn(|i| {
                let s = c[i] as f32 * own[i] as f32 / 255.0;
                ((s * 128.0 + under[i] as f32 * 127.0) / 255.0) as u8
            })
        };
        let behind = over(add(WALL_RGB, SPARK_RGB));
        let before = add(over(WALL_RGB), SPARK_RGB);
        assert!(!near(behind, before, 20), "the order shows");
        for hw in [true, false] {
            r.set_hw_tnl(hw);
            for first in [true, false] {
                let got = frame(&mut r, 0.5, first, billboard);
                assert!(near(got, behind, 2), "hw {hw}: {got:?} vs {behind:?}");
                let got = frame(&mut r, -0.5, first, billboard);
                assert!(near(got, before, 2), "hw {hw}: {got:?} vs {before:?}");
            }
        }
    }
}

/// The pane's color, and what a surface shows through it (the pane is
/// [`BLOCK`], whose own color multiplies the tint).
const PANE: Color = Color::rgba(0, 0, 200, 128);

fn through_pane(under: [u8; 3]) -> [u8; 3] {
    let c = [PANE.r, PANE.g, PANE.b];
    std::array::from_fn(|i| {
        let s = c[i] as f32 * BLOCK_RGB[i] as f32 / 255.0;
        ((s * 128.0 + under[i] as f32 * 127.0) / 255.0) as u8
    })
}

fn draw_pane(r: &mut PcRenderer, z: f32) {
    let glass = ModelParams {
        tint: PANE,
        ..params(Blend::Alpha)
    };
    let m = scaled(0.0, 0.0, z, 3.0);
    r.draw_model_matrix(BLOCK, &m, Material::VertexLit, &glass);
}

fn draw_spark(r: &mut PcRenderer, z: f32) {
    let m = at(0.0, 0.0, z);
    r.draw_model_matrix(SPARK, &m, Material::VertexLit, &params(Blend::Add));
}

/// A spark between two panes is dimmed by the near one alone: neither
/// "every glow first" nor "every glow last" gives this picture.
#[test]
fn a_spark_between_two_panes_is_dimmed_by_the_near_one_alone() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let want = through_pane(add(through_pane(WALL_RGB), SPARK_RGB));
    let first = through_pane(through_pane(add(WALL_RGB, SPARK_RGB)));
    let last = add(through_pane(through_pane(WALL_RGB)), SPARK_RGB);
    assert!(!near(want, first, 20) && !near(want, last, 20));
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for spark_at in 0..3 {
            for far_first in [true, false] {
                begin(&mut r);
                let mut panes = if far_first { [0.6, -0.6] } else { [-0.6, 0.6] }.into_iter();
                for k in 0..3 {
                    if k == spark_at {
                        draw_spark(&mut r, 0.0);
                    } else {
                        draw_pane(&mut r, panes.next().unwrap());
                    }
                }
                let got = px(&finish(&mut r), MIDDLE.0, MIDDLE.1);
                assert!(
                    near(got, want, 2),
                    "hw {hw}, spark sent {spark_at}, far first {far_first}: {got:?} vs {want:?}"
                );
            }
        }
    }
}

/// As far from the camera as a blended triangle of the CPU path, a copy of
/// the GPU path goes after it, whichever was sent first (ADR 0016 §14).
#[test]
fn a_spark_level_with_a_cpu_pane_adds_over_it() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    // The billboard's own color is its tint: a white sprite.
    r.upload_sprite(PUFF, 4, 4, &[255; 64]);
    let c = [PANE.r, PANE.g, PANE.b];
    let pane: [u8; 3] =
        std::array::from_fn(|i| ((c[i] as f32 * 128.0 + WALL_RGB[i] as f32 * 127.0) / 255.0) as u8);
    let want = add(pane, SPARK_RGB);
    for spark_first in [true, false] {
        begin(&mut r);
        if spark_first {
            draw_spark(&mut r, 0.0);
        }
        let puff = BillboardParams {
            size: Vec2::new(2.0, 2.0),
            tint: PANE,
            ..BillboardParams::DEFAULT
        };
        r.draw_billboard(PUFF, Vec3::ZERO, &puff);
        if !spark_first {
            draw_spark(&mut r, 0.0);
        }
        let got = px(&finish(&mut r), MIDDLE.0, MIDDLE.1);
        assert!(
            near(got, want, 2),
            "spark first {spark_first}: {got:?} vs {want:?}"
        );
    }
}

/// A glow and a pane of the same mesh and texture, one right after the other
/// in depth, are two calls: each keeps its own blend.
#[test]
fn a_glow_and_a_pane_of_one_mesh_keep_their_own_blend() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    upload_more(&mut r);
    for model in [SPARK, TILE] {
        for double_sided in [false, true] {
            for glow_z in [0.3, -0.3] {
                let mut frame = |r: &mut PcRenderer| {
                    begin(r);
                    let glow = ModelParams {
                        double_sided,
                        ..params(Blend::Add)
                    };
                    let pane = ModelParams {
                        tint: Color::rgba(90, 120, 255, 128),
                        double_sided,
                        ..params(Blend::Alpha)
                    };
                    let v = Material::VertexLit;
                    r.draw_model_matrix(model, &at(0.0, 0.0, glow_z), v, &glow);
                    r.draw_model_matrix(model, &at(0.0, 0.0, 0.0), v, &pane);
                    finish(r).0
                };
                let name = format!("{model:?}, two sides {double_sided}, glow at {glow_z}");
                let d = tnl_oracle::compare(&mut r, &mut frame).unwrap();
                d.assert_within(&name);
                assert_eq!(d.gpu_draws, 3, "{name}: the wall, the glow, the pane");
                let far = d
                    .gpu
                    .iter()
                    .zip(&d.cpu)
                    .filter(|(a, b)| a.abs_diff(**b) > 8);
                // (Edge pixels aside: the checker's texels, the outline.)
                assert!(far.count() < 200, "{name}: the same frame on both paths");
            }
        }
    }
}

/// Seen from behind, a double-sided glow adds as it does from the front, and
/// a single-sided one adds nothing.
#[test]
fn a_double_sided_glow_shows_from_behind() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let half_turn = Vec3::new(0.0, std::f32::consts::PI, 0.0);
    let turned = Mat34::from_rotation_scale_translation(half_turn, Vec3::ONE, Vec3::ZERO);
    let lit = add(WALL_RGB, SPARK_RGB);
    for hw in [true, false] {
        r.set_hw_tnl(hw);
        for (m, double_sided, want) in [
            (at(0.0, 0.0, 0.0), true, lit),
            (at(0.0, 0.0, 0.0), false, lit),
            (turned, true, lit),
            (turned, false, WALL_RGB),
        ] {
            begin(&mut r);
            let glow = ModelParams {
                double_sided,
                ..params(Blend::Add)
            };
            r.draw_model_matrix(SPARK, &m, Material::VertexLit, &glow);
            let got = px(&finish(&mut r), MIDDLE.0, MIDDLE.1);
            assert!(
                near(got, want, 2),
                "hw {hw}, two sides {double_sided}: {got:?} vs {want:?}"
            );
        }
    }
}

/// The CPU transforms no vertex of an additive draw, however many it has
/// (the work counters; `pc_tnl_bench`'s `additive_passes` has the times).
#[test]
fn an_additive_draws_cpu_work_does_not_grow_with_its_vertices() {
    let _g = gpu();
    let Some(mut r) = headless(SimProfile::Native) else {
        return;
    };
    let mut work = |cells: u16, hw: bool| {
        r.set_hw_tnl(hw);
        r.upload_mesh(GRID, grid(1.0, cells, Color::rgb(70, 110, 150), None));
        begin(&mut r);
        for k in 0..4 {
            r.draw_model_matrix(
                GRID,
                &at(0.0, 0.0, k as f32 * 0.1),
                Material::VertexLit,
                &params(Blend::Add),
            );
        }
        r.end_frame();
        let t = r.stats().tnl;
        (t.verts, t.emitted, t.pc_gpu_tris)
    };
    assert_eq!(work(4, true), (0, 0, 4 * 32 + 2));
    assert_eq!(work(100, true), (0, 0, 4 * 20_000 + 2));
    let (small, big) = (work(4, false), work(100, false));
    assert!(
        big.0 > small.0 * 100,
        "the CPU path pays: {small:?} {big:?}"
    );
}

#[test]
fn the_console_profiles_add_too() {
    let _g = gpu();
    for (profile, name) in [(SimProfile::N64, "n64"), (SimProfile::N3ds, "3ds")] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        let alpha = pair(&mut r, Blend::Alpha, true);
        let added = pair(&mut r, Blend::Add, true);
        let one = add(WALL_RGB, SPARK_RGB);
        // The N64 look quantizes to 5 bits a channel and dithers.
        assert!(
            near(px(&added, LEFT.0, LEFT.1), one, 12),
            "{name}: {:?} vs {one:?}",
            px(&added, LEFT.0, LEFT.1)
        );
        assert!(near(px(&alpha, LEFT.0, LEFT.1), SPARK_RGB, 12), "{name}");
        let img = shower(&mut r, Blend::Add);
        write_png(
            &evidence(&format!("sparks_add_{name}.png")),
            img.1,
            img.2,
            &img.0,
        );
    }
}
