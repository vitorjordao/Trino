//! The `parallax` step (issue #366, ADR 0122): two cards turned the same way,
//! over a picture of sixteen cells, each at its own height. The right one, seen
//! at a slant, is read where the view ray meets the height
//! (`trino_core::surface_set::march`, at the `Medium` surface level); the left
//! one's fade ends before the eye, so it is read flat. Each probe lies well inside a cell of what the core says
//! it shows. The PC and the browsers draw it and keep it as a golden
//! (`parallax.png`); the consoles draw no parallax and compile none of it.
//!
//! A second frame lays a mark over the marched card, marked as over a march
//! (`Parallax::UNDER`, ADR 0129 §8) and tinted: it shows the card's own cells,
//! tinted, where the card's march finds them. The hosts that upload a model
//! draw it (the PC's tests, and the browsers, WebGL2 too).

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
use trino_core::DrawFlags;
use trino_core::render3d::{Camera3, Light};
use trino_core::surface_set as set;
use trino_core::{
    Caps, Color, DynVertex, DynamicMesh, Mat34, ModelParams, Parallax, Renderer, SpriteId, Surface,
    SurfaceMaps, SurfaceSetting, TextureImage, Vec2, Vec3,
};

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -4.0),
    target: Vec3::ZERO,
    fov_y: 0.8,
    ..Camera3::DEFAULT
};
/// The ambient is all of the light: a pixel is its texel.
const SUN: Light = Light {
    dir: Vec3::new(0.0, -0.6, 0.8),
    color: Color::WHITE,
    ambient: 1.0,
    ambient_color: Color::WHITE,
    ..trino_core::DEFAULT_LIGHT
};

/// Where the cards stand: the marched one where the turn shows it at a slant.
const CARDS: [f32; 2] = [1.0, -1.0];
const HALF: f32 = 0.75;
/// The cards turned about the upright axis: the view is at a slant.
const TURN: (f32, f32) = (0.5, 0.866_025_4);

const COLOR: SpriteId = SpriteId::from_path("runtime/selftest-parallax");
const HEIGHT: SpriteId = SpriteId::from_path("runtime/selftest-parallax_h");
const CELLS: usize = 4;
const CELL: usize = 16;
const SIDE: usize = CELLS * CELL;

/// Cell `i`'s color and height.
const fn cell(i: usize) -> ([u8; 3], u8) {
    let v = i as u32;
    let color = [
        (40 + v * 7 % 16 * 13) as u8,
        (40 + v * 11 % 16 * 13) as u8,
        (40 + v * 5 % 16 * 13) as u8,
    ];
    let height = [255, 60, 180, 120];
    (color, height[(i + i / CELLS * 2) % 4])
}

fn parallax_of(card: usize) -> Parallax {
    Parallax {
        // Deep enough that many probes show the next cell over.
        depth_mm: 450,
        steps: 48,
        // The second's is over a metre from the eye.
        fade_dm: if card == 0 { [120, 180] } else { [1, 10] },
        flags: 0,
    }
}

fn surface_of(card: usize) -> Surface {
    Surface {
        parallax: Some(parallax_of(card)),
        ..Surface::of(SurfaceMaps::NONE.with_height(HEIGHT, 0))
    }
}

/// The card's directions: along it (where u grows), up, and out of it.
fn axes() -> (Vec3, Vec3, Vec3) {
    let (s, c) = TURN;
    (
        Vec3::new(c, 0.0, s),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(s, 0.0, -c),
    )
}

/// The card's corners and their coordinates: left below, left above, right
/// above, right below.
fn corners(card: usize) -> [(Vec3, Vec2); 4] {
    let (right, up, _) = axes();
    let middle = Vec3::new(CARDS[card], 0.0, 0.0);
    [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].map(|(x, y)| {
        (
            middle + right * (x * HALF) + up * (y * HALF),
            Vec2::new(0.5 + x * 0.5, 0.5 - y * 0.5),
        )
    })
}

/// The marched card as a baked mesh whose march shares are all none (`RLFW`,
/// what a `relief_edges` strip takes, issue #368), for a host that can upload
/// a model: the bytes of [`SHARE_MODEL`]. A console's image has none of it.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const SHARE_MODEL: trino_core::ModelId =
    trino_core::ModelId::from_path("runtime/selftest-parallax-share");

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn share_model() -> Vec<u8> {
    let (_, _, out) = axes();
    let vertices = corners(0).map(|(p, uv)| DynVertex {
        uv,
        ..DynVertex::new(p, out, Color::WHITE)
    });
    let mesh = DynamicMesh::new(&vertices, &[0, 1, 2, 0, 2, 3]).textured(COLOR);
    let mut blob = vec![0; mesh.tmdl_len().unwrap_or(0)];
    // (Four vertices always fit.)
    let _ = mesh.write_tmdl(&mut blob);
    blob.extend_from_slice(b"RLFW");
    blob.extend_from_slice(&4u32.to_le_bytes());
    blob.extend_from_slice(&[0; 4]);
    blob
}

/// The mark over the marched card, for a host that can upload a model: the
/// bytes of [`MARK_MODEL`].
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub const MARK_MODEL: trino_core::ModelId =
    trino_core::ModelId::from_path("runtime/selftest-parallax-mark");

/// The mark's share of the card's picture, each way.
const MARK: (f32, f32) = (0.1, 0.9);
const MARK_TINT: [u8; 3] = [255, 128, 128];

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn mark_model() -> Vec<u8> {
    let (right, up, out) = axes();
    let middle = Vec3::new(CARDS[0], 0.0, 0.0);
    let (lo, hi) = MARK;
    let uv = [(lo, hi), (lo, lo), (hi, lo), (hi, hi)].map(|(u, v)| Vec2::new(u, v));
    let vertices = uv.map(|uv| DynVertex {
        uv,
        ..DynVertex::new(
            middle + right * ((uv.x * 2.0 - 1.0) * HALF) + up * ((1.0 - uv.y * 2.0) * HALF),
            out,
            Color::WHITE,
        )
    });
    let mesh = DynamicMesh::new(&vertices, &[0, 1, 2, 0, 2, 3]).textured(COLOR);
    let mut blob = vec![0; mesh.tmdl_len().unwrap_or(0)];
    // (Four vertices always fit.)
    let _ = mesh.write_tmdl(&mut blob);
    // The card's coordinates, which here are the mark's own.
    blob.extend_from_slice(b"UV2 ");
    blob.extend_from_slice(&32u32.to_le_bytes());
    for v in uv.iter().flat_map(|uv| [uv.x, uv.y]) {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    blob
}

/// What the step draws on the marched card.
#[derive(Clone, Copy, PartialEq)]
enum Draws {
    Cards,
    /// The card from [`SHARE_MODEL`].
    Share,
    /// [`MARK_MODEL`] over the card.
    Mark,
}

/// One frame of the step, for a caller that reads it back itself.
pub fn parallax_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    frame(renderer, Draws::Cards)
}

/// [`parallax_frame`] with [`MARK_MODEL`] over the marched card
/// ([`check_mark`]).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn mark_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    frame(renderer, Draws::Mark)
}

/// [`parallax_frame`] with the marched card drawn from [`SHARE_MODEL`]: it
/// is read flat ([`check_share`]).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn share_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    frame(renderer, Draws::Share)
}

#[cfg_attr(
    any(target_os = "none", target_os = "horizon"),
    allow(unused_variables)
)]
fn frame(renderer: &mut dyn Renderer, draws: Draws) -> Result<(), &'static str> {
    if !renderer.caps().surface_maps {
        return Ok(());
    }
    for (k, id) in [COLOR, HEIGHT].into_iter().enumerate() {
        let mut rgba = [255; SIDE * SIDE * 4];
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % SIDE / CELL, i / SIDE / CELL);
            let (c, h) = cell(y * CELLS + x);
            *px = if k == 0 {
                [c[0], c[1], c[2], 255]
            } else {
                [h, h, h, 255]
            };
        }
        let image = TextureImage {
            width: SIDE as u32,
            height: SIDE as u32,
            rgba: &rgba,
        };
        if renderer.write_texture(id, &image, 1).is_err() {
            return Err("parallax: a texture was refused");
        }
    }
    renderer.begin_frame(Color::rgb(20, 24, 32));
    renderer.set_camera(&CAMERA);
    renderer.set_light(&SUN);
    let (_, _, out) = axes();
    for card in 0..CARDS.len() {
        let vertices = corners(card).map(|(p, uv)| DynVertex {
            uv,
            ..DynVertex::new(p, out, Color::WHITE)
        });
        let mesh = DynamicMesh::new(&vertices, &[0, 1, 2, 0, 2, 3]).textured(COLOR);
        let given = ModelParams {
            texture: Some(COLOR),
            ..ModelParams::DEFAULT
        };
        let params = surface_of(card).over(renderer, &given);
        if params.layers.is_none() {
            renderer.end_frame();
            return Err("parallax: no id where the caps have them");
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        if draws == Draws::Share && card == 0 {
            let lit = trino_core::Material::VertexLit;
            renderer.draw_model_matrix(SHARE_MODEL, &Mat34::IDENTITY, lit, &params);
            continue;
        }
        renderer.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    }
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    if draws == Draws::Mark {
        let mut under = surface_of(0);
        under.parallax = under.parallax.map(|p| Parallax {
            flags: Parallax::UNDER,
            ..p
        });
        let [r, g, b] = MARK_TINT;
        let flags = DrawFlags::DECAL
            .with(DrawFlags::BLEND)
            .with(DrawFlags::CLAMP);
        let given = ModelParams {
            texture: Some(COLOR),
            tint: Color::rgb(r, g, b),
            flags,
            ..ModelParams::DEFAULT
        };
        let params = under.over(renderer, &given);
        let lit = trino_core::Material::VertexLit;
        renderer.draw_model_matrix(MARK_MODEL, &Mat34::IDENTITY, lit, &params);
    }
    renderer.end_frame();
    Ok(())
}

/// The height the picture has at `uv`: the cell's.
fn height(uv: Vec2) -> f32 {
    let at = |t: f32| (((t - (t as i32 - (t < 0.0) as i32) as f32) * CELLS as f32) as usize).min(3);
    f32::from(cell(at(uv.y) * CELLS + at(uv.x)).1) / 255.0
}

/// How far inside its cell `uv` is, as a share of a cell.
fn inside(uv: Vec2) -> f32 {
    let part = |t: f32| {
        let t = t * CELLS as f32;
        let f = t - (t as i32 - (t < 0.0) as i32) as f32;
        f.min(1.0 - f)
    };
    part(uv.x).min(part(uv.y))
}

/// The pixels of a [`parallax_frame`] drawn at `size`, `read` giving one:
/// `Ok(None)` where it can't read or the target draws no parallax; else how
/// many probes a parallax moved to another cell.
pub fn check_parallax(
    caps: &Caps,
    size: (u32, u32),
    read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u32>, &'static str> {
    check(caps, size, Draws::Cards, read)
}

/// The pixels of a [`share_frame`]: the card with no march share shows its
/// flat cells; the count is of probes a whole march would have shown another
/// cell at.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_share(
    caps: &Caps,
    size: (u32, u32),
    read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u32>, &'static str> {
    check(caps, size, Draws::Share, read)
}

/// The pixels of a [`mark_frame`]: the mark shows the marched card's cells,
/// tinted; the count is of probes the march moved to another cell.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub fn check_mark(
    caps: &Caps,
    size: (u32, u32),
    read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u32>, &'static str> {
    check(caps, size, Draws::Mark, read)
}

fn check(
    caps: &Caps,
    size: (u32, u32),
    draws: Draws,
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u32>, &'static str> {
    if !caps.surface_maps {
        return Ok(None);
    }
    let screen = Vec2::new(size.0 as f32, size.1 as f32);
    let (right, up, out) = axes();
    let mut moved = 0;
    let cards = if draws == Draws::Cards {
        CARDS.len()
    } else {
        1
    };
    for (card, middle) in CARDS.into_iter().enumerate().take(cards) {
        let mut probed = 0;
        // Points of the card's face.
        for i in 0..12 * 12 {
            let at = |k: usize| (k as f32 + 0.5) / 12.0 * 0.8 + 0.1;
            let (u, v) = (at(i % 12), at(i / 12));
            let point = Vec3::new(middle, 0.0, 0.0)
                + right * ((u * 2.0 - 1.0) * HALF)
                + up * ((1.0 - v * 2.0) * HALF);
            let p = CAMERA
                .world_to_screen(point, screen)
                .ok_or("parallax: a point is not in the picture")?;
            // (The pixel's middle, on the card's plane.)
            let pixel = Vec2::new(p.x as u32 as f32 + 0.5, p.y as u32 as f32 + 0.5);
            let side = HALF * 2.0;
            let du = CAMERA.world_to_screen(point + right * (side / 100.0), screen);
            let dv = CAMERA.world_to_screen(point - up * (side / 100.0), screen);
            let (Some(du), Some(dv)) = (du, dv) else {
                return Err("parallax: a point is not in the picture");
            };
            let (a, b) = (du - p, dv - p);
            let off = pixel - Vec2::new(p.x, p.y);
            let det = a.x * b.y - a.y * b.x;
            let s = (off.x * b.y - off.y * b.x) / det / 100.0;
            let t = (off.y * a.x - off.x * a.y) / det / 100.0;
            let uv = Vec2::new(u + s, v + t);
            let world = point + right * (s * side) - up * (t * side);
            let to = CAMERA.eye - world;
            let dist = trino_core::math3d::sqrt(to.dot(to));
            let frame = set::Frame {
                t: right,
                b: up,
                n: out,
                per_m: Vec2::new(1.0 / side, 1.0 / side),
                ok: true,
            };
            let hit = set::march(
                &height,
                uv,
                &frame,
                to.normalized(),
                &parallax_of(card),
                1.0,
                dist,
                SurfaceSetting::Medium,
            );
            let shown = if draws == Draws::Share { uv } else { hit.uv };
            // Where the read is near a cell's edge, filtering decides; and
            // the mark is not over the card's rim.
            let rim = draws == Draws::Mark
                && (uv.x.min(uv.y) < MARK.0 + 0.02 || uv.x.max(uv.y) > MARK.1 - 0.02);
            if rim || inside(shown) < 0.2 {
                continue;
            }
            let cells = |t: Vec2| {
                let k = |v: f32| (v * CELLS as f32) as i32;
                (k(t.x), k(t.y))
            };
            let (x, y) = cells(shown);
            if !(0..CELLS as i32).contains(&x) || !(0..CELLS as i32).contains(&y) {
                continue;
            }
            let Some(got) = read(pixel.x as u32, pixel.y as u32) else {
                return Ok(None);
            };
            let mut want = cell(y as usize * CELLS + x as usize).0;
            if draws == Draws::Mark {
                for (c, t) in want.iter_mut().zip(MARK_TINT) {
                    *c = ((u16::from(*c) * u16::from(t) + 127) / 255) as u8;
                }
            }
            let [r, g, b] = want;
            let off = (got.r.abs_diff(r))
                .max(got.g.abs_diff(g))
                .max(got.b.abs_diff(b));
            if off > 3 {
                return Err(match card {
                    0 if draws == Draws::Share => {
                        "parallax: a mesh with no march share was marched"
                    }
                    0 if draws == Draws::Mark => {
                        "parallax: the mark over the march does not show the marched cells"
                    }
                    0 => "parallax: wrong cell where the ray meets the height",
                    _ => "parallax: wrong cell past the fade",
                });
            }
            probed += 1;
            if cells(uv) != cells(hit.uv) {
                moved += 1;
            }
        }
        if probed < 20 {
            return Err("parallax: too few probes inside a cell");
        }
    }
    if moved < 5 {
        return Err("parallax: nothing moved");
    }
    Ok(Some(moved))
}

/// The step: drawn three times (the first ones build the passes), then each
/// probe against `trino_core::surface_set`.
pub fn parallax(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    for _ in 0..3 {
        parallax_frame(renderer)?;
    }
    // After a warm-up, the march's pipelines are asked at the first sight of
    // a parallax, which draws it flat until they are in. (A browser builds
    // them between its tasks, so a step can't wait for them there: the web
    // self-test asks for no warm-up before this one.)
    while cfg!(not(target_arch = "wasm32")) && !renderer.precompile_status().is_done() {
        if renderer.precompile_status().elapsed_us > 300_000_000 {
            return Err("parallax: its warm-up is still running after 300 s");
        }
        parallax_frame(renderer)?;
    }
    parallax_frame(renderer)?;
    let size = (caps.screen_width.into(), caps.screen_height.into());
    Ok(check_parallax(&caps, size, |x, y| renderer.read_pixel(x, y))?.is_some())
}
