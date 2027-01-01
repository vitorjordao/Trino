//! Toon shading pipelines (issue #400, ADR 0115): per-pixel two-band light
//! (`Ramp`) on both the GPU T&L path and the CPU T&L fallback, in the base
//! tier and in the linear-light tier, with HDR, MSAA and linear-blend twins.
//!
//! Built lazily on the first toon draw (or `PrecompileRequest::with_toon`):
//! a game that never uses toon surfaces creates nothing here and pays zero
//! overhead.

use trino_core::render3d::Mesh;

use super::blend::module;
use super::family::{Family, Filler};
use super::{MSAA_SAMPLES, OFFSCREEN_FORMAT, gpu_tnl, linear};

/// Per-vertex toon attributes uploaded to GPU vertex buffer slot 2 for meshes
/// with a TMDL `TOON` section (8 bytes per triangle corner, matching
/// `gpu_tnl::mesh_vertices`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ToonVertex {
    /// Welded smooth normal as snorm8 (`w = 127` when present, `0` = fall
    /// back to `in.normal`).
    pub smooth: [i8; 4],
    /// `[ramp_bias (128 = none), line_width (255 = full), 0, 0]`.
    pub attrs: [u8; 4],
}

impl ToonVertex {
    /// Default vertex for a mesh without a `TOON` section: no smooth normal
    /// override, neutral ramp bias (128), full outline width (255).
    pub const DEFAULT: ToonVertex = ToonVertex {
        smooth: [0; 4],
        attrs: [128, 255, 0, 0],
    };
}

pub(crate) const TOON_VERTEX_STRIDE: u64 = core::mem::size_of::<ToonVertex>() as u64;

/// Extract per-corner `ToonVertex` entries matching `gpu_tnl::mesh_vertices`.
pub(crate) fn toon_vertices(mesh: &Mesh) -> Vec<ToonVertex> {
    let tris = mesh.index_count / 3;
    let mut out = Vec::with_capacity(tris * 3);
    for t in 0..tris {
        for k in 0..3 {
            let i = mesh.index(t * 3 + k) as usize;
            let smooth = match mesh.outline_normal_raw(i) {
                Some([x, y, z]) => [x, y, z, 127],
                None => [0; 4],
            };
            out.push(ToonVertex {
                smooth,
                attrs: [mesh.ramp_bias_byte(i), mesh.line_width_byte(i), 0, 0],
            });
        }
    }
    out
}

/// Base-tier GPU T&L toon ramp shader module.
pub(crate) const MESH_BASE_WGSL: &str = concat!(
    include_str!("shaders_tnl.wgsl"),
    include_str!("cut.wgsl"),
    include_str!("layers.wgsl"),
    include_str!("toon_ramp.wgsl"),
    include_str!("shaders_tnl_toon.wgsl"),
);

/// Base-tier CPU T&L toon ramp shader module.
pub(crate) fn tri_base_wgsl(webgl2: bool) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    scene + include_str!("toon_ramp.wgsl") + include_str!("toon_tri.wgsl")
}

/// Shared linear-tier shading with `TOON = true` (and `LAMPS` when marked
/// lamps cast shadows). Mirrors/measured/tabled stay `false` because the toon
/// branch returns before ambient/reflections.
fn linear_toon_shading(group: u32, lamps: bool) -> String {
    let mut s = include_str!("linear.wgsl")
        .replace("LINEAR_GROUP", &group.to_string())
        .replace("SUNMAP", "texture_depth_2d")
        .replace("MIRRORS", "false")
        .replace("MEASURED", "false")
        .replace("TABLED", "false")
        .replace("const TOON: bool = false;", "const TOON: bool = true;");
    if lamps {
        s = linear::lamps_on(s);
    }
    s
}

/// Linear-tier GPU T&L toon ramp shader module.
pub(crate) fn mesh_linear_wgsl(lamps: bool) -> String {
    [
        include_str!("shaders_tnl.wgsl"),
        include_str!("cut.wgsl"),
        include_str!("layers.wgsl"),
        &linear_toon_shading(3, lamps),
        include_str!("linear_mesh_toon.wgsl"),
    ]
    .concat()
}

/// Linear-tier CPU T&L toon ramp shader module.
pub(crate) fn tri_linear_wgsl(webgl2: bool, lamps: bool) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    scene + &linear_toon_shading(2, lamps) + include_str!("linear_tri.wgsl")
}

/// Inverted-hull outline shader module (`linear`: mix fog in linear light).
pub(crate) fn outline_wgsl(linear: bool) -> String {
    let s = include_str!("toon_outline.wgsl");
    if linear {
        s.replace(
            "const OUTLINE_LINEAR: bool = false;",
            "const OUTLINE_LINEAR: bool = true;",
        )
    } else {
        s.to_string()
    }
}

/// Which toon pipeline set a draw needs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Variant {
    /// `None` = base tier; `Some(lamps)` = linear-light tier (with/without lamp shadows).
    pub linear: Option<bool>,
    /// Linear-blend twin (`blend::twin`), returning linear color.
    pub blend: bool,
    /// Over the post stack's float target.
    pub hdr: bool,
    /// 4× MSAA.
    pub ms: bool,
}

impl Variant {
    pub(crate) const COUNT: usize = 24;

    /// Every one, in the order of their slots.
    pub(crate) const ALL: [Variant; Self::COUNT] = {
        let first = Variant {
            linear: None,
            blend: false,
            hdr: false,
            ms: false,
        };
        let mut all = [first; Self::COUNT];
        let mut i = 0;
        while i < Self::COUNT {
            all[i] = Variant {
                linear: match i / 8 {
                    0 => None,
                    tier => Some(tier == 2),
                },
                blend: i & 4 != 0,
                hdr: i & 2 != 0,
                ms: i & 1 != 0,
            };
            i += 1;
        }
        all
    };

    pub(crate) fn slot(self) -> usize {
        let tier = match self.linear {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        tier * 8 + self.blend as usize * 4 + self.hdr as usize * 2 + self.ms as usize
    }

    pub(crate) fn format(self, float: wgpu::TextureFormat) -> wgpu::TextureFormat {
        if self.blend {
            super::blend::format(self.hdr, float)
        } else if self.hdr {
            float
        } else {
            OFFSCREEN_FORMAT
        }
    }

    pub(crate) fn samples(self) -> u32 {
        if self.ms { MSAA_SAMPLES } else { 1 }
    }
}

/// Pipelines of one [`Variant`].
pub(crate) struct ToonPipes {
    /// CPU T&L triangles: opaque, blend, add, cutout, multiply.
    pub tri: Family<5>,
    /// GPU T&L meshes, in `gpu_tnl::linear_slot` order (10 pipelines).
    pub mesh: Family<{ gpu_tnl::LINEAR_MESH_PIPES }>,
    /// GPU T&L inverted-hull outline (back faces only, unlit + fog).
    pub outline: Family<1>,
}

impl ToonPipes {
    pub fn adopt(&self, built: &ToonPipes) {
        self.tri.adopt(&built.tri);
        self.mesh.adopt(&built.mesh);
        self.outline.adopt(&built.outline);
    }

    pub fn families(&self) -> [Filler; 3] {
        [self.tri.filler(), self.mesh.filler(), self.outline.filler()]
    }
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: groups,
        immediate_size: 0,
    })
}

/// Layouts cloned by precompile jobs to build [`ToonPipes`] off-thread.
#[derive(Clone)]
pub(crate) struct ToonSource {
    webgl2: bool,
    base_tri_layout: wgpu::PipelineLayout,
    base_mesh_layout: wgpu::PipelineLayout,
    outline_layout: wgpu::PipelineLayout,
    linear_tri_layout: Option<wgpu::PipelineLayout>,
    linear_mesh_layout: Option<wgpu::PipelineLayout>,
}

impl ToonSource {
    /// `groups`: the globals', the textures' and the light sets' layouts.
    pub(crate) fn new(
        device: &wgpu::Device,
        [globals, tex3d, lights]: [&wgpu::BindGroupLayout; 3],
        webgl2: bool,
    ) -> ToonSource {
        let tnl = gpu_tnl::tnl_bgl(device);
        let tri = [Some(globals), Some(tex3d), Some(lights)];
        let mesh = [Some(globals), Some(tex3d), Some(&tnl), Some(lights)];
        let outline = [Some(globals), Some(tex3d), Some(&tnl)];
        ToonSource {
            webgl2,
            base_tri_layout: layout(device, "trino-toon-tri-layout", &tri),
            base_mesh_layout: layout(device, "trino-toon-mesh-layout", &mesh),
            outline_layout: layout(device, "trino-toon-outline-layout", &outline),
            linear_tri_layout: None,
            linear_mesh_layout: None,
        }
    }

    /// The linear tier's layouts too (`groups`' last: its sets').
    pub(crate) fn with_linear(
        &mut self,
        device: &wgpu::Device,
        [globals, tex3d, sets]: [&wgpu::BindGroupLayout; 3],
    ) {
        if self.linear_tri_layout.is_some() {
            return;
        }
        let tnl = gpu_tnl::tnl_bgl(device);
        let tri = [Some(globals), Some(tex3d), Some(sets)];
        let mesh = [Some(globals), Some(tex3d), Some(&tnl), Some(sets)];
        self.linear_tri_layout = Some(layout(device, "trino-toon-linear-tri-layout", &tri));
        self.linear_mesh_layout = Some(layout(device, "trino-toon-linear-mesh-layout", &mesh));
    }

    pub(crate) fn shaders(
        &self,
        device: &wgpu::Device,
        linear: Option<bool>,
        blend: bool,
    ) -> [wgpu::ShaderModule; 3] {
        let (tri_src, mesh_src, outline_src) = match linear {
            None => (
                tri_base_wgsl(self.webgl2),
                MESH_BASE_WGSL.to_string(),
                outline_wgsl(false),
            ),
            Some(lamps) => (
                tri_linear_wgsl(self.webgl2, lamps),
                mesh_linear_wgsl(lamps),
                outline_wgsl(true),
            ),
        };
        let wrap = |s: String| if blend { super::blend::twin(&s) } else { s };
        [
            module(device, "toon_tri.wgsl", wrap(tri_src)),
            module(device, "toon_mesh.wgsl", wrap(mesh_src)),
            module(device, "toon_outline.wgsl", wrap(outline_src)),
        ]
    }

    pub(crate) fn build(
        &self,
        device: &wgpu::Device,
        [tri_shader, mesh_shader, outline_shader]: &[wgpu::ShaderModule; 3],
        v: Variant,
        float: wgpu::TextureFormat,
    ) -> ToonPipes {
        let format = v.format(float);
        let samples = v.samples();
        let (tri_layout, mesh_layout, vs_tri, fs_tri, vs_mesh, fs_mesh) = match v.linear {
            None => (
                self.base_tri_layout.clone(),
                self.base_mesh_layout.clone(),
                "vs_tri_lit",
                ["fs_tri_toon", "fs_tri_toon_cut", "fs_tri_toon_mul"],
                "vs_mesh_toon",
                ["fs_mesh_toon", "fs_mesh_toon_cut", "fs_mesh_toon_mul"],
            ),
            Some(_) => (
                self.linear_tri_layout
                    .as_ref()
                    .expect("toon linear layout")
                    .clone(),
                self.linear_mesh_layout
                    .as_ref()
                    .expect("toon linear layout")
                    .clone(),
                "vs_tri_linear",
                ["fs_linear", "fs_linear_cut", "fs_linear_mul"],
                "vs_mesh_linear_toon",
                ["fs_linear", "fs_linear_cut", "fs_linear_mul"],
            ),
        };
        let (dev, shader) = (device.clone(), tri_shader.clone());
        let tri = Family::new(move |i| {
            let alpha = wgpu::BlendState::ALPHA_BLENDING;
            let (fs, write, blend) = [
                (fs_tri[0], true, alpha),
                (fs_tri[0], false, alpha),
                (fs_tri[0], false, super::ADDITIVE),
                (fs_tri[1], true, alpha),
                (fs_tri[2], false, super::MULTIPLY),
            ][i];
            super::lit_tri_pipeline(
                &dev,
                &tri_layout,
                &shader,
                (vs_tri, fs),
                (format, samples),
                write,
                blend,
            )
        });
        let mesh = gpu_tnl::toon_pipelines(
            device,
            &mesh_layout,
            mesh_shader,
            (vs_mesh, fs_mesh),
            samples,
            format,
        );
        let outline = gpu_tnl::outline_pipeline(
            device,
            &self.outline_layout,
            outline_shader,
            samples,
            format,
        );
        ToonPipes { tri, mesh, outline }
    }
}

/// Lazily-created toon pipeline store owned by `PcRenderer`.
pub(super) struct ToonGpu {
    source: ToonSource,
    /// Shader modules indexed by `tier * 2 + blend` (`tier`: 0=base,
    /// 1=linear, 2=linear+lamps).
    shaders: [Option<[wgpu::ShaderModule; 3]>; 6],
    pipes: [Option<ToonPipes>; Variant::COUNT],
}

impl ToonGpu {
    pub(super) fn new(source: ToonSource) -> ToonGpu {
        ToonGpu {
            source,
            shaders: Default::default(),
            pipes: Default::default(),
        }
    }

    pub(super) fn source(&self) -> ToonSource {
        self.source.clone()
    }

    pub(super) fn ensure_linear_layouts(
        &mut self,
        device: &wgpu::Device,
        groups: [&wgpu::BindGroupLayout; 3],
    ) {
        self.source.with_linear(device, groups);
    }

    pub(super) fn pipes(&self, v: Variant) -> Option<&ToonPipes> {
        self.pipes[v.slot()].as_ref()
    }

    pub(super) fn ensure(&mut self, device: &wgpu::Device, v: Variant, float: wgpu::TextureFormat) {
        if self.pipes(v).is_some() {
            return;
        }
        let tier = match v.linear {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        let key = tier * 2 + v.blend as usize;
        let shaders =
            self.shaders[key].get_or_insert_with(|| self.source.shaders(device, v.linear, v.blend));
        let built = self.source.build(device, shaders, v, float);
        self.pipes[v.slot()] = Some(built);
    }

    pub(super) fn install(&mut self, v: Variant, pipes: ToonPipes) {
        match &self.pipes[v.slot()] {
            Some(there) => there.adopt(&pipes),
            None => self.pipes[v.slot()] = Some(pipes),
        }
    }

    pub(super) fn swap_hdr(&mut self, parked: &mut Vec<Option<ToonPipes>>) {
        parked.resize_with(Variant::COUNT, || None);
        for (slot, other) in self
            .pipes
            .iter_mut()
            .zip(parked)
            .enumerate()
            .filter_map(|(i, p)| (i & 2 != 0).then_some(p))
        {
            std::mem::swap(slot, other);
        }
    }

    pub(super) fn built_over_float(&self, slot: usize) -> bool {
        slot & 2 != 0 && self.pipes.get(slot).is_some_and(Option::is_some)
    }
}
