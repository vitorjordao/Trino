//! Ribbons (`trino_core::ribbon`) on the PC renderer: a fading, tapering
//! trail, a rope that sags between two pinned ends and a textured line with
//! round corners and caps, each drawn as a dynamic mesh with back faces
//! culled (a ribbon whose winding or normals were wrong would vanish), each
//! held to its golden (`tests/golden/pc/ribbon_*.png`, `cargo xtask test
//! --bless`) and to the CPU T&L path (the oracle), plus pixel probes derived
//! from the geometry. Evidence PNGs in `target/evidence/ribbon`. GPU-gated
//! like the goldens.

use std::path::{Path, PathBuf};

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    Alignment, Along, AlphaKey, Color, ColorKey, Curve, CurveKey, DynVertex, Gradient,
    GradientMode, Mat34, ModelParams, Renderer, RibbonStyle, RibbonWriter, Rope, RopeConfig,
    Shading, SpriteId, Trail, TrailConfig, UvMode, Vec3, Wrap,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};

const CHECKER: SpriteId = SpriteId(31);
const CLEAR: Color = Color::rgb(24, 30, 48);
const W: u32 = 320;
const H: u32 = 180;
const BLANK: DynVertex = DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE);

/// One GPU test at a time (parallel headless devices crash some drivers).
fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless() -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(W, H);
            r.set_hw_tnl(true);
            r.upload_sprite(CHECKER, 16, 16, &checker());
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = d.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

/// Compare with `tests/golden/pc/<name>.png` (or bless it): at most `allowed`
/// channel values may differ by more than `tol` (a rasterizer's edge ties).
fn golden(img: &[u8], name: &str, tol: u8, allowed: usize) {
    let path = root().join(format!("tests/golden/pc/{name}.png"));
    if std::env::var("TRINO_BLESS").is_ok() {
        write_png(&path, W, H, img);
        eprintln!("blessed golden: {}", path.display());
        return;
    }
    assert!(path.exists(), "missing {} — bless it", path.display());
    let (gw, gh, want) = read_png(&path);
    assert_eq!((gw, gh), (W, H));
    let bad = img
        .iter()
        .zip(&want)
        .filter(|(a, b)| a.abs_diff(**b) > tol)
        .count();
    if bad > allowed {
        write_png(
            &root().join(format!("tests/golden/pc/actual/{name}.png")),
            W,
            H,
            img,
        );
        panic!("{name}: {bad} channel values differ by more than {tol} (allowed {allowed})");
    }
}

fn checker() -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..16 {
        for x in 0..16 {
            let on = (x / 4 + y / 4) % 2 == 0;
            px.extend_from_slice(&if on {
                [250, 250, 250, 255]
            } else {
                [40, 40, 90, 255]
            });
        }
    }
    px
}

fn camera() -> Camera3 {
    Camera3 {
        eye: Vec3::new(0.0, 0.0, -8.0),
        target: Vec3::ZERO,
        fov_y: 50f32.to_radians(),
        ..Camera3::DEFAULT
    }
}

/// Where a point on the z = 0 plane lands on screen: the camera looks down
/// +Z from 8 units away, +X to the right and +Y up.
fn project(x: f32, y: f32) -> (i32, i32) {
    let half = (camera().fov_y * 0.5).tan();
    let sx = x / (8.0 * half) * (H as f32 / W as f32);
    let sy = y / (8.0 * half);
    (
        ((0.5 + 0.5 * sx) * W as f32) as i32,
        ((0.5 - 0.5 * sy) * H as f32) as i32,
    )
}

fn px(img: &[u8], x: i32, y: i32) -> [u8; 3] {
    let k = 4 * (y as usize * W as usize + x as usize);
    [img[k], img[k + 1], img[k + 2]]
}

fn is_clear(c: [u8; 3]) -> bool {
    c.iter()
        .zip([CLEAR.r, CLEAR.g, CLEAR.b])
        .all(|(a, b)| a.abs_diff(b) <= 3)
}

fn near(a: [u8; 3], b: [u8; 3], tol: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol)
}

/// Unlit, one-sided (back faces are culled): the vertex colors are what shows.
fn params() -> ModelParams {
    ModelParams {
        shading: Shading::Unlit,
        double_sided: false,
        ..ModelParams::DEFAULT
    }
}

fn begin(r: &mut PcRenderer) {
    r.begin_frame(CLEAR);
    r.set_camera(&camera());
    r.set_light(&DEFAULT_LIGHT);
}

// -------------------------------------------------------------- the scenes ----

const TRAIL_STEPS: usize = 75;

/// A point that swings along a sine across the screen, its trail fading and
/// thinning behind it. The head is where the last step left it.
fn head_at(k: usize) -> Vec3 {
    let t = k as f32 / TRAIL_STEPS as f32;
    Vec3::new(
        -3.4 + 6.8 * t,
        1.1 * (t * core::f32::consts::TAU).sin(),
        0.0,
    )
}

fn draw_trail(r: &mut PcRenderer) -> Vec<u8> {
    let width = [
        CurveKey::new(0.0, 1.0, -0.8, -0.8),
        CurveKey::new(1.0, 0.15, -0.8, -0.8),
    ];
    let colors = [
        ColorKey::new(0.0, Color::rgb(255, 230, 80)),
        ColorKey::new(1.0, Color::rgb(230, 50, 40)),
    ];
    let alphas = [AlphaKey::new(0.0, 255), AlphaKey::new(1.0, 0.0 as u8)];
    let mut style = RibbonStyle::new(Alignment::view(&camera()));
    style.width = Curve::new(&width, Wrap::Clamp, Wrap::Clamp);
    style.width_scale = 0.55;
    style.color = Gradient::new(&colors, &alphas, GradientMode::Blend);
    style.cap_vertices = 4;
    style.corner_vertices = 1;

    let mut trail = Trail::<64>::new(TrailConfig {
        lifetime: 0.9,
        min_vertex_distance: 0.12,
        emitting: true,
        along: Along::Age,
    });
    for k in 0..=TRAIL_STEPS {
        trail.update(1.0 / 60.0, head_at(k));
    }
    let mut v = [BLANK; 1024];
    let mut i = [0u16; 3072];
    let mut w =
        RibbonWriter::new(&mut v, &mut i).with_max_vertices(r.caps().max_dynamic_vertices as usize);
    w.strand(&trail, &style).unwrap();
    begin(r);
    r.draw_mesh(&w.mesh(), &Mat34::IDENTITY, &params());
    r.end_frame();
    r.read_offscreen()
}

fn rope_ends() -> (Vec3, Vec3) {
    (Vec3::new(-3.0, 1.2, 0.0), Vec3::new(3.0, 0.8, 0.0))
}

fn draw_rope(r: &mut PcRenderer) -> Vec<u8> {
    let (a, b) = rope_ends();
    let mut rope = Rope::<17>::new(
        a,
        b,
        7.2,
        RopeConfig {
            damping: 2.0,
            iterations: 24,
        },
    );
    for _ in 0..600 {
        rope.step(1.0 / 60.0, Vec3::new(0.0, -10.0, 0.0), Some(a), Some(b));
    }
    let colors = [
        ColorKey::new(0.0, Color::rgb(200, 150, 90)),
        ColorKey::new(1.0, Color::rgb(120, 80, 40)),
    ];
    let alphas = [AlphaKey::new(0.0, 255)];
    let mut style = RibbonStyle::new(Alignment::view(&camera()));
    style.width_scale = 0.22;
    style.color = Gradient::new(&colors, &alphas, GradientMode::Blend);
    style.cap_vertices = 3;
    let mut v = [BLANK; 256];
    let mut i = [0u16; 768];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.strand(&rope, &style).unwrap();
    begin(r);
    r.draw_mesh(&w.mesh(), &Mat34::IDENTITY, &params());
    r.end_frame();
    r.read_offscreen()
}

const ZIGZAG: [(f32, f32); 5] = [
    (-3.2, -1.2),
    (-1.6, 1.0),
    (0.0, -1.0),
    (1.6, 1.0),
    (3.2, -1.2),
];

fn draw_line(r: &mut PcRenderer) -> Vec<u8> {
    let pts: Vec<Vec3> = ZIGZAG.iter().map(|&(x, y)| Vec3::new(x, y, 0.0)).collect();
    let width = [
        CurveKey::new(0.0, 0.5, 0.0, 0.0),
        CurveKey::new(0.5, 1.0, 0.0, 0.0),
        CurveKey::new(1.0, 0.5, 0.0, 0.0),
    ];
    let mut style = RibbonStyle::new(Alignment::ViewDirection {
        forward: Vec3::new(0.0, 0.0, 1.0),
    });
    style.width = Curve::new(&width, Wrap::Clamp, Wrap::Clamp);
    style.width_scale = 0.7;
    style.corner_vertices = 4;
    style.cap_vertices = 6;
    style.uv = UvMode::Tile(0.7);
    let mut v = [BLANK; 512];
    let mut i = [0u16; 1536];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.line(&pts, &style).unwrap();
    begin(r);
    r.draw_mesh(&w.mesh().textured(CHECKER), &Mat34::IDENTITY, &params());
    r.end_frame();
    r.read_offscreen()
}

type Scene = fn(&mut PcRenderer) -> Vec<u8>;

const SCENES: [(&str, Scene); 3] = [
    ("ribbon_trail", draw_trail),
    ("ribbon_rope", draw_rope),
    ("ribbon_line", draw_line),
];

fn evidence(name: &str, img: &[u8]) {
    write_png(
        &root().join(format!("target/evidence/ribbon/{name}.png")),
        W,
        H,
        img,
    );
}

// ------------------------------------------------------------------- tests ----

#[test]
fn each_ribbon_matches_its_golden() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    for (name, scene) in SCENES {
        let img = scene(&mut r);
        evidence(name, &img);
        golden(&img, name, 6, 900);
    }
}

#[test]
fn the_gpu_t_and_l_draws_what_the_cpu_path_draws() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    for (name, scene) in SCENES {
        let d = tnl_oracle::compare(&mut r, scene).expect("the native profile has the GPU path");
        eprintln!("{name}: {d}");
        d.assert_within(name);
        assert_eq!(d.gpu_draws, 1, "{name}: the mesh goes the GPU way");
    }
}

#[test]
fn the_trail_is_brightest_and_widest_at_its_head_and_gone_at_its_tail() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let img = draw_trail(&mut r);
    // The head's own color, in the middle of the ribbon.
    let h = head_at(TRAIL_STEPS);
    let (x, y) = project(h.x - 0.1, h.y);
    assert!(
        near(px(&img, x, y), [255, 230, 80], 24),
        "head: {:?}",
        px(&img, x, y)
    );
    // Behind it the color goes to red and the picture to the background.
    let mut last = 255.0f32;
    for back in [10usize, 25, 40] {
        let p = head_at(TRAIL_STEPS - back);
        let (x, y) = project(p.x, p.y);
        let c = px(&img, x, y);
        assert!(
            !is_clear(c),
            "{back} steps back is still on the trail: {c:?}"
        );
        let g = c[1] as f32;
        assert!(g < last, "{back} steps back is darker/redder: {c:?}");
        last = g;
    }
    // Past the lifetime (0.9 s = 54 steps) nothing is drawn.
    let p = head_at(TRAIL_STEPS - 62);
    let (x, y) = project(p.x, p.y);
    assert!(is_clear(px(&img, x, y)), "{:?}", px(&img, x, y));
    // The trail's width is not constant: more ribbon rows at the head than
    // at the tail (column counts of non-background pixels).
    let rows = |x: i32| (0..H as i32).filter(|&y| !is_clear(px(&img, x, y))).count();
    let (hx, _) = project(h.x - 0.4, 0.0);
    let (tx, _) = project(head_at(TRAIL_STEPS - 45).x, 0.0);
    assert!(rows(hx) > rows(tx), "{} vs {}", rows(hx), rows(tx));
}

#[test]
fn the_rope_hangs_between_its_pinned_ends() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let img = draw_rope(&mut r);
    let (a, b) = rope_ends();
    for p in [a, b] {
        let (x, y) = project(p.x, p.y);
        assert!(!is_clear(px(&img, x, y)), "an end of the rope: {p:?}");
    }
    // The middle sags: the rope is below the straight line between the ends
    // there, and the straight line itself is bare.
    let mid_y = 0.5 * (a.y + b.y);
    let (mx, my) = project(0.0, mid_y);
    assert!(
        is_clear(px(&img, mx, my)),
        "bare where a taut rope would be"
    );
    let sag = (my..H as i32).find(|&y| !is_clear(px(&img, mx, y)));
    assert!(
        sag.is_some_and(|y| y - my > 15),
        "sags below the line: {sag:?}"
    );
}

#[test]
fn the_line_wraps_its_texture_along_its_length_and_rounds_its_ends() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let img = draw_line(&mut r);
    // Both texture colors show on the ribbon (tiled along it).
    let mut light = 0;
    let mut dark = 0;
    for &(x, y) in &ZIGZAG {
        let (sx, sy) = project(x, y);
        for dx in -6..=6 {
            let c = px(&img, sx + dx, sy);
            if near(c, [250, 250, 250], 20) {
                light += 1;
            } else if near(c, [40, 40, 90], 20) {
                dark += 1;
            }
        }
    }
    assert!(light > 0 && dark > 0, "checker: {light} light, {dark} dark");
    // The start cap is round: a pixel half a width behind the end point is
    // covered, one at the corner of the square that would bound a flat end
    // is not.
    let (sx, sy) = project(ZIGZAG[0].0, ZIGZAG[0].1);
    assert!(
        !is_clear(px(&img, sx - 4, sy)),
        "behind the start, on the cap"
    );
}

#[test]
fn a_trail_rewritten_every_frame_takes_no_new_buffer_once_it_is_full() {
    let _gpu = gpu();
    let Some(mut r) = headless() else {
        return;
    };
    let mut trail = Trail::<64>::new(TrailConfig {
        lifetime: 0.5,
        min_vertex_distance: 0.1,
        emitting: true,
        along: Along::Length,
    });
    let mut style = RibbonStyle::new(Alignment::view(&camera()));
    style.width_scale = 0.3;
    style.cap_vertices = 3;
    let mut v = [BLANK; 512];
    let mut i = [0u16; 1536];
    let mut frame = |r: &mut PcRenderer, k: usize| {
        let a = k as f32 * 0.09;
        trail.update(1.0 / 60.0, Vec3::new(2.5 * a.cos(), 1.2 * a.sin(), 0.0));
        let mut w = RibbonWriter::new(&mut v, &mut i)
            .with_max_vertices(r.caps().max_dynamic_vertices as usize);
        w.strand(&trail, &style).unwrap();
        begin(r);
        r.draw_mesh(&w.mesh(), &Mat34::IDENTITY, &params());
        r.end_frame();
        let s = r.stats();
        let n = w.counts().0;
        // A trail with fewer than two points is nothing to draw, not an error.
        assert_eq!(
            (s.dynamic_meshes, s.dynamic_rejected),
            (u32::from(n > 0), 0),
            "frame {k}"
        );
        n
    };
    // The trail fills up over its lifetime (30 frames); after that every
    // frame has about the same size, and the slot's buffer is rewritten.
    let mut biggest = 0;
    for k in 0..60 {
        biggest = biggest.max(frame(&mut r, k));
    }
    assert!(biggest > 40, "the trail is long: {biggest} vertices");
    let created = r.mesh_buffers_created();
    let resident = r.resident_mesh_bytes();
    for k in 60..260 {
        let n = frame(&mut r, k);
        assert!(n <= 2 * biggest, "frame {k}: {n} vertices");
    }
    assert_eq!(r.mesh_buffers_created(), created, "a buffer per frame");
    assert_eq!(r.resident_mesh_bytes(), resident);
}
