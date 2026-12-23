//! Free-form 2D triangles ([`trino_core::Renderer::draw_triangles_2d`]):
//! the vertex layout and the pipeline. They share the sprites' pass state
//! (alpha blending, submission order, no depth) and bind group, so a
//! triangle samples its texture exactly as a sprite does.

use trino_core::{Rect, Vec2, Vertex2d};

/// GPU vertex. Must match `shaders.wgsl` (`Tri2dIn`).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Tri2dVertex {
    /// Pixels, internal resolution.
    pub pos: [f32; 2],
    /// Normalized texture coordinates.
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

pub const TRI2D_STRIDE: u64 = core::mem::size_of::<Tri2dVertex>() as u64;

impl Tri2dVertex {
    /// `v` moved `shift` pixels right, its texel coordinates divided by the
    /// texture's size (`inv`; zero for an untextured triangle).
    pub fn new(v: &Vertex2d, shift: f32, inv: Vec2) -> Self {
        Tri2dVertex {
            pos: [v.pos.x + shift, v.pos.y],
            uv: [v.uv.x * inv.x, v.uv.y * inv.y],
            color: [v.color.r, v.color.g, v.color.b, v.color.a],
        }
    }
}

pub fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: u32,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
    super::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some("trino-tri2d-pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_tri2d"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: TRI2D_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_tri2d"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            // Both windings draw: no culling.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        },
    )
}

/// The area of `tri` inside `bounds`, in pixels (for the flash monitor).
pub fn area_within(tri: [Vec2; 3], bounds: Rect) -> f32 {
    // Cut by the four edges in turn (Sutherland-Hodgman): each cut adds at
    // most one corner to the three.
    let mut poly = [Vec2::ZERO; 8];
    poly[..3].copy_from_slice(&tri);
    let mut count = 3;
    let (lo, hi) = (bounds.pos, bounds.pos + bounds.size);
    for edge in 0..4 {
        // How far inside the edge a point is.
        let inside = |p: Vec2| match edge {
            0 => p.x - lo.x,
            1 => hi.x - p.x,
            2 => p.y - lo.y,
            _ => hi.y - p.y,
        };
        let from = poly;
        let mut kept = 0;
        for i in 0..count {
            let (a, b) = (from[i], from[(i + 1) % count]);
            let (da, db) = (inside(a), inside(b));
            if da >= 0.0 && kept < poly.len() {
                poly[kept] = a;
                kept += 1;
            }
            if (da >= 0.0) != (db >= 0.0) && kept < poly.len() {
                let t = da / (da - db);
                poly[kept] = Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
                kept += 1;
            }
        }
        count = kept;
    }
    let mut twice = 0.0;
    for i in 0..count {
        let (a, b) = (poly[i], poly[(i + 1) % count]);
        twice += a.x * b.y - b.x * a.y;
    }
    twice.abs() * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_triangle_is_measured_by_what_shows_of_it() {
        let screen = Rect::new(0.0, 0.0, 100.0, 100.0);
        let at = |x, y| Vec2::new(x, y);
        let half = [at(0.0, 0.0), at(100.0, 0.0), at(0.0, 100.0)];
        assert_eq!(area_within(half, screen), 5000.0);
        // Either winding.
        assert_eq!(area_within([half[0], half[2], half[1]], screen), 5000.0);
        // Far larger than the screen: the screen.
        let cover = [at(-50.0, -50.0), at(400.0, -50.0), at(-50.0, 400.0)];
        assert_eq!(area_within(cover, screen), 10_000.0);
        assert_eq!(area_within(half, Rect::new(0.0, 0.0, 10.0, 10.0)), 100.0);
        assert_eq!(area_within(half, Rect::new(200.0, 0.0, 10.0, 10.0)), 0.0);
        assert_eq!(area_within(half, Rect::new(0.0, 0.0, 0.0, 0.0)), 0.0);
    }
}
