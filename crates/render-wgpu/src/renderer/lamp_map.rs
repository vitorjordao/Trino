//! The maps of the lamps a game marks (`Renderer::set_light_shadows`,
//! ADR 0084): a depth array of six faces a lamp, the pass that draws the
//! casters into them, and what the linear tier's shaders read
//! (`lamp_visible` in `linear.wgsl`). The geometry is the core's
//! ([`trino_core::lamp_shadow::LampMap`]).
//!
//! A face is drawn again only when something it shows changed: it keeps
//! what it was drawn from, bit for bit, and compares.

use std::collections::HashMap;
use std::ops::Range;

use trino_core::lamp_shadow::{LampMap, MAX_FACES, MAX_SHADOWED_LIGHTS};
use trino_core::math3d::Mat34;
use trino_core::{ShadowSetting, Vec3};

use super::batch::TexKey;
use super::pipes;
use super::shadow_map::{CasterTris, CutShadowVert};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const LAYERS: usize = MAX_FACES * MAX_SHADOWED_LIGHTS;
/// From one face's uniform to the next: the largest offset alignment.
const STRIDE: u64 = 256;
const FACE_BYTES: u64 = 64;
/// `LampMaps` in the shader.
pub(super) const PARAMS_BYTES: u64 = (64 * MAX_SHADOWED_LIGHTS) as u64;

const WGSL: &str = "
struct Face { x: vec4<f32>, y: vec4<f32>, w: vec4<f32>, depth: vec4<f32> };
@group(0) @binding(0) var<uniform> F: Face;
@vertex
fn vs_lamp(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    let h = vec4<f32>(p, 1.0);
    let w = dot(F.w, h);
    return vec4<f32>(dot(F.x, h), dot(F.y, h), (w - F.depth.x) * F.depth.y, w);
}
";

/// The casters their textures cut (`shadow_map::LIGHT_CUT_WGSL`, seen from a
/// lamp).
pub(super) const CUT_WGSL: &str = concat!(
    include_str!("cut.wgsl"),
    "
struct Face { x: vec4<f32>, y: vec4<f32>, w: vec4<f32>, depth: vec4<f32> };
@group(0) @binding(0) var<uniform> F: Face;
@group(1) @binding(0) var t_sprite: texture_2d<f32>;
@group(1) @binding(1) var s_sprite: sampler;
struct CutOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) cutoff: f32,
};
@vertex
fn vs_lamp_cut(
    @location(0) p: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) cutoff: f32,
) -> CutOut {
    let h = vec4<f32>(p, 1.0);
    let w = dot(F.w, h);
    var out: CutOut;
    out.clip = vec4<f32>(dot(F.x, h), dot(F.y, h), (w - F.depth.x) * F.depth.y, w);
    out.uv = uv;
    out.cutoff = cutoff;
    return out;
}
@fragment
fn fs_lamp_cut(in: CutOut) {
    let a = textureSample(t_sprite, s_sprite, in.uv).a;
    if cut_out(a, u32(in.cutoff + 0.5), in.clip.xy) {
        discard;
    }
}
"
);

/// Texels per side of a face for the quality preset, within what the
/// device takes.
pub fn face_size(quality: Option<ShadowSetting>, max: u32) -> u32 {
    let size = match quality {
        Some(ShadowSetting::Low) => 256,
        Some(ShadowSetting::High) => 1024,
        _ => 512,
    };
    size.min(max)
}

/// Something that casts this frame, in reach of a lamp.
pub(super) struct Caster {
    /// Its bounding sphere, world.
    pub sphere: (Vec3, f32),
    /// Everything its triangles come from: the mesh and its revision, the
    /// matrix, the posed joints; and of what cuts holes in them, the textures
    /// and their revisions, the cutoffs and the scrolls.
    pub state: Vec<u32>,
    /// What `emit` knows it by.
    pub source: usize,
}

/// Layers to ask for so that wgpu's GL backend makes an array of `layers`.
/// It tells a texture's kind from its size: one layer is a plain texture and
/// a square one with a multiple of six is a cube, and an array view of either
/// reads 0 in the shader, a shadow over everything.
fn array_layers(layers: u32, gl: bool) -> u32 {
    let other_kind = layers == 1 || layers.is_multiple_of(6);
    layers + (gl && other_kind) as u32
}

/// A depth array of `layers` square faces (a frame without a map binds one
/// of a texel it never reads).
pub(super) fn array(device: &wgpu::Device, size: u32, layers: u32) -> wgpu::Texture {
    let gl = device.adapter_info().backend == wgpu::Backend::Gl;
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-lamp-maps"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: array_layers(layers, gl),
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

pub(super) fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// `LampMaps`: what the shaders read of `maps`.
pub(super) fn params(maps: &[LampMap]) -> [f32; PARAMS_BYTES as usize / 4] {
    let mut out = [0.0; PARAMS_BYTES as usize / 4];
    for (o, m) in out.chunks_mut(16).zip(maps) {
        let f = m.faces[0].forward;
        o.copy_from_slice(&[
            m.pos.x,
            m.pos.y,
            m.pos.z,
            m.near,
            m.far / (m.far - m.near),
            m.tan,
            m.strength,
            m.bias,
            m.size as f32,
            m.spacing,
            m.taps as f32,
            m.far,
            f.x,
            f.y,
            f.z,
            (m.count > 1) as u32 as f32,
        ]);
    }
    out
}

pub(super) struct LampPass {
    faces: wgpu::Buffer,
    group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    cut_pipeline: wgpu::RenderPipeline,
    verts: Verts,
    cut_verts: Verts,
    /// Texels per side and lamps the array has room for.
    room: (u32, usize),
    layers: Vec<wgpu::TextureView>,
    /// What each layer was last drawn from (`None`: never).
    drawn: [Option<Vec<u32>>; LAYERS],
}

impl LampPass {
    pub(super) fn bytes(&self) -> u64 {
        self.layers.first().map_or(0, super::memory::view_bytes)
    }

    /// The next maps are new ones, drawn whole.
    pub(super) fn release(&mut self) {
        self.room = (0, 0);
        self.layers.clear();
        self.drawn = Default::default();
    }
}

/// What [`LampPass::encode`] did.
#[derive(Default)]
pub(super) struct Drawn {
    pub faces: u32,
    pub uploaded: u32,
    /// The array is a new one.
    pub view: Option<wgpu::TextureView>,
}

/// A vertex buffer that grows.
struct Verts {
    buffer: wgpu::Buffer,
    capacity: u64,
}

impl Verts {
    fn new(device: &wgpu::Device, capacity: u64) -> Verts {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-lamp-casters"),
            size: capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Verts { buffer, capacity }
    }

    /// Hold `bytes`; how many were uploaded.
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> u32 {
        if bytes.len() as u64 > self.capacity {
            *self = Verts::new(device, (bytes.len() as u64).next_power_of_two());
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
        bytes.len() as u32
    }
}

/// One caster's vertices: its solid ones, and each texture's run of the cut
/// ones.
type Span = (Range<u32>, Vec<(TexKey, Range<u32>)>);

/// What one face draws, neighbors joined.
#[derive(Default)]
struct FaceRuns {
    solid: Vec<Range<u32>>,
    cut: Vec<(TexKey, Range<u32>)>,
}

impl FaceRuns {
    fn add(&mut self, (solid, cut): &Span) {
        match self.solid.last_mut() {
            Some(r) if r.end == solid.start => r.end = solid.end,
            _ if solid.is_empty() => {}
            _ => self.solid.push(solid.clone()),
        }
        for (t, run) in cut {
            match self.cut.last_mut() {
                Some((last, r)) if last == t && r.end == run.start => r.end = run.end,
                _ => self.cut.push((*t, run.clone())),
            }
        }
    }
}

impl LampPass {
    /// `tex3d`: the layout of a model texture's group.
    pub fn new(device: &wgpu::Device, tex3d: &wgpu::BindGroupLayout) -> LampPass {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-lamp-face-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(FACE_BYTES),
                },
                count: None,
            }],
        });
        let faces = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-lamp-faces"),
            size: STRIDE * LAYERS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-lamp-face-bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &faces,
                    offset: 0,
                    size: wgpu::BufferSize::new(FACE_BYTES),
                }),
            }],
        });
        let pipeline =
            |label, wgsl: &str, groups: &[Option<&wgpu::BindGroupLayout>], entries, verts| {
                let (vs, fs): (&str, Option<&str>) = entries;
                let shader = super::blend::module(device, label, wgsl.to_string());
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: groups,
                    immediate_size: 0,
                });
                pipes::render(
                    device,
                    wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&layout),
                        vertex: wgpu::VertexState {
                            module: &shader,
                            entry_point: Some(vs),
                            compilation_options: Default::default(),
                            buffers: &[verts],
                        },
                        fragment: fs.map(|fs| wgpu::FragmentState {
                            module: &shader,
                            entry_point: Some(fs),
                            compilation_options: Default::default(),
                            targets: &[],
                        }),
                        // Both sides, as the sun's map. No slope bias: the reader
                        // steps off its surface by what the filter needs.
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: FORMAT,
                            depth_write_enabled: Some(true),
                            depth_compare: Some(wgpu::CompareFunction::Less),
                            stencil: wgpu::StencilState::default(),
                            bias: wgpu::DepthBiasState::default(),
                        }),
                        multisample: wgpu::MultisampleState::default(),
                        multiview_mask: None,
                        cache: None,
                    },
                )
            };
        let solid = wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        };
        let cut = wgpu::VertexBufferLayout {
            array_stride: core::mem::size_of::<CutShadowVert>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32],
        };
        let cut_pipeline = pipeline(
            "trino-lamp-map-cut",
            CUT_WGSL,
            &[Some(&bgl), Some(tex3d)],
            ("vs_lamp_cut", Some("fs_lamp_cut")),
            cut,
        );
        let pipeline = pipeline(
            "trino-lamp-map",
            WGSL,
            &[Some(&bgl)],
            ("vs_lamp", None),
            solid,
        );
        LampPass {
            faces,
            group,
            pipeline,
            cut_pipeline,
            verts: Verts::new(device, 4096),
            cut_verts: Verts::new(device, 1024),
            room: (0, 0),
            layers: Vec::new(),
            drawn: Default::default(),
        }
    }

    /// Bring the maps up to date, before the scene's pass. `emit(source,
    /// out)` appends that caster's world triangles; it is called at most once a
    /// frame for each, and not at all while nothing changed. `textures`: the
    /// groups of the ones that cut holes in them.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        maps: &[LampMap],
        (casters, textures): (&[Caster], &HashMap<TexKey, wgpu::BindGroup>),
        emit: &mut dyn FnMut(usize, &mut CasterTris),
    ) -> Drawn {
        let mut done = Drawn::default();
        let Some(size) = maps.first().map(|m| m.size) else {
            return done;
        };
        if self.room.0 != size || self.room.1 < maps.len() {
            let texture = array(device, size, (maps.len() * MAX_FACES) as u32);
            self.layers = (0..maps.len() * MAX_FACES)
                .map(|i| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: i as u32,
                        array_layer_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            self.room = (size, maps.len());
            self.drawn = Default::default();
            done.view = Some(array_view(&texture));
        }
        let mut tris = CasterTris::default();
        let mut spans: Vec<Option<Span>> = vec![None; casters.len()];
        // Each stale layer and its casters' vertices.
        let mut stale: Vec<(usize, FaceRuns)> = Vec::new();
        for (l, map) in maps.iter().enumerate() {
            for face in 0..map.count {
                let layer = l * MAX_FACES + face;
                let seen = |c: &&Caster| map.sees(face, c.sphere.0, c.sphere.1);
                let matrix = map.matrix(face);
                let mut from: Vec<u32> = matrix.m.iter().flatten().map(|v| v.to_bits()).collect();
                from.extend([map.near.to_bits(), map.far.to_bits()]);
                for c in casters.iter().filter(seen) {
                    from.extend(&c.state);
                }
                if self.drawn[layer].as_ref() == Some(&from) {
                    continue;
                }
                self.drawn[layer] = Some(from);
                let mut runs = FaceRuns::default();
                for (i, c) in casters.iter().enumerate().filter(|(_, c)| seen(c)) {
                    runs.add(spans[i].get_or_insert_with(|| {
                        let start = tris.solid.len() as u32;
                        emit(c.source, &mut tris);
                        let solid = start..tris.solid.len() as u32;
                        (solid, std::mem::take(&mut tris.runs))
                    }));
                }
                queue.write_buffer(
                    &self.faces,
                    layer as u64 * STRIDE,
                    bytemuck::cast_slice(&face_uniform(map, &matrix)),
                );
                done.uploaded += FACE_BYTES as u32;
                stale.push((layer, runs));
            }
        }
        done.uploaded += (self.verts).write(device, queue, bytemuck::cast_slice(&tris.solid));
        done.uploaded += (self.cut_verts).write(device, queue, bytemuck::cast_slice(&tris.cut));
        for (layer, runs) in &stale {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-lamp-map-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.layers[*layer],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let face = [*layer as u32 * STRIDE as u32];
            if !runs.solid.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.group, &face);
                pass.set_vertex_buffer(0, self.verts.buffer.slice(..));
                for run in &runs.solid {
                    pass.draw(run.clone(), 0..1);
                }
            }
            if !runs.cut.is_empty() {
                pass.set_pipeline(&self.cut_pipeline);
                pass.set_bind_group(0, &self.group, &face);
                pass.set_vertex_buffer(0, self.cut_verts.buffer.slice(..));
                for (texture, run) in &runs.cut {
                    if let Some(group) = textures.get(texture) {
                        pass.set_bind_group(1, group, &[]);
                        pass.draw(run.clone(), 0..1);
                    }
                }
            }
        }
        done.faces = stale.len() as u32;
        done
    }
}

/// `Face`: clip space is `x, y, (w − near) · far / (far − near), w`.
fn face_uniform(map: &LampMap, matrix: &Mat34) -> [f32; FACE_BYTES as usize / 4] {
    let mut out = [0.0; FACE_BYTES as usize / 4];
    for (o, v) in out.iter_mut().zip(matrix.m.iter().flatten()) {
        *o = *v;
    }
    (out[12], out[13]) = (map.near, map.far / (map.far - map.near));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule `wgpu-hal`'s GL backend guesses a texture's kind by, for
    /// every count of lamps and the empty array.
    #[test]
    fn gl_never_takes_the_lamp_maps_for_a_cube() {
        for layers in (1..=MAX_SHADOWED_LIGHTS).map(|l| (l * MAX_FACES) as u32) {
            let gl = array_layers(layers, true);
            assert!(gl >= layers && gl > 1 && !gl.is_multiple_of(6), "{gl}");
            assert_eq!(array_layers(layers, false), layers);
        }
        assert_eq!(array_layers(2, true), 2);
        assert_eq!(array_layers(1, true), 2);
    }
}
