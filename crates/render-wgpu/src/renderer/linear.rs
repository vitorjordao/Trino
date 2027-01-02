//! The linear-light tier's GPU side (issue #185, ADR 0067): the frame's
//! linear light sets, the sun's map bound beside them, and the pipelines of
//! `linear.wgsl` on both T&L paths. Built the first time a frame draws
//! under [`trino_core::Renderer::set_linear_light`]; a game that never does
//! creates nothing here.

use std::collections::HashMap;

use trino_core::lit::{ConeFade, LinearLight, LocalFalloff, ShadowLookup, lamp_intensity, linear};
use trino_core::render3d::{Camera3, Light};
use trino_core::{Color, LightList, LightShadow, MAX_LOCAL_LIGHTS, Vec3};

use super::batch::TexKey;
use super::blend::module;
use super::cascades::{self, CascadeFrame};
use super::family::{Family, Filler};
use super::lights::{GpuLight, SetKey};
use super::{gpu_tnl, lamp_map, shadow_map, sky};

/// The bind group's slot in each module (`LINEAR_GROUP`).
const TRI_GROUP: u32 = 2;
const MESH_GROUP: u32 = 3;

/// What a frame's linear draws compile beyond the plain light
/// ([`LinearSets::terms`]): code a frame doesn't ask for is not in its
/// modules, so its pixels are what they were before that code existed.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub(crate) enum Terms {
    #[default]
    Plain,
    /// The mirrored surroundings (ADR 0069).
    Mirrors,
    /// Those, `Reflection::grazing` and `LinearLight::metal_shine` (ADR
    /// 0083).
    Measured,
    /// All of it, and a sky mirrored by table (ADR 0089).
    Tabled,
}

impl Terms {
    pub const COUNT: usize = 4;
    /// What a game says its frames ask for.
    pub fn asked(passes: &trino_core::LinearPasses) -> Terms {
        if passes.sky_table {
            Terms::Tabled
        } else if passes.measured {
            Terms::Measured
        } else if passes.reflection {
            Terms::Mirrors
        } else {
            Terms::Plain
        }
    }

    pub const ALL: [Terms; Terms::COUNT] =
        [Terms::Plain, Terms::Mirrors, Terms::Measured, Terms::Tabled];
}

/// The shared shading for a module whose lights' slot is `group`.
fn shading(group: u32, terms: Terms) -> String {
    include_str!("linear.wgsl")
        .replace("LINEAR_GROUP", &group.to_string())
        .replace("SUNMAP", "texture_depth_2d")
        .replace("MIRRORS", &(terms >= Terms::Mirrors).to_string())
        .replace("MEASURED", &(terms >= Terms::Measured).to_string())
        .replace("TABLED", &(terms == Terms::Tabled).to_string())
}

/// The CPU path's module. The scene's other entry points come along; on
/// WebGL2 its depth reads are rewritten as the scene's own module's are.
pub(crate) fn tri_wgsl(webgl2: bool, terms: Terms) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    scene + &shading(TRI_GROUP, terms) + include_str!("linear_tri.wgsl")
}

/// The GPU T&L path's module.
pub(crate) fn mesh_wgsl(terms: Terms) -> String {
    [
        include_str!("shaders_tnl.wgsl"),
        include_str!("cut.wgsl"),
        include_str!("layers.wgsl"),
        &shading(MESH_GROUP, terms),
        include_str!("linear_mesh.wgsl"),
    ]
    .concat()
}

/// A module of the linear tier that reads the sun's map in cascades (ADR
/// 0135): `SunMap` grown by each map's rows, `sun_visible` that of
/// linear_cascades.wgsl.
pub(crate) fn cascades_on(source: String) -> String {
    let mut source = source;
    for (from, to) in [
        (
            "    debug: vec4<f32>,\n};",
            "    debug: vec4<f32>,\n    count: u32,\n    paint: u32,\n    \
             cascades: array<SunCascade, 4>,\n};",
        ),
        ("fn sun_visible(", "fn sun_visible_one("),
        (
            "return shown + (sun_map.debug.rgb - shown) * ((1.0 - visible) * sun_map.debug.w);",
            "return sun_shown(shown, visible);",
        ),
    ] {
        assert_eq!(
            source.matches(from).count(),
            1,
            "linear.wgsl's {from} moved"
        );
        source = source.replace(from, to);
    }
    source + include_str!("cascade_color.wgsl") + include_str!("linear_cascades.wgsl")
}

/// A module of the linear tier with the marked lamps' shadows.
pub(crate) fn lamps_on(source: String) -> String {
    let off = "const LAMPS: bool = false;";
    assert!(source.contains(off), "linear.wgsl's LAMPS moved");
    source.replace(off, "const LAMPS: bool = true;")
}

/// One lighting state. Must match `linear.wgsl` (`LinSet`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct LinearSet {
    to_sun: [f32; 4],
    sun: [f32; 4],
    eye: [f32; 4],
    depth: [f32; 4],
    fog: [f32; 4],
    misc: [f32; 4],
    sh: [[f32; 4]; 9],
    up: [f32; 4],
    down: [f32; 4],
    lights: [GpuLight; MAX_LOCAL_LIGHTS],
}

/// Sets a draw can choose from: what fits the 16 KB a WebGL2 uniform
/// binding may have. Must match `linear.wgsl` (`LinSets`) and fit the five
/// bits a draw names its set with.
pub(crate) const SETS_PER_BLOCK: usize = 20;
/// Blocks of sets a frame may open, one uniform buffer: a draw binds its
/// own at a dynamic offset.
pub(crate) const MAX_BLOCKS: usize = 16;
/// Lighting states a frame may draw in linear light, its render targets'
/// included. Past them a draw takes the base light ([`LinearSets::slot`]).
pub(crate) const MAX_STATES: usize = SETS_PER_BLOCK * MAX_BLOCKS;

const SETS_BYTES: u64 = (core::mem::size_of::<LinearSet>() * SETS_PER_BLOCK) as u64;
const _: () = assert!(SETS_BYTES <= 16 * 1024);
/// From one block to the next: the largest offset alignment WebGPU allows.
const BLOCK_STRIDE: u64 = SETS_BYTES.next_multiple_of(256);
const SUN_MAP_BYTES: u64 = 96;
/// `SunMap` with cascades: its rows, `count` and `paint`, and four maps'.
const SUN_CASCADE_BYTES: u64 = 112 + 4 * 96;

/// Where block `block` starts, as the bind group's dynamic offset.
pub(super) fn block_offset(block: u8) -> u32 {
    block as u32 * BLOCK_STRIDE as u32
}

/// What makes two linear draws share a set.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct LinearKey {
    pub base: SetKey,
    pub linear: LinearLight,
    /// The view matrix's third row.
    pub depth: [f32; 4],
}

impl LinearKey {
    /// `linear` is kept as it comes ([`LinearLight::finite`] is the
    /// renderer's `set_linear_light`'s to call); the lamps' intensities
    /// become the ones they shine with, so a `NaN` one still equals itself.
    pub fn new(
        camera: &Camera3,
        light: &Light,
        locals: &LightList,
        wetness: f32,
        linear: &LinearLight,
    ) -> LinearKey {
        let mut base = SetKey::new(camera, light, locals, wetness);
        let lamps = locals.as_slice();
        if lamps.iter().any(|l| l.intensity != lamp_intensity(l)) {
            let mut clean = [lamps[0]; MAX_LOCAL_LIGHTS];
            for (c, l) in clean.iter_mut().zip(lamps) {
                *c = l.with_intensity(lamp_intensity(l));
            }
            base.locals = LightList::EMPTY;
            base.locals.set(&clean[..lamps.len()], lamps.len() as u8);
        }
        LinearKey {
            base,
            linear: *linear,
            depth: camera.view().m[2],
        }
    }

    fn gpu(&self) -> LinearSet {
        let l = &self.linear;
        let v4 = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        // The base set's positions, axes and cones; the colors decoded.
        let base = self.base.gpu();
        let mut lights = base.lights;
        for (g, local) in lights.iter_mut().zip(self.base.locals.as_slice()) {
            g.color_spot = v4(linear(local.color) * local.intensity, g.color_spot[3]);
            g.cone[2] = (l.cone.resolve(l.falloff) == ConeFade::Squared) as u32 as f32;
        }
        let (sh, up, down) = l.ambient.terms();
        let fog = self.base.light.fog;
        let m = &l.reflection;
        let mirror = [m.horizon, m.sky - m.horizon, m.ground - m.horizon]
            .map(|c| c * m.strength)
            .map(|c| [c.x, c.y, c.z]);
        let mut mirror: [f32; 9] = core::array::from_fn(|i| mirror[i / 3][i % 3]);
        if let Some(slot) = l.sky_table.slot() {
            lights[0].cone[3] = slot as f32 + 1.0;
            mirror[0] = m.strength;
        }
        LinearSet {
            to_sun: v4(
                -self.base.light.dir.normalized(),
                l.shadow_strength.clamp(0.0, 1.0),
            ),
            sun: v4(l.sun, base.sun_color[3]),
            eye: base.eye,
            depth: self.depth,
            fog: v4(linear(fog.color), fog.enabled() as u32 as f32),
            misc: [
                fog.near,
                if fog.enabled() {
                    1.0 / (fog.far - fog.near)
                } else {
                    0.0
                },
                l.diffuse,
                (l.falloff == LocalFalloff::InverseSquare) as u32 as f32,
            ],
            // The mirrored surroundings ride where the harmonics have no
            // fourth number: all zeros without them.
            sh: core::array::from_fn(|i| v4(sh.c[i], mirror[i])),
            up: v4(up, l.reflection.strength.clamp(0.0, 1.0)),
            down: v4(down, measured(l)),
            lights,
        }
    }
}

/// `grazing` and `metal_shine` in the one number a set had to spare, 12
/// bits each (exact in an `f32`): 0 without them.
fn measured(l: &LinearLight) -> f32 {
    let bits = |v: f32| (v.clamp(0.0, 1.0) * 4095.0).round();
    bits(l.reflection.grazing) + 4096.0 * bits(l.metal_shine)
}

/// Where a draw finds its lighting state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Slot {
    pub block: u8,
    /// 0..[`SETS_PER_BLOCK`].
    pub set: u32,
}

/// A frame's linear sets.
#[derive(Default)]
pub(crate) struct LinearSets {
    keys: Vec<LinearKey>,
    /// Draws that found no room ([`slot`](Self::slot)).
    refused: u32,
    /// The game was told (once a run).
    warned: bool,
}

impl LinearSets {
    pub fn clear(&mut self) {
        self.keys.clear();
        self.refused = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The most any state asks for: the frame draws with the pipelines that
    /// can.
    pub fn terms(&self) -> Terms {
        let of = |k: &LinearKey| match &k.linear {
            l if l.sky_table.is_some() => Terms::Tabled,
            l if measured(l) > 0.0 => Terms::Measured,
            l if l.reflection.is_on() => Terms::Mirrors,
            _ => Terms::Plain,
        };
        self.keys.iter().map(of).max().unwrap_or_default()
    }

    /// The states in use and the draws refused.
    pub fn counts(&self) -> (u32, u32) {
        (self.keys.len() as u32, self.refused)
    }

    /// The slot of `key`: the one it already has, or the next free one.
    /// `None` once [`MAX_STATES`] others are in use: never another
    /// state's. The caller draws with the base light then; it is counted,
    /// and said once.
    pub fn slot(&mut self, key: LinearKey) -> Option<Slot> {
        // Draws come in runs of one state: the last one first.
        let i = match self.keys.iter().rposition(|k| *k == key) {
            Some(i) => i,
            None if self.keys.len() < MAX_STATES => {
                self.keys.push(key);
                self.keys.len() - 1
            }
            None => {
                self.refused += 1;
                if !self.warned {
                    self.warned = true;
                    eprintln!(
                        "[trino] linear light: more than {MAX_STATES} lighting states in a \
                         frame; the draws past them take the base light, without shadow. A \
                         state is a camera, a light, a linear light, a lamp list and a wetness."
                    );
                }
                return None;
            }
        };
        Some(Slot {
            block: (i / SETS_PER_BLOCK) as u8,
            set: (i % SETS_PER_BLOCK) as u32,
        })
    }

    /// Which of `marks` shadow a lamp some state has, in their order.
    pub fn marked(&self, marks: &[LightShadow]) -> Vec<LightShadow> {
        let lamps = || self.keys.iter().flat_map(|k| k.base.locals.as_slice());
        let used = |m: &&LightShadow| lamps().any(|l| m.is_of(l));
        marks.iter().filter(used).copied().collect()
    }

    fn blocks(&self) -> usize {
        self.keys.len().div_ceil(SETS_PER_BLOCK)
    }

    /// The buffer's bytes, block after block, up to the last set in use;
    /// the lamps of `marks` name their map.
    fn bytes(&self, marks: &[LightShadow]) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.blocks() * BLOCK_STRIDE as usize);
        for (i, block) in self.keys.chunks(SETS_PER_BLOCK).enumerate() {
            out.resize(i * BLOCK_STRIDE as usize, 0);
            for k in block {
                let mut set = k.gpu();
                if !marks.is_empty() {
                    for (g, l) in set.lights.iter_mut().zip(k.base.locals.as_slice()) {
                        let map = marks.iter().position(|m| m.is_of(l));
                        g.cone[1] = map.map_or(0.0, |i| i as f32 + 1.0);
                    }
                }
                out.extend_from_slice(bytemuck::bytes_of(&set));
            }
        }
        out
    }
}

/// The sun's maps a linear frame draws and reads.
pub(super) enum SunMaps<'a, 'd> {
    One(&'a shadow_map::MapUniform, &'a shadow_map::Draws<'d>),
    Cascades {
        params: &'a shadow_map::MapUniform,
        frame: &'a CascadeFrame,
        atlas: &'a mut cascades::Atlas,
        casters: &'a [shadow_map::Draws<'d>],
    },
}

/// What `SunMap` holds past its one map's rows with cascades: `count`,
/// `paint`, two words of padding and each map's rows.
fn cascade_uniform(p: &shadow_map::MapUniform, frame: &CascadeFrame) -> [f32; 4 + 4 * 24] {
    let mut f = [0.0; 4 + 4 * 24];
    f[0] = f32::from_bits(frame.count as u32);
    f[1] = f32::from_bits(frame.paint as u32);
    for i in 0..frame.count {
        f[4 + i * 24..4 + (i + 1) * 24].copy_from_slice(&p.cascade_rows(frame, i));
    }
    f
}

/// `SunMap` in the shader; no `look`: no map this frame, the sun reaches
/// everything. `debug`: the color the shadow's debug view paints.
fn sun_map(look: Option<&ShadowLookup>, debug: Option<Color>) -> [f32; 24] {
    let mut f = [0.0; 24];
    if let Some(l) = look {
        for (i, v) in l.matrix.m.iter().flatten().enumerate() {
            f[i] = *v;
        }
        f[12..16].copy_from_slice(&[l.offset, l.bias, l.spacing, l.distance]);
        f[16] = l.taps as f32;
        f[17] = 1.0;
        f[18] = l.across;
        f[19] = 1.0 / l.size.max(1) as f32;
        if let Some(c) = debug {
            f[20..24].copy_from_slice(&[c.r, c.g, c.b, c.a].map(|v| v as f32 / 255.0));
        }
    }
    f
}

/// Pipelines of one target (its format and samples).
pub(crate) struct LinearPipes {
    /// The CPU path's triangles: opaque, blended, additive, cutout, multiply.
    pub tri: Family<5>,
    /// The GPU path's, by [`gpu_tnl::linear_slot`].
    pub mesh: Family<{ gpu_tnl::LINEAR_MESH_PIPES }>,
}

impl LinearPipes {
    /// Take the pipelines `built` has into the ones still missing here.
    pub fn adopt(&self, built: &LinearPipes) {
        self.tri.adopt(&built.tri);
        self.mesh.adopt(&built.mesh);
    }

    pub fn families(&self) -> [Filler; 2] {
        [self.tri.filler(), self.mesh.filler()]
    }
}

/// Which shadow maps a module of the tier reads beyond the sun's one: both
/// are parts of its source ([`lamps_on`], [`cascades_on`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct Maps {
    /// Marked lamps cast shadows in it.
    pub lamps: bool,
    /// The sun's map is in cascades.
    pub cascades: bool,
}

impl Maps {
    pub const ALL: [Maps; 4] = {
        const fn maps(lamps: bool, cascades: bool) -> Maps {
            Maps { lamps, cascades }
        }
        [
            maps(false, false),
            maps(true, false),
            maps(false, true),
            maps(true, true),
        ]
    };

    pub const fn index(self) -> usize {
        self.cascades as usize * 2 + self.lamps as usize
    }

    /// `source` with these.
    pub fn on(self, source: String) -> String {
        let source = if self.lamps { lamps_on(source) } else { source };
        if self.cascades {
            cascades_on(source)
        } else {
            source
        }
    }
}

/// Which pipelines a frame's linear draws take.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Variant {
    pub terms: Terms,
    /// The maps it reads.
    pub maps: Maps,
    /// Over the post stack's float scene.
    pub hdr: bool,
    pub ms: bool,
}

impl Variant {
    pub(super) const COUNT: usize = Terms::COUNT * 16;

    pub(super) fn slot(self) -> usize {
        self.terms as usize * 16 + self.maps.index() * 4 + self.hdr as usize * 2 + self.ms as usize
    }

    /// `float`: the post stack's scene's.
    pub fn format(self, float: wgpu::TextureFormat) -> wgpu::TextureFormat {
        if self.hdr {
            float
        } else {
            super::OFFSCREEN_FORMAT
        }
    }

    pub fn samples(self) -> u32 {
        if self.ms { super::MSAA_SAMPLES } else { 1 }
    }
}

/// What the tier's modules and pipelines are built from (a precompile job
/// takes a copy).
#[derive(Clone)]
pub(crate) struct LinearSource {
    webgl2: bool,
    tri_layout: wgpu::PipelineLayout,
    mesh_layout: wgpu::PipelineLayout,
}

pub(super) struct LinearGpu {
    bgl: wgpu::BindGroupLayout,
    sets: wgpu::Buffer,
    /// Blocks `sets` holds.
    blocks: usize,
    params: wgpu::Buffer,
    compare: wgpu::Sampler,
    /// The map `bg` binds.
    map: wgpu::TextureView,
    pub bg: wgpu::BindGroup,
    light: shadow_map::LightPass,
    /// A model texture's group layout, for casters with holes.
    tex3d: wgpu::BindGroupLayout,
    /// The marked lamps' maps, once a frame had one.
    lamps: Option<lamp_map::LampPass>,
    lamp_params: wgpu::Buffer,
    lamp_view: wgpu::TextureView,
    /// The sky tables (one texel until a frame has one), their view and how
    /// they are read.
    skies: (wgpu::Texture, wgpu::TextureView, wgpu::Sampler),
    /// This frame's modules and pipelines are the lamps' ([`lamps_on`]).
    pub shadowed: bool,
    /// And the cascades' ([`cascades_on`]).
    pub cascaded: bool,
    /// The atlas `bg` binds in place of the sun's one map, by serial number.
    atlas: Option<u64>,
    /// This frame's rung: what its sets ask for, or a richer one that was
    /// ready (`PcRenderer::linear_variant`).
    pub terms: Terms,
    source: LinearSource,
    /// The modules by [`Maps::index`], then by [`Terms`]. Built with their
    /// first pipelines.
    shaders: [[Option<[wgpu::ShaderModule; 2]>; Terms::COUNT]; 4],
    /// By [`Variant::slot`].
    pipes: [Option<LinearPipes>; Variant::COUNT],
}

impl LinearGpu {
    /// The sun's and the lamps' maps, and the sky tables.
    pub(super) fn bytes(&self) -> u64 {
        self.light.bytes()
            + self.lamps.as_ref().map_or(0, |l| l.bytes())
            + super::memory::texture_bytes(&self.skies.0)
    }

    /// Let go of them, the ones `bg` holds too: the next frame that draws one
    /// makes it again.
    pub(super) fn release(&mut self, device: &wgpu::Device) {
        self.light.release();
        if let Some(l) = &mut self.lamps {
            l.release();
        }
        self.map = shadow_map::map_texture(device, (1, 1));
        self.atlas = None;
        self.lamp_view = lamp_map::array_view(&lamp_map::array(device, 1, 2));
        self.skies.0 = sky::texture(device, false);
        self.skies.1 = self.skies.0.create_view(&Default::default());
        self.rebind(device);
    }

    /// Whether it is bound over a cascades' atlas.
    pub fn holds_atlas(&self) -> bool {
        self.atlas.is_some()
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        self.bg = bind(
            device,
            &self.bgl,
            &self.sets,
            &self.params,
            (&self.map, &self.compare),
            (&self.lamp_params, &self.lamp_view),
            &self.skies,
        );
    }
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sets: &wgpu::Buffer,
    params: &wgpu::Buffer,
    sun: (&wgpu::TextureView, &wgpu::Sampler),
    lamps: (&wgpu::Buffer, &wgpu::TextureView),
    skies: &(wgpu::Texture, wgpu::TextureView, wgpu::Sampler),
) -> wgpu::BindGroup {
    let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-linear-bg"),
        layout: bgl,
        entries: &[
            entry(
                0,
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: sets,
                    offset: 0,
                    size: wgpu::BufferSize::new(SETS_BYTES),
                }),
            ),
            entry(1, params.as_entire_binding()),
            entry(2, wgpu::BindingResource::TextureView(sun.0)),
            entry(3, wgpu::BindingResource::Sampler(sun.1)),
            entry(4, lamps.0.as_entire_binding()),
            entry(5, wgpu::BindingResource::TextureView(lamps.1)),
            entry(6, wgpu::BindingResource::TextureView(&skies.1)),
            entry(7, wgpu::BindingResource::Sampler(&skies.2)),
        ],
    })
}

/// The marked lamps of a frame and what casts from them.
pub(super) struct LampFrame<'a> {
    pub marks: &'a [LightShadow],
    /// One for each mark.
    pub maps: &'a [trino_core::lamp_shadow::LampMap],
    pub casters: &'a [lamp_map::Caster],
    /// Appends a caster's world triangles.
    pub emit: &'a mut dyn FnMut(usize, &mut shadow_map::CasterTris),
    /// The groups of the textures that cut them.
    pub textures: &'a HashMap<TexKey, wgpu::BindGroup>,
}

impl LinearSource {
    /// The CPU path's module and the GPU path's.
    fn wgsl(&self, terms: Terms, maps: Maps) -> [String; 2] {
        [tri_wgsl(self.webgl2, terms), mesh_wgsl(terms)].map(|s| maps.on(s))
    }

    pub(super) fn shaders(
        &self,
        device: &wgpu::Device,
        terms: Terms,
        maps: Maps,
    ) -> [wgpu::ShaderModule; 2] {
        let [tri, mesh] = self.wgsl(terms, maps);
        [
            module(device, "linear_tri.wgsl", tri),
            module(device, "linear_mesh.wgsl", mesh),
        ]
    }

    /// The pipelines of `v` returning linear color, for a target that
    /// blends in linear light (`blend.rs`).
    pub(super) fn blend_pipes(
        &self,
        device: &wgpu::Device,
        v: Variant,
        float: wgpu::TextureFormat,
    ) -> LinearPipes {
        let [tri, mesh] = self.wgsl(v.terms, v.maps);
        let twin = |label, source: String| module(device, label, super::blend::twin(&source));
        let shaders = [
            twin("linear_tri.wgsl (linear blend)", tri),
            twin("linear_mesh.wgsl (linear blend)", mesh),
        ];
        let format = super::blend::format(v.hdr, float);
        self.build(device, &shaders, format, v.samples())
    }

    pub(super) fn build(
        &self,
        device: &wgpu::Device,
        [tri_shader, mesh_shader]: &[wgpu::ShaderModule; 2],
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> LinearPipes {
        let (dev, layout, shader) = (device.clone(), self.tri_layout.clone(), tri_shader.clone());
        let tri = Family::new(move |i| {
            let alpha = wgpu::BlendState::ALPHA_BLENDING;
            let (fs, write, blend) = [
                ("fs_linear", true, alpha),
                ("fs_linear", false, alpha),
                ("fs_linear", false, super::ADDITIVE),
                ("fs_linear_cut", true, alpha),
                ("fs_linear_mul", false, super::MULTIPLY),
            ][i];
            super::lit_tri_pipeline(
                &dev,
                &layout,
                &shader,
                ("vs_tri_linear", fs),
                (format, samples),
                write,
                blend,
            )
        });
        LinearPipes {
            tri,
            mesh: gpu_tnl::linear_pipelines(
                device,
                &self.mesh_layout,
                mesh_shader,
                samples,
                format,
            ),
        }
    }
}

impl LinearGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        tex3d: &wgpu::BindGroupLayout,
        webgl2: bool,
    ) -> LinearGpu {
        let uniform = |binding, size, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-linear-bgl"),
            entries: &[
                uniform(0, SETS_BYTES, true),
                uniform(1, SUN_CASCADE_BYTES, false),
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
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                uniform(4, lamp_map::PARAMS_BYTES, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sets = uniform_buffer(device, "trino-linear-sets", BLOCK_STRIDE);
        let params = uniform_buffer(device, "trino-linear-sun-map", SUN_CASCADE_BYTES);
        let compare = shadow_map::compare_sampler(device);
        // A frame without a map binds one texel it never reads.
        let empty = shadow_map::map_texture(device, (1, 1));
        let lamp_params = uniform_buffer(device, "trino-linear-lamp-maps", lamp_map::PARAMS_BYTES);
        let lamp_view = lamp_map::array_view(&lamp_map::array(device, 1, 2));
        let texture = sky::texture(device, false);
        let skies = (
            texture.create_view(&Default::default()),
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("trino-sky-tables"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        );
        let skies = (texture, skies.0, skies.1);
        let bg = bind(
            device,
            &bgl,
            &sets,
            &params,
            (&empty, &compare),
            (&lamp_params, &lamp_view),
            &skies,
        );
        let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let tnl = gpu_tnl::tnl_bgl(device);
        LinearGpu {
            source: LinearSource {
                webgl2,
                tri_layout: layout(
                    "trino-linear-tri-layout",
                    &[Some(globals), Some(tex3d), Some(&bgl)],
                ),
                mesh_layout: layout(
                    "trino-linear-mesh-layout",
                    &[Some(globals), Some(tex3d), Some(&tnl), Some(&bgl)],
                ),
            },
            shaders: Default::default(),
            light: shadow_map::LightPass::new(device, tex3d),
            tex3d: tex3d.clone(),
            bgl,
            sets,
            blocks: 1,
            params,
            compare,
            map: empty,
            bg,
            lamps: None,
            lamp_params,
            lamp_view,
            skies,
            shadowed: false,
            cascaded: false,
            atlas: None,
            terms: Terms::Plain,
            pipes: std::array::from_fn(|_| None),
        }
    }

    pub(super) fn pipes(&self, v: Variant) -> Option<&LinearPipes> {
        self.pipes[v.slot()].as_ref()
    }

    pub(super) fn bgl(&self) -> &wgpu::BindGroupLayout {
        &self.bgl
    }

    /// Build the pipelines of `v` if they are missing.
    pub(super) fn ensure(&mut self, device: &wgpu::Device, v: Variant, float: wgpu::TextureFormat) {
        if self.pipes(v).is_some() {
            return;
        }
        let shaders = self.shaders[v.maps.index()][v.terms as usize]
            .get_or_insert_with(|| self.source.shaders(device, v.terms, v.maps));
        let built = (self.source).build(device, shaders, v.format(float), v.samples());
        self.pipes[v.slot()] = Some(built);
    }

    /// Take pipelines built ahead (`Renderer::precompile`); those a frame
    /// built first stay.
    pub(super) fn install(&mut self, v: Variant, pipes: LinearPipes) {
        match &self.pipes[v.slot()] {
            Some(there) => there.adopt(&pipes),
            None => self.pipes[v.slot()] = Some(pipes),
        }
    }

    /// Swap the float scenes' pipelines with `parked` ones, of the other
    /// precision.
    pub(super) fn swap_hdr(&mut self, parked: &mut Vec<Option<LinearPipes>>) {
        parked.resize_with(Variant::COUNT, || None);
        for (slot, other) in self
            .pipes
            .iter_mut()
            .zip(parked)
            .enumerate()
            .filter_map(|(i, p)| {
                // (`Variant::slot`'s HDR bit.)
                (i & 2 != 0).then_some(p)
            })
        {
            std::mem::swap(slot, other);
        }
    }

    /// The pipelines at `slot` are built, and are a float scene's.
    pub(super) fn built_over_float(&self, slot: usize) -> bool {
        slot & 2 != 0 && self.pipes.get(slot).is_some_and(Option::is_some)
    }

    /// The maps this frame's modules and pipelines read.
    pub fn maps(&self) -> Maps {
        Maps {
            lamps: self.shadowed,
            cascades: self.cascaded,
        }
    }

    pub(super) fn has_lamp_pass(&self) -> bool {
        self.lamps.is_some()
    }

    /// [`install`](Self::install) for the lamps' maps.
    pub(super) fn install_lamp_pass(&mut self, pass: lamp_map::LampPass) {
        self.lamps.get_or_insert(pass);
    }

    pub(super) fn source(&self) -> LinearSource {
        self.source.clone()
    }

    /// Write the frame's sets and, with a map, draw its casters
    /// from the sun (`debug`: the shadow's debug view, in this color); bring
    /// the maps of `lamps` and the tables of `skies` up to date. Before the
    /// scene's pass. Returns the bytes uploaded and the faces of lamp maps
    /// drawn.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sets: &LinearSets,
        map: Option<SunMaps<'_, '_>>,
        debug: Option<Color>,
        lamps: Option<LampFrame<'_>>,
        zone: super::gpu_zones::Mark<'_>,
        skies: &mut sky::Skies,
    ) -> (u32, u32) {
        let mut rebind = false;
        let mut uploaded = 0;
        if sets.terms() == Terms::Tabled {
            if self.skies.0.width() < sky::WIDTH {
                self.skies.0 = sky::texture(device, true);
                self.skies.1 = self.skies.0.create_view(&Default::default());
                skies.forget_texture();
                rebind = true;
            }
            uploaded += skies.upload(queue, &self.skies.0);
        }
        if sets.blocks() > self.blocks {
            self.blocks = sets.blocks().next_power_of_two().min(MAX_BLOCKS);
            let size = self.blocks as u64 * BLOCK_STRIDE;
            self.sets = uniform_buffer(device, "trino-linear-sets", size);
            rebind = true;
        }
        let marks = lamps.as_ref().map_or(&[][..], |l| l.marks);
        let bytes = sets.bytes(marks);
        queue.write_buffer(&self.sets, 0, &bytes);
        let params = match &map {
            Some(SunMaps::One(p, _) | SunMaps::Cascades { params: p, .. }) => Some(*p),
            None => None,
        };
        let look = params.map(|p| ShadowLookup {
            offset: p.offset(),
            across: p.across(),
            ..ShadowLookup::new(&p.fit, p.map_size, p.softness, p.taps, p.distance)
        });
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&sun_map(look.as_ref(), debug)),
        );
        uploaded += bytes.len() as u32 + SUN_MAP_BYTES as u32;
        match map {
            Some(SunMaps::One(p, casters)) => {
                zone(encoder, "sun map");
                let (n, fresh) =
                    self.light
                        .encode(device, queue, encoder, casters, &p.fit.matrix, p.map_size);
                uploaded += n;
                if fresh || self.atlas.take().is_some() {
                    self.map = self.light.view().expect("just drawn").clone();
                    rebind = true;
                }
            }
            Some(SunMaps::Cascades {
                params,
                frame,
                atlas,
                casters,
            }) => {
                // (The one map's texture isn't read meanwhile.)
                self.light.release();
                let rows = cascade_uniform(params, frame);
                queue.write_buffer(&self.params, SUN_MAP_BYTES, bytemuck::cast_slice(&rows));
                uploaded += (rows.len() * 4) as u32;
                uploaded += atlas.encode(queue, encoder, frame, casters, zone);
                let (view, serial) = atlas.view().expect("ensured by the plan");
                if self.atlas != Some(serial) {
                    self.map = view.clone();
                    self.atlas = Some(serial);
                    rebind = true;
                }
            }
            // No sun map: what held the atlas lets it go.
            None => {
                if self.atlas.take().is_some() {
                    self.map = shadow_map::map_texture(device, (1, 1));
                    rebind = true;
                }
            }
        }
        let mut faces = 0;
        if let Some(l) = lamps {
            zone(encoder, "lamp maps");
            queue.write_buffer(
                &self.lamp_params,
                0,
                bytemuck::cast_slice(&lamp_map::params(l.maps)),
            );
            let pass = self
                .lamps
                .get_or_insert_with(|| lamp_map::LampPass::new(device, &self.tex3d));
            let casters = (l.casters, l.textures);
            let drawn = pass.encode(device, queue, encoder, l.maps, casters, l.emit);
            uploaded += drawn.uploaded + lamp_map::PARAMS_BYTES as u32;
            faces = drawn.faces;
            if let Some(view) = drawn.view {
                self.lamp_view = view;
                rebind = true;
            }
        }
        if rebind {
            self.rebind(device);
        }
        (uploaded, faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::LocalLight;
    use trino_core::lit::{Ambient, Reflection, SkyId, SkyTable};
    use trino_core::render3d::DEFAULT_LIGHT;

    fn key(linear: LinearLight) -> LinearKey {
        let mut locals = LightList::EMPTY;
        locals.set(
            &[LocalLight::point(Vec3::ZERO, Color::rgb(188, 0, 255), 3.0).with_intensity(4.0)],
            8,
        );
        LinearKey::new(&Camera3::DEFAULT, &DEFAULT_LIGHT, &locals, 0.25, &linear)
    }

    #[test]
    fn the_set_matches_the_shader_layout() {
        assert_eq!(
            core::mem::size_of::<LinearSet>(),
            (6 + 9 + 2) * 16 + 64 * MAX_LOCAL_LIGHTS
        );
        let s = key(LinearLight {
            sun: Vec3::new(3.0, 2.0, 1.0),
            falloff: LocalFalloff::InverseSquare,
            cone: ConeFade::Falloff,
            diffuse: 0.96,
            shadow_strength: 0.5,
            ambient: Ambient::Trilight {
                sky: Vec3::ONE,
                equator: Vec3::ONE * 0.25,
                ground: Vec3::ZERO,
            },
            reflection: Reflection {
                sky: Vec3::new(0.5, 1.0, 1.5),
                horizon: Vec3::ONE,
                ground: Vec3::ZERO,
                strength: 2.0,
                grazing: 1.0,
            },
            sky_table: SkyId::NONE,
            metal_shine: 0.5,
        })
        .gpu();
        assert_eq!(s.sun, [3.0, 2.0, 1.0, 0.25]);
        assert_eq!(s.to_sun[3], 0.5);
        assert_eq!(s.misc[2..], [0.96, 1.0]);
        assert_eq!(s.sh[0][0], 0.25);
        assert_eq!((s.up[0], s.down[0]), (0.75, -0.25));
        // The surroundings in the harmonics' fourth numbers, by strength.
        assert_eq!(s.up[3], 1.0);
        assert_eq!(
            s.sh.map(|c| c[3]),
            [2.0, 2.0, 2.0, -1.0, 0.0, 1.0, -2.0, -2.0, -2.0]
        );
        assert_eq!(s.down[3], 4095.0 + 4096.0 * 2048.0);
        // Without them those are zeros, as they always were.
        let off = key(LinearLight::DEFAULT).gpu();
        assert_eq!((off.sh.map(|c| c[3]), off.up[3]), ([0.0; 9], 0.0));
        assert_eq!(off.down[3], 0.0);
        // sRGB 188 is half of white's light, four times over; it isn't the
        // encoded 0.74 the base tier's set holds.
        assert!((s.lights[0].color_spot[0] - 2.0115).abs() < 1e-3);
        assert_eq!(s.lights[0].color_spot[1..], [0.0, 4.0, 0.0]);
        // The cone's curve, and no table; then one, under the strength.
        assert_eq!(s.lights[0].cone[2..], [1.0, 0.0]);
        assert_eq!(off.lights[0].cone[2..], [0.0, 0.0]);
        let table = key(LinearLight {
            reflection: Reflection {
                sky: Vec3::ONE * 9.0,
                strength: 3.0,
                ..Reflection::OFF
            },
            sky_table: SkyId::new(6, 1),
            ..LinearLight::DEFAULT
        })
        .gpu();
        assert_eq!((table.lights[0].cone[3], table.sh[0][3]), (7.0, 3.0));
    }

    #[test]
    fn equal_states_share_a_set() {
        let mut sets = LinearSets::default();
        let a = key(LinearLight::DEFAULT);
        let b = key(LinearLight {
            shadow_strength: 0.5,
            ..LinearLight::DEFAULT
        });
        let at = |set| Some(Slot { block: 0, set });
        assert_eq!([a, b, a].map(|k| sets.slot(k)), [at(0), at(1), at(0)]);
    }

    /// Past a block another opens; past the last one a draw gets no set,
    /// never another state's.
    #[test]
    fn states_fill_blocks_and_then_are_refused() {
        let state = |i: usize| {
            key(LinearLight {
                sun: Vec3::ONE * i as f32,
                ..LinearLight::DEFAULT
            })
        };
        let mut sets = LinearSets::default();
        for i in 0..MAX_STATES {
            let want = Slot {
                block: (i / 20) as u8,
                set: (i % 20) as u32,
            };
            assert_eq!(sets.slot(state(i)), Some(want));
        }
        assert_eq!(sets.counts(), (MAX_STATES as u32, 0));
        assert_eq!(sets.slot(state(MAX_STATES)), None);
        assert_eq!(sets.slot(state(21)), Some(Slot { block: 1, set: 1 }));
        assert_eq!(sets.counts(), (MAX_STATES as u32, 1));
        // Set 1 of block 1 is where its offset says.
        let at = block_offset(1) as usize + core::mem::size_of::<LinearSet>();
        let set: LinearSet = bytemuck::pod_read_unaligned(
            &sets.bytes(&[])[at..at + core::mem::size_of::<LinearSet>()],
        );
        assert_eq!(set.sun[0], 21.0);
        sets.clear();
        assert_eq!(sets.counts(), (0, 0));
    }

    /// A lamp takes no light away, and a `NaN` one still shares its set.
    #[test]
    fn a_lamp_without_a_real_intensity_is_dark() {
        for bad in [-3.0, f32::NAN, f32::INFINITY] {
            let mut locals = LightList::EMPTY;
            let lamp = LocalLight::point(Vec3::ZERO, Color::WHITE, 3.0);
            locals.set(&[lamp, lamp.with_intensity(bad)], 8);
            let k = LinearKey::new(
                &Camera3::DEFAULT,
                &DEFAULT_LIGHT,
                &locals,
                0.0,
                &LinearLight::DEFAULT,
            );
            let lights = k.gpu().lights;
            assert_eq!(lights[0].color_spot[0], 1.0);
            assert_eq!(lights[1].color_spot, [0.0; 4]);
            assert!(k == k, "{bad} never shares a set");
        }
    }

    /// The shader writes the texture's size down.
    #[test]
    fn the_sky_tables_match_the_shader() {
        let source = include_str!("linear.wgsl");
        let [w, h] = [SkyTable::HEIGHTS, SkyTable::ROUGHNESSES];
        for text in [
            format!("(t * 0.5 + 0.5) * {}.0 + 0.5", w - 1),
            format!("k * {h}.0 + pow(r, 2.0 / 3.0) * {}.0 + 0.5", h - 1),
            format!("vec2<f32>({}.0, {}.0)", sky::WIDTH, sky::HEIGHT),
        ] {
            assert!(source.contains(&text), "{text}");
        }
    }

    /// Prints a `== name` line before each pipeline it builds, for a driver
    /// that says what a shader compiled to (docs/TESTING.md, "Registers of a
    /// shader").
    #[test]
    #[ignore = "a measurement"]
    fn shader_stats() {
        let r = match pollster::block_on(super::super::PcRenderer::new_headless(
            super::super::SimProfile::Native,
        )) {
            Ok(r) => r,
            Err(e) => return eprintln!("skipping: {e}"),
        };
        eprintln!("adapter: {}", r.adapter_info());
        let gpu = LinearGpu::new(&r.device, &r.globals_bgl, &r.tex3d_bgl, false);
        let format = super::super::OFFSCREEN_FORMAT;
        let alpha = wgpu::BlendState::ALPHA_BLENDING;
        for lamps in [false, true] {
            for terms in Terms::ALL {
                for twin in [false, true] {
                    let source = gpu.source.wgsl(
                        terms,
                        Maps {
                            lamps,
                            cascades: false,
                        },
                    );
                    let twinned = source.map(|s| {
                        if twin {
                            super::super::blend::twin(&s)
                        } else {
                            s
                        }
                    });
                    let [tri, mesh] = twinned.map(|s| module(&r.device, "stats", s));
                    let name = |path: &str, fs: &str| {
                        let lamps = if lamps { "lamps" } else { "none" };
                        let blend = if twin { "linear" } else { "encoded" };
                        eprintln!("== {path} {terms:?} {lamps} {blend} {fs}");
                    };
                    for (fs, i) in [
                        ("fs_linear", 2),
                        ("fs_linear_cut", 6),
                        ("fs_linear_mul", 20),
                    ] {
                        name("tri", fs);
                        super::super::lit_tri_pipeline(
                            &r.device,
                            &gpu.source.tri_layout,
                            &tri,
                            ("vs_tri_linear", fs),
                            (format, 1),
                            true,
                            alpha,
                        );
                        name("mesh", fs);
                        let entries = (&mesh, &gpu.source.mesh_layout, "vs_mesh_linear", fs);
                        gpu_tnl::mesh_pipeline(&r.device, i, entries, 1, format);
                    }
                }
            }
        }
    }

    #[test]
    fn webgl2_translates_both_modules() {
        for terms in Terms::ALL {
            for (name, source) in [("tri", tri_wgsl(true, terms)), ("mesh", mesh_wgsl(terms))] {
                let n = super::super::webgl2_tests::glsl_es_300(&source)
                    .unwrap_or_else(|e| panic!("{name}, {terms:?}: {e}"));
                assert!(n > 0, "{name}, {terms:?}");
                super::super::webgl2_tests::glsl_es_300(&lamps_on(source))
                    .unwrap_or_else(|e| panic!("{name}, {terms:?}, lamps: {e}"));
            }
        }
    }
}
