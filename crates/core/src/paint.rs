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
    let (dirt, occlusion) = (surf[1] as u32, surf[2] as u32);
    let wet = wet_factor(surf[3]);
    let mut out = color;
    for k in 0..3 {
        let dirt = 255 - mul(255 - DIRT[k], dirt);
        out[k] = mul(mul(mul(color[k] as u32, dirt), occlusion), wet) as u8;
    }
    out
}

/// What the wetness `wet` multiplies a color by, out of 255.
fn wet_factor(wet: u8) -> u32 {
    255 - ((255 - WET) * wet as u32 + 127) / 255
}

/// What the wet paint adds over a model's `own` multiplies its colors by, out
/// of 255 (255: nothing added).
pub fn wet_scale(own: u8, wet: u8) -> u8 {
    let (own, wet) = (wet_factor(own), wet_factor(wet));
    match wet < own {
        true => ((255 * wet + own / 2) / own) as u8,
        false => 255,
    }
}

/// What paint's wetness darkens on a palette model, whose palette draws the
/// entry, dirt and occlusion but no wet: `color` by what `wet` adds over the
/// `own` the model has.
pub fn wetted_color(color: [u8; 4], own: u8, wet: u8) -> [u8; 4] {
    let scale = wet_scale(own, wet) as u32;
    let mut out = color;
    for c in &mut out[..3] {
        *c = ((*c as u32 * scale + 127) / 255) as u8;
    }
    out
}

/// A vertex color where no palette shader draws the surfaces: what `surf`
/// adds over the model's `own` browns and darkens it. Over [`PLAIN_SURF`] it
/// is [`painted_color`]; a vertex nothing was painted on keeps its color.
pub fn added_color(color: [u8; 4], own: [u8; 4], surf: [u8; 4]) -> [u8; 4] {
    let dirt = surf[1].saturating_sub(own[1]);
    let occlusion = match surf[2] >= own[2] {
        true => 255,
        false => ((surf[2] as u32 * 255 + own[2] as u32 / 2) / own[2] as u32) as u8,
    };
    wetted_color(
        painted_color(color, [0, dirt, occlusion, 0]),
        own[3],
        surf[3],
    )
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

/// The id of the `TPNM` section that holds a palette model's own surfaces,
/// beside the painted ones under `model`. A console profile draws the model's
/// twin, which has no `SURF` and holds those in its colors already.
pub const fn own_section(model: ModelId) -> ModelId {
    ModelId(model.0 ^ 0x5355_5246)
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
    fn only_what_paint_adds_over_the_model_darkens_a_color() {
        let color = [200, 180, 160, 99];
        let own = [1, 100, 200, 60];
        // Saying what the model does adds nothing, nor does saying less.
        assert_eq!(added_color(color, own, own), color);
        assert_eq!(added_color(color, own, [2, 40, 255, 0]), color);
        assert_eq!(wet_scale(60, 60), 255);
        assert_eq!(wet_scale(60, 0), 255);
        assert_eq!(wetted_color(color, 200, 100), color);
        // Over a plain surface it is the whole paint.
        let surf = [0, 200, 90, 180];
        let (added, whole) = (
            added_color(color, PLAIN_SURF, surf),
            painted_color(color, surf),
        );
        assert!(
            (0..4).all(|k| added[k].abs_diff(whole[k]) <= 2),
            "{added:?}"
        );
        // The wet added over the model's own is the ratio of the two.
        assert_eq!(wet_scale(0, 255), WET as u8);
        let half = wetted_color([200; 4], 0, 255);
        assert_eq!(half, [110, 110, 110, 200]);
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
