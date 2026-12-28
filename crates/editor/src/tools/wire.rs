//! The wireframe view: every model's edges over the grid, seen through one
//! another. The renderer draws filled triangles only, so the view draws
//! these itself, into the renderer's picture once it is done.
//!
//! A model's edges go up to the GPU once ([`Wire::draw`]), each edge once
//! however many triangles share it, and its copies in one instanced draw.
//! The models are at rest, as [`super::targets`] sees them.

use std::collections::{HashMap, HashSet};

use trino_core::render3d::Mesh;
use trino_core::{Camera3, Mat34, ModelId, Vec3};

use crate::project::Project;

const SHADER: &str = r#"
struct Out { @builtin(position) at: vec4<f32> };

@vertex
fn vs(
    @location(0) p: vec3<f32>,
    // The model's matrix, then the camera's, then the projection's scale.
    @location(1) x: vec4<f32>,
    @location(2) y: vec4<f32>,
    @location(3) z: vec4<f32>,
    @location(4) near: f32,
) -> Out {
    let v = vec4<f32>(p, 1.0);
    let depth = dot(z, v);
    var out: Out;
    out.at = vec4<f32>(dot(x, v), dot(y, v), depth - near, depth);
    return out;
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(0.74, 0.78, 0.87, 0.62);
}
"#;

/// The renderer's picture ([`PcRenderer::offscreen_view`]).
///
/// [`PcRenderer::offscreen_view`]: trino_platform_pc::PcRenderer::offscreen_view
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Floats per copy: three rows and the near plane.
const COPY: usize = 13;

struct Edges {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

/// The wireframe's pipeline and the edges it has uploaded.
pub struct Wire {
    pipeline: wgpu::RenderPipeline,
    generation: u64,
    models: HashMap<u32, Option<Edges>>,
}

/// The edges of a mesh, each once: vertices apart only in color or normal
/// are one point.
pub fn edges(mesh: &Mesh) -> (Vec<Vec3>, Vec<[u32; 2]>) {
    let mut at = HashMap::new();
    let mut points = Vec::new();
    let mut index = Vec::with_capacity(mesh.vertex_count);
    for i in 0..mesh.vertex_count {
        let p = mesh.position(i);
        let bits = [p.x, p.y, p.z].map(|v| (v + 0.0).to_bits());
        index.push(*at.entry(bits).or_insert_with(|| {
            points.push(p);
            points.len() as u32 - 1
        }));
    }
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for t in 0..mesh.index_count / 3 {
        let tri = [0, 1, 2].map(|c| index[usize::from(mesh.index(t * 3 + c))]);
        for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
            let edge = [a.min(b), a.max(b)];
            if a != b && seen.insert(edge) {
                lines.push(edge);
            }
        }
    }
    (points, lines)
}

fn bytes<const N: usize>(values: impl Iterator<Item = [u8; N]>) -> Vec<u8> {
    values.flatten().collect()
}

fn buffer(device: &wgpu::Device, usage: wgpu::BufferUsages, data: &[u8]) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("trino-editor-wire"),
        size: data.len() as u64,
        usage,
        mapped_at_creation: true,
    });
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .copy_from_slice(data);
    buffer.unmap();
    buffer
}

/// One copy's floats: `world` through `camera` onto a picture `size`.
fn copy(camera: &Camera3, size: (u32, u32), world: &Mat34) -> [f32; COPY] {
    // As the renderer projects (`gizmo::Proj`).
    let half = camera.fov_y * 0.5;
    let tall = trino_core::math3d::cos(half) / trino_core::math3d::sin(half);
    let wide = tall * size.1 as f32 / size.0 as f32;
    let m = camera.view().mul(world).m;
    let mut out = [0.0; COPY];
    for i in 0..4 {
        out[i] = m[0][i] * wide;
        out[4 + i] = m[1][i] * tall;
        out[8 + i] = m[2][i];
    }
    out[12] = camera.near_plane();
    out
}

impl Wire {
    pub fn new(device: &wgpu::Device) -> Wire {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-editor-wire"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-editor-wire"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("trino-editor-wire"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[
                    wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    },
                    wgpu::VertexBufferLayout {
                        array_stride: COPY as u64 * 4,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            1 => Float32x4,
                            2 => Float32x4,
                            3 => Float32x4,
                            4 => Float32,
                        ],
                    },
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Wire {
            pipeline,
            generation: 0,
            models: HashMap::new(),
        }
    }

    /// Draw the edges of `models`, each a model where it is, over `picture`.
    /// Returns how many lines.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &Project,
        (picture, size): (&wgpu::TextureView, (u32, u32)),
        camera: &Camera3,
        models: impl Iterator<Item = (ModelId, Mat34)>,
    ) -> usize {
        if self.generation != project.generation {
            self.generation = project.generation;
            self.models.clear();
        }
        let mut copies: HashMap<u32, Vec<[f32; COPY]>> = HashMap::new();
        for (id, world) in models {
            let copy = copy(camera, size, &world);
            copies.entry(id.0).or_default().push(copy);
        }
        // One buffer for them all, a run per model.
        let (mut data, mut runs) = (Vec::new(), Vec::new());
        for (id, copies) in &copies {
            let of = self.models.entry(*id).or_insert_with(|| {
                let model = project.model_by_id(ModelId(*id))?;
                let mesh = Mesh::from_tmdl(&model.tmdl).ok()?;
                let (points, lines) = edges(&mesh);
                if lines.is_empty() {
                    return None;
                }
                let points = points.iter().flat_map(|p| [p.x, p.y, p.z]);
                let points = bytes(points.map(f32::to_le_bytes));
                let count = lines.len() as u32 * 2;
                let lines = bytes(lines.into_iter().flatten().map(u32::to_le_bytes));
                Some(Edges {
                    vertices: buffer(device, wgpu::BufferUsages::VERTEX, &points),
                    indices: buffer(device, wgpu::BufferUsages::INDEX, &lines),
                    count,
                })
            });
            if of.is_some() {
                let first = data.len() / (COPY * 4);
                data.extend(bytes(copies.iter().flatten().map(|f| f.to_le_bytes())));
                runs.push((*id, first as u32..(first + copies.len()) as u32));
            }
        }
        if data.is_empty() {
            return 0;
        }
        let copies = buffer(device, wgpu::BufferUsages::VERTEX, &data);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("trino-editor-wire"),
        });
        let mut drawn = 0;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-editor-wire"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: picture,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(1, copies.slice(..));
            for (id, run) in runs {
                let Some(Some(e)) = self.models.get(&id) else {
                    continue;
                };
                pass.set_vertex_buffer(0, e.vertices.slice(..));
                pass.set_index_buffer(e.indices.slice(..), wgpu::IndexFormat::Uint32);
                drawn += e.count as usize / 2 * run.len();
                pass.draw_indexed(0..e.count, 0, run);
            }
        }
        queue.submit([encoder.finish()]);
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gizmo::Proj;
    use eframe::egui::{Pos2, Rect, Vec2};

    /// A box of 24 vertices and 12 triangles has 8 points and 18 edges, the
    /// diagonal of each side included.
    #[test]
    fn an_edge_two_triangles_share_is_drawn_once() {
        let tmdl = trino_asset_pipeline::Primitive::default();
        let tmdl = tmdl.build().encode().unwrap();
        let mesh = Mesh::from_tmdl(&tmdl).unwrap();
        assert!(mesh.vertex_count >= 24 && mesh.index_count == 36);
        let (points, lines) = edges(&mesh);
        assert_eq!((points.len(), lines.len()), (8, 18));
    }

    /// The lines go where the overlays (and the renderer) put a point.
    #[test]
    fn a_copy_projects_as_the_overlays_do() {
        let camera = Camera3 {
            eye: Vec3::new(3.0, 4.0, -9.0),
            target: Vec3::new(0.5, 0.0, 0.0),
            fov_y: 0.9,
            ..Camera3::DEFAULT
        };
        let size = (640, 360);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 360.0));
        let proj = Proj::new(&camera, size, rect);
        let world =
            Mat34::from_rotation_scale_translation(Vec3::ZERO, Vec3::ONE, Vec3::new(1.0, 2.0, 3.0));
        let c = copy(&camera, size, &world);
        let p = Vec3::new(-0.5, 0.25, 0.75);
        let v = [p.x, p.y, p.z, 1.0];
        let row = |r: usize| (0..4).map(|i| c[r * 4 + i] * v[i]).sum::<f32>();
        let (x, y, w) = (row(0), row(1), row(2));
        let px = Pos2::new((x / w + 1.0) * 320.0, (1.0 - y / w) * 180.0);
        let want = proj.project(world.transform_point(p)).unwrap();
        assert!((px - want).length() < 0.01, "{px:?} {want:?}");
    }
}
