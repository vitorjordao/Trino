//! Screen-space ambient occlusion: the PC native tier of
//! [`trino_core::ao`] (ADR 0014). `ao.wgsl` has the passes; this module
//! owns their pipelines, the two R8 occlusion targets and the encoding.
//!
//! With MSAA the gather and the blur don't read the multisampled depth: one
//! pass copies each occlusion texel's depth (its pixel's first sample) into
//! a single-sampled R32Float of the occlusion's size (ADR 0137).
//!
//! Built on the first frame that needs it (most renderers never do: the
//! console profiles, thumbnails, games without AO), and its targets again
//! after a resize.

use trino_core::AmbientOcclusion;

const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The single-sampled copy of a multisampled depth.
const COPY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The binding of that copy beside the depth target, in the composite.
const COPY_BINDING: u32 = 4;

/// What the AO passes show (`PcRenderer::set_ao_view`, `TRINO_AO`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AoView {
    /// As the game sets it (`Renderer::set_ambient_occlusion`).
    #[default]
    Game,
    /// Never, whatever the game sets.
    Off,
    /// Always: the game's settings, or [`AmbientOcclusion::DEFAULT`] in a
    /// frame where it set none.
    On,
    /// [`AoView::On`], showing only the occlusion (white = open, dark =
    /// occluded) in place of the 3D.
    Mask,
}

impl AoView {
    /// `TRINO_AO` values: `off`, `on`, `mask` (anything else: `Game`).
    pub fn parse(s: &str) -> Option<AoView> {
        match s.to_ascii_lowercase().as_str() {
            "game" | "auto" => Some(AoView::Game),
            "off" | "0" | "false" => Some(AoView::Off),
            "on" | "1" | "true" => Some(AoView::On),
            "mask" => Some(AoView::Mask),
            _ => None,
        }
    }

    /// The settings a frame runs with: `game` is what the game set.
    pub fn resolve(self, game: Option<AmbientOcclusion>) -> Option<(AmbientOcclusion, bool)> {
        match self {
            AoView::Game => game.map(|a| (a, false)),
            AoView::Off => None,
            AoView::On => Some((game.unwrap_or_default(), false)),
            AoView::Mask => Some((game.unwrap_or_default(), true)),
        }
    }
}

/// Everything the passes read besides the textures; layout mirrored by
/// `AoParams` in ao.wgsl.
#[derive(Clone, Copy, Debug)]
pub struct AoUniform {
    pub size: (u32, u32),
    /// Focal length in pixels (the T&L's, from the camera's vertical
    /// field of view) and the near plane of the depth `1 - near/z`.
    pub focal: f32,
    pub near: f32,
    pub ao: AmbientOcclusion,
    /// The light's fog (view depth): the occlusion fades with it.
    pub fog: (f32, f32),
    /// Show the occlusion alone instead of multiplying the frame (not a
    /// shader input: it picks the composite pipeline).
    pub mask: bool,
}

/// Pictures taller than this compute the occlusion at half resolution:
/// its cost grows faster than the pixel count (the samples spread over
/// more texels), and soft occlusion loses nothing at half the size. The
/// native profile's usual pictures (the auto pixel scale keeps them near
/// 360 lines) stay at full resolution.
pub const HALF_RES_ABOVE: u32 = 540;

impl AoUniform {
    /// Frame pixels per occlusion texel.
    pub fn scale(&self) -> u32 {
        if self.size.1 > HALF_RES_ABOVE { 2 } else { 1 }
    }

    /// The occlusion targets' size.
    pub fn ao_size(&self) -> (u32, u32) {
        let k = self.scale();
        (self.size.0.div_ceil(k), self.size.1.div_ceil(k))
    }
}

impl AoUniform {
    fn bytes(&self) -> [u8; 64] {
        let a = self.ao.clamped();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let words: [u32; 16] = [
            w.to_bits(),
            h.to_bits(),
            (w * 0.5).to_bits(),
            (h * 0.5).to_bits(),
            self.focal.to_bits(),
            self.near.to_bits(),
            a.radius.to_bits(),
            a.intensity.to_bits(),
            a.bias.to_bits(),
            a.quality.samples(),
            self.fog.0.to_bits(),
            self.fog.1.to_bits(),
            self.scale(),
            0,
            0,
            0,
        ];
        let mut b = [0u8; 64];
        for (i, w) in words.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        b
    }
}

/// The occlusion targets and the bind groups reading each (with the depth
/// buffer they were made for). Allocated at `size`, drawn at most that:
/// dynamic resolution's frames use their top-left corner.
struct Targets {
    size: (u32, u32),
    raw: wgpu::TextureView,
    tmp: wgpu::TextureView,
    /// Reads `raw` (the horizontal blur) / `tmp` (the AO pass, which reads
    /// no occlusion, and the vertical blur).
    from_raw: wgpu::BindGroup,
    from_tmp: wgpu::BindGroup,
    /// Reads `raw` and the depth target: the composite.
    composite: wgpu::BindGroup,
    /// MSAA only: the depth's copy and the bind group that fills it.
    copy: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

/// MSAA only: the pass that copies the multisampled depth.
struct DepthCopy {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// The composite's layout: the depth target beside the copy.
    composite: wgpu::BindGroupLayout,
}

/// `source` with `from` replaced: it must be there.
fn swap(source: String, from: &str, to: &str) -> String {
    assert!(source.contains(from), "ao.wgsl lost `{from}`");
    source.replace(from, to)
}

/// `ao.wgsl` for the depth target it reads. With MSAA this is the module of
/// the passes that read the target (the copy and the composite), and the
/// occlusion texels' depths come from the copy.
pub(crate) fn wgsl(multisampled: bool, webgl2: bool) -> String {
    let source = include_str!("ao.wgsl");
    if multisampled {
        let mut s = swap(
            source.to_string(),
            "texture_depth_2d",
            "texture_depth_multisampled_2d",
        );
        s = swap(
            s,
            "return depth_at(q * i32(P.scale));",
            "return textureLoad(t_copy, q, 0).r;",
        );
        s.push_str(&format!(
            "
@group(0) @binding({COPY_BINDING}) var t_copy: texture_2d<f32>;

// The first sample, as the single-sampled frame's one (ADR 0137).
@fragment
fn fs_depth(in: FullOut) -> @location(0) vec4<f32> {{
    let d = textureLoad(t_depth, vec2<i32>(in.clip.xy) * i32(P.scale), 0);
    return vec4<f32>(d, 0.0, 0.0, 1.0);
}}
"
        ));
        s
    } else if webgl2 {
        super::depth_as_float(source)
    } else {
        source.to_string()
    }
}

/// `ao.wgsl` reading the copy of a multisampled depth: one depth per
/// occlusion texel, so a neighbor is a texel away.
pub(crate) fn copy_wgsl() -> String {
    let mut s = include_str!("ao.wgsl").to_string();
    for (from, to) in [
        ("texture_depth_2d", "texture_2d<f32>"),
        (
            "return textureLoad(t_depth, p, 0);",
            "return textureLoad(t_depth, p / i32(P.scale), 0).r;",
        ),
        ("return 1;", "return i32(P.scale);"),
        (
            "let q = clamp(p, vec2<i32>(0, 0), hi());\n    return view_pos(q, depth_at(q));",
            // Past the border the neighbor on the other side stands in (the
            // normal is turned to the eye whichever way it was taken).
            "let last = ao_top() * i32(P.scale);\n    \
             let m = abs(p);\n    \
             let q = max(select(m, 2 * last - m, m > last), vec2<i32>(0, 0));\n    \
             return view_pos(q, depth_at(q));",
        ),
    ] {
        s = swap(s, from, to);
    }
    s
}

/// The two encoded values, by the occlusion `ao`, whose encoded product the
/// composite over a linear scene gives exactly: `X.0 + X.1 * ao`. Between
/// and around them, black to white, it is within 4/255 (tested below).
const EXACT_AT: [(f32, f32); 2] = [(0.08, -0.06), (0.74, -0.2)];

/// [`wgsl`] with the composites over a scene of linear light. The product is
/// of *encoded* values, which no blender takes from linear ones; but it can
/// add a light and keep a share of what lies there, so the scene is neither
/// read nor copied. The two numbers are the straight line, in linear light,
/// through the exact product at two values ([`EXACT_AT`]). One factor alone
/// is up to 6.5/255 off: a dark color keeps more of its light than a bright
/// one.
pub(crate) fn linear_wgsl(multisampled: bool, webgl2: bool) -> String {
    let mut source = wgsl(multisampled, webgl2);
    source.push_str(super::blend::DECODE);
    let [(p0, p1), (q0, q1)] = EXACT_AT;
    source.push_str(&format!(
        "
@fragment
fn fs_apply_linear(in: FullOut) -> @location(0) vec4<f32> {{
    let ao = occlusion_at(vec2<i32>(in.clip.xy));
    // Open: the scene as it is, without the blend's read and write.
    if ao >= 1.0 {{
        discard;
    }}
    let at = vec3<f32>({p0:?} + ({p1:?}) * ao, {q0:?} + ({q1:?}) * ao, 0.0);
    let bare = blend_decode(at);
    let dark = blend_decode(at * ao);
    let share = (dark.y - dark.x) / (bare.y - bare.x);
    return vec4<f32>(vec3<f32>(max(dark.x - share * bare.x, 0.0)), share);
}}
"
    ));
    source.push_str(
        "
@fragment
fn fs_mask_linear(in: FullOut) -> @location(0) vec4<f32> {
    let ao = occlusion_at(vec2<i32>(in.clip.xy));
    return vec4<f32>(blend_decode(vec3<f32>(ao)), 1.0);
}
",
    );
    source
}

/// The light the fragment adds and, in its alpha, the share of the frame's
/// it keeps (`fs_apply_linear`); the frame's alpha stays.
const ADD_AND_KEEP: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: MULTIPLY.alpha,
};

/// frame × occlusion; the frame's alpha stays.
const MULTIPLY: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::Zero,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// One full-screen pass of the module.
fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    bgl: &wgpu::BindGroupLayout,
    label: &str,
    entry: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("trino-ao-layout"),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    crate::renderer::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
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
                    format,
                    blend,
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

/// The composites of a linear scene: over it, and the mask.
pub(crate) type OverAo = [wgpu::RenderPipeline; 2];

/// A bind group's texture.
fn texture(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

/// An unfilterable or depth texture read by the fragment shader.
fn texture_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    multisampled: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    }
}

const FLOAT: wgpu::TextureSampleType = wgpu::TextureSampleType::Float { filterable: false };

/// Group 0: the params and `rest`.
fn layout(device: &wgpu::Device, rest: &[wgpu::BindGroupLayoutEntry]) -> wgpu::BindGroupLayout {
    let mut entries = vec![wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }];
    entries.extend_from_slice(rest);
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-ao-bgl"),
        entries: &entries,
    })
}

/// The composite's layout: the depth target, the occlusion, and with MSAA
/// the depth's copy.
fn composite_layout(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
) -> wgpu::BindGroupLayout {
    let mut entries = vec![
        texture_entry(1, super::depth_sample_type(webgl2), multisampled),
        texture_entry(2, FLOAT, false),
    ];
    // WebGL2 reads the depth through a nearest sampler (`depth_as_float`).
    if webgl2 {
        entries.push(super::nearest_sampler_entry(super::NEAREST_DEPTH_BINDING.1));
    }
    if multisampled {
        entries.push(texture_entry(COPY_BINDING, FLOAT, false));
    }
    layout(device, &entries)
}

/// The composites over a scene of linear light in `format`, for an
/// [`AoPass`] of this kind.
pub(super) fn over(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
    format: wgpu::TextureFormat,
) -> OverAo {
    let bgl = composite_layout(device, multisampled, webgl2);
    let source = linear_wgsl(multisampled, webgl2);
    let shader = super::blend::module(device, "trino-ao (linear scene)", source);
    [
        ("fs_apply_linear", Some(ADD_AND_KEEP)),
        ("fs_mask_linear", None),
    ]
    .map(|(entry, blend)| pipeline(device, &shader, &bgl, entry, entry, format, blend))
}

pub(super) struct AoPass {
    /// The gather's and the blur's layout (1x: the composite's too).
    bgl: wgpu::BindGroupLayout,
    /// MSAA only.
    copy: Option<DepthCopy>,
    /// WebGL2's nearest sampler for the depth (`super::depth_as_float`).
    nearest: Option<wgpu::Sampler>,
    params: wgpu::Buffer,
    ao: wgpu::RenderPipeline,
    blur_h: wgpu::RenderPipeline,
    blur_v: wgpu::RenderPipeline,
    apply: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    targets: Option<Targets>,
    /// The depth's kind ([`wgsl`]), and `apply` and `mask` over a scene of
    /// linear light, built with the first one.
    kind: (bool, bool),
    /// The scene color it writes.
    format: wgpu::TextureFormat,
    pub linear: Option<OverAo>,
}

impl AoPass {
    /// `multisampled`: the depth is the MSAA depth target (each pixel's
    /// first sample, copied once).
    pub(super) fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        multisampled: bool,
        webgl2: bool,
    ) -> AoPass {
        let shader = super::blend::module(device, "trino-ao", wgsl(multisampled, webgl2));
        let copy = multisampled.then(|| {
            let bgl = layout(
                device,
                &[texture_entry(1, wgpu::TextureSampleType::Depth, true)],
            );
            DepthCopy {
                pipeline: pipeline(
                    device,
                    &shader,
                    &bgl,
                    "trino-ao-depth",
                    "fs_depth",
                    COPY_FORMAT,
                    None,
                ),
                bgl,
                composite: composite_layout(device, true, false),
            }
        });
        // The gather and the blur: over the depth target, or over its copy.
        let (bgl, gather) = match multisampled {
            true => (
                layout(
                    device,
                    &[
                        texture_entry(1, FLOAT, false),
                        texture_entry(2, FLOAT, false),
                    ],
                ),
                super::blend::module(device, "trino-ao (depth copy)", copy_wgsl()),
            ),
            false => (composite_layout(device, false, webgl2), shader.clone()),
        };
        let composite = copy.as_ref().map_or(&bgl, |c| &c.composite);
        let work = |label: &str, entry: &str| {
            pipeline(device, &gather, &bgl, label, entry, AO_FORMAT, None)
        };
        let over = |label: &str, entry: &str, blend| {
            pipeline(
                device,
                &shader,
                composite,
                label,
                entry,
                color_format,
                blend,
            )
        };
        let (ao, blur_h, blur_v) = (
            work("trino-ao", "fs_ao"),
            work("trino-ao-blur-h", "fs_blur_h"),
            work("trino-ao-blur-v", "fs_blur_v"),
        );
        let apply = over("trino-ao-apply", "fs_apply", Some(MULTIPLY));
        let mask = over("trino-ao-mask", "fs_mask", None);
        AoPass {
            nearest: webgl2.then(|| super::nearest_sampler(device)),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-ao-params"),
                size: 64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            ao,
            blur_h,
            blur_v,
            apply,
            mask,
            bgl,
            copy,
            targets: None,
            kind: (multisampled, webgl2),
            linear: None,
            format: color_format,
        }
    }

    /// The depth buffer was recreated (a resize): rebuild the targets on
    /// the next frame.
    pub(super) fn invalidate(&mut self) {
        self.targets = None;
    }

    /// The multisampled depth's copy ([`super::SceneMemory::ao_depth`]).
    pub(super) fn copy_bytes(&self) -> u64 {
        let of = |t: &Targets| t.copy.as_ref().map(|(v, _)| super::memory::view_bytes(v));
        self.targets.as_ref().and_then(of).unwrap_or(0)
    }

    pub(super) fn bytes(&self) -> u64 {
        let of = super::memory::view_bytes;
        self.targets.as_ref().map_or(0, |t| {
            of(&t.raw) + of(&t.tmp) + t.copy.as_ref().map_or(0, |(v, _)| of(v))
        })
    }

    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32), depth: &wgpu::TextureView) {
        if let Some(t) = &self.targets
            && t.size.0 >= size.0
            && t.size.1 >= size.1
        {
            return;
        }
        // Grown, never shrunk: the larger of the two in each direction.
        let size = self
            .targets
            .as_ref()
            .map_or(size, |t| (t.size.0.max(size.0), t.size.1.max(size.1)));
        let target = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let raw = target("trino-ao-raw", AO_FORMAT);
        let tmp = target("trino-ao-tmp", AO_FORMAT);
        let group = |layout: &wgpu::BindGroupLayout, rest: &[wgpu::BindGroupEntry]| {
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: self.params.as_entire_binding(),
            }];
            entries.extend_from_slice(rest);
            if let Some(s) = &self.nearest {
                entries.push(wgpu::BindGroupEntry {
                    binding: super::NEAREST_DEPTH_BINDING.1,
                    resource: wgpu::BindingResource::Sampler(s),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("trino-ao-bg"),
                layout,
                entries: &entries,
            })
        };
        let copy = self.copy.as_ref().map(|c| {
            let view = target("trino-ao-depth", COPY_FORMAT);
            let fill = group(&c.bgl, &[texture(1, depth)]);
            (view, fill)
        });
        // What the gather and the blur read as the depth.
        let read = copy.as_ref().map_or(depth, |(v, _)| v);
        let from_raw = group(&self.bgl, &[texture(1, read), texture(2, &raw)]);
        let from_tmp = group(&self.bgl, &[texture(1, read), texture(2, &tmp)]);
        let composite = match (&self.copy, &copy) {
            (Some(c), Some((v, _))) => group(
                &c.composite,
                &[
                    texture(1, depth),
                    texture(2, &raw),
                    texture(COPY_BINDING, v),
                ],
            ),
            _ => from_raw.clone(),
        };
        self.targets = Some(Targets {
            size,
            raw,
            tmp,
            from_raw,
            from_tmp,
            composite,
            copy,
        });
    }

    /// Record the passes: with MSAA the depth's copy first; occlusion from
    /// `depth`, the two blurs, then the composite into `color` (multiplied,
    /// or replaced by the mask).
    /// `linear`: the scene holds linear light. Returns the bytes uploaded.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        linear: bool,
        params: &AoUniform,
        zone: super::gpu_zones::Mark<'_>,
    ) -> u32 {
        let ao_size = params.ao_size();
        self.targets(device, ao_size, depth);
        let bytes = params.bytes();
        queue.write_buffer(&self.params, 0, &bytes);
        let t = self.targets.as_ref().expect("built above");
        let run = |encoder: &mut wgpu::CommandEncoder,
                   pipeline: &wgpu::RenderPipeline,
                   bg: &wgpu::BindGroup,
                   target: &wgpu::TextureView,
                   (load, area): (wgpu::LoadOp<wgpu::Color>, (u32, u32))| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-ao-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0.0, 0.0, area.0 as f32, area.1 as f32, 0.0, 1.0);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(0..3, 0..1);
        };
        let clear = (wgpu::LoadOp::Clear(wgpu::Color::WHITE), ao_size);
        if let (Some(c), Some((view, fill))) = (&self.copy, &t.copy) {
            zone(encoder, "ao depth");
            run(encoder, &c.pipeline, fill, view, clear);
        }
        zone(encoder, "ao raw");
        run(encoder, &self.ao, &t.from_tmp, &t.raw, clear);
        zone(encoder, "ao blur");
        run(encoder, &self.blur_h, &t.from_raw, &t.tmp, clear);
        run(encoder, &self.blur_v, &t.from_tmp, &t.raw, clear);
        zone(encoder, "ao apply");
        let composite = if linear {
            let (ms, webgl2) = self.kind;
            let format = self.format;
            let pipes = self
                .linear
                .get_or_insert_with(|| over(device, ms, webgl2, format));
            &pipes[params.mask as usize]
        } else if params.mask {
            &self.mask
        } else {
            &self.apply
        };
        let load = (wgpu::LoadOp::Load, params.size);
        run(encoder, composite, &t.composite, color, load);
        bytes.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_resolve_the_game_settings() {
        let tuned = AmbientOcclusion {
            radius: 2.0,
            ..AmbientOcclusion::DEFAULT
        };
        assert_eq!(AoView::Game.resolve(None), None);
        assert_eq!(AoView::Game.resolve(Some(tuned)), Some((tuned, false)));
        assert_eq!(AoView::Off.resolve(Some(tuned)), None);
        assert_eq!(
            AoView::On.resolve(None),
            Some((AmbientOcclusion::DEFAULT, false))
        );
        assert_eq!(AoView::On.resolve(Some(tuned)), Some((tuned, false)));
        assert_eq!(AoView::Mask.resolve(Some(tuned)), Some((tuned, true)));
        assert_eq!(AoView::parse("MASK"), Some(AoView::Mask));
        assert_eq!(AoView::parse("off"), Some(AoView::Off));
        assert_eq!(AoView::parse("what"), None);
    }

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        let u = AoUniform {
            size: (640, 480),
            focal: 415.0,
            near: 0.05,
            ao: AmbientOcclusion {
                quality: trino_core::AoQuality::High,
                ..AmbientOcclusion::DEFAULT
            },
            fog: (10.0, 30.0),
            mask: false,
        };
        let b = u.bytes();
        let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!((f(0), f(1), f(2), f(3)), (640.0, 480.0, 320.0, 240.0));
        assert_eq!((f(4), f(5)), (415.0, 0.05));
        assert_eq!(u32::from_le_bytes(b[36..40].try_into().unwrap()), 32);
        assert_eq!((f(10), f(11)), (10.0, 30.0));
        assert_eq!(u32::from_le_bytes(b[48..52].try_into().unwrap()), 1);
        assert_eq!(u.ao_size(), (640, 480));
        let tall = AoUniform {
            size: (1921, 1081),
            ..u
        };
        assert_eq!(tall.scale(), 2);
        assert_eq!(tall.ao_size(), (961, 541));
    }

    /// `fs_apply_linear`'s sum against the exact encoded product, over every
    /// color up to white under every occlusion.
    #[test]
    fn the_linear_sum_is_near_the_encoded_product() {
        use trino_core::post::{decode, encode};
        let sum = |light: f32, ao: f32| {
            let [p, q] = EXACT_AT.map(|(a, b)| a + b * ao);
            let share = (decode(q * ao) - decode(p * ao)) / (decode(q) - decode(p));
            (decode(p * ao) - share * decode(p)).max(0.0) + share * light
        };
        let (mut worst, mut one_factor) = (0.0f32, 0.0f32);
        for ao in (0..=255).map(|v| v as f32 / 255.0) {
            for e in (0..=255).map(|v| v as f32 / 255.0) {
                let off = |light: f32| (encode(light) - e * ao).abs() * 255.0;
                worst = worst.max(off(sum(decode(e), ao)));
                one_factor = one_factor.max(off(decode(0.7 * ao) / decode(0.7) * decode(e)));
            }
        }
        println!("worst {worst}, by one factor {one_factor}");
        assert!(worst <= 4.0, "{worst}");
        assert!(one_factor > 6.0, "{one_factor}");
        for e in [0.0, 0.2, 1.0, 3.0] {
            assert!((sum(e, 1.0) - e).abs() < 1e-5, "open: as it was");
            assert_eq!(sum(e, 0.0), 0.0, "closed: black");
        }
    }
}
