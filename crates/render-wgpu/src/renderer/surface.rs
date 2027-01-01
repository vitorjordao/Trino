//! Surfaces with maps (issue #365, ADR 0121) and surface palettes (issue
//! #367, ADR 0123): the pipelines of the draws that read a normal map, a
//! packed occlusion / roughness / metalness map or a height over their
//! texture and its layers, or a palette's surfaces by vertex, on both T&L
//! paths, in the base tier and in the linear one, with their HDR, MSAA and
//! linear-blend twins.
//!
//! Their modules are copies of the four that light per pixel, with the lines
//! that read the draw's own texel, normal, gloss and metal replaced by what
//! `surface.wgsl` finds there ([`patched`]): the modules every other draw uses
//! are not touched, and nothing here exists before the first surface is drawn
//! (or `PrecompileRequest::with_surfaces`).
//!
//! A draw names its surface where others name their layers (`TexKey::layers`),
//! so what is recorded per triangle stays what it was: a segment or a mesh
//! call whose texture key is a surface's takes these pipelines and the group
//! with the maps. Only a draw lit per pixel does; any other keeps the
//! surface's layers and the pipelines of the plain draws.

use trino_core::surface_set::NO_MAP;
use trino_core::{SpriteId, Surface, SurfaceLayers, SurfaceSetting};

use super::blend::module;
use super::family::{Family, Filler};
use super::linear::{self, Terms};
use super::{MSAA_SAMPLES, OFFSCREEN_FORMAT, gpu_tnl};

/// The maps and what reads them, appended to each module.
pub(super) const WGSL: &str = concat!(
    include_str!("surface_common.wgsl"),
    include_str!("surface.wgsl")
);

/// A palette's surfaces and what reads them.
pub(super) const PALETTE_WGSL: &str = concat!(
    include_str!("surface_common.wgsl"),
    include_str!("palette.wgsl")
);

/// What fills a pixel of these modules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Fill {
    /// A surface's maps (`surface.wgsl`).
    Maps,
    /// A palette's surfaces (`palette.wgsl`).
    Palette,
}

impl Fill {
    /// What is appended to each module.
    fn wgsl(self) -> &'static str {
        match self {
            Fill::Maps => WGSL,
            Fill::Palette => PALETTE_WGSL,
        }
    }

    /// The lines that stand for the draw's own texel: `lit_by` picks the
    /// light set, `eye` and `to_sun` are read from it for the parallax, and
    /// `flat` is where a palette draw's number is ([`palette.wgsl`]).
    fn pixel(self, [lit_by, eye, to_sun, flat]: [&str; 4]) -> String {
        let call = match self {
            Fill::Maps => {
                format!("surf_pixel(in.uv, in.world, in.normal, in.weights, {eye}, {to_sun})")
            }
            Fill::Palette => {
                format!("pal_pixel(in.uv, in.world, in.normal, in.weights, u32({flat} + 0.5))")
            }
        };
        format!("let lit_by = {lit_by};\n    let sp = {call};\n    let base = sp.base;")
    }

    /// What stands for the detail layer's sample: a palette draw has none.
    fn detail(self, scale: &str) -> String {
        match self {
            Fill::Maps => format!("surf_detail(sp.uv, in.uv, {scale})"),
            Fill::Palette => "vec4<f32>(1.0)".to_string(),
        }
    }
}

/// `source` with pieces of its function `name` replaced. Each is there once,
/// or the module it copies changed and this one has to follow.
fn patched(source: &str, name: &str, edits: &[(&str, &str)]) -> String {
    let start = source
        .find(&format!("\nfn {name}("))
        .unwrap_or_else(|| panic!("no function {name}"));
    let end = start + source[start..].find("\n}\n").expect("the function's end");
    let mut body = source[start..end].to_string();
    for (from, to) in edits {
        assert_eq!(body.matches(from).count(), 1, "{name}: {from}");
        body = body.replace(from, to);
    }
    [&source[..start], &body, &source[end..]].concat()
}

const BASE: &str = "let base = textureSample(t_sprite, s_sprite, in.uv);";
const LAYERED: &str = "let surf = layered(in.uv, base, in.weights, in.world);";
const RELIEF: &str = "layer_relief(in.normal, in.world, surf.w)";

/// `fs_linear_cut` of a palette draw: its share of a change of level is over
/// the flat number, where the other draws have their gloss and detail.
fn palette_cut(source: &str) -> String {
    patched(
        source,
        "fs_linear_cut",
        &[(
            "let cut = (lin_bits(in.tint.w) >> 13u) | ((lin_bits(in.glow.w) >> 22u) << 11u);",
            "let cut = (lin_bits(in.tint.w) >> 17u) << 8u;",
        )],
    )
}

/// The linear tier's fragment over the maps or a palette.
fn linear_patched(source: &str, fill: Fill) -> String {
    let pixel = fill.pixel([
        "lin_bits(in.glow.w) & 31u",
        "lin_sets.sets[lit_by].eye.xyz",
        "lin_sets.sets[lit_by].to_sun.xyz",
        "in.tint.w",
    ]);
    let detail = fill.detail("detail_scale");
    // A palette draw's number is where the gloss and the detail's scale are.
    let scale = "let detail_scale = f32((packed >> 8u) & 31u);";
    let source = match fill {
        Fill::Maps => source.to_string(),
        Fill::Palette => patched(
            &palette_cut(source),
            "linear_color",
            &[(scale, "let detail_scale = 0.0;")],
        ),
    };
    patched(
        &source,
        "linear_color",
        &[
            (BASE, pixel.as_str()),
            (
                "textureSample(t_detail, s_detail, in.uv * max(detail_scale, 1.0))",
                detail.as_str(),
            ),
            (LAYERED, "let surf = sp.surf;"),
            (RELIEF, "sp.normal"),
            (
                "let metal = f32((bits >> 14u) & 255u) / 255.0;",
                "let metal = surf_or(sp.metal, f32((bits >> 14u) & 255u) / 255.0);",
            ),
            (
                "max(f32(packed & 255u) / 255.0, wet * 0.9)",
                "max(surf_gloss(sp.gloss, f32(packed & 255u) / 255.0), wet * 0.9)",
            ),
            ("var visible = 1.0;", "var visible = sp.self_shadow;"),
            (
                "visible = sun_visible(in.world, g,",
                "visible *= sun_visible(sp.world, g,",
            ),
            (
                "var rgb = emissive + albedo * lin_ambient(s, n) * given;",
                "var rgb = emissive + albedo * lin_ambient(s, n) * given * sp.occlusion;",
            ),
            (
                "(metal * (*l).up.w * given);",
                "(metal * (*l).up.w * given * sp.occlusion);",
            ),
            // What a surface mirrors comes from all around it, as the ambient
            // it stands in for does.
            (
                "(0.04) + (albedo - 0.04) * metal, metal);",
                "(0.04) + (albedo - 0.04) * metal, metal) * sp.occlusion;",
            ),
        ],
    )
}

/// The GPU path's vertex function `name` of a palette draw: its stream at
/// location 15 (`SurfVertex`) gives the weights and the flat number, which
/// takes the place of what `number` says.
fn palette_vertex(source: &str, name: &str, number: &str, also: &[(&str, &str)]) -> String {
    let head = format!("fn {name}(v: MeshIn, inst: InstIn)");
    let with = format!("fn {name}(v: MeshIn, inst: InstIn, @location(15) corner: vec2<u32>)");
    let mut edits = vec![
        (head.as_str(), with.as_str()),
        (
            "out.weights = m.weights;",
            "out.weights = pal_weights(corner);",
        ),
        (number, "pal_flat(corner.x, inst.palette.x),"),
    ];
    edits.extend_from_slice(also);
    // (`patched` starts past the name: the head is cut with it.)
    let at = source
        .find(&head)
        .unwrap_or_else(|| panic!("no function {name}"));
    let end = at + source[at..].find("\n}\n").expect("the function's end");
    let mut body = source[at..end].to_string();
    for (from, to) in edits {
        assert_eq!(body.matches(from).count(), 1, "{name}: {from}");
        body = body.replace(from, to);
    }
    [&source[..at], &body, &source[end..]].concat()
}

/// The CPU path's module in the base tier. The sun's diffuse is in the vertex
/// colors: what the maps change of it is a gain (`surf_gain`).
pub(crate) fn tri_base_wgsl(webgl2: bool, fill: Fill) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    let pixel = fill.pixel([
        "u32(in.params.y + 0.5) & 31u",
        "light_sets.sets[lit_by].eye.xyz",
        "-light_sets.sets[lit_by].sun_dir.xyz",
        "in.params.x",
    ]);
    let detail = fill.detail("in.tex.y");
    let lit = patched(
        &scene,
        "tri_lit_color",
        &[
            (BASE, pixel.as_str()),
            (LAYERED, "let surf = sp.surf;"),
            ("detail_texel(in.uv, in.tex)", detail.as_str()),
            (RELIEF, "sp.normal"),
            (
                "layer_relief_gain(
        in.normal,
        nr,",
                "surf_gain(
        sp,
        in.normal,",
            ),
        ],
    );
    patched(
        &lit,
        "shade_lit",
        &[
            (
                "let metal = f32(packed >> 13u) / 255.0;",
                "let metal = surf_or(surf_shine.y, f32(packed >> 13u) / 255.0);",
            ),
            (
                "max(in.params.x, wet * 0.9)",
                "max(surf_gloss(surf_shine.x, in.params.x), wet * 0.9)",
            ),
        ],
    ) + fill.wgsl()
}

/// The GPU T&L path's module in the base tier.
pub(crate) fn mesh_base_wgsl(fill: Fill) -> String {
    let pixel = fill.pixel([
        "u32(in.params.y + 0.5) & 31u",
        "light_sets.sets[lit_by].eye.xyz",
        "-light_sets.sets[lit_by].sun_dir.xyz",
        "in.params.x",
    ]);
    let detail = fill.detail("in.params.z");
    let source = gpu_tnl::MESH_WGSL;
    let source = match fill {
        Fill::Maps => source.to_string(),
        Fill::Palette => palette_vertex(
            source,
            "vs_mesh_lit",
            "f32((flags >> 8u) & 255u) / 255.0,",
            &[(
                "m.out.params.y,\n        m.out.params.z,",
                "0.0,\n        m.out.params.z,",
            )],
        ),
    };
    patched(
        &source,
        "mesh_lit_color",
        &[
            (BASE, pixel.as_str()),
            (LAYERED, "let surf = sp.surf;"),
            ("detail_factor(in.uv, in.params.z)", detail.as_str()),
            (RELIEF, "sp.normal"),
            (
                "let metal = f32(packed >> 13u) / 255.0;
    let gain = layer_relief_gain(
        in.normal,
        nr,
        -normalize((*lset).sun_dir.xyz),
        metal_ambient((*lset).sun_dir.w, metal),",
                "let lit_metal = f32(packed >> 13u) / 255.0;
    let metal = surf_or(sp.metal, lit_metal);
    let gain = surf_gain(
        sp,
        in.normal,
        -normalize((*lset).sun_dir.xyz),
        metal_ambient((*lset).sun_dir.w, lit_metal),",
            ),
            (
                "max(in.params.x, wet * 0.9)",
                "max(surf_gloss(sp.gloss, in.params.x), wet * 0.9)",
            ),
        ],
    ) + fill.wgsl()
}

fn with_lamps(source: String, lamps: bool) -> String {
    if lamps {
        linear::lamps_on(source)
    } else {
        source
    }
}

/// The CPU path's module in the linear tier.
pub(crate) fn tri_linear_wgsl(webgl2: bool, terms: Terms, lamps: bool, fill: Fill) -> String {
    let mut source = with_lamps(linear::tri_wgsl(webgl2, terms), lamps);
    if fill == Fill::Palette {
        // The number comes in the gloss's place and goes through as it is.
        source = patched(
            &source,
            "vs_tri_linear",
            &[
                ("let cut = floor(in.gloss * 0.5);", "let cut = 0.0;"),
                (
                    "lin_gloss_detail(in.gloss - cut * 2.0, f32(in.tex.y & 255u), u32(cut)),",
                    "in.gloss,",
                ),
            ],
        );
    }
    linear_patched(&source, fill) + fill.wgsl()
}

/// The GPU T&L path's module in the linear tier.
pub(crate) fn mesh_linear_wgsl(terms: Terms, lamps: bool, fill: Fill) -> String {
    let mut source = with_lamps(linear::mesh_wgsl(terms), lamps);
    if fill == Fill::Palette {
        source = palette_vertex(
            &source,
            "vs_mesh_linear",
            "lin_gloss_detail(\n            f32((flags >> 8u) & 255u) / 255.0,\n            m.out.params.y,\n            mesh_cut(inst),\n        ),",
            &[(
                "pal_flat(corner.x, inst.palette.x),",
                "pal_flat(corner.x, inst.palette.x) + pal_share(mesh_cut(inst)),",
            )],
        );
    }
    linear_patched(&source, fill) + fill.wgsl()
}

/// What the shader reads of a surface (`SurfParams`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct SurfUniform {
    head: [f32; 4],
    relief: [f32; 4],
    march: [f32; 4],
    size: [f32; 4],
    a3: [f32; 4],
    b3: [f32; 4],
    proj: [f32; 4],
    water: [f32; 4],
}

const NORMAL: u32 = 1;
const ORM: u32 = 2;
const HEIGHT: u32 = 4;

impl SurfUniform {
    pub(super) const SIZE: u64 = core::mem::size_of::<SurfUniform>() as u64;

    /// The uniform of `surface` over `layers` (the ones its group binds).
    /// `size` gives a map's texels, or `None` while it isn't loaded: a surface
    /// draws without it.
    pub(super) fn of(
        surface: &Surface,
        layers: Option<&SurfaceLayers>,
        size: impl Fn(SpriteId) -> Option<(u32, u32)>,
        level: SurfaceSetting,
    ) -> SurfUniform {
        let m = &surface.maps;
        let there = |id: SpriteId| id != NO_MAP && size(id).is_some();
        // One relief at a time: the layers' blended height stands for the
        // whole surface, and a normal map holds its height's slopes already.
        let span = match layers {
            Some(l) => l.relief(),
            None if m.normal != NO_MAP => 0.0,
            None if there(m.height) => m.relief(),
            None => 0.0,
        };
        let reads_height = layers.is_none() && span > 0.0;
        let maps = NORMAL * there(m.normal) as u32
            + ORM * there(m.orm) as u32
            + HEIGHT * reads_height as u32;
        let height = size(m.height).unwrap_or((1, 1));
        SurfUniform {
            head: [
                m.normal_scale(),
                m.gloss as f32 / 255.0,
                m.metal as f32 / 255.0,
                maps as f32,
            ],
            relief: [span, 0.0, 0.0, 0.0],
            march: [0.0, 0.0, level.level() as f32, 0.0],
            size: [height.0 as f32, height.1 as f32, 0.0, 0.0],
            a3: [0.0; 4],
            b3: [0.0; 4],
            proj: projections(layers),
            water: [0.0; 4],
        }
    }

    pub(super) fn buffer(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Buffer {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-surface-params"),
            size: Self::SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buf, 0, bytemuck::bytes_of(self));
        buf
    }
}

/// `Projection::code` of each slot, the fourth last.
fn projections(layers: Option<&SurfaceLayers>) -> [f32; 4] {
    let Some(l) = layers else {
        return [0.0; 4];
    };
    let [a, b, c] = l.layers;
    [a, b, c, l.fourth].map(|s| s.map_or(0.0, |s| s.projection.code() as f32))
}

/// The maps' places in the group.
pub(super) const MAP_BINDINGS: [u32; 3] = [10, 11, 12];
pub(super) const PARAMS_BINDING: u32 = 13;
pub(super) const SAMPLER_BINDING: u32 = 15;
/// The fourth slot's picture, in a surface's layout only.
pub(super) const LAYER3_BINDING: u32 = 14;

/// The textures' layout of a draw with a surface: every other 3D draw's
/// entries, and the maps.
pub(super) fn surf_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let mut entries = super::tex3d_entries().to_vec();
    entries.extend(MAP_BINDINGS.map(super::tex_entry));
    entries.push(super::tex_entry(LAYER3_BINDING));
    entries.push(uniform_entry(SurfUniform::SIZE));
    entries.push(super::sampler_entry(SAMPLER_BINDING));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-surface-bgl"),
        entries: &entries,
    })
}

/// The textures' layout of a palette's draw: every other 3D draw's entries,
/// the two arrays, the dirt and the palette's numbers.
pub(super) fn pal_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let array = |binding| {
        let mut entry = super::tex_entry(binding);
        if let wgpu::BindingType::Texture { view_dimension, .. } = &mut entry.ty {
            *view_dimension = wgpu::TextureViewDimension::D2Array;
        }
        entry
    };
    let mut entries = super::tex3d_entries().to_vec();
    entries.extend([
        array(MAP_BINDINGS[0]),
        array(MAP_BINDINGS[1]),
        super::tex_entry(MAP_BINDINGS[2]),
    ]);
    entries.push(uniform_entry(super::palette::UNIFORM_BYTES));
    entries.push(super::sampler_entry(SAMPLER_BINDING));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-palette-bgl"),
        entries: &entries,
    })
}

fn uniform_entry(size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: PARAMS_BINDING,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}

/// Which set of pipelines a draw with a surface needs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Variant {
    /// A palette's draws, not a surface's maps.
    pub palette: bool,
    /// `None`: the base tier; else the linear one's rung, and whether marked
    /// lamps cast shadows.
    pub linear: Option<(Terms, bool)>,
    /// Returning linear color, for a target that blends in linear light.
    pub blend: bool,
    /// Over the post stack's float target.
    pub hdr: bool,
    /// 4× MSAA.
    pub ms: bool,
}

/// The base tier, and the linear one's rungs without and with the lamps.
const TIERS: usize = 1 + 2 * Terms::COUNT;

impl Variant {
    pub(crate) const COUNT: usize = TIERS * 16;

    pub(crate) fn fill(self) -> Fill {
        if self.palette {
            Fill::Palette
        } else {
            Fill::Maps
        }
    }

    fn tier(linear: Option<(Terms, bool)>) -> usize {
        match linear {
            None => 0,
            Some((terms, lamps)) => 1 + terms as usize * 2 + lamps as usize,
        }
    }

    pub(crate) fn slot(self) -> usize {
        Self::tier(self.linear) * 16
            + self.palette as usize * 8
            + self.blend as usize * 4
            + self.hdr as usize * 2
            + self.ms as usize
    }

    /// Every one, in the order of their slots.
    pub(crate) fn all() -> impl Iterator<Item = Variant> {
        (0..Self::COUNT).map(|i| Variant {
            palette: i & 8 != 0,
            linear: (i / 16)
                .checked_sub(1)
                .map(|t| (Terms::ALL[t / 2], t % 2 == 1)),
            blend: i & 4 != 0,
            hdr: i & 2 != 0,
            ms: i & 1 != 0,
        })
    }

    fn format(self, float: wgpu::TextureFormat) -> wgpu::TextureFormat {
        if self.blend {
            super::blend::format(self.hdr, float)
        } else if self.hdr {
            float
        } else {
            OFFSCREEN_FORMAT
        }
    }

    fn samples(self) -> u32 {
        if self.ms { MSAA_SAMPLES } else { 1 }
    }
}

/// Pipelines of one [`Variant`].
pub(crate) struct SurfacePipes {
    /// The CPU path's triangles: opaque, blended, added, cut, multiplied
    /// (`batch::TriKind::surface_slot`).
    pub tri: Family<5>,
    /// The GPU path's, in `gpu_tnl::linear_slot` order.
    pub mesh: Family<{ gpu_tnl::LINEAR_MESH_PIPES }>,
}

impl SurfacePipes {
    pub fn adopt(&self, built: &SurfacePipes) {
        self.tri.adopt(&built.tri);
        self.mesh.adopt(&built.mesh);
    }

    pub fn families(&self) -> [Filler; 2] {
        [self.tri.filler(), self.mesh.filler()]
    }
}

/// What builds them, on a warm-up's threads too.
#[derive(Clone)]
pub(crate) struct SurfaceSource {
    webgl2: bool,
    /// By [`Fill`], the CPU path's layout and the GPU path's; by tier (base,
    /// linear).
    base: [[wgpu::PipelineLayout; 2]; 2],
    linear: Option<[[wgpu::PipelineLayout; 2]; 2]>,
}

/// `groups`: the globals', the textures' and the lights' layouts.
fn layouts(
    device: &wgpu::Device,
    [globals, textures, lights]: [&wgpu::BindGroupLayout; 3],
) -> [wgpu::PipelineLayout; 2] {
    let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: groups,
            immediate_size: 0,
        })
    };
    let tnl = gpu_tnl::tnl_bgl(device);
    [
        layout(
            "trino-surface-tri-layout",
            &[Some(globals), Some(textures), Some(lights)],
        ),
        layout(
            "trino-surface-mesh-layout",
            &[Some(globals), Some(textures), Some(&tnl), Some(lights)],
        ),
    ]
}

impl SurfaceSource {
    /// `textures`: the layout of each [`Fill`]'s textures.
    fn new(
        device: &wgpu::Device,
        [globals, lights]: [&wgpu::BindGroupLayout; 2],
        textures: [&wgpu::BindGroupLayout; 2],
        webgl2: bool,
    ) -> SurfaceSource {
        SurfaceSource {
            webgl2,
            base: textures.map(|t| layouts(device, [globals, t, lights])),
            linear: None,
        }
    }

    /// The CPU path's module and the GPU path's.
    fn wgsl(&self, linear: Option<(Terms, bool)>, blend: bool, fill: Fill) -> [String; 2] {
        let sources = match linear {
            None => [tri_base_wgsl(self.webgl2, fill), mesh_base_wgsl(fill)],
            Some((terms, lamps)) => [
                tri_linear_wgsl(self.webgl2, terms, lamps, fill),
                mesh_linear_wgsl(terms, lamps, fill),
            ],
        };
        if blend {
            sources.map(|s| super::blend::twin(&s))
        } else {
            sources
        }
    }

    pub(crate) fn shaders(
        &self,
        device: &wgpu::Device,
        linear: Option<(Terms, bool)>,
        blend: bool,
        fill: Fill,
    ) -> [wgpu::ShaderModule; 2] {
        let [tri, mesh] = self.wgsl(linear, blend, fill);
        [
            module(device, "surface_tri.wgsl", tri),
            module(device, "surface_mesh.wgsl", mesh),
        ]
    }

    pub(crate) fn build(
        &self,
        device: &wgpu::Device,
        [tri_shader, mesh_shader]: &[wgpu::ShaderModule; 2],
        v: Variant,
        float: wgpu::TextureFormat,
    ) -> SurfacePipes {
        let (format, samples) = (v.format(float), v.samples());
        let (layouts, (vs_tri, fs_tri), (vs_mesh, fs_mesh)) = match v.linear {
            None => (
                &self.base,
                (
                    "vs_tri_lit",
                    ["fs_tri_lit", "fs_tri_lit_cut", "fs_tri_lit_mul"],
                ),
                (
                    "vs_mesh_lit",
                    ["fs_mesh_lit", "fs_mesh_lit_cut", "fs_mesh_lit_mul"],
                ),
            ),
            Some(_) => {
                let fs = ["fs_linear", "fs_linear_cut", "fs_linear_mul"];
                (
                    self.linear.as_ref().expect("the linear tier's layouts"),
                    ("vs_tri_linear", fs),
                    ("vs_mesh_linear", fs),
                )
            }
        };
        let [tri_layout, mesh_layout] = &layouts[v.palette as usize];
        let (dev, layout, shader) = (device.clone(), tri_layout.clone(), tri_shader.clone());
        let tri = Family::new(move |i| {
            let alpha = wgpu::BlendState::ALPHA_BLENDING;
            let (fs, write, blend) = [
                (fs_tri[0], true, alpha),
                (fs_tri[0], false, alpha),
                (fs_tri[0], false, super::ADDITIVE),
                (fs_tri[1], true, alpha),
                (fs_tri[2], false, super::MULTIPLY),
            ][i];
            let entries = (vs_tri, fs);
            super::lit_tri_pipeline(
                &dev,
                &layout,
                &shader,
                entries,
                (format, samples),
                write,
                blend,
            )
        });
        let mesh = gpu_tnl::surface_pipelines(
            device,
            mesh_layout,
            mesh_shader,
            (vs_mesh, fs_mesh),
            samples,
            format,
            v.palette,
        );
        SurfacePipes { tri, mesh }
    }
}

/// What the renderer keeps to draw surfaces, from the first one on.
pub(super) struct SurfaceGpu {
    /// The layout of a surface's textures ([`surf_bgl`]).
    pub bgl: wgpu::BindGroupLayout,
    /// A palette's ([`pal_bgl`]).
    pub pal_bgl: wgpu::BindGroupLayout,
    source: SurfaceSource,
    /// By tier, plain or returning linear color, and [`Fill`].
    shaders: [[[Option<[wgpu::ShaderModule; 2]>; 2]; 2]; TIERS],
    pipes: [Option<SurfacePipes>; Variant::COUNT],
}

impl SurfaceGpu {
    /// `globals` and `lights`: those groups' layouts.
    pub(super) fn new(
        device: &wgpu::Device,
        [globals, lights]: [&wgpu::BindGroupLayout; 2],
        webgl2: bool,
    ) -> SurfaceGpu {
        let (bgl, pal_bgl) = (surf_bgl(device), pal_bgl(device));
        SurfaceGpu {
            source: SurfaceSource::new(device, [globals, lights], [&bgl, &pal_bgl], webgl2),
            bgl,
            pal_bgl,
            shaders: Default::default(),
            pipes: std::array::from_fn(|_| None),
        }
    }

    /// The linear tier's layouts too (`sets`: its light sets').
    pub(super) fn with_linear(
        &mut self,
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        sets: &wgpu::BindGroupLayout,
    ) {
        if self.source.linear.is_none() {
            let textures = [&self.bgl, &self.pal_bgl];
            self.source.linear = Some(textures.map(|t| layouts(device, [globals, t, sets])));
        }
    }

    pub(super) fn source(&self) -> SurfaceSource {
        self.source.clone()
    }

    pub(super) fn pipes(&self, v: Variant) -> Option<&SurfacePipes> {
        self.pipes[v.slot()].as_ref()
    }

    pub(super) fn ensure(&mut self, device: &wgpu::Device, v: Variant, float: wgpu::TextureFormat) {
        if self.pipes(v).is_some() {
            return;
        }
        let shaders = self.shaders[Variant::tier(v.linear)][v.blend as usize][v.palette as usize]
            .get_or_insert_with(|| self.source.shaders(device, v.linear, v.blend, v.fill()));
        self.pipes[v.slot()] = Some(self.source.build(device, shaders, v, float));
    }

    pub(super) fn install(&mut self, v: Variant, pipes: SurfacePipes) {
        match &self.pipes[v.slot()] {
            Some(there) => there.adopt(&pipes),
            None => self.pipes[v.slot()] = Some(pipes),
        }
    }

    /// Put the pipelines over the float scene aside, and take the other
    /// precision's from there.
    pub(super) fn swap_hdr(&mut self, parked: &mut Vec<Option<SurfacePipes>>) {
        parked.resize_with(Variant::COUNT, || None);
        for (i, (mine, other)) in self.pipes.iter_mut().zip(parked).enumerate() {
            if i & 2 != 0 {
                std::mem::swap(mine, other);
            }
        }
    }

    pub(super) fn built_over_float(&self, slot: usize) -> bool {
        slot & 2 != 0 && self.pipes.get(slot).is_some_and(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::SurfaceMaps;

    /// Every module, as the browsers and the others read it.
    fn modules(webgl2: bool) -> Vec<(String, String)> {
        let mut all = Vec::new();
        for fill in [Fill::Maps, Fill::Palette] {
            all.push((format!("{fill:?} tri"), tri_base_wgsl(webgl2, fill)));
            all.push((format!("{fill:?} mesh"), mesh_base_wgsl(fill)));
            for terms in Terms::ALL {
                for lamps in [false, true] {
                    let name = format!("{terms:?}, lamps {lamps}");
                    all.push((
                        format!("{fill:?} tri, {name}"),
                        tri_linear_wgsl(webgl2, terms, lamps, fill),
                    ));
                    all.push((
                        format!("{fill:?} mesh, {name}"),
                        mesh_linear_wgsl(terms, lamps, fill),
                    ));
                }
            }
        }
        all
    }

    #[test]
    fn webgl2_translates_every_module_and_its_twin() {
        for (name, source) in modules(true) {
            for (kind, source) in [
                ("", source.clone()),
                (" twin", super::super::blend::twin(&source)),
            ] {
                super::super::webgl2_tests::glsl_es_300(&source)
                    .unwrap_or_else(|e| panic!("{name}{kind}: {e}"));
            }
        }
    }

    /// What WebGL2 gives a fragment: 16 textures. Counted in the modules, so
    /// that the next map knows what is left.
    #[test]
    fn a_surface_reads_at_most_sixteen_textures() {
        for (name, source) in modules(false) {
            let count = source
                .lines()
                .filter(|l| l.contains("@group(") && l.contains(": texture_"))
                .filter(|l| !l.contains("t_scene_depth"))
                .count();
            assert!(count <= 16, "{name}: {count} textures");
        }
    }

    #[test]
    fn the_variants_have_a_slot_each() {
        for (i, v) in Variant::all().enumerate() {
            assert_eq!(v.slot(), i, "{v:?}");
        }
    }

    #[test]
    fn the_uniform_says_which_maps_are_loaded_and_whose_height_counts() {
        let id = |p| SpriteId::from_path(p);
        let (n, o, h) = (id("n"), id("o"), id("h"));
        let all = |_| Some((64, 32));
        let of = |s: &Surface,
                  l: Option<&SurfaceLayers>,
                  size: &dyn Fn(SpriteId) -> Option<(u32, u32)>| {
            SurfUniform::of(s, l, size, SurfaceSetting::Medium)
        };
        let set = Surface::of(SurfaceMaps::new(n, o).with_height(h, 20));
        let u = of(&set, None, &all);
        assert_eq!(
            u.head[3] as u32,
            NORMAL | ORM,
            "a normal map has the slopes"
        );
        assert_eq!(u.relief[0], 0.0);
        assert_eq!(u.march[2], 2.0);
        assert_eq!(u.size[..2], [64.0, 32.0]);

        let bump = Surface::of(SurfaceMaps::NONE.with_height(h, 20));
        let u = of(&bump, None, &all);
        assert_eq!(u.head[3] as u32, HEIGHT);
        assert_eq!(u.relief[0], 0.02);

        let some = |id: SpriteId| (id != n && id != h).then_some((4, 4));
        assert_eq!(of(&set, None, &some).head[3] as u32, ORM, "what is there");
        assert_eq!(of(&bump, None, &some), {
            let mut u = of(&bump, None, &|_| None);
            u.size = [1.0, 1.0, 0.0, 0.0];
            u
        });

        static L: SurfaceLayers = SurfaceLayers::painted().with_relief(5);
        let u = of(&bump, Some(&L), &all);
        assert_eq!((u.head[3] as u32, u.relief[0]), (0, 0.005), "the layers'");
    }
}
