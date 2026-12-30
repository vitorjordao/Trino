//! Blending in linear light (issue #238, ADR 0068): the draws
//! [`trino_core::Renderer::set_linear_blend`] puts in linear light go
//! through twins of their pipelines whose fragments return *linear* color,
//! into a target whose blender works on linear values. Three ways to get
//! one:
//!
//! - **The post stack's scene, under `LinearBlend::scene`**, is one: its
//!   `Rgba16Float` holds linear light from its clear to the composite, so
//!   *every* draw into it goes through a twin, the opaque ones too, and
//!   nothing is copied. The full-screen effects over it (shadow map,
//!   atmosphere) compute their encoded sums in the shader, reading one
//!   scene color and writing the other ([`over_wgsl`]); the occlusion
//!   multiplies it where it lies (`ao::linear_wgsl`).
//! - **[`Route::View`]**: the picture's own 8-bit texture seen as sRGB. The
//!   blender decodes, mixes and encodes; nothing is copied. Every backend
//!   that can view a texture in another format (Vulkan, Metal, D3D12,
//!   WebGPU).
//! - **[`Route::Copy`]**: a second target of the picture's size. The run's
//!   first draw copies the picture in, the pass after the run copies it
//!   back. WebGL2, which can't change a texture's format, and a post
//!   stack's scene of encoded values (`scene` off) with linear 2D or text
//!   under its last 3D draw.
//!
//! Nothing here exists until a frame draws under it.

use std::sync::{Arc, OnceLock};

use super::family::{self, Family, Filler};
use super::{
    MSAA_SAMPLES, OFFSCREEN_FORMAT, SceneSources, gpu_tnl, linear, post, scene_pipelines, shadow,
    water_bgl, water_pipelines,
};

/// The picture's format, seen by a blender that works in linear light.
pub(super) const SRGB_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The sRGB curve on a fragment's color, extended past 1 (`decode3` of
/// post.wgsl).
pub(super) const DECODE: &str = "
fn blend_decode(v: vec3<f32>) -> vec3<f32> {
    let c = max(v, vec3<f32>(0.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}
";

/// Linear light back to the encoded values, past 1 too (`encode3` of
/// post.wgsl).
const ENCODE: &str = "
fn blend_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3<f32>(0.0));
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}
";

/// Blob and planar shadows over linear light (`shadow::ShadowPipes::linear`).
/// Their strengths are shares of the *encoded* color, which no fixed
/// blender can take from a linear one: `shadow_share` gives the light the
/// shadow adds and the share of the receiver's it keeps, so that a receiver
/// shown at `SHADOW_AT` gets the encoded sum exactly.
pub(super) const SHADOW_SHARE: &str = "
const SHADOW_AT: f32 = 0.7;

fn shadow_share(rgb: vec3<f32>, a: f32) -> vec4<f32> {
    let add = blend_decode(rgb * a);
    let kept = blend_decode(vec3<f32>(SHADOW_AT * (1.0 - a)) + rgb * a) - add;
    return vec4<f32>(add, dot(kept, vec3<f32>(1.0 / 3.0)) / blend_decode(vec3<f32>(SHADOW_AT)).r);
}
";

/// The shadows' entry points over it.
const SHADOWS: &str = "
@fragment
fn fs_shadow_linear(in: TriOut) -> @location(0) vec4<f32> {
    let c = fs_shadow_encoded(in);
    let s = shadow_share(c.rgb, c.a);
    return vec4<f32>(s.rgb, 1.0 - s.a);
}

@fragment
fn fs_shadow_mark_linear(in: TriOut) -> @location(0) vec4<f32> {
    let a = 1.0 - fs_shadow_mark_encoded(in).a;
    return vec4<f32>(0.0, 0.0, 0.0, shadow_share(in.color.rgb, a).a);
}

@fragment
fn fs_shadow_apply_linear(in: TriOut) -> @location(0) vec4<f32> {
    // The blender takes 1 - the marked share of this.
    let s = shadow_share(in.color.rgb, in.color.a);
    return vec4<f32>(s.rgb / max(1.0 - s.a, 1e-4), 1.0);
}
";

/// The sum an effect's pipeline would ask of the blender.
#[derive(Clone, Copy)]
pub(super) enum Sum {
    /// `src · a + dst · (1 - a)` (the shadow map).
    Alpha,
    /// `src + dst · (1 - a)` (the atmosphere).
    Premultiplied,
}

/// The effect `source` with, for each of `entries` (its fragment entry
/// point, the new one's name, the sum), an entry point that reads the scene
/// under it from group 1 and returns the sum itself: worked out on encoded
/// values, as the blender did, and decoded. What the effect discards keeps
/// the scene's color. The rest of the module is the same code.
pub(super) fn over_wgsl(source: &str, entries: &[(&str, &str, Sum)]) -> String {
    let mut out = source.to_string();
    out.push_str("\n@group(1) @binding(0) var t_under: texture_2d<f32>;\n");
    out.push_str(DECODE);
    out.push_str(ENCODE);
    for (entry, name, sum) in entries {
        let head = format!("@fragment\nfn {entry}(in: FullOut) -> @location(0) vec4<f32> {{");
        let at = source.find(&head).expect("an effect's entry point");
        let body = &source[at + head.len()..];
        let body = &body[..body.find("\n}\n").expect("its end") + 3];
        let rgb = match sum {
            Sum::Alpha => "c.rgb * c.a + e * (1.0 - c.a)",
            Sum::Premultiplied => "c.rgb + e * (1.0 - c.a)",
        };
        out.push_str(&format!(
            "\nfn {name}_src(in: FullOut) -> vec4<f32> {{{}\n\
             @fragment\nfn {name}(in: FullOut) -> @location(0) vec4<f32> {{\n    \
             let under = textureLoad(t_under, vec2<i32>(in.clip.xy), 0);\n    \
             let c = {name}_src(in);\n    \
             let e = blend_encode(under.rgb);\n    \
             return vec4<f32>(blend_decode({rgb}), under.a);\n}}\n",
            body.replace("discard;", "return vec4<f32>(0.0);"),
        ));
    }
    out
}

/// A full-screen effect over a scene of linear light: its pipeline
/// (`entry` of an [`over_wgsl`] module), drawn with the effect's own group 0
/// and the scene under it.
pub(super) struct Over {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
}

impl Over {
    pub fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        entry: &str,
        group0: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Over {
        let bgl = copy_layout(device, false);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-over-layout"),
            bind_group_layouts: &[Some(group0), Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = super::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some(entry),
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
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        );
        Over { pipeline, bgl }
    }

    /// Record it over the `area` corner of the scene: read from `from`,
    /// written to `to` (`SceneTargets::turn`).
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        group0: &wgpu::BindGroup,
        (from, to): (&wgpu::TextureView, &wgpu::TextureView),
        area: (u32, u32),
    ) {
        let under = texture_group(device, &self.bgl, from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("trino-over-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: to,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group0, &[]);
        pass.set_bind_group(1, &under, &[]);
        pass.draw(0..3, 0..1);
    }
}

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
/// can't drift from what it mirrors. A multiply draw's (`mul_mix`) are the
/// factors of the frame already: its color is decoded before white is mixed
/// into it.
pub(crate) fn twin(source: &str) -> String {
    const HEAD: &str = "@fragment\nfn ";
    const TAIL: &str = ") -> @location(0) vec4<f32> {";
    const FACTOR: &str = "let by = min(c.rgb, vec3<f32>(1.0));";
    let source = source.replace(FACTOR, "let by = blend_decode(min(c.rgb, vec3<f32>(1.0)));");
    let mut out = String::with_capacity(source.len() + 2048);
    let mut entries = String::new();
    let mut rest = source.as_str();
    while let Some(at) = rest.find(HEAD) {
        out.push_str(&rest[..at]);
        rest = &rest[at + HEAD.len()..];
        let open = rest.find('(').expect("an entry point's arguments");
        let close = rest.find(TAIL).expect("an entry point returns one color");
        let (name, args) = (&rest[..open], &rest[open + 1..close]);
        let arg = args.split(':').next().unwrap_or_default().trim();
        debug_assert!(!args.contains([',', '@']), "{name}: one plain argument");
        out.push_str(&format!("fn {name}_encoded({args}) -> vec4<f32> {{"));
        let ret = if name.ends_with("_mul") {
            "c"
        } else {
            "vec4<f32>(blend_decode(c.rgb), c.a)"
        };
        entries.push_str(&format!(
            "\n{HEAD}{name}({args}{TAIL}\n    let c = {name}_encoded({arg});\n    \
             return {ret};\n}}\n"
        ));
        rest = &rest[close + TAIL.len()..];
    }
    out.push_str(rest);
    out + DECODE + &entries
}

/// The two copies' module (`ms`: from a multisampled target, each sample by
/// itself).
pub(crate) fn copy_wgsl(ms: bool) -> String {
    let source = include_str!("blend.wgsl").to_string() + DECODE + ENCODE;
    if ms { per_sample(&source) } else { source }
}

/// A full-screen `source` that reads `t_from` at the fragment's place, for
/// a multisampled one: each sample by itself.
pub(super) fn per_sample(source: &str) -> String {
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
    hdr: bool,
    /// Bytes of a pixel.
    texel: u64,
    ms: bool,
    view: wgpu::TextureView,
    /// Frames since a run went through it.
    idle: u32,
}

impl Between {
    fn bytes(&self) -> u64 {
        let texel = self.texel;
        let samples = if self.ms { u64::from(MSAA_SAMPLES) } else { 1 };
        u64::from(self.size.0) * u64::from(self.size.1) * texel * samples
    }
}

/// Frames a target of linear blending (a copy's, the scene's second color)
/// outlives its last use.
pub(super) const TARGET_IDLE: u32 = 30;

/// The twins every linear draw may need.
pub(crate) struct Base {
    /// [`scene_pipelines`]' twins, in its order.
    pub scene: Family<{ super::SCENE_PIPES }>,
    /// The CPU path's water (per pixel, per vertex).
    pub water: Family<{ super::WATER_PIPES }>,
}

/// The pipelines of one target's linear draws (its format and samples),
/// each part built by the first frame that needs it or by a precompile job.
#[derive(Default)]
pub(super) struct BlendSet {
    base: Option<Box<Base>>,
    /// The GPU path's translucent, additive and water ones.
    pub mesh: Option<gpu_tnl::BlendPipes>,
    /// The linear-light tier's, by [`linear::Terms`].
    pub linear: [Option<linear::LinearPipes>; linear::Terms::COUNT],
    /// The same with the lamps' shadows (`LinearGpu::shadowed`).
    pub lamps: [Option<linear::LinearPipes>; linear::Terms::COUNT],
    /// Blob and planar shadows over a scene of linear light.
    pub shadow: Option<shadow::ShadowPipes>,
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
    /// The linear-light tier has: what its frame compiles.
    pub linear: Option<(&'a linear::LinearSource, linear::Terms, bool)>,
    /// Blob or planar shadows are drawn over a scene of linear light.
    pub shadows: bool,
}

/// A part of a [`BlendSet`] a precompile job builds, by HDR and samples.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Part {
    Base,
    Mesh,
    Linear(linear::Terms, bool),
    Shadow,
    Copies,
}

/// A built [`Part`].
pub(crate) enum BuiltPart {
    Base(Box<Base>),
    Mesh(Box<gpu_tnl::BlendPipes>),
    Linear(linear::Terms, bool, Box<linear::LinearPipes>),
    Shadow(Box<shadow::ShadowPipes>),
    Copies([wgpu::RenderPipeline; 2]),
}

impl BuiltPart {
    /// The families in it (the workers fill them).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn families(&self) -> Vec<Filler> {
        match self {
            BuiltPart::Base(b) => vec![b.scene.filler(), b.water.filler()],
            BuiltPart::Mesh(p) => vec![p.filler()],
            BuiltPart::Linear(_, _, p) => p.families().into(),
            BuiltPart::Shadow(p) => vec![p.0.filler()],
            BuiltPart::Copies(_) => Vec::new(),
        }
    }
}

/// The format of a linear target (`float`: the float scene's).
pub(super) fn format(hdr: bool, float: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if hdr { float } else { SRGB_FORMAT }
}

/// What the twins are built from (a precompile job takes a copy).
#[derive(Clone)]
pub(crate) struct BlendSource {
    sources: SceneSources,
    /// Groups 0..2 of the water's layout and its single-sampled group 3.
    water: ([wgpu::BindGroupLayout; 3], wgpu::BindGroupLayout),
    webgl2: bool,
    /// The scene module's twin, parsed by the first that needs it.
    shader: Arc<OnceLock<wgpu::ShaderModule>>,
}

impl BlendSource {
    // (One thread on the Web, whose wgpu handles are not `Send`.)
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    pub fn new(
        sources: &SceneSources,
        water: (&[wgpu::BindGroupLayout; 3], &wgpu::BindGroupLayout),
        webgl2: bool,
    ) -> BlendSource {
        BlendSource {
            sources: sources.clone(),
            water: (water.0.clone(), water.1.clone()),
            webgl2,
            shader: Arc::default(),
        }
    }

    fn twins(&self, device: &wgpu::Device) -> SceneSources {
        let shader = self.shader.get_or_init(|| {
            module(
                device,
                "shaders.wgsl (linear blend)",
                scene_wgsl(self.webgl2),
            )
        });
        SceneSources {
            shader: shader.clone(),
            ..self.sources.clone()
        }
    }

    fn base(&self, device: &wgpu::Device, format: wgpu::TextureFormat, ms: bool) -> Base {
        let samples = samples(ms);
        let sources = self.twins(device);
        let ([g0, g1, g2], single) = &self.water;
        let water = if ms {
            let source =
                super::SCENE_WGSL.replace("texture_depth_2d", "texture_depth_multisampled_2d");
            let shader = module(device, "trino-shaders-ms-water-linear", twin(&source));
            let bgl = water_bgl(device, true, false);
            water_pipelines(device, &shader, [g0, g1, g2, &bgl], samples, format)
        } else {
            let groups = [g0, g1, g2, single];
            water_pipelines(device, &sources.shader, groups, samples, format)
        };
        Base {
            scene: scene_pipelines(device, &sources, samples, format),
            water,
        }
    }

    /// Build one part for a target (`hdr`, `ms`), whose float scenes are in
    /// `float`. `mesh` and `linear`: for the parts that are built from them.
    pub fn build(
        &self,
        device: &wgpu::Device,
        part: Part,
        (hdr, ms): (bool, bool),
        float: wgpu::TextureFormat,
        mesh: impl FnOnce() -> gpu_tnl::MeshSource,
        linear: Option<&linear::LinearSource>,
    ) -> BuiltPart {
        let format = format(hdr, float);
        match part {
            Part::Base => BuiltPart::Base(Box::new(self.base(device, format, ms))),
            Part::Mesh => BuiltPart::Mesh(Box::new(gpu_tnl::blend_pipelines(
                device,
                &mesh(),
                samples(ms),
                format,
                hdr,
            ))),
            Part::Linear(terms, lamps) => {
                let v = linear::Variant {
                    terms,
                    lamps,
                    hdr,
                    ms,
                };
                let src = linear.expect("asked for with the linear tier's");
                BuiltPart::Linear(terms, lamps, Box::new(src.blend_pipes(device, v, float)))
            }
            Part::Shadow => BuiltPart::Shadow(Box::new(shadow::ShadowPipes::linear(
                device,
                &self.twins(device),
                samples(ms),
                format,
            ))),
            Part::Copies => {
                let back = if hdr { float } else { OFFSCREEN_FORMAT };
                let bgl = copy_layout(device, ms);
                BuiltPart::Copies(copy_pipelines(device, &bgl, ms, [format, back]))
            }
        }
    }
}

fn samples(ms: bool) -> u32 {
    if ms { MSAA_SAMPLES } else { 1 }
}

impl BlendSet {
    pub fn base(&self) -> &Base {
        self.base.as_deref().expect("built before a linear pass")
    }

    pub fn has(&self, part: Part) -> bool {
        match part {
            Part::Base => self.base.is_some(),
            Part::Mesh => self.mesh.is_some(),
            Part::Linear(t, false) => self.linear[t as usize].is_some(),
            Part::Linear(t, true) => self.lamps[t as usize].is_some(),
            Part::Shadow => self.shadow.is_some(),
            Part::Copies => self.copies.is_some(),
        }
    }

    /// The families of `part`, once it is there.
    pub fn families(&self, part: Part) -> Vec<Filler> {
        let linear = |of: &Option<linear::LinearPipes>| {
            of.as_ref().map_or_else(Vec::new, |p| p.families().into())
        };
        match part {
            Part::Base => (self.base.as_ref())
                .map_or_else(Vec::new, |b| vec![b.scene.filler(), b.water.filler()]),
            Part::Mesh => self.mesh.iter().map(Family::filler).collect(),
            Part::Linear(t, false) => linear(&self.linear[t as usize]),
            Part::Linear(t, true) => linear(&self.lamps[t as usize]),
            Part::Shadow => self.shadow.iter().map(|s| s.0.filler()).collect(),
            Part::Copies => Vec::new(),
        }
    }

    /// Take a built part (what is there stays, and gains what it misses).
    pub fn install(&mut self, built: BuiltPart) {
        match built {
            BuiltPart::Base(p) => match &self.base {
                Some(b) => {
                    b.scene.adopt(&p.scene);
                    b.water.adopt(&p.water);
                }
                None => self.base = Some(p),
            },
            BuiltPart::Mesh(p) => family::keep(&mut self.mesh, *p),
            BuiltPart::Linear(t, lamps, p) => {
                let by = if lamps {
                    &mut self.lamps
                } else {
                    &mut self.linear
                };
                match &by[t as usize] {
                    Some(there) => there.adopt(&p),
                    None => by[t as usize] = Some(*p),
                }
            }
            BuiltPart::Shadow(p) => match &self.shadow {
                Some(there) => there.0.adopt(&p.0),
                None => self.shadow = Some(*p),
            },
            BuiltPart::Copies(p) => {
                self.copies.get_or_insert(p);
            }
        }
    }
}

pub(super) struct LinearBlendGpu {
    source: BlendSource,
    /// The float scene's format (`PcRenderer::set_float`).
    float: wgpu::TextureFormat,
    /// By HDR, then multisampled.
    sets: [[BlendSet; 2]; 2],
    between: Vec<Between>,
    /// Copy targets made so far (tests).
    pub made: u32,
    /// The copies' layouts, single and multisampled.
    copy_bgl: [OnceLock<wgpu::BindGroupLayout>; 2],
}

pub(super) fn module(device: &wgpu::Device, label: &str, source: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

/// The scene module's twin as WebGL2 or the others read it.
pub(crate) fn scene_wgsl(webgl2: bool) -> String {
    let twin = if webgl2 {
        twin(&super::depth_as_float(super::SCENE_WGSL))
    } else {
        twin(super::SCENE_WGSL)
    };
    twin + SHADOW_SHARE + SHADOWS
}

impl LinearBlendGpu {
    pub fn new(source: BlendSource, float: wgpu::TextureFormat) -> LinearBlendGpu {
        LinearBlendGpu {
            source,
            float,
            sets: Default::default(),
            between: Vec::new(),
            made: 0,
            copy_bgl: Default::default(),
        }
    }

    pub fn set(&self, hdr: bool, ms: bool) -> &BlendSet {
        &self.sets[hdr as usize][ms as usize]
    }

    pub fn source(&self) -> &BlendSource {
        &self.source
    }

    pub fn has(&self, part: Part, (hdr, ms): (bool, bool)) -> bool {
        self.set(hdr, ms).has(part)
    }

    /// [`BlendSet::install`] into a target's set.
    pub fn install(&mut self, (hdr, ms): (bool, bool), built: BuiltPart) {
        self.sets[hdr as usize][ms as usize].install(built);
    }

    pub fn release(&mut self) {
        self.between.clear();
    }

    /// Draw the float scenes in `float` from here on, with the pipelines in
    /// `parked` (built for it before, or none), which takes the ones of the
    /// format before.
    pub fn set_float(&mut self, float: wgpu::TextureFormat, parked: &mut [BlendSet; 2]) {
        self.float = float;
        std::mem::swap(&mut self.sets[1], parked);
        self.between.retain(|b| !b.hdr);
    }

    /// Bytes of the copy targets.
    pub fn bytes(&self) -> u64 {
        self.between.iter().map(Between::bytes).sum()
    }

    /// A frame begins: let go of the copy targets no recent one used (the
    /// blend was turned off, a size is gone).
    pub fn begin_frame(&mut self) {
        self.between.retain_mut(|b| {
            b.idle += 1;
            b.idle <= TARGET_IDLE
        });
    }

    /// The parts a target's set still misses for `needs`.
    pub fn missing(&self, needs: &Needs<'_>) -> Vec<Part> {
        let set = self.set(needs.hdr, needs.ms);
        let wanted = [
            Some(Part::Base),
            needs.mesh.map(|_| Part::Mesh),
            needs
                .linear
                .map(|(_, terms, lamps)| Part::Linear(terms, lamps)),
            needs.shadows.then_some(Part::Shadow),
            (needs.route == Route::Copy).then_some(Part::Copies),
        ];
        wanted
            .into_iter()
            .flatten()
            .filter(|p| !set.has(*p))
            .collect()
    }

    /// Build what is missing of a target's set.
    pub fn ensure(&mut self, device: &wgpu::Device, needs: Needs<'_>) {
        let target = (needs.hdr, needs.ms);
        for part in self.missing(&needs) {
            let mesh = || needs.mesh.expect("wanted with it").clone();
            let linear = needs.linear.map(|(src, ..)| src);
            let built = self
                .source
                .build(device, part, target, self.float, mesh, linear);
            self.install(target, built);
        }
    }

    /// The copy route's target for a picture of `size` (its whole texture).
    /// Kept by size: a frame may go through several (the scaled 3D, the
    /// picture, its render targets).
    pub fn between(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        hdr: bool,
        ms: bool,
    ) -> wgpu::TextureView {
        let same = |b: &&mut Between| (b.size, b.hdr, b.ms) == (size, hdr, ms);
        if let Some(b) = self.between.iter_mut().find(same) {
            b.idle = 0;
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
            format: if hdr { self.float } else { SRGB_FORMAT },
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.made += 1;
        self.between.push(Between {
            size,
            hdr,
            texel: if hdr { post::texel(self.float) } else { 4 },
            ms,
            view: view.clone(),
            idle: 0,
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
        let pipe = self.set(hdr, ms).copies.as_ref()?[back as usize].clone();
        let bgl = self.copy_bgl[ms as usize].get_or_init(|| copy_layout(device, ms));
        Some((pipe, texture_group(device, bgl, from)))
    }
}

/// `from` bound alone, for a [`copy_layout`].
pub(super) fn texture_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    from: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-linear-blend-copy"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(from),
        }],
    })
}

pub(super) fn copy_layout(device: &wgpu::Device, ms: bool) -> wgpu::BindGroupLayout {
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
        full_pipeline(
            device,
            &layout,
            (&shader, "vs_copy", fs),
            (format, None),
            ms,
        )
    })
}

/// A full-screen draw first in a scene pass, the pass's depth left alone.
pub(super) fn full_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    (shader, vs, fs): (&wgpu::ShaderModule, &str, &str),
    (format, blend): (wgpu::TextureFormat, Option<wgpu::BlendState>),
    ms: bool,
) -> wgpu::RenderPipeline {
    super::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some(fs),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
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
            // (A multiply draw's color is decoded inside `mul_mix`, once.)
            let muls = s.matches("_mul(in: ").count();
            assert_eq!(
                twin(s).matches("blend_decode(c.rgb)").count(),
                count(s) - muls
            );
            let mixes = s.matches("fn mul_mix(").count();
            assert_eq!(
                twin(s).matches("let by = blend_decode(").count(),
                mixes,
                "`mul_mix` moved"
            );
            assert_eq!(mixes, (muls > 0) as usize);
        }
    }
}
