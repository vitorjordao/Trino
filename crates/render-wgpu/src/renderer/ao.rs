//! Screen-space ambient occlusion: the PC native tier of
//! [`trino_core::ao`] (ADR 0014). `ao.wgsl` has the passes; this module
//! owns their pipelines, the two R8 occlusion targets and the encoding.
//!
//! With MSAA only one pass reads the multisampled depth: it copies every
//! pixel's first sample into a single-sampled R32Float of the picture's
//! size, which the other passes read as the depth (ADR 0137).
//!
//! Built on the first frame that needs it (most renderers never do: the
//! console profiles, thumbnails, games without AO), and its targets again
//! after a resize. The copy's pipeline waits for the first occlusion that
//! reads one: the post stack builds its occlusion pass with or without AO.

use trino_core::AmbientOcclusion;

const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The single-sampled copy of a multisampled depth.
const COPY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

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
/// buffer they were made for). Sized by that depth, drawn at most that:
/// dynamic resolution's frames use their top-left corner.
struct Targets {
    raw: wgpu::TextureView,
    tmp: wgpu::TextureView,
    /// Reads the depth and `raw` (the horizontal blur and the composite) /
    /// `tmp` (the AO pass, which reads no occlusion, and the vertical blur).
    from_raw: wgpu::BindGroup,
    from_tmp: wgpu::BindGroup,
    /// MSAA only.
    copy: Option<Copied>,
}

/// The multisampled depth's copy, of the depth's size.
struct Copied {
    view: wgpu::TextureView,
    /// Reads the depth target: the pass that fills `view`.
    fill: wgpu::BindGroup,
}

/// MSAA only: the pass that copies the multisampled depth. One for the
/// renderer, shared by every [`AoPass`] of a multisampled depth.
pub(super) struct DepthCopy {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl DepthCopy {
    pub(super) fn new(device: &wgpu::Device) -> DepthCopy {
        // The one layout with a multisampled texture.
        let mut entry = texture_entry(1, wgpu::TextureSampleType::Depth);
        if let wgpu::BindingType::Texture { multisampled, .. } = &mut entry.ty {
            *multisampled = true;
        }
        let bgl = layout(device, &[entry]);
        let shader = super::blend::module(device, "trino-ao (depth copy)", copy_wgsl());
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
        }
    }
}

/// The occlusion targets over a depth of `full` pixels: they hold whatever a
/// frame drawn in that depth computes, so a step of dynamic resolution
/// allocates nothing. Its frames no taller than [`HALF_RES_ABOVE`] compute
/// the occlusion at full resolution, which half of a taller depth may not
/// hold. `upscale::scene_size` rounds each side on its own, hence the lines
/// and the pixels to spare.
fn targets_size(full: (u32, u32)) -> (u32, u32) {
    let (w, h) = full;
    if h <= HALF_RES_ABOVE {
        return full;
    }
    let short = (w * (HALF_RES_ABOVE + 4)).div_ceil(h) + 3;
    (
        w.div_ceil(2).max(short.min(w)),
        h.div_ceil(2).max(HALF_RES_ABOVE),
    )
}

/// `source` with `from` replaced: it must be there.
fn swap(source: String, from: &str, to: &str) -> String {
    assert!(source.contains(from), "ao.wgsl lost `{from}`");
    source.replace(from, to)
}

/// `ao.wgsl` for the depth the gather, the blur and the composite read: the
/// single-sampled depth target, or with MSAA the copy of the multisampled
/// one.
pub(crate) fn wgsl(multisampled: bool, webgl2: bool) -> String {
    let source = include_str!("ao.wgsl");
    if multisampled {
        let s = swap(source.to_string(), "texture_depth_2d", "texture_2d<f32>");
        swap(
            s,
            "return textureLoad(t_depth, p, 0);",
            "return textureLoad(t_depth, p, 0).r;",
        )
    } else if webgl2 {
        super::depth_as_float(source)
    } else {
        source.to_string()
    }
}

/// The module of the pass that copies a multisampled depth (`fs_depth`).
pub(crate) fn copy_wgsl() -> String {
    let mut s = swap(
        include_str!("ao.wgsl").to_string(),
        "texture_depth_2d",
        "texture_depth_multisampled_2d",
    );
    s.push_str(
        "
// The first sample, the one the passes read before (ADR 0137).
@fragment
fn fs_depth(in: FullOut) -> @location(0) vec4<f32> {
    return vec4<f32>(load_depth(vec2<i32>(in.clip.xy)), 0.0, 0.0, 1.0);
}
",
    );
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
fn texture_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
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

/// What the gather, the blur and the composite read: the depth (with MSAA
/// its copy) and the occlusion.
fn read_layout(device: &wgpu::Device, multisampled: bool, webgl2: bool) -> wgpu::BindGroupLayout {
    let depth = match multisampled {
        true => FLOAT,
        false => super::depth_sample_type(webgl2),
    };
    let mut entries = vec![texture_entry(1, depth), texture_entry(2, FLOAT)];
    // WebGL2 reads the depth through a nearest sampler (`depth_as_float`).
    if webgl2 {
        entries.push(super::nearest_sampler_entry(super::NEAREST_DEPTH_BINDING.1));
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
    let bgl = read_layout(device, multisampled, webgl2);
    let source = linear_wgsl(multisampled, webgl2);
    let shader = super::blend::module(device, "trino-ao (linear scene)", source);
    [
        ("fs_apply_linear", Some(ADD_AND_KEEP)),
        ("fs_mask_linear", None),
    ]
    .map(|(entry, blend)| pipeline(device, &shader, &bgl, entry, entry, format, blend))
}

pub(super) struct AoPass {
    /// [`read_layout`]'s.
    bgl: wgpu::BindGroupLayout,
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
        let bgl = read_layout(device, multisampled, webgl2);
        let pass = |label: &str, entry: &str, format, blend| {
            pipeline(device, &shader, &bgl, label, entry, format, blend)
        };
        let (ao, blur_h, blur_v) = (
            pass("trino-ao", "fs_ao", AO_FORMAT, None),
            pass("trino-ao-blur-h", "fs_blur_h", AO_FORMAT, None),
            pass("trino-ao-blur-v", "fs_blur_v", AO_FORMAT, None),
        );
        let apply = pass("trino-ao-apply", "fs_apply", color_format, Some(MULTIPLY));
        let mask = pass("trino-ao-mask", "fs_mask", color_format, None);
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
        let copy = self.targets.as_ref().and_then(|t| t.copy.as_ref());
        copy.map_or(0, |c| super::memory::view_bytes(&c.view))
    }

    pub(super) fn bytes(&self) -> u64 {
        let of = super::memory::view_bytes;
        let both = |t: &Targets| of(&t.raw) + of(&t.tmp);
        self.targets.as_ref().map_or(0, both) + self.copy_bytes()
    }

    /// The targets over `depth`, made once for it ([`Self::invalidate`]
    /// drops them). `copy`: the depth is multisampled.
    fn targets(
        &mut self,
        device: &wgpu::Device,
        copy: Option<&DepthCopy>,
        depth: &wgpu::TextureView,
    ) {
        if self.targets.is_some() {
            return;
        }
        let full = (depth.texture().width(), depth.texture().height());
        let size = targets_size(full);
        let target = |label, size: (u32, u32), format| {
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
        let raw = target("trino-ao-raw", size, AO_FORMAT);
        let tmp = target("trino-ao-tmp", size, AO_FORMAT);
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
        let copy = copy.map(|c| Copied {
            view: target("trino-ao-depth", full, COPY_FORMAT),
            fill: group(&c.bgl, &[texture(1, depth)]),
        });
        // What the passes read as the depth.
        let read = copy.as_ref().map_or(depth, |c| &c.view);
        let from_raw = group(&self.bgl, &[texture(1, read), texture(2, &raw)]);
        let from_tmp = group(&self.bgl, &[texture(1, read), texture(2, &tmp)]);
        self.targets = Some(Targets {
            raw,
            tmp,
            from_raw,
            from_tmp,
            copy,
        });
    }

    /// Record the passes: with MSAA the depth's copy first; occlusion from
    /// `depth`, the two blurs, then the composite into `color` (multiplied,
    /// or replaced by the mask).
    /// `linear`: the scene holds linear light. `shared`: the renderer's
    /// [`DepthCopy`], built here by the first occlusion that reads one.
    /// Returns the bytes uploaded.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        shared: &mut Option<DepthCopy>,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        linear: bool,
        params: &AoUniform,
        zone: super::gpu_zones::Mark<'_>,
    ) -> u32 {
        let ao_size = params.ao_size();
        let depth_copy = self
            .kind
            .0
            .then(|| &*shared.get_or_insert_with(|| DepthCopy::new(device)));
        self.targets(device, depth_copy, depth);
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
        if let (Some(c), Some(copied)) = (depth_copy, &t.copy) {
            zone(encoder, "ao depth");
            let whole = (wgpu::LoadOp::Clear(wgpu::Color::WHITE), params.size);
            run(encoder, &c.pipeline, &copied.fill, &copied.view, whole);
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
        run(encoder, composite, &t.from_raw, color, load);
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

    /// Every step of dynamic resolution's range fits the targets made for
    /// its top, whatever the side it rounds.
    #[test]
    fn the_targets_hold_every_step_of_dynamic_resolution() {
        use crate::renderer::upscale::scene_size;
        let pictures = [
            (640, 360),
            (800, 600),
            (1280, 720),
            (1280, 960),
            (1920, 1080),
            (1921, 1081),
            (2560, 1440),
            (3440, 1440),
            (1080, 2400),
            (4096, 600),
        ];
        for picture in pictures {
            for top in [0.75f32, 1.0, 1.25, 2.0] {
                let extent = scene_size(picture, top, 8192);
                let have = targets_size(extent);
                assert!(have.0 <= extent.0 && have.1 <= extent.1, "{extent:?}");
                for step in 250..=(top * 1000.0) as u32 {
                    let size = scene_size(picture, step as f32 / 1000.0, 8192);
                    let u = AoUniform {
                        size,
                        focal: 1.0,
                        near: 0.05,
                        ao: AmbientOcclusion::DEFAULT,
                        fog: (0.0, 0.0),
                        mask: false,
                    };
                    let want = u.ao_size();
                    assert!(
                        want.0 <= have.0 && want.1 <= have.1,
                        "{picture:?} up to {top}, step {step}: {want:?} in {have:?}"
                    );
                }
            }
        }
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
