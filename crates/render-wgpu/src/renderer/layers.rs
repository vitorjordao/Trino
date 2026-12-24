//! The surface layers' parameters on the GPU (Bongo-Kart #82, ADR 0047):
//! what `layers.wgsl` reads from group 1, binding 9. One small uniform
//! buffer per 3D texture bind group (the bind groups are cached by
//! `batch::TexKey`, which carries the slot of the layers), so a frame
//! uploads nothing for them.

use trino_core::SpriteId;
use trino_core::layers::{MAX_LAYERS, SurfaceLayers};

/// `LayerParams` in `layers.wgsl`: `head` and the slots' `a` and `b` rows.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct LayerUniform {
    /// No layers (0), weighed by the control (1) or by the control times the
    /// vertex colors (2), the control's UV scale, the relief's span
    /// in world units, untile (1) or not (0).
    head: [f32; 4],
    /// Per slot: UV scale, the turn's cosine and sine, the blend's code
    /// (0 = empty).
    a: [[f32; 4]; MAX_LAYERS],
    /// Per slot: the height blend's sharpness.
    b: [[f32; 4]; MAX_LAYERS],
}

impl LayerUniform {
    /// Bytes of the uniform (the bind group layout's minimum size).
    pub(super) const SIZE: u64 = core::mem::size_of::<LayerUniform>() as u64;

    /// No layers: the shader returns the base texel.
    pub(super) const NONE: LayerUniform = LayerUniform {
        head: [0.0; 4],
        a: [[0.0; 4]; MAX_LAYERS],
        b: [[0.0; 4]; MAX_LAYERS],
    };

    /// The uniform of `layers`; a slot whose sprite isn't `loaded` is
    /// empty (its white view would read as a layer of white).
    pub(super) fn of(layers: &SurfaceLayers, loaded: impl Fn(SpriteId) -> bool) -> LayerUniform {
        let mut u = LayerUniform {
            head: [
                if layers.vertex_weights { 2.0 } else { 1.0 },
                layers.mask_scale(),
                layers.relief(),
                // (No control: its white view would untile everywhere.)
                if layers.untile && layers.has_mask() {
                    1.0
                } else {
                    0.0
                },
            ],
            ..LayerUniform::NONE
        };
        for (i, slot) in layers.layers.iter().enumerate() {
            if let Some(l) = slot.filter(|l| loaded(l.sprite)) {
                let (c, s) = l.rotation();
                u.a[i] = [l.scale(), c, s, l.blend.code() as f32];
                u.b[i] = [l.blend.sharpness(), 0.0, 0.0, 0.0];
            }
        }
        u
    }

    /// A uniform buffer holding it.
    pub(super) fn buffer(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Buffer {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-layers"),
            size: Self::SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytemuck::bytes_of(self));
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::layers::{LayerBlend, SurfaceLayer};

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        // head + three `a` rows + three `b` rows, 16 bytes each (WGSL's
        // uniform arrays of vec4 have a 16-byte stride).
        assert_eq!(LayerUniform::SIZE, 7 * 16);
        let l = SurfaceLayers::new(SpriteId(1), 8.0)
            .with(
                1,
                SurfaceLayer::new(SpriteId(2), 3.0, LayerBlend::Height { sharpness: 255 })
                    .turned(0.25),
            )
            .with(2, SurfaceLayer::new(SpriteId(3), 0.5, LayerBlend::Multiply))
            .with_relief(20)
            .untiled();
        let u = LayerUniform::of(&l, |s| s.0 != 3);
        assert_eq!(u.head, [1.0, 0.125, 0.02, 1.0]);
        assert_eq!(u.a[0], [0.0; 4], "an empty slot");
        assert_eq!(u.a[1][0], 3.0);
        assert!(u.a[1][1].abs() < 1e-3 && (u.a[1][2] - 1.0).abs() < 1e-3);
        assert_eq!(u.a[1][3], 1.0);
        assert_eq!(u.b[1][0], 1.0);
        assert_eq!(
            u.a[2], [0.0; 4],
            "a slot whose sprite isn't loaded is empty"
        );
        assert_eq!(LayerUniform::NONE.head[0], 0.0);
        // Weighed by the vertices too; without a control nothing untiles.
        let on = LayerUniform::of(&l.vertex_weighted(), |_| true);
        assert_eq!(on.head, [2.0, 0.125, 0.02, 1.0]);
        let painted = LayerUniform::of(&SurfaceLayers::painted().untiled(), |_| true);
        assert_eq!(painted.head, [2.0, 1.0, 0.0, 0.0]);
    }
}
