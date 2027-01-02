//! A palette of plain surfaces and a triangle that names them, for the palette
//! tests (issue #367) and the kept plants'.

#![allow(dead_code)]

use trino_core::palette::{ENTRY_USED, PaletteId, array_layers};
use trino_platform_pc::{PaletteArray, PcRenderer};

pub const SIDE: u32 = 4;
pub const PALETTE: &str = "surfaces/test";
pub const BLEND: f32 = 0.25;

/// The colors of the three surfaces; the second takes tint slot 1.
pub const COLORS: [[u8; 3]; 3] = [[220, 60, 40], [200, 200, 200], [30, 90, 210]];

pub fn id() -> PaletteId {
    PaletteId::from_name(PALETTE)
}

/// A `TPAL` of the three surfaces, `side` texels a layer: no dirt, no
/// variation.
pub fn table(side: u32) -> Vec<u8> {
    table_of(&COLORS, side)
}

/// As [`table`], with a surface of each color.
pub fn table_of(colors: &[[u8; 3]], side: u32) -> Vec<u8> {
    let n = colors.len();
    let layers = array_layers(n);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, n as u8, layers as u8, 0]);
    out.extend_from_slice(&(side as u16).to_le_bytes());
    out.extend_from_slice(&(side as u16).to_le_bytes());
    for v in [2.0f32, BLEND, 1.0, 6.0, 0.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[255; 16]);
    for (i, c) in colors.iter().enumerate() {
        out.extend_from_slice(c);
        out.push(u8::from(i == 1));
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&[ENTRY_USED, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(n - 1) as u32).to_le_bytes());
        }
    }
    out
}

/// Flat normal, fully rough, half high.
pub const MAPS: [u8; 4] = [128, 128, 255, 128];

pub fn upload(r: &mut PcRenderer) {
    upload_of(r, &COLORS);
}

pub fn upload_of(r: &mut PcRenderer, surfaces: &[[u8; 3]]) {
    r.upload_palette(id(), &table_of(surfaces, SIDE))
        .expect("a whole table");
    let layers = array_layers(surfaces.len());
    let solid = |c: [u8; 4]| c.repeat((SIDE * SIDE) as usize);
    let colors: Vec<_> = (0..layers)
        .map(|i| {
            let [r, g, b] = surfaces[i.min(surfaces.len() - 1)];
            solid([r, g, b, 255])
        })
        .collect();
    let maps = vec![solid(MAPS); layers];
    for (which, data) in [(PaletteArray::Color, colors), (PaletteArray::Maps, maps)] {
        let levels: Vec<[&[u8]; 1]> = data.iter().map(|l| [l.as_slice()]).collect();
        let refs: Vec<&[&[u8]]> = levels.iter().map(|l| l.as_slice()).collect();
        assert!(r.upload_palette_layers(id(), which, None, &refs));
    }
}

/// A triangle facing the camera of [`camera`], its corners.
pub const CORNERS: [[f32; 3]; 3] = [[-1.1, -0.9, 0.0], [0.0, 1.0, 0.0], [1.2, -0.8, 0.0]];

/// A TMDL of the triangle with UVs and a `SURF` of `entries`, clean and
/// open.
pub fn mesh(entries: [u8; 3]) -> Vec<u8> {
    painted_mesh(entries, [0; 3], [255; 3])
}

/// [`mesh`] with each corner's `dirt` and `occlusion`.
pub fn painted_mesh(entries: [u8; 3], dirt: [u8; 3], occlusion: [u8; 3]) -> Vec<u8> {
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for v in CORNERS.as_flattened() {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, -1.0].repeat(3) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 12]);
    for i in [0u16, 1, 2] {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out.extend_from_slice(b"TXUV");
    out.extend_from_slice(&24u32.to_le_bytes());
    for v in [0.0f32, 1.0, 0.5, 0.0, 1.0, 1.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"SURF");
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id().0.to_le_bytes());
    for i in 0..3 {
        out.extend_from_slice(&[entries[i], dirt[i], occlusion[i], 0]);
    }
    out
}
