//! Blending in linear light (issue #238, ADR 0068): the draws
//! [`trino_core::Renderer::set_linear_blend`] puts in linear light go
//! through twins of their pipelines whose fragments return *linear* color,
//! into a target whose blender works on linear values. Two ways to get
//! one:
//!
//! - **[`Route::View`]**: the picture's own 8-bit texture seen as sRGB. The
//!   blender decodes, mixes and encodes; nothing is copied. Every backend
//!   that can view a texture in another format (Vulkan, Metal, D3D12,
//!   WebGPU).
//! - **[`Route::Copy`]**: a second target of the picture's size. The run's
//!   first draw copies the picture in, the pass after the run copies it
//!   back. WebGL2, which can't change a texture's format, and the post
//!   stack's scene, whose `Rgba16Float` holds encoded values past 1 and has
//!   no sRGB view.
//!
//! Nothing here exists until a frame draws under it.

use super::{
    MSAA_SAMPLES, OFFSCREEN_FORMAT, SceneSources, gpu_tnl, linear, post, scene_pipelines,
    water_bgl, water_pipelines,
};

/// The picture's format, seen by a blender that works in linear light.
pub(super) const SRGB_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The sRGB curve on a fragment's color, extended past 1 (`decode3` of
/// post.wgsl).
const DECODE: &str = "
fn blend_decode(v: vec3<f32>) -> vec3<f32> {
    let c = max(v, vec3<f32>(0.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}
";

/// How a target's blends reach linear light.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Route {
    View,
    Copy,
}

/// The formats a picture can be seen in: its own, and sRGB where the
/// backend allows it.
pub(super) fn view_formats(views: bool) -> &'static [wgpu::TextureFormat] {
    if views { &[SRGB_FORMAT] } else { &[] }
}

/// `TRINO_LINEAR_BLEND=copy`: act as a backend with no sRGB views, to look
/// at (and measure) WebGL2's route on another one.
pub(super) fn copies_forced() -> bool {
    matches!(std::env::var("TRINO_LINEAR_BLEND").as_deref(), Ok("copy"))
}

/// `source` with every fragment entry point returning linear color: each
/// one becomes a plain function, called by an entry point of its old name
/// that decodes what it returns. The shading is the same code, so a twin
/// can't drift from what it mirrors.
pub(crate) fn twin(source: &str) -> String {
    const HEAD: &str = "@fragment\nfn ";
    const TAIL: &str = ") -> @location(0) vec4<f32> {";
    let mut out = String::with_capacity(source.len() + 2048);
    let mut entries = String::new();
    let mut rest = source;
    while let Some(at) = rest.find(HEAD) {
        out.push_str(&rest[..at]);
        rest = &rest[at + HEAD.len()..];
        let open = rest.find('(').expect("an entry point's arguments");
        let close = rest.find(TAIL).expect("an entry point returns one color");
        let (name, args) = (&rest[..open], &rest[open + 1..close]);
        let arg = args.split(':').next().unwrap_or_default().trim();
        debug_assert!(!args.contains([',', '@']), "{name}: one plain argument");
        out.push_str(&format!("fn {name}_encoded({args}) -> vec4<f32> {{"));
        entries.push_str(&format!(
            "\n{HEAD}{name}({args}{TAIL}\n    let c = {name}_encoded({arg});\n    \
             return vec4<f32>(blend_decode(c.rgb), c.a);\n}}\n"
        ));
        rest = &rest[close + TAIL.len()..];
    }
    out.push_str(rest);
    out + DECODE + &entries
}

/// The two copies' module (`ms`: from a multisampled target, each sample by
/// itself).
pub(crate) fn copy_wgsl(ms: bool) -> String {
    let source = include_str!("blend.wgsl").to_string() + DECODE;
    if !ms {
        return source;
    }
    source
        .replace("texture_2d<f32>", "texture_multisampled_2d<f32>")
        .replace(
            "(@builtin(position) at: vec4<f32>)",
            "(@builtin(position) at: vec4<f32>, @builtin(sample_index) s: u32)",
        )
        .replace("vec2<i32>(at.xy), 0)", "vec2<i32>(at.xy), s)")
}

/// The copy target of one size, format and sample count.
struct Between {
    size: (u32, u32),
    view: wgpu::TextureView,
}

/// The pipelines of one target's linear draws (its format and samples).
pub(super) struct BlendSet {
    /// [`scene_pipelines`]' twins, in its order.
    pub scene: [wgpu::RenderPipeline; super::SCENE_PIPES],
    /// The CPU path's water (per pixel, per vertex).
    pub water: [wgpu::RenderPipeline; 2],
    /// The GPU path's translucent, additive and water ones.
    pub mesh: Option<gpu_tnl::BlendPipes>,
    /// The linear-light tier's.
    pub linear: Option<linear::LinearPipes>,
    /// The copies, in and out (the copy route's).
    copies: Option<[wgpu::RenderPipeline; 2]>,
}

/// What a frame's linear draws need built.
#[derive(Clone, Copy)]
pub(super) struct Needs<'a> {
    pub hdr: bool,
    pub ms: bool,
    pub route: Route,
    /// The GPU T&L path has draws among them.
    pub mesh: Option<&'a gpu_tnl::MeshSource>,
    /// The linear-light tier has.
    pub linear: Option<&'a linear::LinearGpu>,
}

pub(super) struct LinearBlendGpu {
    sources: SceneSources,
    /// Groups 0..2 of the water's layout and its single-sampled group 3.
    water: ([wgpu::BindGroupLayout; 3], wgpu::BindGroupLayout),
    webgl2: bool,
    /// By HDR, then multisampled.
    sets: [[Option<BlendSet>; 2]; 2],
    between: [[Option<Between>; 2]; 2],
    /// The copies' layouts, single and multisampled.
    copy_bgl: [Option<wgpu::BindGroupLayout>; 2],
}

fn module(device: &wgpu::Device, label: &str, source: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

/// The scene module's twin as WebGL2 or the others read it.
pub(crate) fn scene_wgsl(webgl2: bool) -> String {
    if webgl2 {
        twin(&super::depth_as_float(super::SCENE_WGSL))
    } else {
        twin(super::SCENE_WGSL)
    }
}

impl LinearBlendGpu {
    pub fn new(
        device: &wgpu::Device,
        sources: &SceneSources,
        water: (&[wgpu::BindGroupLayout; 3], &wgpu::BindGroupLayout),
        webgl2: bool,
    ) -> LinearBlendGpu {
        LinearBlendGpu {
            sources: SceneSources {
                shader: module(device, "shaders.wgsl (linear blend)", scene_wgsl(webgl2)),
                ..sources.clone()
            },
            water: (water.0.clone(), water.1.clone()),
            webgl2,
            sets: Default::default(),
            between: Default::default(),
            copy_bgl: Default::default(),
        }
    }

    pub fn set(&self, hdr: bool, ms: bool) -> Option<&BlendSet> {
        self.sets[hdr as usize][ms as usize].as_ref()
    }

    /// Bytes of the copy targets.
    pub fn bytes(&self) -> u64 {
        let of = |b: &Option<Between>, texel: u64| {
            b.as_ref()
                .map_or(0, |b| u64::from(b.size.0) * u64::from(b.size.1) * texel)
        };
        let ms = u64::from(MSAA_SAMPLES);
        let [[a, b], [c, d]] = &self.between;
        of(a, 4) + of(b, 4 * ms) + of(c, 8) + of(d, 8 * ms)
    }

    /// Build what is missing of a target's set.
    pub fn ensure(&mut self, device: &wgpu::Device, needs: Needs<'_>) {
        let Needs { hdr, ms, .. } = needs;
        let format = if hdr { post::HDR_FORMAT } else { SRGB_FORMAT };
        let samples = if ms { MSAA_SAMPLES } else { 1 };
        let set = self.sets[hdr as usize][ms as usize].get_or_insert_with(|| {
            let ([g0, g1, g2], single) = &self.water;
            let water = if ms {
                let source =
                    super::SCENE_WGSL.replace("texture_depth_2d", "texture_depth_multisampled_2d");
                let shader = module(device, "trino-shaders-ms-water-linear", twin(&source));
                let bgl = water_bgl(device, true, false);
                water_pipelines(device, &shader, [g0, g1, g2, &bgl], samples, format)
            } else {
                water_pipelines(
                    device,
                    &self.sources.shader,
                    [g0, g1, g2, single],
                    samples,
                    format,
                )
            };
            BlendSet {
                scene: scene_pipelines(device, &self.sources, samples, format),
                water,
                mesh: None,
                linear: None,
                copies: None,
            }
        });
        if let (None, Some(src)) = (&set.mesh, needs.mesh) {
            set.mesh = Some(gpu_tnl::blend_pipelines(device, src, samples, format));
        }
        if let (None, Some(l)) = (&set.linear, needs.linear) {
            set.linear = Some(l.blend_pipes(device, format, samples, self.webgl2));
        }
        if set.copies.is_none() && needs.route == Route::Copy {
            let bgl = self.copy_bgl[ms as usize].get_or_insert_with(|| copy_layout(device, ms));
            let back = if hdr {
                post::HDR_FORMAT
            } else {
                OFFSCREEN_FORMAT
            };
            set.copies = Some(copy_pipelines(device, bgl, ms, [format, back]));
        }
    }

    /// The copy route's target for a picture of `size` (its whole texture),
    /// made again when the size changed.
    pub fn between(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        hdr: bool,
        ms: bool,
    ) -> wgpu::TextureView {
        let slot = &mut self.between[hdr as usize][ms as usize];
        if let Some(b) = slot.as_ref().filter(|b| b.size == size) {
            return b.view.clone();
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-linear-blend"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: if ms { MSAA_SAMPLES } else { 1 },
            dimension: wgpu::TextureDimension::D2,
            format: if hdr { post::HDR_FORMAT } else { SRGB_FORMAT },
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        *slot = Some(Between {
            size,
            view: view.clone(),
        });
        view
    }

    /// The draw that copies `from`: into the linear target, or (`back`) out
    /// of it.
    pub fn copy(
        &self,
        device: &wgpu::Device,
        from: &wgpu::TextureView,
        (hdr, ms): (bool, bool),
        back: bool,
    ) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup)> {
        let pipe = self.set(hdr, ms)?.copies.as_ref()?[back as usize].clone();
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-linear-blend-copy"),
            layout: self.copy_bgl[ms as usize].as_ref()?,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(from),
            }],
        });
        Some((pipe, bg))
    }
}

fn copy_layout(device: &wgpu::Device, ms: bool) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-linear-blend-copy-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: ms,
            },
            count: None,
        }],
    })
}

/// The copies into the linear target and back, for the formats they write.
fn copy_pipelines(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    ms: bool,
    [linear, back]: [wgpu::TextureFormat; 2],
) -> [wgpu::RenderPipeline; 2] {
    let shader = module(device, "blend.wgsl", copy_wgsl(ms));
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("trino-linear-blend-copy-layout"),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    [("fs_to_linear", linear), ("fs_to_encoded", back)].map(|(fs, format)| {
        super::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-linear-blend-copy"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_copy"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                // The scene pass's depth, left alone.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: if ms { MSAA_SAMPLES } else { 1 },
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every entry point keeps its name and gains a decoded color; nothing
    /// else of the source moves.
    #[test]
    fn a_twin_renames_the_entry_points_and_keeps_the_rest() {
        let src = "fn a() {}\n@fragment\nfn fs_x(in: Out) -> @location(0) vec4<f32> {\n    \
                   if in.a < 0.5 { discard; }\n    return in.c;\n}\nfn b() {}\n";
        let t = twin(src);
        assert!(
            t.starts_with("fn a() {}\nfn fs_x_encoded(in: Out) -> vec4<f32> {\n    if in.a < 0.5")
        );
        assert!(t.contains("return in.c;\n}\nfn b() {}\n"));
        assert!(t.contains("@fragment\nfn fs_x(in: Out) -> @location(0) vec4<f32> {"));
        assert!(t.contains("let c = fs_x_encoded(in);"));
        let count = |s: &str| s.matches("@fragment").count();
        for s in [
            super::super::SCENE_WGSL,
            gpu_tnl::MESH_WGSL,
            gpu_tnl::MESH_WATER_WGSL,
        ] {
            assert_eq!(count(&twin(s)), count(s));
            assert_eq!(twin(s).matches("blend_decode(c.rgb)").count(), count(s));
        }
    }
}
