//! Painted masks (issue #372, ADR 0128): what a vertex's surface values do
//! to its color where no shader reads them, and the `TPNM` mask a PC or Web
//! draw takes in place of its model's own.
//!
//! A vertex's **surface values** are four bytes: palette entry, dirt,
//! occlusion (255 = none) and wet. A console gets them applied to its
//! model's vertex colors at the bake; the PC and the Web keep one mesh and a
//! mask per painted instance ([`MaskBlob`], [`crate::Renderer`]).

use crate::ModelId;

pub const TPNM_MAGIC: &[u8; 4] = b"TPNM";
pub const TPNM_VERSION: u16 = 1;
/// Magic, version, two zero bytes, model, vertices.
pub const TPNM_HEADER: usize = 16;

/// A vertex nothing was said about: entry 0, no dirt, no occlusion, dry.
pub const PLAIN_SURF: [u8; 4] = [0, 0, 255, 0];

/// What full dirt multiplies a color by, where no palette says.
const DIRT: [u32; 3] = [132, 112, 88];
/// What full wetness leaves of a color (the water line's 0.55).
const WET: u32 = 140;

/// A vertex color with its surface values applied: dirt browns, occlusion
/// and wetness darken. A plain surface gives the color back unchanged.
pub fn painted_color(color: [u8; 4], surf: [u8; 4]) -> [u8; 4] {
    let mul = |a: u32, b: u32| (a * b + 127) / 255;
    let (dirt, occlusion, wet) = (surf[1] as u32, surf[2] as u32, surf[3] as u32);
    let wet = 255 - mul(255 - WET, wet);
    let mut out = color;
    for k in 0..3 {
        let dirt = 255 - mul(255 - DIRT[k], dirt);
        out[k] = mul(mul(mul(color[k] as u32, dirt), occlusion), wet) as u8;
    }
    out
}

/// A painted instance's mask, borrowed from its blob: the model it is over
/// and one surface per vertex, in the order of that model's baked mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskBlob<'a> {
    pub model: ModelId,
    pub surf: &'a [[u8; 4]],
}

impl<'a> MaskBlob<'a> {
    /// `None` for bytes that are no `TPNM` of this version.
    pub fn parse(bytes: &'a [u8]) -> Option<MaskBlob<'a>> {
        let head = bytes.get(..TPNM_HEADER)?;
        let word =
            |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        if &head[..4] != TPNM_MAGIC || word(4) != TPNM_VERSION as u32 {
            return None;
        }
        let (surf, rest) = bytes[TPNM_HEADER..].as_chunks::<4>();
        (rest.is_empty() && surf.len() as u64 == word(12) as u64).then_some(MaskBlob {
            model: ModelId(word(8)),
            surf,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_surface_keeps_the_color_and_each_value_darkens_it() {
        let color = [200, 180, 160, 99];
        assert_eq!(painted_color(color, PLAIN_SURF), color);
        for surf in [[0, 255, 255, 0], [0, 0, 100, 0], [0, 0, 255, 255]] {
            let c = painted_color(color, surf);
            assert!((0..3).all(|k| c[k] < color[k]), "{surf:?} {c:?}");
            assert_eq!(c[3], 99);
        }
        // Dirt browns: blue goes first.
        let dirty = painted_color([200; 4], [0, 255, 255, 0]);
        assert!(dirty[0] > dirty[1] && dirty[1] > dirty[2], "{dirty:?}");
        assert_eq!(painted_color([255; 4], [0, 0, 0, 0]), [0, 0, 0, 255]);
    }

    #[test]
    fn a_mask_says_its_model_and_surfaces() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(TPNM_MAGIC);
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mask = MaskBlob::parse(&bytes).unwrap();
        assert_eq!(mask.model, ModelId(7));
        assert_eq!(mask.surf, [[1, 2, 3, 4], [5, 6, 7, 8]]);
        for n in 0..bytes.len() {
            assert_eq!(MaskBlob::parse(&bytes[..n]), None, "{n}");
        }
        bytes[4] = 2;
        assert_eq!(MaskBlob::parse(&bytes), None);
    }
}
