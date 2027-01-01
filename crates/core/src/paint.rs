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
/// and one surface per vertex, in the order of that model's baked mesh; then
/// the same for each lighter mesh its levels of detail draw ([`meshes`]).
///
/// [`meshes`]: MaskBlob::meshes
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskBlob<'a> {
    pub model: ModelId,
    pub surf: &'a [[u8; 4]],
    /// The other meshes' sections: model, vertices, their surfaces.
    more: &'a [u8],
}

/// One mesh's part of a mask: the model and its vertices' surfaces.
pub type Section<'a> = (ModelId, &'a [[u8; 4]]);

/// One section after the first, and what follows it.
fn section(bytes: &[u8]) -> Option<(Section<'_>, &[u8])> {
    let (head, body) = bytes.split_first_chunk::<8>()?;
    let [a, b, c, d, e, f, g, h] = *head;
    let len = (u32::from_le_bytes([e, f, g, h]) as u64).checked_mul(4)?;
    let len = usize::try_from(len).ok()?;
    let (surf, rest) = body.get(..len)?.as_chunks::<4>();
    let model = ModelId(u32::from_le_bytes([a, b, c, d]));
    rest.is_empty().then_some(((model, surf), &body[len..]))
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
        let body = &bytes[TPNM_HEADER..];
        let len = usize::try_from((word(12) as u64).checked_mul(4)?).ok()?;
        let (surf, _) = body.get(..len)?.as_chunks::<4>();
        let more = &body[len..];
        let mut left = more;
        while !left.is_empty() {
            (_, left) = section(left)?;
        }
        Some(MaskBlob {
            model: ModelId(word(8)),
            surf,
            more,
        })
    }

    /// Every mesh the mask covers, the first one first.
    pub fn meshes(&self) -> impl Iterator<Item = Section<'a>> {
        let mut left = self.more;
        let more = core::iter::from_fn(move || {
            let (part, rest) = section(left)?;
            left = rest;
            Some(part)
        });
        core::iter::once((self.model, self.surf)).chain(more)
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
        // A second mesh, a level of detail's.
        let one = bytes.len();
        bytes.extend_from_slice(&9u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&[9, 9, 9, 9]);
        {
            let mask = MaskBlob::parse(&bytes).unwrap();
            let mut meshes = mask.meshes();
            assert_eq!(meshes.next(), Some((ModelId(7), mask.surf)));
            assert_eq!(meshes.next(), Some((ModelId(9), &[[9u8; 4]][..])));
            assert_eq!(meshes.next(), None);
        }
        for n in one + 1..bytes.len() {
            assert_eq!(MaskBlob::parse(&bytes[..n]), None, "{n}");
        }
        bytes[4] = 2;
        assert_eq!(MaskBlob::parse(&bytes), None);
    }
}
