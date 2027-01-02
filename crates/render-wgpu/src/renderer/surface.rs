//! Surfaces with maps (issue #365, ADR 0121): the pipelines of the draws
//! that read a normal map, a packed occlusion / roughness / metalness map or
//! a height over their texture and its layers, on both T&L paths, in the base
//! tier and in the linear one, with their HDR, MSAA and linear-blend twins.
//!
//! Their modules are copies of the four that light per pixel, with the lines
//! that read the draw's own texel, normal, gloss and metal replaced by what
//! `surface.wgsl` finds there ([`patched`]): the modules every other draw uses
//! are not touched, and nothing here exists before the first surface is drawn
//! (or `PrecompileRequest::with_surfaces`).
//!
//! A surface with a parallax (issue #366, ADR 0122) marches the view ray
//! there too, and has entries that write the depth it shows (`*_depth`).
//! The march is in those surfaces' modules alone ([`Relief`]): a shader pays
//! the registers of all it links, taken or not, and it cost every mapped
//! surface of a street 2 ms a frame.
//!
//! A draw names its surface where others name their layers (`TexKey::layers`),
//! so what is recorded per triangle stays what it was: a segment or a mesh
//! call whose texture key is a surface's takes these pipelines and the group
//! with the maps. Only a draw lit per pixel does; any other keeps the
//! surface's layers and the pipelines of the plain draws.

use trino_core::surface_set::{NO_MAP, Parallax};
use trino_core::{SpriteId, Surface, SurfaceLayers, SurfaceSetting};

use super::blend::module;
use super::family::{Family, Filler};
use super::linear::{self, Terms};
use super::{MSAA_SAMPLES, OFFSCREEN_FORMAT, gpu_tnl};

/// The maps and what reads them, appended to each module.
pub(super) const WGSL: &str = include_str!("surface.wgsl");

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

/// The base tier's sun highlight, and in the relief's own shadow (`surf_sun`).
const SUN_SHINE: &str = "* (1.0 - (*lset).sun_dir.w) * shine;";
const SUN_SHINE_SHADOWED: &str = "* (1.0 - (*lset).sun_dir.w) * shine * surf_sun;";

/// `source` without the march: the lines between each `//#march` and its
/// `//#end` (each alone on its line, any number of blocks) are cut, so no
/// entry reaches a function of it. What they would have set stays as declared
/// (a surface read where the pixel is), so only code that is dead without a
/// parallax goes between them.
fn without_march(source: String) -> String {
    let mut out = String::with_capacity(source.len());
    let mut inside = false;
    for line in source.lines() {
        match line.trim() {
            "//#march" => {
                assert!(!inside, "a //#march inside another");
                inside = true;
            }
            "//#end" => {
                assert!(inside, "an //#end without its //#march");
                inside = false;
            }
            code => {
                assert!(
                    !code.contains("//#"),
                    "not a marker alone on its line: {code}"
                );
                if !inside {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    assert!(!inside, "a //#march without its //#end");
    out
}

/// The entries that write depth: those that write it at all.
pub(crate) const DEPTH_SUFFIX: &str = "_depth";

/// `source` with, beside each of `entries`, one that returns the depth of
/// the point it shows too (`surf_depth`).
fn with_depth(source: String, entries: &[&str]) -> String {
    let mut added = String::new();
    for name in entries {
        let head = format!("@fragment\nfn {name}(");
        let start = source
            .find(&head)
            .unwrap_or_else(|| panic!("no entry {name}"))
            + head.len();
        let open = start
            + source[start..]
                .find(") -> @location(0) vec4<f32> {")
                .expect("a color");
        let body = open + source[open..].find('{').expect("a body");
        let end = body + source[body..].find("\n}\n").expect("the entry's end");
        let args = &source[start..open];
        let arg = args.split(':').next().unwrap_or_default().trim();
        added += &format!(
            "\nfn {name}_flat({args}) -> vec4<f32> {}\n}}\n\
             @fragment\nfn {name}{DEPTH_SUFFIX}({args}) -> SurfOut {{\n    \
             let color = {name}_flat({arg});\n    \
             return SurfOut(color, surf_depth({arg}.clip.z));\n}}\n",
            &source[body..end],
        );
    }
    source + &added
}

/// The linear tier's fragment over the maps.
fn linear_patched(source: &str) -> String {
    patched(
        source,
        "linear_color",
        &[
            // Before the lamps: their maps are asked about the point shown
            // ([`surf_lit_at`] takes it to the face the light crosses).
            (
                "var lamps_seen = 0xffffffffu;",
                "let lit_by = lin_bits(in.glow.w) & 31u;
    let sp = surf_pixel(in.uv, in.world, in.normal, in.weights, lin_sets.sets[lit_by].eye.xyz, lin_sets.sets[lit_by].to_sun.xyz);
    var lamps_seen = 0xffffffffu;",
            ),
            (
                "lamp_visible(0u, in.world, g)",
                "lamp_visible(0u, surf_lit_at(sp.world, lamp_maps.lamps[0].pos.xyz - sp.world), g)",
            ),
            (
                "lamp_visible(1u, in.world, g)",
                "lamp_visible(1u, surf_lit_at(sp.world, lamp_maps.lamps[1].pos.xyz - sp.world), g)",
            ),
            (BASE, "let base = sp.base;"),
            (
                "textureSample(t_detail, s_detail, in.uv * max(detail_scale, 1.0))",
                "surf_detail(sp.uv, in.uv, detail_scale)",
            ),
            (LAYERED, "let surf = sp.surf;"),
            (RELIEF, "sp.normal"),
            (
                "let metal = f32((bits >> 14u) & 255u) / 255.0;",
                "let metal = surf_or(sp.metal, f32((bits >> 14u) & 255u) / 255.0);",
            ),
            (
                "max(f32(packed & 255u) / 255.0, wet * 0.9)",
                "max(surf_or(sp.gloss, f32(packed & 255u) / 255.0), wet * 0.9)",
            ),
            ("var visible = 1.0;", "var visible = sp.self_shadow;"),
            (
                "visible = sun_visible(in.world, g,",
                "visible *= sun_visible(surf_lit_at(sp.world, (*l).to_sun.xyz), g,",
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

/// The CPU path's module in the base tier. The sun's diffuse is in the vertex
/// colors: what the maps change of it is a gain (`surf_gain`).
pub(crate) fn tri_base_wgsl(webgl2: bool) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    let lit = patched(
        &scene,
        "tri_lit_color",
        &[
            (
                BASE,
                "let lit_by = u32(in.params.y + 0.5) & 31u;
    let sp = surf_pixel(in.uv, in.world, in.normal, in.weights, light_sets.sets[lit_by].eye.xyz, -light_sets.sets[lit_by].sun_dir.xyz);
    let base = sp.base;",
            ),
            (LAYERED, "let surf = sp.surf;"),
            (
                "detail_texel(in.uv, in.tex)",
                "surf_detail(sp.uv, in.uv, in.tex.y)",
            ),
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
                "max(surf_or(surf_shine.x, in.params.x), wet * 0.9)",
            ),
            (SUN_SHINE, SUN_SHINE_SHADOWED),
        ],
    ) + WGSL
}

/// The GPU T&L path's module in the base tier.
pub(crate) fn mesh_base_wgsl() -> String {
    let lit = patched(
        gpu_tnl::MESH_WGSL,
        "mesh_lit_color",
        &[
            (
                BASE,
                "let lit_by = u32(in.params.y + 0.5) & 31u;
    let sp = surf_pixel(in.uv, in.world, in.normal, in.weights, light_sets.sets[lit_by].eye.xyz, -light_sets.sets[lit_by].sun_dir.xyz);
    let base = sp.base;",
            ),
            (LAYERED, "let surf = sp.surf;"),
            (
                "detail_factor(in.uv, in.params.z)",
                "surf_detail(sp.uv, in.uv, in.params.z)",
            ),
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
                "max(surf_or(sp.gloss, in.params.x), wet * 0.9)",
            ),
            // The relief's shadow is over the sun's highlight too.
            (SUN_SHINE, SUN_SHINE_SHADOWED),
        ],
    );
    lit + WGSL
}

fn with_lamps(source: String, lamps: bool) -> String {
    if lamps {
        linear::lamps_on(source)
    } else {
        source
    }
}

/// The CPU path's module in the linear tier.
pub(crate) fn tri_linear_wgsl(webgl2: bool, terms: Terms, lamps: bool) -> String {
    linear_patched(&with_lamps(linear::tri_wgsl(webgl2, terms), lamps)) + WGSL
}

/// The GPU T&L path's module in the linear tier.
pub(crate) fn mesh_linear_wgsl(terms: Terms, lamps: bool) -> String {
    linear_patched(&with_lamps(linear::mesh_wgsl(terms), lamps)) + WGSL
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
const PARALLAX: u32 = 8;
const SHADOW: u32 = 16;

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
        // A parallax marches the layers' heights, or the map's.
        let march = surface.parallax.filter(|p| {
            p.depth_mm > 0 && level != SurfaceSetting::Off && (layers.is_some() || there(m.height))
        });
        // One relief at a time: the layers' blended height stands for the
        // whole surface, and a normal map holds its height's slopes already.
        // A marched height tilts the light by the depth it is marched by.
        let span = match layers {
            Some(l) => l.relief(),
            None if m.normal != NO_MAP => 0.0,
            None if let Some(p) = march => p.depth(),
            None if there(m.height) => m.relief(),
            None => 0.0,
        };
        let reads_height = layers.is_none() && span > 0.0;
        let shades = march.is_some_and(|p| p.casts_shadow() && level == SurfaceSetting::High);
        let maps = NORMAL * there(m.normal) as u32
            + ORM * there(m.orm) as u32
            + HEIGHT * reads_height as u32
            + PARALLAX * march.is_some() as u32
            + SHADOW * shades as u32;
        let (depth, fade, steps) = march.map_or((0.0, (0.0, 1.0), 0), |p| {
            let steps = p.steps.clamp(Parallax::MIN_STEPS, Parallax::MAX_STEPS);
            (p.depth(), p.fade(), steps)
        });
        let height = size(m.height).unwrap_or((1, 1));
        SurfUniform {
            head: [
                m.normal_scale(),
                m.gloss as f32 / 255.0,
                m.metal as f32 / 255.0,
                maps as f32,
            ],
            relief: [span, depth, fade.0, 1.0 / (fade.1 - fade.0).max(1e-3)],
            march: [
                steps as f32,
                Parallax::SHADOW_STEPS as f32,
                level.level() as f32,
                0.0,
            ],
            size: [height.0 as f32, height.1 as f32, 0.0, 0.0],
            a3: [0.0; 4],
            b3: [0.0; 4],
            proj: [0.0; 4],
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

/// The maps' places in the group.
pub(super) const MAP_BINDINGS: [u32; 3] = [10, 11, 12];
pub(super) const PARAMS_BINDING: u32 = 13;
pub(super) const SAMPLER_BINDING: u32 = 15;

/// The textures' layout of a draw with a surface: every other 3D draw's
/// entries, and the maps.
pub(super) fn surf_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let mut entries = super::tex3d_entries().to_vec();
    entries.extend(MAP_BINDINGS.map(super::tex_entry));
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: PARAMS_BINDING,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(SurfUniform::SIZE),
        },
        count: None,
    });
    entries.push(super::sampler_entry(SAMPLER_BINDING));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-surface-bgl"),
        entries: &entries,
    })
}

/// Which set of pipelines a draw with a surface needs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Variant {
    /// `None`: the base tier; else the linear one's rung, and whether marked
    /// lamps cast shadows.
    pub linear: Option<(Terms, bool)>,
    /// Returning linear color, for a target that blends in linear light.
    pub blend: bool,
    /// Over the post stack's float target.
    pub hdr: bool,
    /// 4× MSAA.
    pub ms: bool,
    pub relief: Relief,
}

/// How a surface's pipelines read its height (ADR 0122): what the surface
/// doesn't use is not in its shader.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Relief {
    /// No parallax: read at the pixel, and nothing of the march in the module.
    Flat,
    /// The view ray is marched to where it meets the height.
    March,
    /// Marched, and writing the depth of what it shows (`write_depth`).
    Depth,
}

impl Relief {
    pub(crate) const ALL: [Relief; 3] = [Relief::Flat, Relief::March, Relief::Depth];

    /// Whether its module has the march.
    fn marches(self) -> bool {
        self != Relief::Flat
    }
}

/// The base tier, and the linear one's rungs without and with the lamps.
const TIERS: usize = 1 + 2 * Terms::COUNT;

impl Variant {
    pub(crate) const COUNT: usize = TIERS * 24;

    fn tier(linear: Option<(Terms, bool)>) -> usize {
        match linear {
            None => 0,
            Some((terms, lamps)) => 1 + terms as usize * 2 + lamps as usize,
        }
    }

    pub(crate) fn slot(self) -> usize {
        Self::tier(self.linear) * 24
            + self.relief as usize * 8
            + self.blend as usize * 4
            + self.hdr as usize * 2
            + self.ms as usize
    }

    /// Every one, in the order of their slots.
    pub(crate) fn all() -> impl Iterator<Item = Variant> {
        (0..Self::COUNT).map(|i| Variant {
            linear: (i / 24)
                .checked_sub(1)
                .map(|t| (Terms::ALL[t / 2], t % 2 == 1)),
            blend: i & 4 != 0,
            hdr: i & 2 != 0,
            ms: i & 1 != 0,
            relief: Relief::ALL[(i / 8) % 3],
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
    /// The CPU path's layout and the GPU path's, by tier (base, linear).
    base: [wgpu::PipelineLayout; 2],
    linear: Option<[wgpu::PipelineLayout; 2]>,
}

/// `MeshIn`'s march weight into the weights' alpha, which no layer reads.
/// (`gpu_tnl::MARCH_MARK` is the joint no skeleton has.)
const MARCH_WEIGHT: &str = "out.weights = vec4<f32>(
        m.weights.rgb,
        select(1.0, 1.0 - f32(v.skin2.x) / 255.0, v.skin.w == 255u),
    );";

/// The CPU path's module and the GPU path's. Only a parallax's `relief` has
/// the march and the entries that write depth.
fn surface_wgsl(
    webgl2: bool,
    linear: Option<(Terms, bool)>,
    blend: bool,
    relief: Relief,
) -> [String; 2] {
    let sources = match linear {
        None => [tri_base_wgsl(webgl2), mesh_base_wgsl()],
        Some((terms, lamps)) => [
            tri_linear_wgsl(webgl2, terms, lamps),
            mesh_linear_wgsl(terms, lamps),
        ],
    };
    let sources = if blend {
        sources.map(|s| super::blend::twin(&s))
    } else {
        sources
    };
    if !relief.marches() {
        return sources.map(without_march);
    }
    // (After the twin: the depth entries return what the entries do.)
    let [tri, mesh] = sources;
    // Under a march, a mesh's vertex says how much of the depth is left to it
    // (`gpu_tnl::MARCH_MARK`); the CPU path's triangles carry it in the same
    // alpha already.
    let (entry, entry_of) = match linear {
        None => ("vs_mesh_lit", "out.weights = m.weights;"),
        Some(_) => ("vs_mesh_linear", "out.weights = m.weights;"),
    };
    let mesh = patched(&mesh, entry, &[(entry_of, MARCH_WEIGHT)]);
    match linear {
        None => [
            with_depth(tri, &["fs_tri_lit", "fs_tri_lit_cut"]),
            with_depth(mesh, &["fs_mesh_lit", "fs_mesh_lit_cut"]),
        ],
        Some(_) => [tri, mesh].map(|s| with_depth(s, &["fs_linear", "fs_linear_cut"])),
    }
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
    fn new(
        device: &wgpu::Device,
        groups: [&wgpu::BindGroupLayout; 3],
        webgl2: bool,
    ) -> SurfaceSource {
        SurfaceSource {
            webgl2,
            base: layouts(device, groups),
            linear: None,
        }
    }

    pub(crate) fn shaders(
        &self,
        device: &wgpu::Device,
        linear: Option<(Terms, bool)>,
        blend: bool,
        relief: Relief,
    ) -> [wgpu::ShaderModule; 2] {
        let [tri, mesh] = surface_wgsl(self.webgl2, linear, blend, relief);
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
        let ([tri_layout, mesh_layout], (vs_tri, mut fs_tri), (vs_mesh, fs_mesh)) = match v.linear {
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
        // The draws that write depth: the opaque and the cut ones.
        let depth = v.relief == Relief::Depth;
        let deep: Option<[&'static str; 2]> = depth.then_some(match v.linear {
            None => ["fs_mesh_lit_depth", "fs_mesh_lit_cut_depth"],
            Some(_) => ["fs_linear_depth", "fs_linear_cut_depth"],
        });
        if depth && v.linear.is_none() {
            fs_tri = ["fs_tri_lit_depth", "fs_tri_lit_cut_depth", "fs_tri_lit_mul"];
        } else if depth {
            fs_tri = ["fs_linear_depth", "fs_linear_cut_depth", "fs_linear_mul"];
        }
        // (A blended draw writes none.)
        let flat = match v.linear {
            None => "fs_tri_lit",
            Some(_) => "fs_linear",
        };
        let (dev, layout, shader) = (device.clone(), tri_layout.clone(), tri_shader.clone());
        let tri = Family::new(move |i| {
            let alpha = wgpu::BlendState::ALPHA_BLENDING;
            let (fs, write, blend) = [
                (fs_tri[0], true, alpha),
                (flat, false, alpha),
                (flat, false, super::ADDITIVE),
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
            deep,
            samples,
            format,
        );
        SurfacePipes { tri, mesh }
    }
}

/// What the renderer keeps to draw surfaces, from the first one on.
pub(super) struct SurfaceGpu {
    /// The layout of a surface's textures ([`surf_bgl`]).
    pub bgl: wgpu::BindGroupLayout,
    source: SurfaceSource,
    /// By tier, then plain or returning linear color, then without or with
    /// the march.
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
        let bgl = surf_bgl(device);
        SurfaceGpu {
            source: SurfaceSource::new(device, [globals, &bgl, lights], webgl2),
            bgl,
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
            self.source.linear = Some(layouts(device, [globals, &self.bgl, sets]));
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
        let slot = &mut self.shaders[Variant::tier(v.linear)][v.blend as usize];
        let shaders = slot[v.relief.marches() as usize]
            .get_or_insert_with(|| self.source.shaders(device, v.linear, v.blend, v.relief));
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
        let mut all = vec![
            ("surface tri".to_string(), tri_base_wgsl(webgl2)),
            ("surface mesh".to_string(), mesh_base_wgsl()),
        ];
        for terms in Terms::ALL {
            for lamps in [false, true] {
                let name = format!("{terms:?}, lamps {lamps}");
                all.push((
                    format!("surface tri, {name}"),
                    tri_linear_wgsl(webgl2, terms, lamps),
                ));
                all.push((
                    format!("surface mesh, {name}"),
                    mesh_linear_wgsl(terms, lamps),
                ));
            }
        }
        let flat: Vec<_> = all
            .iter()
            .map(|(name, s)| (format!("{name}, no march"), without_march(s.clone())))
            .collect();
        all.extend(flat);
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

    /// What a surface doesn't use is not in its shader: a module without a
    /// parallax links no function of the march and writes no depth.
    #[test]
    fn a_surface_without_parallax_links_no_march() {
        use naga::compact::{KeepUnused, compact};
        // The march's functions: all of the parallax's part of surface.wgsl.
        let part = WGSL
            .split_once("// --- parallax ---")
            .expect("its header")
            .1;
        let part = part
            .split_once("fn surf_pixel(")
            .expect("what follows it")
            .0;
        let march_fns: Vec<&str> = part
            .lines()
            .filter_map(|l| Some(l.strip_prefix("fn ")?.split_once('(')?.0))
            .collect();
        for name in [
            "surf_march",
            "surf_parallax",
            "surf_height_at",
            "surf_depth",
        ] {
            assert!(march_fns.contains(&name), "{march_fns:?}");
        }
        // The functions of `source` some entry point reaches.
        let linked = |source: &str| -> Vec<String> {
            let mut module = naga::front::wgsl::parse_str(source).expect("wgsl");
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .expect("a valid module");
            compact(&mut module, KeepUnused::No);
            let names = module.functions.iter().filter_map(|f| f.1.name.clone());
            names.collect()
        };
        let mut tiers = vec![None];
        tiers.extend(Terms::ALL.map(|t| Some((t, false))));
        tiers.extend(Terms::ALL.map(|t| Some((t, true))));
        for webgl2 in [false, true] {
            for (linear, blend) in tiers.iter().flat_map(|&t| [(t, false), (t, true)]) {
                for source in surface_wgsl(webgl2, linear, blend, Relief::Flat) {
                    let there = linked(&source);
                    assert!(there.iter().any(|f| f == "surf_pixel"), "{there:?}");
                    let march: Vec<_> = there
                        .iter()
                        .filter(|f| march_fns.contains(&f.as_str()))
                        .collect();
                    assert!(march.is_empty(), "{linear:?} {blend}: {march:?}");
                }
                // (The names above are the march's: a parallax links them.)
                for relief in [Relief::March, Relief::Depth] {
                    for source in surface_wgsl(webgl2, linear, blend, relief) {
                        let there = linked(&source);
                        for f in &march_fns {
                            assert!(there.iter().any(|g| g == f), "{linear:?} {blend}: no {f}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_march_is_cut_between_its_markers_alone() {
        let cut = |s: &str| without_march(s.to_string());
        assert_eq!(cut("a\nb\n"), "a\nb\n");
        assert_eq!(
            cut("a\n  //#march\nb\n  //#end\nc\n//#march\nd\n//#end\n"),
            "a\nc\n"
        );
        for bad in [
            "//#march\n//#march\n//#end\n//#end\n",
            "//#march\na\n",
            "a\n//#end\n",
            "a //#march\nb\n//#end\n",
            "//#marsh\n",
        ] {
            assert!(std::panic::catch_unwind(|| cut(bad)).is_err(), "{bad:?}");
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
