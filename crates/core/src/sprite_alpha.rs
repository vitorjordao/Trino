//! What a texture's alpha is for: a baked file says it (issue #309), the
//! renderer picks its pipelines by it.

/// What a sprite's alpha does to a model drawn with it
/// (`PcRenderer::upload_sprite_compressed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpriteAlpha {
    /// Every texel opaque.
    Opaque,
    /// A mask: every texel nearly transparent or nearly opaque (a fence,
    /// leaves, a grille), within [`SpriteAlpha::CUT_MARGIN`]. The GPU path
    /// cuts it at half alpha and writes depth, as an opaque draw.
    Cutout,
    /// Some texel half transparent (glass, smoke): the CPU path's blended
    /// triangles, back to front.
    Blend,
}

impl SpriteAlpha {
    /// How far from 0 or 255 a mask's alpha may be: a cut at half alpha
    /// misses the blend by at most this much (6%), what BC compression and
    /// a soft-edged brush leave on a binary mask.
    pub const CUT_MARGIN: u8 = 16;

    /// The class of an RGBA8 image's alpha.
    pub fn of_rgba(rgba: &[u8]) -> SpriteAlpha {
        Self::of_values(rgba.as_chunks::<4>().0.iter().map(|p| p[3]))
    }

    /// The class of a set of alpha values.
    pub fn of_values(values: impl IntoIterator<Item = u8>) -> SpriteAlpha {
        let mut class = SpriteAlpha::Opaque;
        for a in values {
            if a == 255 {
                continue;
            }
            if a > Self::CUT_MARGIN && a < 255 - Self::CUT_MARGIN {
                return SpriteAlpha::Blend;
            }
            class = SpriteAlpha::Cutout;
        }
        class
    }
}

impl From<bool> for SpriteAlpha {
    /// `true`: some texel blends (all a caller that only knows that can
    /// say).
    fn from(blends: bool) -> SpriteAlpha {
        if blends {
            SpriteAlpha::Blend
        } else {
            SpriteAlpha::Opaque
        }
    }
}
