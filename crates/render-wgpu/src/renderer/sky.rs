//! The skies a frame's linear lights mirror by table (issue #299, ADR 0089):
//! what the game pushed ([`trino_core::Renderer::push_sky`]) and the texture
//! that holds them, one under the other. A plain 2D texture: WebGL2 takes a
//! square array of six layers for a cube.

use std::sync::atomic::{AtomicU32, Ordering};

use trino_core::lit::{SkyId, SkyTable};

/// Texels across: a table's heights.
pub(crate) const WIDTH: u32 = SkyTable::HEIGHTS as u32;
/// Texels down: the roughnesses of every table.
pub(crate) const HEIGHT: u32 = (SkyTable::ROUGHNESSES * SkyId::MAX) as u32;

/// Frames begun by every renderer of the process, so an id is one
/// renderer's too.
static FRAMES: AtomicU32 = AtomicU32::new(0);

/// The tables pushed.
#[derive(Default)]
pub(super) struct Skies {
    /// By slot: this frame's, then what earlier ones left.
    tables: Vec<SkyTable>,
    /// How many are this frame's.
    used: usize,
    /// Those the texture does not hold yet.
    stale: [bool; SkyId::MAX],
    frame: u32,
    warned: bool,
}

impl Skies {
    pub fn begin_frame(&mut self) {
        self.used = 0;
        self.frame = FRAMES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    }

    pub fn push(&mut self, table: &SkyTable) -> SkyId {
        let table = table.finite();
        let slot = match self.tables[..self.used].iter().position(|t| *t == table) {
            Some(slot) => slot,
            None if self.used == SkyId::MAX => {
                self.warn(&format!("more than {} in a frame", SkyId::MAX));
                return SkyId::NONE;
            }
            None => {
                let slot = self.used;
                self.used += 1;
                match self.tables.get_mut(slot) {
                    Some(held) if *held == table => {}
                    Some(held) => {
                        *held = table;
                        self.stale[slot] = true;
                    }
                    None => {
                        self.tables.push(table);
                        self.stale[slot] = true;
                    }
                }
                slot
            }
        };
        SkyId::new(slot, self.frame)
    }

    /// `id` when it is this frame's, else [`SkyId::NONE`].
    pub fn check(&mut self, id: SkyId) -> SkyId {
        if id.is_some() && !id.is_of(self.frame) {
            self.warn("an id of another frame (push it again after `begin_frame`)");
            return SkyId::NONE;
        }
        id
    }

    /// Said once a run.
    fn warn(&mut self, what: &str) {
        if !self.warned {
            self.warned = true;
            eprintln!(
                "[trino] sky tables: {what}. The light mirrors its reflection's three colors."
            );
        }
    }

    /// The texture is a new one: every table goes up again.
    pub fn forget_texture(&mut self) {
        self.stale = [true; SkyId::MAX];
    }

    /// Bring `texture` up to date with this frame's tables. Returns the bytes
    /// uploaded.
    pub fn upload(&mut self, queue: &wgpu::Queue, texture: &wgpu::Texture) -> u32 {
        let mut bytes = 0;
        for slot in 0..self.used {
            if !core::mem::take(&mut self.stale[slot]) {
                continue;
            }
            let texels = texels(&self.tables[slot]);
            let rows = SkyTable::ROUGHNESSES as u32;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: slot as u32 * rows,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 8),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: WIDTH,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
            bytes += texels.len() as u32 * 2;
        }
        bytes
    }
}

/// A table's cells in 16-bit floats, row after row.
fn texels(table: &SkyTable) -> Vec<u16> {
    let texel = |c: &trino_core::Vec3| [half(c.x), half(c.y), half(c.z), half(1.0)];
    table.cells.iter().flatten().flat_map(texel).collect()
}

/// A finite number of 0..65504 as a 16-bit float, to the nearest.
fn half(v: f32) -> u16 {
    if v < 1.0 / 16384.0 {
        // Subnormal: steps of 2^-24.
        return (v * 16_777_216.0).round() as u16;
    }
    // Rounded in the bits: a carry goes on into the exponent, as it should.
    ((v.to_bits() - (112 << 23) + (1 << 12)) >> 13) as u16
}

/// The texture of [`SkyId::MAX`] tables; `whole: false`: one texel, for the
/// frames without any.
pub(super) fn texture(device: &wgpu::Device, whole: bool) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-sky-tables"),
        size: wgpu::Extent3d {
            width: if whole { WIDTH } else { 1 },
            height: if whole { HEIGHT } else { 1 },
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Vec3;

    fn sky(v: f32) -> SkyTable {
        SkyTable {
            cells: [[Vec3::ONE * v; SkyTable::HEIGHTS]; SkyTable::ROUGHNESSES],
        }
    }

    #[test]
    fn halves_are_the_nearest() {
        let want = [
            (0.0, 0),
            (1.0, 0x3c00),
            (0.5, 0x3800),
            (32768.0, 0x7800),
            (1.0 / 16384.0, 0x0400),
            (0.9999999, 0x3c00),
            (1.0 / 16_777_216.0, 1),
        ];
        for (v, bits) in want {
            assert_eq!(half(v), bits, "{v}");
        }
        for i in 1..2000 {
            let v = i as f32 * 0.0137;
            let h = half(v);
            let (e, m) = ((h >> 10) as i32, (h & 1023) as f32);
            let back = (1.0 + m / 1024.0) * 2f32.powi(e - 15);
            assert!((back - v).abs() <= v / 2047.0, "{v}: {back}");
        }
    }

    /// Equal skies share a slot, a ninth gets none, an id dies with its
    /// frame, and only a slot whose content changed is sent again.
    #[test]
    fn a_frame_holds_eight_skies() {
        let mut s = Skies::default();
        s.begin_frame();
        let ids: Vec<_> = (0..8).map(|i| s.push(&sky(i as f32))).collect();
        assert_eq!(s.push(&sky(3.0)), ids[3]);
        assert_eq!(ids[7].slot(), Some(7));
        assert_eq!(s.push(&sky(9.0)), SkyId::NONE);
        assert_eq!(s.check(ids[2]), ids[2]);
        assert_eq!(s.stale, [true; 8]);
        s.stale = [false; 8];
        s.begin_frame();
        assert_eq!(s.check(ids[2]), SkyId::NONE);
        s.push(&sky(0.0));
        assert_eq!(s.stale, [false; 8]);
        s.push(&sky(5.0));
        assert_eq!(s.stale.map(|b| b as u8), [0, 1, 0, 0, 0, 0, 0, 0]);
        let mut other = Skies::default();
        other.begin_frame();
        let theirs = other.push(&sky(1.0));
        assert_eq!(s.check(theirs), SkyId::NONE);
    }
}
