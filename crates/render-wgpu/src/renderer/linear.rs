//! The linear-light tier's GPU side (issue #185, ADR 0065): the frame's
//! linear light sets, the sun's map bound beside them, and the pipelines of
//! `linear.wgsl` on both T&L paths. Built the first time a frame draws
//! under [`trino_core::Renderer::set_linear_light`]; a game that never does
//! creates nothing here.

use trino_core::lit::{LinearLight, LocalFalloff, ShadowLookup, linear};
use trino_core::{MAX_LOCAL_LIGHTS, Vec3};

use super::lights::{GpuLight, MAX_SETS, SetKey};
use super::{gpu_tnl, shadow_map};

/// The bind group's slot in each module (`LINEAR_GROUP`).
const TRI_GROUP: u32 = 2;
const MESH_GROUP: u32 = 3;

/// The shared shading for a module whose lights' slot is `group`.
fn shading(group: u32) -> String {
    include_str!("linear.wgsl")
        .replace("LINEAR_GROUP", &group.to_string())
        .replace("SUNMAP", "texture_depth_2d")
}

/// The CPU path's module. The scene's other entry points come along; on
/// WebGL2 its depth reads are rewritten as the scene's own module's are.
pub(crate) fn tri_wgsl(webgl2: bool) -> String {
    let scene = if webgl2 {
        super::depth_as_float(super::SCENE_WGSL)
    } else {
        super::SCENE_WGSL.to_string()
    };
    scene + &shading(TRI_GROUP) + include_str!("linear_tri.wgsl")
}

/// The GPU T&L path's module.
pub(crate) fn mesh_wgsl() -> String {
    [
        include_str!("shaders_tnl.wgsl"),
        include_str!("layers.wgsl"),
        &shading(MESH_GROUP),
        include_str!("linear_mesh.wgsl"),
    ]
    .concat()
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

const SETS_BYTES: u64 = (core::mem::size_of::<LinearSet>() * MAX_SETS) as u64;
const SUN_MAP_BYTES: u64 = 80;

/// What makes two linear draws share a set.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct LinearKey {
    pub base: SetKey,
    pub linear: LinearLight,
    /// The view matrix's third row.
    pub depth: [f32; 4],
}

impl LinearKey {
    fn gpu(&self) -> LinearSet {
        let l = &self.linear;
        let v4 = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        // The base set's positions, axes and cones; the colors decoded.
        let base = self.base.gpu();
        let mut lights = base.lights;
        for (g, local) in lights.iter_mut().zip(self.base.locals.as_slice()) {
            g.color_spot = v4(linear(local.color) * local.intensity, g.color_spot[3]);
        }
        let (sh, up, down) = l.ambient.terms();
        let fog = self.base.light.fog;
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
            sh: sh.c.map(|c| v4(c, 0.0)),
            up: v4(up, 0.0),
            down: v4(down, 0.0),
            lights,
        }
    }
}

/// A frame's linear sets ([`super::lights::LightSets`]' rule: past
/// [`MAX_SETS`] states the rest takes the last).
#[derive(Default)]
pub(crate) struct LinearSets {
    keys: Vec<LinearKey>,
}

impl LinearSets {
    pub fn clear(&mut self) {
        self.keys.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn index(&mut self, key: LinearKey) -> u32 {
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            return i as u32;
        }
        if self.keys.len() < MAX_SETS {
            self.keys.push(key);
        }
        self.keys.len() as u32 - 1
    }

    fn sets(&self) -> Vec<LinearSet> {
        let mut sets = vec![bytemuck::Zeroable::zeroed(); MAX_SETS];
        for (s, k) in sets.iter_mut().zip(&self.keys) {
            *s = k.gpu();
        }
        sets
    }
}

/// `SunMap` in the shader; `None`: no map this frame, the sun reaches
/// everything.
fn sun_map(look: Option<&ShadowLookup>) -> [f32; 20] {
    let mut f = [0.0; 20];
    if let Some(l) = look {
        for (i, v) in l.matrix.m.iter().flatten().enumerate() {
            f[i] = *v;
        }
        f[12..16].copy_from_slice(&[l.offset, l.bias, l.spacing, l.distance]);
        f[16] = l.taps as f32;
        f[17] = 1.0;
    }
    f
}

/// Pipelines of one target (its format and samples).
pub(super) struct LinearPipes {
    /// The CPU path's triangles: opaque, blended, additive.
    pub tri: [wgpu::RenderPipeline; 3],
    /// The GPU path's, by [`gpu_tnl::linear_slot`].
    pub mesh: [wgpu::RenderPipeline; gpu_tnl::LINEAR_MESH_PIPES],
}

pub(super) struct LinearGpu {
    bgl: wgpu::BindGroupLayout,
    sets: wgpu::Buffer,
    params: wgpu::Buffer,
    compare: wgpu::Sampler,
    pub bg: wgpu::BindGroup,
    light: shadow_map::LightPass,
    tri_shader: wgpu::ShaderModule,
    mesh_shader: wgpu::ShaderModule,
    tri_layout: wgpu::PipelineLayout,
    mesh_layout: wgpu::PipelineLayout,
    /// By HDR, then multisampled.
    pipes: [[Option<LinearPipes>; 2]; 2],
}

fn bind(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    sets: &wgpu::Buffer,
    params: &wgpu::Buffer,
    map: &wgpu::TextureView,
    compare: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("trino-linear-bg"),
        layout: bgl,
        entries: &[
            entry(0, sets.as_entire_binding()),
            entry(1, params.as_entire_binding()),
            entry(2, wgpu::BindingResource::TextureView(map)),
            entry(3, wgpu::BindingResource::Sampler(compare)),
        ],
    })
}

impl LinearGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        tex3d: &wgpu::BindGroupLayout,
        webgl2: bool,
    ) -> LinearGpu {
        let uniform = |binding, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trino-linear-bgl"),
            entries: &[
                uniform(0, SETS_BYTES),
                uniform(1, SUN_MAP_BYTES),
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
            ],
        });
        let buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let sets = buffer("trino-linear-sets", SETS_BYTES);
        let params = buffer("trino-linear-sun-map", SUN_MAP_BYTES);
        let compare = shadow_map::compare_sampler(device);
        // A frame without a map binds one texel it never reads.
        let empty = shadow_map::map_texture(device, 1);
        let bg = bind(device, &bgl, &sets, &params, &empty, &compare);
        let module = |label, source: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let tnl = gpu_tnl::tnl_bgl(device);
        LinearGpu {
            tri_layout: layout(
                "trino-linear-tri-layout",
                &[Some(globals), Some(tex3d), Some(&bgl)],
            ),
            mesh_layout: layout(
                "trino-linear-mesh-layout",
                &[Some(globals), Some(tex3d), Some(&tnl), Some(&bgl)],
            ),
            tri_shader: module("linear_tri.wgsl", tri_wgsl(webgl2)),
            mesh_shader: module("linear_mesh.wgsl", mesh_wgsl()),
            light: shadow_map::LightPass::new(device),
            bgl,
            sets,
            params,
            compare,
            bg,
            pipes: Default::default(),
        }
    }

    pub(super) fn pipes(&self, hdr: bool, ms: bool) -> Option<&LinearPipes> {
        self.pipes[hdr as usize][ms as usize].as_ref()
    }

    /// Build the pipelines of a target if they are missing.
    pub(super) fn ensure(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        hdr: bool,
    ) {
        let slot = &mut self.pipes[hdr as usize][(samples > 1) as usize];
        if slot.is_some() {
            return;
        }
        let tri = |write, blend| {
            super::lit_tri_pipeline(
                device,
                &self.tri_layout,
                &self.tri_shader,
                ("vs_tri_linear", "fs_linear"),
                (format, samples),
                write,
                blend,
            )
        };
        let alpha = wgpu::BlendState::ALPHA_BLENDING;
        *slot = Some(LinearPipes {
            tri: [
                tri(true, alpha),
                tri(false, alpha),
                tri(false, super::ADDITIVE),
            ],
            mesh: gpu_tnl::linear_pipelines(
                device,
                &self.mesh_layout,
                &self.mesh_shader,
                samples,
                format,
            ),
        });
    }

    /// Write the frame's sets and, with a map, draw its casters `verts`
    /// from the sun. Before the scene's pass. Returns the bytes uploaded.
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sets: &LinearSets,
        map: Option<(&shadow_map::MapUniform, &[[f32; 3]])>,
    ) -> u32 {
        let bytes = sets.sets();
        queue.write_buffer(&self.sets, 0, bytemuck::cast_slice(&bytes));
        let look =
            map.map(|(p, _)| ShadowLookup::new(&p.fit, p.map_size, p.softness, p.taps, p.distance));
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&sun_map(look.as_ref())),
        );
        let mut uploaded = (SETS_BYTES + SUN_MAP_BYTES) as u32;
        if let Some((p, verts)) = map {
            let (n, fresh) =
                self.light
                    .encode(device, queue, encoder, verts, &p.fit.matrix, p.map_size);
            uploaded += n;
            if fresh {
                let view = self.light.view().expect("just drawn");
                self.bg = bind(
                    device,
                    &self.bgl,
                    &self.sets,
                    &self.params,
                    view,
                    &self.compare,
                );
            }
        }
        uploaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::lit::Ambient;
    use trino_core::render3d::DEFAULT_LIGHT;
    use trino_core::{Camera3, Color, LightList, LocalLight};

    fn key(linear: LinearLight) -> LinearKey {
        let mut locals = LightList::EMPTY;
        locals.set(
            &[LocalLight::point(Vec3::ZERO, Color::rgb(188, 0, 255), 3.0).with_intensity(4.0)],
            8,
        );
        LinearKey {
            base: SetKey::new(&Camera3::DEFAULT, &DEFAULT_LIGHT, &locals, 0.25),
            linear,
            depth: [0.0, 0.0, 1.0, 5.0],
        }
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
            diffuse: 0.96,
            shadow_strength: 0.5,
            ambient: Ambient::Trilight {
                sky: Vec3::ONE,
                equator: Vec3::ONE * 0.25,
                ground: Vec3::ZERO,
            },
        })
        .gpu();
        assert_eq!(s.sun, [3.0, 2.0, 1.0, 0.25]);
        assert_eq!(s.to_sun[3], 0.5);
        assert_eq!(s.misc[2..], [0.96, 1.0]);
        assert_eq!(s.sh[0][0], 0.25);
        assert_eq!((s.up[0], s.down[0]), (0.75, -0.25));
        // sRGB 188 is half of white's light, four times over; it isn't the
        // encoded 0.74 the base tier's set holds.
        assert!((s.lights[0].color_spot[0] - 2.0115).abs() < 1e-3);
        assert_eq!(s.lights[0].color_spot[1..], [0.0, 4.0, 0.0]);
    }

    #[test]
    fn equal_states_share_a_set() {
        let mut sets = LinearSets::default();
        let a = key(LinearLight::DEFAULT);
        let b = key(LinearLight {
            shadow_strength: 0.5,
            ..LinearLight::DEFAULT
        });
        assert_eq!([sets.index(a), sets.index(b), sets.index(a)], [0, 1, 0]);
    }

    #[test]
    fn webgl2_translates_both_modules() {
        for (name, source) in [("tri", tri_wgsl(true)), ("mesh", mesh_wgsl())] {
            let n = super::super::webgl2_tests::glsl_es_300(&source)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(n > 0, "{name}");
        }
    }
}
