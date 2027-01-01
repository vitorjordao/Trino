//! The `surface maps` step (issue #365, ADR 0121): one frame of three cards
//! with a normal map and an occlusion / roughness / metalness map, two in
//! linear light (the second one's picture is mirrored) and one on the base
//! tier. Each of a picture's sixteen cells has one texel, so no filter
//! matters, and the core works out what each shows. The PC and the browsers
//! draw it and keep it as a golden (`surface_maps.png`); the consoles draw no
//! maps and compile none of it.

use trino_core::lit::{self, Ambient, LinearLight, LinearScene, LinearSurface};
use trino_core::render3d::{Camera3, Light};
use trino_core::surface_set as set;
use trino_core::{
    Caps, Color, DynVertex, DynamicMesh, LocalLight, Mat34, ModelParams, Renderer, SpriteId,
    Surface, SurfaceMaps, TextureImage, Vec2, Vec3, post,
};

const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -4.0),
    target: Vec3::ZERO,
    fov_y: 0.8,
    ..Camera3::DEFAULT
};
const SUN: Light = Light {
    dir: Vec3::new(0.48, -0.36, 0.8),
    color: Color::rgb(255, 236, 200),
    ambient: 0.4,
    ambient_color: Color::rgb(190, 210, 255),
    ..trino_core::DEFAULT_LIGHT
};
const LINEAR: LinearLight = LinearLight {
    sun: Vec3::new(0.8, 0.7, 0.55),
    ambient: Ambient::Trilight {
        sky: Vec3::new(0.30, 0.38, 0.55),
        equator: Vec3::new(0.25, 0.22, 0.20),
        ground: Vec3::new(0.12, 0.10, 0.06),
    },
    ..LinearLight::DEFAULT
};
const LAMP: LocalLight =
    LocalLight::point(Vec3::new(-0.6, 0.9, -1.2), Color::rgb(255, 150, 70), 4.0);

/// Each card's middle; its half side.
const CARDS: [f32; 3] = [-1.35, 0.0, 1.35];
const HALF: f32 = 0.6;
const TOWARD: Vec3 = Vec3::new(0.0, 0.0, -1.0);

const COLOR: SpriteId = SpriteId::from_path("runtime/selftest-surface");
const NORMAL: SpriteId = SpriteId::from_path("runtime/selftest-surface_n");
const ORM: SpriteId = SpriteId::from_path("runtime/selftest-surface_orm");
/// Cells on a side, and texels on a cell's.
const CELLS: usize = 4;
const CELL: usize = 8;
const SIDE: usize = CELLS * CELL;

/// What the three pictures hold in cell `i`.
const fn cell(i: usize) -> [[u8; 4]; 3] {
    let v = i as u32;
    [
        [
            (90 + v * 7 % 16 * 10) as u8,
            (80 + v * 11 % 16 * 9) as u8,
            (70 + v * 5 % 16 * 8) as u8,
            255,
        ],
        // Up to 27 degrees to each side.
        [
            (70 + v * 3 % 16 * 8) as u8,
            (74 + v * 13 % 16 * 7) as u8,
            255,
            255,
        ],
        [
            (60 + v * 9 % 16 * 13) as u8,
            (100 + v * 7 % 16 * 9) as u8,
            (v % 3 * 120) as u8,
            255,
        ],
    ]
}

fn surface_of(card: usize) -> Surface {
    let maps = SurfaceMaps::new(NORMAL, ORM);
    Surface::of(match card {
        // The second without the packed map: the draw's own gloss and metal.
        1 => SurfaceMaps::new(NORMAL, set::NO_MAP).scaled(0.5),
        // (A highlight is the lit pass's own matter on the base tier.)
        2 => SurfaceMaps { gloss: 0, ..maps },
        _ => maps,
    })
}

fn params_of(card: usize) -> ModelParams {
    ModelParams {
        texture: Some(COLOR),
        gloss: if card == 1 { 120 } else { 0 },
        metal: if card == 1 { 90 } else { 0 },
        ..ModelParams::DEFAULT
    }
}

/// A card's corners and their place in the picture: left below, left above,
/// right above, right below. The second one's is mirrored.
fn corners(card: usize) -> [(Vec3, Vec2); 4] {
    [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)].map(|(x, y)| {
        let u = if card == 1 { -x } else { x };
        (
            Vec3::new(CARDS[card] + x * HALF, y * HALF, 0.0),
            Vec2::new(0.5 + u * 0.5, 0.5 - y * 0.5),
        )
    })
}

/// One frame of the step, for a caller that reads it back itself.
pub fn surface_maps_frame(renderer: &mut dyn Renderer) -> Result<(), &'static str> {
    if !renderer.caps().surface_maps {
        let none = renderer.surface(&surface_of(0)).is_none();
        return none
            .then_some(())
            .ok_or("surface maps: an id without the caps");
    }
    for (k, id) in [COLOR, NORMAL, ORM].into_iter().enumerate() {
        let mut rgba = [0; SIDE * SIDE * 4];
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % SIDE / CELL, i / SIDE / CELL);
            *px = cell(y * CELLS + x)[k];
        }
        let image = TextureImage {
            width: SIDE as u32,
            height: SIDE as u32,
            rgba: &rgba,
        };
        if renderer.write_texture(id, &image, 1).is_err() {
            return Err("surface maps: a texture was refused");
        }
    }
    renderer.begin_frame(Color::rgb(20, 24, 32));
    renderer.set_camera(&CAMERA);
    renderer.set_light(&SUN);
    for card in 0..CARDS.len() {
        let linear = card < 2;
        renderer.set_linear_light(linear.then_some(&LINEAR));
        renderer.set_local_lights(if linear { &[LAMP] } else { &[] });
        let vertices = corners(card).map(|(p, uv)| DynVertex {
            uv,
            ..DynVertex::new(p, TOWARD, Color::WHITE)
        });
        let mesh = DynamicMesh::new(&vertices, &[0, 1, 2, 0, 2, 3]).textured(COLOR);
        let params = surface_of(card).over(renderer, &params_of(card));
        if params.layers.is_none() {
            renderer.end_frame();
            return Err("surface maps: no id where the caps have them");
        }
        renderer.draw_mesh(&mesh, &Mat34::IDENTITY, &params);
    }
    renderer.end_frame();
    renderer.set_linear_light(None);
    Ok(())
}

/// What the middle of cell `i` of a card shows, by the core alone.
fn expect(card: usize, i: usize, at: Vec3) -> Color {
    let (maps, params) = (surface_of(card).maps, params_of(card));
    let f = |c: u8| f32::from(c) / 255.0;
    let [color, normal, orm] = cell(i).map(|c| c.map(f));
    let c = corners(card);
    let frame = set::frame([c[0].0, c[1].0, c[2].0], [c[0].1, c[1].1, c[2].1], TOWARD);
    let slope = set::normal_gradient([normal[0], normal[1]], maps.normal_scale(), &frame);
    let nr = set::normal(TOWARD, &[slope]);
    let packed = (maps.orm != set::NO_MAP).then_some([orm[0], orm[1], orm[2]]);
    let s = set::shaded(&maps, packed, params.gloss, params.metal);
    let to_sun = SUN.dir.normalized() * -1.0;
    if card == 2 {
        // The vertices' light, then what the pixel's own slope, occlusion and
        // metal make of it.
        let sun = (1.0 - SUN.ambient) * TOWARD.dot(to_sun).max(0.0);
        let gain = set::base_gain(TOWARD, nr, to_sun, SUN.ambient, s.occlusion, 1.0 - s.metal);
        let c: [f32; 3] = core::array::from_fn(|k| {
            let all = [
                SUN.ambient_color.r,
                SUN.ambient_color.g,
                SUN.ambient_color.b,
            ][k];
            let one = [SUN.color.r, SUN.color.g, SUN.color.b][k];
            color[k] * (f(all) * SUN.ambient + f(one) * sun) * gain
        });
        let b = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        return Color::rgb(b(c[0]), b(c[1]), b(c[2]));
    }
    let d = [color[0], color[1], color[2]].map(post::decode);
    let surface = LinearSurface {
        pos: at,
        normal: nr,
        albedo: Vec3::new(d[0], d[1], d[2]),
        emissive: Vec3::ZERO,
        gloss: s.gloss,
        metal: s.metal,
    };
    let shade = |linear: &LinearLight| {
        let scene = LinearScene {
            linear,
            sun_dir: SUN.dir,
            locals: &[LAMP],
            wetness: 0.0,
            eye: CAMERA.eye,
        };
        lit::shade_linear(&surface, &scene, 1.0)
    };
    // Occlusion takes from the light of everywhere alone.
    let direct = shade(&LinearLight {
        ambient: Ambient::Flat(Vec3::ZERO),
        ..LINEAR
    });
    lit::display(direct + (shade(&LINEAR) - direct) * s.occlusion)
}

/// The pixels of a [`surface_maps_frame`] drawn at `size`, `read` giving one:
/// how far the worst is from the core, or `Ok(None)` where it can't read or
/// the target draws no maps.
pub fn check_surface_maps(
    caps: &Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u8>, &'static str> {
    if !caps.surface_maps {
        return Ok(None);
    }
    let screen = Vec2::new(size.0 as f32, size.1 as f32);
    let mut worst = 0;
    for (card, middle) in CARDS.into_iter().enumerate() {
        for i in 0..CELLS * CELLS {
            let part = |k: usize| (k as f32 + 0.5) / CELLS as f32 * 2.0 - 1.0;
            let (x, y) = (part(i % CELLS), part(i / CELLS));
            let x = if card == 1 { -x } else { x };
            let at = Vec3::new(middle + x * HALF, -y * HALF, 0.0);
            let p = CAMERA
                .world_to_screen(at, screen)
                .ok_or("surface maps: a cell is not in the picture")?;
            let Some(got) = read(p.x as u32, p.y as u32) else {
                return Ok(None);
            };
            let want = expect(card, i, at);
            let off = got
                .r
                .abs_diff(want.r)
                .max(got.g.abs_diff(want.g))
                .max(got.b.abs_diff(want.b));
            worst = worst.max(off);
            if off > 3 {
                return Err(match card {
                    0 => "surface maps: wrong color (in linear light)",
                    1 => "surface maps: wrong color (the mirrored picture)",
                    _ => "surface maps: wrong color (on the base tier)",
                });
            }
        }
    }
    Ok(Some(worst))
}

/// The step: drawn three times (the first ones build the passes), then each
/// cell against `trino_core::surface_set`.
pub fn surface_maps(renderer: &mut dyn Renderer) -> Result<bool, &'static str> {
    let caps = *renderer.caps();
    for _ in 0..3 {
        surface_maps_frame(renderer)?;
    }
    let size = (caps.screen_width.into(), caps.screen_height.into());
    Ok(check_surface_maps(&caps, size, |x, y| renderer.read_pixel(x, y))?.is_some())
}
