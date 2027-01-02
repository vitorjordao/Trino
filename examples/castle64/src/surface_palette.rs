//! The `surface palette` step (issue #367, ADR 0123): a row of squares per
//! palette, square `i` naming entry `i` at all its corners. Six and twelve
//! entries, the two counts whose arrays a GL driver would read as a cube map
//! without the padding layer. The host uploads the palette and the mesh (the
//! PC and the browsers; the consoles draw the mean colors their bake wrote).
//! The consoles' side is [`crate::palette_mean`].

use trino_core::palette::{ENTRY_USED, PaletteId, array_layers};
use trino_core::render3d::Camera3;
use trino_core::{
    Caps, Color, Mat34, Material, ModelId, ModelParams, Renderer, Shading, Vec2, Vec3,
};

/// The palettes the step draws: `(name, model, entries)`.
pub const PALETTES: [(&str, &str, usize); 2] = [
    ("surfaces/selftest-6", "models/selftest-palette-6", 6),
    ("surfaces/selftest-12", "models/selftest-palette-12", 12),
];
/// Texels on a side of a layer.
pub const SIDE: u32 = 4;
/// Flat normal, fully rough, half high.
const MAPS: [u8; 4] = [128, 128, 255, 128];
const CAMERA: Camera3 = Camera3 {
    eye: Vec3::new(0.0, 0.0, -4.0),
    target: Vec3::ZERO,
    fov_y: 0.8,
    ..Camera3::DEFAULT
};
/// A square's half side and the distance between two middles.
const HALF: f32 = 0.11;
const STEP: f32 = 0.24;

/// Entry `i`'s color: no two alike.
pub const fn color(i: usize) -> [u8; 3] {
    let v = i as u32;
    [
        (40 + v * 5 % 12 * 19) as u8,
        (30 + v * 7 % 12 * 20) as u8,
        (50 + v * 11 % 12 * 18) as u8,
    ]
}

fn middle(i: usize, n: usize) -> f32 {
    (i as f32 - (n - 1) as f32 * 0.5) * STEP
}

/// The palette's `TPAL`: `n` surfaces, no dirt, no variation.
pub fn table(n: usize) -> Vec<u8> {
    let layers = array_layers(n);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, n as u8, layers as u8, 0]);
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    out.extend_from_slice(&(SIDE as u16).to_le_bytes());
    for v in [2.0f32, 0.25, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for i in 0..n {
        out.extend_from_slice(&color(i));
        out.push(0);
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED, i as u8, 0, 0]);
    }
    for array in [0x5A10_0000u32, 0x5A20_0000] {
        for i in 0..layers {
            let of = (n * 100 + i.min(n - 1)) as u32;
            out.extend_from_slice(&(array + of).to_le_bytes());
        }
    }
    out
}

/// The texels of one layer of the color array, and of the maps array.
pub fn layer(n: usize, i: usize) -> [Vec<u8>; 2] {
    let [r, g, b] = color(i.min(n - 1));
    let solid = |c: [u8; 4]| c.repeat((SIDE * SIDE) as usize);
    [solid([r, g, b, 255]), solid(MAPS)]
}

/// The row of squares as a `TMDL` with UVs and `SURF`.
pub fn mesh(name: &str, n: usize) -> Vec<u8> {
    let corners = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)];
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&(n as u32 * 4).to_le_bytes());
    out.extend_from_slice(&(n as u32 * 6).to_le_bytes());
    for i in 0..n {
        for (x, y) in corners {
            for v in [middle(i, n) + x * HALF, y * HALF, 0.0] {
                out.extend_from_slice(&f32::to_le_bytes(v));
            }
        }
    }
    for _ in 0..n * 4 {
        for v in [0.0f32, 0.0, -1.0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.resize(out.len() + n * 16, 255);
    for i in 0..n as u16 {
        for k in [0, 1, 2, 0, 2, 3] {
            out.extend_from_slice(&(i * 4 + k).to_le_bytes());
        }
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&(n as u32 * 32).to_le_bytes());
    for _ in 0..n {
        for (x, y) in corners {
            for v in [0.5f32 + x * 0.5, 0.5 - y * 0.5] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&(8 + n as u32 * 16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&PaletteId::from_name(name).0.to_le_bytes());
    for i in 0..n as u8 {
        for _ in 0..4 {
            out.extend_from_slice(&[i, 0, 255, 0]);
        }
    }
    out
}

/// One frame of the step: the two rows, one above the other.
pub fn frame(renderer: &mut dyn Renderer) {
    renderer.begin_frame(Color::BLACK);
    renderer.set_camera(&CAMERA);
    let params = ModelParams {
        shading: Shading::Unlit,
        double_sided: true,
        ..ModelParams::DEFAULT
    };
    for (row, (_, model, _)) in PALETTES.into_iter().enumerate() {
        let up = 0.35 - row as f32 * 0.7;
        let at = Mat34::from_rotation_scale_translation(
            Vec3::ZERO,
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(0.0, up, 0.0),
        );
        let model = ModelId::from_path(model);
        renderer.draw_model_matrix(model, &at, Material::VertexLit, &params);
    }
    renderer.end_frame();
}

/// The middle of every square against its entry's color: how far the worst is,
/// or `Ok(None)` where nothing can be read or the target draws no palettes.
pub fn check(
    caps: &Caps,
    size: (u32, u32),
    mut read: impl FnMut(u32, u32) -> Option<Color>,
) -> Result<Option<u8>, &'static str> {
    if !caps.surface_maps {
        return Ok(None);
    }
    let screen = Vec2::new(size.0 as f32, size.1 as f32);
    let mut worst = 0;
    for (row, (_, _, n)) in PALETTES.into_iter().enumerate() {
        for i in 0..n {
            let at = Vec3::new(middle(i, n), 0.35 - row as f32 * 0.7, 0.0);
            let p = CAMERA
                .world_to_screen(at, screen)
                .ok_or("surface palette: a square is not in the picture")?;
            let Some(got) = read(p.x as u32, p.y as u32) else {
                return Ok(None);
            };
            let [r, g, b] = color(i);
            let off = got
                .r
                .abs_diff(r)
                .max(got.g.abs_diff(g))
                .max(got.b.abs_diff(b));
            worst = worst.max(off);
            if off > 2 {
                return Err("surface palette: a square has not its entry's color");
            }
        }
    }
    Ok(Some(worst))
}
