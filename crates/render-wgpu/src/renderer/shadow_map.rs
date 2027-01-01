//! Shadow maps: the PC native (and Web) tier of [`trino_core::shadow`]
//! (ADR 0025). The core fits the light's box over the view
//! ([`trino_core::shadow::map_fit`]); this module owns the depth map, the
//! light pass that draws the casters' triangles into it and the
//! fullscreen composite that shadows every surface of the frame by it
//! (`shadow_map.wgsl`).
//!
//! Built on the first frame with a mapped caster (most renderers never
//! draw one: the console profiles, games without shadows), once more for a
//! multisampled scene. The composite's bind group holds the scene's depth
//! and is rebuilt after a resize ([`MapPass::invalidate`]) or a new map
//! size.

use trino_core::math3d::Mat34;
use trino_core::{Color, ShadowSetting};

use super::batch::TexKey;
use super::cascades::CascadeFrame;

pub(super) const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The binding of the map's comparison sampler (after the WebGL2 depth
/// sampler at [`super::NEAREST_DEPTH_BINDING`]'s 3).
const SAMPLER_BINDING: u32 = 4;

/// WebGL2 only: the map again as an unfilterable float texture, and the
/// nearest sampler that reads it, for the blocker search (#86). A
/// sampler-less read of a depth texture reads 0 there (wgpu's GL backend
/// leaves its filter mipmapped), and naga can't translate a `textureLoad`
/// of a `texture_depth_2d` to GLSL at all.
const MAP_FLOAT_BINDING: u32 = 5;
const MAP_NEAREST_BINDING: u32 = 6;

/// The blocker search's map read, as written in shadow_map.wgsl.
const MAP_READ: &str = "return textureLoad(t_shadow, q, 0);";

/// shadow_map.wgsl for WebGL2's map: the blocker search reads the float
/// binding through the nearest sampler (the `depth_as_float` pattern).
pub(super) fn map_read_as_float(source: &str) -> String {
    assert!(
        source.contains(MAP_READ),
        "shadow_map.wgsl's map read moved"
    );
    source
        .replace(
            MAP_READ,
            "return textureSampleLevel(t_shadow_f, s_shadow_f, (vec2<f32>(q) + vec2<f32>(0.5)) \
             / vec2<f32>(textureDimensions(t_shadow_f)), 0.0).r;",
        )
        .replace("textureDimensions(t_shadow)", "textureDimensions(t_shadow_f)")
        .replace(
            "var t_shadow: SHADOWMAP;",
            &format!(
                "var t_shadow: SHADOWMAP;\n@group(0) @binding({MAP_FLOAT_BINDING}) var t_shadow_f: \
                 texture_2d<f32>;\n@group(0) @binding({MAP_NEAREST_BINDING}) var s_shadow_f: sampler;"
            ),
        )
}

/// The map's texels per side: the game's, or the quality preset's (1024 on
/// Low, 2048 above), within what the device takes.
pub fn map_size(game: u16, quality: Option<ShadowSetting>, max: u32) -> u32 {
    let size = match (game, quality) {
        (0, Some(ShadowSetting::Low)) => 1024,
        (0, _) => 2048,
        (s, _) => s as u32,
    };
    size.min(max)
}

/// PCF taps per side for the quality preset: 2×2 on Low, 3×3 on Medium
/// (the default), 4×4 on High; every tap a bilinear compare of 2×2 texels.
pub fn taps(quality: Option<ShadowSetting>) -> u32 {
    match quality {
        Some(ShadowSetting::Low) => 2,
        Some(ShadowSetting::High) => 4,
        _ => 3,
    }
}

/// Everything the composite reads besides the textures; layout mirrored by
/// `MapParams` in shadow_map.wgsl.
#[derive(Clone, Copy, Debug)]
pub struct MapUniform {
    pub size: (u32, u32),
    /// Focal length in pixels and the near plane of the depth `1 - near/z`
    /// (the T&L's, as the AO's).
    pub focal: f32,
    pub near: f32,
    /// The light's fog (view depth): the shadows fade with it.
    pub fog: (f32, f32),
    /// The camera's view matrix (world to view).
    pub view: Mat34,
    pub fit: trino_core::shadow::ShadowMapFit,
    /// The direction the light travels, world.
    pub light: trino_core::Vec3,
    pub color: Color,
    pub softness: u8,
    pub distance: f32,
    pub map_size: u32,
    pub taps: u32,
    /// [`trino_core::ShadowSettings::soft_growth`] and
    /// [`fade_distance`](trino_core::ShadowSettings::fade_distance): 0 and
    /// 0 skip the blocker search (ADR 0025's composite, bit for bit).
    pub soft_growth: f32,
    pub fade_distance: f32,
    /// [`trino_core::ShadowSettings::normal_bias`]: the casters moved, so a
    /// receiver looks from where it is.
    pub normal_bias: f32,
    /// The maps the picture reads when there is more than one (ADR 0135);
    /// [`fit`](Self::fit) and [`map_size`](Self::map_size) are the first's.
    pub cascades: Option<CascadeFrame>,
}

impl MapUniform {
    /// How far along its normal a receiver looks, world units.
    pub(super) fn offset(&self) -> f32 {
        if self.normal_bias > 0.0 {
            0.0
        } else {
            self.fit.texel
        }
    }

    /// [`trino_core::lit::ShadowLookup::across`].
    pub(super) fn across(&self) -> f32 {
        if self.normal_bias > 0.0 {
            self.fit.across()
        } else {
            0.0
        }
    }

    pub(super) fn bytes(&self) -> [u8; 192] {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        // The view's rotation is orthonormal: its inverse is the
        // transpose, the translation turned back by it.
        let v = &self.view.m;
        let t = [v[0][3], v[1][3], v[2][3]];
        let inv = |i: usize| {
            let (a, b, c) = (v[0][i], v[1][i], v[2][i]);
            [a, b, c, -(a * t[0] + b * t[1] + c * t[2])]
        };
        let to_light = (-self.light).normalized();
        let m = &self.fit.matrix.m;
        let texel = self.fit.texel;
        let k = 1.0 / 255.0;
        let spacing = (1.0 + self.softness as f32 / 255.0 * 1.5) / self.map_size as f32;
        let mut f: Vec<f32> = vec![w, h, w * 0.5, h * 0.5];
        f.extend([self.focal, self.near, self.fog.0, self.fog.1]);
        for i in 0..3 {
            f.extend(inv(i));
        }
        for row in m {
            f.extend(row);
        }
        let c = self.color;
        f.extend([
            c.r as f32 * k,
            c.g as f32 * k,
            c.b as f32 * k,
            c.a as f32 * k,
        ]);
        f.extend([to_light.x, to_light.y, to_light.z, self.across()]);
        // A texel along the normal, and the depth of one more in the map.
        f.extend([
            self.offset(),
            texel / self.fit.depth,
            spacing,
            self.distance,
        ]);
        let mut words: Vec<u32> = f.iter().map(|x| x.to_bits()).collect();
        // The soft edge (twice the filter radius) widens by `soft_growth`
        // per world unit of blocker distance; the map's uv spans twice its
        // half width.
        let growth = self.soft_growth * 0.25 / self.fit.radius;
        words.extend([
            self.taps,
            growth.to_bits(),
            self.fade_distance.to_bits(),
            self.fit.depth.to_bits(),
        ]);
        let mut b = [0u8; 192];
        for (i, w) in words.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        b
    }
}

/// Bytes of the cascade composite's params: [`MapUniform`]'s, the count and
/// the paint flag, then each map's six rows.
const CASCADE_BYTES: usize = 208 + 4 * 96;

impl MapUniform {
    /// The params of the composite over `frame`'s maps.
    fn cascade_bytes(&self, frame: &CascadeFrame) -> [u8; CASCADE_BYTES] {
        let mut b = [0u8; CASCADE_BYTES];
        b[..192].copy_from_slice(&self.bytes());
        b[192..196].copy_from_slice(&(frame.count as u32).to_le_bytes());
        b[196..200].copy_from_slice(&(frame.paint as u32).to_le_bytes());
        for i in 0..frame.count {
            for (k, v) in self.cascade_rows(frame, i).iter().enumerate() {
                let at = 208 + i * 96 + k * 4;
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        b
    }

    /// Map `i`'s six rows, as both composites read them (`Cascade` in
    /// shadow_cascades.wgsl, `SunCascade` in linear_cascades.wgsl).
    pub(super) fn cascade_rows(&self, frame: &CascadeFrame, i: usize) -> [f32; 24] {
        let (cols, rows) = trino_core::shadow_cascades::atlas(frame.count);
        let (w, h) = (1.0 / cols as f32, 1.0 / rows as f32);
        let fit = &frame.fits[i];
        let (offset, across) = if self.normal_bias > 0.0 {
            (0.0, fit.across())
        } else {
            (fit.texel, 0.0)
        };
        let spacing = (1.0 + self.softness as f32 / 255.0 * 1.5) / frame.tile as f32;
        let mut f = [0.0; 24];
        for (k, v) in fit.matrix.m.iter().flatten().enumerate() {
            f[k] = *v;
        }
        let growth = self.soft_growth * 0.25 / fit.radius;
        let (x, y) = ((i as u32 % cols) as f32 * w, (i as u32 / cols) as f32 * h);
        f[12..].copy_from_slice(&[
            offset,
            fit.texel / fit.depth,
            spacing,
            across,
            growth,
            fit.depth,
            frame.splits.end[i],
            frame.splits.start[i],
            x,
            y,
            w,
            h,
        ]);
        f
    }
}

/// The depth map, its light pass and the composite.
pub(super) struct MapPass {
    light: LightPass,
    params: wgpu::Buffer,
    bgl: wgpu::BindGroupLayout,
    composite: wgpu::RenderPipeline,
    compare: wgpu::Sampler,
    nearest: Option<wgpu::Sampler>,
    /// The composite's bind group over the map and the scene's depth.
    group: Option<wgpu::BindGroup>,
    /// The depth's kind ([`wgsl`]), and the composite over a scene of
    /// linear light, built with the first one.
    kind: (bool, bool),
    /// The scene color it writes.
    format: wgpu::TextureFormat,
    pub over: Option<super::blend::Over>,
}

const LIGHT_WGSL: &str = "
struct Light { row0: vec4<f32>, row1: vec4<f32>, row2: vec4<f32> };
@group(0) @binding(0) var<uniform> L: Light;
@vertex
fn vs_light(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    let h = vec4<f32>(p, 1.0);
    return vec4<f32>(dot(L.row0, h), dot(L.row1, h), dot(L.row2, h), 1.0);
}
";

/// The light pass of a caster cut by the game's alpha cutoff (ADR 0085): a
/// leaf's holes let the light through where the scene shows them.
pub(crate) const LIGHT_CUT_WGSL: &str = "
struct Light { row0: vec4<f32>, row1: vec4<f32>, row2: vec4<f32> };
@group(0) @binding(0) var<uniform> L: Light;
@group(1) @binding(0) var t_sprite: texture_2d<f32>;
@group(1) @binding(1) var s_sprite: sampler;

struct CutIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) cutoff: f32,
};

struct CutOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) cutoff: f32,
};

@vertex
fn vs_light_cut(in: CutIn) -> CutOut {
    let h = vec4<f32>(in.pos, 1.0);
    var out: CutOut;
    out.clip = vec4<f32>(dot(L.row0, h), dot(L.row1, h), dot(L.row2, h), 1.0);
    out.uv = in.uv;
    out.cutoff = in.cutoff;
    return out;
}

@fragment
fn fs_light_cut(in: CutOut) {
    if textureSample(t_sprite, s_sprite, in.uv).a < in.cutoff {
        discard;
    }
}
";

/// The first alpha a texture cut at one half keeps, the cut of a mask with
/// no cutoff asked for.
pub(super) const HALF: u8 = 128;

/// The first alpha (0..=255) that `cutoff` keeps: 0 keeps every one, and one
/// that is no number is a half.
pub(super) fn first_kept(cutoff: f32) -> u8 {
    if cutoff.is_nan() {
        return HALF;
    }
    // (An alpha a game names as `n / 255` keeps `n`, whatever the division
    // rounded to.)
    (cutoff.clamp(0.0, 1.0) * 255.0 - 1e-3).ceil() as u8
}

/// The shaders' `cut_at`: halfway below the first alpha kept.
pub(super) fn cut_at(first: u8) -> f32 {
    if first == HALF {
        0.5
    } else {
        (first as f32 - 0.5) / 255.0
    }
}

/// One vertex of a caster its texture cuts (`CutIn`).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct CutShadowVert {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    /// [`cut_at`].
    pub cutoff: f32,
}

/// What the light pass draws, three world vertices per triangle.
pub(super) struct Draws<'a> {
    /// Runs of the solid ones (`[f32; 3]`).
    pub solid: Vec<(&'a wgpu::Buffer, std::ops::Range<u32>)>,
    /// Runs of the ones their textures cut ([`CutShadowVert`]).
    pub cut: Vec<(&'a wgpu::BindGroup, &'a wgpu::Buffer, std::ops::Range<u32>)>,
}

/// A part of a caster its texture cuts (`Renderer::set_alpha_cutoff`).
pub(super) struct CasterCut {
    /// As [`trino_core::ModelParams::submesh`].
    pub submesh: u8,
    pub texture: TexKey,
    /// The draw's texture scroll, in repeats.
    pub shift: [f32; 2],
    /// [`cut_at`].
    pub cutoff: f32,
}

impl CasterCut {
    /// What its triangles come from (the texture as it is sampled, not its
    /// pixels).
    pub fn state(&self) -> [u32; 5] {
        let t = &self.texture;
        [
            self.submesh as u32 | (t.wrap as u32) << 8 | (t.filter as u32) << 16,
            t.id,
            self.shift[0].to_bits(),
            self.shift[1].to_bits(),
            self.cutoff.to_bits(),
        ]
    }
}

/// World triangles of casters, the sun's map's and the lamps'.
#[derive(Default)]
pub(super) struct CasterTris {
    pub solid: Vec<[f32; 3]>,
    /// The ones their textures cut, and each texture's run of them.
    pub cut: Vec<CutShadowVert>,
    pub runs: Vec<(TexKey, std::ops::Range<u32>)>,
}

impl CasterTris {
    pub fn clear(&mut self) {
        self.solid.clear();
        self.cut.clear();
        self.runs.clear();
    }

    /// Append triangles that `part` cuts, in the run of its texture.
    pub fn add_cut(
        &mut self,
        part: &CasterCut,
        corners: impl Iterator<Item = ([f32; 3], [f32; 2])>,
    ) {
        let from = self.cut.len() as u32;
        self.cut.extend(corners.map(|(pos, uv)| CutShadowVert {
            pos,
            uv: [uv[0] + part.shift[0], uv[1] + part.shift[1]],
            cutoff: part.cutoff,
        }));
        let end = self.cut.len() as u32;
        match self.runs.last_mut() {
            Some((t, r)) if *t == part.texture && r.end == from => r.end = end,
            _ if end > from => self.runs.push((part.texture, from..end)),
            _ => {}
        }
    }

    /// Append `other`'s.
    pub fn append(&mut self, other: &CasterTris) {
        let base = self.cut.len() as u32;
        self.solid.extend_from_slice(&other.solid);
        self.cut.extend_from_slice(&other.cut);
        let runs = other.runs.iter();
        (self.runs).extend(runs.map(|(t, r)| (*t, r.start + base..r.end + base)));
    }
}

/// A `size`² depth map.
pub(super) fn map_texture(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-shadow-map"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MAP_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The sampler that compares against a map, bilinear.
pub(super) fn compare_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("trino-shadow-compare"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    })
}

/// The casters drawn from the light into a depth map: the composite's
/// ([`MapPass`]) and the linear tier's (`linear.rs`).
pub(super) struct LightPass {
    params: wgpu::Buffer,
    group: wgpu::BindGroup,
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    cutout_pipeline: wgpu::RenderPipeline,
    /// The map and its size.
    map: Option<(u32, wgpu::TextureView)>,
}

impl LightPass {
    pub(super) fn bytes(&self) -> u64 {
        let map = self.map.as_ref();
        map.map_or(0, |(_, v)| super::memory::view_bytes(v))
    }

    /// The next map is a new one.
    pub(super) fn release(&mut self) {
        self.map = None;
    }

    pub(super) fn new(device: &wgpu::Device, tex3d_bgl: &wgpu::BindGroupLayout) -> LightPass {
        // The light pass: world triangles, depth only.
        let light_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-shadow-light-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let light_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-shadow-light"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-shadow-light-bg"),
            layout: &light_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: light_params.as_entire_binding(),
            }],
        });
        let light_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-shadow-light"),
            source: wgpu::ShaderSource::Wgsl(LIGHT_WGSL.into()),
        });
        let light_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-light-layout"),
            bind_group_layouts: &[Some(&light_bgl)],
            immediate_size: 0,
        });
        let light = crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-shadow-light"),
                layout: Some(&light_layout),
                vertex: wgpu::VertexState {
                    module: &light_shader,
                    entry_point: Some("vs_light"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    }],
                },
                fragment: None,
                // Both sides: a one-sided sheet (a leaf, a flag) casts too.
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: MAP_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    // Steep faces' depth grows fastest across a texel.
                    bias: wgpu::DepthBiasState {
                        constant: 0,
                        slope_scale: 1.5,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        let cut_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-shadow-light-cut"),
            source: wgpu::ShaderSource::Wgsl(LIGHT_CUT_WGSL.into()),
        });
        let cut_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-light-cut-layout"),
            bind_group_layouts: &[Some(&light_bgl), Some(tex3d_bgl)],
            immediate_size: 0,
        });
        let cutout_pipeline = crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-shadow-light-cut"),
                layout: Some(&cut_layout),
                vertex: wgpu::VertexState {
                    module: &cut_shader,
                    entry_point: Some("vs_light_cut"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: core::mem::size_of::<CutShadowVert>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3,
                            1 => Float32x2,
                            2 => Float32,
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &cut_shader,
                    entry_point: Some("fs_light_cut"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: MAP_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 0,
                        slope_scale: 1.5,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        LightPass {
            params: light_params,
            group: light_group,
            bgl: light_bgl,
            pipeline: light,
            cutout_pipeline,
            map: None,
        }
    }

    /// The last map drawn.
    pub(super) fn view(&self) -> Option<&wgpu::TextureView> {
        self.map.as_ref().map(|(_, v)| v)
    }

    /// Record the light pass over `casters` into a map of `size` texels a
    /// side fitted by `matrix`. Returns the bytes uploaded and whether the
    /// map is a new texture.
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        casters: &Draws<'_>,
        matrix: &Mat34,
        size: u32,
    ) -> (u32, bool) {
        let fresh = self.map.as_ref().is_none_or(|(s, _)| *s != size);
        if fresh {
            self.map = Some((size, map_texture(device, (size, size))));
        }
        let (_, map) = self.map.as_ref().expect("made above");
        let rows = matrix_bytes(matrix);
        queue.write_buffer(&self.params, 0, &rows);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-shadow-light-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: map,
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
            self.draw(&mut pass, &self.group, casters);
        }
        (rows.len() as u32, fresh)
    }

    /// A matrix's buffer and its group for [`draw`](Self::draw): one for
    /// each map of an atlas.
    pub(super) fn matrix_group(&self, device: &wgpu::Device) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-shadow-light"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-shadow-light-bg"),
            layout: &self.bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        (buffer, group)
    }

    /// Draw `casters` from the light of `group`'s matrix into `pass`.
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        group: &wgpu::BindGroup,
        casters: &Draws<'_>,
    ) {
        pass.set_bind_group(0, group, &[]);
        if !casters.solid.is_empty() {
            pass.set_pipeline(&self.pipeline);
        }
        for (verts, run) in &casters.solid {
            pass.set_vertex_buffer(0, verts.slice(..));
            pass.draw(run.clone(), 0..1);
        }
        if !casters.cut.is_empty() {
            pass.set_pipeline(&self.cutout_pipeline);
        }
        for (texture, verts, run) in &casters.cut {
            pass.set_bind_group(1, *texture, &[]);
            pass.set_vertex_buffer(0, verts.slice(..));
            pass.draw(run.clone(), 0..1);
        }
    }
}

/// A light pass's `Light` uniform: the matrix's three rows.
pub(super) fn matrix_bytes(matrix: &Mat34) -> [u8; 48] {
    let mut rows = [0u8; 48];
    for (i, v) in matrix.m.iter().flatten().enumerate() {
        rows[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    rows
}

/// `shadow_map.wgsl` for the scene depth it reads (ao.rs), then the map's
/// type.
pub(crate) fn wgsl(multisampled: bool, webgl2: bool) -> String {
    rewrite(include_str!("shadow_map.wgsl"), multisampled, webgl2)
}

/// The composite over cascades (ADR 0135): shadow_map.wgsl, its params grown
/// by each map's, and shadow_cascades.wgsl with its `fs_cascades`.
pub(crate) fn cascade_wgsl(multisampled: bool, webgl2: bool) -> String {
    let base = include_str!("shadow_map.wgsl");
    assert!(base.contains(PARAMS_END), "MapParams' end moved");
    let source = base.replace(PARAMS_END, CASCADE_PARAMS_END)
        + include_str!("cascade_color.wgsl")
        + include_str!("shadow_cascades.wgsl");
    rewrite(&source, multisampled, webgl2)
}

/// [`cascade_wgsl`] with the composite over a scene of linear light.
pub(crate) fn over_cascade_wgsl(multisampled: bool, webgl2: bool) -> String {
    let entry = ("fs_cascades", "fs_over_cascades", super::blend::Sum::Alpha);
    super::blend::over_wgsl(&cascade_wgsl(multisampled, webgl2), &[entry])
}

/// The last member of `MapParams`, and what cascades add after it.
const PARAMS_END: &str = "    depth: f32,\n};";
const CASCADE_PARAMS_END: &str = "    depth: f32,\n    count: u32,\n    paint: u32,\n    \
     cascades: array<Cascade, 4>,\n};";

/// The composite over cascades (ADR 0135), built by the first frame that
/// splits the sun's map, or by a warm-up's worker.
pub(super) struct CascadeMap {
    composite: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    compare: wgpu::Sampler,
    /// WebGL2's reads of the depths.
    nearest: Option<wgpu::Sampler>,
    /// Over the atlas of this serial number and this scene depth.
    group: Option<((u64, wgpu::TextureView), wgpu::BindGroup)>,
    /// `multisampled`, `webgl2`.
    kind: (bool, bool),
    /// The scene color it writes.
    format: wgpu::TextureFormat,
    over: Option<super::blend::Over>,
}

impl CascadeMap {
    pub(super) fn new(
        device: &wgpu::Device,
        multisampled: bool,
        webgl2: bool,
        format: wgpu::TextureFormat,
    ) -> CascadeMap {
        let source = cascade_wgsl(multisampled, webgl2);
        let shader = super::blend::module(device, "trino-shadow-cascades", source);
        let bgl = layout_entries(device, multisampled, webgl2);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-cascades-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        CascadeMap {
            composite: composite_pipeline(device, &shader, &layout, "fs_cascades", format),
            bgl,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-shadow-cascades-params"),
                size: CASCADE_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            compare: compare_sampler(device),
            nearest: webgl2.then(|| {
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("trino-shadow-map-nearest"),
                    ..Default::default()
                })
            }),
            group: None,
            kind: (multisampled, webgl2),
            format,
            over: None,
        }
    }

    /// Whether it is the composite for a depth of these samples and a scene
    /// color of `format`.
    pub(super) fn is_for(&self, multisampled: bool, format: wgpu::TextureFormat) -> bool {
        self.kind.0 == multisampled && self.format == format
    }

    /// Both are the composite of one target.
    pub(super) fn is_for_same(&self, other: &CascadeMap) -> bool {
        self.is_for(other.kind.0, other.format)
    }

    /// Let go of what it bound.
    pub(super) fn invalidate(&mut self) {
        self.group = None;
    }

    /// Take the composite over a linear scene built ahead.
    pub(super) fn adopt_over(&mut self, built: super::blend::Over) {
        self.over.get_or_insert(built);
    }

    pub(super) fn has_over(&self) -> bool {
        self.over.is_some()
    }

    /// Composite `frame`'s maps, already drawn into the atlas `map` of serial
    /// number `serial`, into `color` over `depth` (`under` as
    /// [`MapPass::encode`]'s). Returns the bytes uploaded.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &CascadeFrame,
        (map, serial): (&wgpu::TextureView, u64),
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        under: Option<&wgpu::TextureView>,
        params: &MapUniform,
        zone: super::gpu_zones::Mark<'_>,
    ) -> u32 {
        let stale = (self.group.as_ref()).is_none_or(|((s, d), _)| *s != serial || d != depth);
        if stale {
            let group = composite_group(
                device,
                &self.bgl,
                &self.params,
                depth,
                map,
                &self.compare,
                self.nearest.as_ref(),
            );
            self.group = Some(((serial, depth.clone()), group));
        }
        let bytes = params.cascade_bytes(frame);
        queue.write_buffer(&self.params, 0, &bytes);
        zone(encoder, "shadow apply");
        let group = &self.group.as_ref().expect("made above").1;
        if let Some(from) = under {
            let (ms, webgl2) = self.kind;
            let format = self.format;
            let over = self
                .over
                .get_or_insert_with(|| over_cascades(device, ms, webgl2, format));
            over.encode(device, encoder, group, (from, color), params.size);
        } else {
            composite_pass(encoder, color, &self.composite, group, params.size);
        }
        bytes.len() as u32
    }
}

/// [`CascadeMap`]'s composite over a scene of linear light.
pub(super) fn over_cascades(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
    format: wgpu::TextureFormat,
) -> super::blend::Over {
    let bgl = layout_entries(device, multisampled, webgl2);
    let source = over_cascade_wgsl(multisampled, webgl2);
    let shader = super::blend::module(device, "trino-shadow-cascades (linear scene)", source);
    super::blend::Over::new(device, &shader, "fs_over_cascades", &bgl, format)
}

/// The composite's source for the depth it reads and the platform's map.
fn rewrite(source: &str, multisampled: bool, webgl2: bool) -> String {
    let source = if multisampled {
        source.replace("texture_depth_2d", "texture_depth_multisampled_2d")
    } else if webgl2 {
        super::depth_as_float(source)
    } else {
        source.to_string()
    };
    let source = if webgl2 {
        map_read_as_float(&source)
    } else {
        source
    };
    source.replace("SHADOWMAP", "texture_depth_2d")
}

/// [`wgsl`] with the composite over a scene of linear light (`blend.rs`).
pub(crate) fn over_wgsl(multisampled: bool, webgl2: bool) -> String {
    let entry = (
        "fs_shadow_map",
        "fs_over_shadow_map",
        super::blend::Sum::Alpha,
    );
    super::blend::over_wgsl(&wgsl(multisampled, webgl2), &[entry])
}

/// The composite's group 0: the params, the scene's depth and the map.
fn layout_entries(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
) -> wgpu::BindGroupLayout {
    let uniform = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let mut entries = vec![
        uniform(0),
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: super::depth_sample_type(webgl2),
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: SAMPLER_BINDING,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            count: None,
        },
    ];
    if webgl2 {
        entries.push(super::nearest_sampler_entry(super::NEAREST_DEPTH_BINDING.1));
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: MAP_FLOAT_BINDING,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        entries.push(super::nearest_sampler_entry(MAP_NEAREST_BINDING));
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-shadow-map-bgl"),
        entries: &entries,
    })
}

/// The composite over a scene of linear light, for a [`MapPass`] of this
/// kind.
pub(super) fn over(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
    format: wgpu::TextureFormat,
) -> super::blend::Over {
    let bgl = layout_entries(device, multisampled, webgl2);
    let source = over_wgsl(multisampled, webgl2);
    let shader = super::blend::module(device, "trino-shadow-map (linear scene)", source);
    super::blend::Over::new(device, &shader, "fs_over_shadow_map", &bgl, format)
}

/// The fullscreen pass that blends the shadow color over the frame.
fn composite_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &'static str,
    color_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    // The shadow color over the frame by its alpha; the frame's alpha stays.
    let blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    crate::renderer::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some("trino-shadow-map"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_full"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        },
    )
}

impl MapPass {
    /// `multisampled`: the scene depth it reads is the MSAA target's
    /// (each pixel's first sample). `tex3d_bgl`: the layout of a model
    /// texture's group.
    pub(super) fn new(
        device: &wgpu::Device,
        tex3d_bgl: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        multisampled: bool,
        webgl2: bool,
    ) -> MapPass {
        let shader = super::blend::module(device, "trino-shadow-map", wgsl(multisampled, webgl2));
        let bgl = layout_entries(device, multisampled, webgl2);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-shadow-map-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let composite = composite_pipeline(device, &shader, &layout, "fs_shadow_map", color_format);
        MapPass {
            light: LightPass::new(device, tex3d_bgl),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-shadow-map-params"),
                size: 192,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            bgl,
            composite,
            compare: compare_sampler(device),
            nearest: webgl2.then(|| super::nearest_sampler(device)),
            group: None,
            kind: (multisampled, webgl2),
            over: None,
            format: color_format,
        }
    }

    /// The scene's depth was recreated (a resize, MSAA): rebuild the bind
    /// group on the next frame.
    pub(super) fn invalidate(&mut self) {
        self.group = None;
    }

    /// The scene color format it writes.
    pub(super) fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub(super) fn bytes(&self) -> u64 {
        self.light.bytes()
    }

    pub(super) fn release(&mut self) {
        self.group = None;
        self.light.release();
    }

    /// Record the light pass over `casters` and the composite into `color`
    /// over `depth` (`under`: the
    /// scene holds linear light; read there, `color` is written whole).
    /// Returns the bytes uploaded.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        casters: &Draws<'_>,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        under: Option<&wgpu::TextureView>,
        params: &MapUniform,
        zone: super::gpu_zones::Mark<'_>,
    ) -> u32 {
        zone(encoder, "sun map");
        let (mut uploaded, fresh) = self.light.encode(
            device,
            queue,
            encoder,
            casters,
            &params.fit.matrix,
            params.map_size,
        );
        if fresh {
            self.group = None;
        }
        let map = self.light.view().expect("just drawn");
        if self.group.is_none() {
            self.group = Some(composite_group(
                device,
                &self.bgl,
                &self.params,
                depth,
                map,
                &self.compare,
                self.nearest.as_ref(),
            ));
        }
        let p = params.bytes();
        queue.write_buffer(&self.params, 0, &p);
        uploaded += p.len() as u32;
        zone(encoder, "shadow apply");
        if let Some(from) = under {
            let (ms, webgl2) = self.kind;
            let format = self.format;
            let over = self
                .over
                .get_or_insert_with(|| over(device, ms, webgl2, format));
            let group = self.group.as_ref().expect("made above");
            over.encode(device, encoder, group, (from, color), params.size);
        } else {
            let group = self.group.as_ref().expect("made above");
            composite_pass(encoder, color, &self.composite, group, params.size);
        }
        uploaded
    }
}

/// The composite's group 0 over `params`, the scene's depth and `map`.
fn composite_group(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    depth: &wgpu::TextureView,
    map: &wgpu::TextureView,
    compare: &wgpu::Sampler,
    nearest: Option<&wgpu::Sampler>,
) -> wgpu::BindGroup {
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: params.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::TextureView(depth),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::TextureView(map),
        },
        wgpu::BindGroupEntry {
            binding: SAMPLER_BINDING,
            resource: wgpu::BindingResource::Sampler(compare),
        },
    ];
    if let Some(s) = nearest {
        entries.push(wgpu::BindGroupEntry {
            binding: super::NEAREST_DEPTH_BINDING.1,
            resource: wgpu::BindingResource::Sampler(s),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: MAP_FLOAT_BINDING,
            resource: wgpu::BindingResource::TextureView(map),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: MAP_NEAREST_BINDING,
            resource: wgpu::BindingResource::Sampler(s),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-shadow-map-bg"),
        layout: bgl,
        entries: &entries,
    })
}

/// Blend the composite over `color`'s top-left `size`.
fn composite_pass(
    encoder: &mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    (w, h): (u32, u32),
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("trino-shadow-map-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Vec3;

    #[test]
    fn a_cutoff_keeps_the_alphas_it_says() {
        assert_eq!(first_kept(0.5), HALF);
        assert_eq!((first_kept(0.0), first_kept(-3.0)), (0, 0));
        assert_eq!((first_kept(1.0), first_kept(7.0)), (255, 255));
        assert_eq!(first_kept(f32::NAN), HALF);
        for n in 0..=255u8 {
            // An alpha said as it is kept, and the cut between it and the
            // one below.
            assert_eq!(first_kept(n as f32 / 255.0), n);
            let cut = cut_at(n);
            assert!(n as f32 / 255.0 > cut);
            assert!(n == 0 || (n - 1) as f32 / 255.0 < cut);
        }
    }

    #[test]
    fn sizes_and_taps_follow_the_quality_preset() {
        assert_eq!(map_size(0, Some(ShadowSetting::Low), 8192), 1024);
        assert_eq!(map_size(0, Some(ShadowSetting::High), 8192), 2048);
        assert_eq!(map_size(0, None, 8192), 2048);
        assert_eq!(map_size(4096, Some(ShadowSetting::Low), 8192), 4096);
        assert_eq!(map_size(4096, None, 2048), 2048);
        assert_eq!(taps(Some(ShadowSetting::Low)), 2);
        assert_eq!(taps(None), 3);
        assert_eq!(taps(Some(ShadowSetting::High)), 4);
    }

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        let view = Mat34::look_at(
            Vec3::new(1.0, 2.0, -3.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
        );
        let camera = trino_core::Camera3 {
            eye: Vec3::new(1.0, 2.0, -3.0),
            target: Vec3::ZERO,
            fov_y: 1.0,
            ..trino_core::Camera3::DEFAULT
        };
        let light = Vec3::new(0.0, -1.0, 0.0);
        let fit = trino_core::shadow::map_fit(&camera, 1.5, light, 40.0, 2048, &[]).unwrap();
        let u = MapUniform {
            size: (640, 360),
            focal: 300.0,
            near: 0.05,
            fog: (10.0, 30.0),
            view,
            fit,
            light,
            color: Color::rgba(0, 0, 0, 255),
            softness: 0,
            distance: 40.0,
            map_size: 2048,
            taps: 3,
            soft_growth: 0.0,
            fade_distance: 0.0,
            normal_bias: 0.0,
            cascades: None,
        };
        let b = u.bytes();
        let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!((f(0), f(1), f(2), f(3)), (640.0, 360.0, 320.0, 180.0));
        assert_eq!((f(4), f(5), f(6), f(7)), (300.0, 0.05, 10.0, 30.0));
        // The inverse view takes the view origin back to the eye.
        assert!((f(11) - 1.0).abs() < 1e-5 && (f(15) - 2.0).abs() < 1e-5);
        assert!((f(19) + 3.0).abs() < 1e-5);
        assert_eq!(f(35), 1.0, "the color's alpha");
        let toward = Vec3::new(f(36), f(37), f(38)) - Vec3::new(0.0, 1.0, 0.0);
        assert!(toward.dot(toward) < 1e-8, "toward the light");
        assert_eq!(f(42), 1.0 / 2048.0, "a texel apart at softness 0");
        assert_eq!(f(43), 40.0);
        assert_eq!(u32::from_le_bytes(b[176..180].try_into().unwrap()), 3);
        // Contact hardening off: growth and fade 0 (the shader skips the
        // blocker search); the depth range always there.
        assert_eq!((f(45), f(46)), (0.0, 0.0));
        assert_eq!(f(47), fit.depth);
        let on = MapUniform {
            soft_growth: 0.2,
            fade_distance: 3.0,
            ..u
        }
        .bytes();
        let g = |i: usize| f32::from_le_bytes(on[i * 4..i * 4 + 4].try_into().unwrap());
        assert!(
            (g(45) - 0.2 * 0.25 / fit.radius).abs() < 1e-9,
            "uv per world unit"
        );
        assert_eq!(g(46), 3.0);
        assert_eq!(on[..180], b[..180], "the rest unchanged");
    }

    #[test]
    fn webgl2_reads_the_map_through_a_float_binding() {
        let src = map_read_as_float(include_str!("shadow_map.wgsl"));
        assert!(!src.contains(MAP_READ));
        assert!(!src.contains("textureDimensions(t_shadow)"));
        assert!(src.contains("@group(0) @binding(5) var t_shadow_f: texture_2d<f32>;"));
        assert!(src.contains("@group(0) @binding(6) var s_shadow_f: sampler;"));
        assert!(src.contains("textureSampleLevel(t_shadow_f, s_shadow_f"));
    }
}
