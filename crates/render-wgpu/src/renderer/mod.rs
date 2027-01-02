//! wgpu 2D sprite renderer with an internal offscreen framebuffer.
//!
//! Two construction modes:
//! - [`PcRenderer::new_windowed`]: renders offscreen, then blits to the
//!   window surface with nearest-neighbor integer upscaling (letterboxed).
//! - [`PcRenderer::new_headless`]: offscreen only; tests read pixels back
//!   with [`PcRenderer::read_offscreen`]. This is also the path the editor
//!   viewport reuses in Fase 3 (render-to-texture).

mod affine;
mod ao;
mod atmosphere;
mod batch;
mod bench;
pub(crate) mod blend;
mod cascades;
mod cpu_tnl;
mod cut;
mod cvd;
pub(crate) mod debug_view;
mod depth_blit;
mod draw_report;
mod family;
mod gpu_timer;
mod gpu_tnl;
mod gpu_zones;
mod joints;
mod kept;
mod lamp_map;
mod layers;
mod lights;
mod linear;
mod memory;
mod palette;
pub use memory::{MemoryPolicy, MeshUpload, VideoMemory};
mod once;
mod paint;
pub(crate) mod pipes;
mod post;
pub use post::PostView;
mod precompile;
#[doc(hidden)]
pub use precompile::Hold as PrecompileHold;
mod runtime_textures;
mod see_through;
mod shadow;
mod shadow_map;
mod sky;
mod stereo;
mod sun_casters;
mod surface;
mod sway;
mod take_over;
mod toon;
mod tri2d;
pub use stereo::{FLIP_FRAMES as STEREO_FLIP_FRAMES, StereoView};
mod upscale;
mod water;

use family::{Family, Fill, Filler};
use std::collections::HashMap;
use std::sync::Arc;
use web_time::Instant;

use trino_core::dynamic_mesh::{DropReason, DroppedMesh};
use trino_core::lamp_shadow::LampMap;
use trino_core::palette::PaletteId;
use trino_core::render3d::TexWrap;
use trino_core::render3d::{
    Camera3, DEFAULT_LIGHT, Light, Mesh, MeshLayout, PcGpuReject, ScreenTri, SurfaceScratch,
    SurfaceVert, TnlContext, TnlScratch,
};
use trino_core::{
    AmbientOcclusion, AoSetting, AoTier, Caps, Color, DynamicMesh, FontId, FrameLimit, FrameStats,
    GlyphPose, Instance, LightList, LightTier, LocalLight, Mat34, Material, ModelId, ModelParams,
    Palette, QualitySettings, Renderer, Ripple, Screen, ShadowFrame, ShadowPlane, ShadowSetting,
    ShadowSettings, ShadowTier, SpriteId, SpriteParams, TexFilter, TextFx, TextParams, Transform3,
    Vec2, Vec3, Vertex2d, WaterState, WaterTier,
};

use crate::sim::SimProfile;
pub use ao::AoView;
use batch::{
    Cmd, INSTANCE_STRIDE, Segment, SpriteMode, TRI_VERTEX_STRIDE, TexKey, TriKind, TriVertex,
    build_segments, make_command,
};
pub use bench::{Bench, Calibration};
use cut::{Cut, Fading};
use cvd::CvdKind;
pub use palette::{PaletteArray, SurfVertex};
pub use shadow::ShadowView;

const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Debug)]
pub enum RendererError {
    NoAdapter(String),
    Device(String),
    Surface(String),
}

impl std::fmt::Display for RendererError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RendererError::NoAdapter(e) => write!(f, "no compatible GPU adapter: {e}"),
            RendererError::Device(e) => write!(f, "failed to open GPU device: {e}"),
            RendererError::Surface(e) => write!(f, "surface error: {e}"),
        }
    }
}

impl std::error::Error for RendererError {}

struct SpriteEntry {
    bind_group: wgpu::BindGroup,
    /// `bind_group` with the linear sampler, made by the first sprite drawn
    /// with [`trino_core::SpriteParams::filter`] bilinear.
    bilinear: std::sync::OnceLock<wgpu::BindGroup>,
    /// Kept for the 3D (wrapping) bind group, created on first 3D use.
    /// Level 0 only: what 2D draws and the console profiles sample.
    view: wgpu::TextureView,
    /// The whole mipmap chain, when the texture was uploaded with one
    /// (Bongo-Kart #178): what bilinear 3D draws sample on a target with
    /// [`Caps::mipmaps`].
    mip_view: Option<wgpu::TextureView>,
    size: (u32, u32),
    /// GPU bytes of the texture, and whether it is block-compressed
    /// ([`PcRenderer::sprite_memory`]).
    bytes: u64,
    compressed: bool,
    /// Some texel is below full alpha: on the CPU path a model drawn with
    /// it blends (back to front, no depth written).
    alpha: bool,
    /// Its alpha is a mask ([`SpriteAlpha::Cutout`]): the GPU path draws
    /// it with the cutout pipelines. A blending texture that isn't keeps
    /// its models on the CPU path where their triangles' order shows
    /// (`PcGpuReject::TextureAlpha`, [`see_through`]).
    cutout: bool,
    /// The count of all pixel writes at its last one: what a kept lamp map
    /// knows its holes by.
    rev: u64,
}

pub use trino_core::SpriteAlpha;

/// A block-compressed sprite format the renderer uploads as is
/// ([`PcRenderer::upload_sprite_compressed`]); 4×4 blocks in row-major
/// order. The PC bakes BC; the Web transcodes its KTX2 textures to
/// whichever of these the browser's GPU samples (issue #47).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressedFormat {
    /// 8 bytes a block: color with 1-bit alpha.
    Bc1,
    /// 16 bytes: BC1 color plus interpolated alpha.
    Bc3,
    /// 8 bytes: one channel, in red (a height, a mask; issue #365).
    Bc4,
    /// 16 bytes: two channels, in red and green (a normal map).
    Bc5,
    /// 16 bytes: RGBA.
    Bc7,
    /// 8 bytes: ETC2 color (phones; ETC1 blocks are ETC2 blocks).
    Etc2Rgb8,
    /// 16 bytes: ETC2 color plus EAC alpha.
    Etc2Rgba8,
    /// 16 bytes: ASTC 4×4 (RGBA).
    Astc4x4,
}

impl CompressedFormat {
    fn wgpu(self) -> wgpu::TextureFormat {
        // Unorm, like the RGBA8 sprites (`OFFSCREEN_FORMAT`): colors pass
        // through unconverted.
        match self {
            CompressedFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
            CompressedFormat::Bc3 => wgpu::TextureFormat::Bc3RgbaUnorm,
            CompressedFormat::Bc4 => wgpu::TextureFormat::Bc4RUnorm,
            CompressedFormat::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
            CompressedFormat::Bc7 => wgpu::TextureFormat::Bc7RgbaUnorm,
            CompressedFormat::Etc2Rgb8 => wgpu::TextureFormat::Etc2Rgb8Unorm,
            CompressedFormat::Etc2Rgba8 => wgpu::TextureFormat::Etc2Rgba8Unorm,
            CompressedFormat::Astc4x4 => wgpu::TextureFormat::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::Unorm,
            },
        }
    }

    pub fn block_bytes(self) -> u32 {
        match self {
            CompressedFormat::Bc1 | CompressedFormat::Bc4 | CompressedFormat::Etc2Rgb8 => 8,
            CompressedFormat::Bc3
            | CompressedFormat::Bc5
            | CompressedFormat::Bc7
            | CompressedFormat::Etc2Rgba8
            | CompressedFormat::Astc4x4 => 16,
        }
    }

    /// The device feature that samples it.
    pub fn feature(self) -> wgpu::Features {
        match self {
            f if f.is_bc() => wgpu::Features::TEXTURE_COMPRESSION_BC,
            CompressedFormat::Etc2Rgb8 | CompressedFormat::Etc2Rgba8 => {
                wgpu::Features::TEXTURE_COMPRESSION_ETC2
            }
            _ => wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        }
    }

    /// A BC format (the PC's; [`PcRenderer::set_bc`] gates them).
    pub fn is_bc(self) -> bool {
        matches!(
            self,
            CompressedFormat::Bc1
                | CompressedFormat::Bc3
                | CompressedFormat::Bc4
                | CompressedFormat::Bc5
                | CompressedFormat::Bc7
        )
    }
}

/// What the device behind a renderer can't do, by backend
/// ([`PcRenderer::new_canvas`] on WebGL2). Vulkan, Metal, DirectX 12 and
/// WebGPU have everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BackendLimits {
    /// wgpu's GL backend, in a browser or on a PC without a Vulkan driver:
    /// WebGL2's downlevel limits and no multisampled depth sampling (no
    /// MSAA).
    webgl2: bool,
    /// The adapter can't render or blend `Rgba16Float` (WebGL2 without
    /// `EXT_color_buffer_float`): the post stack runs over an 8-bit scene.
    no_float_targets: bool,
    /// Nor `Rg11b10Ufloat` ([`packed_renders`]).
    no_packed_targets: bool,
    /// A texture can't be viewed in another format (wgpu's GL backends):
    /// linear blending copies the picture instead (`blend.rs`).
    no_view_formats: bool,
}

/// The graphics API a browser renderer asks for ([`PcRenderer::new_canvas`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WebBackend {
    /// WebGPU when the browser gives an adapter, else WebGL2.
    #[default]
    Auto,
    WebGpu,
    WebGl2,
}

impl WebBackend {
    /// `auto`, `webgpu`, `webgl2` (`webgl` and `gl` too): the Web app's
    /// `?backend=` value.
    pub fn parse(s: &str) -> Option<WebBackend> {
        match s.to_ascii_lowercase().as_str() {
            "auto" | "" => Some(WebBackend::Auto),
            "webgpu" | "gpu" => Some(WebBackend::WebGpu),
            "webgl2" | "webgl" | "gl" => Some(WebBackend::WebGl2),
            _ => None,
        }
    }
}

/// The sprite textures a renderer holds ([`PcRenderer::sprite_memory`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpriteMemory {
    pub textures: u32,
    /// GPU bytes of every sprite texture.
    pub bytes: u64,
    /// Of those, the block-compressed ones.
    pub compressed: u32,
    pub compressed_bytes: u64,
}

struct SurfaceState {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// The present modes the surface offers (the frame limit picks one).
    modes: Vec<wgpu::PresentMode>,
}

/// A registered font: its glyph table (validated at upload) and the direct
/// index of its codepoints below 256.
struct FontEntry {
    table: Box<[u8]>,
    index: trino_core::text::GlyphIndex,
}

impl FontEntry {
    fn font(&self) -> trino_core::text::BitmapFont<'_> {
        trino_core::text::BitmapFont::parse(&self.table)
            .expect("validated on upload")
            .with_index(&self.index)
    }
}

/// What a run of plants is made of, as one number: its records, the box they
/// are quantized in and its model.
fn run_key(run: &trino_core::foliage::PlantRun<'_>, words: gpu_tnl::PlantWords) -> u64 {
    const PRIME: u64 = 0x9e37_79b9_7f4a_7c15;
    let (plants, min, max) = run.run.content();
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(PRIME).rotate_left(29);
    let mut lanes = [u64::from(run.model.0), PRIME, !PRIME, 1];
    for v in [min, max] {
        let bits = [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
        lanes = core::array::from_fn(|k| mix(lanes[k], u64::from(bits[k % 3])));
    }
    // What the draw writes into every instance: its light set, whether it
    // receives shadows, its palette. Another state, another buffer.
    let (a, b, palette) = words;
    for (i, v) in [a, b].into_iter().chain(palette).enumerate() {
        lanes[i & 3] = mix(lanes[i & 3], u64::from(v));
    }
    let (eights, rest) = plants.as_chunks::<8>();
    for (i, w) in eights.iter().enumerate() {
        lanes[i & 3] = mix(lanes[i & 3], u64::from_le_bytes(*w));
    }
    for &b in rest {
        lanes[0] = mix(lanes[0], u64::from(b));
    }
    lanes.into_iter().fold(plants.len() as u64, mix)
}

/// Where a PC frame's rendering time goes on the CPU (wall clock, µs), and
/// what it hands the GPU: [`PcRenderer::frame_times`] of the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PcFrameTimes {
    /// The software T&L of every model draw (`tessellate_with` /
    /// `tessellate_surface`).
    pub tnl_us: u32,
    /// Model batches: the painter sort and the expansion into GPU
    /// vertices.
    pub batch_us: u32,
    /// `end_frame`'s uploads, command encoding, submits and present.
    pub submit_us: u32,
    /// GPU draw calls (instanced sprite runs and triangle runs, both
    /// screens).
    pub draw_calls: u32,
    /// The linear-light tier's lighting states this frame, its render
    /// targets' included (issue #185): 20 share a uniform block, a frame
    /// holds 320.
    pub linear_states: u32,
    /// Meshes the frame's draws sent up to the GPU, their bytes and the time
    /// ([`MeshUpload::FirstDraw`]; a load's own are not in it).
    pub mesh_uploads: u32,
    pub mesh_upload_bytes: u32,
    pub mesh_upload_us: u32,
    /// Bytes of foliage runs written to the GPU (a run is written once and
    /// kept while it is drawn).
    pub plant_upload_bytes: u32,
    /// Plants drawn from those runs (before the shader thins them).
    pub kept_plants: u32,
    /// Draws left out: their mesh waits for a frame with room
    /// ([`PcRenderer::set_mesh_upload_budget`]).
    pub meshes_waiting: u32,
    /// Draws past those states: lit by the base light, without shadow.
    pub linear_refused: u32,
    /// Draws the per-pixel tier had no light set left for: the frame (or
    /// the render target) already held 29 other lighting states. Lit per
    /// vertex by their own `Light`, without lamps, gloss or wetness (issue
    /// #235); a stylized liquid is drawn plain, in its mean color.
    pub light_refused: u32,
    /// Draws with maps ([`trino_core::Surface`]) that found no light set:
    /// drawn with their texture and layers, without a map.
    pub surface_refused: u32,
    /// Palette draws with colors past the frame's tint sets of their
    /// palette (`palette.rs`): drawn in the file's own.
    pub palette_tints_refused: u32,
    /// Meshes walked for their mean palette color, which a draw takes that
    /// the palette can't shade: once for each model and palette, until
    /// either is uploaded again.
    pub palette_means: u32,
    /// Draws the game lit with the base light in a frame whose sun's map
    /// is the linear tier's: they lose their mapped shadow.
    pub linear_mixed: u32,
    /// Render passes whose draws blended in linear light
    /// (`Renderer::set_linear_blend`, issue #238), its render targets'
    /// included, and the full-screen copies in and out of the linear
    /// target where the picture can't be seen as sRGB.
    pub linear_blend_passes: u32,
    pub linear_blend_copies: u32,
    /// Model draws shaded per pixel (`tessellate_surface`: a local light,
    /// gloss or wetness reaches them); the rest take `tessellate_with`.
    pub lit_draws: u32,
    /// Bytes written to GPU buffers (sprite instances, triangle vertices,
    /// light sets, AO parameters).
    pub upload_bytes: u32,
    /// Bytes of the dynamic meshes' vertices and indices written for the
    /// GPU's T&L (`Renderer::draw_mesh`).
    pub dynamic_bytes: u32,
    /// Screen-space AO passes run (0 or 1: the frame's 3D, once).
    pub ao_passes: u32,
    /// Pipeline changes between those draw calls (what a browser's
    /// WebGL2 or WebGPU pays for in JavaScript, issue #47).
    pub pipeline_switches: u32,
    /// Upscale passes run (0 or 1: a render scale other than 1 stretched
    /// the frame's 3D onto the picture, issue #55).
    pub upscales: u32,
    /// Shadow map passes run (0 or 1: the light pass and its composite,
    /// the frame's 3D, once).
    pub shadow_maps: u32,
    /// Maps of the sun's cascades drawn this frame, and those kept from an
    /// earlier one (ADR 0135); both 0 without cascades.
    pub cascades_drawn: u32,
    pub cascades_kept: u32,
    /// Bytes of casters' triangles sent for the sun's map: those that moved,
    /// and those that came to rest (a still caster sends none, ADR 0025 §14).
    /// The draws of the map.
    pub caster_bytes: u32,
    pub caster_draws: u32,
    /// Faces of the marked lamps' shadow maps drawn
    /// (`Renderer::set_light_shadows`: 6 for a point light, 1 for a narrow
    /// spot); 0 while what they show stays as it was.
    pub lamp_faces: u32,
    /// Post-processing passes run (0 or 1: the frame's 3D through the
    /// post stack, issue #64), and the levels of its bloom chain.
    pub post_passes: u32,
    /// Composites that toned a scaled scene in its own pass, to sharpen it.
    pub tone_passes: u32,
    pub bloom_levels: u32,
    /// Speed blur passes run (0 or 1: the post stack's radial blur,
    /// `Renderer::set_speed_blur`).
    pub speed_blurs: u32,
    /// Atmosphere passes run (0 or 1: the frame's 3D fogged once,
    /// `Renderer::set_atmosphere`), and of those, the ones with sun shafts.
    pub atmospheres: u32,
    pub sun_shafts: u32,
    /// Layers drawn (planar shadows and translucent outlined texts under
    /// the frame's last 3D, over a scene of `ScenePrecision::Bits32`, which
    /// has no alpha to draw them once per pixel by): a pass each, and one
    /// more of the scene.
    pub once_layers: u32,
    /// Render pipelines the render thread compiled during this frame
    /// (lazy first uses; 0 once a full [`PcRenderer::precompile`] ran:
    /// `TRINO_FRAME`'s `pipes=`, issue #101).
    pub pipelines: u32,
}

/// Bytes of the color textures a frame's 3D goes through
/// ([`PcRenderer::scene_memory`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneMemory {
    /// The scene's color (under a post stack or a render scale).
    pub scene: u64,
    /// Its second one, for the effects that read what they cover.
    pub second: u64,
    /// The multisampled color.
    pub msaa: u64,
    /// The bloom's chain and the speed blur's gather.
    pub chain: u64,
    /// Linear blending's copies.
    pub copies: u64,
    /// `PcFrameTimes::layers`' texture.
    pub layer: u64,
    /// The single-sampled copy of a multisampled depth that the ambient
    /// occlusion reads (ADR 0137); 0 without MSAA.
    pub ao_depth: u64,
}

impl SceneMemory {
    pub fn total(&self) -> u64 {
        self.scene + self.second + self.msaa + self.chain + self.copies + self.layer + self.ao_depth
    }
}

/// The passes built for one float format of the scene, put aside while
/// frames draw in the other ([`PcRenderer::set_float`]).
#[derive(Default)]
struct FloatPasses {
    sets: [Option<Box<post::HdrSet>>; 2],
    post: Option<post::PostPass>,
    atmos: [Option<atmosphere::AtmosPass>; 2],
    mesh: [Option<Family<{ gpu_tnl::MESH_PIPES }>>; 2],
    blend: [blend::BlendSet; 2],
    linear: Vec<Option<linear::LinearPipes>>,
    toon: Vec<Option<toon::ToonPipes>>,
    surface: Vec<Option<surface::SurfacePipes>>,
}

/// Keep the post stack's set a warm-up built, or take its pipelines into the
/// one a frame made meanwhile.
fn keep_hdr(slot: &mut Option<Box<post::HdrSet>>, built: Box<post::HdrSet>) {
    match slot {
        Some(there) => there.adopt(&built),
        None => *slot = Some(built),
    }
}

/// The passes over one float format ([`PcRenderer::passes_over`]).
struct PassesOver<'a> {
    sets: &'a [Option<Box<post::HdrSet>>; 2],
    post: &'a Option<post::PostPass>,
    r: &'a PcRenderer,
    /// Where they are when frames draw in the other.
    parked: Option<&'a FloatPasses>,
    /// The format they are for.
    float: wgpu::TextureFormat,
}

impl PassesOver<'_> {
    fn has_mesh(&self, ms: bool) -> bool {
        self.parked.map_or_else(
            || self.r.gpu.as_ref().is_some_and(|g| g.has_hdr(ms)),
            |p| p.mesh[ms as usize].is_some(),
        )
    }

    fn atmos(&self, ms: bool) -> Option<&atmosphere::AtmosPass> {
        self.parked
            .map_or(&self.r.atmos_passes[atmos_slot(true, ms)], |p| {
                &p.atmos[ms as usize]
            })
            .as_ref()
    }

    /// The linear blend's `part` for a target (the float scene in this
    /// format, or the picture, which has one).
    fn has_blend(&self, part: blend::Part, hdr: bool, ms: bool) -> bool {
        match self.parked {
            Some(p) if hdr => p.blend[ms as usize].has(part),
            _ => (self.r.blend_gpu.as_ref()).is_some_and(|g| g.has(part, (hdr, ms))),
        }
    }

    /// The linear tier's at `slot` ([`linear::Variant::slot`]), over the
    /// float scene.
    fn has_linear(&self, slot: usize) -> bool {
        self.parked.map_or_else(
            || {
                let gpu = self.r.linear_gpu.as_ref();
                gpu.is_some_and(|g| g.built_over_float(slot))
            },
            |p| p.linear.get(slot).is_some_and(Option::is_some),
        )
    }

    /// The bands' at `slot` ([`toon::Variant::slot`]), over the float scene.
    fn has_toon(&self, slot: usize) -> bool {
        self.parked.map_or_else(
            || {
                let gpu = self.r.toon_gpu.as_ref();
                gpu.is_some_and(|g| g.built_over_float(slot))
            },
            |p| p.toon.get(slot).is_some_and(Option::is_some),
        )
    }

    /// Those of the draws with maps at `slot`
    /// ([`surface::Variant::slot`]), over the float scene.
    fn has_surface(&self, slot: usize) -> bool {
        self.parked.map_or_else(
            || {
                let gpu = self.r.surface_gpu.as_ref();
                gpu.is_some_and(|g| g.built_over_float(slot))
            },
            |p| p.surface.get(slot).is_some_and(Option::is_some),
        )
    }
}

/// Whether a device of an adapter draws and blends in
/// [`post::PACKED_FORMAT`]: by what the format can do there, and by the
/// WebGPU feature that allows it, which the GL backend doesn't list.
fn packed_renders(format: &wgpu::TextureFormatFeatures, feature: bool, gl: bool) -> bool {
    let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let flags =
        wgpu::TextureFormatFeatureFlags::BLENDABLE | wgpu::TextureFormatFeatureFlags::FILTERABLE;
    let multisampled = format
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
        && format.flags.sample_count_supported(MSAA_SAMPLES);
    (feature || gl)
        && format.allowed_usages.contains(usages)
        && format.flags.contains(flags)
        && (gl || multisampled)
}

/// Where the renderer keeps what outlives a run (issue #101).
#[derive(Clone, Debug, Default)]
pub struct RendererOptions {
    /// The folder of the persistent pipeline cache
    /// (`<dir>/<wgpu::util::pipeline_cache_key>.bin`): the player's save
    /// folder, never a build-tree path. `None`: no cache file. Only Vulkan
    /// adapters with `PIPELINE_CACHE` use it; other drivers keep their own.
    pub pipeline_cache_dir: Option<std::path::PathBuf>,
}

/// Pipelines created so far on this renderer's device
/// ([`PcRenderer::pipeline_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipelineCounts {
    /// On the render thread (startup and lazy first uses).
    pub render_thread: u32,
    /// By precompile workers.
    pub precompiled: u32,
    /// On the render thread during the last frame (since the frame
    /// before ended: what `update` built counts).
    pub last_frame: u32,
    /// Built outside any renderer's scope, process-wide (a lazy site that
    /// lost its scope: always 0).
    pub unscoped: u32,
}

/// The pipeline cache a renderer was created with, and its file.
struct CacheFile {
    cache: wgpu::PipelineCache,
    path: std::path::PathBuf,
}

/// Microseconds since `t0`.
/// The instance flags of [`PcRenderer::new_headless`]: the build's defaults
/// without [`wgpu::InstanceFlags::DEBUG`], so no object names reach the
/// driver, then the `WGPU_*` environment variables (`WGPU_DEBUG=1` puts the
/// names back). On AMD RADV, `vkSetDebugUtilsObjectNameEXT` from one
/// thread while another created its device crashed whole test binaries
/// inside `libvulkan` (GitHub #94: 9 runs in 12 of `engine_checks`).
pub fn headless_flags() -> wgpu::InstanceFlags {
    (wgpu::InstanceFlags::from_build_config() - wgpu::InstanceFlags::DEBUG).with_env()
}

fn micros(t0: Instant) -> u32 {
    t0.elapsed().as_micros().min(u32::MAX as u128) as u32
}

/// What a dynamic slot last cast from a lamp: its vertices in the world, its
/// indices, and the count of writes at its last change.
#[derive(Default)]
struct LampOwn {
    points: Vec<[f32; 3]>,
    indices: Vec<u16>,
    /// Of a mesh its texture cuts.
    uvs: Vec<[f32; 2]>,
    rev: u64,
}

/// A frame's dynamic casters, back to back.
#[derive(Default)]
struct OwnMeshes {
    /// In the world.
    points: Vec<[f32; 3]>,
    indices: Vec<u16>,
    /// The texture coordinates of the ones a texture cuts, at their points'
    /// places (as long as `points` up to the last of those).
    uvs: Vec<[f32; 2]>,
    /// The normals, at their points' places too, of a frame whose sun pulls
    /// its casters in.
    normals: Vec<trino_core::Vec3>,
}

/// How the sun's map takes its casters under a normal bias
/// ([`trino_core::shadow::caster_pull`]).
#[derive(Clone, Copy)]
struct Pull {
    to_light: trino_core::Vec3,
    /// The bias, world units.
    reach: f32,
}

impl Pull {
    fn moved(&self, [x, y, z]: [f32; 3], n: trino_core::Vec3) -> [f32; 3] {
        let d = trino_core::shadow::caster_pull(n, self.to_light, self.reach);
        [x + d.x, y + d.y, z + d.z]
    }

    /// The triangles of `corners` a draw casts, whole: the light sees both
    /// sides of a double-sided one (`both`).
    fn kept(
        &self,
        corners: impl Iterator<Item = usize>,
        normals: &[trino_core::Vec3],
        both: bool,
    ) -> Vec<usize> {
        let mut out: Vec<usize> = corners.collect();
        if both {
            return out;
        }
        let mut to = 0;
        for at in (0..out.len() / 3 * 3).step_by(3) {
            let tri = [out[at], out[at + 1], out[at + 2]];
            if trino_core::shadow::faces_light(tri.map(|i| normals[i]), self.to_light) {
                out[to..to + 3].copy_from_slice(&tri);
                to += 3;
            }
        }
        out.truncate(to);
        out
    }
}

/// Where a caster whose surface writes depth casts from under the composite,
/// which works from the depth it wrote: the bottom of its relief, its faces
/// moved along the light and so drawing the same outline from it. Cast from
/// the faces, it would shadow the points it shows behind them. (A frame lit in
/// linear light asks its maps about the face instead: `surf_lit_at`.)
#[derive(Clone, Copy)]
struct Sink {
    to_light: trino_core::Vec3,
    /// The relief's depth, world units.
    depth: f32,
}

impl Sink {
    fn moved(&self, [x, y, z]: [f32; 3], n: trino_core::Vec3) -> [f32; 3] {
        let facing = n.dot(self.to_light);
        if facing <= 0.0 {
            return [x, y, z];
        }
        let d = self.to_light * (self.depth / facing.max(0.25));
        [x - d.x, y - d.y, z - d.z]
    }
}

impl OwnMeshes {
    fn clear(&mut self) {
        self.normals.clear();
        self.points.clear();
        self.indices.clear();
        self.uvs.clear();
    }
}

/// What frames drew with, so far.
#[derive(Clone, Copy, Debug, Default)]
struct Drawn {
    /// A frame was begun.
    any: bool,
    /// The last one with a model in it: lit in linear light, and into the
    /// float scene. (A frame of 2D alone says nothing of a level's.)
    scene: Option<(bool, bool)>,
    /// That one came after the last request for a warm-up.
    since_asked: bool,
}

pub struct PcRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Option<SurfaceState>,
    offscreen_view: wgpu::TextureView,
    offscreen_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
    /// The depth target itself: copied for the water's depth foam.
    depth_tex: wgpu::Texture,
    /// The single-sampled scene pipelines ([`SCENE_PIPES`]), each built at
    /// its first use.
    scene_pipes: Family<SCENE_PIPES>,
    /// `draw_triangles_2d`'s vertices of the frame being recorded and their
    /// buffer (made by the first such draw).
    tri2d_verts: Vec<tri2d::Tri2dVertex>,
    tri2d_buf: Option<wgpu::Buffer>,
    /// [`Renderer::set_scissor`]'s rectangle, screen pixels.
    scissor: Option<trino_core::Rect>,
    /// `set_alpha_cutoff`, as the first alpha kept, and `set_back_faces`;
    /// cleared at `begin_frame`.
    alpha_cutoff: Option<u8>,
    back_faces: bool,
    /// The draw under way is one plant drawn to learn how a run is
    /// (`draw_plant_runs`): nothing of it goes to the CPU path.
    probing: bool,
    /// [`PcRenderer::set_kept_plants`].
    kept_plants: bool,
    /// `set_lod_fade`, what it leaves of a draw; cleared at `begin_frame`.
    fading: Fading,
    /// `set_translucent_shadows`; cleared at `begin_frame`.
    translucent_shadows: bool,
    /// What the scene pipelines are built from, and the ten again for a
    /// multisampled target, built by the first [`PcRenderer::set_msaa`]
    /// that turns it on: sprite, tri, tri clamp, lit, the three blended
    /// ones and the three additive ones. (Building them for every renderer made parallel headless tests
    /// crash RADV.)
    sources: SceneSources,
    ms_pipelines: Option<Family<SCENE_PIPES>>,
    /// Samples per pixel of the main screen's scene pass (1 = off), and
    /// its multisampled color and depth (resolved into the offscreen
    /// target at the end of the pass).
    msaa: u32,
    msaa_targets: Option<MsaaTargets>,
    /// WebGL2 (wgpu's GL backend, on a PC too): no multisampled depth to
    /// sample (GLSL ES 3.0 has no `sampler2DMS`), so [`PcRenderer::set_msaa`]
    /// keeps one sample, and shaders read depth as a float texture
    /// ([`depth_as_float`]).
    webgl2: bool,
    /// WebGL2's depth copy for the water (built on its first use).
    depth_blit: Option<depth_blit::DepthBlit>,
    lights_buf: wgpu::Buffer,
    lights_bg: wgpu::BindGroup,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bind_group: wgpu::BindGroup,
    blit_sampler: wgpu::Sampler,
    sprite_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    globals_bg: wgpu::BindGroup,
    globals_buf: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    instance_capacity: u64,
    tri_buf: wgpu::Buffer,
    tri_capacity: u64,
    sprites: HashMap<u32, SpriteEntry>,
    /// Each sprite's N64 format as its bake chose it
    /// ([`PcRenderer::set_texture_format`]): what strict mode on the N64
    /// profile checks TMEM by (GitHub #125). Kept across re-uploads.
    texture_formats: HashMap<u32, trino_core::TexelFormat>,
    /// The ones the game writes (`write_texture`, ADR 0086).
    runtime: runtime_textures::RuntimeTextures,
    /// Sprite textures as 3D textures (base + detail layer, their samplers),
    /// by texture state.
    tex3d: HashMap<TexKey, wgpu::BindGroup>,
    /// The layers' uniform of each bind group whose draws scroll, and the
    /// repeats it was last written for (`layers::LayerUniform::scrolled`).
    scrolled3d: HashMap<TexKey, (wgpu::Buffer, layers::LayerUniform, ScrollState)>,
    /// This frame's scrolled layers: what `TexKey::phase` names.
    layer_phases: layers::LayerPhases,
    /// The frame's waterline (`set_waterline`).
    waterline: Option<f32>,
    /// The surface layers handed out ([`Renderer::surface_layers`], ADR
    /// 0047): a `LayersId` (and a `TexKey`) holds the slot (index + 1) in
    /// this table, not the set. Interned by value, grows by distinct set and
    /// never shrinks (ids stay valid): a game has a handful.
    layer_sets: Vec<trino_core::SurfaceLayers>,
    /// The liquids handed out ([`Renderer::liquid`], ADR 0073), in the steps
    /// they pack to, and the place each pack has.
    liquids: Vec<trino_core::Liquid>,
    liquid_slots: HashMap<[u8; trino_core::liquid::LIQUID_BYTES], u16>,
    /// The game was told that a liquid found no light set (once a run).
    liquid_warned: bool,
    layer_slots: HashMap<trino_core::SurfaceLayers, u16>,
    /// The toon surfaces handed out ([`Renderer::toon`], ADR 0115), in the
    /// steps they pack to, and the place each pack has.
    toons: Vec<trino_core::ToonSurface>,
    toon_slots: HashMap<[u8; trino_core::toon::TOON_BYTES], u16>,
    /// Their pipelines, made by the first draw that needs one.
    toon_gpu: Option<toon::ToonGpu>,
    /// The surfaces with maps handed out ([`Renderer::surface`], ADR 0121),
    /// each with the slot of its layers in `layer_sets`, the place each has,
    /// and the last one asked for (a model's draws ask for the same).
    surfaces: Vec<SurfaceEntry>,
    surface_slots: HashMap<trino_core::Surface, u16>,
    last_surface: Option<(trino_core::Surface, trino_core::LayersId)>,
    /// Their pipelines, made by the first draw that needs one.
    surface_gpu: Option<surface::SurfaceGpu>,
    /// The surface palettes a host uploaded (`palette.rs`).
    palettes: palette::Palettes,
    /// A material naming another palette than its mesh was said once.
    palette_misnamed: bool,
    tex3d_bgl: wgpu::BindGroupLayout,
    /// Wrapping (models) and clamp-to-edge (billboards: sprite regions must
    /// not bleed) samplers, nearest and linear.
    tex3d_nearest: wgpu::Sampler,
    tex3d_linear: wgpu::Sampler,
    clamp_nearest: wgpu::Sampler,
    clamp_linear: wgpu::Sampler,
    /// Trilinear twins of the two linear samplers, for textures with a
    /// mipmap chain (Bongo-Kart #178).
    tex3d_linear_mip: wgpu::Sampler,
    clamp_linear_mip: wgpu::Sampler,
    /// Sample mipmap chains where the target has them
    /// ([`PcRenderer::set_mipmaps`], `TRINO_MIPS=0` turns them off).
    mipmaps_on: bool,
    /// 1x1 white: what untextured triangles "sample" (×1 = unchanged), and
    /// a draw without a detail layer.
    white_view: wgpu::TextureView,
    white_bg: wgpu::BindGroup,
    /// The zero [`layers::LayerUniform`]: a 3D texture bind group without
    /// surface layers (or on a target without them) binds it.
    no_layers: wgpu::Buffer,
    /// What `TexFilter::Default` means (`set_texture_filter`; the profile's
    /// own: nearest native, the 3-point look on N64, bilinear on 3DS).
    tex_filter: TexFilter,
    /// TMDL blobs with their validated layout (parsed once, at register).
    meshes: HashMap<u32, (Vec<u8>, MeshLayout)>,
    /// Painted instances' masks (issue #372).
    masks: paint::Masks,
    /// [`Renderer::draw_mesh`]'s slots: the `meshes` keys the frame's
    /// dynamic meshes take (the k-th of a frame takes slot k, its GPU
    /// stream or its blob rewritten in place) with the memory of a blob not
    /// in use, and how many this frame used.
    dyn_slots: Vec<(u32, Vec<u8>)>,
    dyn_used: usize,
    /// How many a frame draws (`Renderer::set_dynamic_mesh_limit`), and how
    /// many of this one's took no slot: they are in `kept`.
    dyn_limit: usize,
    dyn_kept: usize,
    /// The meshes held from frame to frame (`DynamicMesh::kept`).
    kept: kept::KeptMeshes,
    /// `draw_mesh` is in a model's draw: the stream is its own to write.
    dyn_drawing: bool,
    /// The batch's draws recorded on both paths, for the flush to settle.
    both: Vec<see_through::Both>,
    /// What is known of the shape of the meshes drawn so, by their writing;
    /// and of the dynamic one being drawn.
    shapes: see_through::Shapes,
    dyn_shape: Option<Option<std::sync::Arc<see_through::Shape>>>,
    /// The frame's `draw_mesh` calls, and those that drew nothing.
    dyn_calls: u32,
    dyn_dropped: Vec<DroppedMesh>,
    /// Glyph tables (`TFNT`) by font handle; the atlas is the sprite with
    /// the same handle. `Arc` so `draw_text` can lay out while drawing.
    fonts: HashMap<u32, Arc<FontEntry>>,
    commands: Vec<Cmd>,
    /// Counters of the frame being recorded / the last finished frame.
    frame_stats: FrameStats,
    /// The N64 profile's frame as the console would split it (strict mode).
    n64: N64Split,
    last_stats: FrameStats,
    /// The native profile's draws off the GPU T&L path, per
    /// [`PcGpuReject`], of the frame being recorded / the last one.
    pc_gpu_off: [u32; PcGpuReject::COUNT],
    last_pc_gpu_off: [u32; PcGpuReject::COUNT],
    /// Per model: paths, reasons and CPU time (`TRINO_DRAW_REPORT`).
    draw_report: draw_report::DrawReport,
    /// CPU time per rendering stage and the GPU work handed over, of the
    /// frame being recorded / the last finished frame ([`PcFrameTimes`]).
    times: PcFrameTimes,
    last_times: PcFrameTimes,
    tri_verts: Vec<TriVertex>,
    /// Triangles of the current model batch: consecutive `draw_model` calls
    /// accumulate here and depth-sort together (painter across meshes) when
    /// a sprite draw, a camera change or `end_frame` flushes the batch.
    pending_tris: Vec<ScreenTri>,
    /// Texture of each pending triangle (parallel to `pending_tris`; only
    /// allocated into when the batch has textured draws).
    pending_tex: Vec<Option<TexKey>>,
    /// Per pending triangle: how its draw blends ([`Mix`]).
    /// Materialized like `pending_tex`, once an additive draw joins.
    pending_mix: Vec<Mix>,
    /// Per pending triangle: the glow its emissive adds past its vertex
    /// colors. Materialized like `pending_tex`, once such a draw joins.
    pending_glow: Vec<cpu_tnl::TriGlow>,
    /// Per pending triangle: the weights its vertices give its surface
    /// layers. Materialized like `pending_tex`, once such a draw joins.
    pending_paint: Vec<cpu_tnl::TriPaint>,
    /// Per-pixel lighting inputs of each pending triangle (parallel; only
    /// allocated into once a lit draw joins the batch).
    pending_surf: Vec<Option<SurfTri>>,
    /// This frame's local lights and wetness (`set_local_lights`,
    /// `set_wetness`; cleared at `begin_frame`), and the lighting states
    /// lit draws used (the lit pipeline's uniform).
    locals: LightList,
    wetness: f32,
    /// This frame's layered poses (`push_pose`, issue #112): append-only,
    /// cleared at `begin_frame`; draws point at them by `AnimRef::pose`.
    poses: Vec<trino_core::anim::AnimPose>,
    /// What layered poses keep across frames (issue #136): inertial
    /// offsets, additive references. Empty until a pose needs it.
    pose_cache: trino_core::render3d::PoseCache<Vec<trino_core::render3d::PoseCacheEntry>>,
    /// This frame's screen-space AO (`set_ambient_occlusion`, cleared at
    /// `begin_frame`), what shows of it (`set_ao_view`, `TRINO_AO`) and
    /// its passes (built on first use).
    ao: Option<AmbientOcclusion>,
    ao_view: AoView,
    ao_pass: Option<ao::AoPass>,
    /// The same over the multisampled depth (MSAA on).
    ao_pass_ms: Option<ao::AoPass>,
    /// The multisampled depth's copy, built with the first occlusion that
    /// reads one (or by the warm-up), shared by every pass that does.
    ao_copy: Option<ao::DepthCopy>,
    /// This frame's atmosphere (`set_atmosphere`, clamped, `None` when it
    /// draws nothing; cleared at `begin_frame`) and its passes by
    /// [`atmos_slot`] (8-bit or HDR scene × single or multisampled depth),
    /// each built on first use.
    atmos: Option<trino_core::Atmosphere>,
    atmos_passes: [Option<atmosphere::AtmosPass>; 4],
    light_sets: lights::LightSets,
    /// The linear-light tier (issue #185, `linear.rs`): what the game set,
    /// the frame's sets and, once a frame drew under one, the GPU side.
    linear: Option<trino_core::lit::LinearLight>,
    linear_sets: linear::LinearSets,
    /// The screen's opaque lit draws without a linear light this frame, and
    /// whether the game was told what mixing the two costs.
    base_lit: u32,
    mix_warned: bool,
    /// A draw lost its maps for want of its scene's table, and that was said.
    unnamed_warned: bool,
    /// A sprite holds data maps ([`note_data_map`](Self::note_data_map)).
    data_maps: bool,
    linear_gpu: Option<linear::LinearGpu>,
    /// The skies its lights mirror by table (issue #299, `sky.rs`).
    skies: sky::Skies,
    /// Blending in linear light (issue #238, `blend.rs`): what the game
    /// asked for, whether text is being drawn, the space the last recorded
    /// command blends in and, once a frame drew under it, the GPU side.
    linear_blend: trino_core::lit::LinearBlend,
    in_text: bool,
    cmd_linear: bool,
    blend_gpu: Option<blend::LinearBlendGpu>,
    /// The game asked for `LinearBlend::scene` on the screen this frame:
    /// with the post stack its scene then holds linear light
    /// ([`PcRenderer::linear_scene`]). The request counts, not the draws
    /// made under it: one that leaves the view must not change the rest.
    scene_asked: bool,
    /// Textures can be seen in another format, and the tests' and
    /// benches' way to do without
    /// ([`PcRenderer::set_linear_blend_copies`]).
    view_formats: bool,
    blend_copies: bool,
    /// The multisampled color is made to be read (the copy route's).
    msaa_sampled: bool,
    /// This frame's shadows (`set_shadows`, `set_shadow_receivers`;
    /// cleared at `begin_frame`), what shows of them (`set_shadow_view`,
    /// `TRINO_SHADOWS`), the batch's blob and planar shadow triangles
    /// (drawn after its opaque ones, before its water), their pipelines
    /// (built on first use, again for MSAA) and the softness the blob
    /// texture was made with.
    shadows: ShadowFrame,
    shadow_game: Option<ShadowSettings>,
    shadow_view: ShadowView,
    /// The debug view (`set_debug_view`, `TRINO_VIEW`; ADR 0119).
    view: debug_view::Views,
    pending_shadow: Vec<(ScreenTri, shadow::ShadowRun)>,
    shadow_pipes: Option<shadow::ShadowPipes>,
    shadow_pipes_ms: Option<shadow::ShadowPipes>,
    blob_softness: Option<u8>,
    /// The Map tier: this frame's casters (drawn into the map at the end
    /// of the 3D), their world triangles, and the map's passes (built on
    /// first use, again over the multisampled depth).
    map_casters: Vec<MapCaster>,
    /// The poses the game gave as matrices this frame.
    joint_poses: joints::JointPoses,
    /// The mapped dynamic meshes.
    map_own: OwnMeshes,
    /// The mapped casters' triangles in the world, on the GPU.
    sun_casters: sun_casters::SunCasters,
    /// The cascades' atlas (ADR 0135), made by the first frame that splits
    /// the sun's map.
    cascade_atlas: Option<cascades::Atlas>,
    /// A frame's shadows asked for cascades, at this preset or another: a
    /// warm-up takes their pipelines in.
    cascades_asked: bool,
    /// And under the linear tier, whose variants are many more: a warm-up
    /// takes those in only then.
    cascades_lit: bool,
    /// The composites over cascades, by samples and color format.
    cascade_maps: Vec<shadow_map::CascadeMap>,
    /// The parts of the casters, the sun's and the lamps', that their textures
    /// cut (`set_alpha_cutoff`).
    map_cuts: Vec<shadow_map::CasterCut>,
    /// The surfaces of the submesh draws a cast stands for
    /// (`draw_model_submeshes`), while it is made.
    cast_surfaces: Vec<ModelParams>,
    /// The marked lamps (`set_light_shadows`, cleared at `begin_frame`)
    /// and what casts from them.
    lamp_marks: Vec<trino_core::LightShadow>,
    lamp_casters: Vec<MapCaster>,
    /// By dynamic slot: a still one draws no face again.
    lamp_own: HashMap<u32, LampOwn>,
    /// How many times each mesh was written, and the count of all.
    mesh_revs: HashMap<u32, u64>,
    mesh_rev: u64,
    /// Writes of sprites' pixels ([`SpriteEntry::rev`]), and changes of how
    /// all are sampled.
    sprite_rev: u64,
    sampling_rev: u32,
    /// One caster's vertices in the world (scratch).
    map_world: Vec<[f32; 3]>,
    shadow_map: Option<shadow_map::MapPass>,
    shadow_map_ms: Option<shadow_map::MapPass>,
    /// This frame's water clock and ripples (`set_water`, cleared at
    /// `begin_frame`), the water surfaces drawn (the water pipelines'
    /// uniform) and their GPU side.
    water_state: WaterState,
    water_sets: water::WaterSets,
    water: WaterGpu,
    /// This frame's wind (`set_wind`) and how much the next draws move with
    /// it (`set_sway`, in steps); both cleared at `begin_frame`.
    wind: Option<trino_core::wind::WindFrame>,
    sway: u8,
    /// The T&L's working memory for per-pixel lit draws.
    surf_scratch: Box<SurfaceScratch>,
    camera: Camera3,
    light: Light,
    /// T&L constants of `camera` + `light` at the current internal size
    /// (rebuilt when any of them changes).
    tnl_ctx: Option<(TnlContext, LightList)>,
    /// The T&L's working memory, reused by every draw (boxed: ~9 KB).
    tnl_scratch: Box<TnlScratch>,
    clear: Color,
    caps: Caps,
    profile: SimProfile,
    internal_size: (u32, u32),
    n64_look: bool,
    /// N64 Video Interface dedither ("restore") filter, run on the 16-bit
    /// look at `end_frame` — see [`PcRenderer::set_vi_dedither`].
    vi_dedither: bool,
    vi_pipeline: wgpu::RenderPipeline,
    /// The VI pass's scratch, from its first run on (the N64 look alone).
    vi_tex: Option<wgpu::Texture>,
    /// What it holds and how it saves (`memory.rs`).
    memory: memory::Memory,
    /// The color-vision simulation view (issue #60): off unless a tool
    /// asks ([`PcRenderer::set_cvd_view`], `TRINO_CVD`).
    cvd_view: trino_core::CvdMode,
    /// Its pass, built on first use.
    cvd: Option<cvd::CvdPass>,
    /// The player's daltonization filter (issue #64): the mode the whole
    /// picture is corrected for on the native profile and the Web
    /// ([`PcRenderer::set_cvd_filter`]; the host passes
    /// `AccessSettings::cvd` when `cvd_filter` is on).
    cvd_filter: trino_core::CvdMode,
    /// The post stack (issue #64): this frame's settings
    /// (`Renderer::set_post`, cleared at `begin_frame`), what shows of them
    /// ([`PcRenderer::set_post_view`], `TRINO_POST`), whether the scene
    /// targets exist for it, the HDR twins of the scene pipelines (single,
    /// multisampled), the bloom + composite pass (all built on first use),
    /// the grading LUTs uploaded, whether a frame used it (precompile) and
    /// the grain's frame counter. The speed blur is this frame's
    /// (`Renderer::set_speed_blur`, cleared at `begin_frame`; `None` when
    /// off), drawn by the same composite.
    post: Option<trino_core::PostSettings>,
    speed_blur: Option<trino_core::SpeedBlur>,
    post_view: PostView,
    post_targets: bool,
    hdr_sets: [Option<Box<post::HdrSet>>; 2],
    post_pass: Option<post::PostPass>,
    /// The composite of a scaled, sharpened scene, on its first such frame.
    post_scaled: Option<post::ScaledPass>,
    luts: HashMap<trino_core::LutId, post::LutTex>,
    post_used: bool,
    post_seed: u32,
    /// The adapter renders and blends `Rgba16Float`.
    hdr_ok: bool,
    /// The adapter blends into [`post::PACKED_FORMAT`] too.
    packed_ok: bool,
    /// The float format the scene's passes are for now
    /// (`PostSettings::precision`), and the other one's, once built.
    float: wgpu::TextureFormat,
    parked: FloatPasses,
    /// The format the running warm-up builds for, and the requests behind
    /// it.
    warm_float: wgpu::TextureFormat,
    warm_waiting: std::collections::VecDeque<precompile::Asked>,
    /// The requests asked before the first palette came: they promised
    /// nothing about its pipelines (`precompile_plan`).
    before: [Vec<trino_core::PrecompileRequest>; 4],
    /// Every request made, for a renderer that takes over from this one.
    asked: Vec<trino_core::PrecompileRequest>,
    /// What is drawn once per pixel over a scene without alpha.
    layer: Option<once::LayerTarget>,
    /// Stereoscopic 3D (issue #63, the 3DS profile): this frame's
    /// recording and eye, the state each eye's replay starts from, how the
    /// eyes are shown and the simulated 3D slider
    /// ([`PcRenderer::set_stereo_view`], `TRINO_STEREO`), and the pass that
    /// keeps the eyes and composes the preview (built on first use).
    stereo: stereo::Stereo,
    stereo_start: Box<TopState>,
    stereo_view: StereoView,
    stereo_slider: f32,
    stereo_pass: Option<stereo::StereoPass>,
    /// The brightest full-screen fill this frame (relative luminance ×
    /// alpha × coverage), for the strobe check (issue #60).
    flash_level: f32,
    /// Strobes in the stream of frames (more than three flashes a second);
    /// strict mode warns on each.
    flash_monitor: trino_core::FlashMonitor,
    flash_frames: u64,
    strict: bool,
    /// The main screen's safe area when the host knows better than the
    /// profile (a test, a TV's overscan setting).
    safe_area: Option<trino_core::Insets>,
    /// The window's unsafe borders, window pixels (`left, top, right,
    /// bottom`): a phone's notch and home bar on the Web.
    window_safe: [f32; 4],
    /// The last UI frame's counts ([`Renderer::ui_stats`]).
    ui_stats: Option<trino_core::UiStats>,
    /// The 3DS profile's touch screen (320×240, 2D and 3D).
    second: Option<SecondScreen>,
    /// "name (backend)" of the GPU adapter.
    adapter_name: String,
    /// The device samples BC textures (`TEXTURE_COMPRESSION_BC`) and
    /// [`PcRenderer::set_bc`] hasn't turned them off.
    bc: bool,
    /// Where draws go now (0 main, 1 second). `set_screen(1)` renders the
    /// main screen right away and keeps its counts (commands, triangles):
    /// strict mode's budgets and the stats cover the whole frame.
    screen: u8,
    main_cmds: u32,
    main_tris: u32,
    /// Render targets by sprite id (Bongo-Kart #184), kept across frames:
    /// a target keeps its picture until it is drawn again.
    targets: HashMap<u32, TargetTex>,
    /// The target draws go to now, and its clear color.
    target: Option<(u32, Color)>,
    /// The GPU T&L path (issue #51): on for the native profile unless
    /// `TRINO_PC_TNL=cpu` or [`PcRenderer::set_hw_tnl`] turned it off; its
    /// pipelines and resident meshes, built on the first GPU draw.
    hw_tnl: bool,
    gpu: Option<gpu_tnl::GpuTnl>,
    /// This device's pipeline cache and counters ([`pipes`]).
    pipe_entry: Arc<pipes::DeviceEntry>,
    /// The file the pipeline cache saves to.
    cache_file: Option<std::path::PathBuf>,
    /// The warm-up of the last [`PcRenderer::precompile`].
    warm: precompile::Warmup,
    /// It hands over one pipeline after each frame, with no workers: the
    /// Web, which has no threads (and a test of it).
    paced: bool,
    /// Frames compiled something under a warm-up: how many more times to
    /// look for what it now covers ([`follow_up`](Self::follow_up)).
    follow_ups: u8,
    /// The linear blend some frame drew under, so far.
    blend_drawn: Option<trino_core::lit::LinearBlend>,
    /// What frames drew with, for a warm-up's late parts.
    drawn: Drawn,
    /// Its threads ([`trino_core::ThreadSetting`], `TRINO_THREADS`).
    precompile_threads: u32,
    /// A warm-up ran since the pipeline cache was last saved.
    cache_unsaved: bool,
    /// Tests: the next warm-up's jobs wait at this gate
    /// ([`PcRenderer::hold_precompile`]).
    warm_hold: Option<Arc<precompile::Hold>>,
    /// The render thread's pipeline count at the last `end_frame`: a frame
    /// counts what was built since (between frames too: a preset applied
    /// in `update`).
    pipes_at_begin: u32,
    /// Group 0's layout (the GPU T&L pipelines share it).
    globals_bgl: wgpu::BindGroupLayout,
    /// The native profile's CPU draws of the current batch (tessellated at
    /// the flush, over `tnl_threads` workers), the T&L contexts they use
    /// and the workers' scratch memory.
    cpu_jobs: Vec<cpu_tnl::CpuJob>,
    job_ctxs: Vec<TnlContext>,
    workers: Vec<cpu_tnl::Scratch>,
    tnl_threads: usize,
    /// The quality settings this renderer applies (issue #55,
    /// [`PcRenderer::apply_quality`]; the native profile only).
    quality: QualityState,
    /// The 3D's own targets while its size differs from the picture's, or
    /// dynamic resolution is on (one allocation for its whole range), and
    /// the upscale onto the picture.
    scene: Option<upscale::SceneTargets>,
    upscale: Option<upscale::Upscale>,
    /// Dynamic resolution: the controller, the GPU timer it reads where the
    /// adapter has timestamps (built on first use), the host's frame
    /// interval otherwise, and the last measurement.
    dynres: Option<crate::dynres::DynResController>,
    gpu_timer: Option<gpu_timer::GpuTimer>,
    gpu_timer_tried: bool,
    /// The trace's GPU zones (issue #62): built on the first frame a trace
    /// records, on adapters with timestamps.
    gpu_zones: Option<gpu_zones::GpuZones>,
    gpu_zones_tried: bool,
    /// Opaque draws from near to far (`set_opaque_bands`).
    opaque_bands: bool,
    /// A march past its fade is left out (`set_march_cut`).
    march_cut: bool,
    plain_march: bool,
    host_frame_us: Option<u32>,
    last_gpu_us: u32,
    /// Bilinear 3D textures' sampler with the quality's anisotropy (`None`
    /// at 1×).
    tex3d_aniso: Option<wgpu::Sampler>,
    /// What the game asked for with `set_texture_filter` (`Default`: the
    /// quality's, else the profile's).
    game_filter: TexFilter,
    /// The adapter's kind ([`PcRenderer::gpu_class`]).
    gpu_class: trino_core::GpuClass,
    /// Render without showing the frame (the auto-detect bench).
    no_present: bool,
}

/// The quality knobs a renderer holds ([`PcRenderer::apply_quality`]).
#[derive(Clone, Copy, Debug)]
struct QualityState {
    /// The settings last applied (`None`: never, the renderer's defaults).
    applied: Option<QualitySettings>,
    /// The 3D's scale now (dynamic resolution moves it).
    scale: f32,
    /// Caps the game's AO quality, or drops the pass (`None`: the game's
    /// as it sets it).
    ao: Option<AoSetting>,
    /// The shadows' level (`None`: never applied, the full Map tier).
    shadows: Option<ShadowSetting>,
    /// Most cascades of the sun's map (`None`: never applied, the game's).
    shadow_cascades: Option<u8>,
    /// The post stack's level (`None`: never applied, High).
    post: Option<trino_core::PostSetting>,
    /// How much of the surfaces' maps (`None`: never applied, Medium).
    surface: Option<trino_core::SurfaceSetting>,
    lod_bias: f32,
    sharpen: f32,
    anisotropy: u8,
    filter: TexFilter,
    frame_limit: FrameLimit,
    /// The display's refresh rate (the host's monitor; 60 by default).
    refresh_hz: u32,
}

impl QualityState {
    const DEFAULT: QualityState = QualityState {
        applied: None,
        scale: 1.0,
        ao: None,
        shadows: None,
        shadow_cascades: None,
        post: None,
        surface: None,
        lod_bias: 1.0,
        sharpen: 0.0,
        anisotropy: 1,
        filter: TexFilter::Default,
        frame_limit: FrameLimit::VSync,
        refresh_hz: 60,
    };
}

/// What a lit triangle adds to its vertices: the surface, the gloss and the
/// light set (or, for water, its water set).
#[derive(Clone, Copy, Debug)]
struct SurfTri {
    v: [SurfaceVert; 3],
    gloss: f32,
    metal: u8,
    set: u32,
    /// The local lights that reach the draw (`lights::reach_mask`).
    mask: u32,
    /// A water triangle (`set` is a water set): the water pipelines, after
    /// the batch's other triangles.
    water: bool,
    /// Shaded in bands (`toon.rs`), and what the draw emits besides
    /// (`surface::glow`; the linear tier's is in `linear`).
    toon: Option<[f32; 3]>,
    /// Shaded by the linear tier: `set` is a linear set.
    linear: Option<LinearTri>,
    /// A palette draw's: `gloss` is its flat number.
    palette: bool,
}

/// What a linear draw's triangles carry besides (`linear_tri.wgsl`).
#[derive(Clone, Copy, Debug)]
struct LinearTri {
    /// The draw's tint and emissive, encoded.
    tint: Color,
    emissive: Color,
    /// What the emissive shines times.
    strength: f32,
    /// Under the sun's map.
    receives: bool,
    /// The block its set is in (`linear.rs`).
    block: u8,
}

const NO_SURFACE: SurfaceVert = SurfaceVert {
    pos: trino_core::Vec3::ZERO,
    normal: trino_core::Vec3::ZERO,
    base: Color::WHITE,
    march: 255.0,
    under: Vec2::ZERO,
};

/// The water pipelines and their group 3: the water sets and a copy of
/// the scene's depth (the per-pixel tier's foam reads it).
struct WaterGpu {
    bgl: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
    depth_copy: wgpu::Texture,
    bg: wgpu::BindGroup,
    /// WebGL2's nearest sampler for the depth copy (`depth_as_float`).
    nearest: Option<wgpu::Sampler>,
    /// The scene's size: what a depth copy takes once water reads one. Until
    /// then, and after a while without water, it is one texel to bind.
    size: (u32, u32),
    /// Frames since the last per-pixel water.
    idle: u32,
    /// [`water_pipelines`].
    pipes: Family<WATER_PIPES>,
    /// Groups 0..2 of the water layout (globals, texture, light sets), kept
    /// to build the multisampled set.
    groups: [wgpu::BindGroupLayout; 3],
    /// The same pipelines for the multisampled scene pass, and a
    /// multisampled depth copy: built by the first [`PcRenderer::set_msaa`].
    ms: Option<WaterMs>,
}

/// The water pipelines over a multisampled target (MSAA on). The foam
/// reads the multisampled depth's first sample, as the SSAO does.
struct WaterMs {
    bgl: wgpu::BindGroupLayout,
    depth_copy: wgpu::Texture,
    bg: wgpu::BindGroup,
    pipes: Family<WATER_PIPES>,
}

/// WebGL2's copy of a shader that reads a depth texture. naga's GLSL
/// backend can't `textureLoad` a `texture_depth_2d`, so the binding becomes
/// an unfilterable float texture (WebGPU and wgpu accept a depth view
/// there, [`depth_sample_type`]); and wgpu's GL backend leaves a depth
/// texture's own filter at GL's mipmapped-linear default, which makes it
/// incomplete for a depth format (a `texelFetch` reads 0), so each
/// shader's one depth read samples it through a nearest sampler
/// ([`NEAREST_DEPTH_BINDING`]) at the texel's center.
pub(crate) fn depth_as_float(source: &str) -> String {
    let mut out = source.replace("texture_depth_2d", "texture_2d<f32>");
    for (texture, group, binding) in [("t_scene_depth", 3, 2), ("t_depth", 0, 3)] {
        let read = format!("return textureLoad({texture}, p, 0);");
        if !out.contains(&read) {
            continue;
        }
        let sampler = format!("s_{texture}");
        out = out.replace(
            &read,
            &format!(
                "return textureSampleLevel({texture}, {sampler}, (vec2<f32>(p) + vec2<f32>(0.5)) \
                 / vec2<f32>(textureDimensions({texture})), 0.0).r;"
            ),
        );
        let decl = format!("var {texture}: texture_2d<f32>;");
        out = out.replace(
            &decl,
            &format!("{decl}\n@group({group}) @binding({binding}) var {sampler}: sampler;"),
        );
    }
    out
}

/// The binding of the nearest sampler [`depth_as_float`] adds on WebGL2:
/// the water's group 3 and the AO's group 0.
pub(crate) const NEAREST_DEPTH_BINDING: (u32, u32) = (2, 3);

/// Where [`PcRenderer`] keeps the atmosphere's pass for an 8-bit or HDR
/// scene over a single or multisampled depth.
pub(crate) const fn atmos_slot(hdr: bool, ms: bool) -> usize {
    (hdr as usize) * 2 + ms as usize
}

/// A non-filtering sampler for the WebGL2 depth reads.
pub(crate) fn nearest_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("trino-depth-nearest"),
        ..Default::default()
    })
}

/// The layout entry of that sampler at `binding`.
pub(crate) fn nearest_sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
        count: None,
    }
}

/// How a shader binds the scene's depth: as depth, or on WebGL2 as an
/// unfilterable float texture ([`depth_as_float`]).
pub(crate) fn depth_sample_type(webgl2: bool) -> wgpu::TextureSampleType {
    if webgl2 {
        wgpu::TextureSampleType::Float { filterable: false }
    } else {
        wgpu::TextureSampleType::Depth
    }
}

/// The scene module's source: `shaders.wgsl` and the per-pixel water it
/// shares with the GPU T&L path's water pipelines (`water.wgsl`).
pub(crate) const SCENE_WGSL: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("cut.wgsl"),
    include_str!("water.wgsl"),
    include_str!("layers.wgsl")
);

/// The group 3 layout of the water pipelines: the sets and the scene's
/// depth copy (multisampled with MSAA on). The GPU T&L path's water
/// pipelines (`gpu_tnl::pipelines`) build an equal one.
fn water_bgl(device: &wgpu::Device, multisampled: bool, webgl2: bool) -> wgpu::BindGroupLayout {
    let mut entries = vec![
        // The sets: the GPU T&L path's water displaces its vertices from
        // them too.
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: depth_sample_type(webgl2),
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        },
    ];
    // WebGL2 reads the depth through a nearest sampler (`depth_as_float`).
    if webgl2 {
        entries.push(nearest_sampler_entry(NEAREST_DEPTH_BINDING.0));
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-water-bgl"),
        entries: &entries,
    })
}

/// The two water pipelines for a target with `samples` samples per pixel:
/// `fs_water` (the per-pixel tier, native) and `fs_water_vertex` (the console
/// tiers' combiner: N64 look, 3DS). Translucent: depth-tested, never written.
fn water_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    groups: [&wgpu::BindGroupLayout; 4],
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<WATER_PIPES> {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("trino-water-layout"),
        bind_group_layouts: &groups.map(Some),
        immediate_size: 0,
    });
    let (device, shader) = (device.clone(), shader.clone());
    Family::new(move |i| {
        let fragment = ["fs_water", "fs_water_vertex"][i];
        let attrs = lit_attributes();
        crate::renderer::pipes::render(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-water-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_tri_lit"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: TRI_VERTEX_STRIDE,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attrs,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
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
    })
}

impl MsaaTargets {
    fn bytes(&self) -> u64 {
        memory::view_bytes(&self.color) + memory::texture_bytes(&self.depth_tex)
    }
}

impl WaterGpu {
    fn depth_copy(device: &wgpu::Device, size: (u32, u32), samples: u32) -> wgpu::Texture {
        // A render attachment too: multisampled textures must be one
        // (WebGPU), and WebGL2 copies the depth by drawing it
        // (`depth_blit`).
        let usage = wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-water-depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage,
            view_formats: &[],
        })
    }

    fn bind_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        buf: &wgpu::Buffer,
        depth: &wgpu::Texture,
        nearest: Option<&wgpu::Sampler>,
    ) -> wgpu::BindGroup {
        let view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
        ];
        if let Some(s) = nearest {
            entries.push(wgpu::BindGroupEntry {
                binding: NEAREST_DEPTH_BINDING.0,
                resource: wgpu::BindingResource::Sampler(s),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-water-bg"),
            layout: bgl,
            entries: &entries,
        })
    }

    /// Builds the multisampled set once (MSAA turned on).
    fn ensure_ms(&mut self, device: &wgpu::Device) {
        if self.ms.is_some() {
            return;
        }
        let built = Self::ms_pipelines(device, &self.groups);
        self.install_ms(device, built);
    }

    /// The multisampled set's layout and pipelines: the part of
    /// [`ensure_ms`](Self::ensure_ms) a precompile job runs on a worker.
    fn ms_pipelines(
        device: &wgpu::Device,
        groups: &[wgpu::BindGroupLayout; 3],
    ) -> (wgpu::BindGroupLayout, Family<WATER_PIPES>) {
        let source = SCENE_WGSL.replace("texture_depth_2d", "texture_depth_multisampled_2d");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("trino-shaders-ms-water"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let bgl = water_bgl(device, true, false);
        let [g0, g1, g2] = groups;
        let pipes = water_pipelines(
            device,
            &shader,
            [g0, g1, g2, &bgl],
            MSAA_SAMPLES,
            OFFSCREEN_FORMAT,
        );
        (bgl, pipes)
    }

    /// Finish the multisampled set from built pipelines (its depth copy and
    /// bind group); kept if it already exists.
    fn install_ms(
        &mut self,
        device: &wgpu::Device,
        (bgl, pipes): (wgpu::BindGroupLayout, Family<WATER_PIPES>),
    ) {
        if let Some(there) = &self.ms {
            there.pipes.adopt(&pipes);
            return;
        }
        let depth_copy = Self::depth_copy(device, Self::NONE, MSAA_SAMPLES);
        let bg = Self::bind_group(device, &bgl, &self.buf, &depth_copy, None);
        self.ms = Some(WaterMs {
            bgl,
            depth_copy,
            bg,
            pipes,
        });
    }

    fn target_bytes(&self) -> u64 {
        let of = memory::texture_bytes;
        of(&self.depth_copy) + self.ms.as_ref().map_or(0, |ms| of(&ms.depth_copy))
    }

    /// Free the copies on the GPU at once. The one-texel stand-ins stay: the
    /// water of a render target binds one whatever the screen's size, and
    /// [`hold_depth`](Self::hold_depth) keeps a texture of the size it wants.
    fn destroy_targets(&self) {
        let ms = self.ms.as_ref().map(|ms| &ms.depth_copy);
        for copy in [Some(&self.depth_copy), ms].into_iter().flatten() {
            if (copy.width(), copy.height()) != Self::NONE {
                copy.destroy();
            }
        }
    }

    /// The size of a depth copy nobody reads.
    const NONE: (u32, u32) = (1, 1);

    /// A new size: the next water makes its depth copy again.
    fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        self.size = size;
        self.hold_depth(device, false, Self::NONE);
        self.hold_depth(device, true, Self::NONE);
    }

    /// The depth copy the per-pixel water of this frame reads (`ms`: the
    /// multisampled one), at the scene's size.
    fn ensure_depth(&mut self, device: &wgpu::Device, ms: bool) {
        self.idle = 0;
        self.hold_depth(device, ms, self.size);
    }

    /// A frame ended: without water for `limit` of them, its copies go.
    fn age(&mut self, device: &wgpu::Device, limit: u32) {
        self.idle = self.idle.saturating_add(1);
        if self.idle == limit {
            self.resize(device, self.size);
        }
    }

    /// One depth copy at `size`, and the bind group that reads it.
    fn hold_depth(&mut self, device: &wgpu::Device, ms: bool, size: (u32, u32)) {
        let is = |t: &wgpu::Texture| (t.width(), t.height()) == size;
        if !ms {
            if !is(&self.depth_copy) {
                self.depth_copy = Self::depth_copy(device, size, 1);
                let (copy, nearest) = (&self.depth_copy, self.nearest.as_ref());
                self.bg = Self::bind_group(device, &self.bgl, &self.buf, copy, nearest);
            }
        } else if let Some(w) = self.ms.as_mut().filter(|w| !is(&w.depth_copy)) {
            w.depth_copy = Self::depth_copy(device, size, MSAA_SAMPLES);
            w.bg = Self::bind_group(device, &w.bgl, &self.buf, &w.depth_copy, None);
        }
    }
}

/// What `TexFilter::Default` means on a profile: nearest texels on the PC
/// (pixel art stays crisp, as always), the RDP's 3-point bilinear in the
/// N64 look, bilinear on the 3DS (its GPU default).
fn default_filter(profile: SimProfile) -> TexFilter {
    match profile {
        SimProfile::Native | SimProfile::Web => TexFilter::Point,
        SimProfile::N64 | SimProfile::N3ds => TexFilter::Bilinear,
    }
}

/// Does a 3D texture key sample sprite `id` (its base, its detail layer or
/// one of its surface layers)? Re-uploading or freeing the sprite drops
/// the bind groups that hold its old view.
impl PcFrameTimes {
    /// A draw sent `mesh` up, from `t0` on.
    fn mesh_up(&mut self, mesh: &Mesh, t0: Instant) {
        self.mesh_uploads += 1;
        self.mesh_upload_bytes += gpu_tnl::stream_bytes(mesh);
        self.mesh_upload_us += t0.elapsed().as_micros() as u32;
    }
}

/// What a texture key's `layers` may name.
type Named<'a> = (
    &'a [trino_core::SurfaceLayers],
    &'a [trino_core::Liquid],
    &'a [SurfaceEntry],
);

fn binds_sprite(k: &TexKey, id: u32, (sets, liquids, surfaces): Named) -> bool {
    k.id == id
        || surface_of(surfaces, k.layers).is_some_and(|s| s.set.sprites().any(|s| s.0 == id))
        || liquid_of(liquids, k.layers).is_some_and(|l| l.mask.0 == id)
        || k.detail.is_some_and(|d| d.sprite.0 == id)
        || layer_set(sets, k.layers).is_some_and(|l| l.sprites().any(|s| s.0 == id))
}

/// A batch triangle in painter order: its texture, itself, its per-pixel
/// inputs, how it blends and its place in the pending lists.
type BatchTri = (Option<TexKey>, ScreenTri, Option<SurfTri>, Mode, u32);

/// The set in slot `slot` of a renderer's layer table (0 = none).
fn layer_set(sets: &[trino_core::SurfaceLayers], slot: u16) -> Option<&trino_core::SurfaceLayers> {
    sets.get((slot as usize).checked_sub(1)?)
}

/// The toon surface slot `slot` names, when it names one.
fn toon_of(toons: &[trino_core::ToonSurface], slot: u16) -> Option<&trino_core::ToonSurface> {
    toons.get(trino_core::LayersId(slot).toon()?)
}

/// The liquid slot `slot` names, when it names one.
fn liquid_of(liquids: &[trino_core::Liquid], slot: u16) -> Option<&trino_core::Liquid> {
    liquids.get(trino_core::LayersId(slot).liquid()?)
}

/// A surface with maps as the renderer keeps it: without the detail layer
/// (the draw's), and the slot of its layers (0 = none).
struct SurfaceEntry {
    set: trino_core::Surface,
    layers: u16,
    /// Its march may take the plain module ([`surface::Relief::Plain`]);
    /// `false` by [`PcRenderer::set_plain_march`] alone.
    plain: bool,
}

/// The surface slot `slot` names, when it names one.
fn surface_of(surfaces: &[SurfaceEntry], slot: u16) -> Option<&SurfaceEntry> {
    surfaces.get(trino_core::LayersId(slot).surface()?)
}

/// A draw with a surface palette: the number its texture key names it by,
/// and the tint set of its colors.
#[derive(Clone, Copy)]
struct PaletteDraw {
    slot: u16,
    set: u8,
}

/// The palette `mesh` draws with, if this draw can: per pixel, on the native
/// profile, with the palette's arrays there.
fn palette_of(
    caps: &Caps,
    palettes: &palette::Palettes,
    mesh: &Mesh,
    params: &ModelParams,
) -> Option<PaletteId> {
    let shades = caps.surface_maps
        && caps.light_tier == LightTier::PerPixel
        && params.water.is_none()
        && mesh.has_surf()
        && mesh.has_uvs();
    let there = |id: &PaletteId| palettes.loaded.get(id).is_some_and(palette::Loaded::ready);
    mesh.surf_palette().filter(|id| shades && there(id))
}

/// The four colors a draw of palette `id` names: its own (`colors`), else its
/// material's (`named`, the material's palette). `None`: the file's.
fn palette_colors(
    named: Option<trino_core::surface_set::PaletteRef>,
    id: PaletteId,
    colors: Option<Palette>,
) -> Option<Palette> {
    // (A material read without its palette file holds no colors.)
    let material = named.filter(|n| n.id == id).map(|n| n.tints);
    colors.or(material.filter(|t| *t != [trino_core::Color::rgba(0, 0, 0, 0); 4]))
}

/// The tint set a draw of palette `id` takes: of its own colors (`colors`),
/// else of its material's (`material` is the layers id the draw came with),
/// else the file's.
#[allow(clippy::too_many_arguments)]
fn palette_draw(
    palettes: &mut palette::Palettes,
    queue: &wgpu::Queue,
    surfaces: &[SurfaceEntry],
    (times, misnamed, strict): (&mut PcFrameTimes, &mut bool, bool),
    id: PaletteId,
    colors: Option<Palette>,
    material: trino_core::LayersId,
) -> Option<PaletteDraw> {
    let slot = palettes.slot(id)?;
    let named = surface_of(surfaces, material.0).and_then(|s| s.set.palette);
    if let Some(other) = named.filter(|n| n.id != id)
        && !std::mem::replace(misnamed, true)
    {
        eprintln!(
            "[trino] palette: a material names the palette {:#010x} on a model baked for \
             {:#010x}: the model's is drawn (`cargo xtask scene check` names them).",
            other.id.0, id.0
        );
    }
    let colors = palette_colors(named, id, colors);
    let loaded = palettes.loaded.get_mut(&id)?;
    let set = match colors {
        None => Some(0),
        Some(c) => loaded.tint_set(queue, c),
    };
    if set.is_none() {
        times.palette_tints_refused += 1;
        assert!(
            !strict,
            "strict mode: palette {:#010x} needs more than {} sets of tints in one frame: \
             give its draws fewer sets of colors.",
            id.0,
            palette::TINT_SETS
        );
    }
    Some(PaletteDraw {
        slot,
        set: set.unwrap_or(0) as u8,
    })
}

/// Whether the surface slot `slot` names writes the depth its parallax
/// shows (it takes the depth pipelines).
fn writes_depth(surfaces: &[SurfaceEntry], slot: u16) -> bool {
    surface_of(surfaces, slot)
        .and_then(|s| s.set.parallax)
        .is_some_and(|p| p.depth_mm > 0 && p.writes_depth())
}

/// The id a palette draw's key marches by: its material's `surface` where
/// that has a parallax, else 0.
fn march_of(surfaces: &[SurfaceEntry], surface: Option<SurfaceDraw>) -> u16 {
    let marches =
        |s: &SurfaceDraw| surface_of(surfaces, s.id.0).is_some_and(|e| e.set.parallax.is_some());
    surface.filter(marches).map_or(0, |s| s.id.0)
}

/// How the pipelines of surface slot `slot` read its height: a surface
/// without a parallax has none of the march in its shader, and one with no
/// layers and no shadow of its own has neither in its march.
fn relief_of(
    surfaces: &[SurfaceEntry],
    layer_sets: &[trino_core::SurfaceLayers],
    slot: u16,
) -> surface::Relief {
    use surface::Relief;
    let Some(entry) = surface_of(surfaces, slot) else {
        return Relief::Flat;
    };
    // (The layers its uniform would say: `SurfUniform`.)
    let layered = || layer_set(layer_sets, entry.layers).is_some();
    match entry.set.parallax {
        Some(p) if p.depth_mm > 0 && p.writes_depth() => Relief::Depth,
        Some(p) if p.depth_mm > 0 && entry.plain && !p.casts_shadow() && !layered() => {
            Relief::Plain
        }
        Some(p) if p.depth_mm > 0 => Relief::March,
        _ => Relief::Flat,
    }
}

/// Whether the height surface slot `slot` marches is another surface's,
/// under a decal.
fn is_under(surfaces: &[SurfaceEntry], slot: u16) -> bool {
    surface_of(surfaces, slot)
        .and_then(|s| s.set.parallax)
        .is_some_and(|p| p.is_under())
}

/// The whole repeats under a triangle's least coordinate: taken off all
/// three, its texels stay and the numbers fit [`under_weights`]'.
fn under_base(at: [Vec2; 3]) -> Vec2 {
    let least = |f: fn(Vec2) -> f32| f(at[0]).min(f(at[1])).min(f(at[2])).floor();
    Vec2::new(least(|v| v.x), least(|v| v.y))
}

/// `at - base` in two numbers of 4.12 (`surf_under_tri`): 1/4096 of a repeat,
/// over 16 of them.
fn under_weights(at: Vec2, base: Vec2) -> [u8; 4] {
    let fixed = |v: f32| (v * 4096.0 + 0.5).clamp(0.0, 65535.0) as u16;
    let [a, b] = fixed(at.x - base.x).to_le_bytes();
    let [c, d] = fixed(at.y - base.y).to_le_bytes();
    [a, b, c, d]
}

/// Which pipelines a draw of surface slot `slot` takes (`palette`: a
/// palette's draw, whose slot is the one it marches by): the fill of its
/// shader, and how it reads the height. What a surface doesn't use is in
/// neither.
fn kind_of(
    surfaces: &[SurfaceEntry],
    layer_sets: &[trino_core::SurfaceLayers],
    slot: u16,
    palette: bool,
) -> (surface::Fill, surface::Relief) {
    use surface::Fill;
    let ground = || {
        surface_of(surfaces, slot)
            .and_then(|s| layer_set(layer_sets, s.layers))
            .is_some_and(trino_core::SurfaceLayers::is_extended)
    };
    let under = || {
        surface_of(surfaces, slot)
            .and_then(|s| s.set.parallax)
            .is_some_and(|p| p.is_under())
    };
    let fill = match palette {
        true => Fill::Palette,
        false if under() => Fill::Under,
        false if ground() => Fill::Ground,
        false => Fill::Maps,
    };
    // (A palette marches its own heights: its module has no plain form.)
    let relief = match relief_of(surfaces, layer_sets, slot) {
        surface::Relief::Plain if fill != Fill::Maps => surface::Relief::March,
        relief => relief,
    };
    (fill, relief)
}

/// A draw's surface, where it shades with one.
#[derive(Clone, Copy)]
struct SurfaceDraw {
    id: trino_core::LayersId,
    /// Its packed map is loaded: the pixel's metalness comes from there.
    orm: bool,
}

/// What a surface's group binds beside the others' ([`create_tex3d_bind_group`]).
struct MapBind<'a> {
    views: [&'a wgpu::TextureView; 3],
    /// The fourth layer slot's, in a surface's layout.
    fourth: Option<&'a wgpu::TextureView>,
    sampler: &'a wgpu::Sampler,
    params: &'a wgpu::Buffer,
    /// A palette's layout has its march's numbers where the fourth slot is.
    march: Option<&'a wgpu::Buffer>,
}

/// What a 3D texture bind group gives the surface layers (`layers.wgsl`,
/// ADR 0047): the three slots' and the control texture's views, their
/// sampler and the draw's [`layers::LayerUniform`] (white views and the
/// zero uniform without layers: nothing sampled).
struct LayerBind<'a> {
    views: [&'a wgpu::TextureView; 4],
    sampler: &'a wgpu::Sampler,
    params: &'a wgpu::Buffer,
}

/// A texture of a 3D draw's group, and a sampler.
fn tex_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

/// The layout of a 3D draw's textures: the base, the detail layer, and the
/// surface layers (ADR 0047): three slots and the control texture, their
/// sampler and the draw's parameters.
fn tex3d_entries() -> [wgpu::BindGroupLayoutEntry; 10] {
    [
        tex_entry(0),
        sampler_entry(1),
        tex_entry(2),
        sampler_entry(3),
        tex_entry(4),
        tex_entry(5),
        tex_entry(6),
        tex_entry(7),
        sampler_entry(8),
        wgpu::BindGroupLayoutEntry {
            binding: 9,
            // The vertex stage lifts a liquid by its swell.
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(layers::LayerUniform::SIZE),
            },
            count: None,
        },
    ]
}

/// What a cached bind group's uniform was last written with: the whole
/// repeats a scroll dropped (or a liquid's or a fog's state) and the
/// waterline.
type ScrollState = ([i64; 2], Option<f32>);

/// A 3D texture bind group: the base texture and the detail layer, each
/// with its sampler, the surface layers, and a surface's maps (`layout` is
/// [`surface::surf_bgl`]'s with them).
fn create_tex3d_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    base: (&wgpu::TextureView, &wgpu::Sampler),
    detail: (&wgpu::TextureView, &wgpu::Sampler),
    layers: &LayerBind,
    maps: Option<&MapBind>,
) -> wgpu::BindGroup {
    let fourth = maps
        .and_then(|m| m.fourth)
        .map(|view| wgpu::BindGroupEntry {
            binding: surface::LAYER3_BINDING,
            resource: wgpu::BindingResource::TextureView(view),
        });
    let march = maps
        .and_then(|m| m.march)
        .map(|buffer| wgpu::BindGroupEntry {
            binding: surface::LAYER3_BINDING,
            resource: buffer.as_entire_binding(),
        });
    let maps = maps.map(|m| {
        let view = |i: usize| wgpu::BindGroupEntry {
            binding: surface::MAP_BINDINGS[i],
            resource: wgpu::BindingResource::TextureView(m.views[i]),
        };
        [
            view(0),
            view(1),
            view(2),
            wgpu::BindGroupEntry {
                binding: surface::PARAMS_BINDING,
                resource: m.params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: surface::SAMPLER_BINDING,
                resource: wgpu::BindingResource::Sampler(m.sampler),
            },
        ]
    });
    let entries = [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(base.0),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Sampler(base.1),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: wgpu::BindingResource::TextureView(detail.0),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Sampler(detail.1),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: wgpu::BindingResource::TextureView(layers.views[0]),
        },
        wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::TextureView(layers.views[1]),
        },
        wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::TextureView(layers.views[2]),
        },
        wgpu::BindGroupEntry {
            binding: 7,
            resource: wgpu::BindingResource::TextureView(layers.views[3]),
        },
        wgpu::BindGroupEntry {
            binding: 8,
            resource: wgpu::BindingResource::Sampler(layers.sampler),
        },
        wgpu::BindGroupEntry {
            binding: 9,
            resource: layers.params.as_entire_binding(),
        },
    ];
    let entries: Vec<_> = entries
        .into_iter()
        .chain(maps.into_iter().flatten())
        .chain(fourth)
        .chain(march)
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-tex3d-bg"),
        layout,
        entries: &entries,
    })
}

/// Where a pass draws: the main picture, the 3DS profile's touch screen,
/// or a render target (Bongo-Kart #184, `trino_core::target`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dest {
    Main,
    Second,
    Target(u32),
}

/// A render target's texture (also a sprite: `sprites` holds its bind
/// group), depth buffer and globals.
struct TargetTex {
    size: (u32, u32),
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    globals_bg: wgpu::BindGroup,
    /// Frames since it was last drawn or shown.
    idle: u32,
}

/// The second screen's own target, globals and blit source.
struct SecondScreen {
    size: (u32, u32),
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    globals_bg: wgpu::BindGroup,
    blit_bg: wgpu::BindGroup,
}

/// Offscreen color target + its view + the matching depth buffer.
fn create_targets(
    device: &wgpu::Device,
    size: (u32, u32),
    views: bool,
) -> (
    wgpu::Texture,
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::Texture,
) {
    let extent = wgpu::Extent3d {
        width: size.0,
        height: size.1,
        depth_or_array_layers: 1,
    };
    let offscreen_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-offscreen"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        // Seen as sRGB by the draws that blend in linear light (`blend.rs`).
        view_formats: blend::view_formats(views),
    });
    let offscreen_view = offscreen_tex.create_view(&wgpu::TextureViewDescriptor::default());
    // Depth buffer for the 3D triangle pipeline (sprites test Always).
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        // Read back by the screen-space AO passes; copied for the water's
        // depth foam.
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
    (offscreen_tex, offscreen_view, depth_view, depth_tex)
}

/// The pipelines of [`water_pipelines`].
pub(crate) const WATER_PIPES: usize = 2;

/// Samples per pixel when multisampling is on.
pub const MSAA_SAMPLES: u32 = 4;

/// The scene pipelines of one target ([`scene_pipelines`]): sprite, tri,
/// tri clamp, lit, then tri, tri clamp and lit for blended triangles, the
/// same three for additive ones (`Blend::Add`), the 2D triangles, the two of
/// a fade, then tri and lit cut by a draw's alpha cutoff and multiplying
/// (`Blend::Multiply`).
pub(crate) const SCENE_PIPES: usize = 17;

/// `fs_fade_paint`'s blend: by what the mark left in the destination's alpha,
/// so a pixel already painted (alpha 1) is left alone, and the alpha becomes
/// 1 again.
const FADE_PAINT: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
        dst_factor: wgpu::BlendFactor::DstAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::REPLACE,
};

/// `Blend::Add` (ADR 0043 §2): the source weighted by its alpha, added to
/// what is there; the destination's alpha kept.
const ADDITIVE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// `Blend::Multiply` (ADR 0085): what is there times the source, which holds
/// white where the draw's alpha is 0 (`mul_mix`); the destination's alpha
/// kept.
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
/// The shader and layouts the scene pipelines are built from, kept so the
/// multisampled set ([`PcRenderer::set_msaa`]) is only built when asked for.
#[derive(Clone)]
pub(crate) struct SceneSources {
    shader: wgpu::ShaderModule,
    sprite_layout: wgpu::PipelineLayout,
    tri_layout: wgpu::PipelineLayout,
    lit_layout: wgpu::PipelineLayout,
}

/// The screen-space triangle vertex (`TriVertex`): position, color, depth,
/// params, UV, the detail layer's UV and the surface layers' weights.
fn tri_attributes() -> [wgpu::VertexAttribute; 7] {
    [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 8,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 24,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 28,
            shader_location: 3,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 32,
            shader_location: 4,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint16x2,
            offset: 88,
            shader_location: 10,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Unorm8x4,
            offset: 92,
            shader_location: 11,
        },
    ]
}

/// The lit vertex: the triangle's attributes plus the per-pixel inputs
/// (world position, normal, base color, light set, gloss).
fn lit_attributes() -> Vec<wgpu::VertexAttribute> {
    let extra = [
        (wgpu::VertexFormat::Float32x3, 40, 5),
        (wgpu::VertexFormat::Float32x3, 52, 6),
        (wgpu::VertexFormat::Float32x4, 64, 7),
        (wgpu::VertexFormat::Float32, 80, 8),
        (wgpu::VertexFormat::Float32, 84, 9),
    ];
    let mut a = tri_attributes().to_vec();
    a.extend(
        extra
            .iter()
            .map(|&(format, offset, shader_location)| wgpu::VertexAttribute {
                format,
                offset,
                shader_location,
            }),
    );
    a
}

/// How a batch triangle meets what is behind it (its pipeline family).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Opaque,
    /// Opaque, cut by its draw's alpha cutoff.
    Cut,
    /// Blended by alpha ([`blends`]).
    Blend,
    /// Added (`Blend::Add`).
    Add,
    /// Multiplied (`Blend::Multiply`).
    Multiply,
}

/// Whether a batch triangle blends with what is behind it: a vertex alpha
/// below 255, or a tiled (model) texture with texels below full alpha.
/// Billboards' textures are cut out at half alpha (`fs_tri_clamp`)
/// and stay opaque unless their tint blends.
fn blends(tri: &ScreenTri, tex: Option<TexKey>, alpha_texture: impl Fn(u32) -> bool) -> bool {
    tri.colors.iter().any(|c| c.a < 255)
        || tex.is_some_and(|t| t.wrap != TexWrap::Cutout && alpha_texture(t.id))
}

/// What a draw says about blending beyond its colors, kept by each of its
/// pending triangles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Mix {
    /// `Blend::Add`.
    add: bool,
    /// `Blend::Multiply`.
    multiply: bool,
    /// `DrawFlags::BLEND`: blended at full alpha too.
    blend: bool,
    /// `gpu_tnl::order_rank`.
    order: u8,
    /// What an opaque draw leaves out ([`PcRenderer::cut_of`]).
    cut: Option<Cut>,
}

impl Mix {
    /// A draw that says nothing.
    const PLAIN: Mix = Mix {
        add: false,
        multiply: false,
        blend: false,
        order: -trino_core::DrawFlags::ORDER_MIN as u8,
        cut: None,
    };

    /// Of a draw with `params` that leaves `cut` out, on a target with `caps`.
    fn of(params: &ModelParams, caps: &Caps, cut: Option<Cut>) -> Mix {
        let mut mix = Mix {
            add: params.blend == trino_core::Blend::Add,
            multiply: params.blend == trino_core::Blend::Multiply && caps.draw_modes,
            cut,
            ..Mix::PLAIN
        };
        if caps.draw_order {
            mix.blend = params.flags.blend();
            mix.order = gpu_tnl::order_rank(params);
        }
        mix
    }

    /// How a batch triangle of the draw meets the frame, `blended`: it is
    /// among the batch's translucent ones ([`batch_keys`]).
    fn mode(&self, blended: bool) -> Mode {
        match (blended, self) {
            (false, Mix { cut: Some(_), .. }) => Mode::Cut,
            (false, _) => Mode::Opaque,
            (true, Mix { add: true, .. }) => Mode::Add,
            (true, Mix { multiply: true, .. }) => Mode::Multiply,
            (true, _) => Mode::Blend,
        }
    }
}

/// A stretch of [`merge_back_to_front`]'s stream.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BlendRun {
    /// CPU triangles (indices into its `cpu` slice).
    Cpu(std::ops::Range<usize>),
    /// GPU copies (indices into its `gpu` slice).
    Gpu(std::ops::Range<usize>),
}

/// The batch's blended work in one back-to-front stream: `cpu` (the CPU
/// path's blended triangles, [`batch_keys`]' keys, sorted) and `gpu` (the GPU
/// path's translucent copies, `(order, painter key, draw)` sorted), both by
/// their order, then by [`trino_core::render3d::painter_key`] (view depth,
/// farther first). A triangle as far as a copy goes first, and a mark over a
/// marched surface counts as the farthest of its order.
fn merge_back_to_front(cpu: &[(u64, u64)], gpu: &[(u8, u64, u32)]) -> Vec<BlendRun> {
    let cpu_at = |&(group, key): &(u64, u64)| {
        let far = if group & BY_DEPTH != 0 { key >> 32 } else { 0 };
        ((group >> ORDER_AT) as u8, far)
    };
    let gpu_at = |&(order, key, _): &(u8, u64, u32)| (order, key >> 32);
    let (mut c, mut g) = (0, 0);
    let mut runs = Vec::new();
    while c < cpu.len() || g < gpu.len() {
        let next_gpu = gpu.get(g).map(gpu_at);
        let end = c + cpu[c..]
            .iter()
            .take_while(|k| next_gpu.is_none_or(|n| cpu_at(k) <= n))
            .count();
        if end > c {
            runs.push(BlendRun::Cpu(c..end));
            c = end;
        }
        let next_cpu = cpu.get(c).map(cpu_at);
        let end = g + gpu[g..]
            .iter()
            .take_while(|k| next_cpu.is_none_or(|n| gpu_at(k) < n))
            .count();
        if end > g {
            runs.push(BlendRun::Gpu(g..end));
            g = end;
        }
    }
    runs
}

/// A blended triangle's [`batch_keys`] group: this bit, the draw's order from
/// [`ORDER_AT`], then [`BY_DEPTH`] or a marched mark's surface and texture.
const BLENDED: u64 = 1 << 62;
const ORDER_AT: u32 = 49;
/// All the blended but a decal's over a marched surface.
const BY_DEPTH: u64 = 1 << 48;

/// The batch's sort keys, `(group, painter key)` ascending:
///
/// - **opaque** triangles grouped by texture (one bind per group) and
///   pipeline (plain / lit, whole / cut), each group in painter order: the
///   z-buffer resolves the order between groups;
/// - **blended** triangles (bit 62, [`blends`], or [`Mix`]) after every
///   opaque one: they write no depth, so only the order makes the nearer
///   cover the farther, and a texture group drawn first would have hidden
///   the opaque triangles behind it. By their draws' order; in one order,
///   first the decals over a marched surface (`under`, [`is_under`]): each
///   lies on an opaque one, so they are grouped by surface and texture. In
///   depth order among the other marks (another pipeline and other maps) they
///   would cut the stream into a draw call per switch. Then the rest of the
///   order ([`BY_DEPTH`]) in painter order across textures and pipelines;
/// - **water** (bit 63) last: it blends over what the batch drew under it,
///   and writes no depth.
fn batch_keys(
    tris: &[ScreenTri],
    tex: &[Option<TexKey>],
    surf: &[Option<SurfTri>],
    mix: &[Mix],
    alpha_texture: impl Fn(u32) -> bool,
    under: impl Fn(u16) -> bool,
) -> Vec<(u64, u64)> {
    let mut keys: Vec<(u64, u64)> = tris
        .iter()
        .enumerate()
        .map(|(i, tri)| {
            let t = tex.get(i).copied().flatten();
            let group = match t {
                Some(t) => (((t.id as u64) << 2) | t.wrap as u64) + 1,
                None => 0,
            };
            // Per-pixel lit triangles group apart too (another pipeline):
            // interleaved with plain ones in depth order they cut the batch
            // into a draw call per switch.
            let s = surf.get(i).copied().flatten();
            let lit = s.is_some() as u64;
            let painter = trino_core::render3d::painter_key(tri.depth, i);
            let mix = mix.get(i).copied().unwrap_or(Mix::PLAIN);
            let kind = group << 2 | lit << 1 | mix.cut.is_some() as u64;
            if s.is_some_and(|s| s.water) {
                (1 << 63 | kind, painter)
            } else if mix.cut.is_some() {
                // (Its texture's alpha is a cut, no opacity.)
                (kind, painter)
            } else if mix.add || mix.multiply || mix.blend || blends(tri, t, &alpha_texture) {
                // Additive triangles (`Blend::Add`) sort among the blended
                // ones: adding commutes, blending over them doesn't. So do
                // the multiplying ones.
                let within = match t.filter(|t| under(t.layers)) {
                    Some(t) => (t.layers as u64) << 32 | t.id as u64,
                    None => BY_DEPTH,
                };
                (BLENDED | (mix.order as u64) << ORDER_AT | within, painter)
            } else {
                (kind, painter)
            }
        })
        .collect();
    keys.sort_unstable();
    keys
}

/// A sprite instance's attributes (`batch::Instance`).
fn instance_attributes() -> [wgpu::VertexAttribute; 7] {
    [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 8,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 16,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 3,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 32,
            shader_location: 4,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 40,
            shader_location: 5,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: 20,
            shader_location: 6,
        },
    ]
}

/// The scene pipelines ([`SCENE_PIPES`]) of a target with `samples` samples
/// per pixel, each built at its first use.
fn scene_pipelines(
    device: &wgpu::Device,
    src: &SceneSources,
    samples: u32,
    format: wgpu::TextureFormat,
) -> Family<SCENE_PIPES> {
    let (device, src) = (device.clone(), src.clone());
    Family::new(move |i| scene_pipeline(&device, &src, samples, format, i))
}

/// Pipeline `i` of [`scene_pipelines`] ([`SCENE_PIPES`] has the order).
fn scene_pipeline(
    device: &wgpu::Device,
    src: &SceneSources,
    samples: u32,
    format: wgpu::TextureFormat,
    i: usize,
) -> wgpu::RenderPipeline {
    let SceneSources {
        shader,
        sprite_layout,
        tri_layout,
        lit_layout,
    } = src;
    let instance_attrs = instance_attributes();

    let make_sprite_pipeline = |samples: u32, fragment: &str, blend, write_mask| {
        crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-sprite-pipeline"),
                layout: Some(sprite_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_sprite"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_STRIDE,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &instance_attrs,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                // Sprites are 2D overlay: draw in submission order, never test
                // or write depth (matches the N64's rdpq sprite path).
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
    };
    const ALPHA: wgpu::BlendState = wgpu::BlendState::ALPHA_BLENDING;
    let tri_attrs = tri_attributes();
    let make_tri_pipeline = |fragment: &str, samples: u32, depth_write: bool, blend| {
        crate::renderer::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-tri-pipeline"),
                layout: Some(tri_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_tri"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: TRI_VERTEX_STRIDE,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &tri_attrs,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                // Real per-pixel occlusion: interpenetrating meshes (a cap
                // through a head) resolve correctly, which no painter sort can.
                // Blended triangles test but never write: what is behind
                // them and drawn later still shows through.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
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
    };
    let make_lit_pipeline = |fragment: &str, samples: u32, depth_write: bool, blend| {
        lit_tri_pipeline(
            device,
            lit_layout,
            shader,
            ("vs_tri_lit", fragment),
            (format, samples),
            depth_write,
            blend,
        )
    };
    let sprite = |fragment: &str, blend, mask| make_sprite_pipeline(samples, fragment, blend, mask);
    let tri = |fragment: &str, write, blend| make_tri_pipeline(fragment, samples, write, blend);
    let lit = |fragment: &str, write, blend| make_lit_pipeline(fragment, samples, write, blend);
    let all = wgpu::ColorWrites::ALL;
    match i {
        0 => sprite("fs_sprite", Some(ALPHA), all),
        1 => tri("fs_tri", true, ALPHA),
        2 => tri("fs_tri_clamp", true, ALPHA),
        3 => lit("fs_tri_lit", true, ALPHA),
        4 => tri("fs_tri", false, ALPHA),
        5 => tri("fs_tri_clamp", false, ALPHA),
        6 => lit("fs_tri_lit", false, ALPHA),
        7 => tri("fs_tri_add", false, ADDITIVE),
        8 => tri("fs_tri_clamp_add", false, ADDITIVE),
        9 => lit("fs_tri_lit", false, ADDITIVE),
        10 => tri2d::pipeline(device, sprite_layout, shader, samples, format),
        11 => sprite("fs_fade_mark", None, wgpu::ColorWrites::ALPHA),
        12 => sprite("fs_fade_paint", Some(FADE_PAINT), all),
        13 => tri("fs_tri_cut", true, ALPHA),
        14 => lit("fs_tri_lit_cut", true, ALPHA),
        15 => tri("fs_tri_mul", false, MULTIPLY),
        16 => lit("fs_tri_lit_mul", false, MULTIPLY),
        _ => unreachable!("no scene pipeline {i}"),
    }
}

/// A pipeline over the lit vertices ([`lit_attributes`]): the lit triangles'
/// and the linear tier's.
fn lit_tri_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vs, fs): (&str, &str),
    (format, samples): (wgpu::TextureFormat, u32),
    depth_write: bool,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    let lit_attrs = lit_attributes();
    crate::renderer::pipes::render(
        device,
        wgpu::RenderPipelineDescriptor {
            label: Some("trino-lit-pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: TRI_VERTEX_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &lit_attrs,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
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

/// How a scene pass treats the multisampled targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MsPass {
    /// Single-sampled: MSAA off, the second screen, the 2D after the AO.
    Off,
    /// Multisampled, the scene's last pass: the color resolves into the
    /// offscreen target, the depth is kept when the AO pass reads it.
    Resolve { keep_depth: bool },
    /// Multisampled, more of the scene to come in another pass (the
    /// per-pixel water reads a copy of the depth in between): color and
    /// depth are stored, nothing resolves yet.
    Hold,
}

/// A full-screen draw of one texture.
type FullDraw = (wgpu::RenderPipeline, wgpu::BindGroup);

/// The multisampled color and depth of the scene pass (resolved into the
/// offscreen target).
struct MsaaTargets {
    /// The color's format: the picture's, or the post stack's HDR one.
    format: wgpu::TextureFormat,
    /// The color can be read by a shader.
    sampled: bool,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// The depth texture itself: the per-pixel water copies it.
    depth_tex: wgpu::Texture,
}

/// `sampled`: the color can be read (linear blending copies it where it
/// can't view it as sRGB, `views`).
fn create_msaa_targets(
    device: &wgpu::Device,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    views: bool,
    sampled: bool,
) -> MsaaTargets {
    let extent = wgpu::Extent3d {
        width: size.0,
        height: size.1,
        depth_or_array_layers: 1,
    };
    let make = |label, format, usage, view_formats| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent,
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats,
        })
    };
    let target = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
    let color = make(
        "trino-msaa-color",
        format,
        if sampled {
            target | wgpu::TextureUsages::TEXTURE_BINDING
        } else {
            target
        },
        blend::view_formats(views && format == OFFSCREEN_FORMAT),
    );
    // The SSAO pass reads it; the per-pixel water copies it.
    let depth_tex = make(
        "trino-msaa-depth",
        wgpu::TextureFormat::Depth32Float,
        target | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    MsaaTargets {
        format,
        sampled,
        color: view(&color),
        depth: view(&depth_tex),
        depth_tex,
    }
}

/// Scratch target of the VI pass (copied back into the offscreen target).
fn create_vi_target(device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-vi"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OFFSCREEN_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn create_blit_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-blit-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Uniform buffer contents; layout mirrored by `Globals` in shaders.wgsl.
fn globals_bytes(width: u32, height: u32, n64_look: bool) -> [u8; 16] {
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&(width as f32).to_le_bytes());
    b[4..8].copy_from_slice(&(height as f32).to_le_bytes());
    b[8..12].copy_from_slice(&(n64_look as u32).to_le_bytes());
    b
}

/// `TRINO_POWER=low|high`: the adapter to ask for where a machine has
/// two (an iGPU and a discrete GPU), for measurements. Default: wgpu's.
fn power_from_env() -> wgpu::PowerPreference {
    match std::env::var("TRINO_POWER").as_deref() {
        Ok("low") => wgpu::PowerPreference::LowPower,
        Ok("high") => wgpu::PowerPreference::HighPerformance,
        _ => wgpu::PowerPreference::default(),
    }
}

/// `TRINO_PC_TNL` ([`pc_tnl_setting`]). The console profiles always keep
/// the CPU path.
fn hw_tnl_from_env() -> bool {
    pc_tnl_setting(std::env::var("TRINO_PC_TNL").ok().as_deref())
}

/// `TRINO_PC_TNL`'s value: `cpu` (or `0`, `off`) keeps every draw on the
/// CPU T&L; `gpu`, `auto` and anything else (unset too) send the draws
/// `pc_gpu_check` accepts to the GPU.
fn pc_tnl_setting(value: Option<&str>) -> bool {
    !matches!(value, Some("cpu" | "0" | "off"))
}

/// `TRINO_PC_TNL_THREADS`: workers of the native profile's CPU T&L (1 =
/// the calling thread only). Default: the machine's parallelism, at most 8.
/// The precompile workers: `TRINO_THREADS` (`auto`, `N`, `-N`), else all
/// logical CPUs but one, at least one ([`trino_core::ThreadSetting`]).
fn precompile_threads_from_env() -> u32 {
    let setting = std::env::var("TRINO_THREADS")
        .ok()
        .and_then(|v| trino_core::ThreadSetting::parse(&v))
        .unwrap_or_default();
    setting.resolve(available_cpus())
}

/// Logical CPUs (1 when the OS won't say; 1 on the Web).
pub fn available_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

/// The cache file of `info`'s adapter in `dir`, opened into a
/// [`wgpu::PipelineCache`] (`None` without `PIPELINE_CACHE` or a key).
/// A missing, foreign or corrupt file starts an empty cache (`fallback`).
fn open_pipeline_cache(
    device: &wgpu::Device,
    info: &wgpu::AdapterInfo,
    dir: &std::path::Path,
) -> Option<CacheFile> {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return None;
    }
    let key = wgpu::util::pipeline_cache_key(info)?;
    let path = dir.join(format!("{key}.bin"));
    let data = std::fs::read(&path).ok();
    // SAFETY: the data is what `PipelineCache::get_data` wrote for an
    // adapter with this key; wgpu and the driver validate its header and
    // `fallback` starts empty when they reject it.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("trino-pipeline-cache"),
            data: data.as_deref(),
            fallback: true,
        })
    };
    Some(CacheFile { cache, path })
}

fn tnl_threads_from_env() -> usize {
    std::env::var("TRINO_PC_TNL_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(8)
        })
        .max(1)
}

impl PcRenderer {
    /// Renderer that presents to a window.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn new_windowed(
        window: Arc<winit::window::Window>,
        profile: SimProfile,
    ) -> Result<Self, RendererError> {
        Self::new_windowed_with(window, profile, &RendererOptions::default()).await
    }

    /// [`new_windowed`](Self::new_windowed) with [`RendererOptions`] (the
    /// runner's pipeline cache folder).
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn new_windowed_with(
        window: Arc<winit::window::Window>,
        profile: SimProfile,
        options: &RendererOptions,
    ) -> Result<Self, RendererError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| RendererError::Surface(e.to_string()))?;
        let size = window.inner_size();
        let mut r = Self::init(
            instance,
            Some((surface, size.width.max(1), size.height.max(1))),
            profile,
            options,
        )
        .await?;
        // A game window honors TRINO_AO=off|on|mask (headless renderers,
        // the tests', never read it).
        if let Some(view) = std::env::var("TRINO_AO")
            .ok()
            .and_then(|v| AoView::parse(&v))
        {
            r.set_ao_view(view);
        }
        // And TRINO_STEREO=anaglyph|side-by-side|left|right|flip[:slider]
        // (the 3DS profile's stereo preview, issue #63).
        if let Some((view, slider)) = std::env::var("TRINO_STEREO")
            .ok()
            .and_then(|v| StereoView::parse_with_slider(&v))
        {
            r.set_stereo_view(view);
            r.set_stereo_slider(slider);
        }
        // And TRINO_CVD=protanopia|deuteranopia|tritanopia|grayscale.
        if let Some(mode) = std::env::var("TRINO_CVD")
            .ok()
            .and_then(|v| trino_core::CvdMode::parse(&v))
        {
            r.set_cvd_view(mode);
        }
        // And TRINO_SHADOWS=off|debug.
        if let Some(view) = std::env::var("TRINO_SHADOWS")
            .ok()
            .and_then(|v| ShadowView::parse(&v))
        {
            r.set_shadow_view(view);
        }
        r.view_from_env();
        Ok(r)
    }

    /// Renderer that presents to a browser canvas (the Web backend, issue
    /// #47), `width`×`height` physical pixels: WebGPU where the browser has
    /// it ([`WebBackend::Auto`] falls back to WebGL2 when `navigator.gpu`
    /// gives no adapter), or the API `backend` names.
    #[cfg(target_arch = "wasm32")]
    pub async fn new_canvas(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
        profile: SimProfile,
        backend: WebBackend,
    ) -> Result<Self, RendererError> {
        /// A page's display: wgpu creates canvas surfaces against one.
        #[derive(Debug)]
        struct WebDisplay;
        impl wgpu::rwh::HasDisplayHandle for WebDisplay {
            fn display_handle(
                &self,
            ) -> Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
                let raw = wgpu::rwh::RawDisplayHandle::Web(wgpu::rwh::WebDisplayHandle::new());
                // SAFETY: a web display handle holds no pointer; it stays
                // valid for the page's life.
                Ok(unsafe { wgpu::rwh::DisplayHandle::borrow_raw(raw) })
            }
        }
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(WebDisplay));
        desc.backends = match backend {
            WebBackend::Auto => wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL,
            WebBackend::WebGpu => wgpu::Backends::BROWSER_WEBGPU,
            WebBackend::WebGl2 => wgpu::Backends::GL,
        };
        if backend == WebBackend::WebGpu && !wgpu::util::is_browser_webgpu_supported().await {
            return Err(RendererError::NoAdapter(
                "this browser gives no WebGPU adapter (try ?backend=webgl2)".into(),
            ));
        }
        let instance = wgpu::util::new_instance_with_webgpu_detection(desc).await;
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| RendererError::Surface(e.to_string()))?;
        Self::init(
            instance,
            Some((surface, width.max(1), height.max(1))),
            profile,
            &RendererOptions::default(),
        )
        .await
    }

    /// Offscreen-only renderer for tests and tooling.
    ///
    /// Its instance gives the driver no debug names ([`headless_flags`]):
    /// tests create renderers on parallel threads, and naming objects then
    /// crashed RADV's Vulkan loader (GitHub #94). `WGPU_DEBUG=1` turns the
    /// names back on for a debugger or a capture tool.
    pub async fn new_headless(profile: SimProfile) -> Result<Self, RendererError> {
        Self::new_headless_with(profile, &RendererOptions::default()).await
    }

    /// [`new_headless`](Self::new_headless) with [`RendererOptions`] (tests
    /// of the pipeline cache file).
    pub async fn new_headless_with(
        profile: SimProfile,
        options: &RendererOptions,
    ) -> Result<Self, RendererError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.flags = headless_flags();
        let instance = wgpu::Instance::new(desc);
        Self::init(instance, None, profile, options).await
    }

    /// What a host that shares its device ([`with_device`](Self::with_device))
    /// asks of `adapter` beyond its own needs, as far as it goes.
    pub fn shared_features(adapter: &wgpu::Adapter) -> wgpu::Features {
        adapter.features() & wgpu::Features::RG11B10UFLOAT_RENDERABLE
    }

    /// Offscreen renderer on an existing device — the editor viewport path:
    /// sharing eframe's device lets the offscreen texture be registered
    /// directly as an egui texture (render-to-texture, zero copies).
    ///
    /// Of what the host may leave out, `PostSettings::precision` at `Bits32`
    /// needs [`shared_features`](Self::shared_features) in its device.
    pub fn with_device(device: wgpu::Device, queue: wgpu::Queue, profile: SimProfile) -> Self {
        let gl = device.adapter_info().backend == wgpu::Backend::Gl;
        let limits = BackendLimits {
            webgl2: gl,
            no_packed_targets: !(device.features())
                .contains(wgpu::Features::RG11B10UFLOAT_RENDERABLE),
            no_view_formats: blend::copies_forced() || gl,
            ..BackendLimits::default()
        };
        Self::build(
            device,
            queue,
            None,
            profile,
            "editor device".into(),
            limits,
            None,
        )
    }

    async fn init(
        instance: wgpu::Instance,
        surface: Option<(wgpu::Surface<'static>, u32, u32)>,
        profile: SimProfile,
        options: &RendererOptions,
    ) -> Result<Self, RendererError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: surface.as_ref().map(|(s, _, _)| s),
                power_preference: power_from_env(),
                ..Default::default()
            })
            .await
            .map_err(|e| RendererError::NoAdapter(e.to_string()))?;
        let info = adapter.get_info();
        // WebGL2 (wgpu's GL backend in a browser) has the downlevel WebGL2
        // limits: no storage buffers, 16 KB uniform blocks, no sampling of
        // multisampled depth. A PC without a Vulkan driver gets the same
        // backend and goes the same way: its shaders are translated to GLSL
        // too, which can't `textureLoad` a depth texture.
        let float = adapter.get_texture_format_features(post::HDR_FORMAT);
        // (The GL backend lists the 32-bit float format's use, which WebGL2
        // has with `EXT_color_buffer_float`, and not the feature; WebGPU
        // can't use it without.)
        let packed = wgpu::Features::RG11B10UFLOAT_RENDERABLE;
        let packed_ok = packed_renders(
            &adapter.get_texture_format_features(post::PACKED_FORMAT),
            adapter.features().contains(packed),
            info.backend == wgpu::Backend::Gl,
        );
        let limits = BackendLimits {
            webgl2: info.backend == wgpu::Backend::Gl,
            no_float_targets: !float
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
                || !float
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE),
            no_packed_targets: !packed_ok,
            no_view_formats: blend::copies_forced()
                || !adapter
                    .get_downlevel_capabilities()
                    .flags
                    .contains(wgpu::DownlevelFlags::VIEW_FORMATS),
        };

        // Compressed textures where the adapter samples them: BC on every
        // desktop GPU (`TRINO_BC=0` leaves it off, the runner then uploads
        // decoded pixels), ETC2 and ASTC on phones (the Web's KTX2
        // textures transcode to whichever the browser has).
        let bc_off = std::env::var("TRINO_BC").is_ok_and(|v| v == "0");
        // Timestamps time the GPU's frame for dynamic resolution (#55).
        let mut wanted = wgpu::Features::TEXTURE_COMPRESSION_ETC2
            | wgpu::Features::TEXTURE_COMPRESSION_ASTC
            | wgpu::Features::TIMESTAMP_QUERY
            | packed;
        // A persistent pipeline cache where the driver offers one (Vulkan,
        // issue #101), only when the host gives it a folder.
        if options.pipeline_cache_dir.is_some() {
            wanted |= wgpu::Features::PIPELINE_CACHE;
        }
        if !bc_off {
            wanted |= wgpu::Features::TEXTURE_COMPRESSION_BC;
        }
        let required_features = adapter.features() & wanted;
        let base = if limits.webgl2 {
            wgpu::Limits::downlevel_webgl2_defaults()
        } else {
            wgpu::Limits::downlevel_defaults()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("trino-pc"),
                required_features,
                // Downlevel limits, but the adapter's real texture size:
                // a 4K or ultrawide window (surface) and full-resolution
                // pictures need more than downlevel's 2048.
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d.min(8192),
                    ..base
                },
                ..Default::default()
            })
            .await
            .map_err(|e| RendererError::Device(e.to_string()))?;

        let surface = surface.map(|(surface, width, height)| {
            let surface_caps = surface.get_capabilities(&adapter);
            // Prefer a non-sRGB format so 8-bit colors pass through the blit
            // unchanged (retro palettes must not get gamma-shifted twice).
            // 8-bit formats first: some compositors (Wayland) list 16-bit
            // normalized formats ahead of them, and those need a device
            // feature (TEXTURE_FORMAT_16BIT_NORM) the renderer does not
            // request — picking one panicked at pipeline creation.
            use wgpu::TextureFormat as F;
            let format = [F::Bgra8Unorm, F::Rgba8Unorm]
                .into_iter()
                .find(|f| surface_caps.formats.contains(f))
                .or_else(|| {
                    surface_caps
                        .formats
                        .iter()
                        .copied()
                        .find(|f| !f.is_srgb() && f.required_features().is_empty())
                })
                .unwrap_or(surface_caps.formats[0]);
            let config = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width,
                height,
                present_mode: wgpu::PresentMode::AutoVsync,
                alpha_mode: surface_caps.alpha_modes[0],
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            };
            surface.configure(&device, &config);
            SurfaceState {
                surface,
                config,
                modes: surface_caps.present_modes.clone(),
            }
        });

        // Browsers hide the GPU's name from WebGPU pages.
        let shown = if info.name.is_empty() {
            "browser adapter"
        } else {
            &info.name
        };
        let name = format!("{shown} ({:?})", info.backend);
        let cache = options
            .pipeline_cache_dir
            .as_deref()
            .and_then(|dir| open_pipeline_cache(&device, &info, dir));
        let mut r = Self::build(device, queue, surface, profile, name, limits, cache);
        r.gpu_class = bench::classify_adapter(&info);
        r.watch_device();
        Ok(r)
    }

    fn build(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface: Option<SurfaceState>,
        profile: SimProfile,
        adapter_name: String,
        limits: BackendLimits,
        cache: Option<CacheFile>,
    ) -> Self {
        let (cache, cache_file) = match cache {
            Some(c) => (Some(c.cache), Some(c.path)),
            None => (None, None),
        };
        let pipe_entry = pipes::DeviceEntry::new(cache);
        let _pipes = pipes::scope(&pipe_entry);
        let device_bc = device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let internal_size = profile.internal_resolution();
        let mut caps = profile.caps();
        // The picture size games see is the internal resolution (the
        // native profile's table says 1080p, its picture starts at 640×480).
        caps.screen_width = internal_size.0 as u16;
        caps.screen_height = internal_size.1 as u16;
        // The N64 profile emulates the console's output (3-point filtering,
        // RGBA5551 + dither) by default; TRINO_LOOK=off|n64 overrides.
        let n64_look = match std::env::var("TRINO_LOOK").as_deref() {
            Ok("off" | "0" | "native") => false,
            Ok("n64" | "1" | "on") => true,
            _ => profile == SimProfile::N64,
        };
        // The look reads every sprite with its own three points.
        caps.sprite_filter &= !n64_look;
        // Strict mode: enforce the profile's Caps at development time.
        let strict = matches!(std::env::var("TRINO_STRICT").as_deref(), Ok("1" | "true"));

        let (offscreen_tex, offscreen_view, depth_view, depth_tex) =
            create_targets(&device, internal_size, !limits.no_view_formats);

        // The 3DS GPU samples textures bilinearly by default (citro2d), so
        // its sim profile does too; N64/native use nearest (the N64's
        // 3-point filter is emulated in the shader instead).
        let sprite_filter = if profile == SimProfile::N3ds {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-sprite-sampler"),
            mag_filter: sprite_filter,
            min_filter: sprite_filter,
            ..Default::default()
        });
        // 3D draws choose per draw (`TexFilter`): nearest and linear, each
        // wrapping and clamped (the N64 look filters in the shader, from
        // nearest texels).
        let tex3d_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-tex3d-nearest"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        let clamp_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-clamp-nearest"),
            ..Default::default()
        });
        let tex3d_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-tex3d-linear"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let clamp_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-clamp-linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let tex3d_linear_mip = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-tex3d-linear-mip"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let clamp_linear_mip = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-clamp-linear-mip"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // The window blit stays nearest: consoles output at native
        // resolution; the integer upscale is a PC artifact and must not blur.
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trino-blit-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let source = SCENE_WGSL;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shaders.wgsl"),
            source: wgpu::ShaderSource::Wgsl(if limits.webgl2 {
                depth_as_float(source).into()
            } else {
                source.into()
            }),
        });

        // Group 0: globals uniform (internal resolution).
        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-globals-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &globals_buf,
            0,
            &globals_bytes(internal_size.0, internal_size.1, n64_look),
        );
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-globals-bg"),
            layout: &globals_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        // Group layout shared by sprite textures and the blit source.
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-texture-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let sprite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-sprite-layout"),
            bind_group_layouts: &[Some(&globals_bgl), Some(&texture_bgl)],
            immediate_size: 0,
        });

        // 3D triangle pipeline: same offscreen target; vertex colors
        // modulated by one texture per segment (white when untextured) and
        // its detail layer (white when none).
        let tex3d_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-tex3d-bgl"),
            entries: &tex3d_entries(),
        });
        let tri_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-tri-layout"),
            bind_group_layouts: &[Some(&globals_bgl), Some(&tex3d_bgl)],
            immediate_size: 0,
        });

        // Lit pipeline: the same vertices with the per-pixel inputs, and
        // the frame's light sets in group 2.
        let lights_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-lights-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let lights_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-light-sets"),
            size: (lights::SET_BYTES * lights::MAX_SETS) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-lights-bg"),
            layout: &lights_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: lights_buf.as_entire_binding(),
            }],
        });
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-lit-layout"),
            bind_group_layouts: &[Some(&globals_bgl), Some(&tex3d_bgl), Some(&lights_bgl)],
            immediate_size: 0,
        });
        let sources = SceneSources {
            shader,
            sprite_layout,
            tri_layout,
            lit_layout,
        };
        let scene_pipes = scene_pipelines(&device, &sources, 1, OFFSCREEN_FORMAT);

        // Water: the lit vertices, groups 0..2 as the lit pipeline (the
        // light sets stay bound) and the water sets + the scene's depth in
        // group 3. Translucent: depth-tested, never written.
        let water_bgl = water_bgl(&device, false, limits.webgl2);
        let water_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-water-sets"),
            size: (water::SET_BYTES * water::MAX_SETS) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_pipes = water_pipelines(
            &device,
            &sources.shader,
            [&globals_bgl, &tex3d_bgl, &lights_bgl, &water_bgl],
            1,
            OFFSCREEN_FORMAT,
        );
        let water_depth = WaterGpu::depth_copy(&device, WaterGpu::NONE, 1);
        let water_nearest = limits.webgl2.then(|| nearest_sampler(&device));
        let water = WaterGpu {
            bg: WaterGpu::bind_group(
                &device,
                &water_bgl,
                &water_buf,
                &water_depth,
                water_nearest.as_ref(),
            ),
            nearest: water_nearest,
            bgl: water_bgl,
            buf: water_buf,
            depth_copy: water_depth,
            size: internal_size,
            idle: 0,
            pipes: water_pipes,
            groups: [globals_bgl.clone(), tex3d_bgl.clone(), lights_bgl.clone()],
            ms: None,
        };

        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-blit-layout"),
            bind_group_layouts: &[Some(&texture_bgl)],
            immediate_size: 0,
        });
        let blit_format = surface
            .as_ref()
            .map(|s| s.config.format)
            .unwrap_or(OFFSCREEN_FORMAT);
        let blit_pipeline = crate::renderer::pipes::render(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-blit-pipeline"),
                layout: Some(&blit_layout),
                vertex: wgpu::VertexState {
                    module: &sources.shader,
                    entry_point: Some("vs_blit"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &sources.shader,
                    entry_point: Some("fs_blit"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: blit_format,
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

        let blit_bind_group =
            create_blit_bind_group(&device, &texture_bgl, &offscreen_view, &blit_sampler);
        // The 3DS profile simulates the touch screen too.
        let second = (profile == SimProfile::N3ds).then(|| {
            let size = (320, 240);
            let (tex, view, depth_view, _) = create_targets(&device, size, !limits.no_view_formats);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-globals-2"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, &globals_bytes(size.0, size.1, false));
            let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("trino-globals-bg-2"),
                layout: &globals_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            });
            let blit_bg = create_blit_bind_group(&device, &texture_bgl, &view, &blit_sampler);
            SecondScreen {
                size,
                tex,
                view,
                depth_view,
                globals_bg,
                blit_bg,
            }
        });
        // VI pass: reads the offscreen target (through the blit bind group)
        // into a scratch texture of the same format.
        let vi_pipeline = crate::renderer::pipes::render(
            &device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-vi-pipeline"),
                layout: Some(&blit_layout),
                vertex: wgpu::VertexState {
                    module: &sources.shader,
                    entry_point: Some("vs_blit"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &sources.shader,
                    entry_point: Some("fs_vi_dedither"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: OFFSCREEN_FORMAT,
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

        let white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-white"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_view = white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let no_layers = layers::LayerUniform::NONE.buffer(&device, &queue);
        let white_bg = create_tex3d_bind_group(
            &device,
            &tex3d_bgl,
            (&white_view, &tex3d_nearest),
            (&white_view, &tex3d_nearest),
            &LayerBind {
                views: [&white_view; 4],
                sampler: &tex3d_nearest,
                params: &no_layers,
            },
            None,
        );
        let tex_filter = default_filter(profile);

        let instance_capacity = 1024 * INSTANCE_STRIDE;
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-instances"),
            size: instance_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tri_capacity = 3 * 1024 * TRI_VERTEX_STRIDE;
        let tri_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-tri-verts"),
            size: tri_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // What the constructor built is not the first frame's.
        let pipes_at_start = pipe_entry
            .render_thread
            .load(std::sync::atomic::Ordering::Relaxed);
        PcRenderer {
            device,
            queue,
            surface,
            offscreen_view,
            offscreen_tex,
            depth_view,
            depth_tex,
            scene_pipes,
            scissor: None,
            tri2d_verts: Vec::new(),
            tri2d_buf: None,
            alpha_cutoff: None,
            fading: Fading::Whole,
            back_faces: false,
            translucent_shadows: false,
            sources,
            ms_pipelines: None,
            msaa: 1,
            webgl2: limits.webgl2,
            depth_blit: None,
            msaa_targets: None,
            lights_buf,
            lights_bg,
            blit_pipeline,
            blit_bind_group,
            blit_sampler,
            sprite_bgl: texture_bgl,
            sampler,
            globals_bg,
            globals_buf,
            instance_buf,
            instance_capacity,
            tri_buf,
            tri_capacity,
            sprites: HashMap::new(),
            texture_formats: HashMap::new(),
            runtime: Default::default(),
            tex3d: HashMap::new(),
            scrolled3d: HashMap::new(),
            layer_phases: layers::LayerPhases::default(),
            waterline: None,
            layer_sets: Vec::new(),
            liquids: Vec::new(),
            liquid_slots: HashMap::new(),
            liquid_warned: false,
            layer_slots: HashMap::new(),
            toons: Vec::new(),
            toon_slots: HashMap::new(),
            toon_gpu: None,
            surfaces: Vec::new(),
            surface_slots: HashMap::new(),
            last_surface: None,
            surface_gpu: None,
            palettes: Default::default(),
            palette_misnamed: false,
            tex3d_bgl,
            tex3d_nearest,
            tex3d_linear,
            clamp_nearest,
            clamp_linear,
            tex3d_linear_mip,
            clamp_linear_mip,
            mipmaps_on: std::env::var("TRINO_MIPS").as_deref() != Ok("0"),
            white_view,
            white_bg,
            no_layers,
            tex_filter,
            meshes: HashMap::new(),
            masks: Default::default(),
            dyn_slots: Vec::new(),
            dyn_used: 0,
            dyn_limit: trino_core::dynamic_mesh::DEFAULT_MESHES_PER_FRAME as usize,
            dyn_kept: 0,
            kept: Default::default(),
            dyn_drawing: false,
            both: Vec::new(),
            shapes: Default::default(),
            dyn_shape: None,
            dyn_calls: 0,
            dyn_dropped: Vec::new(),
            fonts: HashMap::new(),
            commands: Vec::new(),
            frame_stats: FrameStats::default(),
            n64: N64Split::default(),
            pc_gpu_off: [0; PcGpuReject::COUNT],
            last_pc_gpu_off: [0; PcGpuReject::COUNT],
            draw_report: draw_report::DrawReport::default(),
            probing: false,
            kept_plants: true,
            times: PcFrameTimes::default(),
            last_times: PcFrameTimes::default(),
            last_stats: FrameStats::default(),
            tri_verts: Vec::new(),
            pending_tris: Vec::new(),
            pending_tex: Vec::new(),
            pending_mix: Vec::new(),
            pending_glow: Vec::new(),
            pending_paint: Vec::new(),
            pending_surf: Vec::new(),
            locals: LightList::EMPTY,
            poses: Vec::new(),
            pose_cache: trino_core::render3d::PoseCache::new(Vec::new()),
            wetness: 0.0,
            ao: None,
            ao_view: AoView::Game,
            ao_pass: None,
            ao_pass_ms: None,
            ao_copy: None,
            atmos: None,
            atmos_passes: [None, None, None, None],
            light_sets: lights::LightSets::default(),
            linear: None,
            linear_sets: linear::LinearSets::default(),
            skies: sky::Skies::default(),
            base_lit: 0,
            mix_warned: false,
            unnamed_warned: false,
            data_maps: false,
            linear_gpu: None,
            linear_blend: trino_core::lit::LinearBlend::OFF,
            in_text: false,
            cmd_linear: false,
            blend_gpu: None,
            scene_asked: false,
            view_formats: !limits.no_view_formats,
            blend_copies: false,
            msaa_sampled: false,
            water_state: WaterState::NONE,
            wind: None,
            sway: 0,
            water_sets: water::WaterSets::default(),
            water,
            shadows: ShadowFrame::OFF,
            shadow_game: None,
            shadow_view: std::env::var("TRINO_SHADOWS")
                .ok()
                .and_then(|v| ShadowView::parse(&v))
                .unwrap_or_default(),
            view: Default::default(),
            pending_shadow: Vec::new(),
            shadow_pipes: None,
            shadow_pipes_ms: None,
            map_casters: Vec::new(),
            lamp_marks: Vec::new(),
            lamp_casters: Vec::new(),
            lamp_own: HashMap::new(),
            mesh_revs: HashMap::new(),
            mesh_rev: 0,
            map_own: Default::default(),
            sun_casters: Default::default(),
            cascade_atlas: None,
            cascades_asked: false,
            cascades_lit: false,
            cascade_maps: Vec::new(),
            map_cuts: Vec::new(),
            sprite_rev: 0,
            sampling_rev: 0,
            cast_surfaces: Vec::new(),
            joint_poses: Default::default(),
            map_world: Vec::new(),
            shadow_map: None,
            shadow_map_ms: None,
            blob_softness: None,
            surf_scratch: Box::new(SurfaceScratch::new()),
            camera: Camera3::default(),
            light: DEFAULT_LIGHT,
            tnl_ctx: None,
            tnl_scratch: Box::new(TnlScratch::new()),
            clear: Color::BLACK,
            caps,
            profile,
            internal_size,
            n64_look,
            vi_dedither: true,
            cvd_view: trino_core::CvdMode::Off,
            cvd: None,
            cvd_filter: trino_core::CvdMode::Off,
            post: None,
            speed_blur: None,
            post_view: std::env::var("TRINO_POST")
                .ok()
                .and_then(|v| PostView::parse(&v))
                .unwrap_or_default(),
            post_targets: false,
            hdr_sets: [None, None],
            post_pass: None,
            post_scaled: None,
            luts: HashMap::new(),
            post_used: false,
            post_seed: 0,
            hdr_ok: !limits.no_float_targets,
            packed_ok: !limits.no_float_targets && !limits.no_packed_targets,
            float: post::HDR_FORMAT,
            parked: FloatPasses::default(),
            warm_float: post::HDR_FORMAT,
            warm_waiting: Default::default(),
            before: Default::default(),
            asked: Vec::new(),
            layer: None,
            stereo: stereo::Stereo::new(),
            stereo_start: Box::new(TopState {
                camera: Camera3::default(),
                light: DEFAULT_LIGHT,
                locals: LightList::EMPTY,
                game_filter: TexFilter::Default,
                wetness: 0.0,
                water: WaterState::NONE,
                shadow_game: None,
                shadows: ShadowFrame::OFF,
            }),
            stereo_view: StereoView::Off,
            stereo_slider: 1.0,
            stereo_pass: None,
            flash_level: 0.0,
            flash_monitor: trino_core::FlashMonitor::new(),
            flash_frames: 0,
            vi_pipeline,
            vi_tex: None,
            memory: memory::Memory::new(),
            strict,
            safe_area: None,
            window_safe: [0.0; 4],
            ui_stats: None,
            second,
            screen: 0,
            main_cmds: 0,
            main_tris: 0,
            targets: HashMap::new(),
            target: None,
            bc: device_bc,
            adapter_name,
            hw_tnl: hw_tnl_from_env(),
            gpu: None,
            pipe_entry,
            cache_file,
            warm: precompile::Warmup::default(),
            paced: cfg!(target_arch = "wasm32"),
            follow_ups: 0,
            blend_drawn: None,
            drawn: Drawn::default(),
            precompile_threads: precompile_threads_from_env(),
            pipes_at_begin: pipes_at_start,
            cache_unsaved: false,
            warm_hold: None,
            globals_bgl,
            cpu_jobs: Vec::new(),
            job_ctxs: Vec::new(),
            workers: Vec::new(),
            tnl_threads: tnl_threads_from_env(),
            quality: QualityState::DEFAULT,
            scene: None,
            upscale: None,
            dynres: None,
            gpu_timer: None,
            gpu_timer_tried: false,
            gpu_zones: None,
            gpu_zones_tried: false,
            opaque_bands: true,
            march_cut: true,
            plain_march: true,
            host_frame_us: None,
            last_gpu_us: 0,
            tex3d_aniso: None,
            game_filter: TexFilter::Default,
            gpu_class: trino_core::GpuClass::Unknown,
            no_present: false,
        }
    }

    /// Fill the pose cache for a layered draw (issue #136) on the serial
    /// path, before any mesh reads it (shadows, batches, CPU workers).
    fn prepare_pose(&mut self, model: ModelId, params: &ModelParams) {
        if params
            .anim
            .is_none_or(|a| a.pose == 0 || a.pose >= trino_core::AnimRef::JOINTS)
        {
            return;
        }
        if let Some((tmdl, layout)) = self.meshes.get(&model.0) {
            let mesh = Mesh::from_layout(tmdl, layout).with_poses(&self.poses);
            self.pose_cache.prepare_growing(&mesh, params.anim);
        }
    }

    /// Register a baked TMDL mesh under a stable handle. Re-uploading the
    /// same id replaces the content (live reload).
    pub fn upload_mesh(&mut self, id: ModelId, tmdl: Vec<u8>) {
        let layout = match Mesh::from_tmdl(&tmdl) {
            Ok(m) => {
                // A model past the profile's skeleton budget (the PC's N64
                // and 3DS profiles keep the consoles' 32 joints and two
                // weights, issue #178): strict mode says so, like it does
                // for textures.
                if self.strict {
                    let (joints, wide) = (m.joint_count(), m.has_wide_skin());
                    if joints > self.caps.max_joints as usize {
                        panic!(
                            "strict mode: model {id:?} has {joints} joints, over the {:?} \
                             profile's {} (the console's rigid limb model): ship a per-platform \
                             variant with a reduced skeleton (ADR 0009, ADR 0055)",
                            self.caps.family, self.caps.max_joints
                        );
                    }
                    if wide && self.caps.max_skin_weights < 4 {
                        panic!(
                            "strict mode: model {id:?} skins four weights per vertex, over the \
                             {:?} profile's {}: ship a per-platform variant (ADR 0009, ADR 0055)",
                            self.caps.family, self.caps.max_skin_weights
                        );
                    }
                }
                // (A console's bake has no helper joints, ADR 0114.)
                match self.profile.is_native() {
                    true => m.layout(&tmdl),
                    false => m.without_helpers().layout(&tmdl),
                }
            }
            Err(e) => panic!("mesh {id:?}: invalid TMDL blob: {e:?}"),
        };
        // Resident on the GPU at register when the GPU T&L path is on;
        // otherwise (and after a re-upload) at its first GPU draw.
        if self.gpu_tnl_active() && self.memory.policy.meshes == MeshUpload::FirstDraw {
            // The pipelines still come with the load, not with a draw.
            self.ensure_gpu_tnl();
            if let Some(gpu) = &mut self.gpu {
                gpu.forget_mesh(id.0);
            }
        } else if self.gpu_tnl_active() {
            let mesh = Mesh::from_layout(&tmdl, &layout);
            self.ensure_gpu_tnl();
            if let Some(gpu) = &mut self.gpu {
                // A model with submeshes is resident one stream per
                // submesh (the old ones go: the count may have changed); one
                // without, the whole mesh under slot 0.
                gpu.forget_mesh(id.0);
                for slot in gpu_tnl::slots(&layout) {
                    gpu.upload_mesh(
                        &self.device,
                        &self.queue,
                        gpu_tnl::mesh_key(id.0, slot),
                        &mesh.with_submesh(slot),
                    );
                }
            }
        } else if let Some(gpu) = &mut self.gpu {
            gpu.forget_mesh(id.0);
        }
        self.joint_poses.forget(id.0);
        self.memory.kept.forget(id.0);
        self.memory.kept.whole(id, tmdl.len());
        self.memory.grown = true;
        self.meshes.insert(id.0, (tmdl, layout));
        self.mesh_written(id.0);
        self.pose_cache.clear();
    }

    /// A mesh has new content: a shadow map kept from before is stale.
    fn mesh_written(&mut self, key: u32) {
        self.mesh_rev += 1;
        self.mesh_revs.insert(key, self.mesh_rev);
        self.palettes.forget_mesh(key);
    }

    /// Send the draws `pc_gpu_check` accepts to the GPU (the default on the
    /// native profile; `TRINO_PC_TNL=cpu` starts with it off), or keep
    /// every draw on the CPU T&L — the A/B switch for regressions and
    /// bisecting. The console profiles always keep the CPU path. Takes
    /// effect at the next draw.
    pub fn set_hw_tnl(&mut self, on: bool) {
        self.hw_tnl = on;
    }

    /// Does the GPU T&L path take draws now ([`PcRenderer::set_hw_tnl`],
    /// the native profile, not the N64 look)?
    pub fn hw_tnl(&self) -> bool {
        self.gpu_tnl_active()
    }

    /// `id`'s streams on the GPU, those that aren't there yet.
    fn make_resident(&mut self, id: u32) {
        if !self.gpu_tnl_active() {
            return;
        }
        self.ensure_gpu_tnl();
        let (Some((tmdl, layout)), Some(gpu)) = (self.meshes.get(&id), &mut self.gpu) else {
            return;
        };
        if !layout.has_vertices() {
            return;
        }
        let mesh = Mesh::from_layout(tmdl, layout);
        for slot in gpu_tnl::slots(layout) {
            let key = gpu_tnl::mesh_key(id, slot);
            if !gpu.has_mesh(key) {
                gpu.upload_mesh(&self.device, &self.queue, key, &mesh.with_submesh(slot));
            }
        }
    }

    /// The [`PcRenderer::set_hw_tnl`] switch itself (on a console profile
    /// too, where it has no effect).
    pub fn hw_tnl_setting(&self) -> bool {
        self.hw_tnl
    }

    /// Workers of the native profile's CPU T&L (1 = on the calling thread;
    /// default `TRINO_PC_TNL_THREADS` or the machine's parallelism, at most
    /// 8). The triangles and counters are the same for any count.
    pub fn set_tnl_threads(&mut self, threads: usize) {
        // A browser's wasm has no threads (no SharedArrayBuffer build).
        self.tnl_threads = if cfg!(target_arch = "wasm32") {
            1
        } else {
            threads.max(1)
        };
    }

    pub fn tnl_threads(&self) -> usize {
        self.tnl_threads
    }

    /// Bytes of mesh vertices resident on the GPU (the GPU T&L path's
    /// buffers, uploaded once per mesh), and of the plants kept there.
    pub fn resident_mesh_bytes(&self) -> u64 {
        self.gpu.as_ref().map_or(0, |g| g.resident_bytes())
    }

    /// Whether one of the frame's per-pixel lamps may light a plant of `run`.
    fn lamp_reaches(&self, run: &trino_core::foliage::PlantRun<'_>) -> bool {
        if self.caps.light_tier != LightTier::PerPixel {
            return false;
        }
        // The box holds the roots grown by the plants' reach; a plant's
        // sphere, and the wind, reach that much farther.
        let wind = self.wind.map_or(0.0, |f| f.reach(run.max.y - run.min.y));
        let grow = run.reach + wind;
        self.locals.as_slice().iter().any(|l| {
            // (Not `clamp`: a damaged blob's box may be inside out.)
            let near = |v: f32, lo: f32, hi: f32| v - v.max(lo).min(hi);
            let d = Vec3::new(
                near(l.pos.x, run.min.x, run.max.x),
                near(l.pos.y, run.min.y, run.max.y),
                near(l.pos.z, run.min.z, run.max.z),
            );
            let within = l.radius + grow;
            d.dot(d) < within * within
        })
    }

    /// Whether a run of plants is kept on the GPU and thinned there (the
    /// default) or sent plant by plant: what a bench compares.
    pub fn set_kept_plants(&mut self, on: bool) {
        self.kept_plants = on;
    }

    fn gpu_tnl_active(&self) -> bool {
        self.hw_tnl && self.profile.is_native() && !self.n64_look
    }

    /// Vertex buffers the GPU path created for meshes so far (uploads, and
    /// a dynamic mesh growing past its buffer): drawing the same dynamic
    /// meshes frame after frame adds none.
    pub fn mesh_buffers_created(&self) -> u64 {
        self.gpu.as_ref().map_or(0, |g| g.buffers_created())
    }

    /// A `draw_mesh` call that draws nothing, for the frame to say.
    fn drop_mesh(&mut self, call: u32, mesh: &DynamicMesh<'_>, reason: DropReason) {
        self.frame_stats.dynamic_rejected += 1;
        if self.dyn_dropped.len() < trino_core::dynamic_mesh::MAX_DROPS_LISTED {
            self.dyn_dropped.push(DroppedMesh {
                call,
                vertices: mesh.vertices.len() as u32,
                triangles: (mesh.indices.len() / 3) as u32,
                reason,
            });
        }
    }

    /// Vertices of this frame's dynamic meshes kept for the shadow maps: a
    /// frame's own, never the ones before it (a leak shows in no picture).
    pub fn mapped_dynamic_vertices(&self) -> usize {
        self.map_own.points.len()
    }

    /// Joint matrices held for this frame's [`Renderer::push_joint_pose`]
    /// calls.
    pub fn joint_matrices(&self) -> usize {
        self.joint_poses.len()
    }

    /// Models drawn at rest because their answer of
    /// [`Renderer::push_joint_pose`] was another frame's or another model's
    /// (each said once on stderr).
    pub fn joint_poses_refused(&self) -> usize {
        self.joint_poses.refused()
    }

    /// The frame's next dynamic slot and its key.
    fn dynamic_slot(&mut self) -> (usize, u32) {
        let k = self.dyn_used;
        if k == self.dyn_slots.len() {
            let key = ModelId::from_path(&format!("trino/dynamic-mesh/{k}")).0;
            // (Its vertices are the game's, each frame's its own.)
            self.memory.kept.read(key);
            self.dyn_slots.push((key, Vec::new()));
            self.draw_report.name(key, &format!("dynamic mesh {k}"));
        }
        self.dyn_used += 1;
        (k, self.dyn_slots[k].0)
    }

    /// Hold the checked dynamic mesh of slot `k` as a TMDL blob in
    /// `meshes`, for what reads vertices on the CPU. Nothing allocates once
    /// a slot has held a mesh this big.
    fn write_dynamic_blob(&mut self, k: usize, mesh: &DynamicMesh<'_>) -> bool {
        self.retire_dynamic(k);
        let (key, spare) = &mut self.dyn_slots[k];
        let (key, blob) = (*key, std::mem::take(spare));
        self.write_blob(key, blob, mesh)
    }

    /// The checked `mesh` as the TMDL blob of `key` in `meshes`, in the memory
    /// of `blob`.
    fn write_blob(&mut self, key: u32, mut blob: Vec<u8>, mesh: &DynamicMesh<'_>) -> bool {
        let Some(len) = mesh.tmdl_len() else {
            return false;
        };
        blob.clear();
        blob.resize(len, 0);
        let layout = mesh
            .write_tmdl(&mut blob)
            .ok()
            .and_then(|_| Mesh::from_tmdl(&blob).ok())
            .map(|m| m.layout(&blob));
        let Some(layout) = layout else {
            return false;
        };
        self.meshes.insert(key, (blob, layout));
        true
    }

    /// Draw the dynamic mesh `key` stands for as a baked model's draw: every
    /// path (GPU or CPU, translucent, water, lit) and the stereo recording.
    /// The parameters it was drawn with, whether the GPU path took it, and
    /// where its jobs start if the CPU's did; both, for the flush to settle.
    fn draw_as_model(
        &mut self,
        key: u32,
        matrix: &Mat34,
        params: &ModelParams,
    ) -> (ModelParams, bool, Option<usize>) {
        let params = ModelParams {
            anim: None,
            shadow: trino_core::shadow::ShadowCast::None,
            ..*params
        };
        let gpu_draws = self.frame_stats.tnl.pc_gpu_draws;
        let jobs = self.cpu_jobs.len();
        self.dyn_drawing = true;
        self.draw_model_matrix(ModelId(key), matrix, Material::VertexLit, &params);
        self.dyn_drawing = false;
        let both = self.both.last().is_some_and(|b| b.job >= jobs);
        let on_gpu = both || self.frame_stats.tnl.pc_gpu_draws != gpu_draws;
        (
            params,
            on_gpu,
            (self.cpu_jobs.len() != jobs).then_some(jobs),
        )
    }

    /// Take back the CPU's jobs from the `jobs`th on, and with them what was
    /// recorded on both paths.
    fn undo_jobs(&mut self, jobs: usize) {
        self.cpu_jobs.truncate(jobs);
        while let Some(b) = self.both.pop_if(|b| b.job >= jobs) {
            if let Some(gpu) = &mut self.gpu {
                gpu.settle(b.draw, None);
            }
        }
    }

    /// Whether the texture of a draw of `mesh` blends: its vertices are read
    /// on the CPU ([`see_through`]).
    fn texture_blends(&self, mesh: &DynamicMesh<'_>, params: &ModelParams) -> bool {
        let own = mesh.texture.filter(|_| mesh.uvs);
        params.water.is_none()
            && self.alpha_cutoff.is_none()
            && (params.texture.or(own))
                .and_then(|t| self.sprites.get(&t.0))
                .is_some_and(|e| e.alpha && !e.cutout)
    }

    /// Take slot `k` out of `meshes`, keeping its blob's memory.
    fn retire_dynamic(&mut self, k: usize) {
        let (key, spare) = &mut self.dyn_slots[k];
        if let Some((blob, _)) = self.meshes.remove(key)
            && blob.capacity() > 0
        {
            *spare = blob;
        }
    }

    /// The shadow of a dynamic mesh in slot `key`: on the sun's map and the
    /// lamps' its triangles are kept here, in the world, as the frame's end
    /// reads them.
    fn cast_dynamic_shadow(
        &mut self,
        key: u32,
        mesh: &DynamicMesh<'_>,
        matrix: &Mat34,
        params: &ModelParams,
    ) {
        let (sun, lamp) = (self.map_casters.len(), self.lamp_casters.len());
        self.cast_shadow(ModelId(key), matrix, params);
        if self.map_casters.len() == sun && self.lamp_casters.len() == lamp {
            return;
        }
        let sway = self.map_casters[sun..]
            .iter()
            .chain(&self.lamp_casters[lamp..])
            .find_map(|c| c.sway);
        let root = sway::root_of(matrix);
        let own = &mut self.map_own;
        let (point, first) = (own.points.len(), own.indices.len());
        own.points.extend(mesh.vertices.iter().map(|v| {
            let w = matrix.transform_point(v.position);
            let w = [w.x, w.y, w.z];
            sway.map_or(w, |s| s.moved(root, w))
        }));
        let sunk = self.map_casters[sun..].iter().any(|c| c.sink > 0.0);
        if sunk || self.shadows.settings().is_some_and(|s| s.normal_bias > 0.0) {
            let to_world = matrix.normal_map();
            own.normals.resize(point, trino_core::Vec3::ZERO);
            let normals = mesh.vertices.iter();
            (own.normals).extend(normals.map(|v| to_world.apply(v.normal).normalized()));
        }
        own.indices.extend_from_slice(mesh.indices);
        let run = first..own.indices.len();
        let mut cut = false;
        for c in self.map_casters[sun..]
            .iter_mut()
            .chain(&mut self.lamp_casters[lamp..])
        {
            c.own = Some((point, run.clone()));
            cut |= !c.cuts.is_empty();
        }
        if cut {
            own.uvs.resize(point, [0.0; 2]);
            let uvs = mesh.vertices.iter().map(|v| [v.uv.x, v.uv.y]);
            own.uvs.extend(uvs);
        }
        if self.lamp_casters.len() > lamp {
            // Another shape in the slot, or other holes, is another caster to
            // a kept map.
            let points = &own.points[point..];
            let uvs = if cut { &own.uvs[point..] } else { &[] };
            let kept = self.lamp_own.entry(key).or_default();
            if kept.rev == 0
                || kept.points != points
                || kept.indices != mesh.indices
                || kept.uvs != uvs
            {
                self.mesh_rev += 1;
                *kept = LampOwn {
                    points: points.to_vec(),
                    indices: mesh.indices.to_vec(),
                    uvs: uvs.to_vec(),
                    rev: self.mesh_rev,
                };
            }
        }
    }

    /// Build the GPU T&L path's pipelines and buffers (on first use).
    fn ensure_gpu_tnl(&mut self) {
        let _pipes = pipes::scope(&self.pipe_entry);
        self.warm_wait(precompile::JobKind::GpuTnl);
        if self.msaa > 1 {
            self.warm_wait(precompile::JobKind::GpuTnlMs);
        }
        let samples = self.msaa;
        if self.gpu.is_none() {
            self.warm_wait(precompile::JobKind::GpuTnl);
        }
        let _pipes = pipes::scope(&self.pipe_entry);
        let gpu = self.gpu.get_or_insert_with(|| {
            new_gpu_tnl(
                &self.device,
                [&self.globals_bgl, &self.tex3d_bgl, &self.water.groups[2]],
                self.webgl2,
            )
        });
        if samples > 1 {
            gpu.ensure_ms(&self.device, samples);
        }
    }

    /// Build ahead the passes this renderer would otherwise compile the
    /// first time a frame needs them (issue #101, ADR 0031). `Background`
    /// runs them on [`precompile_threads`](Self::precompile_threads)
    /// workers while frames keep presenting; `Blocking` returns when they
    /// are built. The Web has no threads: after each frame it hands the
    /// browser one pipeline, or one pass that is no set of them, once the
    /// last one is compiled (ADR 0113), and a `Blocking` request hands over
    /// all of it at once without waiting to see it compiled. A request made while another
    /// runs waits behind it, and no frame builds the rest at once for it.
    /// One that names the scene's precision (`EVERYTHING`, or
    /// `with_precision` of 32 bits) takes the other precision's passes off
    /// the queue. Never run by the constructors: eager pipelines in every
    /// renderer made parallel headless tests crash on RADV (#94).
    pub fn precompile(
        &mut self,
        request: &trino_core::PrecompileRequest,
    ) -> trino_core::PrecompileStatus {
        self.ask(request, None)
    }

    /// A host's own request, which a game may have preceded with one of its
    /// own before the first frame (the Web's `WebConfig::precompile`): what
    /// the game asked for stands. It counts as asked first, and where the
    /// game named the scene's precision, that one is kept; where it named
    /// none, the host's counts.
    #[doc(hidden)]
    pub fn precompile_default(
        &mut self,
        request: &trino_core::PrecompileRequest,
    ) -> trino_core::PrecompileStatus {
        if self.asked.is_empty() {
            return self.precompile(request);
        }
        let games = self.asked.iter().rev().find_map(|a| self.named_float(a));
        let named = games.or_else(|| self.named_float(request));
        self.ask(request, Some(named))
    }

    /// A texture of numbers was uploaded (a manifest `kind`, issue #365):
    /// from here on every warm-up asked for builds the pipelines that draw
    /// with maps too ([`trino_core::PrecompileRequest::with_surfaces`]). The
    /// hosts call it as they load; a game without such textures builds none.
    /// What was asked before the first one (a host that warms up and then
    /// loads, a group loaded later) gets them too.
    pub fn note_data_map(&mut self) {
        if std::mem::replace(&mut self.data_maps, true) {
            return;
        }
        self.ask_surfaces();
        self.finish_if_blocking();
    }

    /// Wait for the jobs where a warm-up asked for was blocking.
    fn finish_if_blocking(&mut self) {
        let blocking = trino_core::PrecompileMode::Blocking;
        if self.asked.iter().any(|a| a.mode == blocking) {
            self.warm_finish();
        }
    }

    /// Have every warm-up asked for cover the draws with maps, those asked
    /// before too.
    fn ask_surfaces(&mut self) {
        for w in &mut self.warm_waiting {
            w.request.surfaces = true;
        }
        for a in &mut self.asked {
            a.surfaces = true;
        }
        self.replay_asked();
    }

    /// [`ask_surfaces`](Self::ask_surfaces) for the first surface of `fill`:
    /// the warm-ups asked before it are narrowed to what frames draw with.
    fn ask_for_a_new_fill(&mut self, fill: surface::Fill) {
        // (Before they are copied: `precompile_plan` finds a request
        // unchanged in the copy.)
        for asked in &mut self.asked {
            asked.surfaces = true;
        }
        self.before[fill as usize] = self.asked.clone();
        self.ask_surfaces();
    }

    /// The pipelines the surfaces seen so far take, by [`surface::Fill`] and
    /// [`surface::Relief`]: the flat maps' always, a palette's flat ones once
    /// a palette is loaded, the others once a surface takes them. (A depth
    /// surface takes the march's too, while its own are on their way.)
    fn surfaces_seen(&self) -> [[bool; surface::Relief::COUNT]; surface::Fill::ALL.len()] {
        use surface::{Fill, Relief};
        let mut seen = [[false; Relief::COUNT]; Fill::ALL.len()];
        seen[Fill::Maps as usize][Relief::Flat as usize] = true;
        seen[Fill::Palette as usize][Relief::Flat as usize] = !self.palettes.is_empty();
        for (i, s) in self.surfaces.iter().enumerate() {
            let slot = trino_core::LayersId::of_surface(i).0;
            let palette = s.set.palette.is_some();
            let (fill, relief) = kind_of(&self.surfaces, &self.layer_sets, slot, palette);
            let of = &mut seen[fill as usize];
            of[Relief::Flat as usize] = true;
            match relief {
                Relief::Flat => {}
                Relief::March | Relief::Plain => of[relief as usize] = true,
                Relief::Depth => {
                    of[Relief::March as usize] = true;
                    of[Relief::Depth as usize] = true;
                }
            }
        }
        seen
    }

    /// Queue again everything that was asked, for what could not be planned
    /// when it was: only what is not built yet becomes a job.
    fn replay_asked(&mut self) {
        let float = self.asked.iter().rev().find_map(|a| self.named_float(a));
        for i in 0..self.asked.len() {
            let asked = precompile::Asked {
                request: self.asked[i],
                float,
                again: None,
            };
            if !self.warm_waiting.contains(&asked) {
                self.warm_waiting.push_back(asked);
            }
        }
        self.warm_next();
    }

    /// The float scene's format `request` names, if it names one.
    fn named_float(&self, request: &trino_core::PrecompileRequest) -> Option<wgpu::TextureFormat> {
        let packed = request.precision == trino_core::ScenePrecision::Bits32;
        (request.all_settings || packed).then(|| self.float_for(packed))
    }

    /// [`precompile`](Self::precompile); `behind`: a default behind what is
    /// asked already, and the float format that named.
    fn ask(
        &mut self,
        request: &trino_core::PrecompileRequest,
        behind: Option<Option<wgpu::TextureFormat>>,
    ) -> trino_core::PrecompileStatus {
        let request = &trino_core::PrecompileRequest {
            // (The flat maps' are the first entry, which alone asks nothing.)
            surfaces: request.surfaces
                || self.data_maps
                || self.surfaces_seen().iter().flatten().skip(1).any(|&s| s),
            ..*request
        };
        if self.warm.is_idle() && self.warm_waiting.is_empty() {
            self.warm = precompile::Warmup::new(self.paced);
        }
        self.asked.retain(|a| a != request);
        // (Asked now, it covers the palettes and the grounds in full.)
        for before in &mut self.before {
            before.retain(|a| a != request);
        }
        let float = match behind {
            // (First in the list: replayed after a lost context, it goes
            // before the game's, and the game's still has the last word.)
            Some(named) => {
                self.asked.insert(0, *request);
                named
            }
            None => {
                self.asked.push(*request);
                self.drawn.since_asked = false;
                // The post stack's passes are for one precision: the one
                // named last.
                let float = self.named_float(request);
                if let Some(f) = float {
                    self.warm.abandon(f);
                    for w in &mut self.warm_waiting {
                        w.float = w.float.map(|_| f);
                    }
                }
                float
            }
        };
        if request.linear.is_some() && self.caps.linear_light {
            // (Its layouts and two small pipelines: here, not in the frame
            // where its turn comes.)
            self.ensure_linear_gpu();
        }
        if request.linear_blend.is_some() && self.caps.linear_blend {
            self.ensure_blend_gpu();
        }
        let asked = precompile::Asked {
            request: *request,
            float,
            again: None,
        };
        if !self.warm_waiting.contains(&asked) {
            self.warm_waiting.push_back(asked);
        }
        self.warm_next();
        if request.mode == trino_core::PrecompileMode::Blocking {
            self.warm_finish();
        }
        self.precompile_status()
    }

    /// Everything asked for, built before this returns.
    fn warm_finish(&mut self) {
        while !self.warm.is_idle() {
            self.warm_hand_all();
            for b in self.warm.finish() {
                self.warm_install(b);
            }
            self.warm_next();
        }
    }

    /// Start the first waiting request with something left to build, once
    /// the one before it is over.
    fn warm_next(&mut self) {
        while self.warm.is_idle()
            && let Some(asked) = self.warm_waiting.pop_front()
        {
            let float = asked.float.unwrap_or(self.float);
            let jobs = self.precompile_plan(&asked.request, float, &asked.request);
            if jobs.is_empty() {
                continue;
            }
            // (The path's twins over the float scene, and the effects'
            // composites over a linear one, go into passes built here.)
            use precompile::JobKind as J;
            let blends = asked.request.linear_blend.is_some_and(|b| b.scene);
            // (A path that is there, to be filled, has its twins planned
            // with it.)
            let no_path = self.gpu.is_none();
            let first = |k: &J| match k {
                J::GpuTnl => no_path,
                J::Hdr(_) | J::Atmosphere(true, _) => blends && self.caps.linear_blend,
                _ => false,
            };
            if asked.again != Some(float) && jobs.iter().any(first) {
                self.warm_waiting.push_front(precompile::Asked {
                    again: Some(float),
                    ..asked
                });
            }
            self.warm_float = float;
            let inputs = self.precompile_inputs(&asked.request, float, &jobs);
            self.warm.start(jobs, inputs, self.precompile_threads);
            self.cache_unsaved = true;
        }
    }

    /// A warm-up covers the settings of the moment it was planned at. Once
    /// frames have compiled something and nothing is left to do, plan the
    /// requests again with what is in use now (the post stack, MSAA, the
    /// linear blend), and fill the families frames opened outside them: in
    /// the background, without the game asking again (ADR 0113).
    fn follow_up(&mut self) {
        let waits = !self.warm.is_idle() || !self.warm_waiting.is_empty();
        if self.follow_ups == 0 || waits {
            return;
        }
        self.follow_ups -= 1;
        // (Nobody asked for a warm-up: everything stays at its first use.)
        let Some(&last) = self.asked.last() else {
            self.follow_ups = 0;
            return;
        };
        // The float scene's format: what frames draw with, or, before any
        // post frame, the one a request named last.
        let named = self.asked.iter().rev().find_map(|a| self.named_float(a));
        let float = named.filter(|_| !self.post_used).unwrap_or(self.float);
        let mut all = trino_core::PrecompileRequest {
            mode: trino_core::PrecompileMode::Background,
            all_settings: false,
            linear: None,
            linear_blend: None,
            ..last
        };
        let mut jobs = Vec::new();
        let add = |jobs: &mut Vec<precompile::JobKind>, kind| {
            if !jobs.contains(&kind) {
                jobs.push(kind);
            }
        };
        for asked in &self.asked {
            let mut request = *asked;
            request.linear_blend = request.linear_blend.or(self.blend_drawn);
            all.all_settings |= request.all_settings;
            all.toon |= request.toon;
            all.cascades |= request.cascades;
            all.surfaces |= request.surfaces;
            all.linear = all.linear.or(request.linear);
            all.linear_blend = all.linear_blend.or(request.linear_blend);
            for kind in self.precompile_plan(&request, float, asked) {
                add(&mut jobs, kind);
            }
        }
        for kind in Self::family_jobs() {
            let families = self.families_of(kind, float);
            if families.iter().any(|f| f.started() && !f.complete()) {
                add(&mut jobs, kind);
            }
        }
        if jobs.is_empty() {
            self.follow_ups = 0;
            return;
        }
        use precompile::JobKind as J;
        // (The sources a job may build from.)
        if jobs.iter().any(|j| matches!(j, J::Linear(_))) {
            all.linear.get_or_insert_default();
        }
        for j in &jobs {
            let linear = match j {
                J::Toon(v) => {
                    all.toon = true;
                    v.linear.is_some()
                }
                J::Surface(v) => {
                    all.surfaces = true;
                    v.linear.is_some()
                }
                _ => false,
            };
            if linear {
                all.linear.get_or_insert_default();
            }
        }
        if jobs.iter().any(|j| matches!(j, J::Blend(..))) {
            all.linear_blend
                .get_or_insert(trino_core::lit::LinearBlend::ALL);
        }
        if all.linear_blend.is_some() && self.caps.linear_blend {
            self.ensure_blend_gpu();
        }
        self.warm = precompile::Warmup::new(self.paced);
        self.warm_float = float;
        let inputs = self.precompile_inputs(&all, float, &jobs);
        self.warm.start(jobs, inputs, self.precompile_threads);
        self.cache_unsaved = true;
    }

    /// Every job whose pass is made of families.
    fn family_jobs() -> Vec<precompile::JobKind> {
        use precompile::JobKind as J;
        let mut jobs = vec![
            J::Scene,
            J::MsScene,
            J::ShadowPipes(1),
            J::ShadowPipes(MSAA_SAMPLES),
            J::GpuTnl,
            J::GpuTnlMs,
            J::WaterMs,
        ];
        for two in [false, true] {
            jobs.extend([J::Hdr(two), J::HdrGpu(two)]);
        }
        for i in 0..4 {
            let [hdr, ms] = [i & 1 != 0, i & 2 != 0];
            jobs.extend(
                [blend::Part::Base, blend::Part::Mesh, blend::Part::Shadow]
                    .map(|part| J::Blend(part, hdr, ms)),
            );
            for terms in linear::Terms::ALL {
                for maps in linear::Maps::ALL {
                    jobs.push(J::Blend(blend::Part::Linear(terms, maps), hdr, ms));
                    jobs.push(J::Linear(linear::Variant {
                        terms,
                        maps,
                        hdr,
                        ms,
                    }));
                }
            }
        }
        jobs.extend(toon::Variant::ALL.map(J::Toon));
        jobs.extend(surface::Variant::all().map(J::Surface));
        jobs
    }

    /// Progress of [`precompile`](Self::precompile): of every request since
    /// it was last done. One that waits its turn counts as a single job.
    pub fn precompile_status(&self) -> trino_core::PrecompileStatus {
        let mut status = self.warm.status();
        status.total += self.warm_waiting.len() as u32;
        status
    }

    /// **Test hook:** the kinds of pass built for the post stack's scene at
    /// `precision` ("scene", "scene ms", "mesh", "mesh ms", "post",
    /// "atmosphere", "atmosphere ms", "linear").
    #[doc(hidden)]
    pub fn float_passes(&self, precision: trino_core::ScenePrecision) -> Vec<&'static str> {
        let packed = precision == trino_core::ScenePrecision::Bits32;
        let p = self.passes_over(self.float_for(packed));
        let mut out = Vec::new();
        for (built, name) in [
            (p.sets[0].is_some(), "scene"),
            (p.sets[1].is_some(), "scene ms"),
            (p.has_mesh(false), "mesh"),
            (p.has_mesh(true), "mesh ms"),
            (p.post.is_some(), "post"),
            (p.atmos(false).is_some(), "atmosphere"),
            (p.atmos(true).is_some(), "atmosphere ms"),
            (
                (0..linear::Variant::COUNT).any(|i| p.has_linear(i)),
                "linear",
            ),
        ] {
            if built {
                out.push(name);
            }
        }
        out
    }

    /// The passes built for `float`, in use or put aside.
    fn passes_over(&self, float: wgpu::TextureFormat) -> PassesOver<'_> {
        let parked = (float != self.float).then_some(&self.parked);
        PassesOver {
            sets: parked.map_or(&self.hdr_sets, |p| &p.sets),
            post: parked.map_or(&self.post_pass, |p| &p.post),
            r: self,
            parked,
            float,
        }
    }

    /// **Test hook:** the next [`precompile`](Self::precompile)'s workers
    /// take a job each and wait, the job in flight, until the returned
    /// gate's `release()`; a frame that needs one of those passes waits.
    #[doc(hidden)]
    pub fn hold_precompile(&mut self) -> Arc<precompile::Hold> {
        let h = Arc::new(precompile::Hold::default());
        self.warm_hold = Some(h.clone());
        h
    }

    /// **Test hook:** warm up as the Web does, a pipeline after each frame
    /// and no workers, from the next idle [`precompile`](Self::precompile).
    /// The gate of [`hold_precompile`](Self::hold_precompile) then stands
    /// for a GPU process that has not finished.
    #[doc(hidden)]
    pub fn pace_precompile(&mut self) {
        self.paced = true;
    }

    /// **Test hook:** jobs a precompile worker holds right now.
    #[doc(hidden)]
    pub fn precompile_in_flight(&self) -> u32 {
        self.warm.running()
    }

    /// Workers a [`precompile`](Self::precompile) uses (at least 1).
    pub fn set_precompile_threads(&mut self, threads: u32) {
        self.precompile_threads = threads.max(1);
    }

    /// See [`set_precompile_threads`](Self::set_precompile_threads):
    /// `TRINO_THREADS`, else all CPUs but one.
    pub fn precompile_threads(&self) -> u32 {
        self.precompile_threads
    }

    /// Pipelines created on this renderer's device so far.
    pub fn pipeline_counts(&self) -> PipelineCounts {
        use std::sync::atomic::Ordering::Relaxed;
        PipelineCounts {
            render_thread: self.pipe_entry.render_thread.load(Relaxed),
            precompiled: self.pipe_entry.warm.load(Relaxed),
            last_frame: self.last_times.pipelines,
            unscoped: pipes::unscoped(),
        }
    }

    /// The persistent pipeline cache is in use (a Vulkan adapter with
    /// `PIPELINE_CACHE` and a [`RendererOptions::pipeline_cache_dir`]).
    pub fn has_pipeline_cache(&self) -> bool {
        self.pipe_entry.cache.is_some() && self.cache_file.is_some()
    }

    /// Write the pipeline cache to its file (atomically: a temporary file
    /// renamed over it). `Ok(None)` without a cache; the bytes written
    /// otherwise. Hosts call it once a warm-up finished and at exit.
    pub fn save_pipeline_cache(&self) -> std::io::Result<Option<u64>> {
        let (Some(cache), Some(path)) = (&self.pipe_entry.cache, &self.cache_file) else {
            return Ok(None);
        };
        let Some(data) = cache.get_data() else {
            return Ok(None);
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("bin.tmp");
        std::fs::write(&tmp, &data)?;
        std::fs::rename(&tmp, path)?;
        Ok(Some(data.len() as u64))
    }

    /// What a request builds: every lazily built pass the profile can
    /// reach (`all`), or those the current settings draw with, minus the
    /// ones already built.
    fn precompile_plan(
        &self,
        request: &trino_core::PrecompileRequest,
        float: wgpu::TextureFormat,
        // The request as it was asked (`request` may add what is in use).
        asked: &trino_core::PrecompileRequest,
    ) -> Vec<precompile::JobKind> {
        use precompile::JobKind as J;
        let over = self.passes_over(float);
        let all = request.all_settings;
        let mut jobs = Vec::new();
        let native = self.profile.is_native();
        let linear_blend = request
            .linear_blend
            .filter(|b| self.caps.linear_blend && *b != trino_core::lit::LinearBlend::OFF);
        let want_ms = native && !self.webgl2 && (all || self.msaa > 1);
        let unfilled = |kind| self.unfilled(kind, float);
        if want_ms && (self.ms_pipelines.is_none() || unfilled(J::MsScene)) {
            jobs.push(J::MsScene);
        }
        if self.shadow_pipes.is_none() || unfilled(J::ShadowPipes(1)) {
            jobs.push(J::ShadowPipes(1));
        }
        let four = J::ShadowPipes(MSAA_SAMPLES);
        if want_ms && (self.shadow_pipes_ms.is_none() || unfilled(four)) {
            jobs.push(four);
        }
        if self.caps.ao_tier == trino_core::AoTier::ScreenSpace {
            if self.ao_pass.is_none() {
                jobs.push(J::Ao(false));
            }
            if want_ms && self.ao_pass_ms.is_none() {
                jobs.push(J::Ao(true));
            }
        }
        let cascades = request.cascades || self.cascades_asked;
        let lit_cascades = request.cascades || self.cascades_lit;
        if self.caps.shadow_tier == ShadowTier::Map && cascades {
            if self.cascade_atlas.is_none() {
                jobs.push(J::CascadeAtlas);
            }
            let post = self.caps.post_tier == trino_core::PostTier::Full
                && self.hdr_ok
                && (all || self.post_used || self.post_view != PostView::Game);
            for (hdr, ms) in [(false, false), (false, true), (true, false), (true, true)] {
                if (hdr && !post) || (ms && !want_ms) {
                    continue;
                }
                let format = if hdr { float } else { OFFSCREEN_FORMAT };
                if !self.cascade_maps.iter().any(|c| c.is_for(ms, format)) {
                    jobs.push(J::Cascades(hdr, ms));
                }
            }
        }
        if self.caps.shadow_tier == ShadowTier::Map {
            if self.shadow_map.is_none() {
                jobs.push(J::ShadowMap(false));
            }
            if want_ms && self.shadow_map_ms.is_none() {
                jobs.push(J::ShadowMap(true));
            }
        }
        let scaled = self.render_scale() != 1.0 || self.dynres.is_some();
        if native && (all || scaled) && self.upscale.is_none() {
            jobs.push(J::Upscale);
        }
        if self.webgl2 && self.depth_blit.is_none() {
            jobs.push(J::DepthBlit);
        }
        let modes: &[trino_core::CvdMode] = if all {
            &[
                trino_core::CvdMode::Protanopia,
                trino_core::CvdMode::Deuteranopia,
                trino_core::CvdMode::Tritanopia,
                trino_core::CvdMode::Grayscale,
            ]
        } else if self.cvd_view != trino_core::CvdMode::Off {
            core::slice::from_ref(&self.cvd_view)
        } else {
            &[]
        };
        for &m in modes {
            if !self
                .cvd
                .as_ref()
                .is_some_and(|c| c.has(m, CvdKind::Simulate))
            {
                jobs.push(J::Cvd(m, CvdKind::Simulate));
            }
        }
        // The post stack (issue #64): the Full tier, every pass when `all`,
        // else what a frame already drew with.
        let full = self.caps.post_tier == trino_core::PostTier::Full;
        if full && (all || self.post_used || self.post_view != PostView::Game) {
            if over.post.is_none() {
                jobs.push(J::Post);
            }
            let below = self.render_scale() < 1.0 || self.dynres.is_some();
            let sharpened = below && self.quality.sharpen > 0.0;
            if (all || sharpened) && self.post_scaled.is_none() {
                jobs.push(J::PostScaled);
            }
            if self.hdr_ok {
                if over.sets[0].is_none() || unfilled(J::Hdr(false)) {
                    jobs.push(J::Hdr(false));
                }
                if want_ms && (over.sets[1].is_none() || unfilled(J::Hdr(true))) {
                    jobs.push(J::Hdr(true));
                }
                if self.gpu.is_some() && self.gpu_tnl_active() {
                    if !over.has_mesh(false) || unfilled(J::HdrGpu(false)) {
                        jobs.push(J::HdrGpu(false));
                    }
                    if want_ms && (!over.has_mesh(true) || unfilled(J::HdrGpu(true))) {
                        jobs.push(J::HdrGpu(true));
                    }
                }
            }
        }
        // The atmosphere (ADR 0048): over the 8-bit scene, and over the
        // HDR one where the post stack's twins are wanted.
        if self.caps.atmosphere {
            let hdr_wanted =
                full && self.hdr_ok && (all || self.post_used || self.post_view != PostView::Game);
            for (hdr, ms) in [(false, false), (false, true), (true, false), (true, true)] {
                if (ms && !want_ms) || (hdr && !hdr_wanted) {
                    continue;
                }
                let built = if hdr {
                    over.atmos(ms).is_some()
                } else {
                    self.atmos_passes[atmos_slot(false, ms)].is_some()
                };
                if !built {
                    jobs.push(J::Atmosphere(hdr, ms));
                }
            }
        }
        // The correction filter: the three modes it corrects, or the one
        // the player asked for.
        let fixes: &[trino_core::CvdMode] = if !full {
            &[]
        } else if all {
            &[
                trino_core::CvdMode::Protanopia,
                trino_core::CvdMode::Deuteranopia,
                trino_core::CvdMode::Tritanopia,
            ]
        } else if self.frame_cvd_filter() != trino_core::CvdMode::Off {
            core::slice::from_ref(&self.cvd_filter)
        } else {
            &[]
        };
        for &m in fixes {
            if !self
                .cvd
                .as_ref()
                .is_some_and(|c| c.has(m, CvdKind::Correct))
            {
                jobs.push(J::Cvd(m, CvdKind::Correct));
            }
        }
        // The stereo preview's composites (the 3DS profile, issue #63).
        if self.caps.stereo {
            for view in [StereoView::Anaglyph, StereoView::SideBySide] {
                let wanted = all || self.stereo_view == view;
                if wanted && !self.stereo_pass.as_ref().is_some_and(|p| p.has(view)) {
                    jobs.push(J::Stereo(view));
                }
            }
        }
        if self.gpu_tnl_active() {
            match &self.gpu {
                None => jobs.push(J::GpuTnl),
                Some(g) => {
                    if g.family(false).is_some_and(|f| !f.complete()) {
                        jobs.push(J::GpuTnl);
                    }
                    if want_ms && (!g.has_ms() || unfilled(J::GpuTnlMs)) {
                        jobs.push(J::GpuTnlMs);
                    }
                }
            }
        }
        if want_ms && (self.water.ms.is_none() || unfilled(J::WaterMs)) {
            jobs.push(J::WaterMs);
        }
        // The linear tier's, for a game that says it draws under it: its
        // frame is over the post stack's scene or not, with marked lamps in
        // it or (a frame that draws none of them) not.
        if let Some(l) = request.linear.filter(|_| self.caps.linear_light) {
            let gpu = self.linear_gpu.as_ref();
            let marks = l.lamp_shadows && self.caps.max_shadowed_lights > 0;
            let terms = linear::Terms::asked(&l);
            let post =
                full && self.hdr_ok && (all || self.post_used || self.post_view != PostView::Game);
            for i in 0..16 {
                let [hdr, ms] = [i & 1 != 0, i & 2 != 0];
                let maps = linear::Maps::ALL[i / 4];
                let v = linear::Variant {
                    terms,
                    maps,
                    hdr,
                    ms,
                };
                if (maps.lamps && !marks)
                    || (maps.cascades && !lit_cascades)
                    || (hdr && !post)
                    || (ms && !want_ms)
                {
                    continue;
                }
                let built = if hdr {
                    over.has_linear(v.slot())
                } else {
                    gpu.is_some_and(|g| g.pipes(v).is_some())
                };
                if !built || unfilled(J::Linear(v)) {
                    jobs.push(J::Linear(v));
                }
            }
            if marks && gpu.is_none_or(|g| !g.has_lamp_pass()) {
                jobs.push(J::LampMap);
            }
        }
        if let Some(blend) = linear_blend {
            let post =
                full && self.hdr_ok && (all || self.post_used || self.post_view != PostView::Game);
            self.plan_blend(request, blend, (want_ms, post), &over, &mut jobs);
        }
        if request.toon && self.caps.toon {
            let post =
                full && self.hdr_ok && (all || self.post_used || self.post_view != PostView::Game);
            let light = request.linear.filter(|_| self.caps.linear_light);
            let marks = light.is_some_and(|l| l.lamp_shadows && self.caps.max_shadowed_lights > 0);
            for v in toon::Variant::ALL {
                let wanted = match v.linear {
                    None => true,
                    Some(maps) => {
                        light.is_some()
                            && (!maps.lamps || marks)
                            && (!maps.cascades || lit_cascades)
                    }
                };
                let blends = linear_blend.is_some_and(|b| b.scene);
                if !wanted || (v.hdr && !post) || (v.ms && !want_ms) || (v.blend && !blends) {
                    continue;
                }
                let gpu = self.toon_gpu.as_ref();
                let built = if v.hdr {
                    over.has_toon(v.slot())
                } else {
                    gpu.is_some_and(|g| g.pipes(v).is_some())
                };
                if !built || unfilled(J::Toon(v)) {
                    jobs.push(J::Toon(v));
                }
            }
        }
        if request.surfaces && self.caps.surface_maps {
            let post =
                full && self.hdr_ok && (all || self.post_used || self.post_view != PostView::Game);
            let light = request.linear.filter(|_| self.caps.linear_light);
            let terms = light.map(|l| linear::Terms::asked(&l));
            let marks = light.is_some_and(|l| l.lamp_shadows && self.caps.max_shadowed_lights > 0);
            let blends = linear_blend.is_some_and(|b| b.scene);
            let seen = self.surfaces_seen();
            // A request from before the first palette, ground or marched
            // mark did not cover it: its pipelines are built for what frames draw
            // with now, not for every setting it names (ADR 0123). Others
            // build at their first use.
            // (Before a first frame nothing says what frames draw with.)
            let drawn = self.drawn.any;
            let blended = self.linear_blend.scene || self.blend_drawn.is_some_and(|b| b.scene);
            let named = self.asked.last();
            let now = |v: surface::Variant| {
                let as_drawn = self.drawn.scene.is_some_and(|(lit, hdr)| {
                    v.hdr == hdr
                        && v.blend == blended
                        && v.linear.is_some() == (lit || self.linear.is_some())
                });
                // A level that loads under frames without a model (a loading
                // screen, a story's panel) is drawn as its request says.
                let as_named = named.is_some_and(|n| {
                    (n.linear.is_some() || !self.drawn.since_asked)
                        && v.blend == n.linear_blend.map_or(blended, |b| b.scene)
                        && v.linear.is_some() == (n.linear.is_some() || self.linear.is_some())
                });
                v.ms == (self.msaa > 1) && (as_drawn || as_named)
            };
            let takes = |v: &surface::Variant| seen[v.fill as usize][v.relief as usize];
            for v in surface::Variant::all().filter(takes) {
                if drawn && self.before[v.fill as usize].contains(asked) && !now(v) {
                    continue;
                }
                // (A frame that draws no marked lamp is without them.)
                let wanted = match v.linear {
                    None => true,
                    Some((t, maps)) => {
                        terms == Some(t)
                            && (!maps.lamps || marks)
                            && (!maps.cascades || lit_cascades)
                    }
                } && (v.fill != surface::Fill::Palette || !self.palettes.is_empty());
                if !wanted || (v.hdr && !post) || (v.ms && !want_ms) || (v.blend && !blends) {
                    continue;
                }
                let built = if v.hdr {
                    over.has_surface(v.slot())
                } else {
                    let gpu = self.surface_gpu.as_ref();
                    gpu.is_some_and(|g| g.pipes(v).is_some())
                };
                if !built || unfilled(J::Surface(v)) {
                    jobs.push(J::Surface(v));
                }
            }
        }
        // Last: the first frames build from these what they draw.
        if unfilled(J::Scene) {
            jobs.push(J::Scene);
        }
        jobs
    }

    /// The linear blend's part of a request (issue #307): what
    /// [`ensure_blend`](Self::ensure_blend) would build in the first frame of
    /// each target, and the effects' composites over a linear scene.
    fn plan_blend(
        &self,
        request: &trino_core::PrecompileRequest,
        blend: trino_core::lit::LinearBlend,
        (want_ms, post): (bool, bool),
        over: &PassesOver<'_>,
        jobs: &mut Vec<precompile::JobKind>,
    ) {
        use blend::Part;
        use precompile::{Effect, JobKind as J};
        let lit = request.linear.filter(|_| self.caps.linear_light);
        let cascades = request.cascades || self.cascades_asked;
        let lit_cascades = request.cascades || self.cascades_lit;
        for (hdr, ms) in [(false, false), (false, true), (true, false), (true, true)] {
            if (hdr && !post) || (ms && !want_ms) {
                continue;
            }
            // (A scene of linear light is drawn into as it is.)
            let copies = self.blend_route(hdr) == blend::Route::Copy && !(hdr && blend.scene);
            let mut parts = vec![(true, Part::Base), (copies, Part::Copies)];
            parts.push((self.gpu_tnl_active(), Part::Mesh));
            parts.push((hdr, Part::Shadow));
            if let Some(l) = &lit {
                let terms = linear::Terms::asked(l);
                let marks = l.lamp_shadows && self.caps.max_shadowed_lights > 0;
                for maps in linear::Maps::ALL {
                    let wanted = (!maps.lamps || marks) && (!maps.cascades || lit_cascades);
                    parts.push((wanted, Part::Linear(terms, maps)));
                }
            }
            for (wanted, part) in parts {
                let job = J::Blend(part, hdr, ms);
                if wanted && (!over.has_blend(part, hdr, ms) || self.unfilled(job, over.float)) {
                    jobs.push(job);
                }
            }
            if hdr && blend.scene {
                // (Each goes into its effect's pass: without that one, in
                // the request's second turn.)
                let set = over.sets[ms as usize].as_deref();
                let air = over.atmos(ms);
                let effects = [
                    (
                        Effect::Ao,
                        self.caps.ao_tier == trino_core::AoTier::ScreenSpace,
                        set.is_none_or(|s| s.ao.linear.is_some()),
                    ),
                    (
                        Effect::ShadowMap,
                        self.caps.shadow_tier == ShadowTier::Map,
                        set.is_none_or(|s| s.map.over.is_some()),
                    ),
                    (
                        Effect::Atmosphere,
                        self.caps.atmosphere,
                        air.is_none_or(|a| a.over.is_some()),
                    ),
                    (
                        Effect::Cascades,
                        self.caps.shadow_tier == ShadowTier::Map && cascades,
                        self.cascade_maps
                            .iter()
                            .any(|c| c.is_for(ms, over.float) && c.has_over()),
                    ),
                ];
                for (effect, wanted, has) in effects {
                    if wanted && !has {
                        jobs.push(J::Over(effect, ms));
                    }
                }
            }
        }
    }

    fn precompile_inputs(
        &mut self,
        request: &trino_core::PrecompileRequest,
        float: wgpu::TextureFormat,
        jobs: &[precompile::JobKind],
    ) -> precompile::Inputs {
        let all = request.all_settings;
        let want_ms = self.profile.is_native() && !self.webgl2 && (all || self.msaa > 1);
        // The color-vision pass's layout must be the one its bind groups
        // use: the pass exists before its pipelines are built.
        let cvd_layout = self
            .cvd
            .get_or_insert_with(|| cvd::CvdPass::new(&self.device))
            .layout()
            .clone();
        let stereo_layout = self
            .stereo_pass
            .get_or_insert_with(|| stereo::StereoPass::new(&self.device))
            .layout()
            .clone();
        // (The linear tier's jobs build for its own layouts.)
        let linear = (request.linear.is_some() && self.caps.linear_light)
            .then(|| self.ensure_linear_gpu().source());
        let blend = (request.linear_blend.is_some() && self.caps.linear_blend)
            .then(|| self.ensure_blend_gpu().source().clone());
        let toon = (request.toon && self.caps.toon)
            .then(|| self.ensure_toon_gpu(linear.is_some()).source());
        let surface = (request.surfaces && self.caps.surface_maps)
            .then(|| self.ensure_surface_gpu(linear.is_some()).source());
        let gpu_source = std::sync::OnceLock::new();
        if let Some(g) = &self.gpu {
            let _ = gpu_source.set(g.ms_source());
        }
        let existing = (jobs.iter())
            .map(|&kind| (kind, self.families_of(kind, float)))
            .filter(|(_, families)| !families.is_empty())
            .collect();
        precompile::Inputs {
            existing,
            linear,
            blend,
            toon,
            surface,
            entry: self.pipe_entry.clone(),
            hold: self.warm_hold.take(),
            device: self.device.clone(),
            sources: self.sources.clone(),
            webgl2: self.webgl2,
            tnl_groups: [
                self.globals_bgl.clone(),
                self.tex3d_bgl.clone(),
                self.water.groups[2].clone(),
            ],
            gpu_ms: want_ms,
            gpu_source,
            cvd_layout,
            stereo_layout,
            water_groups: self.water.groups.clone(),
            water_bgl: self.water.bgl.clone(),
            hdr: self.hdr_ok,
            float,
        }
    }

    /// Put a built pass where the lazy code looks for it (an existing one
    /// stays: the frame built it first). One that goes into another pass is
    /// planned only once that is there.
    fn warm_install(&mut self, built: precompile::Built) {
        use precompile::Built as B;
        // Built for the format frames don't draw in: beside its others.
        let aside = (self.warm_float != self.float).then_some(&mut self.parked);
        match (built, aside) {
            (B::Atmosphere(true, ms, p), Some(aside)) => {
                aside.atmos[ms as usize].get_or_insert(*p);
            }
            (B::Hdr(ms, set), Some(aside)) => keep_hdr(&mut aside.sets[ms as usize], set),
            (B::HdrGpu(ms, p), Some(aside)) => family::keep(&mut aside.mesh[ms as usize], p),
            (B::Post(p), Some(aside)) => {
                aside.post.get_or_insert(*p);
            }
            (B::Linear(v, p), Some(aside)) if v.hdr => {
                (aside.linear).resize_with(linear::Variant::COUNT, || None);
                match &aside.linear[v.slot()] {
                    Some(there) => there.adopt(&p),
                    None => aside.linear[v.slot()] = Some(*p),
                }
            }
            (B::Toon(v, p), Some(aside)) if v.hdr => {
                (aside.toon).resize_with(toon::Variant::COUNT, || None);
                match &aside.toon[v.slot()] {
                    Some(there) => there.adopt(&p),
                    None => aside.toon[v.slot()] = Some(*p),
                }
            }
            (B::Surface(v, p), Some(aside)) if v.hdr => {
                (aside.surface).resize_with(surface::Variant::COUNT, || None);
                match &aside.surface[v.slot()] {
                    Some(there) => there.adopt(&p),
                    None => aside.surface[v.slot()] = Some(*p),
                }
            }
            (B::Blend(true, ms, part), Some(aside)) => aside.blend[ms as usize].install(part),
            (B::OverAo(ms, p), Some(aside)) => {
                if let Some(h) = &mut aside.sets[ms as usize] {
                    h.ao.linear.get_or_insert(*p);
                }
            }
            (B::OverShadowMap(ms, p), Some(aside)) => {
                if let Some(h) = &mut aside.sets[ms as usize] {
                    h.map.over.get_or_insert(*p);
                }
            }
            (B::OverAtmosphere(ms, p), Some(aside)) => {
                if let Some(a) = &mut aside.atmos[ms as usize] {
                    a.over.get_or_insert(*p);
                }
            }
            (built, _) => self.install_built(built),
        }
    }

    fn install_built(&mut self, built: precompile::Built) {
        use precompile::Built as B;
        match built {
            B::OverAo(ms, p) => {
                if let Some(h) = &mut self.hdr_sets[ms as usize] {
                    h.ao.linear.get_or_insert(*p);
                }
            }
            B::OverShadowMap(ms, p) => {
                if let Some(h) = &mut self.hdr_sets[ms as usize] {
                    h.map.over.get_or_insert(*p);
                }
            }
            B::OverAtmosphere(ms, p) => {
                if let Some(a) = &mut self.atmos_passes[atmos_slot(true, ms)] {
                    a.over.get_or_insert(*p);
                }
            }
            B::Blend(hdr, ms, part) => self.ensure_blend_gpu().install((hdr, ms), part),
            B::MsScene(p) => family::keep(&mut self.ms_pipelines, p),
            B::ShadowPipes(n, p) => {
                let slot = if n == 1 {
                    &mut self.shadow_pipes
                } else {
                    &mut self.shadow_pipes_ms
                };
                match slot {
                    Some(there) => there.0.adopt(&p.0),
                    None => *slot = Some(*p),
                }
            }
            B::Ao(false, p, _) => {
                self.ao_pass.get_or_insert(*p);
            }
            B::Ao(true, p, copy) => {
                self.ao_pass_ms.get_or_insert(*p);
                self.ao_copy = self.ao_copy.take().or(copy);
            }
            B::Atmosphere(hdr, ms, p) => {
                self.atmos_passes[atmos_slot(hdr, ms)].get_or_insert(*p);
            }
            B::ShadowMap(false, p) => {
                self.shadow_map.get_or_insert(*p);
            }
            B::ShadowMap(true, p) => {
                self.shadow_map_ms.get_or_insert(*p);
            }
            B::Cascades(c) => {
                let there = |t: &shadow_map::CascadeMap| t.is_for_same(&c);
                if !self.cascade_maps.iter().any(there) {
                    self.cascade_maps.push(*c);
                }
            }
            B::CascadeAtlas(a) => {
                self.cascade_atlas.get_or_insert(*a);
            }
            B::OverCascades(ms, format, p) => {
                if let Some(c) = (self.cascade_maps.iter_mut()).find(|c| c.is_for(ms, format)) {
                    c.adopt_over(*p);
                }
            }
            B::Upscale(p) => {
                self.upscale.get_or_insert(*p);
            }
            B::DepthBlit(p) => {
                self.depth_blit.get_or_insert(*p);
            }
            B::Cvd(mode, kind, p) => self
                .cvd
                .get_or_insert_with(|| cvd::CvdPass::new(&self.device))
                .install(mode, kind, p),
            B::Hdr(ms, set) => keep_hdr(&mut self.hdr_sets[ms as usize], set),
            B::HdrGpu(ms, p) => {
                if let Some(g) = &mut self.gpu {
                    g.install_hdr(ms, p);
                }
            }
            B::Post(p) => {
                self.post_pass.get_or_insert(*p);
            }
            B::PostScaled(p) => {
                self.post_scaled.get_or_insert(*p);
            }
            B::Stereo(view, p) => self
                .stereo_pass
                .get_or_insert_with(|| stereo::StereoPass::new(&self.device))
                .install(view, p),
            B::GpuTnl(g) => match &mut self.gpu {
                Some(there) => there.install(*g),
                None => self.gpu = Some(*g),
            },
            B::GpuTnlMs(p) => {
                if let Some(g) = &mut self.gpu {
                    g.install_ms(p);
                }
            }
            B::Linear(v, p) => {
                if let Some(g) = &mut self.linear_gpu {
                    g.install(v, *p);
                }
            }
            B::Toon(v, p) => {
                if let Some(g) = &mut self.toon_gpu {
                    g.install(v, *p);
                }
            }
            B::Surface(v, p) => {
                if let Some(g) = &mut self.surface_gpu {
                    g.install(v, *p);
                }
            }
            B::LampMap(p) => {
                if let Some(g) = &mut self.linear_gpu {
                    g.install_lamp_pass(*p);
                }
            }
            B::WaterMs(bgl, p) => {
                self.water.install_ms(&self.device, (bgl, p));
            }
        }
    }

    /// The linear blend's sources and sets, made by its first frame or a
    /// [`precompile`](Self::precompile) that asks for it.
    fn ensure_blend_gpu(&mut self) -> &mut blend::LinearBlendGpu {
        self.blend_gpu.get_or_insert_with(|| {
            let source = blend::BlendSource::new(
                &self.sources,
                (&self.water.groups, &self.water.bgl),
                self.webgl2,
            );
            blend::LinearBlendGpu::new(source, self.float)
        })
    }

    /// The linear tier's layouts and buffers, made by its first frame or a
    /// [`precompile`](Self::precompile) that asks for it.
    fn ensure_linear_gpu(&mut self) -> &mut linear::LinearGpu {
        let _pipes = pipes::scope(&self.pipe_entry);
        self.linear_gpu.get_or_insert_with(|| {
            linear::LinearGpu::new(
                &self.device,
                &self.globals_bgl,
                &self.tex3d_bgl,
                self.webgl2,
            )
        })
    }

    /// The bands' layouts, made by their first draw or a
    /// [`precompile`](Self::precompile) that asks for them (`linear`: under
    /// the linear tier too).
    fn ensure_toon_gpu(&mut self, linear: bool) -> &mut toon::ToonGpu {
        if linear {
            self.ensure_linear_gpu();
        }
        let _pipes = pipes::scope(&self.pipe_entry);
        let gpu = self.toon_gpu.get_or_insert_with(|| {
            toon::ToonGpu::new(toon::ToonSource::new(
                &self.device,
                [&self.globals_bgl, &self.tex3d_bgl, &self.water.groups[2]],
                self.webgl2,
            ))
        });
        if let Some(l) = self.linear_gpu.as_ref().filter(|_| linear) {
            let groups = [&self.globals_bgl, &self.tex3d_bgl, l.bgl()];
            gpu.ensure_linear_layouts(&self.device, groups);
        }
        gpu
    }

    /// The bands' pipelines `segments` draw with, in a pass of this format
    /// and sample count (`blend`: into linear light, `blend.rs`).
    fn ensure_toon(&mut self, segments: &[Segment], hdr: bool, ms: bool, blend: bool) {
        // The base tier's, the linear tier's.
        let mut tiers = [false; 2];
        for s in segments {
            match s {
                Segment::Tris { kind, .. } => {
                    if let Some(linear) = kind.toon() {
                        tiers[linear as usize] = true;
                    }
                }
                Segment::Meshes { first, count, .. } => {
                    if let Some(g) = &self.gpu {
                        let (base, linear) = g.any_toon(*first..first + count);
                        tiers = [tiers[0] | base, tiers[1] | linear];
                    }
                }
                _ => {}
            }
        }
        let maps = self.linear_gpu.as_ref().map(linear::LinearGpu::maps);
        let maps = maps.unwrap_or_default();
        for (tier, _) in tiers.into_iter().enumerate().filter(|t| t.1) {
            let v = toon::Variant {
                linear: (tier == 1).then_some(maps),
                blend,
                hdr,
                ms,
            };
            self.warm_wait(precompile::JobKind::Toon(v));
            self.ensure_toon_gpu(tier == 1);
            let _pipes = pipes::scope(&self.pipe_entry);
            let gpu = self.toon_gpu.as_mut().expect("just made");
            gpu.ensure(&self.device, v, self.float);
        }
    }

    /// The layouts of the draws with maps, made by the first one or a
    /// [`precompile`](Self::precompile) that asks for them (`linear`: under
    /// the linear tier too).
    fn ensure_surface_gpu(&mut self, linear: bool) -> &mut surface::SurfaceGpu {
        if linear {
            self.ensure_linear_gpu();
        }
        let _pipes = pipes::scope(&self.pipe_entry);
        let gpu = self.surface_gpu.get_or_insert_with(|| {
            let groups = [&self.globals_bgl, &self.water.groups[2]];
            surface::SurfaceGpu::new(&self.device, groups, self.webgl2)
        });
        if let Some(l) = self.linear_gpu.as_ref().filter(|_| linear) {
            gpu.with_linear(&self.device, &self.globals_bgl, l.bgl());
        }
        gpu
    }

    /// The pipelines the draws with maps among `segments` take, in a pass of
    /// this format and sample count (`blend`: into linear light, `blend.rs`).
    fn ensure_surface(&mut self, segments: &[Segment], hdr: bool, ms: bool, blend: bool) {
        use surface::{Fill, Relief};
        // By fill, by tier (base, linear) and by relief.
        let mut needed = [[[false; Relief::COUNT]; 2]; Fill::ALL.len()];
        let kind = |t: TexKey| {
            let palette = t.palette != 0;
            kind_of(&self.surfaces, &self.layer_sets, t.layers, palette)
        };
        for s in segments {
            match s {
                Segment::Tris {
                    kind: tris,
                    texture,
                    ..
                } => {
                    if let Some(t) = texture.filter(|t| t.has_maps())
                        && let Some(linear) = tris.per_pixel()
                    {
                        let (fill, relief) = kind(t);
                        needed[fill as usize][linear as usize][relief as usize] = true;
                    }
                }
                Segment::Meshes { first, count, .. } => {
                    if let Some(g) = &self.gpu {
                        g.any_surface(*first..first + count, &kind, &mut needed);
                    }
                }
                _ => {}
            }
        }
        let rung = self.linear_gpu.as_ref().map(|g| (g.terms, g.maps()));
        let variant = |fill: usize, tier: usize, relief| surface::Variant {
            fill: Fill::ALL[fill],
            linear: rung.filter(|_| tier == 1),
            blend,
            hdr,
            ms,
            relief,
        };
        // A pipeline a warm-up is still bringing (a scene shows its surfaces
        // only as it draws them, after the warm-up was asked): depth is never
        // waited for, those draws take the march. A march is waited for where
        // a warm-up was asked to block, and where no flat pipeline is built to
        // draw with meanwhile.
        let blocking = trino_core::PrecompileMode::Blocking;
        let blocking = self.asked.iter().any(|a| a.mode == blocking);
        for (fill, tiers) in needed.iter_mut().enumerate() {
            for (tier, needed) in tiers.iter_mut().enumerate() {
                let coming = |r| self.surface_coming(variant(fill, tier, r));
                let flat = self.surface_gpu.as_ref();
                let flat = flat.is_some_and(|g| {
                    let v = variant(fill, tier, Relief::Flat);
                    g.pipes(v).is_some()
                });
                let waits = blocking || !flat || !coming(Relief::March);
                let next = if waits { Relief::March } else { Relief::Flat };
                let depth = Relief::Depth as usize;
                if needed[depth] && coming(Relief::Depth) {
                    needed[depth] = false;
                    needed[next as usize] = true;
                }
                for march in [Relief::March, Relief::Plain] {
                    let waits = blocking || !flat || !coming(march);
                    if needed[march as usize] && !waits {
                        needed[march as usize] = false;
                        needed[Relief::Flat as usize] = true;
                    }
                }
            }
        }
        for i in 0..2 * Relief::COUNT * Fill::ALL.len() {
            let (fill, tier, relief) = (
                i / (2 * Relief::COUNT),
                i / Relief::COUNT % 2,
                i % Relief::COUNT,
            );
            if !needed[fill][tier][relief] {
                continue;
            }
            let v = variant(fill, tier, Relief::ALL[relief]);
            self.warm_wait(precompile::JobKind::Surface(v));
            self.ensure_surface_gpu(tier == 1);
            let _pipes = pipes::scope(&self.pipe_entry);
            let gpu = self.surface_gpu.as_mut().expect("just made");
            gpu.ensure(&self.device, v, self.float);
        }
    }

    /// Whether a warm-up is still to build the pipelines of `v`, which are
    /// not there.
    fn surface_coming(&self, v: surface::Variant) -> bool {
        let built = self
            .surface_gpu
            .as_ref()
            .is_some_and(|g| g.pipes(v).is_some());
        // (A job for the other precision is no help to this frame.)
        if built || (v.hdr && self.warm_float != self.float) {
            return false;
        }
        let job = precompile::JobKind::Surface(v);
        self.warm.asked(job)
            || self.warm_waiting.iter().any(|w| {
                let float = w.float.unwrap_or(self.float);
                (!v.hdr || float == self.float)
                    && self
                        .precompile_plan(&w.request, float, &w.request)
                        .contains(&job)
            })
    }

    /// The variant a frame that needs `v` draws with: `v`, or the one with the
    /// sky tables when that is ready (or on its way) and `v` is not. A game
    /// that precompiled for its tables builds nothing in a menu without one;
    /// the table's module draws such a frame from the same numbers.
    fn linear_variant(&self, v: linear::Variant) -> linear::Variant {
        let tabled = linear::Variant {
            terms: linear::Terms::Tabled,
            ..v
        };
        // (A request that still waits its turn counts: the frame builds one of
        // the two either way, and the tables' is the one the game asked for.)
        let ready = |v: linear::Variant| {
            let job = precompile::JobKind::Linear(v);
            self.linear_gpu
                .as_ref()
                .is_some_and(|g| g.pipes(v).is_some())
                || ((!v.hdr || self.warm_float == self.float) && self.warm.asked(job))
                || self.warm_waiting.iter().any(|w| {
                    let float = w.float.unwrap_or(self.float);
                    (!v.hdr || float == self.float)
                        && self
                            .precompile_plan(&w.request, float, &w.request)
                            .contains(&job)
                })
        };
        if !ready(v) && ready(tabled) {
            tabled
        } else {
            v
        }
    }

    /// The families `kind` fills, as far as their passes are there; `float`:
    /// the float scene's format it builds for.
    fn families_of(&self, kind: precompile::JobKind, float: wgpu::TextureFormat) -> Vec<Filler> {
        use precompile::JobKind as J;
        let over = self.passes_over(float);
        let one = |f: Option<&Family<{ gpu_tnl::MESH_PIPES }>>| {
            f.map(Family::filler).into_iter().collect::<Vec<_>>()
        };
        match kind {
            J::Scene => vec![self.scene_pipes.filler(), self.water.pipes.filler()],
            J::MsScene => self.ms_pipelines.iter().map(Family::filler).collect(),
            J::ShadowPipes(n) => {
                let pipes = if n == 1 {
                    &self.shadow_pipes
                } else {
                    &self.shadow_pipes_ms
                };
                pipes.iter().map(|p| p.0.filler()).collect()
            }
            J::Hdr(ms) => over.sets[ms as usize]
                .as_ref()
                .map_or_else(Vec::new, |h| h.families().into()),
            J::HdrGpu(ms) => one(match over.parked {
                Some(p) => p.mesh[ms as usize].as_ref(),
                None => self.gpu.as_ref().and_then(|g| g.hdr_family(ms)),
            }),
            J::GpuTnl => one(self.gpu.as_ref().and_then(|g| g.family(false))),
            J::GpuTnlMs => one(self.gpu.as_ref().and_then(|g| g.family(true))),
            J::WaterMs => self.water.ms.iter().map(|w| w.pipes.filler()).collect(),
            J::Linear(v) => {
                let pipes = match over.parked {
                    Some(p) if v.hdr => p.linear.get(v.slot()).and_then(Option::as_ref),
                    _ => self.linear_gpu.as_ref().and_then(|g| g.pipes(v)),
                };
                pipes.map_or_else(Vec::new, |p| p.families().into())
            }
            J::Toon(v) => {
                let pipes = match over.parked {
                    Some(p) if v.hdr => p.toon.get(v.slot()).and_then(Option::as_ref),
                    _ => self.toon_gpu.as_ref().and_then(|g| g.pipes(v)),
                };
                pipes.map_or_else(Vec::new, |p| p.families().into())
            }
            J::Surface(v) => {
                let pipes = match over.parked {
                    Some(p) if v.hdr => p.surface.get(v.slot()).and_then(Option::as_ref),
                    _ => self.surface_gpu.as_ref().and_then(|g| g.pipes(v)),
                };
                pipes.map_or_else(Vec::new, |p| p.families().into())
            }
            J::Blend(part, hdr, ms) => match over.parked {
                Some(p) if hdr => p.blend[ms as usize].families(part),
                _ => (self.blend_gpu.as_ref())
                    .map_or_else(Vec::new, |g| g.set(hdr, ms).families(part)),
            },
            J::Ao(_)
            | J::ShadowMap(_)
            | J::Atmosphere(..)
            | J::Upscale
            | J::DepthBlit
            | J::Cvd(..)
            | J::Post
            | J::PostScaled
            | J::Stereo(_)
            | J::LampMap
            | J::Cascades(..)
            | J::CascadeAtlas
            | J::Over(..) => Vec::new(),
        }
    }

    /// `kind`'s pass is there with pipelines still to build.
    fn unfilled(&self, kind: precompile::JobKind, float: wgpu::TextureFormat) -> bool {
        self.families_of(kind, float).iter().any(|f| !f.complete())
    }

    /// Paced: once the GPU process is through the last step, build the next
    /// pipeline of the warm-up, or the next pass that is no set of them. After
    /// a frame's submit, so that a frame waits for one step at most.
    fn warm_step(&mut self) {
        if !self.warm.paced() || self.warm.is_idle() || !self.warm.open(&self.device) {
            return;
        }
        let built = |r: &Self| r.pipe_entry.warm.load(std::sync::atomic::Ordering::Relaxed);
        let before = built(self);
        let _pipes = pipes::warm_scope(&self.pipe_entry);
        while built(self) == before && (self.warm.build_one() || self.warm_hand()) {}
        let made = built(self) != before;
        self.warm.arm(&self.queue, made);
    }

    /// Paced: take the next queued job in hand, building its pass if it isn't
    /// there. `false`: none left.
    fn warm_hand(&mut self) -> bool {
        let Some((kind, inputs)) = self.warm.next_job() else {
            return false;
        };
        let mut families = self.families_of(kind, self.warm_float);
        if families.is_empty() {
            let built = precompile::build(kind, &inputs);
            self.warm_install(built);
            families = self.families_of(kind, self.warm_float);
        }
        self.warm.hold_job(kind, families);
        true
    }

    /// Paced, for a `Blocking` request: everything queued, at once.
    fn warm_hand_all(&mut self) {
        if !self.warm.paced() {
            return;
        }
        let _pipes = pipes::warm_scope(&self.pipe_entry);
        loop {
            while self.warm.build_one() {}
            if !self.warm_hand() {
                break;
            }
        }
    }

    /// The render thread is about to build `kind` lazily: take it from the
    /// warm-up (wait for it when a worker is on it).
    fn warm_wait(&mut self, kind: precompile::JobKind) {
        // (A pass for the other precision is no help to it.)
        if self.warm.is_idle() || (kind.over_float() && self.warm_float != self.float) {
            return;
        }
        // A family that is there needs no wait: the frame takes the pipeline
        // it binds, and waits for that one alone if a worker is on it.
        if kind.families() && !self.families_of(kind, self.float).is_empty() {
            return;
        }
        for b in self.warm.wait_for(kind) {
            self.warm_install(b);
        }
    }

    /// Install what the warm-up finished (each `begin_frame`; a paced one
    /// is stepped at the end of the frame, [`warm_step`](Self::warm_step)).
    fn warm_poll(&mut self) {
        if !self.warm.is_idle() {
            let built = self.warm.poll();
            for b in built {
                self.warm_install(b);
            }
        }
        self.warm_next();
        // Once per warm-up, however it ended (a frame may have taken its
        // last job): what it compiled starts the next launch warm.
        if self.warm.is_idle() && self.cache_unsaved {
            self.cache_unsaved = false;
            if let Err(e) = self.save_pipeline_cache() {
                eprintln!("[trino] pipeline cache: {e}");
            }
        }
    }

    /// Register a baked font's glyph table (`TFNT`) under its handle; the
    /// atlas must be uploaded as the sprite with the same handle.
    /// Re-uploading replaces it (live reload).
    pub fn upload_font(&mut self, id: FontId, table: Vec<u8>) {
        let index = match trino_core::text::BitmapFont::parse(&table) {
            Ok(font) => trino_core::text::GlyphIndex::build(&font),
            Err(e) => panic!("font {id:?}: invalid TFNT table: {e:?}"),
        };
        let table = table.into_boxed_slice();
        self.fonts
            .insert(id.0, Arc::new(FontEntry { table, index }));
    }

    /// Toggle the N64 output emulation (3-point filtering, RGBA5551 +
    /// ordered dither). Defaults to on for [`SimProfile::N64`].
    pub fn set_n64_look(&mut self, on: bool) {
        // 3D bind groups pick their sampler by the look.
        self.resampled();
        if self.n64_look != on {
            self.n64_look = on;
            self.caps.sprite_filter = self.profile.caps().sprite_filter && !on;
            self.queue.write_buffer(
                &self.globals_buf,
                0,
                &globals_bytes(self.internal_size.0, self.internal_size.1, on),
            );
        }
    }

    pub fn n64_look(&self) -> bool {
        self.n64_look
    }

    /// The current frame's 3D on the N64 (the N64 profile only; zeros
    /// otherwise): CPU and RSP time estimated by `trino_core::perf::N64_COST`,
    /// each draw sent where the console sends it ([`N64Estimate`]).
    pub fn n64_estimate(&self) -> N64Estimate {
        let rsp = trino_core::perf::RspWork {
            draws: self.n64.rsp_draws,
            tris: self.n64.rsp_tris,
            water_draws: self.n64.water_draws,
            water_tris: self.n64.water_tris,
        };
        let (cpu_us, rsp_us) =
            trino_core::perf::N64_COST.split_us(&self.n64.cpu, self.n64.cpu_draws, &rsp);
        let cpu_us = cpu_us + trino_core::perf::N64_COST.blobs_us(self.n64.shadow_blobs);
        N64Estimate {
            cpu_us,
            rsp_us,
            cpu_draws: self.n64.cpu_draws,
            rsp_draws: self.n64.rsp_draws,
            rsp_tris: self.n64.rsp_tris,
        }
    }

    /// Toggle strict mode: content that busts the profile's [`Caps`] panics
    /// with an actionable message instead of silently working on PC only.
    /// Defaults to off; `TRINO_STRICT=1` enables it.
    pub fn set_strict(&mut self, on: bool) {
        self.strict = on;
    }

    /// The N64 format the bake chose for sprite `id` (the PC index's
    /// `n64_format`, `trino_asset_pipeline::N64Format::texel_format`), or
    /// `None` to forget it. Strict mode on the N64 profile checks a texture
    /// by it: a CI texture's texels have TMEM's lower 2 KB (the palette
    /// takes the upper half), a 4-bit one takes half a 16-bit one's bytes
    /// (GitHub #125). Without it, the check assumes 16-bit texels.
    pub fn set_texture_format(&mut self, id: SpriteId, format: Option<trino_core::TexelFormat>) {
        match format {
            Some(f) => self.texture_formats.insert(id.0, f),
            None => self.texture_formats.remove(&id.0),
        };
    }

    /// Override the main screen's safe area ([`Renderer::safe_area`]);
    /// `None` goes back to the profile's (`Caps::safe_area`: the N64's TV
    /// overscan, zero elsewhere).
    pub fn set_safe_area(&mut self, insets: Option<trino_core::Insets>) {
        self.safe_area = insets;
    }

    /// The window's unsafe borders in window pixels (`left, top, right,
    /// bottom`; the Web's CSS `env(safe-area-inset-*)` × the device pixel
    /// ratio): [`Renderer::safe_area`] adds what of them the letterbox's
    /// bars do not already cover, in picture pixels, as the window and
    /// the picture change size.
    pub fn set_window_safe_area(&mut self, window: [f32; 4]) {
        self.window_safe = window;
    }

    /// The counts the UI system reported last ([`trino_core::ui`]): nodes
    /// laid out, draws, overflowing texts.
    pub fn last_ui_stats(&self) -> Option<trino_core::UiStats> {
        self.ui_stats
    }

    /// The console profile this renderer simulates.
    pub fn profile(&self) -> SimProfile {
        self.profile
    }

    /// Simulate the profile's console on `tier` hardware (issue #54): the
    /// N64 with the Expansion Pak, the New 3DS. The look stays the
    /// console's; [`Renderer::caps`] becomes the tier's table (RAM, cores,
    /// the crowd and particle scales) so a game's `caps().hw_tier` checks
    /// run here as on the console. The PC and Web profiles have one tier.
    pub fn set_hw_tier(&mut self, tier: trino_core::HwTier) {
        self.caps = self.caps.with_tier(tier);
    }

    /// The hardware tier [`Renderer::caps`] describes.
    pub fn hw_tier(&self) -> trino_core::HwTier {
        self.caps.hw_tier
    }

    /// Change the internal framebuffer resolution (the editor renders its
    /// viewport at the panel's pixel size). Recreates the offscreen color
    /// and depth targets; sprites, meshes and pipelines are kept. Callers
    /// holding [`offscreen_view`](Self::offscreen_view) must re-fetch it.
    /// Budgets ([`Caps`]) still come from the profile.
    pub fn set_internal_size(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d.min(8192);
        let size = (width.clamp(16, max), height.clamp(16, max));
        // Targets the GPU refused are no targets, whatever their size.
        if size == self.internal_size && !std::mem::take(&mut self.memory.stale) {
            return;
        }
        self.memory.stale = false;
        self.make_picture(size);
        self.internal_size = size;
        // The 3D's targets follow the picture (at the render scale).
        self.rebuild_scene_targets(true);
        // Games read the picture size from the caps (culling, layout).
        self.caps.screen_width = size.0 as u16;
        self.caps.screen_height = size.1 as u16;
        self.queue.write_buffer(
            &self.globals_buf,
            0,
            &globals_bytes(size.0, size.1, self.n64_look),
        );
    }

    /// Multisample the main screen's scene (edges of triangles and sprites)
    /// with [`MSAA_SAMPLES`] samples per pixel, or not: the PC's own
    /// profile at its best (`trino-runner-pc` and the PC app turn it on for
    /// it). The console profiles ignore it — their look is the console's.
    /// Off by default (goldens are single-sampled).
    pub fn set_msaa(&mut self, on: bool) {
        let _pipes = pipes::scope(&self.pipe_entry);
        let samples = if on && self.profile.is_native() && !self.webgl2 {
            MSAA_SAMPLES
        } else {
            1
        };
        if samples == self.msaa {
            return;
        }
        self.msaa = samples;
        if samples > 1 {
            use precompile::JobKind as J;
            for kind in [J::MsScene, J::WaterMs, J::GpuTnl, J::GpuTnlMs] {
                self.warm_wait(kind);
            }
        }
        if samples > 1 && self.ms_pipelines.is_none() {
            self.ms_pipelines = Some(scene_pipelines(
                &self.device,
                &self.sources,
                samples,
                OFFSCREEN_FORMAT,
            ));
        }
        if samples > 1 {
            self.water.ensure_ms(&self.device);
            if let Some(gpu) = &mut self.gpu {
                gpu.ensure_ms(&self.device, samples);
            }
        }
        self.msaa_targets = (samples > 1).then(|| self.new_msaa_targets(self.scene_extent()));
        self.forget_msaa_depth();
    }

    /// The multisampled targets were made again (or dropped): every pass
    /// that holds a bind group over the old depth lets it go, or it reads
    /// the depth of the last frame drawn with it.
    fn forget_msaa_depth(&mut self) {
        if let Some(ao) = &mut self.ao_pass_ms {
            ao.invalidate();
        }
        if let Some(m) = &mut self.shadow_map_ms {
            m.invalidate();
        }
        if let Some(h) = &mut self.hdr_sets[1] {
            h.ao.invalidate();
            h.map.invalidate();
        }
    }

    /// **Test hook:** make linear blending copy the picture to a linear
    /// target and back even where it can see it as sRGB: what WebGL2 does
    /// (`TRINO_LINEAR_BLEND=copy` too). The picture is the same; ADR 0068
    /// compares their costs.
    pub fn set_linear_blend_copies(&mut self, on: bool) {
        self.blend_copies = on;
    }

    /// **Test hook:** the bytes of linear blending's targets (the copies',
    /// and the scene's second color its effects take), or `None` while no
    /// frame drew under it (nothing was built).
    pub fn linear_blend_bytes(&self) -> Option<u64> {
        let spare = self.scene.as_ref().filter(|s| s.spare.is_some());
        let spare = spare.map_or(0, |s| s.color_bytes());
        self.blend_gpu.as_ref().map(|g| g.bytes() + spare)
    }

    /// **Test hook:** draw the post stack's scene in 8 bits, as on an
    /// adapter without float targets (a WebGL2 browser without
    /// `EXT_color_buffer_float`). Call it on a new renderer, before a frame
    /// with a post stack builds its passes.
    pub fn disable_float_targets(&mut self) {
        debug_assert!(self.post_pass.is_none(), "a post frame was drawn");
        self.hdr_ok = false;
    }

    /// **Test hook:** as on an adapter that can't blend into the 32-bit
    /// float format: `ScenePrecision::Bits32` draws in 64 bits.
    pub fn disable_packed_targets(&mut self) {
        self.packed_ok = false;
    }

    /// `ScenePrecision::Bits32` draws in 32 bits on this GPU.
    pub fn post_packed(&self) -> bool {
        self.hdr_ok && self.packed_ok
    }

    /// Bytes of the color textures the 3D goes through (what
    /// `PostSettings::precision` halves).
    pub fn scene_memory(&self) -> SceneMemory {
        let msaa = self.msaa_targets.as_ref().map_or(0, |t| {
            let size = t.depth_tex.size();
            let texels = u64::from(size.width) * u64::from(size.height);
            texels * post::texel(t.format) * u64::from(MSAA_SAMPLES)
        });
        SceneMemory {
            scene: self.scene.as_ref().map_or(0, |s| s.color_bytes()),
            second: (self.scene.as_ref().filter(|s| s.spare.is_some()))
                .map_or(0, |s| s.color_bytes()),
            msaa,
            chain: ([&self.post_pass, &self.parked.post].into_iter().flatten())
                .map(post::PostPass::bytes)
                .sum(),
            copies: self.blend_gpu.as_ref().map_or(0, |g| g.bytes()),
            layer: self.layer.as_ref().map_or(0, once::LayerTarget::bytes),
            ao_depth: (self.ao_pass_ms.iter())
                .chain(self.hdr_sets[1].as_ref().map(|s| &s.ao))
                .map(ao::AoPass::copy_bytes)
                .sum(),
        }
    }

    /// The float format a frame draws in (`packed`: it asked for 32 bits).
    fn float_for(&self, packed: bool) -> wgpu::TextureFormat {
        if packed && self.packed_ok {
            post::PACKED_FORMAT
        } else {
            post::HDR_FORMAT
        }
    }

    /// Draw the float scenes in `float` from here on: the passes of the
    /// format before are put aside, and the ones built for this one (by a
    /// frame, or a [`precompile`](Self::precompile)) take their place.
    fn set_float(&mut self, float: wgpu::TextureFormat) {
        if float == self.float {
            return;
        }
        self.float = float;
        let p = &mut self.parked;
        std::mem::swap(&mut self.hdr_sets, &mut p.sets);
        std::mem::swap(&mut self.post_pass, &mut p.post);
        for ms in [false, true] {
            let slot = &mut self.atmos_passes[atmos_slot(true, ms)];
            std::mem::swap(slot, &mut p.atmos[ms as usize]);
        }
        if let Some(g) = &mut self.gpu {
            g.swap_hdr(&mut p.mesh);
        }
        if let Some(g) = &mut self.blend_gpu {
            g.set_float(float, &mut p.blend);
        }
        if let Some(g) = &mut self.linear_gpu {
            g.swap_hdr(&mut p.linear);
        }
        if let Some(g) = &mut self.toon_gpu {
            g.swap_hdr(&mut p.toon);
        }
        if let Some(g) = &mut self.surface_gpu {
            g.swap_hdr(&mut p.surface);
        }
        // What is put aside is pipelines: their targets go (and the groups
        // that hold the depth of when they last drew).
        for set in p.sets.iter_mut().flatten() {
            set.ao.invalidate();
            set.map.release();
        }
        if let Some(post) = &mut p.post {
            post.release();
        }
        for pass in p.atmos.iter_mut().flatten() {
            pass.release();
        }
    }

    /// **Test hook:** `false`: the opaque draws of a batch go by their state
    /// alone, as before ADR 0090, and not from near to far.
    pub fn set_opaque_bands(&mut self, on: bool) {
        self.opaque_bands = on;
    }

    /// **Test hook:** `false`: a surface with no layers and no shadow of its
    /// own marches with the whole march's module, which draws the same.
    pub fn set_plain_march(&mut self, on: bool) {
        self.plain_march = on;
        for s in &mut self.surfaces {
            s.plain = on;
        }
    }

    /// **Test hook:** `false`: a marched surface takes its marched
    /// pipeline however far it is.
    pub fn set_march_cut(&mut self, on: bool) {
        self.march_cut = on;
    }

    /// **Test hook:** the GPU path's draw calls of this frame that left
    /// their march out, being past its fade.
    pub fn marches_cut(&self) -> u32 {
        self.gpu.as_ref().map_or(0, |g| g.marches_cut)
    }

    /// The distance from the eye past which the march of a draw reading
    /// `texture` does nothing (ADR 0122): infinite where there is no march,
    /// and for a surface that writes depth and a decal that marches the one
    /// under it (ADR 0129 §8), which keep their pipelines.
    fn march_end(&self, texture: Option<TexKey>) -> f32 {
        texture
            .filter(|t| self.march_cut && t.has_maps())
            .and_then(|t| surface_of(&self.surfaces, t.layers)?.set.parallax)
            .filter(|p| p.depth_mm > 0 && !p.writes_depth() && !p.is_under())
            .map_or(f32::INFINITY, |p| {
                let (from, to) = p.fade();
                to.max(from + 1e-3)
            })
    }

    /// **Test hook:** the copy targets linear blending made so far.
    pub fn linear_blend_targets_made(&self) -> u32 {
        self.blend_gpu.as_ref().map_or(0, |g| g.made)
    }

    /// Samples per pixel of the scene (1 = no multisampling).
    pub fn msaa(&self) -> u32 {
        self.msaa
    }

    /// Apply quality settings ([`QualitySettings`], issue #55, ADR 0023):
    /// MSAA, the render scale and dynamic resolution, the AO's quality (or
    /// none), the LOD bias [`Renderer::lod_bias`] reports, the textures'
    /// filter and anisotropy, the upscale's sharpening and the present mode
    /// of the frame limit. The native profile (and the Web) only: the
    /// console profiles keep their console's look and ignore it, like
    /// `set_msaa`. Hosts call it at start-up and on every change; the
    /// sleep-based cap of `FrameLimit::Fps` is theirs
    /// ([`crate::pacing::FrameLimiter`]).
    pub fn apply_quality(&mut self, settings: &QualitySettings) {
        if !self.profile.is_native() {
            return;
        }
        let q = settings.clamped();
        self.set_msaa(q.msaa > 1);
        self.quality.ao = Some(q.ao);
        self.quality.shadows = Some(q.shadows);
        self.quality.shadow_cascades = Some(q.shadow_cascades);
        self.quality.post = Some(q.post);
        self.quality.lod_bias = q.lod_bias;
        if self.quality.surface != Some(q.surface) {
            self.quality.surface = Some(q.surface);
            // (Their groups hold the level.)
            self.tex3d.retain(|k, _| !k.has_maps());
        }
        self.quality.sharpen = q.sharpen;
        self.quality.frame_limit = q.frame_limit;
        if q.texture_filter != self.quality.filter {
            self.quality.filter = q.texture_filter;
            self.tex_filter = self.resolve_filter(self.game_filter);
        }
        self.set_anisotropy(q.anisotropy);
        let changed = self.quality.applied.is_none_or(|a| {
            a.render_scale != q.render_scale || a.dynamic_resolution != q.dynamic_resolution
        });
        self.quality.applied = Some(q);
        if changed {
            let start = q.start_scale();
            self.dynres = q.dynamic_resolution.map(|d| {
                crate::dynres::DynResController::new(
                    d.target_for(self.frame_interval_us()),
                    d.min_scale,
                    d.max_scale,
                    start,
                )
            });
            self.set_render_scale(start);
        } else if let (Some(c), Some(d)) = (&mut self.dynres, q.dynamic_resolution) {
            c.set_target(d.target_for(q.frame_limit.interval_us(self.quality.refresh_hz)));
        }
        self.apply_present_mode();
    }

    /// The quality settings last applied (`None`: never; the console
    /// profiles never take any).
    pub fn quality(&self) -> Option<QualitySettings> {
        self.quality.applied
    }

    /// The 3D's render scale now (1 = the picture's resolution; dynamic
    /// resolution moves it).
    pub fn render_scale(&self) -> f32 {
        self.quality.scale
    }

    /// The 3D's size now: the picture's at a scale of 1.
    pub fn scene_size(&self) -> (u32, u32) {
        self.scene.as_ref().map_or(self.internal_size, |s| s.size)
    }

    /// The size the 3D's targets (and their MSAA and water copies) are
    /// allocated at: [`scene_size`](Self::scene_size) or, under dynamic
    /// resolution, the largest its range reaches.
    pub fn scene_extent(&self) -> (u32, u32) {
        self.scene.as_ref().map_or(self.internal_size, |s| s.extent)
    }

    /// Draw the 3D at `scale` × the picture's resolution (0.25..=2.0),
    /// upscaled onto it (the native profile; a no-op elsewhere). Dynamic
    /// resolution calls it as it goes.
    pub fn set_render_scale(&mut self, scale: f32) {
        if !self.profile.is_native() {
            return;
        }
        self.quality.scale = scale.clamp(0.25, 2.0);
        self.rebuild_scene_targets(false);
    }

    /// The display's refresh rate (the host's monitor): what VSync and the
    /// dynamic resolution's default target are measured against.
    pub fn set_refresh_hz(&mut self, hz: u32) {
        self.quality.refresh_hz = hz.clamp(20, 1000);
        if let (Some(c), Some(d)) = (
            &mut self.dynres,
            self.quality.applied.and_then(|q| q.dynamic_resolution),
        ) {
            c.set_target(
                d.target_for(
                    self.quality
                        .frame_limit
                        .interval_us(self.quality.refresh_hz),
                ),
            );
        }
        self.apply_present_mode();
    }

    /// The display's refresh rate [`set_refresh_hz`](Self::set_refresh_hz)
    /// gave (60 by default).
    pub fn refresh_hz(&self) -> u32 {
        self.quality.refresh_hz
    }

    /// The host's frame interval, µs: what dynamic resolution holds where
    /// the adapter has no timestamp queries (WebGL2, some drivers). Call it
    /// once per frame, after `end_frame`.
    pub fn report_frame_time(&mut self, us: u32) {
        self.host_frame_us = Some(us);
    }

    /// The last measured GPU frame time, µs (timestamp queries, else the
    /// host's frame interval; 0 before the first measurement).
    pub fn gpu_frame_us(&self) -> u32 {
        self.last_gpu_us
    }

    /// The adapter times its frames with timestamp queries (else dynamic
    /// resolution follows the host's frame intervals).
    pub fn has_gpu_timer(&self) -> bool {
        self.device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY)
    }

    /// The present mode the window uses now (`None` headless).
    pub fn present_mode(&self) -> Option<wgpu::PresentMode> {
        self.surface.as_ref().map(|s| s.config.present_mode)
    }

    /// The frame interval the limit and the display give, µs.
    fn frame_interval_us(&self) -> u32 {
        self.quality
            .frame_limit
            .interval_us(self.quality.refresh_hz)
    }

    fn apply_present_mode(&mut self) {
        let Some(ss) = &mut self.surface else {
            return;
        };
        let mode = crate::pacing::present_mode(
            self.quality.frame_limit,
            self.quality.refresh_hz,
            &ss.modes,
        );
        // FIFO is what AutoVsync gives; keep the configuration untouched
        // until a limit asks for something else.
        let current = match ss.config.present_mode {
            wgpu::PresentMode::AutoVsync => wgpu::PresentMode::Fifo,
            m => m,
        };
        if mode != current {
            ss.config.present_mode = mode;
            ss.surface.configure(&self.device, &ss.config);
        }
    }

    fn set_anisotropy(&mut self, n: u8) {
        if n == self.quality.anisotropy {
            return;
        }
        self.quality.anisotropy = n;
        self.tex3d_aniso = (n > 1).then(|| {
            self.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("trino-tex3d-aniso"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: n as u16,
                ..Default::default()
            })
        });
        // Bind groups hold their samplers.
        self.resampled();
    }

    /// Every texture is sampled another way from here on: the groups are
    /// made again, and so are the holes in a kept lamp map.
    fn resampled(&mut self) {
        self.tex3d.clear();
        self.sampling_rev += 1;
    }

    /// What a game's filter means here: `Default` is the quality's filter,
    /// else the profile's.
    fn resolve_filter(&self, filter: TexFilter) -> TexFilter {
        match filter {
            TexFilter::Default => match self.quality.filter {
                TexFilter::Default => default_filter(self.profile),
                f => f,
            },
            f => f,
        }
    }

    /// The 3D's targets for the current scale: the picture's own at 1, a
    /// scaled set otherwise. Under dynamic resolution one set covers its
    /// whole range (allocated at the largest size, drawn at the current
    /// one), so its steps allocate nothing. `force`: the picture changed,
    /// rebuild even at the same size.
    fn rebuild_scene_targets(&mut self, force: bool) {
        let max = self.device.limits().max_texture_dimension_2d.min(8192);
        let native = self.profile.is_native();
        let size = if native {
            upscale::scene_size(
                self.internal_size,
                self.quality.scale * self.memory.fit,
                max,
            )
        } else {
            self.internal_size
        };
        let range = self.dynres.as_ref().filter(|_| native).map(|c| c.range().1);
        let extent = range.map_or(size, |top| {
            let top = top.max(self.quality.scale) * self.memory.fit;
            let e = upscale::scene_size(self.internal_size, top, max);
            (e.0.max(size.0), e.1.max(size.1))
        });
        let scaled = range.is_some() || size != self.internal_size;
        // The post stack draws the 3D into its own targets at any scale,
        // in HDR where the adapter can.
        let post = native && self.post_targets;
        let need = scaled || post;
        let format = if post && self.hdr_ok {
            self.float
        } else {
            OFFSCREEN_FORMAT
        };
        if !force {
            match &mut self.scene {
                Some(t) if need && t.extent == extent && t.format == format => {
                    t.size = size;
                    return;
                }
                None if !need => return,
                _ => {}
            }
        }
        self.note_growth();
        if self.memory.policy.release_first {
            // The old ones first: two sets at once are what a small GPU
            // has no room for.
            self.water.destroy_targets();
            self.layer = None;
            if let Some(s) = self.scene.take() {
                s.destroy();
            }
            if let Some(m) = self.msaa_targets.take() {
                m.color.texture().destroy();
                m.depth_tex.destroy();
            }
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        let scene = need.then(|| {
            upscale::SceneTargets::new(&self.device, extent, size, format, self.view_formats)
        });
        let alloc = scene.as_ref().map_or(self.internal_size, |s| s.extent);
        let msaa = (self.msaa > 1).then(|| self.new_msaa_targets(alloc));
        self.water.resize(&self.device, alloc);
        // (Under `release_first` there are no old ones by now.)
        self.note_beside(
            scene.as_ref().map_or(0, |s| s.bytes()) + msaa.as_ref().map_or(0, |m| m.bytes()),
        );
        self.scene = scene;
        if msaa.is_some() {
            self.msaa_targets = msaa;
        }
        for ao in [&mut self.ao_pass, &mut self.ao_pass_ms]
            .into_iter()
            .flatten()
        {
            ao.invalidate();
        }
        for m in [&mut self.shadow_map, &mut self.shadow_map_ms]
            .into_iter()
            .flatten()
        {
            m.invalidate();
        }
        for set in self.hdr_sets.iter_mut().flatten() {
            set.ao.invalidate();
            set.map.invalidate();
        }
    }

    /// After a frame: read the GPU timer (or take the host's interval) and
    /// let dynamic resolution move the scale.
    fn after_frame(&mut self) {
        if let Some(z) = &mut self.gpu_zones {
            z.read(&self.device);
        }
        let measured = match &mut self.gpu_timer {
            Some(t) => t.read(&self.device),
            None => self.host_frame_us.take(),
        };
        let Some(us) = measured else {
            return;
        };
        self.last_gpu_us = us;
        let timed = self.gpu_timer.is_some();
        let Some(c) = &mut self.dynres else {
            return;
        };
        c.set_intervals(!timed);
        if !c.record(us) {
            return;
        }
        let scale = c.scale();
        if (scale - self.quality.scale).abs() > 1e-4 {
            self.set_render_scale(scale);
        }
    }

    /// Toggle the N64 VI dedither filter (on by default; it only runs with
    /// the N64 look). The console enables the same filter
    /// (`FILTERS_RESAMPLE_ANTIALIAS_DEDITHER` in the N64 shim): each
    /// pixel's 5-bit channels move one 8-bit step toward each of its 8
    /// neighbours that differ — the restore filter that turns the RDP's
    /// magic-square dither back into smooth gradients.
    pub fn set_vi_dedither(&mut self, on: bool) {
        self.vi_dedither = on;
    }

    pub fn vi_dedither(&self) -> bool {
        self.vi_dedither
    }

    /// How a stereo frame shows on this window (the 3DS profile only,
    /// issue #63): a preview mode, or `Off` (the simulated 3D slider down:
    /// frames are mono). A review tool for the editor, `cargo xtask ui shot
    /// --stereo` and `TRINO_STEREO`; the eyes themselves are the console's.
    pub fn set_stereo_view(&mut self, view: StereoView) {
        self.stereo_view = view;
    }

    pub fn stereo_view(&self) -> StereoView {
        self.stereo_view
    }

    /// The simulated 3D slider (0..=1, 1 by default) under a preview mode.
    pub fn set_stereo_slider(&mut self, slider: f32) {
        self.stereo_slider = if slider.is_nan() {
            0.0
        } else {
            slider.clamp(0.0, 1.0)
        };
    }

    pub fn stereo_slider(&self) -> f32 {
        self.stereo_slider
    }

    /// The last frame's eye (RGBA8, the main target's size): `None` unless
    /// it drew two.
    pub fn read_eye(&self, eye: trino_core::Eye) -> Option<Vec<u8>> {
        if self.last_stats.stereo.eyes != 2 || eye == trino_core::Eye::Mono {
            return None;
        }
        let tex = self.stereo_pass.as_ref()?.eye_texture(eye)?;
        self.try_read_texture(tex, self.internal_size)
    }

    /// The stereo eye the T&L projects for now: its shift and the
    /// convergence (`(0, _)` outside a replay).
    fn eye_view(&self) -> (f32, f32) {
        let f = &self.stereo.frame;
        (f.eye_shift(self.stereo.eye), f.convergence)
    }

    /// The recording, when this top-screen call is to be recorded (a stereo
    /// frame before its replay); else marks the top screen drawn.
    fn recording(&mut self) -> Option<&mut stereo::Recording> {
        if self.screen != 0 {
            return None;
        }
        if self.stereo.recording {
            return Some(&mut self.stereo.rec);
        }
        self.stereo.top_drawn = true;
        None
    }

    /// Like [`recording`](Self::recording) for a state change.
    fn recording_state(&mut self) -> Option<&mut stereo::Recording> {
        (self.screen == 0 && self.stereo.recording).then_some(&mut self.stereo.rec)
    }

    fn top_state(&self) -> TopState {
        TopState {
            camera: self.camera,
            light: self.light,
            locals: self.locals,
            game_filter: self.game_filter,
            wetness: self.wetness,
            water: self.water_state,
            shadow_game: self.shadow_game,
            shadows: self.shadows,
        }
    }

    /// Back to `start`, with empty draw lists: one eye's replay begins.
    fn restart_top(&mut self, start: &TopState) {
        self.camera = start.camera;
        self.light = start.light;
        self.locals = start.locals;
        self.game_filter = start.game_filter;
        self.tex_filter = self.resolve_filter(start.game_filter);
        self.wetness = start.wetness;
        self.water_state = start.water;
        self.shadow_game = start.shadow_game;
        let stats = self.shadows.stats;
        self.shadows = start.shadows;
        self.shadows.stats = stats;
        self.clear_top_lists();
        self.tnl_ctx = None;
    }

    /// The top screen's recorded draws (what `draw_commands` renders).
    fn clear_top_lists(&mut self) {
        self.commands.clear();
        self.cmd_linear = false;
        self.tri_verts.clear();
        self.tri2d_verts.clear();
        self.scissor = None;
        self.pending_tris.clear();
        self.pending_tex.clear();
        self.pending_mix.clear();
        self.pending_glow.clear();
        self.pending_paint.clear();
        self.pending_surf.clear();
        self.light_sets.clear();
        self.linear_sets.clear();
        self.base_lit = 0;
        self.water_sets.clear();
        self.pending_shadow.clear();
        self.map_casters.clear();
        self.lamp_casters.clear();
        self.map_own.clear();
        self.map_cuts.clear();
        self.cpu_jobs.clear();
        self.job_ctxs.clear();
    }

    /// Draw the recorded top screen once per eye, as the 3DS does: each
    /// eye replayed from the state recording began with into the main
    /// target, kept in its texture, then the preview composed into the
    /// main target. Leaves the state the recording ended with, mono.
    fn replay_eyes(&mut self) {
        self.stereo.recording = false;
        let rec = std::mem::take(&mut self.stereo.rec);
        let start = *self.stereo_start;
        let size = self.internal_size;
        let (mut cmds, mut tris) = (0, 0);
        for eye in [trino_core::Eye::Left, trino_core::Eye::Right] {
            self.restart_top(&start);
            self.stereo.eye = eye;
            self.stereo.depth = trino_core::LayerDepth::SCREEN;
            trino_core::stereo::replay(self, &rec.cmds, &rec.data());
            self.flush_model_batch();
            cmds += self.commands.len() as u32;
            tris += (self.tri_verts.len() / 3) as u32;
            self.draw_commands(Dest::Main);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            self.stereo_pass
                .get_or_insert_with(|| stereo::StereoPass::new(&self.device))
                .store_eye(&self.device, &mut encoder, &self.offscreen_tex, size, eye);
            self.queue.submit([encoder.finish()]);
        }
        let view = self.stereo_view;
        if view.composes() {
            self.warm_wait(precompile::JobKind::Stereo(view));
        }
        {
            let _pipes = pipes::scope(&self.pipe_entry);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            self.stereo_pass
                .get_or_insert_with(|| stereo::StereoPass::new(&self.device))
                .compose(
                    &self.device,
                    &mut encoder,
                    &self.offscreen_tex,
                    &self.offscreen_view,
                    size,
                    view,
                    self.flash_frames as u32,
                );
            self.queue.submit([encoder.finish()]);
        }
        self.clear_top_lists();
        self.tnl_ctx = None;
        (self.main_cmds, self.main_tris) = (cmds, tris);
        self.stereo.eye = trino_core::Eye::Mono;
        self.stereo.rec = rec;
    }

    /// What the screen-space AO shows ([`AoView`]): as the game sets it
    /// (the default), off, always on, or the occlusion alone. The editor's
    /// Scene view toggle and `TRINO_AO=off|on|mask`. Only the native
    /// profile runs the pass (`Caps::ao_tier`); the console profiles show
    /// what the consoles do, the AO baked into the models.
    /// Show every frame as a viewer with `mode`'s color vision sees it
    /// (Machado 2009; `Off` = as drawn): a review view for the editor,
    /// `cargo xtask access shot` and `TRINO_CVD`, never a game's look. It
    /// applies at `end_frame`, after the VI filter, to both screens, so the
    /// window, the editor and read-backs all see it.
    pub fn set_cvd_view(&mut self, mode: trino_core::CvdMode) {
        self.cvd_view = mode;
    }

    pub fn cvd_view(&self) -> trino_core::CvdMode {
        self.cvd_view
    }

    /// Strobes seen so far: frames where a full-screen fill (a quarter of
    /// the picture or more) brightened the frame more than three times in
    /// a second (frames counted at 60 Hz). Strict mode logs a warning on
    /// each; `trino_core::ScreenFlash` under `flash_guard` never makes one.
    pub fn flash_strobes(&self) -> u32 {
        self.flash_monitor.strobes
    }

    /// What the post stack shows (issue #64): as the game sets it, never,
    /// always ([`trino_core::PostSettings::FILMIC`] when the game sets
    /// none) or the bloom alone — the editor's Scene view toggle and
    /// `TRINO_POST=off|on|bloom`. Only the native profile (and the Web)
    /// runs the stack ([`trino_core::Caps::post_tier`]).
    pub fn set_post_view(&mut self, view: PostView) {
        self.post_view = view;
    }

    pub fn post_view(&self) -> PostView {
        self.post_view
    }

    /// The adapter renders the post stack's scene in `Rgba16Float` (else
    /// 8-bit: no range past 1, the rest of the stack the same).
    pub fn post_hdr(&self) -> bool {
        self.hdr_ok
    }

    /// Register a baked grading LUT (`TLUT`, a `[luts.*]` asset's blob)
    /// under its handle; a re-upload replaces it (live reload). Hosts call
    /// it for every blob that starts with `TLUT`
    /// ([`trino_core::post::TLUT_MAGIC`]). Returns the GPU bytes.
    pub fn upload_lut(
        &mut self,
        id: trino_core::LutId,
        bytes: &[u8],
    ) -> Result<u64, trino_core::LutError> {
        let lut = trino_core::Lut::parse(bytes)?;
        let tex = post::LutTex::new(&self.device, &self.queue, &lut);
        self.luts.insert(id, tex);
        Ok(post::LutTex::bytes(lut.size()))
    }

    /// A baked blob the host loads: when it is a grading LUT (`TLUT`
    /// magic), also upload it as one (its handle is the blob's), and a
    /// painted mask (`TPNM`, issue #372) as one. Returns whether it was a
    /// LUT; a broken one is logged and skipped.
    pub fn take_lut_blob(&mut self, id: u32, bytes: &[u8]) -> bool {
        if bytes.starts_with(trino_core::paint::TPNM_MAGIC) && !self.upload_mask(id, bytes) {
            eprintln!("[trino] painted mask {id:08x}: not a TPNM this engine reads");
        }
        if !bytes.starts_with(&trino_core::post::TLUT_MAGIC) {
            return false;
        }
        if let Err(e) = self.upload_lut(trino_core::LutId(id), bytes) {
            eprintln!("[trino] LUT {id:08x}: {e:?}");
        }
        true
    }

    /// The player's accessibility settings the renderer honors itself:
    /// the daltonization filter (`cvd_filter` on: `cvd`'s correction).
    /// Hosts call it every frame with `Platform::access()`.
    pub fn apply_access(&mut self, access: &trino_core::AccessSettings) {
        self.set_cvd_filter(if access.cvd_filter {
            access.cvd
        } else {
            trino_core::CvdMode::Off
        });
    }

    /// Forget a LUT (its group unloaded); returns the bytes freed.
    pub fn remove_lut(&mut self, id: trino_core::LutId) -> u64 {
        self.luts
            .remove(&id)
            .map_or(0, |t| post::LutTex::bytes(t.size))
    }

    pub fn has_lut(&self, id: trino_core::LutId) -> bool {
        self.luts.contains_key(&id)
    }

    /// The player's daltonization filter (issue #64): every frame of the
    /// native profile and the Web is corrected for `mode` (Fidaner 2005
    /// over the Machado 2009 simulation, `trino_core::access::color::
    /// correction`), the HUD included, before the simulation view. `Off`
    /// and `Grayscale` draw nothing. Hosts pass `AccessSettings::cvd` while
    /// `cvd_filter` is on; the console profiles ignore it (the consoles'
    /// answer is the semantic palettes).
    pub fn set_cvd_filter(&mut self, mode: trino_core::CvdMode) {
        self.cvd_filter = mode;
    }

    pub fn cvd_filter(&self) -> trino_core::CvdMode {
        self.cvd_filter
    }

    /// The filter's mode this frame (`Off` where it doesn't run).
    fn frame_cvd_filter(&self) -> trino_core::CvdMode {
        use trino_core::CvdMode as M;
        match self.cvd_filter {
            M::Off | M::Grayscale => M::Off,
            // (A debug view's colors are its legend's.)
            _ if self.view.covers() => M::Off,
            _ if self.caps.post_tier != trino_core::PostTier::Full => M::Off,
            m => m,
        }
    }

    /// The post settings this frame runs with and whether it shows the
    /// bloom alone: the game's (or the view's), on the Full tier only, the
    /// quality preset's level applied (Off keeps the tonemap and the
    /// grading and drops the bloom, vignette and grain).
    fn frame_post(&self) -> Option<(trino_core::PostSettings, bool)> {
        if self.caps.post_tier != trino_core::PostTier::Full {
            return None;
        }
        // A speed blur without post settings runs over the neutral stack.
        let blur_only = (self.post_view == PostView::Game
            && self.frame_speed_blur(false).is_some())
        .then_some((trino_core::PostSettings::DEFAULT, false));
        let (mut p, mask) = self.post_view.resolve(self.post).or(blur_only)?;
        if self.quality.post == Some(trino_core::PostSetting::Off) && !mask {
            p.bloom = None;
            p.vignette = 0.0;
            p.grain = 0.0;
        }
        Some((p, mask))
    }

    /// The speed blur this frame draws (`mask`: the frame shows the bloom
    /// alone): the game's, unless the quality preset's post level is Off.
    fn frame_speed_blur(&self, mask: bool) -> Option<trino_core::SpeedBlur> {
        if mask || self.quality.post == Some(trino_core::PostSetting::Off) {
            return None;
        }
        self.speed_blur
    }

    /// The preset's bloom: its most levels and whether the chain starts at
    /// half the picture's size (`None`: no bloom). High when never applied
    /// (smoke runs and goldens pin High).
    fn bloom_cap(&self) -> Option<(u32, bool)> {
        use trino_core::PostSetting as P;
        match self.quality.post.unwrap_or(P::High) {
            P::Off => None,
            P::Low => Some((3, false)),
            P::Medium => Some((4, true)),
            P::High => Some((post::MAX_LEVELS, true)),
        }
    }

    pub fn set_ao_view(&mut self, view: AoView) {
        self.ao_view = view;
    }

    pub fn ao_view(&self) -> AoView {
        self.ao_view
    }

    /// What the occlusion of a picture of `size` is worked out with.
    fn ao_uniform(&self, ao: AmbientOcclusion, mask: bool, size: (u32, u32)) -> ao::AoUniform {
        use trino_core::math3d::{cos, sin};
        let half = self.camera.fov_y * 0.5;
        let fog = self.light.fog;
        ao::AoUniform {
            size,
            focal: cos(half) / sin(half) * size.1 as f32 * 0.5,
            near: self.camera.near_plane(),
            ao,
            fog: if fog.enabled() {
                (fog.near, fog.far)
            } else {
                (0.0, 0.0)
            },
            mask,
        }
    }

    /// The AO this frame runs with, and whether it shows as the mask: the
    /// game's, its quality replaced (or the pass dropped) by the quality
    /// settings', then the view's override.
    fn frame_ao(&self) -> Option<(AmbientOcclusion, bool)> {
        if self.caps.ao_tier != AoTier::ScreenSpace {
            return None;
        }
        let ao = match self.quality.ao {
            None => self.ao,
            Some(level) => self.ao.and_then(|a| {
                level
                    .cap(a.quality)
                    .map(|quality| AmbientOcclusion { quality, ..a })
            }),
        };
        self.ao_view.resolve(ao)
    }

    /// The scene's color is the post stack's HDR target (`scene_pass`: the
    /// 3D draws into the scene targets this frame).
    fn scene_is_hdr(&self, scene_pass: bool) -> bool {
        scene_pass && self.scene.as_ref().is_some_and(|t| post::is_hdr(t.format))
    }

    /// The post stack's scene holds linear light this frame, from its clear
    /// to the composite (`LinearBlend::scene`, ADR 0068 §4): every draw into
    /// it goes through a twin, whatever its class.
    fn linear_scene(&self, scene_pass: bool) -> bool {
        self.scene_asked && self.scene_is_hdr(scene_pass)
    }

    /// The atmosphere's uniform for this frame's camera and light: the
    /// world's up and the sun in view space, the sun on the picture and
    /// the shafts' fade there.
    fn atmos_uniform(
        &self,
        air: trino_core::Atmosphere,
        scene_pass: bool,
    ) -> atmosphere::AtmosUniform {
        let (w, h) = if scene_pass {
            self.scene_size()
        } else {
            self.internal_size
        };
        let half = self.camera.fov_y * 0.5;
        let focal = trino_core::math3d::cos(half) / trino_core::math3d::sin(half) * h as f32 * 0.5;
        let view = self.camera.view();
        let up = view.transform_dir(air.up).normalized();
        let sun = view.transform_dir(air.to_sun(self.light.dir));
        let (sun_px, fade) =
            trino_core::atmosphere::sun_on_screen(sun, focal, (w as f32, h as f32));
        atmosphere::AtmosUniform {
            size: (w, h),
            focal,
            near: self.camera.near_plane(),
            air,
            eye_height: air.height_of(self.camera.eye),
            up_view: [up.x, up.y, up.z],
            sun_view: [sun.x, sun.y, sun.z],
            sun_px,
            shafts: air.shafts * fade,
            shaft_alloc: (1, 1),
            shaft_scale: atmosphere::shaft_scale(self.scene_extent().1),
        }
    }

    /// The atmosphere this frame runs with: the game's, on the native tier,
    /// unless the AO's mask view replaces the 3D.
    fn frame_atmos(&self, ao: Option<(AmbientOcclusion, bool)>) -> Option<trino_core::Atmosphere> {
        if !self.caps.atmosphere || ao.is_some_and(|(_, mask)| mask) {
            return None;
        }
        self.atmos
    }

    /// View of the internal framebuffer — the editor registers this as an
    /// egui texture to show the game inside a viewport panel.
    pub fn offscreen_view(&self) -> &wgpu::TextureView {
        &self.offscreen_view
    }

    /// Upload an RGBA8 texture for `id`. Re-uploading the same id replaces
    /// the content (this is what makes asset live-reload work: handles are
    /// stable, content is swapped in place).
    ///
    /// A size the device can't make (0, or past
    /// `max_texture_dimension_2d`) or pixel data of another length uploads
    /// nothing and logs why (issue #121: it reached wgpu's validation,
    /// which aborts): what a damaged or modded asset file can ask for.
    pub fn upload_sprite(&mut self, id: SpriteId, width: u32, height: u32, rgba: &[u8]) {
        if !self.sprite_size_ok(id, width, height) {
            return;
        }
        if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            eprintln!(
                "[trino] sprite {id:?}: {} bytes of pixels do not make {width}x{height} RGBA8; not uploaded",
                rgba.len()
            );
            return;
        }
        let alpha = SpriteAlpha::of_rgba(rgba);
        self.install_sprite(id, (width, height), OFFSCREEN_FORMAT, &[rgba], alpha);
    }

    /// [`PcRenderer::upload_sprite`] with a mipmap chain (Bongo-Kart #178):
    /// the smaller levels are made here from `rgba` by
    /// [`trino_core::mip`] (linear light, alpha-weighted), down to 4 texels
    /// on the smaller side. Bilinear 3D draws on a target with
    /// [`Caps::mipmaps`] then sample the level that fits each pixel; 2D
    /// draws and the console profiles keep sampling level 0. A size that
    /// can't carry a chain (not powers of two, or under 4 texels) uploads
    /// level 0 alone, as [`PcRenderer::upload_sprite`].
    pub fn upload_sprite_mipmapped(&mut self, id: SpriteId, width: u32, height: u32, rgba: &[u8]) {
        self.upload_sprite_mipmapped_with(id, width, height, rgba, Default::default());
    }

    /// [`PcRenderer::upload_sprite_mipmapped`] with what the texture's
    /// alpha means ([`trino_core::mip::MipAlpha`]): a height, a gloss or a
    /// mask doesn't weigh the colors.
    pub fn upload_sprite_mipmapped_with(
        &mut self,
        id: SpriteId,
        width: u32,
        height: u32,
        rgba: &[u8],
        mean: trino_core::mip::MipAlpha,
    ) {
        if !trino_core::mip::chainable(width, height)
            || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4
        {
            self.upload_sprite(id, width, height, rgba);
            return;
        }
        if !self.sprite_size_ok(id, width, height) {
            return;
        }
        let mut chain = vec![0u8; trino_core::mip::rgba8_chain_bytes(width, height)];
        chain[..rgba.len()].copy_from_slice(rgba);
        trino_core::mip::fill_rgba8_chain_with(&mut chain, width, height, mean);
        let levels: Vec<&[u8]> = (0..trino_core::mip::levels(width, height))
            .map(|l| {
                let at = trino_core::mip::rgba8_level_offset(width, height, l);
                let (lw, lh) = trino_core::mip::level_size(width, height, l);
                &chain[at..at + (lw * lh * 4) as usize]
            })
            .collect();
        let alpha = SpriteAlpha::of_rgba(rgba);
        self.install_sprite(id, (width, height), OFFSCREEN_FORMAT, &levels, alpha);
    }

    /// Does this renderer sample block-compressed sprites
    /// ([`PcRenderer::upload_sprite_bc`])? The device has
    /// `TEXTURE_COMPRESSION_BC` (requested where the adapter has it, unless
    /// `TRINO_BC=0`) and [`PcRenderer::set_bc`] left it on.
    pub fn supports_bc(&self) -> bool {
        self.bc
    }

    /// Does [`PcRenderer::upload_sprite_compressed`] take `format`: the
    /// device samples it (BC also needs [`PcRenderer::set_bc`] on).
    pub fn supports_compressed(&self, format: CompressedFormat) -> bool {
        if format.is_bc() {
            self.bc
        } else {
            self.device.features().contains(format.feature())
        }
    }

    /// Turn BC uploads off (`false`: [`PcRenderer::upload_sprite_bc`]
    /// refuses, as on a GPU without BC) or back on where the device has it.
    pub fn set_bc(&mut self, on: bool) {
        self.bc = on
            && self
                .device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    }

    /// Upload a BC texture for `id` ([`PcRenderer::upload_sprite_compressed`]
    /// with its alpha read from the blocks).
    pub fn upload_sprite_bc(
        &mut self,
        id: SpriteId,
        width: u32,
        height: u32,
        format: CompressedFormat,
        blocks: &[u8],
    ) -> bool {
        self.upload_sprite_compressed(id, width, height, format, blocks, None)
    }

    /// Upload a block-compressed texture for `id` (`width` and `height`
    /// multiples of 4, `blocks` in row-major order), replacing any previous
    /// one. Returns `false` and uploads nothing when the renderer doesn't
    /// sample `format` ([`PcRenderer::supports_compressed`]), or the size
    /// or the block data is not a texture it can make (logged): the caller
    /// uploads decoded RGBA8 instead. `alpha`: what the texture's alpha
    /// does ([`SpriteAlpha`]: a host that has the master knows it best);
    /// `None` reads it from BC blocks ([`gpu_tnl::bc_alpha_class`]), and
    /// takes the ETC2 RGBA and ASTC formats as blending.
    pub fn upload_sprite_compressed(
        &mut self,
        id: SpriteId,
        width: u32,
        height: u32,
        format: CompressedFormat,
        blocks: &[u8],
        alpha: Option<SpriteAlpha>,
    ) -> bool {
        if !self.supports_compressed(format) {
            return false;
        }
        // Sizes and lengths a bad file can carry: refused (the caller then
        // uploads the decoded pixels) instead of failing wgpu's validation.
        if !self.sprite_size_ok(id, width, height) {
            return false;
        }
        if !width.is_multiple_of(4) || !height.is_multiple_of(4) {
            eprintln!("[trino] sprite {id:?}: {width}x{height} is not whole 4x4 blocks");
            return false;
        }
        let row = width / 4 * format.block_bytes();
        if blocks.len() as u64 != u64::from(row) * u64::from(height / 4) {
            eprintln!(
                "[trino] sprite {id:?}: {} bytes of blocks do not make {width}x{height} {format:?}",
                blocks.len()
            );
            return false;
        }
        let alpha = alpha.unwrap_or_else(|| gpu_tnl::bc_alpha_class(format, blocks));
        self.install_sprite(id, (width, height), format.wgpu(), &[blocks], alpha);
        true
    }

    /// [`PcRenderer::upload_sprite_compressed`] with a mipmap chain
    /// (Bongo-Kart #178): `levels[0]` is the texture, each next one half
    /// its size, as [`trino_core::mip::levels`] counts them (a bake's
    /// `TBCN` or KTX2 levels). A chain of another length, or a level of
    /// the wrong size, uploads nothing and returns `false`.
    pub fn upload_sprite_compressed_levels(
        &mut self,
        id: SpriteId,
        width: u32,
        height: u32,
        format: CompressedFormat,
        levels: &[&[u8]],
        alpha: Option<SpriteAlpha>,
    ) -> bool {
        if levels.len() <= 1 {
            return levels.first().is_some_and(|l0| {
                self.upload_sprite_compressed(id, width, height, format, l0, alpha)
            });
        }
        if !self.supports_compressed(format) || !self.sprite_size_ok(id, width, height) {
            return false;
        }
        if !trino_core::mip::chainable(width, height)
            || levels.len() as u32 != trino_core::mip::levels(width, height)
        {
            eprintln!(
                "[trino] sprite {id:?}: {} levels are not the {width}x{height} chain",
                levels.len()
            );
            return false;
        }
        for (l, data) in levels.iter().enumerate() {
            let (lw, lh) = trino_core::mip::level_size(width, height, l as u32);
            let want = u64::from(lw / 4 * format.block_bytes()) * u64::from(lh / 4);
            if data.len() as u64 != want {
                eprintln!(
                    "[trino] sprite {id:?}: level {l} has {} bytes of blocks, not {want}",
                    data.len()
                );
                return false;
            }
        }
        let alpha = alpha.unwrap_or_else(|| gpu_tnl::bc_alpha_class(format, levels[0]));
        self.install_sprite(id, (width, height), format.wgpu(), levels, alpha);
        true
    }

    /// The palettes uploaded, in the order they came.
    pub fn palette_ids(&self) -> Vec<PaletteId> {
        self.palettes.ids().to_vec()
    }

    /// Take (or replace) a surface palette's table (`TPAL`, issue #367). Its
    /// two arrays follow ([`upload_palette_layers`](Self::upload_palette_layers));
    /// its dirt is a sprite under the handle the table names.
    pub fn upload_palette(
        &mut self,
        id: PaletteId,
        blob: &[u8],
    ) -> Result<(), trino_core::palette::PaletteError> {
        self.ensure_white_sprite();
        let first = self.palettes.is_empty();
        (self.palettes).upload(&self.device, &self.queue, id, blob)?;
        self.tex3d.retain(|k, _| k.palette == 0);
        // Its maps are numbers: warm-ups build the surface family. The first
        // palette adds its twins, data maps noted before it or not; for what
        // was asked before it, those of what frames draw with
        // (`precompile_plan`).
        if first {
            self.data_maps = true;
            self.ask_for_a_new_fill(surface::Fill::Palette);
            self.finish_if_blocking();
        }
        Ok(())
    }

    /// One of a palette's arrays: its layers in the order its table lists
    /// them, each a mipmap chain of `format`'s blocks, or of RGBA8 (`None`).
    /// `false`, and nothing is kept, when the palette isn't there, the
    /// format isn't supported, or a layer isn't the size and length the
    /// table says.
    pub fn upload_palette_layers(
        &mut self,
        id: PaletteId,
        which: PaletteArray,
        format: Option<CompressedFormat>,
        layers: &[&[&[u8]]],
    ) -> bool {
        if format.is_some_and(|f| !self.supports_compressed(f)) {
            return false;
        }
        let Some(loaded) = self.palettes.loaded.get_mut(&id) else {
            return false;
        };
        let table = loaded.palette();
        if layers.len() != table.layers() {
            return false;
        }
        let size = table.size();
        let array = palette::array_texture(&self.device, &self.queue, size, format, layers);
        let Some(array) = array else {
            return false;
        };
        loaded.arrays[which as usize] = Some(array);
        self.tex3d.retain(|k, _| k.palette == 0);
        true
    }

    /// Whether the device makes a `width`×`height` texture (each side 1 to
    /// `max_texture_dimension_2d`); logs why not.
    /// Anything drawn on the screen this frame (a target must come first)?
    fn screen_drawn(&self) -> bool {
        !self.commands.is_empty()
            || !self.tri_verts.is_empty()
            || !self.pending_tris.is_empty()
            || !self.cpu_jobs.is_empty()
            || !self.pending_shadow.is_empty()
            || self.gpu.as_ref().is_some_and(|g| g.has_pending())
    }

    /// `target`'s texture, depth and globals at its size (made, or made
    /// again when the size changed), and its sprite entry.
    fn ensure_target(&mut self, target: &trino_core::RenderTarget) {
        let id = target.sprite.0;
        let size = (u32::from(target.width), u32::from(target.height));
        if self.targets.get(&id).is_some_and(|t| t.size == size) {
            return;
        }
        self.sprite_rev += 1;
        let (tex, view, depth_view, _) = create_targets(&self.device, size, self.view_formats);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-target-globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&buf, 0, &globals_bytes(size.0, size.1, false));
        let globals_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-target-globals-bg"),
            layout: &self.globals_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            }],
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-target-sprite-bg"),
            layout: &self.sprite_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let sets = (&self.layer_sets[..], &self.liquids[..], &self.surfaces[..]);
        self.tex3d.retain(|k, _| !binds_sprite(k, id, sets));
        self.sprites.insert(
            id,
            SpriteEntry {
                bind_group,
                bilinear: Default::default(),
                view: view.clone(),
                mip_view: None,
                size,
                bytes: u64::from(size.0) * u64::from(size.1) * 4,
                compressed: false,
                alpha: false,
                cutout: false,
                rev: self.sprite_rev,
            },
        );
        self.targets.insert(
            id,
            TargetTex {
                size,
                tex,
                view,
                depth_view,
                globals_bg,
                idle: 0,
            },
        );
    }

    /// The render targets `segments` show are in use.
    fn note_shown_targets(&mut self, segments: &[Segment]) {
        let sets = (&self.layer_sets[..], &self.liquids[..], &self.surfaces[..]);
        let gpu = self.gpu.as_ref();
        for (id, t) in self.targets.iter_mut().filter(|(_, t)| t.idle > 0) {
            let binds = |k: &TexKey| binds_sprite(k, *id, sets);
            let shown = segments.iter().any(|s| match s {
                Segment::Sprites { sprite, .. } | Segment::Triangles2d { sprite, .. } => {
                    sprite == id
                }
                Segment::Tris { texture, .. } => texture.as_ref().is_some_and(binds),
                Segment::Meshes { first, count, .. } => {
                    gpu.is_some_and(|g| g.textures(*first, *count).any(binds))
                }
                Segment::Space(_) => false,
            });
            if shown {
                t.idle = 0;
            }
        }
    }

    /// A frame ended: let go of what nobody used for a while: the water's
    /// copies of the depth ([`MemoryPolicy::idle_frames`]) and, when the host
    /// said so, the game's targets ([`MemoryPolicy::idle_targets`]).
    fn free_idle_targets(&mut self) {
        if let Some(limit) = self.memory.policy.idle_frames {
            self.water.age(&self.device, limit);
        }
        let Some(limit) = self.memory.policy.idle_targets else {
            return;
        };
        for t in self.targets.values_mut() {
            t.idle = t.idle.saturating_add(1);
        }
        let idle = |(id, t): (&u32, &TargetTex)| (t.idle > limit).then_some(*id);
        for id in self.targets.iter().filter_map(idle).collect::<Vec<_>>() {
            self.remove_sprite(SpriteId(id));
            self.targets.remove(&id);
        }
    }

    /// View of `target`'s picture, as [`offscreen_view`](Self::offscreen_view)
    /// is the screen's: `None` before it was drawn. Another size of the target
    /// is another texture.
    pub fn target_view(&self, target: &trino_core::RenderTarget) -> Option<&wgpu::TextureView> {
        self.targets.get(&target.sprite.0).map(|t| &t.view)
    }

    /// **Test hook:** `target`'s last picture (RGBA8, rows from the top),
    /// or `None` before it was drawn or where the GPU can't read back.
    pub fn read_target(&self, target: &trino_core::RenderTarget) -> Option<Vec<u8>> {
        let t = self.targets.get(&target.sprite.0)?;
        self.try_read_texture(&t.tex, t.size)
    }

    fn sprite_size_ok(&self, id: SpriteId, width: u32, height: u32) -> bool {
        let max = self.device.limits().max_texture_dimension_2d;
        let ok = (1..=max).contains(&width) && (1..=max).contains(&height);
        if !ok {
            eprintln!(
                "[trino] sprite {id:?}: {width}x{height} is no texture this GPU makes (1 to {max} a side); not uploaded"
            );
        }
        ok
    }

    /// The sprite textures and surface palette arrays held now: how many,
    /// their GPU bytes, how many are block-compressed (the PC's VRAM figure in `texture report` and
    /// the `TRINO_TEXTURES` line).
    pub fn sprite_memory(&self) -> SpriteMemory {
        let mut m = SpriteMemory::default();
        // A palette's two arrays are textures too.
        for l in self.palettes.loaded.values() {
            for (view, _) in l.arrays.iter().flatten() {
                let bytes = memory::view_bytes(view);
                m.textures += 1;
                m.bytes += bytes;
                if view.texture().format().is_compressed() {
                    m.compressed += 1;
                    m.compressed_bytes += bytes;
                }
            }
        }
        for e in self.sprites.values() {
            m.textures += 1;
            m.bytes += e.bytes;
            if e.compressed {
                m.compressed += 1;
                m.compressed_bytes += e.bytes;
            }
        }
        m
    }

    /// Create the texture, write its levels (`levels[0]` the texture, each
    /// next one a mip level half its size: pixels, or 4×4 blocks for a
    /// compressed format) and register its bind group under `id`.
    /// `alpha`: what its alpha does.
    fn install_sprite(
        &mut self,
        id: SpriteId,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
        levels: &[&[u8]],
        alpha: SpriteAlpha,
    ) {
        self.sprite_rev += 1;
        self.memory.grown = true;
        // (A game's own texture there gives way; its next write is refused.)
        self.runtime.forget(id.0);
        let compressed = format != OFFSCREEN_FORMAT;
        let level_count = levels.len().max(1) as u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-sprite"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut bytes = 0u64;
        for (l, data) in levels.iter().enumerate() {
            let (lw, lh) = trino_core::mip::level_size(width, height, l as u32);
            let (row_bytes, rows) = if compressed {
                let block = format.block_copy_size(None).unwrap_or(16);
                (lw / 4 * block, lh / 4)
            } else {
                (lw * 4, lh)
            };
            bytes += u64::from(row_bytes) * u64::from(rows);
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: l as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(rows),
                },
                wgpu::Extent3d {
                    width: lw,
                    height: lh,
                    depth_or_array_layers: 1,
                },
            );
        }
        // Level 0 alone for 2D draws and the console profiles; the whole
        // chain for bilinear 3D draws where the target has mipmaps.
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });
        let mip_view =
            (level_count > 1).then(|| texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-sprite-bg"),
            layout: &self.sprite_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let sets = (&self.layer_sets[..], &self.liquids[..], &self.surfaces[..]);
        self.tex3d.retain(|k, _| !binds_sprite(k, id.0, sets));
        self.sprites.insert(
            id.0,
            SpriteEntry {
                bind_group,
                bilinear: Default::default(),
                view,
                mip_view,
                size: (width, height),
                bytes,
                compressed,
                alpha: alpha != SpriteAlpha::Opaque,
                cutout: alpha == SpriteAlpha::Cutout,
                rev: self.sprite_rev,
            },
        );
    }

    /// Levels of a sprite's texture: 1, or its mipmap chain's length (0
    /// when not loaded).
    pub fn sprite_levels(&self, id: SpriteId) -> u32 {
        self.sprites.get(&id.0).map_or(0, |e| {
            if e.mip_view.is_some() {
                trino_core::mip::levels(e.size.0, e.size.1)
            } else {
                1
            }
        })
    }

    /// Sample mipmap chains (default on; `TRINO_MIPS=0` starts off): the
    /// A/B switch for evidence and measurements. Off, every draw samples
    /// level 0 as before mipmaps existed.
    pub fn set_mipmaps(&mut self, on: bool) {
        if self.mipmaps_on != on {
            self.mipmaps_on = on;
            self.resampled();
        }
    }

    /// Does a bilinear 3D draw sample a sprite's mipmap chain here: the
    /// target has them ([`Caps::mipmaps`]: the native profile) and
    /// [`PcRenderer::set_mipmaps`] left them on.
    pub fn samples_mipmaps(&self) -> bool {
        self.mipmaps_on && self.caps.mipmaps
    }

    /// Free a sprite's texture (its asset group unloaded, issue #56);
    /// returns the GPU bytes it held. Later draws of the handle draw nothing
    /// and count `FrameStats::not_loaded`.
    pub fn remove_sprite(&mut self, id: SpriteId) -> u64 {
        self.note_growth();
        self.runtime.forget(id.0);
        let sets = (&self.layer_sets[..], &self.liquids[..], &self.surfaces[..]);
        self.tex3d.retain(|k, _| !binds_sprite(k, id.0, sets));
        self.sprites.remove(&id.0).map_or(0, |e| e.bytes)
    }

    /// Free a mesh ([`PcRenderer::remove_sprite`]); returns its TMDL bytes.
    pub fn remove_mesh(&mut self, id: ModelId) -> usize {
        self.note_growth();
        if let Some(gpu) = &mut self.gpu {
            gpu.forget_mesh(id.0);
        }
        self.pose_cache.clear();
        self.joint_poses.forget(id.0);
        self.memory.kept.gone(id);
        self.meshes.remove(&id.0).map_or(0, |(b, _)| b.len())
    }

    /// Free a font's glyph table (its atlas is the sprite of the same
    /// handle); returns the table's bytes.
    pub fn remove_font(&mut self, id: FontId) -> usize {
        self.fonts.remove(&id.0).map_or(0, |f| f.table.len())
    }

    /// GPU bytes of a sprite's texture (0 when not loaded).
    pub fn sprite_bytes(&self, id: SpriteId) -> u64 {
        self.sprites.get(&id.0).map_or(0, |e| e.bytes)
    }

    /// TMDL bytes of a mesh (0 when not loaded).
    pub fn mesh_bytes(&self, id: ModelId) -> usize {
        self.meshes.get(&id.0).map_or(0, |(b, _)| b.len())
    }

    /// Glyph-table bytes of a font (0 when not loaded).
    pub fn font_bytes(&self, id: FontId) -> usize {
        self.fonts.get(&id.0).map_or(0, |f| f.table.len())
    }

    /// Window resized: reconfigure the surface (offscreen stays fixed).
    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(ss) = &mut self.surface
            && width > 0
            && height > 0
        {
            ss.config.width = width;
            ss.config.height = height;
            ss.surface.configure(&self.device, &ss.config);
        }
    }

    /// What a window of `output` physical pixels shows right now: the
    /// internal frame upscaled and centered exactly like the present pass
    /// (nearest, whole-number scale, black bars), composed on the CPU.
    /// Test/tooling path (screenshots of fullscreen/ultrawide layouts).
    pub fn present_preview(&self, output: (u32, u32)) -> Vec<u8> {
        let main = self.internal_size;
        let second = self.second.as_ref().map(|sc| sc.size);
        let src = self.read_offscreen();
        let src2 = second.map(|_| self.read_second_screen());
        let mut out = vec![0u8; (output.0 * output.1 * 4) as usize];
        for oy in 0..output.1 {
            for ox in 0..output.0 {
                let at = ((oy * output.0 + ox) * 4) as usize;
                out[at + 3] = 255;
                let hit = window_to_screen(main, second, output, ox as f32 + 0.5, oy as f32 + 0.5);
                if let Some((p, screen)) = hit {
                    let (w, buf) = match (screen, &src2, second) {
                        (1, Some(b), Some(s)) => (s.0, b),
                        _ => (main.0, &src),
                    };
                    let from = ((p.y as u32 * w + p.x as u32) * 4) as usize;
                    out[at..at + 4].copy_from_slice(&buf[from..from + 4]);
                }
            }
        }
        out
    }

    /// Read the second screen back (RGBA8), like
    /// [`read_offscreen`](Self::read_offscreen). Empty without one.
    pub fn read_second_screen(&self) -> Vec<u8> {
        match &self.second {
            Some(sc) => self.read_texture(&sc.tex, sc.size),
            None => Vec::new(),
        }
    }

    /// Block until the GPU has finished everything submitted (frame-time
    /// measurements include the GPU's work).
    pub fn wait_gpu(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// The adapter's name and backend (for performance reports).
    pub fn adapter_info(&self) -> String {
        self.adapter_name.clone()
    }

    /// The last finished frame's CPU time per rendering stage and the GPU
    /// work it handed over ([`PcFrameTimes`]).
    pub fn frame_times(&self) -> PcFrameTimes {
        self.last_times
    }

    /// The last finished frame's model draws that stay off the native
    /// profile's GPU T&L path, per reason ([`PcGpuReject::index`]); the
    /// draws it takes are `stats().tnl.pc_gpu_draws`. All zero on the
    /// console profiles, which never take it (issue #51).
    pub fn pc_gpu_rejects(&self) -> [u32; PcGpuReject::COUNT] {
        self.last_pc_gpu_off
    }

    /// Count every model's draws from now on: which path, why off the GPU
    /// path, the CPU path's T&L time (`TRINO_DRAW_REPORT`, the
    /// [`draw_report_lines`](Self::draw_report_lines)).
    pub fn set_draw_report(&mut self, on: bool) {
        self.draw_report.set_on(on);
    }

    /// The name the draw report gives `model` (the hosts pass the logical
    /// path at upload).
    pub fn name_model(&mut self, model: ModelId, name: &str) {
        self.draw_report.name(model.0, name);
    }

    /// `TRINO_DRAWS:` lines: a header, then the `top` costliest models per
    /// frame (CPU T&L time, CPU triangles, GPU triangles).
    pub fn draw_report_lines(&self, top: usize) -> Vec<String> {
        self.draw_report.lines(top)
    }

    /// Read the internal framebuffer back as tightly-packed RGBA8.
    /// Test/tooling path — synchronous, not for per-frame use.
    pub fn read_offscreen(&self) -> Vec<u8> {
        self.read_texture(&self.offscreen_tex, self.internal_size)
    }

    /// [`PcRenderer::read_offscreen`] where the backend can wait for the
    /// GPU: `None` in a browser on WebGPU, which maps buffers only once
    /// the page's script yields (read it with
    /// [`PcRenderer::start_read_offscreen`] there).
    pub fn try_read_offscreen(&self) -> Option<Vec<u8>> {
        self.try_read_texture(&self.offscreen_tex, self.internal_size)
    }

    /// Start reading the internal framebuffer back without waiting: poll
    /// the returned [`PendingRead`] once per frame (a browser maps the
    /// buffer between frames). The Web's golden frame takes this path.
    pub fn start_read_offscreen(&self) -> PendingRead {
        let (buffer, padded) = self.copy_to_readback(&self.offscreen_tex, self.internal_size);
        let done = std::sync::Arc::new(std::sync::Mutex::new(None));
        let flag = done.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            *flag.lock().unwrap() = Some(r.map_err(|e| e.to_string()));
        });
        PendingRead {
            buffer,
            padded,
            size: self.internal_size,
            done,
        }
    }

    /// Poll a [`PendingRead`]: the pixels once the GPU has them.
    pub fn poll_read(&self, read: &PendingRead) -> Option<Vec<u8>> {
        let _ = self.device.poll(wgpu::PollType::Poll);
        let state = read.done.lock().unwrap().clone();
        match state {
            Some(Ok(())) => Some(unpad_rows(
                &read.buffer.slice(..).get_mapped_range(),
                read.size,
                read.padded,
            )),
            Some(Err(e)) => panic!("failed to map readback buffer: {e}"),
            None => None,
        }
    }

    fn read_texture(&self, tex: &wgpu::Texture, size: (u32, u32)) -> Vec<u8> {
        self.try_read_texture(tex, size)
            .expect("map_async callback never ran (a browser's WebGPU can't wait)")
    }

    /// Copy `tex` into a mappable buffer: the buffer and its padded row
    /// pitch.
    fn copy_to_readback(&self, tex: &wgpu::Texture, size: (u32, u32)) -> (wgpu::Buffer, u32) {
        let (w, h) = size;
        let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        (buffer, padded)
    }

    /// Read `tex` back, waiting for the GPU; `None` where the backend
    /// can't wait (a browser's WebGPU).
    fn try_read_texture(&self, tex: &wgpu::Texture, size: (u32, u32)) -> Option<Vec<u8>> {
        // Give up before allocating. A dropped buffer isn't freed in a
        // browser until the page's GC runs, and a probe per pixel leaked
        // enough mapped read-backs that Chromium on SwiftShader destroyed
        // the device.
        if !self.can_wait() {
            return None;
        }
        let (buffer, padded) = self.copy_to_readback(tex, size);
        self.read_buffer(&buffer, |data| unpad_rows(data, size, padded))
    }

    /// `read` a buffer that what was submitted fills, waiting for the GPU;
    /// `None` where that can't be done.
    fn read_buffer<R>(&self, buffer: &wgpu::Buffer, read: impl FnOnce(&[u8]) -> R) -> Option<R> {
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        // On WebGL2 the poll runs the callback; on WebGPU it fires only
        // after the script yields, so don't block (a browser can't).
        let mapped = if cfg!(target_arch = "wasm32") {
            rx.try_recv().ok()?
        } else {
            rx.recv().expect("map_async callback dropped")
        };
        mapped.expect("failed to map readback buffer");
        let data = slice.get_mapped_range();
        Some(read(&data))
    }

    /// Whether the caller can wait for the GPU: a browser's WebGPU maps a
    /// buffer only after the script yields.
    fn can_wait(&self) -> bool {
        !cfg!(target_arch = "wasm32") || self.webgl2
    }

    pub fn internal_size(&self) -> (u32, u32) {
        self.internal_size
    }

    /// Window pixel (physical, as winit reports the cursor) → game pixel,
    /// through the same letterboxed integer upscale the window shows.
    /// `None` outside the picture or without a window surface.
    pub fn window_to_game(&self, x: f64, y: f64) -> Option<trino_core::Vec2> {
        self.window_to_pointer(x, y)
            .and_then(|(p, screen)| (screen == 0).then_some(p))
    }

    /// Window pixel → (position, screen): with the 3DS profile the window
    /// shows both screens stacked, and the second screen is 1.
    pub fn window_to_pointer(&self, x: f64, y: f64) -> Option<(trino_core::Vec2, u8)> {
        let ss = self.surface.as_ref()?;
        window_to_screen(
            self.internal_size,
            self.second.as_ref().map(|sc| sc.size),
            (ss.config.width, ss.config.height),
            x as f32,
            y as f32,
        )
    }

    /// Window pixel → where a finger is (issue #199): the pointer's mapping
    /// ([`window_to_pointer`](Self::window_to_pointer)) without its bounds,
    /// so a finger in the bars, or dragged off the picture, keeps a position
    /// (outside the picture's size) with `inside` false. `screen` is the one
    /// the finger landed on (`None`: a landing, which picks it). `None`
    /// without a window surface.
    pub fn window_to_touch(
        &self,
        x: f64,
        y: f64,
        screen: Option<u8>,
    ) -> Option<trino_core::TouchPoint> {
        let ss = self.surface.as_ref()?;
        Some(window_to_touch(
            self.internal_size,
            self.second.as_ref().map(|sc| sc.size),
            (ss.config.width, ss.config.height),
            (x as f32, y as f32),
            screen,
        ))
    }

    /// Depth-sort the pending model batch and enqueue it as triangle
    /// commands (painter's order across every mesh of the batch). Batches
    /// with textured draws are then grouped by texture (stable: depth order
    /// holds within each texture) — one texture bind per group, the same
    /// grouping the N64 needs to load TMEM once per texture.
    ///
    /// The native profile's batch also holds its CPU draws as jobs (run
    /// here, [`cpu_tnl`]) and its GPU T&L draws. The opaque ones become
    /// instanced draw calls ahead of the CPU triangles: depth-tested and
    /// written, they need no painter order. The translucent and additive ones
    /// (each copy its own item) are merged back to front with the CPU path's blended
    /// triangles, and the water surfaces go last, after the CPU path's
    /// (ADR 0016 §13).
    fn flush_model_batch(&mut self) {
        let gpu = self.gpu.as_ref().is_some_and(|g| g.has_pending());
        if self.pending_tris.is_empty()
            && self.cpu_jobs.is_empty()
            && self.pending_shadow.is_empty()
            && !gpu
        {
            return;
        }
        trino_core::zone!("batch");
        self.settle_both();
        self.run_cpu_jobs();
        let t0 = Instant::now();
        if self.gpu.as_ref().is_some_and(|g| g.has_opaque()) {
            self.blend_space(false);
        }
        if let Some(g) = self.gpu.as_mut().filter(|g| g.has_opaque()) {
            g.bands = self.opaque_bands;
            let r = g.flush_opaque();
            self.commands.push(Cmd::Meshes {
                first: r.start,
                count: r.end - r.start,
                water: false,
            });
        }
        let sorted = self.gpu.as_ref().is_some_and(|g| g.has_sorted());
        if !self.pending_tris.is_empty() || !self.pending_shadow.is_empty() || sorted {
            self.flush_model_batch_now();
        }
        if let Some(g) = self.gpu.as_mut() {
            g.end_batch();
        }
        self.times.batch_us += micros(t0);
    }

    /// The next recorded command blends in linear light, or not.
    fn blend_space(&mut self, linear: bool) {
        if linear != self.cmd_linear {
            self.cmd_linear = linear;
            self.commands.push(Cmd::Space(linear));
        }
    }

    /// The space a 2D draw blends in: the text's or the 2D layer's.
    fn blend_2d(&mut self) {
        let b = self.linear_blend;
        self.blend_space(if self.in_text { b.text } else { b.ui });
    }

    /// Whether these triangles blend in linear light while the 3D does:
    /// everything translucent. A cutout keeps the soft half of its edge, so
    /// a billboard blends whatever its tint.
    fn tris_blend(&self, texture: Option<TexKey>, kind: TriKind) -> bool {
        self.linear_blend.scene
            && match kind {
                TriKind::PlainBlend
                | TriKind::LitBlend
                | TriKind::PlainAdd
                | TriKind::LitAdd
                | TriKind::PlainMultiply
                | TriKind::LitMultiply
                | TriKind::LinearBlend(_)
                | TriKind::LinearAdd(_)
                | TriKind::LinearMultiply(_)
                | TriKind::ToonBlend
                | TriKind::ToonAdd
                | TriKind::ToonMultiply
                | TriKind::ToonLinearBlend(_)
                | TriKind::ToonLinearAdd(_)
                | TriKind::ToonLinearMultiply(_)
                | TriKind::Water => true,
                TriKind::Plain => texture.is_some_and(|t| t.wrap == TexWrap::Cutout),
                TriKind::Lit
                | TriKind::PlainCut
                | TriKind::LitCut
                | TriKind::Linear(_)
                | TriKind::LinearCut(_)
                | TriKind::Toon
                | TriKind::ToonCut
                | TriKind::ToonLinear(_)
                | TriKind::ToonLinearCut(_)
                | TriKind::Shadow
                | TriKind::ShadowMark
                | TriKind::ShadowApply => false,
            }
    }

    /// The GPU path's draws `ids` (sorted) as draw calls, in order
    /// (`water`: water surfaces).
    fn push_gpu_runs(&mut self, ids: &[u32], water: bool) {
        if ids.is_empty() {
            return;
        }
        self.blend_space(self.linear_blend.scene);
        if let Some(g) = self.gpu.as_mut() {
            let r = g.emit(ids);
            self.commands.push(Cmd::Meshes {
                first: r.start,
                count: r.end - r.start,
                water,
            });
        }
    }

    /// The batch is whole: each draw recorded on both paths keeps one of
    /// them, the GPU's where the picture is the CPU path's
    /// ([`see_through`]).
    fn settle_both(&mut self) {
        let both = std::mem::take(&mut self.both);
        if both.is_empty() {
            return;
        }
        let Some(gpu) = &mut self.gpu else { return };
        // (One camera a batch: any of its contexts has it.)
        let ctx = self.job_ctxs[self.cpu_jobs[both[0].job].ctx as usize];
        let screen = ctx.screen();
        let mut others: Vec<see_through::Other> = gpu
            .sorted_reach(&ctx)
            .filter(|(i, _)| both.binary_search_by_key(i, |b| b.draw).is_err())
            .map(|(_, r)| r)
            .collect();
        for (i, job) in self.cpu_jobs.iter().enumerate() {
            if both.binary_search_by_key(&i, |b| b.job).is_ok() {
                continue;
            }
            let order = gpu_tnl::order_rank(&job.params);
            let adds = job.params.blend == trino_core::Blend::Add;
            let mut push = |reach| others.push(see_through::Other { reach, adds });
            match &job.kind {
                cpu_tnl::JobKind::Water { .. } => {}
                cpu_tnl::JobKind::Ready(tris) => {
                    let size = (screen.x, screen.y);
                    push(see_through::Reach::of_tris(order, tris, size));
                }
                _ => {
                    let Some((data, layout)) = self.meshes.get(&job.model) else {
                        continue;
                    };
                    let mesh = Mesh::from_layout(data, layout);
                    let clear = |t: TexKey| self.sprites.get(&t.id).is_some_and(|e| e.alpha);
                    let whole = gpu_tnl::MeshPass::of(&mesh, &job.params)
                        == gpu_tnl::MeshPass::Opaque
                        && (job.cutoff.is_some() || !job.texture.is_some_and(clear));
                    if !whole {
                        // (A pose, or a swell, takes it out of its sphere.)
                        let still =
                            mesh.joint_count() == 0 && job.swell.is_none() && job.sway.is_none();
                        let (c, r) = gpu_tnl::placed_sphere(&mesh, &job.matrix);
                        let c = ctx.view_point(c);
                        let r = if still { r } else { f32::INFINITY };
                        push(see_through::Reach::of_sphere(&ctx, order, c, r));
                    }
                }
            }
        }
        let mut gone = vec![false; self.cpu_jobs.len()];
        for (b, on_gpu) in both.iter().zip(see_through::settle(&both, &others)) {
            gpu.settle(b.draw, on_gpu.then_some(b.reach.far));
            gone[b.job] = on_gpu;
            if on_gpu {
                self.frame_stats.tnl.pc_gpu_draws += 1;
                self.frame_stats.tnl.pc_gpu_tris += b.tris;
                self.draw_report.gpu(b.model, 1, b.tris);
            } else {
                let why = PcGpuReject::TextureAlpha;
                self.pc_gpu_off[why.index()] += 1;
                self.draw_report.cpu(b.model, 1, 1, b.tris, why);
            }
        }
        let mut gone = gone.into_iter();
        self.cpu_jobs.retain(|_| !gone.next().unwrap_or(false));
    }

    /// The shape of a dynamic mesh whose texture blends, when it is small
    /// enough to look at every frame.
    fn dynamic_shape(
        &self,
        mesh: &DynamicMesh<'_>,
        params: &ModelParams,
    ) -> Option<std::sync::Arc<see_through::Shape>> {
        let own = mesh.texture.filter(|_| mesh.uvs);
        let entry = self.sprites.get(&params.texture.or(own)?.0)?;
        let tris = mesh.indices.as_chunks::<3>().0;
        if !entry.alpha || tris.len() > see_through::FEW || !self.gpu_tnl_active() {
            return None;
        }
        let at = |i: u16| mesh.vertices[i as usize].position;
        see_through::Shape::of(tris.iter().map(|t| t.map(at))).map(Into::into)
    }

    /// Tessellate the batch's CPU jobs (over the workers when there is
    /// enough work) and append their triangles in submission order, as the
    /// draws would have one by one.
    fn run_cpu_jobs(&mut self) {
        if self.cpu_jobs.is_empty() {
            return;
        }
        trino_core::zone!("cpu tnl");
        let t0 = Instant::now();
        let jobs = std::mem::take(&mut self.cpu_jobs);
        let chunks = cpu_tnl::run(
            &self.caps,
            &self.meshes,
            &self.job_ctxs,
            joints::Poses {
                layered: &self.poses,
                cache: self.pose_cache.entries(),
                joints: &self.joint_poses,
            },
            &jobs,
            &mut self.workers,
            self.tnl_threads,
        );
        let mut next = jobs.iter();
        for chunk in &chunks {
            let mut at = 0;
            for (k, &(n, stats)) in chunk.per_job.iter().enumerate() {
                let Some(job) = next.next() else { break };
                if !matches!(job.kind, cpu_tnl::JobKind::Ready(_)) {
                    let ns = chunk.ns.get(k).copied().unwrap_or(0);
                    self.draw_report.cpu_time(job.model, ns);
                }
                let n = n as usize;
                let before = self.pending_tris.len();
                self.pending_tris.extend_from_slice(&chunk.tris[at..at + n]);
                if matches!(
                    job.kind,
                    cpu_tnl::JobKind::Lit { .. } | cpu_tnl::JobKind::Water { .. }
                ) {
                    self.pending_surf.resize(before, None);
                    self.pending_surf.extend_from_slice(&chunk.surf[at..at + n]);
                }
                self.tag_pending(before, n, job.texture);
                self.tag_mix(before, n, &job.params, job.cutoff);
                let view = chunk.view.get(at..at + n).unwrap_or(&[]);
                self.view.add(before, view, &self.pending_tris);
                if n > 0
                    && let Some(glow) = chunk.glow.get(at..at + n)
                    && cpu_tnl::glows(&job.params)
                {
                    self.pending_glow.resize(before, [[0.0; 3]; 3]);
                    self.pending_glow.extend_from_slice(glow);
                }
                if job.painted || job.kind.toon() || job.palette.is_some() {
                    self.pending_paint.resize(before, cpu_tnl::NO_PAINT);
                    let paint = chunk.paint.get(at..at + n);
                    debug_assert!(paint.is_some(), "the weights are the stream's");
                    self.pending_paint.extend_from_slice(paint.unwrap_or(&[]));
                }
                self.frame_stats.tnl.add(&stats);
                at += n;
            }
        }
        self.cpu_jobs = jobs;
        self.cpu_jobs.clear();
        self.job_ctxs.clear();
        self.times.tnl_us += micros(t0);
    }

    /// [`Self::flush_model_batch`]'s work: sort the pending triangles and
    /// expand them into GPU vertices.
    /// Untextured 2D triangles flash like `fill_rect` does: a call that
    /// shows on a quarter of the screen or more reports its brightness to the
    /// flash monitor (each triangle's corners averaged; overlaps count twice).
    fn watch_flat_triangles(&mut self, vertices: &[Vertex2d]) {
        let (w, h) = (self.internal_size.0 as f32, self.internal_size.1 as f32);
        let screen = trino_core::Rect::new(0.0, 0.0, w, h);
        let seen = self.scissor.map_or(screen, |s| screen.intersection(&s));
        let (mut level, mut coverage) = (0.0, 0.0);
        for t in vertices.as_chunks::<3>().0 {
            let area = tri2d::area_within([t[0].pos, t[1].pos, t[2].pos], seen);
            let share = area / (w * h).max(1.0);
            if share > 0.0 {
                let mean = |c: fn(Color) -> u8| {
                    (t.iter().map(|v| c(v.color) as u32).sum::<u32>() / 3) as u8
                };
                let color = Color::rgba(mean(|c| c.r), mean(|c| c.g), mean(|c| c.b), mean(|c| c.a));
                level += trino_core::FlashMonitor::level_of(color, share);
                coverage += share;
            }
        }
        if coverage >= 0.25 {
            self.flash_level = self.flash_level.max(level.min(1.0));
        }
    }

    fn flush_model_batch_now(&mut self) {
        // The GPU path's translucent and additive copies, and its water.
        let (gpu_blend, gpu_water) = match &self.gpu {
            Some(g) => (g.sorted(false), g.sorted(true)),
            None => (Vec::new(), Vec::new()),
        };
        // Painter order as keys (texture group, depth, submission index) —
        // the same order the console backends draw in.
        let keys = batch_keys(
            &self.pending_tris,
            &self.pending_tex,
            &self.pending_surf,
            &self.pending_mix,
            |id| self.sprites.get(&id).is_some_and(|e| e.alpha),
            |slot| is_under(&self.surfaces, slot),
        );
        let order: Vec<BatchTri> = keys
            .iter()
            .map(|&(k, key)| {
                let i = trino_core::render3d::painter_index(key);
                let mix = self.pending_mix.get(i).unwrap_or(&Mix::PLAIN);
                let mode = mix.mode(k >> 62 == 1);
                (
                    self.pending_tex.get(i).copied().flatten(),
                    self.pending_tris[i],
                    self.pending_surf.get(i).copied().flatten(),
                    mode,
                    i as u32,
                )
            })
            .collect();
        // The opaque triangles, the batch's shadows over them, then the
        // blended triangles and the water (keys put them last, in that
        // order).
        let blend_at = keys
            .iter()
            .position(|&(k, _)| k >> 62 != 0)
            .unwrap_or(keys.len());
        let water_at = keys
            .iter()
            .position(|&(k, _)| k >> 63 != 0)
            .unwrap_or(keys.len());
        self.push_tri_runs(&order[..blend_at]);
        self.push_shadow_runs();
        // The blended and additive triangles and the GPU path's translucent
        // and additive copies, back to front: one stream, cut wherever the other is farther.
        for run in merge_back_to_front(&keys[blend_at..water_at], &gpu_blend) {
            match run {
                BlendRun::Cpu(r) => {
                    self.push_tri_runs(&order[blend_at + r.start..blend_at + r.end])
                }
                BlendRun::Gpu(r) => {
                    let ids: Vec<u32> = gpu_blend[r].iter().map(|&(_, _, i)| i).collect();
                    self.push_gpu_runs(&ids, false);
                }
            }
        }
        // The water: the CPU path's, then the GPU path's, far to near.
        self.push_tri_runs(&order[water_at..]);
        let ids: Vec<u32> = gpu_water.iter().map(|&(_, _, i)| i).collect();
        self.push_gpu_runs(&ids, true);
        self.pending_tris.clear();
        self.pending_tex.clear();
        self.pending_mix.clear();
        self.pending_glow.clear();
        self.pending_paint.clear();
        self.pending_surf.clear();
        self.view.end_batch();
    }

    /// Append `order`'s triangles as GPU vertices and commands, a command
    /// per run of one texture and pipeline.
    fn push_tri_runs(&mut self, order: &[BatchTri]) {
        let rgba = |c: Color| {
            [
                c.r as f32 / 255.0,
                c.g as f32 / 255.0,
                c.b as f32 / 255.0,
                c.a as f32 / 255.0,
            ]
        };
        let kind = |s: &Option<SurfTri>, mode: Mode| match (s, mode) {
            (Some(s), _) if s.water => TriKind::Water,
            (None, Mode::Opaque) => TriKind::Plain,
            (None, Mode::Cut) => TriKind::PlainCut,
            (None, Mode::Blend) => TriKind::PlainBlend,
            (None, Mode::Add) => TriKind::PlainAdd,
            (None, Mode::Multiply) => TriKind::PlainMultiply,
            (Some(s), mode) if s.toon.is_some() => match (s.linear, mode) {
                (Some(l), Mode::Opaque) => TriKind::ToonLinear(l.block),
                (Some(l), Mode::Cut) => TriKind::ToonLinearCut(l.block),
                (Some(l), Mode::Blend) => TriKind::ToonLinearBlend(l.block),
                (Some(l), Mode::Add) => TriKind::ToonLinearAdd(l.block),
                (Some(l), Mode::Multiply) => TriKind::ToonLinearMultiply(l.block),
                (None, Mode::Opaque) => TriKind::Toon,
                (None, Mode::Cut) => TriKind::ToonCut,
                (None, Mode::Blend) => TriKind::ToonBlend,
                (None, Mode::Add) => TriKind::ToonAdd,
                (None, Mode::Multiply) => TriKind::ToonMultiply,
            },
            (Some(s), mode) => match (s.linear, mode) {
                (Some(l), Mode::Opaque) => TriKind::Linear(l.block),
                (Some(l), Mode::Cut) => TriKind::LinearCut(l.block),
                (Some(l), Mode::Blend) => TriKind::LinearBlend(l.block),
                (Some(l), Mode::Add) => TriKind::LinearAdd(l.block),
                (Some(l), Mode::Multiply) => TriKind::LinearMultiply(l.block),
                (None, Mode::Opaque) => TriKind::Lit,
                (None, Mode::Cut) => TriKind::LitCut,
                (None, Mode::Blend) => TriKind::LitBlend,
                (None, Mode::Add) => TriKind::LitAdd,
                (None, Mode::Multiply) => TriKind::LitMultiply,
            },
        };
        self.view.level(&self.tri_verts);
        let mut run_start = self.tri_verts.len() as u32;
        let mut run = order.first().map(|(t, _, s, b, _)| (*t, kind(s, *b)));
        for (tex, tri, surf, blend, index) in order {
            let glow = self.pending_glow.get(*index as usize).copied();
            let paint = self
                .pending_paint
                .get(*index as usize)
                .copied()
                .unwrap_or(cpu_tnl::NO_PAINT);
            // (None of a draw that isn't cut.)
            let cut = (self.pending_mix.get(*index as usize))
                .and_then(|m| m.cut)
                .unwrap_or(Cut::at(0));
            let lit = surf.is_some();
            // A decal over a marched surface (`Parallax::UNDER`): its
            // corners' weights are the coordinate under it, over the whole
            // repeats of the triangle's least.
            let under = (surf.as_ref())
                .filter(|s| !s.palette)
                .zip(*tex)
                .filter(|(_, t)| is_under(&self.surfaces, t.layers))
                .map(|(s, _)| under_base(s.v.map(|v| v.under)));
            let k = kind(surf, *blend);
            if Some((*tex, k)) != run {
                let first = run_start;
                let count = self.tri_verts.len() as u32 - first;
                if let Some((texture, kind)) = run {
                    self.blend_space(self.tris_blend(texture, kind));
                    self.commands.push(Cmd::Tris {
                        first,
                        count,
                        texture,
                        kind,
                    });
                }
                run_start = self.tri_verts.len() as u32;
                run = Some((*tex, k));
            }
            // The texture's mode bits, the detail layer's scale.
            let look = tex.map_or([0; 2], |t| {
                let detail = t.detail.filter(|d| self.sprites.contains_key(&d.sprite.0));
                [
                    (t.filter == TexFilter::Point) as u16
                        | ((t.wrap == TexWrap::Clamp) as u16) << 1,
                    detail.map_or(0, |d| d.scale() as u16),
                ]
            });
            self.view.push(tri, *index as usize, (*tex, look), k, cut);
            for i in 0..3 {
                let p = tri.pts[i];
                let mut v = TriVertex {
                    pos: [p.x, p.y],
                    color: rgba(tri.colors[i]),
                    depth: tri.z[i],
                    w: if tex.is_some() || lit { tri.w[i] } else { 1.0 },
                    uv: [tri.uv[i].x, tri.uv[i].y],
                    world: [0.0; 3],
                    normal: [0.0; 3],
                    base: [0.0; 4],
                    gloss: 0.0,
                    set: 0.0,
                    tex: match tex {
                        Some(_) => [look[0] | cut.in_mode(), look[1]],
                        None => [cut.in_mode(), 0],
                    },
                    weights: paint[i],
                };
                if let Some(g) = glow {
                    for (c, g) in v.color.iter_mut().zip(g[i]) {
                        *c += g;
                    }
                }
                if let Some(s) = surf {
                    let sv = &s.v[i];
                    v.world = [sv.pos.x, sv.pos.y, sv.pos.z];
                    v.normal = [sv.normal.x, sv.normal.y, sv.normal.z];
                    v.base = rgba(sv.base);
                    // The weights' alpha, which no layer of a surface that
                    // marches reads: what of a parallax the strip of
                    // `relief_edges` leaves the march. (A painted liquid's is
                    // its border, a ground's fourth weight and a palette's
                    // occlusion are there too: none of the three takes it.)
                    let marched = !s.palette
                        && tex.is_some_and(|t| {
                            relief_of(&self.surfaces, &self.layer_sets, t.layers)
                                != surface::Relief::Flat
                        });
                    if let Some(base) = under {
                        v.weights = under_weights(sv.under, base);
                    } else if marched && sv.march < 255.0 {
                        v.weights[3] = (sv.march + 0.5) as u8;
                    }
                    v.gloss = s.gloss;
                    // The set (5 bits), the light mask and the metal, packed: exact in f32
                    // (a water set for water triangles).
                    v.set = (s.set | s.mask << 5 | (s.metal as u32) << 13) as f32;
                    if let (Some([r, g, b]), None) = (s.toon, &s.linear) {
                        // (Lit in the shader: what the color carries is the
                        // emissive.)
                        v.color = [r, g, b, v.color[3]];
                    }
                    if let Some(l) = &s.linear {
                        // The fields the per-vertex light would fill carry
                        // the surface (linear_tri.wgsl).
                        let t = rgba(l.tint);
                        v.color = [t[0], t[1], t[2], v.color[3]];
                        // The detail layer's scale (≤ 16) keeps its byte.
                        v.tex = [
                            u16::from_le_bytes([l.emissive.r, l.emissive.g]),
                            v.tex[1] & 255 | (l.emissive.b as u16) << 8,
                        ];
                        v.base[3] = l.strength;
                        v.gloss += match s.palette {
                            // Over the flat number (`pal_share`).
                            true => (cut.share_bits() << 17) as f32,
                            false => 2.0 * cut.bits() as f32,
                        };
                        // `LinOut::glow`'s fourth number: 22 bits, exact in
                        // f32.
                        let metal = (s.metal as u32) << 14;
                        v.set = (s.set | s.mask << 5 | (l.receives as u32) << 13 | metal) as f32;
                    }
                }
                self.tri_verts.push(v);
            }
        }
        if let Some((texture, kind)) = run {
            let count = self.tri_verts.len() as u32 - run_start;
            self.blend_space(self.tris_blend(texture, kind));
            self.commands.push(Cmd::Tris {
                first: run_start,
                count,
                texture,
                kind,
            });
        }
    }

    /// The batch's shadow triangles (ADR 0025): blobs, then planar ones,
    /// each far to near; a run drawn once per pixel goes in twice (mark,
    /// apply).
    fn push_shadow_runs(&mut self) {
        if self.pending_shadow.is_empty() {
            return;
        }
        let mut shadow = std::mem::take(&mut self.pending_shadow);
        shadow.sort_by_key(|(t, run)| (*run, !t.depth.to_bits()));
        let blob = TexKey::billboard(shadow::BLOB_SPRITE.0, TexFilter::Bilinear);
        let mut at = 0;
        while at < shadow.len() {
            let run = shadow[at].1;
            let end = at + shadow[at..].iter().take_while(|(_, r)| *r == run).count();
            let first = self.tri_verts.len() as u32;
            for (tri, _) in &shadow[at..end] {
                for i in 0..3 {
                    let p = tri.pts[i];
                    let c = tri.colors[i];
                    let textured = run == shadow::ShadowRun::Blob;
                    self.tri_verts.push(TriVertex {
                        pos: [p.x, p.y],
                        color: [
                            c.r as f32 / 255.0,
                            c.g as f32 / 255.0,
                            c.b as f32 / 255.0,
                            c.a as f32 / 255.0,
                        ],
                        depth: tri.z[i],
                        w: if textured { tri.w[i] } else { 1.0 },
                        uv: [tri.uv[i].x, tri.uv[i].y],
                        world: [0.0; 3],
                        normal: [0.0; 3],
                        base: [0.0; 4],
                        gloss: 0.0,
                        set: 0.0,
                        tex: [0; 2],
                        weights: [255; 4],
                    });
                }
            }
            let count = self.tri_verts.len() as u32 - first;
            let texture = (run == shadow::ShadowRun::Blob).then_some(blob);
            let kinds: &[TriKind] = match run {
                shadow::ShadowRun::PlanarOnce => &[TriKind::ShadowMark, TriKind::ShadowApply],
                _ => &[TriKind::Shadow],
            };
            // The engine's shadows keep their curve.
            self.blend_space(false);
            for &kind in kinds {
                self.commands.push(Cmd::Tris {
                    first,
                    count,
                    texture,
                    kind,
                });
            }
            at = end;
        }
        shadow.clear();
        self.pending_shadow = shadow;
    }

    /// The sway of a draw (`set_wind`, `set_sway`) where it may move: a mesh
    /// without a skeleton, not a water or a liquid, not flat-shaded (its face
    /// normals are the rest pose's) and without a toon outline (the hull
    /// stands).
    fn sway_of(&self, mesh: &Mesh, params: &ModelParams) -> Option<sway::Sway> {
        let frame = self.wind?;
        let still = self.sway == 0
            || mesh.joint_count() != 0
            || params.water.is_some()
            || params.layers.liquid().is_some()
            || params.shading == trino_core::Shading::Flat
            || toon_of(&self.toons, params.layers.0).is_some_and(|t| t.outline.is_some());
        (!still).then_some(sway::Sway {
            frame,
            steps: self.sway,
        })
    }

    /// The wind the GPU T&L's next draws read (zero without one: no draw
    /// names a sway then).
    fn wind_rows(&self) -> [[f32; 4]; 3] {
        self.wind.map_or([[0.0; 4]; 3], |f| f.rows())
    }

    /// The shadow `params.shadow` casts for a draw of `model` at `matrix`
    /// (ADR 0025): a blob or a planar shadow into the batch's shadow
    /// bucket. Every profile draws them like its console.
    fn cast_shadow(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) {
        use trino_core::shadow::{self as sh, ShadowPlan};
        let mut lamp_cuts = None;
        if !self.lamp_marks.is_empty()
            && self.target.is_none()
            && matches!(
                params.shadow,
                trino_core::ShadowCast::Mesh | trino_core::ShadowCast::Auto { .. }
            )
            && self.memory.kept.read(model.0)
            && let Some((tmdl, layout)) = self.meshes.get(&model.0)
        {
            let mesh = Mesh::from_layout(tmdl, layout);
            let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
            let sway = self.sway_of(&mesh, params);
            let mesh = sway.map_or(mesh, |s| s.bounds(mesh, matrix));
            let sphere = caster_sphere(&mesh, matrix, self.caps.any_scale);
            let cuts = self.caster_cuts(model, params);
            lamp_cuts = Some(cuts.clone());
            self.lamp_casters.push(MapCaster {
                sway,
                model: model.0,
                matrix: *matrix,
                anim: params.anim,
                sphere,
                own: None,
                cuts,
                both: params.double_sided,
                sink: 0.0,
            });
        }
        // A target draws no shadows: its casters would join the screen's.
        if self.shadows.tier() == ShadowTier::None || self.target.is_some() {
            return;
        }
        let plan = self.shadows.plan(params.shadow);
        if plan == ShadowPlan::None {
            return;
        }
        // (A blob is made from the sphere alone.)
        if matches!(plan, ShadowPlan::Planar | ShadowPlan::Map) && !self.memory.kept.read(model.0) {
            return;
        }
        let screen = self.current_screen_size();
        let eye = self.eye_view();
        let ctx = tnl_context(
            &mut self.tnl_ctx,
            &self.camera,
            &self.light,
            screen,
            &[],
            eye,
        );
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return;
        };
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        let sway = self.sway_of(&mesh, params);
        let mesh = sway.map_or(mesh, |s| s.bounds(mesh, matrix));
        let sphere = caster_sphere(&mesh, matrix, self.caps.any_scale);
        // A mirrored caster flattens from the faces it shows (the console
        // profiles draw it as their console does).
        let rewound = (plan == ShadowPlan::Planar
            && self.caps.any_scale
            && affine::Shape::of(&mesh, matrix, params.anim).mirrored)
            .then(|| affine::rewound(&mesh));
        let mesh = rewound
            .as_ref()
            .and_then(|i| mesh.with_indices(i))
            .unwrap_or(mesh);
        match plan {
            ShadowPlan::None => {}
            // (Two levels would darken the floor twice: the one that comes
            // has the blob.)
            ShadowPlan::Blob { .. } if self.fading.share().is_some_and(|s| !s.comes()) => {}
            ShadowPlan::Blob { radius } => {
                let Some(b) = self.shadows.blob(&ctx, sphere.0, sphere.1, radius) else {
                    return;
                };
                let mut out = [EMPTY_TRI; 7];
                let n = sh::blob_tris(&ctx, &self.caps, &b, &mut out);
                if n > 0 {
                    self.shadows.stats.blobs += 1;
                    self.shadows.stats.tris += n as u32;
                    self.pending_shadow
                        .extend(out[..n].iter().map(|t| (*t, shadow::ShadowRun::Blob)));
                    if self.profile == SimProfile::N64 {
                        self.n64.shadow_blobs += 1;
                    }
                }
            }
            ShadowPlan::Planar => {
                let Some(d) = self.shadows.planar(&ctx, sphere.0, matrix, params) else {
                    return;
                };
                // The 3DS draws them once per pixel (its stencil); the N64
                // blends every triangle.
                let run = if self.profile == SimProfile::N64 {
                    shadow::ShadowRun::Planar
                } else {
                    shadow::ShadowRun::PlanarOnce
                };
                let before = self.pending_shadow.len();
                let pending = &mut self.pending_shadow;
                let tnl = sh::planar_tris(
                    &self.shadows,
                    &ctx,
                    &mut self.tnl_scratch,
                    &self.caps,
                    &mesh,
                    sphere,
                    &d,
                    &mut |t| pending.push((t, run)),
                );
                self.frame_stats.tnl.add(&tnl);
                let added = self.pending_shadow.len() - before;
                if added > 0 {
                    self.shadows.stats.planar += 1;
                    self.shadows.stats.tris += added as u32;
                }
                if self.profile == SimProfile::N64 {
                    self.n64.cpu_draws += 1;
                    self.n64.cpu.add(&tnl);
                }
            }
            ShadowPlan::Map => {
                self.shadows.stats.mapped += 1;
                let cuts = lamp_cuts.unwrap_or_else(|| self.caster_cuts(model, params));
                let sink = self.sink_of(params);
                // (A model of several surfaces has one double-sided or not.)
                let both = params.double_sided || self.cast_surfaces.iter().any(|p| p.double_sided);
                self.map_casters.push(MapCaster {
                    sway,
                    model: model.0,
                    matrix: *matrix,
                    anim: params.anim,
                    sphere,
                    own: None,
                    cuts,
                    both,
                    sink,
                });
            }
        }
    }

    /// How far below its faces a draw with `params` writes depth, world
    /// units: its surface's parallax, or the deepest of its parts'.
    fn sink_of(&self, params: &ModelParams) -> f32 {
        if self.surface_level() == trino_core::SurfaceSetting::Off
            || self.caps.light_tier != LightTier::PerPixel
        {
            return 0.0;
        }
        let parts = self.cast_surfaces.iter().chain(core::iter::once(params));
        parts
            .filter(|p| p.water.is_none() && p.shading != trino_core::Shading::Unlit)
            .filter_map(|p| surface_of(&self.surfaces, p.layers.0)?.set.parallax)
            .filter(|p| p.writes_depth())
            .fold(0.0, |deep, p| deep.max(p.depth()))
    }

    /// Note the parts of a caster of `model` drawn with `params` that their
    /// textures cut, in `map_cuts`; all of them while it changes its level of
    /// detail. For the maps of the sun and the lamps alike.
    fn caster_cuts(&mut self, model: ModelId, params: &ModelParams) -> std::ops::Range<usize> {
        let from = self.map_cuts.len();
        let share = self.fading.share();
        if share.is_some() {
            self.ensure_torn_sprite();
        }
        let holes = self.alpha_cutoff.is_some_and(|first| first > 0);
        let Some((tmdl, layout)) = (self.meshes.get(&model.0)).filter(|_| holes || share.is_some())
        else {
            return from..from;
        };
        let mesh = Mesh::from_layout(tmdl, layout);
        let offset = params.uv_scroll.offset(self.water_state.time);
        for sel in caster_parts(&mesh) {
            // Each part with the surface it is drawn with: its own of
            // `draw_model_submeshes`, else the call's; a part the call
            // doesn't draw has its baked one.
            let p = match self.cast_surfaces.get(sel.wrapping_sub(1) as usize) {
                Some(p) => *p,
                None if params.submesh == 0 || params.submesh == sel => *params,
                None => ModelParams {
                    texture: None,
                    ..*params
                },
            };
            let part = mesh.with_submesh(sel);
            // A palette shades over a white texel (a toon ramp draws the
            // draw's own instead): that texture's holes are in neither the
            // picture nor the shadow.
            let banded = p.shading != trino_core::Shading::Unlit
                && toon_of(&self.toons, p.layers.0).is_some_and(|t| t.ramp.is_some());
            let shaded = !banded && palette_of(&self.caps, &self.palettes, &part, &p).is_some();
            let texture = part.texture_for(&p).filter(|_| !shaded);
            let Some(cut) = self.cut_of(texture, &p, gpu_tnl::MeshPass::of(&part, &p)) else {
                continue;
            };
            // (A mask no cutoff was asked for casts whole, in a change of
            // detail as out of one: only the pattern cuts it.)
            let holed =
                texture.filter(|t| holes && self.sprites.get(&t.0).is_some_and(|e| e.alpha));
            let (id, cut) = match (holed, share) {
                (Some(t), _) => (t, cut),
                (None, Some(s)) => (TORN_SPRITE, Cut::at(0).with_share(s)),
                (None, None) => continue,
            };
            let mut texture = TexKey::model(id.0, &p, self.tex_filter);
            texture.layers = 0;
            texture.bind.detail = None;
            self.map_cuts.push(shadow_map::CasterCut {
                submesh: sel,
                texture,
                shift: trino_core::surface::uv_shift(offset),
                cut,
            });
        }
        from..self.map_cuts.len()
    }

    /// The shadows this frame draws: the game's through the view
    /// ([`ShadowView`]), at the profile's tier capped by the quality
    /// preset (native: `Off` keeps the planar tier, no map). Rebuilds the
    /// blob texture when the softness changes.
    fn apply_shadow_view(&mut self) {
        let settings = self.shadow_view.resolve(self.shadow_game);
        let cap = match self.quality.shadows {
            Some(ShadowSetting::Off) if self.profile.is_native() => ShadowTier::Planar,
            _ => ShadowTier::Map,
        };
        self.shadows.set(settings.as_ref(), &self.caps, cap);
        if let Some(s) = self.shadows.settings()
            && self.blob_softness != Some(s.softness)
        {
            let softness = s.softness;
            let n = trino_core::shadow::BLOB_TEXTURE_SIZE as u32;
            self.upload_sprite(shadow::BLOB_SPRITE, n, n, &shadow::blob_rgba(softness));
            self.blob_softness = Some(softness);
        }
    }

    /// The camera the game set last: a stereo recording holds it in its
    /// commands.
    fn camera_now(&self) -> Camera3 {
        let recorded = (self.screen == 0 && self.stereo.recording)
            .then(|| {
                self.stereo.rec.cmds.iter().rev().find_map(|c| match c {
                    trino_core::stereo::StereoCmd::Camera(c) => Some(*c),
                    _ => None,
                })
            })
            .flatten();
        recorded.unwrap_or(self.camera)
    }

    /// What a draw of `texture` leaves out: under the game's cutoff
    /// (`set_alpha_cutoff`, ADR 0085), and to the other level of a change of
    /// detail (`set_lod_fade`, ADR 0132). `None` for a draw that leaves out
    /// nothing by either (a mask is cut without them too, at a half) and for
    /// one that blends, water and liquids.
    fn cut_of(
        &self,
        texture: Option<SpriteId>,
        params: &ModelParams,
        pass: gpu_tnl::MeshPass,
    ) -> Option<Cut> {
        let share = self.fading.share();
        if (self.alpha_cutoff.is_none() && share.is_none())
            || pass != gpu_tnl::MeshPass::Opaque
            || params.water.is_some()
            || params.layers.liquid().is_some()
        {
            return None;
        }
        let sprite = texture.and_then(|t| self.sprites.get(&t.0));
        let holed = sprite.is_some_and(|e| e.alpha);
        let own = self.alpha_cutoff.filter(|_| holed);
        let Some(share) = share else {
            return own.map(Cut::at);
        };
        let first = match own {
            Some(first) => first,
            None if sprite.is_some_and(|e| e.cutout) => cut::HALF,
            // (Its texture blends.)
            None if holed => return None,
            None => 0,
        };
        Some(Cut::at(first).with_share(share))
    }

    /// `params` of a draw in a change of detail that has no pixels to share
    /// out, since it blends: the level fades by its opacity.
    fn faded(
        &self,
        texture: Option<SpriteId>,
        mesh: &Mesh,
        params: &ModelParams,
    ) -> Option<ModelParams> {
        let share = self.fading.share()?;
        let pass = gpu_tnl::MeshPass::of(mesh, params);
        (self.cut_of(texture, params, pass).is_none()).then(|| share.faded(params))
    }

    /// Let the cascades' atlas go, and what was bound over it (the linear
    /// tier's lets it go as it draws the frame without it).
    fn release_atlas(&mut self) {
        if let Some(atlas) = &mut self.cascade_atlas {
            atlas.release();
            for c in &mut self.cascade_maps {
                c.invalidate();
            }
        }
    }

    /// Whether a bind group still holds a cascades' atlas (for the tests).
    #[doc(hidden)]
    pub fn cascade_atlas_bound(&self) -> bool {
        self.cascade_maps.iter().any(shadow_map::CascadeMap::bound)
            || self
                .linear_gpu
                .as_ref()
                .is_some_and(linear::LinearGpu::holds_atlas)
    }

    /// The Map tier's frame: the triangles of the casters over the box
    /// into `sun_casters` (posed, whole; a still one's are there) and the
    /// composite's parameters for a `size` picture (its focal length set by
    /// the caller). `None` without a mapped caster.
    fn shadow_map_frame(&mut self, size: (u32, u32)) -> Option<shadow_map::MapUniform> {
        // Shadows off, or on a tier without a map: the atlas (up to 64 MB)
        // goes, and the bind groups that hold it; the next frame that reads
        // cascades draws a new one.
        if self.shadows.tier() != ShadowTier::Map {
            self.release_atlas();
        }
        if self.map_casters.is_empty() || self.shadows.tier() != ShadowTier::Map {
            return None;
        }
        let s = *self.shadows.settings()?;
        let max = self.device.limits().max_texture_dimension_2d;
        let map_size = self.fit_map(shadow_map::map_size(s.map_size, self.quality.shadows, max));
        let count = s.cascade_count(self.quality.shadow_cascades.unwrap_or(0));
        if count > 1 {
            // Each cascade is at most the preset's map: four of a game's own
            // 4096 would take an 8192² atlas, 256 MB.
            let most = shadow_map::map_size(0, self.quality.shadows, max);
            return self.cascade_frame(size, &s, count, map_size.min(most));
        }
        self.release_atlas();
        let spheres: Vec<_> = self.map_casters.iter().map(|c| c.sphere).collect();
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let fit = trino_core::shadow::map_fit(
            &self.camera,
            aspect,
            self.light.dir,
            s.distance,
            map_size as u16,
            &spheres,
        )?;
        let mut sun = std::mem::take(&mut self.sun_casters);
        let mut world = std::mem::take(&mut self.map_world);
        let mut state = Vec::new();
        let limit = self.memory.shadow_casters();
        let held = sun.bytes();
        sun.begin();
        let mut joints = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
        let pull = (s.normal_bias > 0.0).then(|| Pull {
            to_light: (self.light.dir * -1.0).normalized(),
            reach: s.normal_bias * fit.texel,
        });
        // Lit in linear light, the scene reads the map itself: nothing sinks.
        let composited = self.linear.is_none() && self.linear_sets.is_empty();
        let to_light = (self.light.dir * -1.0).normalized();
        if pull.is_some() || (composited && self.map_casters.iter().any(|c| c.sink > 0.0)) {
            // (Meshes drawn before the frame asked for a bias kept none:
            // they cast whole.)
            let own = &mut self.map_own;
            own.normals.resize(own.points.len(), trino_core::Vec3::ZERO);
        }
        for c in &self.map_casters {
            let pull = pull.map(|p| (p, c.both));
            let sink = (composited && c.sink > 0.0).then_some(Sink {
                to_light,
                depth: c.sink,
            });
            // Its shadow lands where it is across the box: none outside.
            let p = fit.matrix.transform_point(c.sphere.0);
            let k = c.sphere.1 / fit.radius;
            if p.x.abs() > 1.0 + k || p.y.abs() > 1.0 + k {
                continue;
            }
            let cuts = &self.map_cuts[c.cuts.clone()];
            if let Some(own) = &c.own {
                // (Written by the game each frame: nothing says it is the same.)
                let mine = &self.map_own;
                sun.loose(1, |out| own_triangles(mine, own, cuts, out, pull, sink));
                continue;
            }
            let Some((tmdl, layout)) = self.meshes.get(&c.model) else {
                continue;
            };
            let mesh = Mesh::from_layout(tmdl, layout)
                .with_poses(&self.poses)
                .with_pose_cache(self.pose_cache.entries());
            let mesh = self.joint_poses.pose(mesh, c.model, c.anim);
            let n = mesh.pose(c.anim, &mut joints);
            let joints = &joints[..n];
            // All that its triangles come from. (Not the texture's pixels: the
            // map is drawn through them each frame.)
            state.clear();
            let rev = self.mesh_revs.get(&c.model).copied().unwrap_or(0);
            geometry_state(&mut state, c.model, rev, &c.matrix, joints);
            state.push(cuts.len() as u32);
            state.extend(cuts.iter().flat_map(shadow_map::CasterCut::state));
            if let Some(s) = c.sway {
                s.state(&mut state);
            }
            if let Some((p, both)) = pull {
                let l = p.to_light;
                state.extend([l.x, l.y, l.z, p.reach].map(f32::to_bits));
                state.push(both as u32);
            }
            if let Some(s) = sink {
                let l = s.to_light;
                state.extend([u32::MAX, l.x.to_bits(), l.y.to_bits(), l.z.to_bits()]);
                state.push(s.depth.to_bits());
            }
            sun.add(&state, limit, 1, |out| {
                world_triangles(
                    &mesh, joints, &c.matrix, c.sway, cuts, &mut world, out, pull, sink,
                )
            });
        }
        self.map_world = world;
        let sent = sun.finish(&self.device, &self.queue);
        self.times.caster_bytes += sent;
        self.times.upload_bytes += sent;
        self.memory.grown |= sun.bytes() != held;
        // (Their groups are made here, where the renderer is free.)
        for texture in sun.textures() {
            self.tex3d_group(*texture);
        }
        self.times.caster_draws += sun.draw_count() as u32;
        self.sun_casters = sun;
        Some(self.map_uniform(size, &s, fit, map_size))
    }

    /// The composite's parameters for a `size` picture (its focal length set
    /// by the caller) and a map of `map_size` texels fitted by `fit`.
    fn map_uniform(
        &self,
        size: (u32, u32),
        s: &trino_core::ShadowSettings,
        fit: trino_core::shadow::ShadowMapFit,
        map_size: u32,
    ) -> shadow_map::MapUniform {
        let fog = self.light.fog;
        shadow_map::MapUniform {
            size,
            focal: 0.0,
            near: self.camera.near_plane(),
            fog: if fog.enabled() {
                (fog.near, fog.far)
            } else {
                (0.0, 0.0)
            },
            view: self.camera.view(),
            fit,
            light: self.light.dir,
            color: s.color,
            softness: s.softness,
            distance: s.distance,
            map_size,
            taps: shadow_map::taps(self.quality.shadows),
            soft_growth: s.soft_growth,
            fade_distance: s.fade_distance,
            normal_bias: s.normal_bias,
            cascades: None,
        }
    }

    /// The first marked lamps some lighting state of the frame has, as many
    /// as the caps allow, and their maps
    /// ([`trino_core::Renderer::set_light_shadows`]).
    fn lamp_maps(&self) -> (Vec<trino_core::LightShadow>, Vec<LampMap>) {
        let mut marks = self.linear_sets.marked(&self.lamp_marks);
        marks.truncate(self.caps.max_shadowed_lights as usize);
        let max = self.device.limits().max_texture_dimension_2d;
        let size = self.fit_map(lamp_map::face_size(self.quality.shadows, max));
        let taps = shadow_map::taps(self.quality.shadows);
        let maps = marks.iter().map(|m| LampMap::new(m, size, taps)).collect();
        (marks, maps)
    }

    /// The casters in reach of `maps` with everything their triangles come
    /// from, and the joints they are posed by.
    fn lamp_frame(&self, maps: &[LampMap]) -> (Vec<lamp_map::Caster>, Vec<(usize, Vec<Mat34>)>) {
        let (mut casters, mut posed) = (Vec::new(), Vec::new());
        let mut joints = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
        for (i, c) in self.lamp_casters.iter().enumerate() {
            let seen = |m: &LampMap| (0..m.count).any(|f| m.sees(f, c.sphere.0, c.sphere.1));
            if !maps.iter().any(seen) {
                continue;
            }
            // (A dynamic mesh's slot may hold nothing by now, and has no pose.)
            let n = match (&c.own, self.meshes.get(&c.model)) {
                (Some(_), _) => 0,
                (None, Some((tmdl, layout))) => {
                    let mesh = Mesh::from_layout(tmdl, layout)
                        .with_poses(&self.poses)
                        .with_pose_cache(self.pose_cache.entries());
                    let mesh = self.joint_poses.pose(mesh, c.model, c.anim);
                    mesh.pose(c.anim, &mut joints)
                }
                (None, None) => continue,
            };
            let mut state = if c.own.is_some() {
                // (Its triangles are in the world: no matrix to compare.)
                let rev = self.lamp_own.get(&c.model).map_or(0, |k| k.rev);
                vec![c.model, rev as u32, (rev >> 32) as u32, u32::MAX]
            } else {
                let rev = self.mesh_revs.get(&c.model).copied().unwrap_or(0);
                let mut s = Vec::new();
                geometry_state(&mut s, c.model, rev, &c.matrix, &joints[..n]);
                s
            };
            if let Some(s) = c.sway.filter(|_| c.own.is_none()) {
                s.state(&mut state);
            }
            // Its holes: another picture in the texture is another caster.
            state.push(c.cuts.len() as u32);
            for cut in &self.map_cuts[c.cuts.clone()] {
                let rev = self.sprites.get(&cut.texture.id).map_or(0, |e| e.rev);
                state.extend(cut.state());
                state.extend([rev as u32, (rev >> 32) as u32, self.sampling_rev]);
            }
            casters.push(lamp_map::Caster {
                sphere: c.sphere,
                state,
                source: posed.len(),
            });
            posed.push((i, joints[..n].to_vec()));
        }
        // Drawn in another order is no change.
        casters.sort_unstable_by(|a, b| a.state.cmp(&b.state));
        (casters, posed)
    }

    /// What the shadows show ([`ShadowView`]: as the game sets them, off,
    /// or in a debug color), from the next `set_shadows` on.
    pub fn set_shadow_view(&mut self, view: ShadowView) {
        self.shadow_view = view;
        self.apply_shadow_view();
    }

    pub fn shadow_view(&self) -> ShadowView {
        self.shadow_view
    }

    /// The tier this frame's shadows draw at (`None` without any).
    pub fn shadow_tier(&self) -> ShadowTier {
        self.shadows.tier()
    }

    /// Build the shadow pipelines a frame's commands use (the MSAA set
    /// when the scene is multisampled).
    fn ensure_shadow_pipes(&mut self) {
        let _pipes = pipes::scope(&self.pipe_entry);
        let used = self.commands.iter().any(|c| {
            matches!(
                c,
                Cmd::Tris {
                    kind: TriKind::Shadow | TriKind::ShadowMark | TriKind::ShadowApply,
                    ..
                }
            )
        });
        if !used {
            return;
        }
        self.warm_wait(precompile::JobKind::ShadowPipes(1));
        if self.msaa > 1 {
            self.warm_wait(precompile::JobKind::ShadowPipes(self.msaa));
        }
        if self.shadow_pipes.is_none() {
            self.shadow_pipes = Some(shadow::ShadowPipes::new(
                &self.device,
                &self.sources,
                1,
                OFFSCREEN_FORMAT,
            ));
        }
        if self.msaa > 1 && self.shadow_pipes_ms.is_none() {
            self.shadow_pipes_ms = Some(shadow::ShadowPipes::new(
                &self.device,
                &self.sources,
                self.msaa,
                OFFSCREEN_FORMAT,
            ));
        }
    }

    /// Record how the `added` triangles appended at `before` blend (the
    /// list is only materialized once a draw says something).
    fn tag_mix(&mut self, before: usize, added: usize, params: &ModelParams, cut: Option<Cut>) {
        let mix = Mix::of(params, &self.caps, cut);
        if mix != Mix::PLAIN || !self.pending_mix.is_empty() {
            self.pending_mix.resize(before, Mix::PLAIN);
            self.pending_mix.extend(std::iter::repeat_n(mix, added));
        }
    }

    /// Record the texture of the `added` triangles appended at `before`
    /// (the tag list is only materialized once a textured draw joins).
    fn tag_pending(&mut self, before: usize, added: usize, key: Option<TexKey>) {
        if key.is_some() || !self.pending_tex.is_empty() {
            self.pending_tex.resize(before, None);
            self.pending_tex.extend(std::iter::repeat_n(key, added));
        }
    }

    /// Bind group of a sprite as a 3D texture — wrapping (models) or
    /// clamped (billboards). Created once, dropped when the sprite is
    /// re-uploaded.
    fn tex3d_group(&mut self, key: TexKey) -> Option<&wgpu::BindGroup> {
        if !self.tex3d.contains_key(&key) {
            if key.has_maps() {
                self.ensure_surface_gpu(false);
            }
            let entry = self.sprites.get(&key.id)?;
            // The N64 look filters in the shader (3-point or point), from
            // nearest texels; elsewhere the sampler does.
            let linear = key.filter == TexFilter::Bilinear && !self.n64_look;
            // A mipmap chain where the target samples one (Bongo-Kart
            // #178): bilinear draws only, never the console profiles.
            let mips = linear && self.mipmaps_on && self.caps.mipmaps;
            fn view_of(e: &SpriteEntry, mips: bool) -> &wgpu::TextureView {
                match (&e.mip_view, mips) {
                    (Some(v), true) => v,
                    _ => &e.view,
                }
            }
            let chained = mips && entry.mip_view.is_some();
            let sampler = match (key.wrap != TexWrap::Repeat, linear) {
                (true, false) => &self.clamp_nearest,
                (true, true) if chained => &self.clamp_linear_mip,
                (true, true) => &self.clamp_linear,
                (false, false) => &self.tex3d_nearest,
                // The quality's anisotropy (#55) on wrapping bilinear
                // textures (its sampler is trilinear already).
                (false, true) => match &self.tex3d_aniso {
                    Some(a) => a,
                    None if chained => &self.tex3d_linear_mip,
                    None => &self.tex3d_linear,
                },
            };
            let detail_entry = key.detail.and_then(|d| self.sprites.get(&d.sprite.0));
            let detail = detail_entry.map_or(&self.white_view, |e| view_of(e, mips));
            let dsampler = if linear {
                match &self.tex3d_aniso {
                    Some(a) => a,
                    None if mips && detail_entry.is_some_and(|e| e.mip_view.is_some()) => {
                        &self.tex3d_linear_mip
                    }
                    None => &self.tex3d_linear,
                }
            } else {
                &self.tex3d_nearest
            };
            // The surface layers (ADR 0047), on the targets that blend
            // them: always filtered (they are materials), from their mipmap
            // chains where the target samples chains; a control texture not
            // loaded yet draws the base alone, a slot not loaded is empty.
            // A surface with maps brings its layers.
            // (A palette draw's id is its march's: it brings no maps.)
            let of_march = surface_of(&self.surfaces, key.layers).filter(|_| key.palette != 0);
            let maps = surface_of(&self.surfaces, key.layers).filter(|_| key.palette == 0);
            let layers_id = if key.palette != 0 { 0 } else { key.layers };
            let surface = layer_set(&self.layer_sets, maps.map_or(layers_id, |s| s.layers))
                .copied()
                .filter(|l| {
                    self.caps.surface_layers
                        && (!l.has_mask() || self.sprites.contains_key(&l.mask.0))
                });
            let chains = self.mipmaps_on && self.caps.mipmaps;
            let layer_view = |id: Option<SpriteId>| {
                id.and_then(|s| self.sprites.get(&s.0))
                    .map_or(&self.white_view, |e| view_of(e, chains))
            };
            let liquid = liquid_of(&self.liquids, key.layers);
            let toon_surf = toon_of(&self.toons, key.layers);
            let uniform;
            let params = match &surface {
                None if let Some(t) = toon_surf => {
                    let state = self.layer_phases.repeats(key.phase);
                    let u = layers::LayerUniform::toon(t, layers::LayerPhases::toon_fog(state));
                    uniform = u.buffer(&self.device, &self.queue);
                    if key.phase != 0 {
                        self.scrolled3d
                            .insert(key, (uniform.clone(), u, (state, None)));
                    }
                    &uniform
                }
                None if let Some(l) = liquid => {
                    let state = self.layer_phases.repeats(key.phase);
                    let (time, linear) = layers::LayerPhases::liquid_state(state);
                    let u = layers::LayerUniform::liquid(l, time, linear);
                    uniform = u.buffer(&self.device, &self.queue);
                    if key.phase != 0 {
                        self.scrolled3d
                            .insert(key, (uniform.clone(), u, (state, None)));
                    }
                    &uniform
                }
                Some(l) => {
                    let loaded = |s: SpriteId| self.sprites.contains_key(&s.0);
                    let base = layers::LayerUniform::of(l, loaded);
                    let repeats = self.layer_phases.repeats(key.phase);
                    let line = self.layer_phases.line(key.phase);
                    uniform = base
                        .scrolled(repeats)
                        .tide(line)
                        .buffer(&self.device, &self.queue);
                    if key.phase != 0 {
                        let kept = (uniform.clone(), base, (repeats, line));
                        self.scrolled3d.insert(key, kept);
                    }
                    &uniform
                }
                None => &self.no_layers,
            };
            let slot = |i: usize| surface.and_then(|l| l.layers[i]).map(|t| t.sprite);
            let lbind = LayerBind {
                views: [
                    layer_view(slot(0)),
                    layer_view(slot(1)),
                    layer_view(slot(2)),
                    layer_view(match liquid {
                        Some(l) => Some(l.mask),
                        None => surface.filter(|l| l.has_mask()).map(|l| l.mask),
                    }),
                ],
                sampler: match (&self.tex3d_aniso, chains) {
                    (Some(a), _) => a,
                    (None, true) => &self.tex3d_linear_mip,
                    (None, false) => &self.tex3d_linear,
                },
                params,
            };
            let palette = self.palettes.of_slot(key.palette);
            let map_params = maps.map(|s| {
                let size = |id: SpriteId| self.sprites.get(&id.0).map(|e| e.size);
                surface::SurfUniform::of(&s.set, surface.as_ref(), size, self.surface_level())
                    .buffer(&self.device, &self.queue)
            });
            let mbind = maps.zip(map_params.as_ref()).map(|(s, params)| {
                let m = &s.set.maps;
                MapBind {
                    views: [m.normal, m.orm, m.height].map(|id| layer_view(Some(id))),
                    fourth: Some(layer_view(surface.and_then(|l| l.fourth).map(|t| t.sprite))),
                    // Filtered and from their chains whatever the base asks
                    // for, over its edges as it goes.
                    sampler: match (key.wrap != TexWrap::Repeat, chains) {
                        (true, true) => &self.clamp_linear_mip,
                        (true, false) => &self.clamp_linear,
                        (false, _) => lbind.sampler,
                    },
                    params,
                    march: None,
                }
            });
            let march_params = palette.map(|_| {
                let parallax = of_march.and_then(|s| s.set.parallax);
                surface::SurfUniform::of_palette(parallax, self.surface_level())
                    .buffer(&self.device, &self.queue)
            });
            // A palette's arrays, dirt and numbers stand where a surface's
            // maps do, under their own layout.
            let mbind = mbind.or_else(|| {
                let loaded = palette?;
                let [Some((color, _)), Some((normals, _))] = &loaded.arrays else {
                    return None;
                };
                let dirt = loaded.palette().dirt();
                Some(MapBind {
                    views: [color, normals, layer_view(dirt)],
                    fourth: None,
                    sampler: lbind.sampler,
                    params: &loaded.uniform,
                    march: march_params.as_ref(),
                })
            });
            let layout = match (&mbind, &self.surface_gpu) {
                (Some(_), Some(g)) if key.palette != 0 => &g.pal_bgl,
                (Some(_), Some(g)) => &g.bgl,
                _ => &self.tex3d_bgl,
            };
            let bg = create_tex3d_bind_group(
                &self.device,
                layout,
                (view_of(entry, mips), sampler),
                (detail, dsampler),
                &lbind,
                mbind.as_ref(),
            );
            self.tex3d.insert(key, bg);
        } else if key.phase != 0
            && let Some((buf, base, at)) = self.scrolled3d.get_mut(&key)
        {
            // Another repeat since this group last drew, or another water.
            let repeats = self.layer_phases.repeats(key.phase);
            let line = self.layer_phases.line(key.phase);
            if *at != (repeats, line) {
                *at = (repeats, line);
                let toon_surf = toon_of(&self.toons, key.layers);
                let u = match liquid_of(&self.liquids, key.layers) {
                    // Another moment of the liquid.
                    Some(l) => {
                        let (time, linear) = layers::LayerPhases::liquid_state(repeats);
                        layers::LayerUniform::liquid(l, time, linear)
                    }
                    // Another fog.
                    None if let Some(t) = toon_surf => {
                        layers::LayerUniform::toon(t, layers::LayerPhases::toon_fog(repeats))
                    }
                    None => base.scrolled(repeats).tide(line),
                };
                self.queue.write_buffer(buf, 0, bytemuck::bytes_of(&u));
            }
        }
        self.tex3d.get(&key)
    }

    /// The built-in 1×1 white texel `fill_rect` and untextured 2D triangles
    /// sample.
    fn ensure_white_sprite(&mut self) {
        if !self.sprites.contains_key(&FILL_SPRITE.0) {
            self.upload_sprite(FILL_SPRITE, 1, 1, &[255, 255, 255, 255]);
        }
    }

    /// The size of the screen draws go to now: what the T&L projects to.
    fn current_screen_size(&self) -> Vec2 {
        let (w, h) = match (&self.second, self.screen, self.target) {
            (_, _, Some((id, _))) => self.targets.get(&id).map_or(self.internal_size, |t| t.size),
            (Some(sc), 1, _) => sc.size,
            _ => self.internal_size,
        };
        Vec2::new(w as f32, h as f32)
    }

    /// The multisampled color's format: HDR while the post stack draws.
    fn msaa_format(&self) -> wgpu::TextureFormat {
        if self.post_targets && self.hdr_ok {
            self.float
        } else {
            OFFSCREEN_FORMAT
        }
    }

    fn new_msaa_targets(&self, size: (u32, u32)) -> MsaaTargets {
        create_msaa_targets(
            &self.device,
            size,
            self.msaa_format(),
            self.view_formats,
            self.msaa_sampled,
        )
    }

    /// Before a main-screen frame: the scene targets, the multisampled
    /// color and the pipelines the post stack draws with (`on`), or back
    /// to the plain frame once it stops.
    fn prepare_post(&mut self, on: bool, packed: bool) {
        use precompile::JobKind as J;
        if on {
            self.set_float(self.float_for(packed));
        }
        let turned = on != self.post_targets;
        self.post_targets = on;
        let want = self.msaa_format();
        if turned || (on && self.scene.as_ref().is_some_and(|s| s.format != want)) {
            self.rebuild_scene_targets(false);
        }
        // Linear blending that copies reads the multisampled color.
        self.msaa_sampled |= self.commands.contains(&Cmd::Space(true))
            && !(self.scene_asked && post::is_hdr(want))
            && self.blend_route(post::is_hdr(want)) == blend::Route::Copy;
        let sampled = self.msaa_sampled;
        if self
            .msaa_targets
            .as_ref()
            .is_some_and(|t| t.format != want || t.sampled != sampled)
        {
            self.msaa_targets = Some(self.new_msaa_targets(self.scene_extent()));
            self.forget_msaa_depth();
        }
        if !on {
            return;
        }
        self.post_used = true;
        if self.hdr_ok {
            let ms = self.msaa_targets.is_some() && self.ms_pipelines.is_some();
            let i = ms as usize;
            if self.hdr_sets[i].is_none() {
                self.warm_wait(J::Hdr(ms));
            }
            if self.hdr_sets[i].is_none() {
                if ms {
                    self.water.ensure_ms(&self.device);
                }
                self.hdr_sets[i] = Some(Box::new(post::build_hdr_set(
                    &self.device,
                    &self.sources,
                    (&self.water.groups, &self.water.bgl),
                    ms,
                    self.webgl2,
                    self.float,
                )));
            }
            if self.gpu.as_ref().is_some_and(|g| !g.has_hdr(ms)) {
                self.warm_wait(J::HdrGpu(ms));
            }
            if let Some(g) = &mut self.gpu
                && !g.has_hdr(ms)
            {
                let src = g.ms_source();
                let samples = if ms { MSAA_SAMPLES } else { 1 };
                let p = gpu_tnl::pipelines(&self.device, &src, samples, self.float);
                g.install_hdr(ms, p);
            }
        }
        if self.post_pass.is_none() {
            self.warm_wait(J::Post);
        }
        let sharpened = self.render_scale() < 1.0 && self.quality.sharpen > 0.0;
        if sharpened && self.post_scaled.is_none() {
            self.warm_wait(J::PostScaled);
        }
    }

    /// Render the recorded commands into `dest` (the main target, the
    /// second screen's or a render target's) and submit.
    fn draw_commands(&mut self, dest: Dest) {
        trino_core::zone!("encode");
        // Anything but the main picture: no post, AO, shadow map, scaling,
        // MSAA or per-pixel water.
        let second = dest != Dest::Main;
        let _pipes = pipes::scope(&self.pipe_entry);
        self.ensure_shadow_pipes();
        // The post stack (issue #64): this frame's settings, then its scene
        // targets and pipelines (or their removal once it stops).
        let post_frame = if second { None } else { self.frame_post() };
        if !second {
            // A picture with an alpha of its own keeps it: the scene's 32
            // bits have none.
            let packed = post_frame.as_ref().is_some_and(|(p, _)| {
                p.precision == trino_core::ScenePrecision::Bits32 && self.clear.a == 255
            });
            self.prepare_post(post_frame.is_some(), packed);
        }
        if self.strict {
            // With two screens, the main screen's counts are in `main_*`:
            // the budgets are per frame, both screens together.
            let cmds = self.commands.len() as u32 + self.main_cmds;
            if cmds > self.caps.max_sprites_per_frame {
                panic!(
                    "strict mode: {} sprites this frame busts the {:?} profile budget \
                     of {} — reduce overdraw or batch static content.",
                    cmds, self.profile, self.caps.max_sprites_per_frame
                );
            }
            let tris =
                (self.tri_verts.len() / 3) as u32 + self.main_tris + self.pc_gpu_frame_tris();
            if tris > self.caps.max_tris_per_frame {
                panic!(
                    "strict mode: {tris} 3D triangles this frame busts the {:?} \
                     profile budget of {} — simplify the meshes.",
                    self.profile, self.caps.max_tris_per_frame
                );
            }
            // Every registered mesh counts as resident: the console's RAM
            // for its hardware tier (ADR 0020) is the ceiling.
            let models: usize = self.meshes.values().map(|(b, _)| b.len()).sum();
            if models > self.caps.ram_bytes as usize {
                panic!(
                    "strict mode: {} KB of models are loaded, over the {:?} profile's \
                     {} MB of RAM on the {:?} tier — load fewer, or name the extra ones \
                     for the expanded tier only (`platforms = [\"n64_expanded\"]`, \
                     ADR 0020).",
                    models.div_ceil(1024),
                    self.profile,
                    self.caps.ram_bytes >> 20,
                    self.caps.hw_tier
                );
            }
            if self.caps.max_3d_us_per_frame != u32::MAX {
                let e = self.n64_estimate();
                if e.cpu_us.max(e.rsp_us) > self.caps.max_3d_us_per_frame {
                    panic!(
                        "strict mode: this frame's 3D is ~{:.1} ms of CPU and ~{:.1} ms of \
                         RSP on the {:?} profile (trino_core::perf::N64_COST: {} draws on \
                         the CPU with {} vertices and {} triangles, {} on the RSP with {} \
                         triangles) — over its {:.0} ms ceiling. Fewer draws, fewer \
                         visible triangles, a `lod` level, or draws the RSP takes \
                         (rsp_check; n64-performance skill).",
                        e.cpu_us as f32 / 1000.0,
                        e.rsp_us as f32 / 1000.0,
                        self.profile,
                        self.n64.cpu_draws,
                        self.n64.cpu.verts,
                        self.n64.cpu.tris_in,
                        self.n64.rsp_draws,
                        self.n64.rsp_tris,
                        self.caps.max_3d_us_per_frame as f32 / 1000.0
                    );
                }
            }
        }
        let (instances, segments) = build_segments(&self.commands);
        self.commands.clear();
        self.cmd_linear = false;
        // 3D texture bind groups must exist before the pass borrows self.
        let mut textures = Vec::new();
        for seg in &segments {
            match seg {
                Segment::Tris {
                    texture: Some(t), ..
                } => textures.push(*t),
                Segment::Meshes { first, count, .. } => {
                    if let Some(g) = &self.gpu {
                        textures.extend(
                            g.batches(*first..first + count)
                                .iter()
                                .filter_map(|b| b.texture),
                        );
                    }
                }
                _ => {}
            }
        }
        for t in textures {
            let _ = self.tex3d_group(t);
        }
        if let Some(g) = &mut self.gpu {
            self.times.upload_bytes += g.upload(&self.device, &self.queue);
        }

        let bytes: &[u8] = bytemuck::cast_slice(&instances);
        if bytes.len() as u64 > self.instance_capacity {
            self.instance_capacity = (bytes.len() as u64).next_power_of_two();
            self.instance_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-instances"),
                size: self.instance_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            self.queue.write_buffer(&self.instance_buf, 0, bytes);
        }
        self.times.upload_bytes += bytes.len() as u32;

        let tri_bytes: &[u8] = bytemuck::cast_slice(&self.tri_verts);
        if tri_bytes.len() as u64 > self.tri_capacity {
            self.tri_capacity = (tri_bytes.len() as u64).next_power_of_two();
            self.tri_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-tri-verts"),
                size: self.tri_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !tri_bytes.is_empty() {
            self.queue.write_buffer(&self.tri_buf, 0, tri_bytes);
        }
        self.times.upload_bytes += tri_bytes.len() as u32;
        self.view.level(&self.tri_verts);
        self.tri_verts.clear();
        let tri2d_bytes: &[u8] = bytemuck::cast_slice(&self.tri2d_verts);
        if !tri2d_bytes.is_empty() {
            let need = tri2d_bytes.len() as u64;
            if self.tri2d_buf.as_ref().is_none_or(|b| b.size() < need) {
                self.tri2d_buf = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("trino-tri2d-verts"),
                    size: need.next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            if let Some(buf) = &self.tri2d_buf {
                self.queue.write_buffer(buf, 0, tri2d_bytes);
            }
            self.times.upload_bytes += need as u32;
        }
        self.tri2d_verts.clear();
        // The lit triangles, the water and the GPU path's lit meshes read
        // the light sets.
        let gpu_lit = |first: u32, count: u32| {
            self.gpu
                .as_ref()
                .is_some_and(|g| g.any_lit(first..first + count))
        };
        if segments.iter().any(|s| match s {
            Segment::Tris { kind, .. } => {
                matches!(
                    kind,
                    TriKind::Lit
                        | TriKind::LitCut
                        | TriKind::LitBlend
                        | TriKind::LitAdd
                        | TriKind::LitMultiply
                        | TriKind::Water
                ) || kind.toon() == Some(false)
            }
            Segment::Meshes { first, count, .. } => gpu_lit(*first, *count),
            Segment::Sprites { .. } | Segment::Triangles2d { .. } | Segment::Space(_) => false,
        }) {
            let lights = self.light_sets.bytes();
            self.queue.write_buffer(&self.lights_buf, 0, &lights);
            self.times.upload_bytes += lights.len() as u32;
        }
        self.note_shown_targets(&segments);
        // The first water segment: the water sets go up, and the per-pixel
        // tier copies the scene's depth before it (its soft foam reads it).
        let first_water = segments.iter().position(|s| {
            matches!(
                s,
                Segment::Tris {
                    kind: TriKind::Water,
                    ..
                } | Segment::Meshes { water: true, .. }
            )
        });
        if first_water.is_some() {
            let sets = self.water_sets.bytes();
            self.queue.write_buffer(&self.water.buf, 0, &sets);
            self.times.upload_bytes += sets.len() as u32;
        }
        let depth_copy_at =
            first_water.filter(|_| !second && self.caps.water_tier == WaterTier::PerPixel);

        // In N64 look the framebuffer is 16-bit: the clear (an RDP fill, no
        // dither) keeps the top 5 bits, stored expanded like a 5551 readback
        // (sprites/triangles are dithered+quantized in the shader).
        let ch = |v: u8| -> f64 {
            if self.n64_look {
                let c5 = v >> 3;
                ((c5 << 3) | (c5 >> 2)) as f64 / 255.0
            } else {
                v as f64 / 255.0
            }
        };
        let clear = if let (Dest::Target(_), Some((_, c))) = (dest, self.target) {
            // A target is opaque: its clear's alpha is ignored.
            wgpu::Color {
                r: c.r as f64 / 255.0,
                g: c.g as f64 / 255.0,
                b: c.b as f64 / 255.0,
                a: 1.0,
            }
        } else if second {
            // The touch screen's own background.
            wgpu::Color {
                r: 16.0 / 255.0,
                g: 18.0 / 255.0,
                b: 28.0 / 255.0,
                a: 1.0,
            }
        } else {
            wgpu::Color {
                r: ch(self.clear.r),
                g: ch(self.clear.g),
                b: ch(self.clear.b),
                a: self.clear.a as f64 / 255.0,
            }
        };
        // Screen-space AO darkens the 3D, not the 2D drawn over it: the
        // pass ends after the frame's last 3D draw, the AO passes run, and
        // the rest (HUD, text) draws on top. A render scale other than 1
        // (issue #55) splits there too: the 3D draws into its own targets
        // at the scaled size and is upscaled onto the picture, and the rest
        // draws at the picture's resolution.
        let ao = if second { None } else { self.frame_ao() };
        // The atmosphere (ADR 0048) runs at the split too, after the AO.
        let atmos = if second { None } else { self.frame_atmos(ao) };
        let scaled = !second && self.scene.is_some();
        // The Map tier's casters (their world triangles into `sun_casters`)
        // and the box over the view: its passes run at the split too,
        // before the AO.
        let map = if second {
            None
        } else {
            let size = if scaled {
                self.scene_size()
            } else {
                self.internal_size
            };
            self.shadow_map_frame(size)
        };
        // A frame lit in linear light reads the map in its own shaders: the
        // light pass goes before the scene, and nothing is composited.
        let linear_map = map.filter(|_| self.linear.is_some() || !self.linear_sets.is_empty());
        let map = if linear_map.is_some() { None } else { map };
        let view = !second && self.view.on();
        let split = if ao.is_some()
            || atmos.is_some()
            || scaled
            || map.is_some()
            || post_frame.is_some()
            || view
        {
            segments
                .iter()
                .rposition(|s| matches!(s, Segment::Tris { .. } | Segment::Meshes { .. }))
                .map(|i| i + 1)
        } else {
            None
        };
        // A map that no pass draws after all is not in the atlas.
        // (The linear tier's is drawn with its sets.)
        let undrawn = (split.is_none() && map.is_some_and(|m| m.cascades.is_some()))
            || (self.linear_sets.is_empty() && linear_map.is_some_and(|m| m.cascades.is_some()));
        if undrawn && let Some(atlas) = &mut self.cascade_atlas {
            atlas.forget();
        }
        // A scaled frame without 3D (a menu) draws on the picture alone.
        let scene_pass = scaled && split.is_some();
        let (first_part, rest) = segments.split_at(split.unwrap_or(segments.len()));
        // The passes this frame builds lazily below: take them from a
        // running warm-up first (a worker may be compiling one).
        if !self.warm.is_idle() {
            use precompile::{Effect, JobKind as J};
            let ms = !second
                && self.msaa_targets.is_some()
                && self.ms_pipelines.is_some()
                && (!scaled || scene_pass);
            if depth_copy_at.is_some() && self.webgl2 {
                self.warm_wait(J::DepthBlit);
            }
            if map.is_some() && split.is_some() {
                self.warm_wait(J::ShadowMap(ms));
            }
            if map.is_some_and(|m| m.cascades.is_some()) && split.is_some() {
                self.warm_wait(J::Cascades(self.scene_is_hdr(scene_pass), ms));
                if self.linear_scene(scene_pass) {
                    self.warm_wait(J::Over(Effect::Cascades, ms));
                }
            }
            if ao.is_some() && split.is_some() {
                self.warm_wait(J::Ao(ms));
            }
            if atmos.is_some() && split.is_some() {
                self.warm_wait(J::Atmosphere(self.scene_is_hdr(scene_pass), ms));
            }
            if split.is_some() && !second && self.linear_scene(scene_pass) {
                for (on, effect) in [
                    (map.is_some(), Effect::ShadowMap),
                    (ao.is_some(), Effect::Ao),
                    (atmos.is_some(), Effect::Atmosphere),
                ] {
                    if on {
                        self.warm_wait(J::Over(effect, ms));
                    }
                }
            }
            if scene_pass {
                self.warm_wait(J::Upscale);
            }
            if self.cvd_view != trino_core::CvdMode::Off {
                self.warm_wait(J::Cvd(self.cvd_view, CvdKind::Simulate));
            }
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        // Dynamic resolution times the main screen's GPU work.
        let timed = !second && self.dynres.is_some();
        if timed && !self.gpu_timer_tried {
            self.gpu_timer_tried = true;
            self.gpu_timer = gpu_timer::GpuTimer::new(&self.device, &self.queue);
        }
        if let (true, Some(t)) = (timed, &mut self.gpu_timer) {
            t.begin(&mut encoder);
        }
        // The trace's GPU zones (issue #62): the main screen's passes.
        let zoned = !second && (trino_core::trace::is_on() || trino_core::trace::hooked());
        if zoned && !self.gpu_zones_tried {
            self.gpu_zones_tried = true;
            self.gpu_zones = gpu_zones::GpuZones::new(&self.device, &self.queue);
        }
        let mut zones = if zoned { self.gpu_zones.take() } else { None };
        if let Some(z) = &mut zones {
            z.begin(&mut encoder, "scene");
        }
        // Multisampled (the main screen only): the 3D draws into the MSAA
        // targets and resolves into the offscreen one (the scaled scene's
        // when scaled) at the end of the pass. The MSAA targets have the
        // 3D's size, so a scaled frame without 3D draws single-sampled.
        let ms = !second
            && self.msaa_targets.is_some()
            && self.ms_pipelines.is_some()
            && (!scaled || scene_pass);
        if depth_copy_at.is_some() {
            self.water.ensure_depth(&self.device, ms);
        }
        if !self.linear_sets.is_empty() {
            let hdr = scene_pass && self.scene.as_ref().is_some_and(|t| post::is_hdr(t.format));
            let (lamp_marks, lamp_maps) = if second || self.lamp_marks.is_empty() {
                Default::default()
            } else {
                self.lamp_maps()
            };
            let (lamp_casters, posed) = self.lamp_frame(&lamp_maps);
            // (The groups of the textures that cut them, while the renderer is
            // free: a frame without the sun's map made none.)
            for (at, _) in &posed {
                for cut in self.lamp_casters[*at].cuts.clone() {
                    self.tex3d_group(self.map_cuts[cut].texture);
                }
            }
            let cascades = linear_map.is_some_and(|m| m.cascades.is_some());
            let variant = self.linear_variant(linear::Variant {
                terms: self.linear_sets.terms(),
                maps: linear::Maps {
                    lamps: !lamp_marks.is_empty(),
                    cascades,
                },
                hdr,
                ms,
            });
            self.warm_wait(precompile::JobKind::Linear(variant));
            let lamp_pass = self.linear_gpu.as_ref().is_some_and(|g| g.has_lamp_pass());
            if variant.maps.lamps && !lamp_pass {
                self.warm_wait(precompile::JobKind::LampMap);
            }
            self.ensure_linear_gpu();
            let _pipes = pipes::scope(&self.pipe_entry);
            let gpu = self.linear_gpu.as_mut().expect("just made");
            let debug = (self.shadow_view == ShadowView::Debug).then_some(ShadowView::DEBUG_COLOR);
            gpu.shadowed = variant.maps.lamps;
            gpu.cascaded = variant.maps.cascades;
            gpu.terms = variant.terms;
            gpu.ensure(&self.device, variant, self.float);
            let (meshes, all, owned) = (&self.meshes, &self.lamp_casters, &self.map_own);
            let mut world = Vec::new();
            let map_cuts = &self.map_cuts;
            let mut emit = |i: usize, out: &mut shadow_map::CasterTris| {
                let (at, joints) = &posed[i];
                let c = &all[*at];
                let cuts = &map_cuts[c.cuts.clone()];
                if let Some(own) = &c.own {
                    return own_triangles(owned, own, cuts, out, None, None);
                }
                let Some((tmdl, layout)) = meshes.get(&c.model) else {
                    return;
                };
                let mesh = Mesh::from_layout(tmdl, layout);
                world_triangles(
                    &mesh, joints, &c.matrix, c.sway, cuts, &mut world, out, None, None,
                );
            };
            let lamps = (!lamp_marks.is_empty()).then_some(linear::LampFrame {
                marks: &lamp_marks,
                maps: &lamp_maps,
                casters: &lamp_casters,
                emit: &mut emit,
                textures: &self.tex3d,
            });
            let casters: [_; sun_casters::SLOTS] =
                core::array::from_fn(|i| self.sun_casters.draws(i, &self.tex3d));
            let sun = match (&linear_map, &mut self.cascade_atlas) {
                (Some(m), Some(atlas)) if m.cascades.is_some() => Some(linear::SunMaps::Cascades {
                    params: m,
                    frame: m.cascades.as_ref().expect("just looked"),
                    atlas,
                    casters: &casters,
                }),
                (Some(m), _) => Some(linear::SunMaps::One(m, &casters[0])),
                (None, _) => None,
            };
            // (Nothing is encoded yet: the first map's zone is the frame's
            // first.)
            let mut maps = 0;
            let (uploaded, faces) = gpu.encode(
                &self.device,
                &self.queue,
                &mut encoder,
                &self.linear_sets,
                sun,
                debug,
                lamps,
                &mut |e, label| {
                    match &mut zones {
                        Some(z) if maps == 0 => z.rename(label),
                        Some(z) => z.mark(e, label),
                        None => {}
                    }
                    maps += 1;
                },
                &mut self.skies,
            );
            if let (Some(z), true) = (&mut zones, maps > 0) {
                z.mark(&mut encoder, "scene");
            }
            self.times.upload_bytes += uploaded;
            self.times.lamp_faces += faces;
            self.times.shadow_maps += linear_map.is_some() as u32;
        }
        (self.times.linear_states, self.times.linear_refused) = self.linear_sets.counts();
        if linear_map.is_some() && self.base_lit > 0 {
            self.times.linear_mixed = self.base_lit;
            if cfg!(debug_assertions) && !self.mix_warned {
                self.mix_warned = true;
                eprintln!(
                    "[trino] linear light: {} draws of this frame were lit by the base light \
                     and have no mapped shadow: a frame's shadow is either the linear \
                     tier's or the base's. Call set_linear_light once, before the first draw.",
                    self.base_lit
                );
            }
        }
        let linear_scene = !second && self.linear_scene(scene_pass);
        let clear = if linear_scene {
            let d = |v: f64| trino_core::post::decode(v as f32) as f64;
            wgpu::Color {
                r: d(clear.r),
                g: d(clear.g),
                b: d(clear.b),
                a: clear.a,
            }
        } else {
            clear
        };
        let mut load = (wgpu::LoadOp::Clear(clear), wgpu::LoadOp::Clear(1.0));
        let mut first_part = first_part;
        // The space the draws blend in, from one part of the frame to the
        // next.
        let mut space = false;
        if let Some(at) = depth_copy_at.filter(|&at| at < first_part.len()) {
            // The scene before the water, its depth copied, then the rest.
            // With MSAA the first pass holds its samples (no resolve) and
            // the copy is multisampled too.
            let (before, after) = first_part.split_at(at);
            let hold = if ms { MsPass::Hold } else { MsPass::Off };
            let (draws, switches) = self.record_runs(
                &mut encoder,
                dest,
                scene_pass,
                before,
                load,
                hold,
                &mut space,
            );
            self.times.draw_calls += draws;
            self.times.pipeline_switches += switches;
            let (scene_depth_tex, scene_depth_view) = match (&self.scene, scene_pass) {
                (Some(t), true) => (&t.depth_tex, &t.depth_view),
                _ => (&self.depth_tex, &self.depth_view),
            };
            let (src, dst) = match (&self.msaa_targets, &self.water.ms, ms) {
                (Some(t), Some(w), true) => (&t.depth_tex, &w.depth_copy),
                _ => (scene_depth_tex, &self.water.depth_copy),
            };
            if self.webgl2 {
                // GL can't copy a depth attachment: draw it over.
                let blit = self
                    .depth_blit
                    .get_or_insert_with(|| depth_blit::DepthBlit::new(&self.device));
                let dst = dst.create_view(&wgpu::TextureViewDescriptor::default());
                blit.copy(&self.device, &mut encoder, scene_depth_view, &dst);
            } else {
                // Depth copies are whole textures (WebGPU has no partial
                // ones): under dynamic resolution, its allocated extent.
                encoder.copy_texture_to_texture(
                    src.as_image_copy(),
                    dst.as_image_copy(),
                    src.size(),
                );
            }
            load = (wgpu::LoadOp::Load, wgpu::LoadOp::Load);
            first_part = after;
        }
        let end = if ms {
            MsPass::Resolve {
                keep_depth: (ao.is_some() || map.is_some() || atmos.is_some()) && split.is_some(),
            }
        } else {
            MsPass::Off
        };
        let (draws, switches) = self.record_runs(
            &mut encoder,
            dest,
            scene_pass,
            first_part,
            load,
            end,
            &mut space,
        );
        self.times.draw_calls += draws;
        self.times.pipeline_switches += switches;
        if let (Some(mut params), Some(_)) = (map, split) {
            // A scene of linear light: read here, written there.
            let turned = match &mut self.scene {
                Some(t) if linear_scene => Some(t.turn(&self.device)),
                _ => None,
            };
            let under = turned.as_ref().map(|(from, _)| from);
            let (color, scene_depth) = match (&self.scene, scene_pass) {
                (Some(t), true) => (&t.color_view, &t.depth_view),
                _ => (&self.offscreen_view, &self.depth_view),
            };
            params.size = if scene_pass {
                self.scene_size()
            } else {
                self.internal_size
            };
            let half = self.camera.fov_y * 0.5;
            params.focal = trino_core::math3d::cos(half) / trino_core::math3d::sin(half)
                * params.size.1 as f32
                * 0.5;
            // With MSAA the composite reads the multisampled depth (its
            // first sample), as the AO does; into an HDR scene, its twin.
            let hdr = scene_pass && self.scene.as_ref().is_some_and(|t| post::is_hdr(t.format));
            let (pass, depth) = match (&self.msaa_targets, ms) {
                (Some(t), true) if hdr => (
                    &mut self.hdr_sets[1].as_mut().expect("prepare_post").map,
                    &t.depth,
                ),
                (Some(t), true) => (
                    self.shadow_map_ms.get_or_insert_with(|| {
                        shadow_map::MapPass::new(
                            &self.device,
                            &self.tex3d_bgl,
                            OFFSCREEN_FORMAT,
                            true,
                            false,
                        )
                    }),
                    &t.depth,
                ),
                _ if hdr => (
                    &mut self.hdr_sets[0].as_mut().expect("prepare_post").map,
                    scene_depth,
                ),
                _ => (
                    self.shadow_map.get_or_insert_with(|| {
                        shadow_map::MapPass::new(
                            &self.device,
                            &self.tex3d_bgl,
                            OFFSCREEN_FORMAT,
                            false,
                            self.webgl2,
                        )
                    }),
                    scene_depth,
                ),
            };
            let casters: [_; sun_casters::SLOTS] =
                core::array::from_fn(|i| self.sun_casters.draws(i, &self.tex3d));
            let mut zone = |e: &mut wgpu::CommandEncoder, label| {
                if let Some(z) = &mut zones {
                    z.mark(e, label);
                }
            };
            if params.cascades.is_some() {
                // (The one map's textures aren't read meanwhile.)
                pass.release();
                let (ms, format) = (ms, pass.format());
                if !self.cascade_maps.iter().any(|c| c.is_for(ms, format)) {
                    let _pipes = pipes::scope(&self.pipe_entry);
                    self.cascade_maps.push(shadow_map::CascadeMap::new(
                        &self.device,
                        ms,
                        self.webgl2 && !ms,
                        format,
                    ));
                }
            }
            self.times.upload_bytes += match (&params.cascades, &mut self.cascade_atlas) {
                (Some(frame), Some(atlas)) => {
                    let drawn = atlas.encode(&self.queue, &mut encoder, frame, &casters, &mut zone);
                    let map = atlas.view().expect("ensured by the plan");
                    let composite = (self.cascade_maps.iter_mut())
                        .find(|c| c.is_for(ms, pass.format()))
                        .expect("made above");
                    drawn
                        + composite.apply(
                            &self.device,
                            &self.queue,
                            &mut encoder,
                            frame,
                            map,
                            depth,
                            color,
                            under,
                            &params,
                            &mut zone,
                        )
                }
                _ => {
                    for c in &mut self.cascade_maps {
                        c.invalidate();
                    }
                    pass.encode(
                        &self.device,
                        &self.queue,
                        &mut encoder,
                        &casters[0],
                        depth,
                        color,
                        under,
                        &params,
                        &mut zone,
                    )
                }
            };
            self.times.shadow_maps += 1;
        }
        if let (Some((settings, mask)), Some(_)) = (ao, split) {
            let (w, h) = if scene_pass {
                self.scene_size()
            } else {
                self.internal_size
            };
            let params = self.ao_uniform(settings, mask, (w, h));
            let (color, scene_depth) = match (&self.scene, scene_pass) {
                (Some(t), true) => (&t.color_view, &t.depth_view),
                _ => (&self.offscreen_view, &self.depth_view),
            };
            // With MSAA the occlusion reads the multisampled depth (its
            // first sample); its own pass, as its bind groups hold the view.
            // Into an HDR scene, its twin.
            let hdr = scene_pass && self.scene.as_ref().is_some_and(|t| post::is_hdr(t.format));
            let (pass, depth) = match (&self.msaa_targets, ms) {
                (Some(t), true) if hdr => (
                    &mut self.hdr_sets[1].as_mut().expect("prepare_post").ao,
                    &t.depth,
                ),
                _ if hdr => (
                    &mut self.hdr_sets[0].as_mut().expect("prepare_post").ao,
                    scene_depth,
                ),
                (Some(t), true) => (
                    self.ao_pass_ms.get_or_insert_with(|| {
                        ao::AoPass::new(&self.device, OFFSCREEN_FORMAT, true, false)
                    }),
                    &t.depth,
                ),
                _ => (
                    self.ao_pass.get_or_insert_with(|| {
                        ao::AoPass::new(&self.device, OFFSCREEN_FORMAT, false, self.webgl2)
                    }),
                    scene_depth,
                ),
            };
            self.times.upload_bytes += pass.encode(
                &self.device,
                &self.queue,
                &mut encoder,
                &mut self.ao_copy,
                depth,
                color,
                linear_scene,
                &params,
                &mut |e, label| {
                    if let Some(z) = &mut zones {
                        z.mark(e, label);
                    }
                },
            );
            self.times.ao_passes += 1;
        }
        if let (Some(air), Some(_)) = (atmos, split) {
            let params = self.atmos_uniform(air, scene_pass);
            // A scene of linear light: read here, written there.
            let turned = match &mut self.scene {
                Some(t) if linear_scene => Some(t.turn(&self.device)),
                _ => None,
            };
            let under = turned.as_ref().map(|(from, _)| from);
            let (color, scene_depth) = match (&self.scene, scene_pass) {
                (Some(t), true) => (&t.color_view, &t.depth_view),
                _ => (&self.offscreen_view, &self.depth_view),
            };
            // With MSAA it reads the multisampled depth (its first sample),
            // as the AO does; into an HDR scene, its HDR pass.
            let depth = match (&self.msaa_targets, ms) {
                (Some(t), true) => &t.depth,
                _ => scene_depth,
            };
            let hdr = self.scene_is_hdr(scene_pass);
            let format = if hdr { self.float } else { OFFSCREEN_FORMAT };
            let pass = self.atmos_passes[atmos_slot(hdr, ms)].get_or_insert_with(|| {
                atmosphere::AtmosPass::new(&self.device, format, ms, self.webgl2, self.hdr_ok)
            });
            let work = pass.encode(
                &self.device,
                &self.queue,
                &mut encoder,
                depth,
                color,
                under,
                &params,
                |e, label| {
                    if let Some(z) = &mut zones {
                        z.mark(e, label);
                    }
                },
            );
            self.times.upload_bytes += work.upload;
            self.times.atmospheres += 1;
            self.times.sun_shafts += work.shafts as u32;
        }
        if let (true, Some((settings, bloom_only))) = (scene_pass, post_frame) {
            // The post stack: bloom, then the composite onto the picture
            // (it upscales a scaled scene too).
            let bloom_cap = self.bloom_cap();
            let speed = self.frame_speed_blur(bloom_only);
            let lut = settings.grading.and_then(|id| self.luts.get(&id));
            let lut_b = settings.grading_to.and_then(|id| self.luts.get(&id));
            let float = self.hdr_ok.then_some(self.float);
            let pass = self
                .post_pass
                .get_or_insert_with(|| post::PostPass::new(&self.device, float));
            if let Some(scene) = &self.scene {
                let (sharpen, out) = (self.quality.sharpen, self.internal_size);
                let two = post::sharpens(scene.size.0, out.0, sharpen, bloom_only);
                let scaled = two.then(|| {
                    self.post_scaled
                        .get_or_insert_with(|| post::ScaledPass::new(&self.device))
                });
                let work = pass.encode(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &post::PostFrame {
                        scene,
                        linear: linear_scene,
                        dst: (&self.offscreen_view, self.internal_size),
                        settings: &settings,
                        bloom_only,
                        bloom_cap,
                        lut,
                        lut_b,
                        sharpen: self.quality.sharpen,
                        seed: self.post_seed,
                        speed,
                    },
                    scaled,
                    &mut |e, label| {
                        if let Some(z) = &mut zones {
                            z.mark(e, label);
                        }
                    },
                );
                self.post_seed = self.post_seed.wrapping_add(1);
                self.times.post_passes += 1;
                self.times.bloom_levels = work.bloom_levels;
                self.times.speed_blurs += work.speed_blur as u32;
                self.times.tone_passes += work.toned as u32;
                self.times.upload_bytes += work.upload;
            }
        } else if scene_pass {
            if let Some(z) = &mut zones {
                z.mark(&mut encoder, "upscale");
            }
            // The scaled 3D onto the picture: bilinear, sharpened below 1.
            let up = self
                .upscale
                .get_or_insert_with(|| upscale::Upscale::new(&self.device));
            if let Some(scene) = &mut self.scene {
                self.times.upload_bytes += up.encode(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    scene,
                    (&self.offscreen_view, self.internal_size),
                    self.quality.sharpen,
                );
                self.times.upscales += 1;
            }
        }
        if let Some(end) = split.filter(|_| view) {
            // (All of the 3D: `first_part` is what follows the depth's copy.)
            self.draw_view(&mut encoder, &segments[..end], ao.map(|(a, _)| a));
        }
        self.view.forget();
        if split.is_some() && !rest.is_empty() {
            if let Some(z) = &mut zones {
                z.mark(&mut encoder, "2d");
            }
            // The rest is 2D (no depth test): with MSAA it draws
            // single-sampled over the resolved, occluded frame, and a
            // scaled frame's picture has no depth of its own yet.
            let depth_load = if ms || scene_pass {
                wgpu::LoadOp::Clear(1.0)
            } else {
                wgpu::LoadOp::Load
            };
            let (draws, switches) = self.record_runs(
                &mut encoder,
                dest,
                false,
                rest,
                (wgpu::LoadOp::Load, depth_load),
                MsPass::Off,
                &mut space,
            );
            self.times.draw_calls += draws;
            self.times.pipeline_switches += switches;
        }

        // N64 Video Interface: dedither the finished 16-bit frame, then put
        // it back where every consumer (window blit, editor, readback)
        // reads it.
        if self.n64_look && self.vi_dedither && !second && !self.view.covers() {
            if let Some(z) = &mut zones {
                z.mark(&mut encoder, "vi");
            }
            let vi_tex = self
                .vi_tex
                .get_or_insert_with(|| create_vi_target(&self.device, self.internal_size));
            let vi_view = vi_tex.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("trino-vi-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &vi_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.vi_pipeline);
                pass.set_bind_group(0, &self.blit_bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            encoder.copy_texture_to_texture(
                vi_tex.as_image_copy(),
                self.offscreen_tex.as_image_copy(),
                wgpu::Extent3d {
                    width: self.internal_size.0,
                    height: self.internal_size.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        // The players' correction filter (issue #64), over the whole
        // picture (the HUD too), before the simulation view.
        let fix = if second {
            trino_core::CvdMode::Off
        } else {
            self.frame_cvd_filter()
        };
        if fix != trino_core::CvdMode::Off {
            if let Some(z) = &mut zones {
                z.mark(&mut encoder, "cvd filter");
            }
            self.warm_wait(precompile::JobKind::Cvd(fix, CvdKind::Correct));
            self.cvd
                .get_or_insert_with(|| cvd::CvdPass::new(&self.device))
                .encode(
                    &self.device,
                    &mut encoder,
                    &self.offscreen_tex,
                    &self.offscreen_view,
                    self.internal_size,
                    fix,
                    CvdKind::Correct,
                    0,
                );
        }
        // The color-vision simulation view, last: what the frame looks like
        // to the viewer it simulates (a target is seen through the screen
        // that shows it).
        if self.cvd_view != trino_core::CvdMode::Off && !matches!(dest, Dest::Target(_)) {
            if let Some(z) = &mut zones {
                z.mark(&mut encoder, "cvd view");
            }
            let (tex, view, size) = match (second, &self.second) {
                (true, Some(s)) => (&s.tex, &s.view, s.size),
                _ => (
                    &self.offscreen_tex,
                    &self.offscreen_view,
                    self.internal_size,
                ),
            };
            self.cvd
                .get_or_insert_with(|| cvd::CvdPass::new(&self.device))
                .encode(
                    &self.device,
                    &mut encoder,
                    tex,
                    view,
                    size,
                    self.cvd_view,
                    CvdKind::Simulate,
                    second as usize,
                );
        }
        if let (true, Some(t)) = (timed, &mut self.gpu_timer) {
            t.end(&mut encoder);
        }
        if let Some(z) = &mut zones {
            z.end(&mut encoder);
        }
        let submit = trino_core::trace::Zone::begin("queue submit");
        self.queue.submit([encoder.finish()]);
        submit.end();
        if let (true, Some(t)) = (timed, &mut self.gpu_timer) {
            t.submitted();
        }
        if let Some(mut z) = zones {
            z.submitted();
            self.gpu_zones = Some(z);
        }
    }

    /// How a target's draws reach linear light (`hdr`: the post stack's
    /// float scene).
    fn blend_route(&self, hdr: bool) -> blend::Route {
        if self.view_formats && !hdr && !self.blend_copies {
            blend::Route::View
        } else {
            blend::Route::Copy
        }
    }

    /// The color a pass of `dest` draws into: the multisampled one, the
    /// scaled 3D's, or the picture.
    fn pass_color(&self, dest: Dest, scene: bool, ms: bool) -> Option<wgpu::TextureView> {
        Some(match (dest, &self.msaa_targets, &self.scene) {
            (Dest::Target(id), _, _) => self.targets.get(&id)?.view.clone(),
            (Dest::Second, _, _) => self.second.as_ref()?.view.clone(),
            (Dest::Main, Some(t), _) if ms => t.color.clone(),
            (Dest::Main, _, Some(t)) if scene => t.color_view.clone(),
            _ => self.offscreen_view.clone(),
        })
    }

    /// Build the twins `segments` need and don't have yet, for a target of
    /// this format and sample count.
    fn ensure_blend(&mut self, segments: &[Segment], hdr: bool, ms: bool, route: blend::Route) {
        let _pipes = pipes::scope(&self.pipe_entry);
        let any = |f: fn(&Segment) -> bool| segments.iter().any(f);
        let meshes = any(|s| matches!(s, Segment::Meshes { .. }));
        let source = self.gpu.as_ref().filter(|_| meshes).map(|g| g.ms_source());
        let lit = !self.linear_sets.is_empty();
        let shadows = any(|s| {
            matches!(
                s,
                Segment::Tris {
                    kind: TriKind::Shadow | TriKind::ShadowMark | TriKind::ShadowApply,
                    ..
                }
            )
        });
        let linear = (self.linear_gpu.as_ref())
            .filter(|_| lit)
            .map(|g| (g.source(), g.terms, g.maps()));
        let needs = blend::Needs {
            hdr,
            ms,
            route,
            mesh: source.as_ref(),
            linear: linear.as_ref().map(|(s, terms, maps)| (s, *terms, *maps)),
            shadows: shadows && hdr,
        };
        for part in self.ensure_blend_gpu().missing(&needs) {
            self.warm_wait(precompile::JobKind::Blend(part, hdr, ms));
        }
        let gpu = self.blend_gpu.as_mut().expect("just made");
        gpu.ensure(&self.device, needs);
    }

    /// [`record_segments`](Self::record_segments), a pass per stretch that
    /// blends in one space (`blend.rs`). Without a linear draw: that one
    /// pass, as it always was. `space`: the space the frame is in, carried
    /// from part to part.
    ///
    /// The clear and the multisampled resolve stay in encoded passes: the
    /// picture's opaque pixels and its edges are the same with and without
    /// linear blending.
    ///
    /// The post stack's scene under `LinearBlend::scene` is the exception
    /// ([`linear_scene`](Self::linear_scene)): one pass, all of it linear.
    #[allow(clippy::too_many_arguments)]
    fn record_runs(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        dest: Dest,
        scene: bool,
        segments: &[Segment],
        load: (wgpu::LoadOp<wgpu::Color>, wgpu::LoadOp<f32>),
        ms: MsPass,
        space: &mut bool,
    ) -> (u32, u32) {
        let no_alpha = dest == Dest::Main
            && scene
            && (self.scene.as_ref()).is_some_and(|t| t.format == post::PACKED_FORMAT);
        if !no_alpha || !once::any(segments) {
            return self.record_spaces(encoder, dest, scene, segments, load, ms, space, None);
        }
        // What the scene's alpha would draw once per pixel: each group in a
        // layer, the scene's pass cut around it (`once.rs`).
        let msaa = ms != MsPass::Off && self.msaa_targets.is_some() && self.ms_pipelines.is_some();
        let (mut draws, mut switches) = (0, 0);
        let mut load = load;
        let mut lead = None;
        for (before, group) in once::split(segments) {
            let mode = match group {
                Some(_) if ms != MsPass::Off => MsPass::Hold,
                _ => ms,
            };
            let over = lead.take();
            let (d, s) = self.record_spaces(
                encoder,
                dest,
                scene,
                before,
                load,
                mode,
                space,
                over.as_ref(),
            );
            (draws, switches) = (draws + d, switches + s);
            load = (wgpu::LoadOp::Load, wgpu::LoadOp::Load);
            if let Some((kind, group)) = group {
                let linear = self.linear_scene(scene) || *space;
                batch::spaces(group, space);
                let (d, view) = self.record_layer(encoder, kind, group, msaa);
                draws += d;
                let set = self.hdr_sets[msaa as usize].as_ref();
                lead = set
                    .and_then(|h| h.layer.as_ref())
                    .map(|p| (linear, p.composite(&self.device, kind, linear, &view)));
                self.times.once_layers += 1;
            }
        }
        (draws, switches)
    }

    /// A pass that draws `group` into the layer's texture, under the
    /// scene's depth. Returns its draw calls and the texture.
    fn record_layer(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        kind: once::LayerKind,
        group: &[Segment],
        msaa: bool,
    ) -> (u32, wgpu::TextureView) {
        let extent = self.scene_extent();
        if !self.layer.as_ref().is_some_and(|l| l.fits(extent, msaa)) {
            let _pipes = pipes::scope(&self.pipe_entry);
            self.layer = Some(once::LayerTarget::new(&self.device, extent, msaa));
        }
        let target = self.layer.as_mut().expect("just made");
        target.idle = 0;
        let view = target.view.clone();
        let set = self.hdr_sets[msaa as usize].as_ref();
        let (Some(scene), Some(pipes)) = (&self.scene, set.and_then(|h| h.layer.as_ref())) else {
            return (0, view);
        };
        let depth = match &self.msaa_targets {
            Some(t) if msaa => &t.depth,
            _ => &scene.depth_view,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("trino-layer-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if scene.size != scene.extent {
            let (w, h) = scene.size;
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        }
        pass.set_bind_group(0, &self.globals_bg, &[]);
        let mut draws = 0;
        match kind {
            once::LayerKind::Shadow => {
                pass.set_pipeline(&pipes.shadow);
                pass.set_vertex_buffer(0, self.tri_buf.slice(..));
                pass.set_bind_group(1, &self.white_bg, &[]);
            }
            once::LayerKind::Text => {
                pass.set_pipeline(&pipes.text);
                pass.set_vertex_buffer(0, self.instance_buf.slice(..));
            }
        }
        for segment in group {
            match segment {
                Segment::Tris {
                    first,
                    count,
                    kind: TriKind::ShadowMark,
                    ..
                } => {
                    pass.draw(*first..*first + *count, 0..1);
                    draws += 1;
                }
                Segment::Sprites {
                    sprite,
                    instances,
                    clip,
                    mode: SpriteMode::FadeMark,
                    ..
                } => {
                    let area = batch::scissor_pixels(*clip, self.internal_size, scene.size);
                    let (Some(entry), Some((x, y, w, h))) = (self.sprites.get(sprite), area) else {
                        continue;
                    };
                    pass.set_scissor_rect(x, y, w, h);
                    pass.set_bind_group(1, &entry.bind_group, &[]);
                    pass.draw(0..4, instances.clone());
                    draws += 1;
                }
                _ => {}
            }
        }
        drop(pass);
        (draws, view)
    }

    /// The passes of one stretch, as [`record_runs`](Self::record_runs)
    /// says. `lead`: a layer to put over the scene first, and whether it
    /// mixes in linear light.
    #[allow(clippy::too_many_arguments)]
    fn record_spaces(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        dest: Dest,
        scene: bool,
        segments: &[Segment],
        load: (wgpu::LoadOp<wgpu::Color>, wgpu::LoadOp<f32>),
        ms: MsPass,
        space: &mut bool,
        lead: Option<&(bool, FullDraw)>,
    ) -> (u32, u32) {
        let mut runs = batch::spaces(segments, space);
        let msaa = ms != MsPass::Off && self.msaa_targets.is_some() && self.ms_pipelines.is_some();
        let over = lead.map(|(_, draw)| draw);
        if !self.toons.is_empty() {
            let hdr = dest == Dest::Main && self.scene_is_hdr(scene);
            let whole = dest == Dest::Main && self.linear_scene(scene);
            for (linear, run) in &runs {
                self.ensure_toon(run, hdr, msaa, whole || *linear);
            }
        }
        // (A palette's draws are that family too, with no layers' set.)
        if !self.surfaces.is_empty() || !self.palettes.is_empty() {
            let hdr = dest == Dest::Main && self.scene_is_hdr(scene);
            let whole = dest == Dest::Main && self.linear_scene(scene);
            for (linear, run) in &runs {
                self.ensure_surface(run, hdr, msaa, whole || *linear);
            }
        }
        if dest == Dest::Main && self.linear_scene(scene) {
            let Some(color) = self.pass_color(dest, scene, msaa) else {
                return (0, 0);
            };
            self.ensure_blend(segments, true, msaa, blend::Route::View);
            self.times.linear_blend_passes += 1;
            let target = Some(&color);
            return self.record_segments(
                encoder,
                dest,
                scene,
                segments,
                load,
                ms,
                target,
                [None, over],
            );
        }
        // The layer goes over it in the space its draws were in.
        if let Some((linear, _)) = lead
            && runs.first().is_none_or(|r| r.0 != *linear)
        {
            runs.insert(0, (*linear, &[]));
        }
        if !runs.iter().any(|(linear, _)| *linear) {
            return self.record_segments(
                encoder,
                dest,
                scene,
                segments,
                load,
                ms,
                None,
                [None, over],
            );
        }
        let hdr = dest == Dest::Main && self.scene_is_hdr(scene);
        let route = self.blend_route(hdr);
        let Some(color) = self.pass_color(dest, scene, msaa) else {
            return (0, 0);
        };
        self.ensure_blend(segments, hdr, msaa, route);
        let gpu = self.blend_gpu.as_mut().expect("just built");
        let target = match route {
            blend::Route::View => color.texture().create_view(&wgpu::TextureViewDescriptor {
                format: Some(blend::SRGB_FORMAT),
                ..Default::default()
            }),
            blend::Route::Copy => {
                let size = color.texture().size();
                gpu.between(&self.device, (size.width, size.height), hdr, msaa)
            }
        };
        let (into, back) = match route {
            blend::Route::View => (None, None),
            blend::Route::Copy => (
                gpu.copy(&self.device, &color, (hdr, msaa), false),
                gpu.copy(&self.device, &target, (hdr, msaa), true),
            ),
        };
        // The passes: a linear one never clears nor resolves, and what it
        // drew in a copy goes back before anything else reads the picture.
        let mut steps: Vec<(bool, &[Segment])> = Vec::with_capacity(runs.len() + 2);
        if runs[0].0 && matches!(load.0, wgpu::LoadOp::Clear(_)) {
            steps.push((false, &[]));
        }
        steps.extend(runs);
        let resolves = matches!(ms, MsPass::Resolve { .. });
        if steps.last().is_some_and(|s| s.0) && (resolves || route == blend::Route::Copy) {
            steps.push((false, &[]));
        }
        let (mut draws, mut switches) = (0, 0);
        let last = steps.len() - 1;
        for (i, &(linear, segments)) in steps.iter().enumerate() {
            let after_linear = i > 0 && steps[i - 1].0;
            let copy = if linear && !after_linear {
                into.as_ref()
            } else if !linear && after_linear {
                back.as_ref()
            } else {
                None
            };
            let color_load = match (i, copy) {
                // Every pixel of the pass is written by the copy.
                (_, Some(_)) => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                (0, None) => load.0,
                _ => wgpu::LoadOp::Load,
            };
            let depth_load = if i == 0 { load.1 } else { wgpu::LoadOp::Load };
            let mode = if i == last || ms == MsPass::Off {
                ms
            } else {
                MsPass::Hold
            };
            let (d, s) = self.record_segments(
                encoder,
                dest,
                scene,
                segments,
                (color_load, depth_load),
                mode,
                linear.then_some(&target),
                [copy, over.filter(|_| i == 0)],
            );
            draws += d;
            switches += s;
            self.times.linear_blend_passes += linear as u32;
            self.times.linear_blend_copies += copy.is_some() as u32;
        }
        (draws, switches)
    }

    /// One render pass over `segments` into the main target (or the
    /// second screen's, or with `scene` the scaled 3D's), loading or
    /// clearing color and depth. Returns the GPU draw calls and the
    /// pipeline changes between them. `linear`: the target whose blender
    /// works in linear light, drawn into in place of that color by the
    /// pipelines' twins; `first`: full-screen draws before the
    /// segments (a copy of the picture, a layer over it).
    #[allow(clippy::too_many_arguments)]
    fn record_segments(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        dest: Dest,
        scene: bool,
        segments: &[Segment],
        (color_load, depth_load): (wgpu::LoadOp<wgpu::Color>, wgpu::LoadOp<f32>),
        ms: MsPass,
        linear_target: Option<&wgpu::TextureView>,
        first: [Option<&FullDraw>; 2],
    ) -> (u32, u32) {
        let second = dest != Dest::Main;
        let (color_view, depth_view, globals_bg) = match (dest, &self.second, &self.scene) {
            (Dest::Target(id), _, _) => match self.targets.get(&id) {
                Some(t) => (&t.view, &t.depth_view, &t.globals_bg),
                None => return (0, 0),
            },
            (Dest::Second, Some(sc), _) => (&sc.view, &sc.depth_view, &sc.globals_bg),
            (Dest::Main, _, Some(t)) if scene => (&t.color_view, &t.depth_view, &self.globals_bg),
            _ => (&self.offscreen_view, &self.depth_view, &self.globals_bg),
        };
        // Multisampled: draw into the MSAA targets, resolve the color into
        // the offscreen one at the end of the scene. Nothing is written
        // back but the depth the AO pass reads, unless the scene goes on in
        // another pass (`Hold`: the per-pixel water's depth copy).
        let ms = match (&self.msaa_targets, &self.ms_pipelines, ms) {
            (_, _, MsPass::Off) => None,
            (Some(t), Some(p), mode) => Some((t, p, mode)),
            _ => None,
        };
        let keep = |on: bool| {
            if on {
                wgpu::StoreOp::Store
            } else {
                wgpu::StoreOp::Discard
            }
        };
        let (pass_color, pass_resolve, pass_depth, color_store, depth_store) = match ms {
            Some((t, _, MsPass::Hold)) => (&t.color, None, &t.depth, keep(true), keep(true)),
            Some((t, _, mode)) => (
                &t.color,
                Some(color_view),
                &t.depth,
                keep(false),
                keep(mode == MsPass::Resolve { keep_depth: true }),
            ),
            None => (
                color_view,
                None,
                depth_view,
                wgpu::StoreOp::Store,
                wgpu::StoreOp::Store,
            ),
        };
        // The post stack's HDR scene: every pipeline's twin (issue #64).
        let hdr = !second && scene && self.scene.as_ref().is_some_and(|t| post::is_hdr(t.format));
        let hdr_set = if hdr {
            self.hdr_sets[ms.is_some() as usize].as_deref()
        } else {
            None
        };
        let pass_color = linear_target.unwrap_or(pass_color);
        // The twins of everything that blends (`blend.rs`).
        let twins = linear_target
            .and(self.blend_gpu.as_ref())
            .map(|g| g.set(hdr, ms.is_some()));
        let shadow_pipes = match (hdr_set, ms) {
            _ if let Some(t) = twins => t.shadow.as_ref(),
            (Some(h), _) => Some(&h.shadow),
            (None, Some(_)) => self.shadow_pipes_ms.as_ref(),
            (None, None) => self.shadow_pipes.as_ref(),
        };
        let pipes = match (hdr_set, ms) {
            _ if let Some(t) = twins => &t.base().scene,
            (Some(h), _) => &h.scene,
            (None, Some((_, p, _))) => p,
            (None, None) => &self.scene_pipes,
        };
        let linear = self.linear_gpu.as_ref().and_then(|g| {
            let terms = g.terms;
            let pipes = match twins {
                Some(t) => t.linear[g.maps().index()][terms as usize].as_ref()?,
                None => g.pipes(linear::Variant {
                    terms,
                    maps: g.maps(),
                    hdr,
                    ms: ms.is_some(),
                })?,
            };
            Some((pipes, &g.bg))
        });
        let toon = |linear| {
            self.toon_gpu.as_ref()?.pipes(toon::Variant {
                linear,
                blend: linear_target.is_some(),
                hdr,
                ms: ms.is_some(),
            })
        };
        let toon_base = toon(None);
        let toon_linear =
            (self.linear_gpu.as_ref()).and_then(|g| Some((toon(Some(g.maps()))?, &g.bg)));
        // The draws with maps, grounds and palettes, in the base tier and in
        // the linear one, by relief.
        let maps = |fill, linear, relief| {
            self.surface_gpu.as_ref()?.pipes(surface::Variant {
                fill,
                linear,
                blend: linear_target.is_some(),
                hdr,
                ms: ms.is_some(),
                relief,
            })
        };
        let rung = self.linear_gpu.as_ref().map(|g| Some((g.terms, g.maps())));
        let maps = surface::Fill::ALL.map(|fill| {
            let tiers = [
                surface::Relief::ALL.map(|relief| maps(fill, None, relief)),
                surface::Relief::ALL.map(|relief| rung.and_then(|r| maps(fill, r, relief))),
            ];
            // (A march or depth pipeline on its way: `ensure_surface`.)
            tiers.map(|[flat, march, deep, plain]| {
                let march = march.or(flat);
                // (A march draws the plain one's picture.)
                [flat, march, deep.or(march), plain.or(march)]
            })
        });
        let mut draws = 0;
        // Pipeline changes: the kind each segment binds (sprites, plain,
        // clamped, lit, water, GPU T&L), counted when it differs.
        let (mut last, mut switches) = (u8::MAX, 0u32);
        let mut bind = |kind: u8| {
            if kind != last {
                switches += (last != u8::MAX) as u32;
                last = kind;
            }
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("trino-sprite-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: pass_color,
                resolve_target: pass_resolve,
                ops: wgpu::Operations {
                    load: color_load,
                    store: color_store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: pass_depth,
                depth_ops: Some(wgpu::Operations {
                    load: depth_load,
                    store: depth_store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let (false, Some(t), true) = (second, &self.scene, scene) {
            // The drawn corner of targets kept for dynamic resolution's range.
            if t.size != t.extent {
                pass.set_viewport(0.0, 0.0, t.size.0 as f32, t.size.1 as f32, 0.0, 1.0);
            }
        }
        for (pipeline, from) in first.into_iter().flatten() {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, from, &[]);
            pass.draw(0..3, 0..1);
            draws += 1;
        }
        pass.set_bind_group(0, globals_bg, &[]);
        // The screen's pixels and the pass's (they differ under a render
        // scale), for the 2D draws' scissors.
        let (logical, physical) = match (dest, &self.second, &self.scene) {
            (Dest::Target(id), _, _) => self
                .targets
                .get(&id)
                .map_or((self.internal_size, self.internal_size), |t| {
                    (t.size, t.size)
                }),
            (Dest::Second, Some(sc), _) => (sc.size, sc.size),
            (Dest::Main, _, Some(t)) if scene => (self.internal_size, t.size),
            _ => (self.internal_size, self.internal_size),
        };
        // The scissor the pass is under: none at its start.
        let mut clipped: batch::Clip = [0; 4];
        let mut is_clipped = false;
        for segment in segments {
            let clip = match segment {
                Segment::Sprites { clip, .. } | Segment::Triangles2d { clip, .. } => *clip,
                Segment::Tris { .. } | Segment::Meshes { .. } => None,
                Segment::Space(_) => continue,
            };
            if clip != is_clipped.then_some(clipped) {
                let Some((x, y, w, h)) = batch::scissor_pixels(clip, logical, physical) else {
                    continue;
                };
                pass.set_scissor_rect(x, y, w, h);
                is_clipped = clip.is_some();
                clipped = clip.unwrap_or_default();
            }
            match segment {
                Segment::Sprites {
                    sprite,
                    instances,
                    mode,
                    bilinear,
                    ..
                } => {
                    if let Some(entry) = self.sprites.get(sprite) {
                        pass.set_pipeline(pipes.get(match mode {
                            SpriteMode::Blend => 0,
                            SpriteMode::FadeMark => 11,
                            SpriteMode::FadePaint => 12,
                        }));
                        bind(0);
                        pass.set_vertex_buffer(0, self.instance_buf.slice(..));
                        let group = if *bilinear {
                            entry.bilinear.get_or_init(|| {
                                create_blit_bind_group(
                                    &self.device,
                                    &self.sprite_bgl,
                                    &entry.view,
                                    &self.clamp_linear,
                                )
                            })
                        } else {
                            &entry.bind_group
                        };
                        pass.set_bind_group(1, group, &[]);
                        pass.draw(0..4, instances.clone());
                        draws += 1;
                    }
                }
                Segment::Triangles2d {
                    first,
                    count,
                    sprite,
                    ..
                } => {
                    if let (Some(entry), Some(buf)) = (self.sprites.get(sprite), &self.tri2d_buf) {
                        pass.set_pipeline(pipes.get(10));
                        bind(15);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.set_bind_group(1, &entry.bind_group, &[]);
                        pass.draw(*first..*first + *count, 0..1);
                        draws += 1;
                    }
                }
                Segment::Tris {
                    first,
                    count,
                    texture,
                    kind,
                } => {
                    let (pipeline, k) = match kind {
                        TriKind::Water => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            let (bg, mut water) = match (&self.water.ms, ms.is_some()) {
                                (Some(w), true) => (&w.bg, &w.pipes),
                                _ => (&self.water.bg, &self.water.pipes),
                            };
                            if let Some(h) = hdr_set {
                                water = &h.water;
                            }
                            if let Some(t) = twins {
                                water = &t.base().water;
                            }
                            pass.set_bind_group(3, bg, &[]);
                            // The second screen (3DS profile) is never the
                            // per-pixel tier.
                            let per_pixel = self.caps.water_tier == WaterTier::PerPixel && !second;
                            (water.get(usize::from(!per_pixel)), 4)
                        }
                        // One that reads a surface's maps: built by
                        // `ensure_surface` before the pass.
                        _ if let Some((linear, t)) =
                            kind.per_pixel().zip(texture.filter(|t| t.has_maps())) =>
                        {
                            let palette = t.palette != 0;
                            let (fill, relief) =
                                kind_of(&self.surfaces, &self.layer_sets, t.layers, palette);
                            let of = &maps[fill as usize][linear as usize];
                            let Some(p) = of[relief as usize] else {
                                continue;
                            };
                            match (kind.linear_block(), &self.linear_gpu) {
                                (Some(block), Some(g)) => {
                                    let at = [linear::block_offset(block)];
                                    pass.set_bind_group(2, &g.bg, &at);
                                }
                                _ => pass.set_bind_group(2, &self.lights_bg, &[]),
                            }
                            let slot = kind.surface_slot();
                            let key = surface::tri_key(fill, linear as usize, relief, slot);
                            (p.tri.get(slot), key)
                        }
                        TriKind::Lit => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            (pipes.get(3), 3)
                        }
                        TriKind::LitBlend => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            (pipes.get(6), 11)
                        }
                        TriKind::LitAdd => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            (pipes.get(9), 14)
                        }
                        TriKind::LitCut => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            (pipes.get(14), 20)
                        }
                        TriKind::LitMultiply => {
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            (pipes.get(16), 22)
                        }
                        TriKind::Linear(block)
                        | TriKind::LinearCut(block)
                        | TriKind::LinearBlend(block)
                        | TriKind::LinearAdd(block)
                        | TriKind::LinearMultiply(block) => {
                            // Built before the frame's passes.
                            let Some((p, sets)) = linear else {
                                continue;
                            };
                            pass.set_bind_group(2, sets, &[linear::block_offset(*block)]);
                            match kind {
                                TriKind::Linear(_) => (p.tri.get(0), 16),
                                TriKind::LinearBlend(_) => (p.tri.get(1), 17),
                                TriKind::LinearCut(_) => (p.tri.get(3), 23),
                                TriKind::LinearMultiply(_) => (p.tri.get(4), 24),
                                _ => (p.tri.get(2), 18),
                            }
                        }
                        TriKind::Toon
                        | TriKind::ToonCut
                        | TriKind::ToonBlend
                        | TriKind::ToonAdd
                        | TriKind::ToonMultiply => {
                            // Built by `ensure_toon` before the pass.
                            let Some(p) = toon_base else {
                                continue;
                            };
                            pass.set_bind_group(2, &self.lights_bg, &[]);
                            let slot = kind.toon_slot();
                            (p.tri.get(slot), 25 + slot as u8)
                        }
                        TriKind::ToonLinear(block)
                        | TriKind::ToonLinearCut(block)
                        | TriKind::ToonLinearBlend(block)
                        | TriKind::ToonLinearAdd(block)
                        | TriKind::ToonLinearMultiply(block) => {
                            let Some((p, sets)) = toon_linear else {
                                continue;
                            };
                            pass.set_bind_group(2, sets, &[linear::block_offset(*block)]);
                            let slot = kind.toon_slot();
                            (p.tri.get(slot), 30 + slot as u8)
                        }
                        TriKind::PlainAdd if texture.is_some_and(|t| t.wrap == TexWrap::Cutout) => {
                            (pipes.get(8), 13)
                        }
                        TriKind::PlainAdd => (pipes.get(7), 12),
                        TriKind::Plain if texture.is_some_and(|t| t.wrap == TexWrap::Cutout) => {
                            (pipes.get(2), 2)
                        }
                        TriKind::Plain => (pipes.get(1), 1),
                        TriKind::PlainBlend
                            if texture.is_some_and(|t| t.wrap == TexWrap::Cutout) =>
                        {
                            (pipes.get(5), 10)
                        }
                        TriKind::PlainBlend => (pipes.get(4), 9),
                        TriKind::PlainCut => (pipes.get(13), 19),
                        TriKind::PlainMultiply => (pipes.get(15), 21),
                        TriKind::Shadow | TriKind::ShadowMark | TriKind::ShadowApply => {
                            // Built by `ensure_shadow_pipes` before the
                            // frame's passes.
                            let Some(sp) = shadow_pipes else {
                                continue;
                            };
                            match kind {
                                TriKind::Shadow => (sp.blend(), 6),
                                TriKind::ShadowMark => (sp.mark(), 7),
                                _ => (sp.apply(), 8),
                            }
                        }
                    };
                    bind(k);
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, self.tri_buf.slice(..));
                    let bg = texture
                        .and_then(|t| self.tex3d.get(&t))
                        .unwrap_or(&self.white_bg);
                    pass.set_bind_group(1, bg, &[]);
                    pass.draw(*first..*first + *count, 0..1);
                    draws += 1;
                }
                Segment::Meshes { first, count, .. } => {
                    if let Some(g) = &self.gpu {
                        let texture = |t: Option<TexKey>| {
                            t.and_then(|t| self.tex3d.get(&t)).unwrap_or(&self.white_bg)
                        };
                        // The water sets and the depth copy of this pass's
                        // sample count (the screen-space water's).
                        let water_bg = match (&self.water.ms, ms.is_some()) {
                            (Some(w), true) => &w.bg,
                            _ => &self.water.bg,
                        };
                        bind(5);
                        draws += g.record(
                            &mut pass,
                            *first..first + count,
                            ms.is_some(),
                            hdr,
                            &texture,
                            &self.lights_bg,
                            water_bg,
                            linear.map(|(p, sets)| (&p.mesh, sets)),
                            twins.and_then(|t| t.mesh.as_ref()),
                            toon_base,
                            toon_linear,
                            maps,
                            &|t: TexKey| {
                                let palette = t.palette != 0;
                                kind_of(&self.surfaces, &self.layer_sets, t.layers, palette)
                            },
                        );
                    }
                }
                Segment::Space(_) => {}
            }
        }
        drop(pass);
        (draws, switches)
    }

    /// Whether a linear draw looks up the shadow maps: on the screen, not
    /// taken out by the game, and opaque unless the game asked for the
    /// translucent ones too.
    fn receives(&self, pass: gpu_tnl::MeshPass, params: &ModelParams) -> bool {
        (pass == gpu_tnl::MeshPass::Opaque || self.translucent_shadows)
            && !params.flags.no_shadow_receive()
            && self.target.is_none()
    }

    /// What `params` draw when they name a liquid (`None` when they do not):
    /// its params, ready for the paths any draw takes, and what those need of
    /// the liquid. Without its mask, or a light set to read the point with,
    /// it is the plain draw in its mean color (the latter is counted, and
    /// said once). `lamps`: one of the lamps reaches it
    /// ([`lamps_reach`](Self::lamps_reach)).
    fn liquid_draw(
        &mut self,
        params: &ModelParams,
        lamps: bool,
    ) -> Option<(ModelParams, Option<LiquidDraw>)> {
        params.layers.liquid()?;
        let Some(&l) = liquid_of(&self.liquids, params.layers.0).filter(|_| params.water.is_none())
        else {
            // Another renderer's id, or a water's (which wins).
            let plain = ModelParams {
                layers: trino_core::LayersId::NONE,
                ..*params
            };
            return Some((plain, None));
        };
        let unlit = params.shading == trino_core::Shading::Unlit;
        let shaded = self.sprites.contains_key(&l.mask.0)
            && self.profile.is_native()
            && self.caps.light_tier == LightTier::PerPixel;
        let locals = lamp_list(lamps, &self.locals);
        let linear = shaded
            && match self.linear.filter(|_| !unlit) {
                Some(light) => self
                    .linear_sets
                    .slot(linear::LinearKey::new(
                        &self.camera,
                        &self.light,
                        locals,
                        self.wetness,
                        &light,
                    ))
                    .is_some(),
                None => false,
            };
        let base = || lights::SetKey::new(&self.camera, &self.light, locals, self.wetness);
        if !(linear || shaded && self.light_sets.index(base()).is_some()) {
            if shaded {
                self.times.light_refused += 1;
                if !self.liquid_warned {
                    self.liquid_warned = true;
                    eprintln!(
                        "[trino] liquids: no lighting state left in a frame for a liquid, which \
                         is drawn plain, in its mean color. A state is a camera, a light, a lamp \
                         list and a wetness; liquids no lamp reaches share one."
                    );
                }
            }
            let flat = trino_core::LiquidSurface {
                liquid: l,
                tint: params.tint,
                emissive: params.emissive,
            }
            .flat(params);
            return Some((flat, None));
        }
        self.ensure_white_sprite();
        self.ensure_torn_sprite();
        let own = ModelParams {
            texture: None,
            detail: None,
            uv_scroll: trino_core::UvScroll::NONE,
            emissive: l.emissive(params.tint, params.emissive),
            ..*params
        };
        let draw = LiquidDraw {
            mask: l.mask,
            painted: l.painted,
            linear,
            tears: [l.tears(false), l.tears(true)],
            swell: Some(l.swell(self.water_state.time)).filter(|w| !w.is_flat()),
            lamps,
        };
        Some((own, Some(draw)))
    }

    /// [`TORN_SPRITE`], there from its first use on.
    fn ensure_torn_sprite(&mut self) {
        if !self.sprites.contains_key(&TORN_SPRITE.0) {
            self.upload_sprite(TORN_SPRITE, 1, 1, &[255; 4]);
            if let Some(e) = self.sprites.get_mut(&TORN_SPRITE.0) {
                (e.alpha, e.cutout) = (true, true);
            }
        }
    }

    /// `params` as the paths any draw takes read them: without a toon surface
    /// that shades nothing here (no ramp, an unlit draw, a water's), whether
    /// its bands apply, and any active inverted-hull outline `(id, outline)`.
    fn toon_parts(
        &mut self,
        params: ModelParams,
    ) -> (
        ModelParams,
        bool,
        Option<(trino_core::LayersId, trino_core::HullOutline)>,
    ) {
        if params.layers.toon().is_none() || params.water.is_some() || !self.profile.is_native() {
            let layers = if params.layers.toon().is_some() {
                trino_core::LayersId::NONE
            } else {
                params.layers
            };
            return (ModelParams { layers, ..params }, false, None);
        }
        let surface = toon_of(&self.toons, params.layers.0).copied();
        let ramp = surface.is_some_and(|t| t.ramp.is_some())
            && params.shading != trino_core::Shading::Unlit
            && self.caps.light_tier == LightTier::PerPixel;
        let outline = surface
            .and_then(|t| t.outline)
            // (The hull has no texture: it would draw a cut out card's whole
            // outline, not its picture's.)
            .filter(|o| o.px > 0.0 && self.caps.toon && self.alpha_cutoff.is_none())
            // (A hull can't be shared out: in a change of detail the level
            // that has more of the pixels draws it.)
            .filter(|_| self.fading.share().is_none_or(|s| s.leads()))
            .map(|o| (params.layers, o));
        if ramp || outline.is_some() {
            // (An untextured or outline draw binds it: the toon numbers go with
            // the texture's group.)
            self.ensure_white_sprite();
        }
        if ramp {
            (params, true, outline)
        } else {
            let layers = trino_core::LayersId::NONE;
            (ModelParams { layers, ..params }, false, outline)
        }
    }

    /// How much of the maps the quality draws.
    fn surface_level(&self) -> trino_core::SurfaceSetting {
        self.quality.surface.unwrap_or_default()
    }

    /// The slot of `set` in the renderer's table of layers, one per value.
    fn intern_layers(&mut self, set: &trino_core::SurfaceLayers) -> trino_core::LayersId {
        use trino_core::LayersId;
        if let Some(&k) = self.layer_slots.get(set) {
            return LayersId(k);
        }
        if self.layer_sets.len() >= LayersId::MAX {
            return LayersId::NONE;
        }
        self.layer_sets.push(*set);
        let k = self.layer_sets.len() as u16;
        self.layer_slots.insert(*set, k);
        LayersId(k)
    }

    /// The waterline a draw of the layers `id` names shows: a surface's
    /// whose layers wet, in a frame that has one.
    fn tide_of(&self, id: trino_core::LayersId, surface: bool) -> Option<f32> {
        let wets = surface && layer_set(&self.layer_sets, id.0).is_some_and(|l| l.wets);
        self.waterline.filter(|_| wets)
    }

    /// `params` as the paths any draw takes read them: where they name a
    /// surface with maps, its layers in its place, and the surface when this
    /// draw can shade with it. Not at the quality that leaves them out, nor
    /// unlit or as water; without a light set the caller drops it too.
    fn surface_parts(&mut self, params: ModelParams) -> (ModelParams, Option<SurfaceDraw>) {
        let id = params.layers;
        let Some(s) = id.surface() else {
            return (params, None);
        };
        if id == trino_core::LayersId::UNNAMED && self.caps.surface_maps && !self.unnamed_warned {
            self.unnamed_warned = true;
            eprintln!(
                "[trino] surface maps: a scene's node was drawn without the maps of its \
                 material: draw it by BakedScene::draw, draw_nodes_surfaced or \
                 EntityStore::spawn_surfaced, with the scene's surface_sets()."
            );
        }
        let set = self.surfaces.get(s);
        let layers = trino_core::LayersId(set.map_or(0, |s| s.layers));
        let orm = set.is_some_and(|s| self.sprites.contains_key(&s.set.maps.orm.0));
        // (A palette alone is no maps: its own draw reads it, `palette_of`.)
        // (A fourth slot, a projected one and the waterline are the surface
        // path's alone.)
        let extended = layer_set(&self.layer_sets, layers.0).is_some_and(|l| l.is_extended());
        let shades = set
            .is_some_and(|s| !s.set.maps.is_none() || s.set.parallax.is_some() || extended)
            && self.surface_level() != trino_core::SurfaceSetting::Off
            && params.water.is_none()
            && params.shading != trino_core::Shading::Unlit
            && self.caps.light_tier == LightTier::PerPixel;
        if shades {
            // (An untextured draw reads its maps too.)
            self.ensure_white_sprite();
        }
        let own = ModelParams { layers, ..params };
        (own, shades.then_some(SurfaceDraw { id, orm }))
    }

    /// Cached `TexKey` carrying the toon surface's `LayerUniform` (and current
    /// fog color) for an inverted-hull outline draw.
    fn outline_texkey(&mut self, toon_id: trino_core::LayersId) -> TexKey {
        let fog = Some(self.light.fog).filter(|f| f.enabled());
        let phase = self.layer_phases.toon(toon_id, fog.map(|f| f.color));
        let p = ModelParams {
            layers: toon_id,
            ..ModelParams::DEFAULT
        };
        toon_key(None, &p, self.tex_filter).scrolled(phase)
    }

    /// Whether `params` name a liquid that a lamp reaches in one of its
    /// copies `at`. Every liquid takes a light set, for the point it is at, and
    /// a set holds a lamp list: those far from every lamp ask with an empty
    /// one, so that they share theirs instead of taking one per list.
    fn lamps_reach<'a>(
        &self,
        model: ModelId,
        params: &ModelParams,
        mut at: impl Iterator<Item = &'a Mat34>,
    ) -> bool {
        if params.layers.liquid().is_none()
            || self.locals.is_empty()
            || params.shading == trino_core::Shading::Unlit
        {
            return false;
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return false;
        };
        let mesh = Mesh::from_layout(tmdl, layout).with_submesh(params.submesh);
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        let waves = liquid_of(&self.liquids, params.layers.0)
            .filter(|_| mesh.joint_count() == 0)
            .map_or(trino_core::water::WaveSet::FLAT, |l| {
                l.swell(self.water_state.time)
            });
        at.any(|m| {
            let mesh = swelling(mesh, &waves, m);
            lights::reach_mask(&mesh, m, self.locals.as_slice()) != 0
        })
    }

    /// One instanced GPU T&L draw of `model` (`draw_model_instances` on
    /// the GPU path): the copies' instances, the call's pose, texture and
    /// block of linear sets.
    fn draw_gpu_instances(
        &mut self,
        model: ModelId,
        params: &ModelParams,
        accepted: &[GpuInstanceOf],
        linear: Option<u8>,
        toon: bool,
        outline_key: Option<TexKey>,
    ) {
        if self.gpu.is_none() && self.gpu_tnl_active() {
            self.warm_wait(precompile::JobKind::GpuTnl);
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return;
        };
        let key = gpu_tnl::mesh_key(model.0, layout.submesh_slot(params.submesh));
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_submesh(params.submesh)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        let resident = self.gpu.as_ref().is_some_and(|g| g.has_mesh(key));
        if !resident && !(self.memory).admits(gpu_tnl::stream_bytes(&mesh), &mut self.times) {
            return;
        }
        let n = accepted.len() as u32;
        self.draw_report
            .gpu(model.0, n, (mesh.index_count / 3) as u32);
        self.frame_stats.models += n;
        self.frame_stats.tnl.instanced += n;
        self.frame_stats.tnl.pc_gpu_draws += n;
        self.frame_stats.tnl.pc_gpu_tris += n * (mesh.index_count / 3) as u32;
        if let Some(t) = mesh
            .texture_for(params)
            .filter(|t| self.sprites.contains_key(&t.0))
        {
            texture_budget(
                TextureBudget {
                    sprites: &self.sprites,
                    formats: &self.texture_formats,
                    caps: &self.caps,
                    strict: self.strict,
                    profile: self.profile,
                    stats: &mut self.frame_stats,
                },
                t,
                true,
            );
        }
        let screen = self.current_screen_size();
        let eye = self.eye_view();
        let ctx = tnl_context(
            &mut self.tnl_ctx,
            &self.camera,
            &self.light,
            screen,
            &[],
            eye,
        );
        let march_end = self.march_end(accepted[0].1);
        let _pipes = pipes::scope(&self.pipe_entry);
        let wind = self.wind_rows();
        let gpu = self.gpu.get_or_insert_with(|| {
            new_gpu_tnl(
                &self.device,
                [&self.globals_bgl, &self.tex3d_bgl, &self.water.groups[2]],
                self.webgl2,
            )
        });
        gpu.set_wind(wind);
        if !resident {
            let t0 = Instant::now();
            gpu.upload_mesh(&self.device, &self.queue, key, &mesh);
            self.times.mesh_up(&mesh, t0);
        }
        if self.msaa > 1 {
            gpu.ensure_ms(&self.device, self.msaa);
        }
        let insts: Vec<gpu_tnl::GpuInstance> = accepted.iter().map(|a| a.0).collect();
        gpu.draw(
            &ctx,
            gpu_tnl::DrawKey {
                model: key,
                mesh: &mesh,
                params,
                texture: accepted[0].1,
                paint: 0,
                lit: accepted[0].2,
                toon: toon && accepted[0].2,
                outline: false,
                linear,
                cutout: accepted[0].4,
                back_faces: self.back_faces,
                pass: accepted[0].3,
                view: self.view.note(),
                march_end,
            },
            &insts,
        );
        if let Some(okey) = outline_key {
            let outline_params = ModelParams {
                double_sided: false,
                blend: trino_core::Blend::Alpha,
                ..*params
            };
            gpu.draw(
                &ctx,
                gpu_tnl::DrawKey {
                    model: key,
                    mesh: &mesh,
                    params: &outline_params,
                    texture: Some(okey),
                    paint: 0,
                    lit: false,
                    toon: false,
                    outline: true,
                    linear: self.linear.is_some().then_some(0),
                    cutout: false,
                    back_faces: false,
                    pass: gpu_tnl::MeshPass::Opaque,
                    view: self.view.note(),
                    march_end: f32::INFINITY,
                },
                &insts,
            );
            self.frame_stats.tnl.pc_gpu_draws += n;
            self.frame_stats.tnl.pc_gpu_tris += n * (mesh.index_count / 3) as u32;
        }
    }

    /// Triangles the GPU T&L path submitted this frame (every copy's).
    fn pc_gpu_frame_tris(&self) -> u32 {
        self.frame_stats.tnl.pc_gpu_tris
    }

    /// The end of a frame: render what is left (the second screen is
    /// cleared even when nothing was drawn on it), then show it.
    fn flush(&mut self) {
        if self.screen == 1 {
            self.draw_commands(Dest::Second);
        } else {
            self.draw_commands(Dest::Main);
            if self.second.is_some() {
                self.draw_commands(Dest::Second);
            }
        }
        self.present();
        self.after_frame();
    }

    /// Blit the finished frame(s) to the window, if there is one.
    fn present(&mut self) {
        trino_core::zone!("present");
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        fn acquire(frame: wgpu::CurrentSurfaceTexture) -> Result<wgpu::SurfaceTexture, bool> {
            use wgpu::CurrentSurfaceTexture as C;
            match frame {
                C::Success(f) | C::Suboptimal(f) => Ok(f),
                // Reconfigure-and-retry cases vs. skip-this-frame cases.
                C::Outdated | C::Lost => Err(true),
                C::Timeout | C::Occluded | C::Validation => Err(false),
            }
        }
        let frame =
            self.surface
                .as_ref()
                .filter(|_| !self.no_present)
                .and_then(|ss| match acquire(ss.surface.get_current_texture()) {
                    Ok(frame) => Some(frame),
                    Err(true) => {
                        ss.surface.configure(&self.device, &ss.config);
                        acquire(ss.surface.get_current_texture()).ok()
                    }
                    Err(false) => None,
                });

        if let (Some(ss), Some(frame)) = (self.surface.as_ref(), &frame) {
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-blit-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let surface = (ss.config.width, ss.config.height);
            let second = self.second.as_ref().map(|sc| sc.size);
            let (main, below) = present_layout(self.internal_size, second, surface);
            pass.set_pipeline(&self.blit_pipeline);
            let (vx, vy, vw, vh) = main;
            pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
            pass.set_bind_group(0, &self.blit_bind_group, &[]);
            pass.draw(0..3, 0..1);
            if let (Some(sc), Some((vx, vy, vw, vh))) = (&self.second, below) {
                pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
                pass.set_bind_group(0, &sc.blit_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        self.queue.submit([encoder.finish()]);
        if let Some(frame) = frame {
            frame.present();
        }
    }
}

/// The renderer fields texture accounting reads/writes (disjoint from the
/// mesh being drawn, so it works while a mesh is borrowed).
struct TextureBudget<'a> {
    sprites: &'a HashMap<u32, SpriteEntry>,
    formats: &'a HashMap<u32, trino_core::TexelFormat>,
    caps: &'a Caps,
    strict: bool,
    profile: SimProfile,
    stats: &'a mut FrameStats,
}

/// The N64 profile's frame, split as the console runs it.
#[derive(Clone, Copy, Default, Debug)]
struct N64Split {
    cpu: trino_core::render3d::TnlStats,
    cpu_draws: u32,
    rsp_draws: u32,
    rsp_tris: u32,
    /// Of those, the water surfaces (priced by the water overlay's terms).
    water_draws: u32,
    water_tris: u32,
    /// Blob shadows (the CPU's, [`trino_core::perf::CostModel::us_per_blob`]).
    shadow_blobs: u32,
}

/// The native profile's GPU T&L decision for one draw (issue #51,
/// [`trino_core::render3d::pc_gpu_check`]), with the reasons only the
/// renderer knows: `lit` (shaded per pixel: its surface varyings come from
/// the CPU path), `alpha` (its texture blends) and `enabled` (the path is
/// on).
fn pc_gpu_decide(
    (ctx, mesh, matrix, params): (&TnlContext, &Mesh, &Mat34, &ModelParams),
    alpha: bool,
    enabled: bool,
) -> Result<(), PcGpuReject> {
    use trino_core::render3d::{pc_gpu_check, pc_gpu_mesh_check};
    pc_gpu_mesh_check(mesh)?;
    pc_gpu_check(ctx, mesh, matrix, params)?;
    if alpha {
        return Err(PcGpuReject::TextureAlpha);
    }
    if !enabled {
        return Err(PcGpuReject::Disabled);
    }
    Ok(())
}

/// The detail layer's UV scale of a textured draw (0 = none, or its sprite
/// isn't loaded), as the screen-space triangles carry it.
fn detail_scale(
    sprites: &HashMap<u32, SpriteEntry>,
    texture: Option<SpriteId>,
    params: &ModelParams,
) -> f32 {
    match (texture, params.detail) {
        (Some(_), Some(d)) if sprites.contains_key(&d.sprite.0) => d.scale(),
        _ => 0.0,
    }
}

/// `ctx`'s index in a batch's T&L contexts (the last one when equal).
fn push_ctx(ctxs: &mut Vec<TnlContext>, ctx: TnlContext) -> u32 {
    if ctxs.last() != Some(&ctx) {
        ctxs.push(ctx);
    }
    ctxs.len() as u32 - 1
}

/// What the draw paths need of a draw's liquid.
#[derive(Clone, Copy)]
struct LiquidDraw {
    mask: SpriteId,
    painted: bool,
    /// Its tones meet in linear light (the linear tier shades the draw).
    linear: bool,
    /// Whether it may lose pixels at its border (`Liquid::tears`): with a
    /// vertex that says so, and without.
    tears: [bool; 2],
    /// The swell its vertices ride.
    swell: Option<trino_core::water::WaveSet>,
    /// A lamp reaches it: without one its light set names none.
    lamps: bool,
}

impl LiquidDraw {
    /// The white texture it draws with: a mask's where its border tears, so
    /// that the draw is cut (or, on the CPU path, blended) as one with a
    /// masked texture is.
    fn texture(&self, mesh: &Mesh) -> SpriteId {
        if self.tears[mesh.opaque_colors() as usize] {
            TORN_SPRITE
        } else {
            FILL_SPRITE
        }
    }

    /// `mesh` as it is drawn: a painted one's alpha is no opacity, and the
    /// swell moves it about.
    fn mesh<'a>(&self, mesh: Mesh<'a>, matrix: &Mat34) -> Mesh<'a> {
        let mesh = if self.painted { mesh.as_opaque() } else { mesh };
        match &self.swell {
            Some(w) if mesh.joint_count() == 0 => swelling(mesh, w, matrix),
            _ => mesh,
        }
    }
}

/// `mesh` with the sphere of all the places `waves` lift it to. Who reads a
/// sphere takes it by the matrix's longest axis, so by that one the waves'
/// height, the world's, comes to the mesh.
fn swelling<'a>(mesh: Mesh<'a>, waves: &trino_core::water::WaveSet, matrix: &Mat34) -> Mesh<'a> {
    let s = matrix.axis_scales_sq();
    let longest = s.x.max(s.y).max(s.z).sqrt();
    let height = waves.amp[0].abs() + waves.amp[1].abs();
    mesh.reaching(height / longest.max(1e-6))
}

/// The lamps a draw's light set names: the frame's, or none where the draw
/// is a liquid no lamp reaches.
fn lamp_list(reached: bool, locals: &LightList) -> &LightList {
    if reached { locals } else { &LightList::EMPTY }
}

/// The texture of a draw in bands: its own, or the white texel, with the
/// ramp's numbers in its group (`layers::LayerUniform::toon`).
fn toon_key(texture: Option<SpriteId>, params: &ModelParams, filter: TexFilter) -> TexKey {
    match texture {
        Some(t) => TexKey::model(t.0, params, filter),
        None => {
            let plain = ModelParams {
                detail: None,
                ..*params
            };
            TexKey::model(FILL_SPRITE.0, &plain, filter)
        }
    }
}

/// A copy the GPU path accepted: its instance, texture, whether it is
/// shaded per pixel, its pass and whether its texture is cut.
type GpuInstanceOf = (
    gpu_tnl::GpuInstance,
    Option<TexKey>,
    bool,
    gpu_tnl::MeshPass,
    bool,
);

/// `inst` with what the draw modes of ADR 0085 ask of it: what it leaves out
/// when it is cut (a mask's texels under a half, unless the game said), and
/// the fog of a multiply draw (the linear tier's is per pixel).
fn moded_instance(
    inst: gpu_tnl::GpuInstance,
    pass: gpu_tnl::MeshPass,
    linear: bool,
    cutout: bool,
    cutoff: Option<Cut>,
) -> gpu_tnl::GpuInstance {
    if pass == gpu_tnl::MeshPass::Multiply && !linear {
        gpu_tnl::multiply_instance(inst)
    } else if cutout {
        gpu_tnl::cutoff_instance(inst, cutoff.unwrap_or(Cut::at(cut::HALF)))
    } else {
        inst
    }
}

/// [`PcRenderer::n64_estimate`]: the frame's 3D on the N64.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct N64Estimate {
    /// CPU time: the draws it transforms, plus each RSP draw's setup.
    pub cpu_us: u32,
    /// RSP time (its triangles); in parallel with the CPU.
    pub rsp_us: u32,
    pub cpu_draws: u32,
    pub rsp_draws: u32,
    pub rsp_tris: u32,
}

/// Texture-memory accounting (+ strict-mode checks) for a 3D/billboard
/// texture: one texture per draw lives in texture memory as a whole
/// (TMEM on N64) — worst-case 16-bit texels, like sprites.
fn texture_budget(r: TextureBudget<'_>, t: SpriteId, tiled: bool) {
    let Some(entry) = r.sprites.get(&t.0) else {
        return;
    };
    let (w, h) = entry.size;
    // One texture per draw lives in texture memory as a whole
    // (TMEM on N64) — worst-case 16-bit texels, like sprites.
    let bpp = if r.caps.color_depth_bits <= 16 { 2 } else { 4 };
    r.stats.max_texture_bytes = r.stats.max_texture_bytes.max(w * h * bpp);
    if r.strict {
        if tiled && (!w.is_power_of_two() || !h.is_power_of_two()) {
            panic!(
                "strict mode: texture {t:?} ({w}x{h}) is used on a 3D model but is \
                 not power-of-two sized — consoles can only tile POT textures."
            );
        }
        // The N64 profile checks the format the N64 bake chose (GitHub
        // #125); without one, 16-bit texels (the worst case it can tell).
        let format = r
            .formats
            .get(&t.0)
            .filter(|_| r.profile == SimProfile::N64)
            .copied();
        let checked = match format {
            Some(f) => r.caps.validate_texture_as(w as u16, h as u16, f),
            None => r.caps.validate_texture(w as u16, h as u16, bpp),
        };
        if let Err(e) = checked {
            let as_ = format.map_or(String::new(), |f| format!(" as {f:?}"));
            panic!(
                "strict mode: 3D texture {t:?} ({w}x{h}{as_}) busts the {:?} profile \
                 budget: {e:?}. One texture per draw must fit texture memory \
                 (N64 TMEM: 4 KB, and 2 KB for the texels of a CI4/CI8 texture \
                 beside its palette — e.g. 32x32 RGBA16, 64x64 I4 or 64x64 CI4).",
                r.profile
            );
        }
    }
}

/// The renderer state a stereo frame's top-screen calls change: what each
/// eye's replay starts from (issue #63).
#[derive(Clone, Copy)]
struct TopState {
    camera: Camera3,
    light: Light,
    locals: LightList,
    game_filter: TexFilter,
    wetness: f32,
    water: WaterState,
    shadow_game: Option<ShadowSettings>,
    shadows: ShadowFrame,
}

/// The T&L constants for `camera`, `light`, `screen` and the per-vertex
/// local lights (empty on the per-pixel tier), cached in `slot` with the
/// lights they were built for (rebuilt only when one of them changed).
///
/// `eye` is a stereo eye's shift and convergence (issue #63; `(0, _)` the
/// mono picture): the context projects off axis for it, and the cache knows
/// it by the eye's camera.
fn tnl_context(
    slot: &mut Option<(TnlContext, LightList)>,
    camera: &Camera3,
    light: &Light,
    screen: Vec2,
    locals: &[LocalLight],
    eye: (f32, f32),
) -> TnlContext {
    let seen = if eye.0 == 0.0 {
        *camera
    } else {
        trino_core::stereo::eye_camera(camera, eye.0)
    };
    match slot {
        Some((c, l)) if c.matches(&seen, light, screen) && l.as_slice() == locals => *c,
        _ => {
            let mut list = LightList::EMPTY;
            list.set(locals, trino_core::MAX_LOCAL_LIGHTS as u8);
            let c = TnlContext::new(camera, light, screen)
                .with_eye(eye.0, eye.1)
                .with_local_lights(locals);
            *slot = Some((c, list));
            c
        }
    }
}

impl Renderer for PcRenderer {
    fn caps(&self) -> &Caps {
        &self.caps
    }

    fn box_in_view(&self, min: Vec3, max: Vec3) -> bool {
        // (A stereo frame is recorded once and drawn from two eyes.)
        if self.screen == 0 && self.stereo.recording {
            return true;
        }
        let ctx = TnlContext::new(&self.camera, &self.light, self.current_screen_size());
        let reach = self.wind.map_or(0.0, |w| w.reach(max.y - min.y));
        let grow = Vec3::new(reach, reach, reach);
        ctx.box_visible(min - grow, max + grow)
    }

    fn begin_frame(&mut self, clear: Color) {
        self.warm_poll();
        self.free_doomed_textures();
        self.clear = clear;
        if let Some(line) = self.take_view_notice() {
            eprintln!("TRINO_VIEW: {line}");
        }
        self.view.begin_frame();
        self.stereo.begin();
        self.screen = 0;
        self.main_cmds = 0;
        self.main_tris = 0;
        self.target = None;
        self.commands.clear();
        self.cmd_linear = false;
        self.tri_verts.clear();
        self.tri2d_verts.clear();
        self.scissor = None;
        self.pending_tris.clear();
        self.pending_tex.clear();
        self.pending_mix.clear();
        self.pending_glow.clear();
        self.pending_paint.clear();
        self.pending_surf.clear();
        self.palettes.begin_frame();
        self.locals = LightList::EMPTY;
        self.drawn.any = true;
        if self.last_stats.tris > 0 {
            self.drawn.scene = Some((self.linear.is_some(), self.post_targets));
            self.drawn.since_asked = true;
        }
        self.linear = None;
        self.linear_blend = trino_core::lit::LinearBlend::OFF;
        self.scene_asked = false;
        self.alpha_cutoff = None;
        self.masks.current = None;
        self.fading = Fading::Whole;
        self.back_faces = false;
        self.translucent_shadows = false;
        self.skies.begin_frame();
        if let Some(g) = &mut self.blend_gpu {
            g.begin_frame();
        }
        if let Some(t) = &mut self.scene {
            t.begin_frame();
        }
        if let Some(l) = &mut self.layer {
            l.idle += 1;
            if l.idle > blend::TARGET_IDLE {
                self.layer = None;
            }
        }
        self.poses.clear();
        self.joint_poses.begin_frame();
        self.pose_cache.begin_frame();
        self.wetness = 0.0;
        self.ao = None;
        self.atmos = None;
        self.post = None;
        self.speed_blur = None;
        self.light_sets.clear();
        self.linear_sets.clear();
        self.base_lit = 0;
        self.water_state = WaterState::NONE;
        self.wind = None;
        self.sway = 0;
        self.layer_phases.begin_frame();
        self.waterline = None;
        self.water_sets.clear();
        self.shadows.clear();
        self.shadow_game = None;
        self.pending_shadow.clear();
        self.map_casters.clear();
        self.lamp_casters.clear();
        self.lamp_marks.clear();
        self.map_own.clear();
        self.map_cuts.clear();
        self.apply_shadow_view();
        self.frame_stats = FrameStats::default();
        self.n64 = N64Split::default();
        self.pc_gpu_off = [0; PcGpuReject::COUNT];
        self.times = PcFrameTimes::default();
        self.cpu_jobs.clear();
        self.both.clear();
        self.job_ctxs.clear();
        self.dyn_used = 0;
        self.dyn_kept = 0;
        self.dyn_calls = 0;
        self.dyn_dropped.clear();
        if let Some(gpu) = &mut self.gpu {
            gpu.begin_frame();
        }
        trino_core::trace::frame_mark(self.flash_frames as u32);
    }

    fn begin_target(&mut self, target: &trino_core::RenderTarget, clear: Color) -> bool {
        let refused = !target.fits(&self.caps)
            || self.frame_stats.targets >= u32::from(self.caps.max_targets)
            || self.target.is_some()
            || self.screen != 0
            || self.stereo.recording
            || self.runtime.holds(target.sprite.0);
        if refused || self.screen_drawn() {
            if !refused && self.strict {
                panic!(
                    "strict mode: begin_target({:?}) after a draw on the screen: draw a \
                     frame's render targets first, right after begin_frame (Bongo-Kart \
                     #184, trino_core::target)",
                    target.sprite
                );
            }
            self.frame_stats.targets_rejected += 1;
            return false;
        }
        self.ensure_target(target);
        if let Some(t) = self.targets.get_mut(&target.sprite.0) {
            t.idle = 0;
        }
        self.target = Some((target.sprite.0, clear));
        self.view.target(true);
        self.scissor = None;
        true
    }

    fn end_target(&mut self) {
        let Some((id, _)) = self.target else {
            return;
        };
        self.flush_model_batch();
        let (cmds, tris) = (
            self.commands.len() as u32,
            (self.tri_verts.len() / 3) as u32,
        );
        self.draw_commands(Dest::Target(id));
        self.main_cmds += cmds;
        self.main_tris += tris;
        self.target = None;
        self.view.target(false);
        // Asked in the target and left on: from here it is the screen's.
        self.scene_asked |= self.linear_blend.scene;
        self.scissor = None;
        self.frame_stats.targets += 1;
    }

    fn draw_sprite(&mut self, sprite: SpriteId, pos: Vec2, params: &SpriteParams) {
        if let Some(r) = self.recording() {
            r.cmds.push(trino_core::stereo::StereoCmd::Sprite {
                sprite,
                pos,
                params: *params,
            });
            return;
        }
        let pos = Vec2::new(pos.x + self.stereo.shift_2d(), pos.y);
        self.flush_model_batch();
        let Some(entry) = self.sprites.get(&sprite.0) else {
            // Unknown handle or not loaded (its group is not ready): skip,
            // counted. The bake rejects handles no manifest declares.
            self.frame_stats.not_loaded += 1;
            return;
        };
        let mut cmd = make_command(sprite.0, pos, entry.size, params);
        cmd.clip = clip_at(self.scissor, self.stereo.shift_2d());
        // The console profiles draw what the consoles draw, and the N64
        // look filters every sprite in the shader.
        cmd.bilinear &= self.caps.sprite_filter;
        // Texture pressure at the profile's texel size: what a console
        // must stream into texture memory for this draw (the region only —
        // sub-rect blits load just that on N64/3DS).
        let bpp = if self.caps.color_depth_bits <= 16 {
            2
        } else {
            4
        };
        let (tw, th) = (entry.size.0 as f32, entry.size.1 as f32);
        let (rw, rh) = (
            ((cmd.uv1[0] - cmd.uv0[0]).abs() * tw).round() as u32,
            ((cmd.uv1[1] - cmd.uv0[1]).abs() * th).round() as u32,
        );
        let texels = rw * rh;
        if self.strict {
            // Console formats are 16-bit (RGBA5551) or smaller; indexed
            // formats (CI4/CI8) are validated at bake time where the real
            // format is known — this is the worst-case direct-color check
            // of what one draw loads into texture memory.
            if let Err(e) = self.caps.validate_texture(
                rw.min(u16::MAX as u32) as u16,
                rh.min(u16::MAX as u32) as u16,
                bpp,
            ) {
                panic!(
                    "strict mode: sprite {sprite:?} drawn at {rw}x{rh} busts the {:?} \
                     profile budget: {e:?}. Shrink the sprite, draw it in regions (atlas), \
                     or pick an indexed format (CI4/CI8) in assets/manifest.toml.",
                    self.profile
                );
            }
        }
        self.frame_stats.sprites += 1;
        self.frame_stats.max_texture_bytes = self.frame_stats.max_texture_bytes.max(texels * bpp);
        self.blend_2d();
        self.commands.push(Cmd::Sprite(cmd));
    }

    fn fill_rect(&mut self, rect: trino_core::Rect, color: Color) {
        if let Some(r) = self.recording() {
            r.cmds
                .push(trino_core::stereo::StereoCmd::Rect { rect, color });
            return;
        }
        let rect = trino_core::Rect {
            pos: Vec2::new(rect.pos.x + self.stereo.shift_2d(), rect.pos.y),
            size: rect.size,
        };
        // A built-in 1×1 white texel through the sprite path.
        self.ensure_white_sprite();
        self.flush_model_batch();
        let params = SpriteParams {
            scale: Vec2::new(rect.size.x, rect.size.y),
            tint: color,
            ..SpriteParams::DEFAULT
        };
        if self.screen == 0 {
            let (w, h) = (self.internal_size.0 as f32, self.internal_size.1 as f32);
            // What of it can show: the scissor bounds a flash too.
            let seen = self.scissor.map_or(rect, |s| rect.intersection(&s));
            let cw = (seen.pos.x + seen.size.x).min(w) - seen.pos.x.max(0.0);
            let ch = (seen.pos.y + seen.size.y).min(h) - seen.pos.y.max(0.0);
            let coverage = (cw.max(0.0) * ch.max(0.0)) / (w * h).max(1.0);
            if coverage >= 0.25 {
                self.flash_level = self
                    .flash_level
                    .max(trino_core::FlashMonitor::level_of(color, coverage));
            }
        }
        let mut cmd = make_command(FILL_SPRITE.0, rect.pos, (1, 1), &params);
        // The shader's flat-color sentinel (fs_sprite).
        cmd.uv0 = [-2.0, -2.0];
        cmd.uv1 = [-2.0, -2.0];
        cmd.clip = clip_at(self.scissor, self.stereo.shift_2d());
        self.frame_stats.sprites += 1;
        self.blend_2d();
        self.commands.push(Cmd::Sprite(cmd));
    }

    fn set_scissor(&mut self, rect: Option<trino_core::Rect>) {
        // Never recorded for stereo: the only stereo profile (the 3DS's)
        // has no scissor.
        if self.caps.scissor {
            self.scissor = rect;
        }
    }

    fn scissor(&self) -> Option<trino_core::Rect> {
        self.scissor
    }

    fn draw_triangles_2d(&mut self, texture: Option<SpriteId>, vertices: &[Vertex2d]) {
        let vertices = &vertices[..vertices.len() / 3 * 3];
        // Not recorded for stereo either (no stereo profile draws them).
        if !self.caps.triangles_2d || vertices.is_empty() {
            return;
        }
        self.flush_model_batch();
        let (sprite, per_texel) = match texture {
            Some(t) => {
                let Some(entry) = self.sprites.get(&t.0) else {
                    self.frame_stats.not_loaded += 1;
                    return;
                };
                let (w, h) = entry.size;
                (t.0, Vec2::new(1.0 / w.max(1) as f32, 1.0 / h.max(1) as f32))
            }
            None => {
                self.ensure_white_sprite();
                (FILL_SPRITE.0, Vec2::ZERO)
            }
        };
        if texture.is_none() && self.screen == 0 {
            self.watch_flat_triangles(vertices);
        }
        let first = self.tri2d_verts.len() as u32;
        let shift = self.stereo.shift_2d();
        self.tri2d_verts.extend(
            vertices
                .iter()
                .map(|v| tri2d::Tri2dVertex::new(v, shift, per_texel)),
        );
        self.frame_stats.sprites += 1;
        self.blend_2d();
        self.commands.push(Cmd::Triangles2d {
            first,
            count: vertices.len() as u32,
            sprite,
            clip: clip_at(self.scissor, shift),
        });
    }

    fn text_glyphs(
        &self,
        font: FontId,
        pos: Vec2,
        text: &str,
        params: &TextParams,
        emit: &mut dyn FnMut(&trino_core::PlacedGlyph),
    ) {
        if let (true, Some(entry)) = (self.caps.text_effects, self.fonts.get(&font.0)) {
            trino_core::text::place(&entry.font(), pos, text, params, emit);
        }
    }

    fn draw_text_fx(
        &mut self,
        font: FontId,
        pos: Vec2,
        text: &str,
        params: &TextParams,
        fx: &TextFx,
        glyph: &mut dyn FnMut(&trino_core::PlacedGlyph) -> GlyphPose,
    ) {
        if !self.caps.text_effects {
            self.draw_text(font, pos, text, params);
            return;
        }
        let Some(entry) = self.fonts.get(&font.0).cloned() else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        // One `draw_sprite` per glyph copy, so scissor and order apply.
        let atlas = trino_core::text::atlas_of(font);
        let table = entry.font();
        // A translucent outlined text blends as one (the copies overlap).
        let outline = fx.outline.filter(|o| o.width > 0.0 && o.color.a > 0);
        let text_alpha = params.tint.a;
        let fades =
            outline.is_some_and(|o| text_alpha > 0 && (text_alpha < 255 || o.color.a < 255));
        self.in_text = true;
        if !fades {
            trino_core::text::draw_fx(self, atlas, &table, pos, text, params, fx, glyph);
            self.in_text = false;
            return;
        }
        // Record the copies with the text opaque (the outline keeps its own
        // alpha), then turn them into the two passes.
        self.flush_model_batch();
        // Before the copies: `push_fade` counts them.
        self.blend_2d();
        let start = self.commands.len();
        let mut opaque = *params;
        opaque.tint.a = 255;
        trino_core::text::draw_fx(self, atlas, &table, pos, text, &opaque, fx, glyph);
        self.in_text = false;
        let copies = self.commands.split_off(start);
        self.frame_stats.sprites += copies.len() as u32;
        batch::push_fade(&mut self.commands, &copies, text_alpha as f32 / 255.0);
    }

    fn set_camera(&mut self, camera: &Camera3) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::Camera(*camera));
            return;
        }
        self.flush_model_batch();
        self.camera = *camera;
    }

    fn camera_eye(&self) -> Option<trino_core::Vec3> {
        Some(self.camera_now().eye)
    }

    fn set_light(&mut self, light: &Light) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::Light(*light));
            return;
        }
        // Lighting is resolved into vertex colors at tessellation time, so
        // a change needs no batch flush.
        self.light = *light;
    }

    fn set_linear_light(&mut self, light: Option<&trino_core::lit::LinearLight>) {
        // Never recorded for a stereo replay: the 3DS profile has no such
        // tier. No flush: each draw names its set.
        self.linear = light.filter(|_| self.caps.linear_light).map(|l| {
            let mut l = l.finite();
            l.sky_table = self.skies.check(l.sky_table);
            l
        });
    }

    fn push_sky(&mut self, table: &trino_core::lit::SkyTable) -> trino_core::lit::SkyId {
        if !self.caps.linear_light {
            return trino_core::lit::SkyId::NONE;
        }
        self.skies.push(table)
    }

    fn set_translucent_shadows(&mut self, on: bool) {
        self.translucent_shadows = on && self.caps.linear_light;
    }

    fn set_linear_blend(&mut self, blend: Option<&trino_core::lit::LinearBlend>) {
        // Never recorded for a stereo replay either (no such profile).
        let blend = blend
            .filter(|_| self.caps.linear_blend)
            .copied()
            .unwrap_or_default();
        if blend.scene != self.linear_blend.scene {
            // The 3D recorded so far keeps the blend it was drawn under.
            self.flush_model_batch();
        }
        self.linear_blend = blend;
        self.scene_asked |= blend.scene && self.target.is_none();
        if blend != trino_core::lit::LinearBlend::OFF {
            let drawn = self.blend_drawn.get_or_insert(blend);
            drawn.scene |= blend.scene;
            drawn.ui |= blend.ui;
            drawn.text |= blend.text;
        }
    }

    fn push_pose(&mut self, pose: &trino_core::anim::AnimPose) -> trino_core::AnimRef {
        // (The slots from `AnimRef::JOINTS` up name the other table's.)
        let len = match self.poses.len() {
            n if n + 1 < trino_core::AnimRef::JOINTS as usize => n,
            _ => usize::MAX,
        };
        let (a, entry) = pose.table_entry(self.caps.anim_layers, len);
        if let Some(e) = entry {
            self.poses.push(e);
        }
        a
    }

    fn push_joint_pose(
        &mut self,
        model: ModelId,
        joints: &[Mat34],
        bounds: Option<(trino_core::Vec3, trino_core::Vec3)>,
    ) -> Option<trino_core::AnimRef> {
        // (As the N64: its profile takes none.)
        if self.profile == SimProfile::N64 {
            return None;
        }
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        let mesh = Mesh::from_layout(tmdl, layout);
        self.joint_poses.push(model.0, &mesh, joints, bounds)
    }

    fn pose_joints(&self, model: ModelId, anim: &trino_core::AnimRef, out: &mut [Mat34]) -> usize {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return 0;
        };
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        self.joint_poses
            .pose(mesh, model.0, Some(*anim))
            .pose_world(Some(*anim), out)
    }

    fn inspect_model(&self, model: ModelId, f: &mut dyn FnMut(&Mesh<'_>)) -> bool {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return false;
        };
        if !self.memory.kept.read(model.0) {
            return false;
        }
        f(&Mesh::from_layout(tmdl, layout).with_markers(tmdl));
        true
    }

    // (None of these reads a vertex: they answer for a mesh without them too.)
    fn joint_world(
        &self,
        model: ModelId,
        joint: usize,
        anim: Option<trino_core::AnimRef>,
        matrix: &Mat34,
    ) -> Option<Mat34> {
        let mut w = [Mat34::IDENTITY; trino_core::POSE_JOINTS];
        let n = match anim {
            Some(a) => self.pose_joints(model, &a, &mut w),
            None => {
                let (tmdl, layout) = self.meshes.get(&model.0)?;
                Mesh::from_layout(tmdl, layout).pose_world(None, &mut w)
            }
        };
        (joint < n).then(|| matrix.mul(&w[joint]))
    }

    fn marker_world(
        &self,
        model: ModelId,
        name: &str,
        anim: Option<trino_core::AnimRef>,
        matrix: &Mat34,
    ) -> Option<Mat34> {
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        let mesh = Mesh::from_layout(tmdl, layout).with_markers(tmdl);
        let m = mesh.marker(name)?;
        match m.joint {
            None => Some(matrix.mul(&m.local)),
            Some(j) => self
                .joint_world(model, j, anim, matrix)
                .map(|w| w.mul(&m.local)),
        }
    }

    fn joint_bounds(
        &self,
        model: ModelId,
        joint: usize,
    ) -> Option<(trino_core::Vec3, trino_core::Vec3)> {
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        Mesh::from_layout(tmdl, layout)
            .with_markers(tmdl)
            .joint_bounds(joint)
    }

    fn set_local_lights(&mut self, lights: &[LocalLight]) {
        if let Some(r) = self.recording_state() {
            let s = r.lights(lights);
            r.cmds.push(trino_core::stereo::StereoCmd::LocalLights(s));
            return;
        }
        // Per vertex they are resolved at tessellation; per pixel each lit
        // vertex names its light set. No flush either way.
        self.locals.set(lights, self.caps.max_local_lights);
    }

    fn set_texture_filter(&mut self, filter: TexFilter) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::Filter(filter));
            return;
        }
        self.game_filter = filter;
        self.tex_filter = self.resolve_filter(filter);
    }

    fn set_draw_lod(&mut self, lod: trino_core::LodTag) {
        self.view.set_lod(lod);
    }

    fn lod_bias(&self) -> f32 {
        self.quality.lod_bias
    }

    fn lod_view(&self) -> f32 {
        // The lines the preset asks for: dynamic resolution breathes, and the
        // levels would change with it.
        let scale = match (&self.quality.applied, &self.dynres) {
            _ if self.target.is_some() => 1.0,
            (Some(q), Some(_)) => q.start_scale(),
            _ => self.quality.scale,
        };
        let lines = self.current_screen_size().y * scale;
        trino_core::scene::lod_view(lines, self.camera_now().fov_y)
    }

    fn set_post(&mut self, post: Option<&trino_core::PostSettings>) {
        // Like the AO, never recorded for stereo: only the Full tier (no
        // stereo screen) reads it.
        self.post = post.map(|p| p.clamped());
    }

    fn set_speed_blur(&mut self, blur: Option<&trino_core::SpeedBlur>) {
        // Like the post settings: the Full tier only, never recorded. Off
        // (no strength) keeps nothing, so the frame is the one without it.
        self.speed_blur = blur.map(|b| b.clamped()).filter(|b| b.is_on());
    }

    fn set_ambient_occlusion(&mut self, ao: Option<&AmbientOcclusion>) {
        self.ao = ao.copied();
    }

    fn surface_layers(&mut self, set: &trino_core::SurfaceLayers) -> trino_core::LayersId {
        use trino_core::LayersId;
        // The console profiles hand out none: their draws key their
        // textures as the consoles do.
        if !self.caps.surface_layers {
            return LayersId::NONE;
        }
        // A fourth slot, a projected one or the waterline: the surface
        // path's.
        if set.is_extended() && self.caps.surface_maps {
            return self.surface(&trino_core::Surface::NONE.with_layers(*set));
        }
        self.intern_layers(set)
    }

    fn liquid(&mut self, liquid: &trino_core::Liquid) -> trino_core::LayersId {
        use trino_core::LayersId;
        // Where the surface layers go, the liquids go: not on the console
        // profiles, which draw the mean color as the consoles do.
        if !self.caps.surface_layers {
            return LayersId::NONE;
        }
        let pack = liquid.pack();
        if let Some(&i) = self.liquid_slots.get(&pack) {
            return LayersId::of_liquid(i as usize);
        }
        let i = self.liquids.len();
        if i >= LayersId::MAX {
            return LayersId::NONE;
        }
        self.liquids.push(trino_core::Liquid::unpack(&pack));
        self.liquid_slots.insert(pack, i as u16);
        LayersId::of_liquid(i)
    }

    fn toon(&mut self, surface: &trino_core::ToonSurface) -> trino_core::LayersId {
        use trino_core::LayersId;
        // Not on the console profiles, which draw what the consoles do.
        if !self.caps.toon || surface.is_empty() {
            return LayersId::NONE;
        }
        let pack = surface.pack();
        if let Some(&i) = self.toon_slots.get(&pack) {
            return LayersId::of_toon(i as usize);
        }
        let i = self.toons.len();
        if i >= LayersId::MAX {
            return LayersId::NONE;
        }
        self.toons.push(trino_core::ToonSurface::unpack(&pack));
        self.toon_slots.insert(pack, i as u16);
        LayersId::of_toon(i)
    }

    fn surface(&mut self, surface: &trino_core::Surface) -> trino_core::LayersId {
        use trino_core::{LayersId, Surface};
        if let Some((last, id)) = &self.last_surface
            && last == surface
        {
            return *id;
        }
        let layers = match &surface.layers {
            // (Where layers are drawn: `surface_layers`' rule.)
            Some(l) if self.caps.surface_layers => self.intern_layers(l),
            _ => LayersId::NONE,
        };
        // (Not on the console profiles, which draw what the consoles do.)
        if !self.caps.surface_maps || surface.is_plain() {
            return layers;
        }
        // The detail layer is the draw's.
        let set = Surface {
            detail: None,
            ..*surface
        };
        let i = match self.surface_slots.get(&set) {
            Some(&i) => i as usize,
            None if self.surfaces.len() >= LayersId::MAX => return layers,
            None => {
                let i = self.surfaces.len();
                // A parallax that can't be marched is not kept, so neither
                // its pipelines nor what its depth would move are there. (A
                // palette marches its own surfaces' heights.)
                let marched = set.palette.is_some() || surface::marchable(set.layers.as_ref());
                let kept = Surface {
                    parallax: set.parallax.filter(|_| marched),
                    ..set
                };
                self.surfaces.push(SurfaceEntry {
                    set: kept,
                    layers: layers.0,
                    plain: self.plain_march,
                });
                self.surface_slots.insert(set, i as u16);
                // The first surface of a kind (a ground, a palette, a decal
                // over a march; one that marches or writes depth): those
                // pipelines were in no
                // warm-up asked before it was seen. (Of layers alone, it
                // brought no texture of numbers to ask them either.)
                let kind = |j: usize| {
                    let slot = LayersId::of_surface(j).0;
                    let palette = self.surfaces[j].set.palette.is_some();
                    kind_of(&self.surfaces, &self.layer_sets, slot, palette)
                };
                let new = kind(i);
                if new != (surface::Fill::Maps, surface::Relief::Flat)
                    && !(0..i).any(|j| kind(j) == new)
                {
                    let narrow = matches!(new.0, surface::Fill::Ground | surface::Fill::Under);
                    match narrow && !(0..i).any(|j| kind(j).0 == new.0) {
                        true => self.ask_for_a_new_fill(new.0),
                        false => self.ask_surfaces(),
                    }
                }
                i
            }
        };
        let id = LayersId::of_surface(i);
        self.last_surface = Some((*surface, id));
        id
    }

    fn set_atmosphere(&mut self, atmosphere: Option<&trino_core::Atmosphere>) {
        // Like the AO: the native tier only, never recorded for stereo.
        // Air with neither fog nor shafts keeps nothing, so the frame is
        // the one without it.
        self.atmos = atmosphere.map(|a| a.clamped()).filter(|a| a.is_on());
    }

    fn set_wetness(&mut self, wetness: f32) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::Wetness(wetness));
            return;
        }
        self.wetness = wetness.clamp(0.0, 1.0);
    }

    fn set_shadows(&mut self, shadows: Option<&ShadowSettings>) {
        if let Some(r) = self.recording_state() {
            r.cmds
                .push(trino_core::stereo::StereoCmd::Shadows(shadows.copied()));
            return;
        }
        self.shadow_game = shadows.copied();
        self.apply_shadow_view();
        // Cascades now, or the preset's (0), which another preset draws: the
        // warm-up the game asked for takes them in (issue #101).
        if !self.cascades_asked
            && self.caps.shadow_tier == ShadowTier::Map
            && shadows.is_some_and(|s| s.cascades != 1)
        {
            self.cascades_asked = true;
            if !self.asked.is_empty() {
                self.follow_ups = 2;
            }
        }
    }

    fn plant_size_step(&self) -> f32 {
        let cascaded = self.shadows.tier() == ShadowTier::Map
            && self
                .shadows
                .settings()
                .is_some_and(|s| s.cascade_count(self.quality.shadow_cascades.unwrap_or(0)) > 1);
        if cascaded { 1.0 / 16.0 } else { 0.0 }
    }

    fn set_light_shadows(&mut self, shadows: &[trino_core::LightShadow]) {
        // Never recorded for a stereo replay: the 3DS profile has none.
        self.lamp_marks.clear();
        let off = self.shadow_view == ShadowView::Off
            || self.quality.shadows == Some(ShadowSetting::Off)
            || !self.profile.is_native();
        if off {
            return;
        }
        for s in shadows.iter().filter_map(|s| s.checked()) {
            // One map a lamp, however often it is named. Which of them the
            // frame has room for is known once its draws are (`lamp_maps`).
            let same = |m: &trino_core::LightShadow| {
                (m.kind, m.pos, m.radius) == (s.kind, s.pos, s.radius)
            };
            if !self.lamp_marks.iter().any(same) {
                self.lamp_marks.push(s);
            }
        }
    }

    fn set_shadow_receivers(&mut self, receivers: &[ShadowPlane]) {
        if let Some(r) = self.recording_state() {
            let s = r.planes(receivers);
            r.cmds.push(trino_core::stereo::StereoCmd::Receivers(s));
            return;
        }
        self.shadows.set_receivers(receivers);
    }

    fn set_waterline(&mut self, line: Option<f32>) {
        self.waterline = line.filter(|y| y.is_finite());
    }

    fn set_water(&mut self, time: f32, ripples: &[Ripple]) {
        if let Some(r) = self.recording_state() {
            let s = r.ripples(ripples);
            r.cmds
                .push(trino_core::stereo::StereoCmd::Water { time, ripples: s });
            return;
        }
        let cap = self.caps.max_ripples;
        if self.strict {
            let live = ripples.iter().filter(|r| r.alive()).count();
            if live > cap as usize {
                panic!(
                    "strict mode: {live} live ripples this frame, over the {:?} profile's \
                     {cap} (the 3DS water vertex program holds {} in its uniforms; every \
                     target evaluates the first {cap}). Keep a RippleBuffer<{}>.",
                    self.profile,
                    trino_core::MAX_RIPPLES,
                    trino_core::MAX_RIPPLES
                );
            }
        }
        self.water_state = WaterState::new(time, ripples, cap);
    }

    fn set_wind(&mut self, time: f32, wind: Option<&trino_core::wind::Wind>) {
        // (A console's profile has no sway, as its console: nothing to record
        // for a stereo replay either.)
        self.wind = wind
            .filter(|w| self.caps.wind_sway && (w.strength > 0.0 || w.flutter > 0.0))
            .map(|w| w.at_time(time));
    }

    fn set_sway(&mut self, response: f32) {
        self.sway = trino_core::wind::sway_steps(response);
    }

    fn draw_model(
        &mut self,
        model: ModelId,
        transform: &Transform3,
        material: Material,
        params: &ModelParams,
    ) {
        self.draw_model_matrix(model, &transform.matrix(), material, params);
    }

    fn draw_model_matrix(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
    ) {
        if let Some(r) = self.recording() {
            r.cmds.push(trino_core::stereo::StereoCmd::Model {
                model,
                matrix: *matrix,
                material,
                params: *params,
            });
            return;
        }
        if self.fading == Fading::Nothing {
            return;
        }
        trino_core::zone!("draw");
        if self.gpu.is_none() && self.gpu_tnl_active() {
            self.warm_wait(precompile::JobKind::GpuTnl);
        }
        self.prepare_pose(model, params);
        // A model with submeshes drawn whole is one batch per submesh, each
        // with its own baked texture (ADR 0059); its shadow is the whole
        // model's, cast once.
        if params.submesh == 0
            && let Some(n) = self
                .meshes
                .get(&model.0)
                .map(|(_, l)| l.submesh_count())
                .filter(|&n| n > 0)
        {
            if params.shadow.casts() {
                self.cast_shadow(model, matrix, params);
            }
            let each = ModelParams {
                shadow: trino_core::shadow::ShadowCast::None,
                ..*params
            };
            for i in 0..n {
                self.draw_model_matrix(model, matrix, material, &each.only_submesh(i));
            }
            return;
        }
        if params.shadow.casts() {
            self.cast_shadow(model, matrix, params);
        }
        let Ok(mask) = self.mask_draw(model) else {
            self.times.meshes_waiting += 1;
            return;
        };
        let lamps = self.lamps_reach(model, params, std::iter::once(matrix));
        let refused = self.times.light_refused;
        let (own, liquid) = match self.liquid_draw(params, lamps) {
            Some((p, l)) => (p, l),
            None => (*params, None),
        };
        let (own, ramp, outline) = self.toon_parts(own);
        let outline_key = outline.map(|(id, _)| self.outline_texkey(id));
        // (The layers id it came with: a material's palette is there.)
        let material_layers = params.layers;
        let (mut own, surface) = self.surface_parts(own);
        let params = &own;
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            // Unknown or not loaded (its group is not ready): skip, counted.
            self.frame_stats.not_loaded += 1;
            return;
        };
        let has_vertices = layout.has_vertices() && !self.dyn_drawing;
        let gpu_key = gpu_tnl::mesh_key(model.0, layout.submesh_slot(params.submesh));
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_submesh(params.submesh)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        if params.submesh != 0 && mesh.index_count == 0 {
            // A submesh the model does not have: nothing to draw.
            return;
        }
        self.frame_stats.models += 1;
        // A liquid's texture is its mask, which `layers.wgsl` reads.
        let texture = match liquid {
            Some(l) => Some(l.texture(&mesh)),
            None => mesh
                .texture_for(params)
                .filter(|t| self.sprites.contains_key(&t.0)),
        };
        let mesh = liquid.map_or(mesh, |l| l.mesh(mesh, matrix));
        // (Into `own`: what follows changes it again and reads it whole.)
        // (A palette's surfaces stand for the texture: its draw dissolves
        // whatever that one's alpha says.)
        let skin = match palette_of(&self.caps, &self.palettes, &mesh, params) {
            Some(_) if liquid.is_none() && !ramp => None,
            _ => texture,
        };
        if let Some(p) = self.faded(skin, &mesh, params) {
            own = p;
        }
        let params = &own;
        if let Some(t) = liquid.map(|l| l.mask).or(texture) {
            texture_budget(
                TextureBudget {
                    sprites: &self.sprites,
                    formats: &self.texture_formats,
                    caps: &self.caps,
                    strict: self.strict,
                    profile: self.profile,
                    stats: &mut self.frame_stats,
                },
                t,
                true,
            );
        }
        // A palette's surfaces stand for the texture and any maps.
        let palette_id = palette_of(&self.caps, &self.palettes, &mesh, params);
        let palette = palette_id
            .filter(|_| liquid.is_none() && !ramp)
            .and_then(|id| {
                palette_draw(
                    &mut self.palettes,
                    &self.queue,
                    &self.surfaces,
                    (&mut self.times, &mut self.palette_misnamed, self.strict),
                    id,
                    params.palette,
                    material_layers,
                )
            });
        // A surface's maps are read by the mesh's coordinates, over the white
        // texel where the draw has no texture.
        // A palette's heights march by its material's `parallax`.
        let march = march_of(&self.surfaces, surface.filter(|_| palette.is_some()));
        let surface = surface.filter(|_| mesh.has_uvs() && palette.is_none());
        let texture = texture.or(surface.map(|_| FILL_SPRITE));
        let own_texture = texture;
        let texture = palette.map_or(texture, |_| Some(FILL_SPRITE));
        if let (Some(t), Some(d), true) = (texture, params.detail, self.strict) {
            // Base and detail share texture memory (the N64's TMEM), each
            // in the format its N64 bake chose (else 16-bit texels); the
            // console drops a detail that doesn't fit, strict mode says so.
            let n64 = self.profile == SimProfile::N64;
            let format = |id: SpriteId| {
                self.texture_formats
                    .get(&id.0)
                    .filter(|_| n64)
                    .copied()
                    .unwrap_or(trino_core::TexelFormat::worst_for(&self.caps))
            };
            if format(t).paletted() {
                panic!(
                    "strict mode: texture {t:?} has a detail layer ({:?}) but is a \
                     {:?} texture on the N64: its palette takes TMEM's upper half and \
                     the console draws it without the detail. Give a detailed base a \
                     16-bit or intensity format (RGBA5551, I4, I8).",
                    d.sprite,
                    format(t)
                );
            }
            let texels = |id: SpriteId| {
                self.sprites.get(&id.0).map_or(0, |e| {
                    self.caps.texture_texels(format(id), e.size.0, e.size.1).0
                })
            };
            let total = texels(t) + texels(d.sprite);
            if total > self.caps.texture_memory_bytes as u64 {
                panic!(
                    "strict mode: texture {t:?} with detail {:?} needs {total} bytes of \
                     texture memory together, over the {:?} profile's {} (N64 TMEM: \
                     base + detail share 4 KB; use a small I4 detail and a non-palette \
                     base).",
                    d.sprite, self.profile, self.caps.texture_memory_bytes
                );
            }
        }
        let screen = self.current_screen_size();
        // The native profile defers its CPU T&L to the batch flush (worker
        // threads, `cpu_tnl`) and sends what `pc_gpu_check` accepts to the
        // GPU; the console profiles tessellate here, as the consoles do.
        let native = self.profile.is_native();
        let time = self.water_state.time;
        let tide = self.tide_of(params.layers, surface.is_some());
        let phase = match (liquid, tide) {
            (Some(l), _) => self.layer_phases.liquid(params.layers, time, l.linear),
            (None, Some(line)) => self.layer_phases.tide(params, time, line),
            (None, None) => self.layer_phases.slot(params, time),
        };
        let texkey = texture.map(|t| TexKey::model(t.0, params, self.tex_filter).scrolled(phase));
        if let Some(w) = params.water {
            // Water (ADR 0015): displaced and shaded by the core's water
            // T&L; the per-pixel tier also takes each vertex's surface.
            let before = self.pending_tris.len();
            let eye = self.eye_view();
            let ctx = tnl_context(
                &mut self.tnl_ctx,
                &self.camera,
                &self.light,
                screen,
                &[],
                eye,
            )
            .with_water(&self.water_state);
            let set = self.water_sets.index(water::SetKey {
                water: w,
                state: self.water_state,
                gloss: params.gloss,
                emissive: params.emissive,
                strength: params.emissive_strength,
                detail_scale: match (texture, params.detail) {
                    (Some(_), Some(d)) if self.sprites.contains_key(&d.sprite.0) => d.scale(),
                    _ => 0.0,
                },
                camera: self.camera,
                light: self.light,
            });
            let gloss = params.gloss as f32 / 255.0;
            // A render target draws water at the per-vertex tier (ADR 0046
            // §3): its pass takes no depth copy for the per-pixel foam, and
            // the GPU path's water is per pixel only, so the CPU path takes
            // it (counted as `Disabled`).
            let in_target = self.target.is_some();
            let per_pixel = self.caps.water_tier == WaterTier::PerPixel && !in_target;
            if native && trino_core::render3d::pc_offscreen(&ctx, &mesh, matrix) {
                // Wholly outside the view, as for any draw.
                self.pc_gpu_off[PcGpuReject::Offscreen.index()] += 1;
                self.draw_report
                    .cpu(model.0, 1, 1, 0, PcGpuReject::Offscreen);
                return;
            }
            let decided = if native && !in_target {
                pc_gpu_decide((&ctx, &mesh, matrix, params), false, self.gpu_tnl_active())
            } else {
                Err(PcGpuReject::Disabled)
            };
            if native && decided.is_ok() {
                // The GPU path (ADR 0016 §13): the vertex stage displaces
                // the mesh from the same water set, the CPU path's per-pixel
                // water shades it, last in the batch.
                let detail = detail_scale(&self.sprites, texture, params);
                let inst = gpu_tnl::water_instance(
                    gpu_tnl::instance(&ctx, &mesh, matrix, params, false, detail, None),
                    set,
                );
                let _pipes = pipes::scope(&self.pipe_entry);
                let wind = self.wind_rows();
                let gpu = self.gpu.get_or_insert_with(|| {
                    new_gpu_tnl(
                        &self.device,
                        [&self.globals_bgl, &self.tex3d_bgl, &self.water.groups[2]],
                        self.webgl2,
                    )
                });
                gpu.set_wind(wind);
                // (A dynamic mesh's stream is `draw_mesh`'s to write.)
                if has_vertices && !gpu.has_mesh(gpu_key) {
                    if !self
                        .memory
                        .admits(gpu_tnl::stream_bytes(&mesh), &mut self.times)
                    {
                        return;
                    }
                    let t0 = Instant::now();
                    gpu.upload_mesh(&self.device, &self.queue, gpu_key, &mesh);
                    self.times.mesh_up(&mesh, t0);
                }
                if self.msaa > 1 {
                    gpu.ensure_ms(&self.device, self.msaa);
                }
                gpu.draw(
                    &ctx,
                    gpu_tnl::DrawKey {
                        model: gpu_key,
                        mesh: &mesh,
                        params,
                        texture: texkey,
                        paint: 0,
                        lit: false,
                        toon: false,
                        outline: false,
                        linear: None,
                        cutout: false,
                        back_faces: false,
                        pass: gpu_tnl::MeshPass::Water,
                        view: self.view.note(),
                        march_end: f32::INFINITY,
                    },
                    &[inst],
                );
                self.frame_stats.tnl.pc_gpu_draws += 1;
                self.frame_stats.tnl.pc_gpu_tris += (mesh.index_count / 3) as u32;
                self.draw_report
                    .gpu(model.0, 1, (mesh.index_count / 3) as u32);
                return;
            }
            if native {
                if !self.memory.kept.read(model.0) {
                    self.times.meshes_waiting += 1;
                    return;
                }
                if let Err(r) = decided {
                    self.pc_gpu_off[r.index()] += 1;
                    self.draw_report
                        .cpu(model.0, 1, 1, (mesh.index_count / 3) as u32, r);
                }
                let job_ctx = push_ctx(&mut self.job_ctxs, ctx);
                self.cpu_jobs.push(cpu_tnl::CpuJob {
                    kind: cpu_tnl::JobKind::Water {
                        set,
                        gloss,
                        per_pixel,
                    },
                    model: model.0,
                    matrix: *matrix,
                    params: *params,
                    ctx: job_ctx,
                    texture: texkey,
                    tris: (mesh.index_count / 3) as u32,
                    painted: false,
                    whole: false,
                    swell: None,
                    sway: None,
                    offset: [0, 0],
                    back_faces: false,
                    cutoff: None,
                    palette: None,
                    mask: mask.as_ref().and_then(|m| m.colors.clone()),
                    surfaces: None,
                    view: self.view.cpu_note(),
                });
                return;
            }
            let t0 = Instant::now();
            self.pending_surf.resize(before, None);
            let (pending, surf) = (&mut self.pending_tris, &mut self.pending_surf);
            let tnl = if per_pixel {
                trino_core::render3d::tessellate_surface(
                    &ctx,
                    &mut self.surf_scratch,
                    &mesh,
                    matrix,
                    params,
                    &mut |tri, v| {
                        pending.push(tri);
                        surf.push(Some(SurfTri {
                            v: *v,
                            gloss,
                            metal: 0,
                            set,
                            mask: 0,
                            water: true,
                            toon: None,
                            linear: None,
                            palette: false,
                        }));
                    },
                )
            } else {
                trino_core::render3d::tessellate_with(
                    &ctx,
                    &mut self.tnl_scratch,
                    &mesh,
                    matrix,
                    params,
                    &mut |tri| {
                        pending.push(tri);
                        surf.push(Some(SurfTri {
                            v: [NO_SURFACE; 3],
                            gloss,
                            metal: 0,
                            set,
                            mask: 0,
                            water: true,
                            toon: None,
                            linear: None,
                            palette: false,
                        }));
                    },
                )
            };
            self.times.tnl_us += micros(t0);
            self.frame_stats.tnl.add(&tnl);
            let added = self.pending_tris.len() - before;
            let draw = (&mesh, matrix, params);
            let tris = (before, &self.pending_tris[..]);
            (self.view).trace(&ctx, &mut self.surf_scratch, draw, Some(set), tris);
            self.tag_pending(before, added, texkey);
            return;
        }
        // The wind (issue #374): the sphere takes every place it goes to.
        let sway = self.sway_of(&mesh, params);
        let mesh = sway.map_or(mesh, |s| s.bounds(mesh, matrix));
        let before = self.pending_tris.len();
        let per_pixel = self.caps.light_tier == LightTier::PerPixel;
        let offset = params.uv_scroll.offset(self.water_state.time);
        let eye = self.eye_view();
        let ctx = tnl_context(
            &mut self.tnl_ctx,
            &self.camera,
            &self.light,
            screen,
            if per_pixel {
                &[]
            } else {
                self.locals.as_slice()
            },
            eye,
        );
        // Only the draws a local light reaches (or glossy or wet ones) go
        // through the lit pipeline, and each names the lights that reach it:
        // a frame with a few lamps shades a few draws per pixel, not all.
        let unlit = params.shading == trino_core::Shading::Unlit;
        let reach = if per_pixel && !unlit && !self.locals.is_empty() {
            lights::reach_mask(&mesh, matrix, self.locals.as_slice())
        } else {
            0
        };
        let layers = layer_set(&self.layer_sets, params.layers.0)
            .filter(|_| texture.is_some() && self.caps.surface_layers && palette.is_none());
        let relief = layers.is_some_and(|l| l.relief_mm > 0);
        // The mesh's colors weigh the layers instead of tinting.
        let whole = liquid.is_some_and(|l| l.painted)
            || layers.is_some_and(|l| l.vertex_weights && l.fourth.is_some());
        let painted = whole || layers.is_some_and(|l| l.vertex_weights);
        let swell = liquid
            .and_then(|l| l.swell)
            .filter(|_| mesh.joint_count() == 0);
        if native && trino_core::render3d::pc_offscreen(&ctx, &mesh, matrix) {
            // Wholly outside the view: nothing to draw on either path (a CPU
            // job would still transform every vertex to cull them).
            self.pc_gpu_off[PcGpuReject::Offscreen.index()] += 1;
            self.draw_report
                .cpu(model.0, 1, 1, 0, PcGpuReject::Offscreen);
            return;
        }
        // Under a linear light every lit draw is shaded per pixel by it; one
        // that finds no set left takes the base light, whole.
        let pass = gpu_tnl::MeshPass::of(&mesh, params);
        let locals = lamp_list(liquid.is_none_or(|l| l.lamps), &self.locals);
        let linear = match self.linear.filter(|_| native && !unlit) {
            Some(l) => self.linear_sets.slot(linear::LinearKey::new(
                &self.camera,
                &self.light,
                locals,
                self.wetness,
                &l,
            )),
            None => {
                self.base_lit += (native && !unlit && self.receives(pass, params)) as u32;
                None
            }
        };
        // The light set it reads. With none left (`lights::MAX_SETS`) it is
        // lit per vertex by its own light, never by another draw's.
        let lit_set = match linear {
            Some(s) => Some(s.set),
            // (A liquid's always: the point it is at comes with it.)
            None if per_pixel
                && (liquid.is_some()
                    || ramp
                    || surface.is_some()
                    || palette.is_some()
                    || !unlit
                        && (reach != 0 || self.wetness > 0.0 || params.gloss > 0 || relief)) =>
            {
                let set = self.light_sets.index(lights::SetKey::new(
                    &self.camera,
                    &self.light,
                    locals,
                    self.wetness,
                ));
                // (Once for a liquid that found none and is drawn plain.)
                let counted = self.times.light_refused != refused;
                self.times.light_refused += (set.is_none() && !counted) as u32;
                set
            }
            None => None,
        };
        let lit = lit_set.is_some();
        // (A draw that found no light set has no bands: it is lit as any
        // other, per vertex.)
        let toon = ramp && lit;
        let texkey = if toon {
            let fog = Some(self.light.fog).filter(|f| f.enabled());
            let phase = self.layer_phases.toon(params.layers, fog.map(|f| f.color));
            Some(toon_key(texture, params, self.tex_filter).scrolled(phase))
        } else if ramp {
            texkey.map(|t| TexKey { layers: 0, ..t })
        } else {
            texkey
        };
        // The maps are read where the light is, per pixel: a draw without a
        // set keeps its texture and its layers.
        self.times.surface_refused += ((surface.is_some() || palette.is_some()) && !lit) as u32;
        let surface = surface.filter(|_| lit);
        let palette = palette.filter(|_| lit);
        // A palette that can't shade the draw (no set left, a toon ramp or
        // a liquid over it) leaves it its surfaces' mean color.
        let refused_palette = palette_id.filter(|_| palette.is_none());
        // It draws its own texture again, and is cut by it.
        let texture = refused_palette.map_or(texture, |_| own_texture);
        let texkey = if refused_palette.is_some() && !toon {
            own_texture.map(|t| TexKey::model(t.0, params, self.tex_filter).scrolled(phase))
        } else {
            texkey
        };
        let texkey = match surface {
            Some(s) => texkey.map(|t| TexKey {
                layers: s.id.0,
                ..t
            }),
            None => texkey,
        };
        let texkey = match palette {
            Some(p) => texkey.map(|t| t.with_palette(p.slot, march)),
            None => texkey,
        };
        if surface.is_some_and(|s| s.orm) {
            // The metalness is the pixel's: the vertex colors keep the whole
            // sun, and the shader takes what each texel gives up.
            own.metal = 0;
        }
        if let Some(id) = refused_palette {
            let named = surface_of(&self.surfaces, material_layers.0).and_then(|s| s.set.palette);
            let colors = palette_colors(named, id, own.palette);
            let of = (model.0, u32::from(own.submesh), id);
            let (kept, walked) = (&self.memory.kept, &mut self.times.palette_means);
            own.tint = (self.palettes).mean_tint(of, &mesh, kept, colors, own.tint, walked);
        }
        let params = &own;
        let receives = linear.is_some() && self.receives(pass, params);
        if native {
            let sprite = texture.and_then(|t| self.sprites.get(&t.0));
            // A masked texture is cut on the GPU, and any one under the
            // game's cutoff on both paths; one that blends stays.
            let cutoff = self.cut_of(texture, params, pass);
            let cutout = cutoff.is_some() || sprite.is_some_and(|e| e.cutout);
            let alpha = sprite.is_some_and(|e| e.alpha) && !cutout;
            let active = self.gpu_tnl_active();
            // (Colors that weigh surface layers are not a color: no mask
            // recolors them, and the draw stays where it was.)
            // A palette draw takes a painted instance's surfaces as a stream
            // on the GPU and in its corners on the CPU; any other takes the
            // mask's colors, on the CPU.
            let paint = (mask.as_ref())
                .and_then(|m| Some((m.id, m.palette.as_ref()?)))
                .filter(|_| palette.is_some() && !painted);
            let recolor = match palette {
                Some(_) => paint.and_then(|(_, p)| p.colors.clone()),
                None => mask.as_ref().and_then(|m| m.colors.clone()),
            }
            .filter(|_| !painted);
            let decided = match recolor {
                Some(_) if palette.is_none() => Err(PcGpuReject::Painted),
                _ => pc_gpu_decide((&ctx, &mesh, matrix, params), alpha, active),
            };
            // One whose texture blends may still go there, if its order among
            // the batch's others doesn't show: the flush knows.
            let mut both = None;
            if active
                && decided == Err(PcGpuReject::TextureAlpha)
                && mesh.joint_count() == 0
                && liquid.is_none()
                && sway.is_none()
            {
                let rev = self.mesh_revs.get(&model.0).copied().unwrap_or(0);
                let shape = match &self.dyn_shape {
                    Some(s) => s.clone(),
                    None if layout.has_vertices() => self.shapes.of(gpu_key, rev, &mesh),
                    None => None,
                };
                let adds = params.blend == trino_core::Blend::Add;
                let order = gpu_tnl::order_rank(params);
                let reach = match shape.filter(|s| s.flat || !params.double_sided) {
                    Some(s) => Some(see_through::Reach::of_shape(&ctx, order, &s, matrix)),
                    // (Its own triangles add up in any order.)
                    None if adds && (layout.has_vertices() || self.dyn_shape.is_some()) => {
                        let (c, r) = gpu_tnl::placed_sphere(&mesh, matrix);
                        let c = ctx.view_point(c);
                        Some(see_through::Reach::of_sphere(&ctx, order, c, r))
                    }
                    None => None,
                };
                // A copy whose mesh has no room to go up this frame leaves
                // the draw to the CPU's job, which needs none: it must not
                // wait as a draw with only the GPU path does.
                let reach = reach.filter(|_| {
                    !has_vertices
                        || self.gpu.as_ref().is_some_and(|g| g.has_mesh(gpu_key))
                        || (self.memory).has_room(gpu_tnl::stream_bytes(&mesh), &self.times)
                });
                both = reach.map(|reach| see_through::Both {
                    reach,
                    adds,
                    job: self.cpu_jobs.len(),
                    draw: 0,
                    model: model.0,
                    tris: (mesh.index_count / 3) as u32,
                });
            }
            if decided.is_ok() || both.is_some() {
                // (Its texture's alpha is an opacity here.)
                let drawn = match pass {
                    gpu_tnl::MeshPass::Opaque if both.is_some() => gpu_tnl::MeshPass::Blend,
                    p => p,
                };
                let detail = detail_scale(&self.sprites, texture, params);
                // Shaded per pixel on the GPU too: the lit pipelines read
                // the same light set and mask the CPU path's lit job would.
                let lit_draw = lit_set.map(|set| gpu_tnl::LitDraw {
                    set,
                    mask: reach,
                    gloss: params.gloss,
                    receives,
                });
                self.times.lit_draws += (lit && both.is_none()) as u32;
                let inst = gpu_tnl::instance(
                    &ctx,
                    &mesh,
                    matrix,
                    params,
                    !trino_core::render3d::split_policy(&ctx, &mesh, params),
                    detail,
                    lit_draw,
                );
                let inst = gpu_tnl::painted_instance(inst, painted);
                let inst = match palette {
                    Some(p) => gpu_tnl::tinted_instance(inst, p.set),
                    None => inst,
                };
                let inst = gpu_tnl::whole_instance(inst, whole);
                let inst = gpu_tnl::swelling_instance(inst, swell.is_some());
                let inst = gpu_tnl::swaying_instance(inst, sway.map_or(0, |s| s.steps));
                let inst = gpu_tnl::scrolled_instance(inst, offset);
                let inst = moded_instance(inst, drawn, linear.is_some(), cutout, cutoff);
                let march_end = self.march_end(texkey);
                let _pipes = pipes::scope(&self.pipe_entry);
                let wind = self.wind_rows();
                let gpu = self.gpu.get_or_insert_with(|| {
                    new_gpu_tnl(
                        &self.device,
                        [&self.globals_bgl, &self.tex3d_bgl, &self.water.groups[2]],
                        self.webgl2,
                    )
                });
                gpu.set_wind(wind);
                // (A dynamic mesh's stream is `draw_mesh`'s to write.)
                if has_vertices && !gpu.has_mesh(gpu_key) {
                    if !self
                        .memory
                        .admits(gpu_tnl::stream_bytes(&mesh), &mut self.times)
                    {
                        return;
                    }
                    let t0 = Instant::now();
                    gpu.upload_mesh(&self.device, &self.queue, gpu_key, &mesh);
                    self.times.mesh_up(&mesh, t0);
                }
                if self.msaa > 1 {
                    gpu.ensure_ms(&self.device, self.msaa);
                }
                let stream = match paint {
                    Some((mask, p)) => {
                        let rev = self.mesh_revs.get(&model.0).copied().unwrap_or(0);
                        let of = (mask, gpu_key, rev);
                        // Sent up like a mesh, and waits like one.
                        if !gpu.has_paint(of) {
                            let bytes = gpu_tnl::GpuTnl::paint_bytes(&mesh);
                            if !self.memory.admits(bytes, &mut self.times) {
                                return;
                            }
                            self.times.mesh_uploads += 1;
                            self.times.mesh_upload_bytes += bytes;
                            self.memory.grown = true;
                        }
                        gpu.paint_stream(&self.device, &self.queue, of, &mesh, &p.surf)
                    }
                    None => 0,
                };
                // A translucent or additive draw goes after the batch's
                // opaque ones, sorted back to front with the CPU path's
                // blended triangles (CPU reasons until ADR 0016 §13 and
                // issue #226).
                gpu.draw(
                    &ctx,
                    gpu_tnl::DrawKey {
                        model: gpu_key,
                        mesh: &mesh,
                        params,
                        texture: texkey,
                        paint: stream,
                        lit,
                        toon,
                        outline: false,
                        linear: linear.map(|s| s.block),
                        cutout,
                        back_faces: self.back_faces,
                        pass: drawn,
                        view: self.view.note(),
                        march_end,
                    },
                    &[inst],
                );
                if both.is_none()
                    && let Some(okey) = outline_key
                {
                    let outline_params = ModelParams {
                        double_sided: false,
                        blend: trino_core::Blend::Alpha,
                        ..*params
                    };
                    gpu.draw(
                        &ctx,
                        gpu_tnl::DrawKey {
                            model: gpu_key,
                            mesh: &mesh,
                            params: &outline_params,
                            texture: Some(okey),
                            paint: 0,
                            lit: false,
                            toon: false,
                            outline: true,
                            linear: self.linear.is_some().then_some(0),
                            cutout: false,
                            back_faces: false,
                            pass: gpu_tnl::MeshPass::Opaque,
                            view: self.view.note(),
                            march_end: f32::INFINITY,
                        },
                        &[inst],
                    );
                    self.frame_stats.tnl.pc_gpu_draws += 1;
                    self.frame_stats.tnl.pc_gpu_tris += (mesh.index_count / 3) as u32;
                }
                match &mut both {
                    Some(b) => b.draw = gpu.recorded() - 1,
                    None => {
                        self.frame_stats.tnl.pc_gpu_draws += 1;
                        self.frame_stats.tnl.pc_gpu_tris += (mesh.index_count / 3) as u32;
                        self.draw_report
                            .gpu(model.0, 1, (mesh.index_count / 3) as u32);
                        return;
                    }
                }
            }
            if !self.memory.kept.read(model.0) {
                self.times.meshes_waiting += 1;
                return;
            }
            if let Err(r) = decided.or_else(|r| both.map_or(Err(r), |_| Ok(()))) {
                self.pc_gpu_off[r.index()] += 1;
                self.draw_report
                    .cpu(model.0, 1, 1, (mesh.index_count / 3) as u32, r);
            }
            self.times.lit_draws += lit as u32;
            let kind = if let Some(set) = lit_set {
                cpu_tnl::JobKind::Lit {
                    set,
                    mask: reach,
                    gloss: params.gloss as f32 / 255.0,
                    metal: params.metal,
                    toon,
                    linear: linear.map(|s| LinearTri {
                        tint: params.tint,
                        emissive: params.emissive,
                        strength: params.emissive_strength.get(),
                        receives,
                        block: s.block,
                    }),
                }
            } else {
                cpu_tnl::JobKind::Plain
            };
            let job_ctx = push_ctx(&mut self.job_ctxs, ctx);
            let mut hull_job = outline.map(|(_, hull)| cpu_tnl::CpuJob {
                kind: cpu_tnl::JobKind::HullOutline {
                    outline: hull,
                    linear: self.linear.is_some(),
                },
                model: model.0,
                matrix: *matrix,
                params: ModelParams {
                    anim: params.anim,
                    submesh: params.submesh,
                    ..ModelParams::DEFAULT
                },
                ctx: job_ctx,
                texture: None,
                tris: (mesh.index_count / 3) as u32,
                painted: false,
                whole: false,
                swell: None,
                sway: None,
                offset: [0, 0],
                back_faces: false,
                cutoff: None,
                palette: None,
                mask: None,
                surfaces: None,
                view: self.view.cpu_note(),
            });
            // Emit the opaque hull before the main job when there is no `both`
            // record (so front faces win equal-depth ties), or after `both`'s
            // job index so `both.job` still points at the main draw.
            if both.is_none()
                && let Some(hj) = hull_job.take()
            {
                self.cpu_jobs.push(hj);
            }
            self.cpu_jobs.push(cpu_tnl::CpuJob {
                kind,
                model: model.0,
                matrix: *matrix,
                params: match linear {
                    // The tint goes whole to the shader, not through the
                    // vertex colors' 8 bits.
                    Some(_) => ModelParams {
                        tint: Color::rgba(255, 255, 255, params.tint.a),
                        ..*params
                    },
                    None => *params,
                },
                ctx: job_ctx,
                texture: texkey,
                tris: (mesh.index_count / 3) as u32,
                painted,
                whole,
                swell,
                sway,
                offset,
                back_faces: self.back_faces,
                cutoff,
                palette: palette.map(|p| p.set),
                // (Colors that weigh surface layers are not a color.)
                mask: recolor,
                surfaces: paint.map(|(_, p)| p.surf.clone()),
                view: self.view.cpu_note(),
            });
            if both.is_some()
                && let Some(hj) = hull_job.take()
            {
                self.cpu_jobs.push(hj);
            }
            self.both.extend(both);
            return;
        }
        // A console profile tessellates here: a painted instance's colors
        // (`set_draw_mask`) take the mesh's place, as in the CPU jobs.
        // (Colors that weigh surface layers are not a color.)
        let colors = (mask.as_ref())
            .and_then(|m| m.colors.as_deref())
            .filter(|_| !painted);
        let mesh = match colors {
            Some(colors) => mesh.with_colors(colors).unwrap_or(mesh),
            None => mesh,
        };
        let t0 = Instant::now();
        self.times.lit_draws += lit as u32;
        let tnl = if let Some(set) = lit_set {
            let gloss = params.gloss as f32 / 255.0;
            self.pending_surf.resize(before, None);
            let (pending, surf) = (&mut self.pending_tris, &mut self.pending_surf);
            trino_core::render3d::tessellate_surface(
                &ctx,
                &mut self.surf_scratch,
                &mesh,
                matrix,
                params,
                &mut |tri, v| {
                    pending.push(tri);
                    surf.push(Some(SurfTri {
                        v: *v,
                        gloss,
                        metal: 0,
                        set,
                        mask: reach,
                        water: false,
                        toon: None,
                        linear: None,
                        palette: false,
                    }));
                },
            )
        } else {
            let pending = &mut self.pending_tris;
            trino_core::render3d::tessellate_with(
                &ctx,
                &mut self.tnl_scratch,
                &mesh,
                matrix,
                params,
                &mut |tri| pending.push(tri),
            )
        };
        let added = &mut self.pending_tris[before..];
        trino_core::surface::place(&self.caps, params, offset, added);
        let draw = (&mesh, matrix, params);
        let tris = (before, &self.pending_tris[..]);
        (self.view).trace(&ctx, &mut self.surf_scratch, draw, None, tris);
        self.times.tnl_us += micros(t0);
        self.frame_stats.tnl.add(&tnl);
        if self.profile == SimProfile::N64 {
            // What the console does with it: its RSP overlay takes the draws
            // `rsp_eligible` accepts (the same rules, from the core); the CPU
            // transforms the rest.
            if let Ok((draws, tris)) = trino_core::render3d::rsp_plan(&ctx, &mesh, matrix, params) {
                self.n64.rsp_draws += draws;
                self.n64.rsp_tris += tris;
                // A water surface on the RSP draws the rings it can there
                // too; the others stay CPU triangles.
                if params.water.is_some() {
                    self.n64.water_draws += draws;
                    self.n64.water_tris += tris;
                    let (ring_tris, cpu) =
                        trino_core::render3d::rsp_water_rings(&ctx, &mesh, matrix, params);
                    self.n64.rsp_tris += ring_tris;
                    self.n64.cpu.add(&cpu);
                }
            } else {
                self.n64.cpu_draws += 1;
                self.n64.cpu.add(&tnl);
            }
        }
        let added = self.pending_tris.len() - before;
        self.tag_pending(before, added, texkey);
        self.tag_mix(before, added, params, None);
    }

    fn draw_mesh(&mut self, mesh: &DynamicMesh<'_>, matrix: &Mat34, params: &ModelParams) {
        let call = self.dyn_calls;
        self.dyn_calls += 1;
        let max = self.caps.max_dynamic_vertices as usize;
        if max == 0 || mesh.vertices.len() > max {
            if self.strict {
                panic!(
                    "strict mode: a dynamic mesh of {} vertices on the {:?} profile, which \
                     draws up to {max} (Caps::max_dynamic_vertices; the consoles draw none \
                     yet). Draw it as a baked model there, or split it.",
                    mesh.vertices.len(),
                    self.profile
                );
            }
            self.drop_mesh(call, mesh, DropReason::Vertices);
            return;
        }
        let finite = matrix.m.iter().flatten().all(|v| v.is_finite());
        // (A kept mesh was checked when it came, and is again if it has to be
        // read.)
        let known = self.kept.knows(mesh);
        if !finite || !known && mesh.check(max).is_err() {
            self.drop_mesh(call, mesh, DropReason::Invalid);
            return;
        }
        if mesh.is_empty() {
            if let Some(k) = mesh.keep {
                self.kept.release(k.id);
            }
            return;
        }
        if self.dyn_used + self.dyn_kept >= self.dyn_limit {
            self.drop_mesh(call, mesh, DropReason::Limit);
            return;
        }
        if let Some(held) = self.keep_mesh(mesh)
            && self.draw_kept((held, known), call, mesh, matrix, params)
        {
            return;
        }
        let (k, key) = self.dynamic_slot();
        // A draw is decided by the mesh's sphere, opacity and texture. Its
        // vertices go where they are read: straight to the GPU's stream, or
        // into a blob for what reads them on the CPU (a planar shadow now,
        // a CPU T&L job at the batch's flush). With the GPU path off the
        // blob is a certainty, so it is written once, here.
        let planar = params.shadow.casts() && self.shadows.tier() == ShadowTier::Planar;
        if planar || !self.gpu_tnl_active() {
            if !self.write_dynamic_blob(k, mesh) {
                // (Its slot is free again: the limit counts what is drawn.)
                self.dyn_used -= 1;
                self.drop_mesh(call, mesh, DropReason::Invalid);
                return;
            }
        } else {
            self.retire_dynamic(k);
            let layout = MeshLayout::without_vertices(mesh);
            self.meshes.insert(key, (Vec::new(), layout));
        }
        self.frame_stats.dynamic_meshes += 1;
        if params.shadow.casts() {
            self.cast_dynamic_shadow(key, mesh, matrix, params);
        }
        self.dyn_shape = Some(self.dynamic_shape(mesh, params));
        let (params, on_gpu, on_cpu) = self.draw_as_model(key, matrix, params);
        self.dyn_shape = None;
        if on_gpu && let Some(gpu) = &mut self.gpu {
            let at = gpu_tnl::mesh_key(key, 0);
            let bytes = gpu.write_dynamic(&self.device, &self.queue, at, mesh, &params);
            self.times.dynamic_bytes += bytes as u32;
        }
        let whole = (self.meshes.get(&key)).is_some_and(|(_, l)| l.has_vertices());
        if let Some(jobs) = on_cpu {
            if !whole && !self.write_dynamic_blob(k, mesh) {
                self.undo_jobs(jobs);
                self.frame_stats.dynamic_meshes -= 1;
                self.drop_mesh(call, mesh, DropReason::Invalid);
            }
        } else if !whole {
            // Nothing reads the slot again: no mesh without vertices stays
            // where another call could find it.
            self.retire_dynamic(k);
        }
    }

    fn write_texture(
        &mut self,
        sprite: SpriteId,
        image: &trino_core::TextureImage<'_>,
        version: u64,
    ) -> Result<trino_core::TextureWrite, trino_core::TextureRefused> {
        self.write_runtime_texture(sprite, image, version)
    }

    fn destroy_texture(&mut self, sprite: SpriteId) -> bool {
        self.destroy_runtime_texture(sprite)
    }

    fn texture_version(&self, sprite: SpriteId) -> Option<u64> {
        self.runtime_texture_version(sprite)
    }

    fn set_draw_mask(&mut self, mask: Option<u32>) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::DrawMask(mask));
            return;
        }
        self.masks.current = mask;
    }

    fn set_alpha_cutoff(&mut self, cutoff: Option<f32>) {
        self.alpha_cutoff = cutoff.filter(|_| self.caps.draw_modes).map(cut::first_kept);
    }

    fn set_lod_fade(&mut self, fade: Option<trino_core::LodFade>) -> bool {
        let fades = self.profile.is_native();
        self.fading = Fading::of(fade.filter(|_| fades));
        self.view.set_share(self.fading.share());
        fades
    }

    fn set_back_faces(&mut self, only: bool) {
        self.back_faces = only && self.caps.draw_modes;
    }

    fn set_dynamic_mesh_limit(&mut self, meshes: u32) -> u32 {
        if self.caps.max_dynamic_vertices == 0 {
            return 0;
        }
        let granted = meshes.min(trino_core::dynamic_mesh::MAX_MESHES_PER_FRAME);
        self.dyn_limit = granted as usize;
        granted
    }

    fn dropped_meshes(&self) -> &[DroppedMesh] {
        &self.dyn_dropped
    }

    fn draw_model_submeshes(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
        surfaces: &[trino_core::SubmeshSurface],
    ) {
        if surfaces.is_empty() {
            self.draw_model_matrix(model, matrix, material, params);
            return;
        }
        // The trait's loop, the shadow the first draw casts for all of them
        // knowing each one's surface: its texture may cut it.
        let draws = (surfaces.iter().enumerate()).map(|(i, s)| s.over(params).only_submesh(i));
        // (And each one's depth: a caster is cast from the deepest.)
        if params.shadow.casts()
            && (self.alpha_cutoff.is_some() || draws.clone().any(|p| self.sink_of(&p) > 0.0))
        {
            self.cast_surfaces.extend(draws.clone());
        }
        for (i, mut p) in draws.enumerate() {
            if i > 0 {
                p.shadow = trino_core::shadow::ShadowCast::None;
            }
            self.draw_model_matrix(model, matrix, material, &p);
            self.cast_surfaces.clear();
        }
    }

    fn preload_model(&mut self, model: ModelId) {
        self.make_resident(model.0);
    }

    fn draw_model_instances_with(
        &mut self,
        model: ModelId,
        instances: &[Instance],
        palettes: &[Palette],
        params: &ModelParams,
    ) {
        if !self.meshes.contains_key(&model.0) || self.fading == Fading::Nothing {
            return;
        }
        if !self.gpu_tnl_active()
            || (self.screen == 0 && self.stereo.recording)
            || self.masks.current.is_some()
        {
            // The trait's loop, counted (the CPU path and the console
            // profiles).
            for i in instances {
                let p = i.params(params, palettes);
                self.draw_model_matrix(model, &i.matrix, Material::VertexLit, &p);
                self.frame_stats.tnl.instanced += 1;
            }
            return;
        }
        // A model with submeshes is one instanced call per submesh (each
        // its own texture); its shadows are the whole model's, cast once.
        if params.submesh == 0
            && let Some(n) = self
                .meshes
                .get(&model.0)
                .map(|(_, l)| l.submesh_count())
                .filter(|&n| n > 0)
        {
            if params.shadow.casts() {
                for i in instances {
                    self.cast_shadow(model, &i.matrix, &i.params(params, palettes));
                }
            }
            let each = ModelParams {
                shadow: trino_core::shadow::ShadowCast::None,
                ..*params
            };
            for k in 0..n {
                self.draw_model_instances_with(model, instances, palettes, &each.only_submesh(k));
            }
            return;
        }
        // The GPU path: every copy it accepts goes into one instanced draw;
        // a copy it doesn't (a blending texture) takes the CPU path alone, as a
        // separate draw would.
        let mut accepted: Vec<GpuInstanceOf> = Vec::with_capacity(instances.len());
        let mut rest: Vec<(Mat34, ModelParams)> = Vec::new();
        // Their set of the linear tier, once one asked for it.
        let mut linear_slot: Option<Option<linear::Slot>> = None;
        // The accepted copies' shadows (the rest cast theirs as draws).
        let mut cast: Vec<&Instance> = Vec::new();
        self.prepare_pose(model, params);
        // A liquid's copies, as `draw_model_matrix` makes them.
        let mut liquid_copies = Vec::new();
        // (Every copy has the call's surface.)
        let (own, ramp, outline) = self.toon_parts(*params);
        let material_layers = params.layers;
        let (own, surface) = self.surface_parts(own);
        let layers = own.layers;
        let outline_key = outline.map(|(id, _)| self.outline_texkey(id));
        if params.layers.liquid().is_some() {
            let lamps = self.lamps_reach(model, params, instances.iter().map(|i| &i.matrix));
            for i in instances {
                let p = i.params(params, palettes);
                let refused = self.times.light_refused;
                let (p, liquid) = self.liquid_draw(&p, lamps).unwrap_or((p, None));
                liquid_copies.push((p, liquid, self.times.light_refused != refused));
            }
        }
        {
            let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
                self.frame_stats.not_loaded += instances.len() as u32;
                return;
            };
            let mesh = Mesh::from_layout(tmdl, layout)
                .with_submesh(params.submesh)
                .with_poses(&self.poses)
                .with_pose_cache(self.pose_cache.entries());
            let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
            if params.submesh != 0 && mesh.index_count == 0 {
                return; // a submesh the model does not have
            }
            let screen = self.current_screen_size();
            let eye = self.eye_view();
            let ctx = tnl_context(
                &mut self.tnl_ctx,
                &self.camera,
                &self.light,
                screen,
                &[],
                eye,
            );
            let per_pixel = self.caps.light_tier == LightTier::PerPixel;
            for (k, i) in instances.iter().enumerate() {
                // `counted`: it found no light set, and that is in the count.
                let (p, liquid, counted) = match liquid_copies.get(k) {
                    Some(c) => *c,
                    None => (i.params(params, palettes), None, false),
                };
                let p = ModelParams { layers, ..p };
                let whole = liquid.is_some_and(|l| l.painted)
                    || layer_set(&self.layer_sets, p.layers.0)
                        .is_some_and(|l| l.vertex_weights && l.fourth.is_some());
                let own_colors = mesh;
                let mesh = liquid.map_or(mesh, |l| l.mesh(mesh, &i.matrix));
                let sway = self.sway_of(&mesh, &p);
                let mesh = sway.map_or(mesh, |s| s.bounds(mesh, &i.matrix));
                let unlit = p.shading == trino_core::Shading::Unlit;
                // (A probe stands for plants no lamp reaches.)
                let reach = if per_pixel && !unlit && !self.probing && !self.locals.is_empty() {
                    lights::reach_mask(&mesh, &i.matrix, self.locals.as_slice())
                } else {
                    0
                };
                let texture = match liquid {
                    Some(l) => Some(l.texture(&own_colors)),
                    None => mesh
                        .texture_for(&p)
                        .filter(|t| self.sprites.contains_key(&t.0)),
                };
                // Each copy with its own colors' set.
                let palette_id = palette_of(&self.caps, &self.palettes, &mesh, &p);
                let palette = palette_id
                    .filter(|_| liquid.is_none() && !ramp)
                    .and_then(|id| {
                        palette_draw(
                            &mut self.palettes,
                            &self.queue,
                            &self.surfaces,
                            (&mut self.times, &mut self.palette_misnamed, self.strict),
                            id,
                            p.palette,
                            material_layers,
                        )
                    });
                // A palette's heights march by its material's `parallax`.
                let march = march_of(&self.surfaces, surface.filter(|_| palette.is_some()));
                let surface = surface.filter(|_| mesh.has_uvs() && palette.is_none());
                let texture = texture.or(surface.map(|_| FILL_SPRITE));
                // (As `draw_model_matrix` has it.)
                let skin = palette.map_or(texture, |_| None);
                let mut p = self.faded(skin, &mesh, &p).unwrap_or(p);
                let own_texture = texture;
                let texture = palette.map_or(texture, |_| Some(FILL_SPRITE));
                let layers = layer_set(&self.layer_sets, p.layers.0)
                    .filter(|_| texture.is_some() && self.caps.surface_layers && palette.is_none());
                let relief = layers.is_some_and(|l| l.relief_mm > 0);
                let painted = whole || layers.is_some_and(|l| l.vertex_weights);
                let pass = gpu_tnl::MeshPass::of(&mesh, &p);
                let sprite = texture.and_then(|t| self.sprites.get(&t.0));
                let cutoff = self.cut_of(texture, &p, pass);
                let cutout = cutoff.is_some() || sprite.is_some_and(|e| e.cutout);
                let alpha = sprite.is_some_and(|e| e.alpha) && !cutout;
                // Copies share the call's surface but for tint and palette,
                // so one texture state and one pose for all of them.
                if p.water.is_none()
                    && pc_gpu_decide((&ctx, &mesh, &i.matrix, &p), alpha, true).is_ok()
                {
                    if p.shadow.casts() {
                        cast.push(i);
                    }
                    // The copies share the call's lighting state, so its set.
                    let locals = lamp_list(liquid.is_none_or(|l| l.lamps), &self.locals);
                    // What this copy adds to `base_lit`, taken back if its
                    // own draw is to count it.
                    let mut based = 0;
                    let linear = match self.linear.filter(|_| !unlit) {
                        Some(l) => *linear_slot.get_or_insert_with(|| {
                            self.linear_sets.slot(linear::LinearKey::new(
                                &self.camera,
                                &self.light,
                                locals,
                                self.wetness,
                                &l,
                            ))
                        }),
                        None => {
                            based = (!unlit && self.receives(pass, &p)) as u32;
                            self.base_lit += based;
                            None
                        }
                    };
                    // The light set it reads. With none left (`lights::MAX_SETS`) it is
                    // lit per vertex by its own light, never by another draw's.
                    let refused_before = self.times.light_refused;
                    let lit_set = match linear {
                        Some(s) => Some(s.set),
                        None if per_pixel
                            && (liquid.is_some()
                                || ramp
                                || surface.is_some()
                                || palette.is_some()
                                || !unlit
                                    && (reach != 0
                                        || self.wetness > 0.0
                                        || p.gloss > 0
                                        || relief)) =>
                        {
                            let set = self.light_sets.index(lights::SetKey::new(
                                &self.camera,
                                &self.light,
                                locals,
                                self.wetness,
                            ));
                            self.times.light_refused += (set.is_none() && !counted) as u32;
                            set
                        }
                        None => None,
                    };
                    let lit = lit_set.is_some();
                    let mapped = surface.is_some() || palette.is_some();
                    let surface = surface.filter(|_| lit);
                    // (A toon ramp or a liquid took it before any set did.)
                    let shaded = palette.is_some();
                    let palette = palette.filter(|_| lit);
                    // A copy its palette can't shade draws its own texture,
                    // and is cut by it: where that one shows through, the
                    // copy's own draw decides how.
                    let own_shows_through = own_texture
                        .and_then(|t| self.sprites.get(&t.0))
                        .is_some_and(|e| e.cutout || e.alpha);
                    if shaded && palette.is_none() && own_shows_through {
                        if p.shadow.casts() {
                            cast.pop();
                        }
                        // (Its own draw counts it.)
                        self.times.light_refused = refused_before - counted as u32;
                        self.base_lit -= based;
                        rest.push((i.matrix, i.params(params, palettes)));
                        continue;
                    }
                    self.times.surface_refused += (mapped && !lit) as u32;
                    if surface.is_some_and(|s| s.orm) {
                        // (As `draw_model_matrix` has it.)
                        p.metal = 0;
                    }
                    let mut texture = texture;
                    if let Some(id) = palette_id.filter(|_| palette.is_none()) {
                        let named = surface_of(&self.surfaces, material_layers.0)
                            .and_then(|s| s.set.palette);
                        let colors = palette_colors(named, id, p.palette);
                        let of = (model.0, u32::from(p.submesh), id);
                        let (kept, walked) = (&self.memory.kept, &mut self.times.palette_means);
                        p.tint = (self.palettes).mean_tint(of, &mesh, kept, colors, p.tint, walked);
                        texture = own_texture;
                    }
                    let receives = linear.is_some() && self.receives(pass, &p);
                    let detail = detail_scale(&self.sprites, texture, &p);
                    let affine = !trino_core::render3d::split_policy(&ctx, &mesh, &p);
                    let lit_draw = lit_set.map(|set| gpu_tnl::LitDraw {
                        set,
                        mask: reach,
                        gloss: p.gloss,
                        receives,
                    });
                    self.times.lit_draws += lit as u32;
                    let inst =
                        gpu_tnl::instance(&ctx, &mesh, &i.matrix, &p, affine, detail, lit_draw);
                    let inst = gpu_tnl::whole_instance(inst, whole);
                    let swells =
                        mesh.joint_count() == 0 && liquid.is_some_and(|l| l.swell.is_some());
                    let inst = gpu_tnl::swelling_instance(inst, swells);
                    let inst = gpu_tnl::swaying_instance(inst, sway.map_or(0, |s| s.steps));
                    let time = self.water_state.time;
                    let toon = ramp && lit;
                    let tide = self.tide_of(p.layers, surface.is_some());
                    let phase = match liquid {
                        Some(l) => self.layer_phases.liquid(p.layers, time, l.linear),
                        None if toon => {
                            let fog = Some(self.light.fog).filter(|f| f.enabled());
                            (self.layer_phases).toon(p.layers, fog.map(|f| f.color))
                        }
                        None if let Some(line) = tide => self.layer_phases.tide(&p, time, line),
                        None => self.layer_phases.slot(&p, time),
                    };
                    let key = if toon {
                        Some(toon_key(texture, &p, self.tex_filter))
                    } else {
                        let layers = if ramp {
                            trino_core::LayersId::NONE
                        } else {
                            p.layers
                        };
                        let p = ModelParams { layers, ..p };
                        let key = texture.map(|t| TexKey::model(t.0, &p, self.tex_filter));
                        match (palette, surface) {
                            (Some(p), _) => key.map(|k| k.with_palette(p.slot, march)),
                            (None, Some(s)) => key.map(|k| TexKey {
                                layers: s.id.0,
                                ..k
                            }),
                            (None, None) => key,
                        }
                    };
                    let inst = match palette {
                        Some(p) => gpu_tnl::tinted_instance(inst, p.set),
                        None => inst,
                    };
                    let inst = gpu_tnl::scrolled_instance(
                        gpu_tnl::painted_instance(inst, painted),
                        p.uv_scroll.offset(self.water_state.time),
                    );
                    accepted.push((
                        moded_instance(inst, pass, linear.is_some(), cutout, cutoff),
                        key.map(|k| k.scrolled(phase)),
                        lit,
                        pass,
                        cutout,
                    ));
                } else {
                    // (Its own draw counts it.)
                    self.times.light_refused -= counted as u32;
                    rest.push((i.matrix, i.params(params, palettes)));
                }
            }
        }
        // Each with its own tint: one that blends has no holes cut in it.
        for i in cast {
            self.cast_shadow(model, &i.matrix, &i.params(params, palettes));
        }
        // The plain copies and the lit ones take different pipelines, and
        // the translucent or additive ones another pass (each copy sorted on
        // its own): one call each.
        let mut groups: [Vec<GpuInstanceOf>; 2 * gpu_tnl::MeshPass::COUNT] = Default::default();
        for a in accepted {
            groups[a.2 as usize + 2 * a.3 as usize].push(a);
        }
        for group in &groups {
            if !group.is_empty() {
                self.draw_gpu_instances(
                    model,
                    params,
                    group,
                    linear_slot.flatten().map(|s| s.block),
                    ramp,
                    outline_key,
                );
            }
        }
        if self.probing {
            return;
        }
        for (m, p) in rest {
            self.draw_model_matrix(model, &m, Material::VertexLit, &p);
            self.frame_stats.tnl.instanced += 1;
        }
    }

    fn draw_plant_runs(&mut self, runs: &[trino_core::foliage::PlantRun<'_>]) -> bool {
        // (A debug view tags copies one by one. A painted copy is drawn on
        // the CPU, and so would the probe be.)
        if !self.kept_plants
            || self.masks.current.is_some()
            || !self.gpu_tnl_active()
            || (self.screen == 0 && self.stereo.recording)
            || self.view.on()
            || self.fading == Fading::Nothing
        {
            return false;
        }
        let Some(model) = runs.first().map(|r| r.model) else {
            return true;
        };
        // (A skeleton is posed from the instance's model-view matrix, which
        // a kept plant has none of.)
        let tris = match self.meshes.get(&model.0) {
            Some((tmdl, layout)) if layout.submesh_count() == 0 => {
                let mesh = Mesh::from_layout(tmdl, layout);
                if mesh.joint_count() != 0 {
                    return false;
                }
                (mesh.index_count / 3) as u32
            }
            _ => return false,
        };
        // The runs a lamp reaches are lit copy by copy.
        let lit: Vec<bool> = runs.iter().map(|r| self.lamp_reaches(r)).collect();
        if lit.iter().all(|&l| l) {
            return false;
        }
        let near = self.camera.near_plane();
        // One plant in front of the camera, drawn the usual way, decides the
        // pipeline, the texture, the light and the context; each run's draw
        // is then that one pointed at the run's own buffer.
        let ahead = (self.camera.target - self.camera.eye).normalized();
        let at = self.camera.eye + ahead * (near * 4.0).max(2.0);
        let one = Vec3::new(1.0, 1.0, 1.0);
        let turn = trino_core::math3d::Quat::IDENTITY;
        let probe = [Instance::new(Mat34::from_trs(at, turn, one))];
        let mark = self.gpu.as_ref().map_or(0, |g| g.waiting());
        let stats = self.frame_stats;
        self.probing = true;
        self.draw_model_instances_with(model, &probe, &[], &trino_core::foliage::PLANT_PARAMS);
        self.probing = false;
        let probe = self.gpu.as_mut().and_then(|g| g.take_probe(mark));
        let (Some(probe), Some(gpu), Some((tmdl, layout))) =
            (probe, self.gpu.as_mut(), self.meshes.get(&model.0))
        else {
            self.frame_stats = stats;
            return false;
        };
        let mesh = Mesh::from_layout(tmdl, layout);
        let view = self.camera.view();
        let mut drawn = 0;
        let mut by_copy = Vec::new();
        for (run, lit) in runs.iter().zip(lit) {
            let key = run_key(run, probe.words());
            let bytes = run.run.len() * core::mem::size_of::<gpu_tnl::GpuInstance>();
            // One that is not on the GPU yet goes up within the plants' share
            // of the frame's upload budget; past it, copy by copy.
            let room = || self.memory.has_room_for_plants(bytes as u32, &self.times);
            if lit || !(gpu.keeps_plants(key) || room()) {
                by_copy.push(run);
                continue;
            }
            let centre = (run.min + run.max) * 0.5;
            let place = view.mul(&Mat34::from_trs(centre, turn, one));
            let depth = trino_core::render3d::pc_sort_depth(&mesh, &place, near);
            let t0 = Instant::now();
            let sent = gpu.push_plants((&self.device, &self.queue), &probe, key, run, depth);
            if sent > 0 {
                self.times.mesh_uploads += 1;
                self.times.mesh_upload_bytes += sent;
                self.times.mesh_upload_us += t0.elapsed().as_micros() as u32;
                self.times.plant_upload_bytes += sent;
            }
            drawn += run.count;
        }
        // The probe counted one copy.
        match drawn.checked_sub(1) {
            Some(more) => {
                self.times.kept_plants += drawn;
                self.draw_report.copies(model.0, more, tris);
                self.frame_stats.models += more;
                self.frame_stats.tnl.instanced += more;
                self.frame_stats.tnl.pc_gpu_draws += more;
                self.frame_stats.tnl.pc_gpu_tris += more * tris;
            }
            None => self.frame_stats = stats,
        }
        let mut copies = Vec::new();
        for run in by_copy {
            copies.clear();
            run.visit(|i| copies.push(i));
            let params = &trino_core::foliage::PLANT_PARAMS;
            self.draw_model_instances_with(model, &copies, &[], params);
        }
        true
    }

    fn draw_billboard(
        &mut self,
        sprite: SpriteId,
        pos: trino_core::Vec3,
        params: &trino_core::BillboardParams,
    ) {
        if let Some(r) = self.recording() {
            r.cmds.push(trino_core::stereo::StereoCmd::Billboard {
                sprite,
                pos,
                params: *params,
            });
            return;
        }
        if self.fading == Fading::Nothing {
            return;
        }
        // In a change of detail it is cut by the pattern as by its texture,
        // and one that blends fades.
        let share = self.fading.share();
        let solid = params.tint.a == 255;
        let cutoff = share
            .filter(|_| solid)
            .map(|s| Cut::at(cut::HALF).with_share(s));
        let faded = share
            .filter(|_| !solid)
            .map(|s| trino_core::BillboardParams {
                tint: s.faded_color(params.tint),
                ..*params
            });
        let params = faded.as_ref().unwrap_or(params);
        let Some(entry) = self.sprites.get(&sprite.0) else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        let (w, h) = (entry.size.0 as f32, entry.size.1 as f32);
        let uv = trino_core::render3d::region_uv(params.region, w, h);
        texture_budget(
            TextureBudget {
                sprites: &self.sprites,
                formats: &self.texture_formats,
                caps: &self.caps,
                strict: self.strict,
                profile: self.profile,
                stats: &mut self.frame_stats,
            },
            sprite,
            false,
        );
        let screen = self.current_screen_size();
        let locals = match self.caps.light_tier {
            LightTier::PerPixel => &[],
            LightTier::PerVertex => self.locals.as_slice(),
        };
        let eye = self.eye_view();
        let ctx = tnl_context(
            &mut self.tnl_ctx,
            &self.camera,
            &self.light,
            screen,
            locals,
            eye,
        );
        let Some(tris) = trino_core::render3d::billboard_with(&ctx, pos, params, uv) else {
            return;
        };
        self.frame_stats.sprites += 1;
        let texture = Some(TexKey::billboard(sprite.0, self.tex_filter));
        if self.profile.is_native() {
            // In order with the batch's deferred CPU draws.
            self.cpu_jobs.push(cpu_tnl::CpuJob {
                kind: cpu_tnl::JobKind::Ready(tris),
                model: 0,
                matrix: Mat34::IDENTITY,
                params: ModelParams::DEFAULT,
                ctx: 0,
                texture,
                tris: 2,
                painted: false,
                whole: false,
                swell: None,
                sway: None,
                offset: [0, 0],
                back_faces: false,
                cutoff,
                palette: None,
                mask: None,
                surfaces: None,
                view: self.view.cpu_note(),
            });
            return;
        }
        let before = self.pending_tris.len();
        self.pending_tris.extend_from_slice(&tris);
        self.view.cards(before, &self.pending_tris);
        self.tag_pending(before, 2, texture);
    }

    fn second_screen(&self) -> Option<Vec2> {
        self.second
            .as_ref()
            .map(|sc| Vec2::new(sc.size.0 as f32, sc.size.1 as f32))
    }

    fn set_screen(&mut self, screen: u8) {
        self.end_target();
        // Main screen first, then the second (once per frame).
        if screen == 1 && self.screen == 0 && self.second.is_some() {
            if self.stereo.recording {
                self.replay_eyes();
            } else {
                self.flush_model_batch();
                let (cmds, tris) = (
                    self.commands.len() as u32,
                    (self.tri_verts.len() / 3) as u32,
                );
                self.draw_commands(Dest::Main);
                // The frame's targets are counted already.
                self.main_cmds += cmds;
                self.main_tris += tris;
            }
            self.screen = 1;
            self.scissor = None;
        }
    }

    fn screen(&self) -> Screen {
        if self.screen == 1 {
            Screen::Bottom
        } else {
            Screen::Top
        }
    }

    fn screen_size(&self, screen: Screen) -> Option<Vec2> {
        match screen {
            Screen::Top => Some(Vec2::new(
                self.internal_size.0 as f32,
                self.internal_size.1 as f32,
            )),
            Screen::Bottom => self.second_screen(),
        }
    }

    fn safe_area(&self, screen: Screen) -> trino_core::Insets {
        let own = match (screen, self.safe_area) {
            (Screen::Top, Some(insets)) => insets,
            (Screen::Top, None) => trino_core::Insets::symmetric(
                self.caps.safe_area.0 as u16,
                self.caps.safe_area.1 as u16,
            ),
            (Screen::Bottom, _) => return trino_core::Insets::ZERO,
        };
        match &self.surface {
            Some(ss) if self.window_safe.iter().any(|v| *v > 0.0) => {
                let window = picture_insets(
                    self.internal_size,
                    (ss.config.width, ss.config.height),
                    self.window_safe,
                );
                trino_core::Insets {
                    left: own.left.max(window.left),
                    top: own.top.max(window.top),
                    right: own.right.max(window.right),
                    bottom: own.bottom.max(window.bottom),
                }
            }
            _ => own,
        }
    }

    fn precompile(
        &mut self,
        request: &trino_core::PrecompileRequest,
    ) -> trino_core::PrecompileStatus {
        PcRenderer::precompile(self, request)
    }

    fn precompile_status(&self) -> trino_core::PrecompileStatus {
        PcRenderer::precompile_status(self)
    }

    fn ui_stats(&mut self, stats: trino_core::UiStats) {
        self.ui_stats = Some(stats);
        if self.strict {
            if stats.nodes > self.caps.max_ui_nodes {
                panic!(
                    "strict mode: a UI screen laid out {} nodes, over the {:?} profile's {} \
                     (Caps::max_ui_nodes) — fewer list items or nodes; `cargo xtask ui \
                     check` reports it per target",
                    stats.nodes, self.profile, self.caps.max_ui_nodes
                );
            }
            if stats.draws > self.caps.max_ui_draws {
                panic!(
                    "strict mode: a UI screen drew {} fills, sprites and glyphs this frame, \
                     over the {:?} profile's {} (Caps::max_ui_draws) — less text or fewer \
                     nodes; `cargo xtask ui check` reports it per target",
                    stats.draws, self.profile, self.caps.max_ui_draws
                );
            }
        }
    }

    fn end_frame(&mut self) {
        self.end_target();
        // A stereo frame still on the top screen: both eyes now, then only
        // the second screen is left to render.
        let top_done = self.stereo.recording;
        if top_done {
            self.replay_eyes();
        }
        self.flush_model_batch();
        self.frame_stats.shadows = self.shadows.stats;
        (
            self.frame_stats.texture_uploads,
            self.frame_stats.texture_upload_bytes,
        ) = self.runtime.take_uploads();
        self.frame_stats.stereo = self.stereo.frame.stats(self.stereo.rec.cmds.len());
        self.frame_stats.tris =
            self.main_tris + (self.tri_verts.len() / 3) as u32 + self.frame_stats.tnl.pc_gpu_tris;
        self.last_stats = self.frame_stats;
        self.last_pc_gpu_off = self.pc_gpu_off;
        self.draw_report.frame();
        let now = self.flash_frames as f32 / 60.0;
        self.flash_frames += 1;
        if self
            .flash_monitor
            .frame(now, core::mem::take(&mut self.flash_level))
            && self.strict
        {
            eprintln!(
                "strict mode: warning: full-screen flashes more than {} times a second                  (a strobe, frame {}): photosensitive players are at risk. Draw flashes                  with trino_core::ScreenFlash, which keeps them to 3 a second under the                  player's flash_guard (issue #60).",
                trino_core::access::MAX_FLASHES_PER_SECOND,
                self.flash_frames
            );
        }
        if trino_core::trace::is_on() {
            let s = &self.frame_stats;
            trino_core::trace::counter("draws", s.models);
            trino_core::trace::counter("tris", s.tris);
            trino_core::trace::counter("pc_gpu_draws", s.tnl.pc_gpu_draws);
        }
        let t0 = Instant::now();
        trino_core::zone!("end");
        if top_done {
            self.screen = 1;
        }
        self.flush();
        self.free_doomed_textures();
        self.times.submit_us += micros(t0);
        if !self.cascades_lit
            && (self.linear.is_some() || !self.linear_sets.is_empty())
            && self.caps.shadow_tier == ShadowTier::Map
            && self.shadow_game.is_some_and(|s| s.cascades != 1)
        {
            self.cascades_lit = true;
            if !self.asked.is_empty() {
                self.follow_ups = 2;
            }
        }
        self.warm_step();
        let built = self
            .pipe_entry
            .render_thread
            .load(std::sync::atomic::Ordering::Relaxed);
        self.times.pipelines = built.wrapping_sub(self.pipes_at_begin);
        self.pipes_at_begin = built;
        if self.times.pipelines > 0 {
            // (Twice: what goes into a pass the first round builds is
            // planned once that is there.)
            self.follow_ups = 2;
        }
        self.follow_up();
        self.last_times = self.times;
        self.sun_casters.age();
        self.note_memory();
        self.free_idle_targets();
        self.release_read_meshes();
        self.age_kept_meshes();
    }

    fn draw_text(&mut self, font: FontId, pos: Vec2, text: &str, params: &TextParams) {
        if let Some(r) = self.recording_state() {
            let s = r.text(text);
            r.cmds.push(trino_core::stereo::StereoCmd::Text {
                font,
                pos,
                text: s,
                params: *params,
            });
            return;
        }
        let Some(entry) = self.fonts.get(&font.0).cloned() else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        let parsed = entry.font();
        self.in_text = true;
        trino_core::text::draw(
            self,
            trino_core::text::atlas_of(font),
            &parsed,
            pos,
            text,
            params,
        );
        self.in_text = false;
    }

    fn measure_text(&self, font: FontId, text: &str, scale: f32) -> Vec2 {
        self.fonts
            .get(&font.0)
            .map_or(Vec2::ZERO, |e| e.font().measure(text, scale))
    }

    fn stats(&self) -> FrameStats {
        self.last_stats
    }

    fn read_pixel(&mut self, x: u32, y: u32) -> Option<Color> {
        let (w, h) = self.internal_size;
        if x >= w || y >= h {
            return None;
        }
        // None where the backend can't wait for the GPU (a browser's
        // WebGPU): the self-test reports its probes as skipped there.
        let rgba = self.try_read_offscreen()?;
        let at = ((y * w + x) * 4) as usize;
        Some(Color::rgba(
            rgba[at],
            rgba[at + 1],
            rgba[at + 2],
            rgba[at + 3],
        ))
    }

    fn set_stereo(&mut self, settings: Option<&trino_core::StereoSettings>) {
        use trino_core::stereo::{StereoFrame, StereoMono};
        if self.screen != 0 || self.stereo.recording {
            return;
        }
        // A debug view is one picture, whatever slider the settings hold.
        let settings = settings.filter(|_| !self.view.on());
        // The simulated slider is up only under a preview mode.
        let hw = match self.stereo_view {
            StereoView::Off => 0.0,
            _ => self.stereo_slider,
        };
        // The PC's frame time is not the console's: the preview never drops
        // an eye for the budget.
        let mut f = StereoFrame::resolve(settings, self.caps.stereo, hw, true);
        if f.is_stereo() && self.stereo.top_drawn {
            if self.strict {
                panic!(
                    "strict mode: set_stereo came after this frame's first top-screen \
                     draw, so the frame stays mono. Call it right after begin_frame \
                     (issue #63)."
                );
            }
            f = StereoFrame::mono(StereoMono::Late);
        }
        self.stereo.frame = f;
        if f.is_stereo() {
            self.flush_model_batch();
            self.stereo.recording = true;
            *self.stereo_start = self.top_state();
        }
    }

    fn stereo_eye(&self) -> trino_core::Eye {
        self.stereo.eye
    }

    fn set_layer_depth(&mut self, depth: trino_core::LayerDepth) {
        if let Some(r) = self.recording_state() {
            r.cmds.push(trino_core::stereo::StereoCmd::Depth(depth));
            return;
        }
        self.stereo.depth = depth;
    }

    fn read_eye_pixel(&mut self, eye: trino_core::Eye, x: u32, y: u32) -> Option<Color> {
        if eye == trino_core::Eye::Mono || self.last_stats.stereo.eyes != 2 {
            return match eye {
                trino_core::Eye::Right => None,
                _ => self.read_pixel(x, y),
            };
        }
        let (w, h) = self.internal_size;
        if x >= w || y >= h {
            return None;
        }
        let rgba = self.read_eye(eye)?;
        let at = ((y * w + x) * 4) as usize;
        Some(Color::rgba(
            rgba[at],
            rgba[at + 1],
            rgba[at + 2],
            rgba[at + 3],
        ))
    }

    fn read_screen_pixel(&mut self, screen: Screen, x: u32, y: u32) -> Option<Color> {
        let Screen::Bottom = screen else {
            return self.read_pixel(x, y);
        };
        let (w, h) = self.second.as_ref()?.size;
        if x >= w || y >= h {
            return None;
        }
        let rgba = self.try_read_texture(&self.second.as_ref()?.tex, (w, h))?;
        let at = ((y * w + x) * 4) as usize;
        Some(Color::rgba(
            rgba[at],
            rgba[at + 1],
            rgba[at + 2],
            rgba[at + 3],
        ))
    }
}

/// A framebuffer read under way ([`PcRenderer::start_read_offscreen`]).
impl Drop for PcRenderer {
    fn drop(&mut self) {
        // Workers first: they hold the device and the entry.
        self.warm = precompile::Warmup::default();
        // Then the GPU: wgpu-core's queue gives the last submission about
        // 6 s at drop and panics past it, which a software adapter (WARP on
        // Windows CI) still rendering a burst of frames can exceed.
        #[cfg(not(target_arch = "wasm32"))]
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }
}

pub struct PendingRead {
    buffer: wgpu::Buffer,
    padded: u32,
    size: (u32, u32),
    /// Set by the map callback: the map's outcome.
    done: std::sync::Arc<std::sync::Mutex<Option<Result<(), String>>>>,
}

impl PendingRead {
    /// The framebuffer size being read.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
}

/// Tightly packed rows from a readback buffer whose rows are `padded`
/// bytes apart.
fn unpad_rows(data: &[u8], size: (u32, u32), padded: u32) -> Vec<u8> {
    let (w, h) = size;
    let unpadded = (w * 4) as usize;
    let mut out = Vec::with_capacity(unpadded * h as usize);
    for row in 0..h as usize {
        let start = row * padded as usize;
        out.extend_from_slice(&data[start..start + unpadded]);
    }
    out
}

/// The texel `fill_rect` stretches (a handle no asset path hashes to in
/// practice: fnv1a of a reserved name).
const FILL_SPRITE: SpriteId = SpriteId::from_path("\0trino/fill");
/// The same, treated as a masked texture is (`LiquidDraw::texture`).
const TORN_SPRITE: SpriteId = SpriteId::from_path("\0trino/torn");

/// The scissor a 2D draw is recorded under, moved with the draw (stereo's
/// layer depth shifts 2D sideways).
fn clip_at(scissor: Option<trino_core::Rect>, shift: f32) -> Option<batch::Clip> {
    scissor.map(|r| {
        batch::clip_of(trino_core::Rect {
            pos: Vec2::new(r.pos.x + shift, r.pos.y),
            size: r.size,
        })
    })
}

/// A caster of the Map tier: what the light pass draws of it.
struct MapCaster {
    /// The wind that moves it.
    sway: Option<sway::Sway>,
    model: u32,
    matrix: Mat34,
    anim: Option<trino_core::AnimRef>,
    /// Its bounding sphere, world.
    sphere: (trino_core::Vec3, f32),
    /// A dynamic mesh's: its first vertex and its indices in `map_own`.
    own: Option<(usize, std::ops::Range<usize>)>,
    /// Its parts with holes, in `map_cuts`.
    cuts: std::ops::Range<usize>,
    /// Drawn double-sided: the light sees the faces that turn away from it.
    both: bool,
    /// How far below its faces its surface writes depth, world units (0:
    /// it doesn't): where a composited frame casts it from ([`Sink`]).
    sink: f32,
}

/// What the world triangles of a caster of `model` come from, but for its
/// holes: the mesh as last written, where it is and how it is posed.
fn geometry_state(out: &mut Vec<u32>, model: u32, rev: u64, matrix: &Mat34, joints: &[Mat34]) {
    out.extend([model, rev as u32, (rev >> 32) as u32, joints.len() as u32]);
    for m in core::iter::once(matrix).chain(joints) {
        out.extend(m.m.iter().flatten().map(|v| v.to_bits()));
    }
}

/// The parts `mesh` is drawn in, as [`ModelParams::submesh`] names them: its
/// submeshes, or all of it.
fn caster_parts(mesh: &Mesh<'_>) -> std::ops::RangeInclusive<u8> {
    match mesh.submesh_count() as u8 {
        0 => 0..=0,
        n => 1..=n,
    }
}

/// The world sphere of a caster, a leaning or stretched one's too.
fn caster_sphere(mesh: &Mesh, matrix: &Mat34, any_scale: bool) -> (trino_core::Vec3, f32) {
    let mut sphere = trino_core::shadow::caster_sphere(mesh.bounds(), matrix);
    if let (true, Some((_, r))) = (any_scale, mesh.bounds()) {
        sphere.1 = r * matrix.max_stretch();
    }
    sphere
}

/// The GPU T&L path, built by the first frame that needs it.
fn new_gpu_tnl(
    device: &wgpu::Device,
    groups: [&wgpu::BindGroupLayout; 3],
    webgl2: bool,
) -> gpu_tnl::GpuTnl {
    gpu_tnl::GpuTnl::new(device, gpu_tnl::MeshSource::new(device, groups, webgl2))
}

/// Append a dynamic caster's triangles, kept in `map_own` (`pull`: moved by
/// it, with whether the draw is double-sided).
fn own_triangles(
    own: &OwnMeshes,
    (point, run): &(usize, std::ops::Range<usize>),
    cuts: &[shadow_map::CasterCut],
    out: &mut shadow_map::CasterTris,
    pull: Option<(Pull, bool)>,
    sink: Option<Sink>,
) {
    let points = &own.points[*point..];
    let world: std::borrow::Cow<'_, [[f32; 3]]> = match sink {
        Some(s) => {
            let normals = &own.normals[*point..];
            (points.iter().zip(normals).map(|(p, n)| s.moved(*p, *n))).collect()
        }
        None => points.into(),
    };
    let corners = own.indices[run.clone()].iter().map(|&i| i as usize);
    if let Some((pull, both)) = pull {
        let normals = &own.normals[*point..];
        let at = |i: usize| pull.moved(world[i], normals[i]);
        let corners = pull.kept(corners, normals, both).into_iter();
        match cuts.first() {
            Some(cut) => {
                let uvs = &own.uvs[*point..];
                out.add_cut(cut, corners.map(|i| (at(i), uvs[i])));
            }
            None => out.solid.extend(corners.map(at)),
        }
        return;
    }
    // (A dynamic mesh is one part.)
    match cuts.first() {
        Some(cut) => {
            let uvs = &own.uvs[*point..];
            out.add_cut(cut, corners.map(|i| (world[i], uvs[i])));
        }
        None => out.solid.extend(corners.map(|i| world[i])),
    }
}

/// Append the world triangles of `mesh` posed by `joints` (none: at rest),
/// the parts in `cuts` with their holes. Each vertex is placed once, in
/// `world` (scratch): a triangle list names one about six times. `pull`: as
/// [`own_triangles`]'.
//
// (Issue #370: no bake marks underground faces yet; one that does has them
// left out here, which every map of the sun and the lamps' reads.)
#[allow(clippy::too_many_arguments)]
fn world_triangles(
    mesh: &Mesh,
    joints: &[Mat34],
    matrix: &Mat34,
    sway: Option<sway::Sway>,
    cuts: &[shadow_map::CasterCut],
    world: &mut Vec<[f32; 3]>,
    out: &mut shadow_map::CasterTris,
    pull: Option<(Pull, bool)>,
    sink: Option<Sink>,
) {
    let n = joints.len();
    world.clear();
    world.extend((0..mesh.vertex_count).map(|i| {
        let p = if n > 0 {
            mesh.posed_position(i, joints, n)
        } else {
            mesh.position(i)
        };
        let w = matrix.transform_point(p);
        [w.x, w.y, w.z]
    }));
    if let Some(s) = sway {
        let root = sway::root_of(matrix);
        for (i, p) in world.iter_mut().enumerate() {
            *p = s.moved_leaf(root, *p, mesh.flutter(i));
        }
    }
    let normals: Vec<_> = if pull.is_some() || sink.is_some() {
        let to_world = matrix.normal_map();
        (0..mesh.vertex_count)
            .map(|i| to_world.apply(mesh.posed_normal(i, joints, n)).normalized())
            .collect()
    } else {
        Vec::new()
    };
    if let Some(sink) = sink {
        for (p, n) in world.iter_mut().zip(&normals) {
            *p = sink.moved(*p, *n);
        }
    }
    if let Some((pull, both)) = pull {
        for (p, n) in world.iter_mut().zip(&normals) {
            *p = pull.moved(*p, *n);
        }
        for sel in caster_parts(mesh) {
            let part = mesh.with_submesh(sel);
            let corners = (0..part.index_count).map(|k| part.index(k) as usize);
            let corners = pull.kept(corners, &normals, both).into_iter();
            match cuts.iter().find(|c| c.submesh == sel) {
                Some(c) => out.add_cut(
                    c,
                    corners.map(|i| {
                        let uv = part.uv(i);
                        (world[i], [uv.x, uv.y])
                    }),
                ),
                None => out.solid.extend(corners.map(|i| world[i])),
            }
        }
        return;
    }
    if cuts.is_empty() {
        let corners = (0..mesh.index_count).map(|k| world[mesh.index(k) as usize]);
        out.solid.extend(corners);
        return;
    }
    for sel in caster_parts(mesh) {
        let part = mesh.with_submesh(sel);
        let corners = (0..part.index_count).map(|k| part.index(k) as usize);
        match cuts.iter().find(|c| c.submesh == sel) {
            Some(c) => out.add_cut(
                c,
                corners.map(|i| {
                    let uv = part.uv(i);
                    (world[i], [uv.x, uv.y])
                }),
            ),
            None => out.solid.extend(corners.map(|i| world[i])),
        }
    }
}

/// A blank triangle (scratch arrays).
const EMPTY_TRI: ScreenTri = ScreenTri {
    pts: [Vec2::ZERO; 3],
    colors: [Color::BLACK; 3],
    depth: 0.0,
    z: [0.0; 3],
    uv: [Vec2::ZERO; 3],
    w: [1.0; 3],
};

/// Where the internal framebuffer lands in the window: nearest integer
/// upscale, centered (fractional only when the window is smaller than the
/// framebuffer). `(x, y, width, height)` in window pixels.
fn present_rect(internal: (u32, u32), surface: (u32, u32)) -> (f32, f32, f32, f32) {
    let (iw, ih) = (internal.0 as f32, internal.1 as f32);
    let (sw, sh) = (surface.0 as f32, surface.1 as f32);
    let fit = (sw / iw).min(sh / ih);
    let scale = if fit >= 1.0 { fit.floor() } else { fit };
    let (vw, vh) = (iw * scale, ih * scale);
    ((sw - vw) * 0.5, (sh - vh) * 0.5, vw, vh)
}

/// The window's unsafe borders (`left, top, right, bottom`, window
/// pixels) as picture pixels: what the letterbox's bars leave of each,
/// over the upscale, rounded up so nothing lands under a notch.
fn picture_insets(
    internal: (u32, u32),
    surface: (u32, u32),
    window: [f32; 4],
) -> trino_core::Insets {
    let (x, y, w, _) = present_rect(internal, surface);
    let k = (w / internal.0.max(1) as f32).max(1e-3);
    let inside = |inset: f32, bar: f32| ((inset - bar).max(0.0) / k).ceil() as u16;
    trino_core::Insets {
        left: inside(window[0], x),
        top: inside(window[1], y),
        right: inside(window[2], x),
        bottom: inside(window[3], y),
    }
}

/// A picture's place in the window: `(x, y, width, height)`, pixels.
type Viewport = (f32, f32, f32, f32);

/// Where the main picture and (with one) the second screen land in the
/// window: one whole-number scale for both, the second screen centered
/// under the main one (the 3DS's two screens), the pair centered.
fn present_layout(
    main: (u32, u32),
    second: Option<(u32, u32)>,
    surface: (u32, u32),
) -> (Viewport, Option<Viewport>) {
    let Some(sec) = second else {
        return (present_rect(main, surface), None);
    };
    let (tw, th) = (main.0.max(sec.0), main.1 + sec.1);
    let (x, y, w, _) = present_rect((tw, th), surface);
    let k = w / tw as f32;
    let top = (
        x + (tw - main.0) as f32 * 0.5 * k,
        y,
        main.0 as f32 * k,
        main.1 as f32 * k,
    );
    let below = (
        x + (tw - sec.0) as f32 * 0.5 * k,
        y + main.1 as f32 * k,
        sec.0 as f32 * k,
        sec.1 as f32 * k,
    );
    (top, Some(below))
}

/// A window pixel on the presented picture(s): the screen it falls on and
/// the position in that screen's pixels.
fn window_to_screen(
    main: (u32, u32),
    second: Option<(u32, u32)>,
    surface: (u32, u32),
    x: f32,
    y: f32,
) -> Option<(trino_core::Vec2, u8)> {
    let (top, below) = present_layout(main, second, surface);
    let hit = |r: (f32, f32, f32, f32), size: (u32, u32)| {
        let (u, v) = ((x - r.0) / r.2, (y - r.1) / r.3);
        ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v))
            .then(|| trino_core::Vec2::new(u * size.0 as f32, v * size.1 as f32))
    };
    if let Some(p) = hit(top, main) {
        return Some((p, 0));
    }
    let (b, s) = (below?, second?);
    hit(b, s).map(|p| (p, 1))
}

/// [`window_to_screen`] for a finger: on a screen it keeps (`screen`), or
/// picks (the one under it, else the main one), in that screen's pixels even
/// outside it.
pub fn window_to_touch(
    main: (u32, u32),
    second: Option<(u32, u32)>,
    surface: (u32, u32),
    (x, y): (f32, f32),
    screen: Option<u8>,
) -> trino_core::TouchPoint {
    let under = window_to_screen(main, second, surface, x, y).map(|(_, s)| s);
    let screen = screen.or(under).unwrap_or(0);
    let (top, below) = present_layout(main, second, surface);
    let (rect, size, screen) = match (screen, below, second) {
        (1, Some(b), Some(s)) => (b, s, 1),
        _ => (top, main, 0),
    };
    let (u, v) = ((x - rect.0) / rect.2, (y - rect.1) / rect.3);
    trino_core::TouchPoint {
        position: trino_core::Vec2::new(u * size.0 as f32, v * size.1 as f32),
        screen,
        inside: (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v),
    }
}

/// Inverse of [`present_rect`] for one window pixel.
#[cfg(test)]
fn window_to_game(
    internal: (u32, u32),
    surface: (u32, u32),
    x: f32,
    y: f32,
) -> Option<trino_core::Vec2> {
    let (vx, vy, vw, vh) = present_rect(internal, surface);
    let (u, v) = ((x - vx) / vw, (y - vy) / vh);
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return None;
    }
    Some(trino_core::Vec2::new(
        u * internal.0 as f32,
        v * internal.1 as f32,
    ))
}

#[cfg(test)]
mod headless_tests {
    /// The renderer is built and moved by value, several times over, on the
    /// main thread of a Windows game, whose stack is 1 MB. Tables by variant
    /// belong on the heap: one inside it took it to 105 KB and the packaged
    /// game overflowed before its first frame.
    #[test]
    fn the_renderer_is_small_enough_to_be_moved_on_a_small_stack() {
        let bytes = std::mem::size_of::<super::PcRenderer>();
        assert!(bytes <= 40 * 1024, "{bytes} bytes");
    }

    /// Headless renderers name nothing for the driver (GitHub #94) unless
    /// the run asks with `WGPU_DEBUG`, and keep the build's other flags.
    #[test]
    fn headless_instances_give_the_driver_no_debug_names() {
        let flags = super::headless_flags();
        let asked = std::env::var("WGPU_DEBUG").is_ok_and(|v| v != "0");
        assert_eq!(flags.contains(wgpu::InstanceFlags::DEBUG), asked);
        let rest = wgpu::InstanceFlags::from_build_config() - wgpu::InstanceFlags::DEBUG;
        if std::env::vars().all(|(k, _)| !k.starts_with("WGPU_")) {
            assert_eq!(flags, rest);
        }
    }
}

#[cfg(test)]
mod present_tests {
    use super::*;

    /// A finger maps as the pointer does, on wide phones, older screens and
    /// the usual 16:9, at every pixel scale; in the bars it keeps a position
    /// outside the picture.
    #[test]
    fn a_finger_maps_as_the_pointer_does_on_16_9_20_9_and_4_3() {
        // 16:9, 20:9 (a phone on its side, in device pixels: CSS size × the
        // density), 4:3, and a portrait phone (bars above and below).
        let outputs = [
            (1920, 1080),
            (2400, 1080),
            (800 * 3, 360 * 3),
            (2048, 1536),
            (1280, 720),
            (1080, 2400),
        ];
        for out in outputs {
            for scale in [0, 1, 2, 3] {
                let (w, h, _) = crate::sim::native_internal(out, scale);
                let (vx, vy, vw, vh) = present_rect((w, h), out);
                for (fx, fy) in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (0.999, 0.999)] {
                    let (x, y) = (vx + fx * vw, vy + fy * vh);
                    let t = window_to_touch((w, h), None, out, (x, y), None);
                    let (p, screen) = window_to_screen((w, h), None, out, x, y).unwrap();
                    assert_eq!(
                        (t.position, t.screen, t.inside),
                        (p, screen, true),
                        "{out:?}"
                    );
                    assert!((p.x - fx * w as f32).abs() < 0.5, "{out:?} {scale}: {p:?}");
                }
                // Left of the picture and below it: outside, not clamped.
                let t = window_to_touch((w, h), None, out, (vx - 8.0, vy + vh + 8.0), None);
                assert!(!t.inside, "{out:?} {scale}");
                assert!(t.position.x < 0.0 && t.position.y > h as f32, "{t:?}");
                assert_eq!(window_to_screen((w, h), None, out, vx - 8.0, vy), None);
            }
        }
        // A fixed console picture in a 20:9 window: bars at the sides.
        let t = window_to_touch((320, 240), None, (2400, 1080), (0.0, 0.0), None);
        assert!(!t.inside && t.position.x < 0.0, "{t:?}");
    }

    /// With two screens (the simulated 3DS) a finger keeps the screen it
    /// landed on when it is dragged across.
    #[test]
    fn a_finger_keeps_the_screen_it_landed_on() {
        let (main, second, out) = ((400, 240), Some((320, 240)), (800, 960));
        let (top, below) = present_layout(main, second, out);
        let below = below.unwrap();
        let at = (below.0 + 10.0, below.1 + 10.0);
        let landed = window_to_touch(main, second, out, at, None);
        assert_eq!(landed.screen, 1);
        let dragged = (top.0 + 10.0, top.1 + 10.0);
        let t = window_to_touch(main, second, out, dragged, Some(landed.screen));
        assert_eq!((t.screen, t.inside), (1, false));
        assert!(t.position.y < 0.0, "{t:?}");
    }

    /// Native pictures on real monitors: a whole-number upscale, the same
    /// in x and y (never stretched), bars only where the aspect is out of
    /// 4:3..21:9, and the pointer mapping back to the picture's corners.
    #[test]
    fn native_pictures_are_never_stretched() {
        for out in [
            (1280, 720),
            (1366, 768),
            (1920, 1080),
            (2560, 1080),
            (3440, 1440),
            (3840, 1080),
            (5120, 1440),
            (1280, 1024),
            (3840, 2160),
            (1080, 1920),
        ] {
            for scale in 0..=4 {
                let (w, h, k) = crate::sim::native_internal(out, scale);
                let (x, y, vw, vh) = present_rect((w, h), out);
                assert_eq!(
                    (vw, vh),
                    ((w * k) as f32, (h * k) as f32),
                    "{out:?} {scale}"
                );
                assert!(
                    x >= 0.0 && y >= 0.0,
                    "{out:?}: picture larger than the output"
                );
                let aspect = out.0 as f32 / out.1 as f32;
                if (crate::sim::MIN_ASPECT..=crate::sim::MAX_ASPECT).contains(&aspect) {
                    // In range: at most a few pixels of rounding per side.
                    assert!(
                        x <= k as f32 * 2.0 && y <= k as f32 * 2.0,
                        "{out:?} {scale}: {x},{y}"
                    );
                }
                let p = window_to_game((w, h), out, x + vw - 0.5, y + vh - 0.5).unwrap();
                assert!(p.x < w as f32 && p.y < h as f32 && p.x > w as f32 - 1.0);
                assert_eq!(window_to_game((w, h), out, x - 1.0, y), None);
            }
        }
        // 32:9: a 21:9 picture with side bars.
        let (w, h, k) = crate::sim::native_internal((3840, 1080), 0);
        let (x, _, _, _) = present_rect((w, h), (3840, 1080));
        assert!(x > 400.0, "side bars on 32:9 ({w}x{h} x{k}, bar {x})");
    }

    /// The 3DS profile: top 400×240 over bottom 320×240, one scale, the
    /// bottom centered; the pointer knows which screen it is on.
    #[test]
    fn two_screens_stack_and_map_the_pointer() {
        let (top, below) = present_layout((400, 240), Some((320, 240)), (1280, 960));
        // 400×480 into 1280×960: scale 2.
        assert_eq!(top, (240.0, 0.0, 800.0, 480.0));
        assert_eq!(below, Some((320.0, 480.0, 640.0, 480.0)));
        let s = Some((320, 240));
        let (p, screen) = window_to_screen((400, 240), s, (1280, 960), 250.0, 10.0).unwrap();
        assert_eq!((p.x, p.y, screen), (5.0, 5.0, 0));
        let (p, screen) = window_to_screen((400, 240), s, (1280, 960), 330.0, 500.0).unwrap();
        assert_eq!((p.x, p.y, screen), (5.0, 10.0, 1));
        // Beside the narrower bottom screen: nothing.
        assert_eq!(
            window_to_screen((400, 240), s, (1280, 960), 250.0, 600.0),
            None
        );
    }

    #[test]
    fn window_insets_become_picture_insets_past_the_letterbox() {
        // A phone in landscape, 2532×1170 device pixels, a 141 px notch on
        // the left and a 63 px home bar at the bottom; a 320×240 picture
        // at ×4 (1280×960) leaves bars of 626 px left and right and 105 px
        // top and bottom: they already cover both.
        let i = picture_insets((320, 240), (2532, 1170), [141.0, 0.0, 141.0, 63.0]);
        assert_eq!(i, trino_core::Insets::ZERO);
        // A picture of half the device pixels fills the window at ×2: the
        // notch and the home bar land inside it, halved and rounded up.
        let i = picture_insets((1266, 585), (2532, 1170), [141.0, 0.0, 141.0, 63.0]);
        assert_eq!((i.left, i.top, i.right, i.bottom), (71, 0, 71, 32));
        // Partly covered by the bar: only the rest counts.
        let i = picture_insets((640, 480), (1400, 960), [100.0, 0.0, 0.0, 0.0]);
        assert_eq!(i.left, 20);
    }

    #[test]
    fn letterboxed_integer_upscale_maps_back() {
        // 320x240 in a 1280x720 window: scale 3, 960x720 centered at x=160.
        assert_eq!(
            present_rect((320, 240), (1280, 720)),
            (160.0, 0.0, 960.0, 720.0)
        );
        let p = window_to_game((320, 240), (1280, 720), 160.0 + 30.0, 9.0).unwrap();
        assert_eq!((p.x, p.y), (10.0, 3.0));
        // The black bars are outside the picture.
        assert_eq!(window_to_game((320, 240), (1280, 720), 100.0, 10.0), None);
        assert_eq!(window_to_game((320, 240), (1280, 720), 1125.0, 10.0), None);
        // Smaller window: fractional downscale still maps corners.
        let p = window_to_game((640, 480), (320, 240), 319.0, 239.0).unwrap();
        assert!((p.x - 638.0).abs() < 0.01 && (p.y - 478.0).abs() < 0.01);
    }
}

#[cfg(test)]
mod tnl_setting_tests {
    #[test]
    fn trino_pc_tnl_cpu_turns_the_gpu_path_off() {
        for v in [None, Some("gpu"), Some("auto"), Some("1"), Some("")] {
            assert!(super::pc_tnl_setting(v), "{v:?}");
        }
        for v in ["cpu", "0", "off"] {
            assert!(!super::pc_tnl_setting(Some(v)), "{v}");
        }
    }
}

#[cfg(test)]
mod webgl2_tests {
    use super::*;

    /// Every entry point of `source` through naga's GLSL ES 3.00 backend,
    /// the one wgpu's GL backend runs in a browser without WebGPU. `Err`
    /// names the first entry point that doesn't translate.
    pub(super) fn glsl_es_300(source: &str) -> Result<usize, String> {
        use naga::back::glsl;
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|e| format!("{e:?}"))?;
        let options = glsl::Options {
            version: glsl::Version::Embedded {
                version: 300,
                is_webgl: true,
            },
            ..Default::default()
        };
        for ep in &module.entry_points {
            let pipeline = glsl::PipelineOptions {
                shader_stage: ep.stage,
                entry_point: ep.name.clone(),
                multiview: None,
            };
            let mut out = String::new();
            glsl::Writer::new(
                &mut out,
                &module,
                &info,
                &options,
                &pipeline,
                naga::proc::BoundsCheckPolicies::default(),
            )
            .and_then(|mut w| w.write().map(|_| ()))
            .map_err(|e| format!("{}: {e}", ep.name))?;
            // (The writer writes these for ES 3.00 too, without a word:
            // the browser's compiler is the first to say.)
            if let Some(name) = later_builtin(&out) {
                return Err(format!("{}: `{name}` is not in GLSL ES 3.00", ep.name));
            }
        }
        Ok(module.entry_points.len())
    }

    /// A built-in function of GLSL ES 3.10 or 3.20 that `glsl` calls.
    fn later_builtin(glsl: &str) -> Option<&'static str> {
        const LATER: [&str; 18] = [
            "bitfieldExtract",
            "bitfieldInsert",
            "bitfieldReverse",
            "bitCount",
            "findLSB",
            "findMSB",
            "packUnorm4x8",
            "packSnorm4x8",
            "unpackUnorm4x8",
            "unpackSnorm4x8",
            "textureGather",
            "textureGatherOffset",
            "umulExtended",
            "imulExtended",
            "uaddCarry",
            "frexp",
            "ldexp",
            "fma",
        ];
        let name_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        LATER.into_iter().find(|name| {
            glsl.match_indices(name).any(|(at, _)| {
                let before = at.checked_sub(1).map(|i| glsl.as_bytes()[i]);
                !before.is_some_and(name_byte) && glsl[at + name.len()..].starts_with('(')
            })
        })
    }

    /// The linear tier's maps with the sun's cascades (and `lamps`').
    fn cascaded(lamps: bool) -> linear::Maps {
        linear::Maps {
            lamps,
            cascades: true,
        }
    }

    /// The scene, AO and GPU T&L shaders as the WebGL2 renderer builds them
    /// (`depth_as_float`) translate to GLSL ES 3.00, entry point by entry
    /// point — and the scene shader as written would not: its depth read is
    /// why the transform exists (the browser's first run failed there).
    #[test]
    fn webgl2_shaders_translate_to_glsl_es_300() {
        let later = glsl_es_300(
            "@fragment fn f(@location(0) @interpolate(flat) x: i32) -> @location(0) vec4<f32> \
             { return vec4<f32>(f32(extractBits(x, 0u, 8u))); }",
        );
        assert!(later.unwrap_err().contains("bitfieldExtract"));
        for (name, source) in [
            ("shaders.wgsl", SCENE_WGSL),
            ("ao.wgsl", include_str!("ao.wgsl")),
            ("atmosphere.wgsl", include_str!("atmosphere.wgsl")),
            ("shaders_tnl.wgsl", gpu_tnl::MESH_WGSL),
            ("shaders_tnl water", gpu_tnl::MESH_WATER_WGSL),
            ("depth_blit", depth_blit::SHADER),
            ("shadow layer copy", cascades::COPY_WGSL),
            ("upscale.wgsl", upscale::SHADER),
            (
                "cvd (deuteranopia)",
                &cvd::shader(trino_core::CvdMode::Deuteranopia),
            ),
            ("stereo compose", stereo::SHADER),
            ("post.wgsl", post::SHADER),
            ("shadow casters, cut", shadow_map::LIGHT_CUT_WGSL),
            ("lamp shadow casters, cut", lamp_map::CUT_WGSL),
            (
                "cvd filter (tritanopia)",
                &cvd::shader_for(trino_core::CvdMode::Tritanopia, CvdKind::Correct),
            ),
        ] {
            let n = glsl_es_300(&depth_as_float(source)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(n > 0, "{name}");
        }
        // The linear blend's twins as `blend.rs` builds them (ADR 0068).
        for (name, source) in [
            ("shaders.wgsl", blend::scene_wgsl(true)),
            ("shaders_tnl.wgsl", blend::twin(gpu_tnl::MESH_WGSL)),
            (
                "shaders_tnl water",
                blend::twin(&depth_as_float(gpu_tnl::MESH_WATER_WGSL)),
            ),
            (
                "linear light",
                blend::twin(&linear::tri_wgsl(true, linear::Terms::Tabled)),
            ),
            (
                "linear light mesh",
                blend::twin(&linear::mesh_wgsl(linear::Terms::Tabled)),
            ),
            ("copies", blend::copy_wgsl(false)),
            ("occlusion", ao::linear_wgsl(false, true)),
            ("atmosphere", atmosphere::over_wgsl(false, true)),
            ("shadow map", shadow_map::over_wgsl(false, true)),
            (
                "shadow cascades",
                shadow_map::over_cascade_wgsl(false, true),
            ),
            (
                "linear light, cascades",
                blend::twin(&cascaded(true).on(linear::tri_wgsl(true, linear::Terms::Tabled))),
            ),
            ("once per pixel", once::wgsl(false)),
        ] {
            let n = glsl_es_300(&source).unwrap_or_else(|e| panic!("{name} (linear blend): {e}"));
            assert!(n > 0, "{name}");
        }
        // The sun's cascades (ADR 0135), in both tiers; the base composite
        // also as the other backends read it.
        for (name, source) in [
            ("cascades composite", shadow_map::cascade_wgsl(false, true)),
            (
                "cascades, linear",
                cascaded(false).on(linear::tri_wgsl(true, linear::Terms::Plain)),
            ),
            (
                "cascades, linear mesh",
                cascaded(true).on(linear::mesh_wgsl(linear::Terms::Measured)),
            ),
        ] {
            let n = glsl_es_300(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(n > 0, "{name}");
        }
        // The bands' and outline's (ADR 0115), and their twins.
        let plain = linear::Maps::default();
        let lamps = linear::Maps {
            lamps: true,
            ..plain
        };
        for (name, source) in [
            ("bands", toon::tri_base_wgsl(true)),
            ("bands, mesh", toon::MESH_BASE_WGSL.to_string()),
            ("bands, linear", toon::tri_linear_wgsl(true, plain)),
            ("bands, linear, lamps", toon::tri_linear_wgsl(true, lamps)),
            (
                "bands, linear, cascades",
                toon::tri_linear_wgsl(true, cascaded(true)),
            ),
            ("bands, linear mesh", toon::mesh_linear_wgsl(plain)),
            ("bands, linear mesh, lamps", toon::mesh_linear_wgsl(lamps)),
            (
                "bands, linear mesh, cascades",
                toon::mesh_linear_wgsl(cascaded(false)),
            ),
            ("outline", toon::outline_wgsl(false)),
            ("outline, linear", toon::outline_wgsl(true)),
        ] {
            for (twin, source) in [("", source.clone()), (" twin", blend::twin(&source))] {
                let n = glsl_es_300(&source).unwrap_or_else(|e| panic!("{name}{twin}: {e}"));
                assert!(n > 0, "{name}{twin}");
            }
        }
        // The debug views' (ADR 0119), on each T&L path.
        for view in trino_core::DebugView::active() {
            use debug_view::Read;
            let reads = [Read::Plain, Read::Maps, Read::Palette];
            for (mesh, read) in reads.into_iter().flat_map(|r| [(false, r), (true, r)]) {
                let what = format!("view {} (mesh: {mesh}, read: {read:?})", view.key());
                let source = debug_view::wgsl(view, mesh, read, true);
                let n = glsl_es_300(&source).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert!(n > 0, "{what}");
            }
        }
        glsl_es_300(&debug_view::show_wgsl()).unwrap_or_else(|e| panic!("show a view: {e}"));
        let raw = glsl_es_300(SCENE_WGSL).unwrap_err();
        assert!(raw.contains("fs_water"), "{raw}");
        // The GPU T&L path's water reads the same depth copy: the same.
        let raw = glsl_es_300(gpu_tnl::MESH_WATER_WGSL).unwrap_err();
        assert!(raw.contains("fs_mesh_water"), "{raw}");
        // The shadow map's composite as `MapPass::new` builds it for
        // WebGL2: the scene depth and the blocker search's map read
        // through nearest samplers (#86).
        let map = |s: &str| s.replace("SHADOWMAP", "texture_depth_2d");
        let wgsl = include_str!("shadow_map.wgsl");
        let webgl2 = map(&shadow_map::map_read_as_float(&depth_as_float(wgsl)));
        let n = glsl_es_300(&webgl2).unwrap_or_else(|e| panic!("shadow_map.wgsl: {e}"));
        assert!(n > 0);
        // ...and as written it would not: naga has no GLSL for a depth
        // texture's `textureLoad`, which is why the map read is rewritten.
        let raw = glsl_es_300(&map(&depth_as_float(wgsl))).unwrap_err();
        assert!(raw.contains("textureLoad"), "{raw}");
    }

    /// 32-bit float targets only where the adapter draws, blends, filters
    /// and resolves them, and only with WebGPU's feature: WebGL2's backend
    /// has none to list, and says what the format does.
    #[test]
    fn packed_targets_need_every_use_the_scene_makes() {
        use wgpu::TextureFormatFeatureFlags as F;
        use wgpu::TextureUsages as U;
        let all = wgpu::TextureFormatFeatures {
            allowed_usages: U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
            flags: F::BLENDABLE | F::FILTERABLE | F::MULTISAMPLE_RESOLVE | F::MULTISAMPLE_X4,
        };
        assert!(packed_renders(&all, true, false), "WebGPU, Vulkan");
        assert!(packed_renders(&all, false, true), "WebGL2");
        assert!(!packed_renders(&all, false, false), "WebGPU without it");
        for missing in [
            F::BLENDABLE,
            F::FILTERABLE,
            F::MULTISAMPLE_RESOLVE,
            F::MULTISAMPLE_X4,
        ] {
            let mut less = all;
            less.flags -= missing;
            assert!(!packed_renders(&less, true, false), "without {missing:?}");
        }
        let mut less = all;
        less.allowed_usages -= U::RENDER_ATTACHMENT;
        assert!(!packed_renders(&less, true, true));
    }

    /// The transform adds one nearest sampler per depth texture, at the
    /// binding the bind groups give it, and reads the red channel.
    #[test]
    fn depth_reads_go_through_the_nearest_sampler() {
        let water = depth_as_float(SCENE_WGSL);
        assert!(!water.contains("texture_depth_2d"));
        let (water_slot, ao_slot) = NEAREST_DEPTH_BINDING;
        assert!(
            water.contains(&format!(
                "@group(3) @binding({water_slot}) var s_t_scene_depth: sampler;"
            )),
            "the water's sampler"
        );
        assert!(water.contains("textureSampleLevel(t_scene_depth, s_t_scene_depth"));
        // The MSAA variants of ao.wgsl (no WebGL2 there): what wgpu is given.
        for (name, source) in [
            ("ao.wgsl (msaa)", ao::wgsl(true, false)),
            ("ao.wgsl (msaa, linear)", ao::linear_wgsl(true, false)),
            ("ao.wgsl (depth copy)", ao::copy_wgsl()),
        ] {
            let module =
                naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let ao = depth_as_float(include_str!("ao.wgsl"));
        assert!(ao.contains(&format!(
            "@group(0) @binding({ao_slot}) var s_t_depth: sampler;"
        )));
        // The atmosphere's one depth read goes the same way (ADR 0048).
        let air = depth_as_float(include_str!("atmosphere.wgsl"));
        assert!(air.contains(&format!(
            "@group(0) @binding({ao_slot}) var s_t_depth: sampler;"
        )));
        assert!(!air.contains("textureLoad(t_depth"));
        // A shader without a depth read is left as it was.
        let tnl = gpu_tnl::MESH_WGSL;
        assert_eq!(
            depth_as_float(tnl),
            tnl.replace("texture_depth_2d", "texture_2d<f32>")
        );
        assert_eq!(
            depth_sample_type(true),
            wgpu::TextureSampleType::Float { filterable: false }
        );
        assert_eq!(depth_sample_type(false), wgpu::TextureSampleType::Depth);
    }

    #[test]
    fn web_backends_parse_from_the_page_query() {
        assert_eq!(WebBackend::parse("auto"), Some(WebBackend::Auto));
        assert_eq!(WebBackend::parse("WebGPU"), Some(WebBackend::WebGpu));
        assert_eq!(WebBackend::parse("webgl"), Some(WebBackend::WebGl2));
        assert_eq!(WebBackend::parse("vulkan"), None);
        // ETC2 and ASTC uploads for phones, by their device features.
        assert_eq!(CompressedFormat::Etc2Rgb8.block_bytes(), 8);
        assert_eq!(CompressedFormat::Astc4x4.block_bytes(), 16);
        assert_eq!(
            CompressedFormat::Astc4x4.feature(),
            wgpu::Features::TEXTURE_COMPRESSION_ASTC
        );
        assert!(CompressedFormat::Bc7.is_bc() && !CompressedFormat::Etc2Rgba8.is_bc());
    }
}

#[cfg(test)]
mod batch_order_tests {
    use super::*;
    use trino_core::Vec2;

    fn tri(depth: f32, alpha: u8) -> ScreenTri {
        ScreenTri {
            pts: [Vec2::new(0.0, 0.0); 3],
            colors: [Color::rgba(255, 255, 255, alpha); 3],
            depth,
            z: [0.5; 3],
            uv: [Vec2::new(0.0, 0.0); 3],
            w: [depth; 3],
        }
    }

    fn tex(id: u32, clamp: bool) -> Option<TexKey> {
        Some(if clamp {
            TexKey::billboard(id, TexFilter::Bilinear)
        } else {
            TexKey::model(id, &ModelParams::DEFAULT, TexFilter::Bilinear)
        })
    }

    /// The decals over a marched surface come before everything else that
    /// blends, grouped by their surface: by depth among the other marks
    /// they would take a draw call at each switch.
    #[test]
    fn marks_over_marched_surfaces_are_grouped_before_the_blended_ones() {
        // Nearest to farthest by turns, all of one alpha texture.
        let depths = [6.0, 5.0, 4.0, 3.0, 2.0, 1.0];
        let tris: Vec<ScreenTri> = depths.iter().map(|&d| tri(d, 128)).collect();
        let on = |layers| tex(5, false).map(|t| TexKey { layers, ..t });
        // Two marched surfaces (1 and 2), and plain marks (0).
        let texs = [on(1), on(0), on(2), on(1), on(0), on(2)];
        let keys = batch_keys(&tris, &texs, &[], &[], |id| id == 5, |l| l != 0);
        let order: Vec<usize> = keys
            .iter()
            .map(|&(_, k)| trino_core::render3d::painter_index(k))
            .collect();
        assert_eq!(order, [0, 3, 2, 5, 1, 4]);
        let by_depth: Vec<bool> = keys.iter().map(|k| k.0 & BY_DEPTH != 0).collect();
        assert_eq!(by_depth, [false, false, false, false, true, true]);
        assert!(keys.iter().all(|k| k.0 >> 62 == 1));
    }

    /// A draw's order wins over the grouping: in one order the marked marks
    /// go first, and the GPU path's copies merge by the same.
    #[test]
    fn a_marks_order_wins_over_its_early_group() {
        let tris: Vec<ScreenTri> = [3.0, 2.0, 1.0].iter().map(|&d| tri(d, 128)).collect();
        let on = |layers| tex(5, false).map(|t| TexKey { layers, ..t });
        // Two marks over marched surfaces, one plain mark between them.
        let texs = [on(1), on(0), on(1)];
        let at = |order: i8| {
            Mix::of(
                &ModelParams {
                    flags: trino_core::DrawFlags::NONE.with_order(order),
                    ..ModelParams::DEFAULT
                },
                &Caps::PC,
                None,
            )
        };
        let keys = |mix: &[Mix]| batch_keys(&tris, &texs, &[], mix, |id| id == 5, |l| l != 0);
        let drawn = |mix: &[Mix]| {
            (keys(mix).iter())
                .map(|&(_, k)| trino_core::render3d::painter_index(k))
                .collect::<Vec<_>>()
        };
        // One order: the marks first.
        assert_eq!(drawn(&[at(0), at(0), at(0)]), [0, 2, 1]);
        // A mark over the plain one by its order stays over it.
        assert_eq!(drawn(&[at(5), at(0), at(0)]), [2, 1, 0]);
        // And under it.
        assert_eq!(drawn(&[at(0), at(5), at(0)]), [0, 2, 1]);
        let ones = keys(&[at(1); 3]);
        let copy = |order: i8, depth| {
            let key = trino_core::render3d::painter_key(depth, 9);
            merge_back_to_front(&ones, &[(at(order).order, key, 0)])
        };
        let (cpu, gpu) = (BlendRun::Cpu, BlendRun::Gpu(0..1));
        // A copy of a lower order, though nearer, is under both marks.
        assert_eq!(copy(0, 0.5), [gpu.clone(), cpu(0..3)]);
        // One of their order, though farther, is over them; the plain
        // triangle in front of it is over it.
        assert_eq!(copy(1, 9.0), [cpu(0..2), gpu.clone(), cpu(2..3)]);
        // One of a higher order is over all.
        assert_eq!(copy(2, 9.0), [cpu(0..3), gpu]);
    }

    /// Opaque triangles group by texture; every blended one (vertex alpha,
    /// a model texture with alpha) comes after them, farthest first across
    /// textures; a billboard's alpha is a cutout and stays opaque.
    #[test]
    fn blended_triangles_sort_after_the_opaque_ones_back_to_front() {
        // 0: near glass (untextured, alpha 128) — the old order drew it first.
        // 1: far opaque textured box. 2: mid glass with an alpha texture (5).
        // 3: far opaque untextured. 4: billboard with an alpha texture.
        // 5: farthest glass, textured with an opaque texture (7).
        let tris = [
            tri(2.0, 128),
            tri(9.0, 255),
            tri(5.0, 255),
            tri(8.0, 255),
            tri(4.0, 255),
            tri(10.0, 200),
        ];
        let texs = [
            None,
            tex(7, false),
            tex(5, false),
            None,
            tex(5, true),
            tex(7, false),
        ];
        let keys = batch_keys(&tris, &texs, &[], &[], |id| id == 5, |_| false);
        let order: Vec<usize> = keys
            .iter()
            .map(|&(_, k)| trino_core::render3d::painter_index(k))
            .collect();
        let blended: Vec<bool> = keys.iter().map(|&(k, _)| k >> 62 == 1).collect();
        // Opaque: group 0 (untextured), then texture 5 clamped (the
        // billboard), then texture 7; then the glass, far to near.
        assert_eq!(order, [3, 4, 1, 5, 2, 0]);
        assert_eq!(blended, [false, false, false, true, true, true]);
        // A draw's say comes before the depth: 3 blends though opaque and goes
        // first, 5 last.
        let at = |order: i8, blend| {
            Mix::of(
                &ModelParams {
                    flags: trino_core::DrawFlags::NONE
                        .with_order(order)
                        .when(blend, trino_core::DrawFlags::BLEND),
                    ..ModelParams::DEFAULT
                },
                &Caps::PC,
                None,
            )
        };
        let mut mix = [Mix::PLAIN; 6];
        (mix[3], mix[5]) = (at(-8, true), at(7, false));
        let order: Vec<usize> = batch_keys(&tris, &texs, &[], &mix, |id| id == 5, |_| false)
            .iter()
            .map(|&(_, k)| trino_core::render3d::painter_index(k))
            .collect();
        assert_eq!(order, [4, 1, 3, 2, 0, 5]);
        assert!(!blends(&tris[4], texs[4], |id| id == 5));
        assert!(blends(&tris[2], texs[2], |id| id == 5));
        assert!(blends(&tris[0], None, |_| false));
    }
}

#[cfg(test)]
mod relief_tests {
    use super::*;
    use trino_core::{LayersId, Parallax, Surface};

    #[test]
    fn only_a_depth_of_its_own_marches_and_only_write_depth_writes() {
        use surface::Relief;
        let entry = |depth_mm: Option<u16>, flags| SurfaceEntry {
            set: Surface {
                parallax: depth_mm.map(|depth_mm| Parallax {
                    depth_mm,
                    steps: 24,
                    fade_dm: [120, 180],
                    flags,
                }),
                ..Surface::NONE
            },
            layers: 0,
            plain: true,
        };
        let entries = [
            entry(None, 0),
            entry(Some(0), 0),
            entry(Some(0), Parallax::WRITE_DEPTH),
            entry(Some(40), Parallax::SHADOW),
            entry(Some(40), Parallax::WRITE_DEPTH),
            // No shadow of its own: nothing of it in the shader, unless layers
            // of the surface keep the march whole.
            entry(Some(40), 0),
            SurfaceEntry {
                layers: 1,
                ..entry(Some(40), 0)
            },
        ];
        let sets = [trino_core::SurfaceLayers::painted()];
        let of = |i| relief_of(&entries, &sets, LayersId::of_surface(i).0);
        let want = [
            Relief::Flat,
            Relief::Flat,
            Relief::Flat,
            Relief::March,
            Relief::Depth,
            Relief::Plain,
            Relief::March,
        ];
        assert_eq!(std::array::from_fn::<_, 7, _>(of), want);
        // A palette has no plain march.
        let kind = |palette| kind_of(&entries, &sets, LayersId::of_surface(5).0, palette).1;
        assert_eq!([kind(false), kind(true)], [Relief::Plain, Relief::March]);
        // A slot that names no surface, and plain layers.
        assert_eq!(relief_of(&entries, &sets, 0), Relief::Flat);
        let none = LayersId::of_surface(9).0;
        assert_eq!(relief_of(&entries, &sets, none), Relief::Flat);
    }
}
