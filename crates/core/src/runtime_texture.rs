//! Textures the game makes while it runs (issue #222, ADR 0086): a painted
//! canvas, a picture that came from a file or the network, a minimap, a
//! heat map.
//!
//! A game names one like any sprite and writes its pixels:
//!
//! ```
//! use trino_core::{Renderer, SpriteId, TextureImage, TextureRefused};
//!
//! const CANVAS: SpriteId = SpriteId::from_path("runtime/canvas");
//!
//! fn draw(r: &mut dyn Renderer, rgba: &[u8], version: u64) -> Result<(), TextureRefused> {
//!     let image = TextureImage { width: 256, height: 128, rgba };
//!     r.write_texture(CANVAS, &image, version)?;
//!     // From here `CANVAS` goes wherever a `SpriteId` does: `draw_sprite`,
//!     // `ModelParams::texture`, `DynamicMesh::textured`, a detail layer.
//!     Ok(())
//! }
//! ```
//!
//! - **Call it every frame, before drawing.** The version says when the
//!   pixels changed: with the one the texture already holds nothing is read
//!   nor uploaded. So the game keeps no "is it up yet" of its own, and a
//!   renderer made anew (a lost device, a restart) is filled by the next call.
//! - **A frame shows one picture of each texture:** the last one written
//!   before [`Renderer::end_frame`](crate::Renderer::end_frame), also in the
//!   draws made before that write. A render target shows what was written
//!   before its [`end_target`](crate::Renderer::end_target).
//! - **Where:** [`Caps::max_runtime_textures`](crate::Caps::max_runtime_textures)
//!   above 0, the PC's native profile and the Web. Elsewhere every write is
//!   [`TextureRefused::Unsupported`], and a draw with the handle draws
//!   nothing: give those targets a baked sprite.

use crate::caps::Caps;

/// The pixels of a [`Renderer::write_texture`](crate::Renderer::write_texture).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TextureImage<'a> {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue, alpha, 8 bits each, encoded as sRGB with straight
    /// alpha, like a sprite's; rows from the top, `width · height · 4` bytes.
    pub rgba: &'a [u8],
}

impl TextureImage<'_> {
    /// Its pixels.
    pub const fn texels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// What a [`Renderer::write_texture`](crate::Renderer::write_texture) did.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TextureWrite {
    /// The pixels are on their way to the GPU: this frame draws them.
    Uploaded,
    /// The texture had this version, at this size: nothing was uploaded.
    Unchanged,
}

/// Why a [`Renderer::write_texture`](crate::Renderer::write_texture) wrote
/// nothing. The texture keeps the picture and the version it had.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TextureRefused {
    /// The target makes none ([`Caps::max_runtime_textures`] 0).
    Unsupported,
    /// A side is 0, or longer than the GPU takes.
    Size,
    /// `rgba` isn't `width · height · 4` bytes.
    Pixels,
    /// [`Caps::max_runtime_textures`] are held.
    Count,
    /// With this one, those held would pass [`Caps::max_runtime_texels`].
    Memory,
    /// The handle is a baked sprite's or a render target's.
    Taken,
    /// The GPU device is gone: a new renderer has to be made.
    DeviceLost,
}

/// Does `image` fit a target with `caps`, a GPU with sides up to `max_side`,
/// beside `held` textures of `texels` in all? `replaces` are the texels of
/// the texture it takes the place of (counted in `held` and `texels`).
pub fn admit(
    caps: &Caps,
    max_side: u32,
    image: &TextureImage,
    (held, texels): (u32, u64),
    replaces: Option<u64>,
) -> Result<(), TextureRefused> {
    if caps.max_runtime_textures == 0 {
        return Err(TextureRefused::Unsupported);
    }
    let side = 1..=max_side;
    if !side.contains(&image.width) || !side.contains(&image.height) {
        return Err(TextureRefused::Size);
    }
    // (Divided, not multiplied: four times the largest texels pass 64 bits.)
    let bytes = image.rgba.len() as u64;
    if !bytes.is_multiple_of(4) || bytes / 4 != image.texels() {
        return Err(TextureRefused::Pixels);
    }
    if replaces.is_none() && held >= u32::from(caps.max_runtime_textures) {
        return Err(TextureRefused::Count);
    }
    if texels - replaces.unwrap_or(0) + image.texels() > u64::from(caps.max_runtime_texels) {
        return Err(TextureRefused::Memory);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, rgba: &[u8]) -> TextureImage<'_> {
        TextureImage {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn a_write_is_refused_with_its_reason() {
        let small = Caps {
            max_runtime_textures: 2,
            max_runtime_texels: 40,
            ..Caps::PC
        };
        let px = [0u8; 4 * 36];
        let ask = |w, h, bytes: usize, held, replaces| {
            admit(&small, 32, &image(w, h, &px[..bytes]), held, replaces)
        };
        assert_eq!(ask(4, 4, 64, (0, 0), None), Ok(()));
        // The sides, before the pixels are looked at.
        for (w, h) in [(0, 4), (4, 0), (33, 1), (1, 33), (u32::MAX, u32::MAX)] {
            assert_eq!(ask(w, h, 0, (0, 0), None), Err(TextureRefused::Size));
        }
        for bytes in [0, 63, 65, 128] {
            assert_eq!(ask(4, 4, bytes, (0, 0), None), Err(TextureRefused::Pixels));
        }
        // The count, unless it takes a place that is held.
        assert_eq!(ask(1, 1, 4, (2, 2), None), Err(TextureRefused::Count));
        assert_eq!(ask(1, 1, 4, (2, 2), Some(1)), Ok(()));
        // The memory: up to the ceiling, the replaced one's given back.
        assert_eq!(ask(4, 4, 64, (1, 24), None), Ok(()));
        assert_eq!(ask(4, 4, 64, (1, 25), None), Err(TextureRefused::Memory));
        assert_eq!(ask(6, 6, 144, (2, 40), Some(36)), Ok(()));
        assert_eq!(
            ask(6, 6, 144, (2, 40), Some(35)),
            Err(TextureRefused::Memory)
        );
    }

    #[test]
    fn the_consoles_make_none() {
        let px = [0u8; 4];
        for caps in [Caps::N64, Caps::N64_EXPANDED, Caps::N3DS, Caps::N3DS_NEW] {
            assert_eq!((caps.max_runtime_textures, caps.max_runtime_texels), (0, 0));
            let got = admit(&caps, 4096, &image(1, 1, &px), (0, 0), None);
            assert_eq!(got, Err(TextureRefused::Unsupported));
        }
        for caps in [Caps::PC, Caps::WEB] {
            assert!(caps.max_runtime_textures > 0);
            assert!(caps.max_runtime_texels >= 1 << 20);
        }
    }

    /// `u32::MAX²·4` passes 64 bits: a size is refused before it is a product
    /// that wraps.
    #[test]
    fn a_huge_size_never_wraps_into_a_small_one() {
        let caps = Caps {
            max_runtime_texels: u32::MAX,
            ..Caps::PC
        };
        let huge = image(u32::MAX, u32::MAX, &[]);
        let got = admit(&caps, u32::MAX, &huge, (0, 0), None);
        assert_eq!(got, Err(TextureRefused::Pixels));
    }
}
