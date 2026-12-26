//! The textures a game writes while it runs (`Renderer::write_texture`,
//! issue #222, ADR 0086): what the renderer remembers of each. The texture
//! itself is a sprite like any other (`PcRenderer::sprites`), so every path
//! that draws one draws these.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use trino_core::{SpriteId, TextureImage, TextureRefused, TextureWrite};

use super::{OFFSCREEN_FORMAT, PcRenderer, SpriteAlpha};

/// One texture held.
#[derive(Clone, Copy)]
struct Held {
    version: u64,
    size: (u32, u32),
    /// `destroy_texture` came: it goes when the frame has been drawn.
    doomed: bool,
    /// The GPU may not have had room for it: the next write makes it anew.
    doubted: bool,
}

#[derive(Default)]
pub(super) struct RuntimeTextures {
    held: HashMap<u32, Held>,
    /// Uploads since the last `end_frame`, and their bytes.
    uploads: u32,
    bytes: u64,
    /// The device was lost (told by wgpu on a device of our own).
    lost: Arc<AtomicBool>,
}

impl RuntimeTextures {
    /// The handle is something else's now (a baked sprite was loaded there).
    pub fn forget(&mut self, id: u32) {
        self.held.remove(&id);
    }

    pub fn holds(&self, id: u32) -> bool {
        self.held.contains_key(&id)
    }

    /// The frame's uploads and their bytes, counted from zero again.
    pub fn take_uploads(&mut self) -> (u32, u32) {
        let bytes = u32::try_from(std::mem::take(&mut self.bytes)).unwrap_or(u32::MAX);
        (std::mem::take(&mut self.uploads), bytes)
    }

    fn texels(&self) -> u64 {
        let of = |h: &Held| u64::from(h.size.0) * u64::from(h.size.1);
        self.held.values().map(of).sum()
    }
}

impl PcRenderer {
    /// The GPU refused something, maybe one of the textures the game wrote:
    /// each reads as not held (`texture_version`), and goes up again when it
    /// is next written.
    pub fn doubt_runtime_textures(&mut self) {
        self.runtime
            .held
            .values_mut()
            .for_each(|h| h.doubted = true);
    }

    pub(super) fn write_runtime_texture(
        &mut self,
        sprite: SpriteId,
        image: &TextureImage,
        version: u64,
    ) -> Result<TextureWrite, TextureRefused> {
        let id = sprite.0;
        let size = (image.width, image.height);
        if self.runtime.lost.load(Ordering::Relaxed) {
            return Err(TextureRefused::DeviceLost);
        }
        let now = self.runtime.held.get(&id).copied();
        if let Some(h) = now
            && (h.version, h.size, h.doubted) == (version, size, false)
        {
            self.runtime.held.insert(id, Held { doomed: false, ..h });
            return Ok(TextureWrite::Unchanged);
        }
        trino_core::runtime_texture::admit(
            &self.caps,
            self.device.limits().max_texture_dimension_2d,
            image,
            (self.runtime.held.len() as u32, self.runtime.texels()),
            now.map(|h| u64::from(h.size.0) * u64::from(h.size.1)),
        )?;
        if now.is_none() && self.sprites.contains_key(&id) {
            return Err(TextureRefused::Taken);
        }
        let alpha = SpriteAlpha::of_rgba(image.rgba);
        match self.sprites.get_mut(&id) {
            // The same texture, so what binds it stays.
            Some(e) if now.is_some_and(|h| h.size == size && !h.doubted) => {
                self.queue.write_texture(
                    e.view.texture().as_image_copy(),
                    image.rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(size.0 * 4),
                        rows_per_image: Some(size.1),
                    },
                    wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                );
                self.sprite_rev += 1;
                e.rev = self.sprite_rev;
                e.alpha = alpha != SpriteAlpha::Opaque;
                e.cutout = alpha == SpriteAlpha::Cutout;
            }
            _ => self.install_sprite(sprite, size, OFFSCREEN_FORMAT, &[image.rgba], alpha),
        }
        let held = Held {
            version,
            doubted: false,
            size,
            doomed: false,
        };
        self.runtime.held.insert(id, held);
        self.runtime.uploads += 1;
        self.runtime.bytes += image.rgba.len() as u64;
        Ok(TextureWrite::Uploaded)
    }

    pub(super) fn destroy_runtime_texture(&mut self, sprite: SpriteId) -> bool {
        match self.runtime.held.get_mut(&sprite.0) {
            Some(h) => !std::mem::replace(&mut h.doomed, true),
            None => false,
        }
    }

    pub(super) fn runtime_texture_version(&self, sprite: SpriteId) -> Option<u64> {
        let h = self.runtime.held.get(&sprite.0)?;
        (!h.doomed && !h.doubted && !self.runtime.lost.load(Ordering::Relaxed)).then_some(h.version)
    }

    /// Free what `destroy_texture` was asked for: before a frame, and once
    /// one has been drawn.
    pub(super) fn free_doomed_textures(&mut self) {
        let doomed = |(id, h): (&u32, &Held)| h.doomed.then_some(*id);
        let gone: Vec<u32> = self.runtime.held.iter().filter_map(doomed).collect();
        for id in gone {
            // (It forgets the handle too.)
            self.remove_sprite(SpriteId(id));
        }
    }

    pub(super) fn lost_flag(&self) -> Arc<AtomicBool> {
        self.runtime.lost.clone()
    }

    /// Note when wgpu says the device is gone. For a device made here: one
    /// that is shared has its owner's callback.
    pub(super) fn watch_device(&self) {
        let lost = self.runtime.lost.clone();
        self.device
            .set_device_lost_callback(move |_, _| lost.store(true, Ordering::Relaxed));
    }

    /// **Test hook:** lose the GPU device, as a driver reset does.
    pub fn lose_device(&self) {
        self.device.destroy();
        #[cfg(not(target_arch = "wasm32"))]
        let _ = self.device.poll(wgpu::PollType::Poll);
    }
}
