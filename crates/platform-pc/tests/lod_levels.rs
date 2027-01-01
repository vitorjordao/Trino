//! The levels of detail the bake makes, drawn (issue #376, ADR 0132): each at
//! the distance `lod: Auto` gives it, beside the full mesh; and two parts of a
//! kit at different levels, whose common border must stay closed. GPU-gated
//! like the goldens.

use std::path::Path;

use trino_asset_pipeline::model::{MeshData, bake_model_measured, tmdl_bounds, tmdl_tris};
use trino_asset_pipeline::simplify::{LockMode, SimplifyOptions, simplify};
use trino_asset_pipeline::{Manifest, Platform, resolve_source};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{Color, Mat34, Material, ModelId, ModelParams, Renderer, Vec3};
use trino_platform_pc::{PcRenderer, SimProfile};

const FULL: ModelId = ModelId(1);
const LEVEL: ModelId = ModelId(2);
const BACK: Color = Color::rgb(255, 0, 255);

fn gpu() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

fn renderer([w, h]: [u32; 2]) -> Option<PcRenderer> {
    match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(mut r) => {
            r.set_internal_size(w, h);
            Some(r)
        }
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            None
        }
    }
}

fn frame(r: &mut PcRenderer, eye: Vec3, target: Vec3, draws: &[(ModelId, Mat34)]) -> Vec<u8> {
    r.begin_frame(BACK);
    r.set_camera(&Camera3 {
        eye,
        target,
        fov_y: 60.0f32.to_radians(),
        ..Camera3::DEFAULT
    });
    r.set_light(&DEFAULT_LIGHT);
    for (model, at) in draws {
        r.draw_model_matrix(*model, at, Material::VertexLit, &ModelParams::DEFAULT);
    }
    r.end_frame();
    r.read_offscreen()
}

fn is_back(p: &[u8]) -> bool {
    p[..3] == [255, 0, 255]
}

/// How a level's picture differs from the full mesh's.
#[derive(Clone, Copy, Debug, Default)]
struct Apart {
    /// Pixels either of the two covers.
    covered: usize,
    /// The mean difference over those, of 255.
    mean: f64,
    /// Pixels like none of the other picture's within one pixel of their
    /// place, in either direction (any channel more than [`NEAR`] away).
    lost: usize,
}

/// What still counts as the same color one pixel away.
const NEAR: u8 = 24;

fn apart(a: &[u8], b: &[u8], [w, h]: [u32; 2]) -> Apart {
    let (w, h) = (w as i32, h as i32);
    let px = |img: &[u8], x: i32, y: i32| {
        let k = (y * w + x) as usize * 4;
        [img[k], img[k + 1], img[k + 2]]
    };
    let far = |p: [u8; 3], q: [u8; 3]| (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap();
    let lost = |one: &[u8], two: &[u8], x: i32, y: i32| {
        let p = px(one, x, y);
        !(-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                let (x, y) = ((x + dx).clamp(0, w - 1), (y + dy).clamp(0, h - 1));
                far(p, px(two, x, y)) <= NEAR
            })
        })
    };
    let mut out = Apart::default();
    let mut sum = 0u64;
    for y in 0..h {
        for x in 0..w {
            let (p, q) = (px(a, x, y), px(b, x, y));
            if is_back(&p) && is_back(&q) {
                continue;
            }
            out.covered += 1;
            sum += (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum::<u64>();
            if p != q {
                out.lost += (lost(a, b, x, y) || lost(b, a, x, y)) as usize;
            }
        }
    }
    out.mean = sum as f64 / (out.covered.max(1) * 3) as f64;
    out
}

/// The models of castle64 and of the showcase that stand in the world.
const MODELS: &[&str] = &[
    "c64_block_castle",
    "c64_star",
    "c64_player_torso",
    "c64_player_arm",
    "c64_player_leg",
    "c64_boar",
    "c64_door_frame",
    "c64_door",
    "rock",
    "stone",
    "crate",
    "pillar",
    "tree-trunk",
    "tree-top",
    "lamp-post",
    "lamp-bulb",
    "coin-ring",
    "hero-capsule",
    "robot",
    "windmill",
    "bridge",
    "strider",
    "terrain_0_0_4",
    "terrain_10_2_1",
    "terrain_12_2_2",
    "terrain_16_8_2",
];

/// The errors a project writes first, in metres.
const ERRORS: [f32; 3] = [0.004, 0.012, 0.04];

/// The most a level's picture may be from the full mesh's at its distance: the
/// mean over the object's pixels, and the share of them with nothing like them
/// within a pixel.
const MOST: (f64, f64) = (3.0, 0.02);

/// Small round things whose few triangles carry one broad gradient of light:
/// at a pixel of error the outline holds, and the shade between corners is
/// another. They are told apart instead of raising everyone's limit.
const ROUND: &[&str] = &["lamp-bulb", "coin-ring", "hero-capsule"];
const MOST_ROUND: (f64, f64) = (24.0, 0.12);

/// Every level, from where `lod: Auto` draws it, against the full mesh.
#[test]
fn a_level_stays_under_its_error_at_its_distance() {
    let _gpu = gpu();
    let size = [960, 540];
    let Some(mut r) = renderer(size) else { return };
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let (mut wrong, mut levels) = (Vec::new(), 0);
    for name in MODELS {
        let decl = &manifest.models[*name];
        let source = resolve_source(&assets, Platform::Pc, &decl.file).unwrap();
        let mut opts = decl.options_for(Platform::Pc, name);
        let (full, _) = bake_model_measured(&source, &opts).unwrap();
        let bounds = tmdl_bounds(&full).unwrap();
        let all = tmdl_tris(&full);
        r.upload_mesh(FULL, full);
        let mut before = all;
        for error in ERRORS {
            opts.simplify = Some(SimplifyOptions::with_error(error));
            let (level, measured) = bake_model_measured(&source, &opts).unwrap();
            let tris = tmdl_tris(&level);
            if tris >= before {
                continue;
            }
            before = tris;
            levels += 1;
            let measured = measured.unwrap();
            assert!(measured <= error * 1.0001, "{name}: {measured}");
            r.upload_mesh(LEVEL, level);
            let d = start_in(measured, &bounds, size[1] as f32);
            for dir in [[0.6, 0.35, -0.72], [-0.8, 0.15, 0.58], [0.1, 0.8, 0.59]] {
                let eye = Vec3::new(dir[0], dir[1], dir[2]).normalized() * d;
                let target = Vec3::new(0.0, 0.0, 0.0);
                let one = frame(&mut r, eye, target, &[(FULL, Mat34::IDENTITY)]);
                let two = frame(&mut r, eye, target, &[(LEVEL, Mat34::IDENTITY)]);
                let a = apart(&one, &two, size);
                let lost = a.lost as f64 / a.covered.max(1) as f64;
                println!(
                    "{name}: {all} -> {tris} tris, {:.1} mm at {d:.1} m: mean {:.2}/255, \
                     {} of {} pixels lost ({:.2} %)",
                    measured * 1000.0,
                    a.mean,
                    a.lost,
                    a.covered,
                    lost * 100.0
                );
                assert!(a.covered > 0, "{name}: in the picture");
                // (A few pixels of a thing of a few hundred are no share.)
                let most = if ROUND.contains(name) {
                    MOST_ROUND
                } else {
                    MOST
                };
                if a.mean > most.0 || (lost > most.1 && a.lost > 4) {
                    wrong.push(format!("{name} at {error}: {a:?}"));
                }
            }
        }
    }
    assert!(levels >= 15, "{levels} levels compared");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn start_in(error: f32, bounds: &([f32; 3], [f32; 3]), lines: f32) -> f32 {
    use trino_asset_pipeline::lods::starts;
    // `starts` is for 1080 lines; the error's part of it goes with the lines.
    let at = starts(error, bounds)[0].1;
    let reach = starts(0.0, bounds)[0].1;
    (at - reach) * lines / trino_core::scene::LOD_LINES + reach
}

/// A wall of stones 2 m wide and 3 m high that bends and bumps up to its very
/// edge, from `x0`: a part of a kit, whose neighbor goes on where it ends.
fn part(x0: f32, tint: u8) -> MeshData {
    let (nx, ny) = (40u32, 60u32);
    let mut m = MeshData::default();
    for iy in 0..=ny {
        for ix in 0..=nx {
            let x = x0 + 2.0 * ix as f32 / nx as f32;
            let y = 3.0 * iy as f32 / ny as f32;
            // (Of the place alone: two parts agree where they meet.)
            let z = 0.06 * trino_core::math3d::sin(x * 9.0 + y * 4.0)
                + 0.05 * trino_core::math3d::sin(y * 11.0 - x * 3.0);
            // (Flat at the top and the bottom, whose outline is then straight.)
            m.positions.push([x, y, z * y * (3.0 - y) / 2.25]);
            m.normals.push([0.0, 0.0, -1.0]);
            m.colors.push([tint, 170, 150, 255]);
        }
    }
    for iy in 0..ny {
        for ix in 0..nx {
            let a = iy * (nx + 1) + ix;
            let (b, c, d) = (a + 1, a + nx + 1, a + nx + 2);
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    m
}

/// How many pixels show the background between two parts drawn at every pair
/// of levels, with their borders under `lock`.
fn holes(r: &mut PcRenderer, size: [u32; 2], lock: LockMode) -> usize {
    let levels = |x0: f32, tint: u8| {
        let full = part(x0, tint);
        let mut out = vec![full.clone()];
        for error in [0.01, 0.04, 0.12] {
            let o = SimplifyOptions {
                lock,
                ..SimplifyOptions::with_error(error)
            };
            out.push(simplify(&full, &o).mesh);
        }
        assert!(out[3].indices.len() * 4 < full.indices.len());
        out
    };
    let (left, right) = (levels(-2.0, 200), levels(0.0, 170));
    let mut holes = 0;
    for (i, a) in left.iter().enumerate() {
        for (j, b) in right.iter().enumerate() {
            r.upload_mesh(FULL, a.encode().unwrap());
            r.upload_mesh(LEVEL, b.encode().unwrap());
            // Straight on, and along the wall, where a step would open up.
            for eye in [[0.0, 1.5, -3.0], [-2.5, 1.0, -1.2], [1.8, 2.4, -1.0]] {
                let eye = Vec3::new(eye[0], eye[1], eye[2]);
                let target = Vec3::new(0.0, 1.5, 0.0);
                let both = [(FULL, Mat34::IDENTITY), (LEVEL, Mat34::IDENTITY)];
                let img = frame(r, eye, target, &both);
                let n = between(&img, size);
                if n > 0 && lock == LockMode::Borders {
                    println!("levels {i} and {j} from {eye:?}: {n} holes");
                }
                holes += n;
            }
        }
    }
    holes
}

/// Background pixels with the wall on both sides of them along the row.
fn between(img: &[u8], [w, h]: [u32; 2]) -> usize {
    let w = w as usize;
    let mut n = 0;
    for y in 0..h as usize {
        let row = &img[y * w * 4..(y + 1) * w * 4];
        let back: Vec<bool> = row.as_chunks::<4>().0.iter().map(|p| is_back(p)).collect();
        let first = back.iter().position(|b| !b);
        let last = back.iter().rposition(|b| !b);
        if let (Some(first), Some(last)) = (first, last) {
            n += back[first..=last].iter().filter(|b| **b).count();
        }
    }
    n
}

#[test]
fn two_kit_parts_at_different_levels_show_no_gap() {
    let _gpu = gpu();
    let size = [640, 360];
    let Some(mut r) = renderer(size) else { return };
    assert_eq!(holes(&mut r, size, LockMode::Borders), 0);
    // And the test sees one: borders that may be simplified come apart.
    let open = holes(&mut r, size, LockMode::None);
    println!("with no lock: {open} pixels of background between them");
    assert!(open > 50, "{open}");
}
