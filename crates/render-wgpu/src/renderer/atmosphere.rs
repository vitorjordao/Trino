//! The atmosphere (ADR 0048, Bongo-Kart #84, #91): the PC native and Web
//! pass of [`trino_core::atmosphere`]. `atmosphere.wgsl` has the passes;
//! this module owns their pipelines, the two half-size shaft targets and
//! the uniform.
//!
//! One pass per scene color format and depth kind (8-bit or HDR scene,
//! single or multisampled depth), each built on the first frame that needs
//! it or by a precompile job (`JobKind::Atmosphere`). The shaft targets are
//! allocated on the first frame with shafts, grown and never shrunk (the
//! frames of dynamic resolution use their top-left corner). The bind groups
//! hold the frame's depth view, so they are made per frame: at most three,
//! no invalidation to keep in step with resizes.

use trino_core::Atmosphere;

/// Picture pixels per shaft texel (each way) for a 3D allocated
/// `extent_height` lines tall: 2, and 4 above 540 lines (the shafts are a
/// blur: a quarter of the texels draws the same light at a quarter of the
/// cost, as the AO's half resolution does). By the allocation, not the
/// size in use, so dynamic resolution never switches it mid-run.
pub(super) const fn shaft_scale(extent_height: u32) -> u32 {
    if extent_height > 540 { 4 } else { 2 }
}

/// The shaft targets' format: half floats where the adapter renders them
/// (the post stack's check), else 8 bits.
fn shaft_format(hdr: bool) -> wgpu::TextureFormat {
    if hdr {
        wgpu::TextureFormat::R16Float
    } else {
        wgpu::TextureFormat::R8Unorm
    }
}

/// Everything the passes read besides the textures; layout mirrored by
/// `AtmosParams` in atmosphere.wgsl.
#[derive(Clone, Copy, Debug)]
pub struct AtmosUniform {
    /// The picture's size in use.
    pub size: (u32, u32),
    /// Focal length in pixels and the near plane of the depth `1 − near/z`.
    pub focal: f32,
    pub near: f32,
    /// Clamped.
    pub air: Atmosphere,
    /// The eye's world height (`Atmosphere::height_of(camera.eye)`).
    pub eye_height: f32,
    /// The world's up and the direction toward the sun, in view space.
    pub up_view: [f32; 3],
    pub sun_view: [f32; 3],
    /// The sun on the picture (pixels) and the shafts' strength this
    /// frame (`air.shafts` times the fade; 0: no shaft passes).
    pub sun_px: [f32; 2],
    pub shafts: f32,
    /// The shaft targets' allocated size (texels).
    pub shaft_alloc: (u32, u32),
    /// Picture pixels per shaft texel ([`shaft_scale`]).
    pub shaft_scale: u32,
}

impl AtmosUniform {
    /// The shaft targets' size in use.
    pub fn shaft_size(&self) -> (u32, u32) {
        (
            self.size.0.div_ceil(self.shaft_scale.max(1)),
            self.size.1.div_ceil(self.shaft_scale.max(1)),
        )
    }

    fn bytes(&self) -> [u8; 144] {
        let a = &self.air;
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let c = |c: trino_core::Color| {
            [
                c.r as f32 / 255.0,
                c.g as f32 / 255.0,
                c.b as f32 / 255.0,
                1.0,
            ]
        };
        let (sw, sh) = self.shaft_size();
        let fix = |v: f32| if v.is_finite() { v } else { 0.0 };
        let words: [f32; 36] = [
            w,
            h,
            w * 0.5,
            h * 0.5,
            self.focal,
            self.near,
            a.start,
            a.sky_distance,
            a.density,
            a.falloff,
            fix(self.eye_height - a.base_height),
            a.max_opacity,
            fix(self.up_view[0]),
            fix(self.up_view[1]),
            fix(self.up_view[2]),
            a.sun_power,
            fix(self.sun_view[0]),
            fix(self.sun_view[1]),
            fix(self.sun_view[2]),
            fix(self.shafts).clamp(0.0, 1.0),
            c(a.color)[0],
            c(a.color)[1],
            c(a.color)[2],
            a.sky_opacity,
            c(a.sun_color)[0],
            c(a.sun_color)[1],
            c(a.sun_color)[2],
            1.0,
            fix(self.sun_px[0]),
            fix(self.sun_px[1]),
            self.shaft_alloc.0.max(1) as f32,
            self.shaft_alloc.1.max(1) as f32,
            sw as f32,
            sh as f32,
            self.shaft_scale.max(1) as f32,
            0.0,
        ];
        let mut b = [0u8; 144];
        for (i, w) in words.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        b
    }
}

/// The two shaft targets (mask → coarse → fine ping-pong).
struct ShaftTargets {
    size: (u32, u32),
    a: wgpu::TextureView,
    b: wgpu::TextureView,
}

/// `atmosphere.wgsl` for the depth it reads.
pub(crate) fn wgsl(multisampled: bool, webgl2: bool) -> String {
    let source = include_str!("atmosphere.wgsl");
    if multisampled {
        source.replace("texture_depth_2d", "texture_depth_multisampled_2d")
    } else if webgl2 {
        super::depth_as_float(source)
    } else {
        source.to_string()
    }
}

/// [`wgsl`] with the composite over a scene of linear light (`blend.rs`).
pub(crate) fn over_wgsl(multisampled: bool, webgl2: bool) -> String {
    let entry = (
        "fs_composite",
        "fs_over_composite",
        super::blend::Sum::Premultiplied,
    );
    super::blend::over_wgsl(&wgsl(multisampled, webgl2), &[entry])
}

/// Group 0: the params, the depth, the shafts and their sampler.
fn layout_entries(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
) -> wgpu::BindGroupLayout {
    let mut entries = vec![
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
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
                sample_type: super::depth_sample_type(webgl2 && !multisampled),
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 4,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
    ];
    // WebGL2 reads the depth through a nearest sampler (`depth_as_float`).
    let webgl2 = webgl2 && !multisampled;
    if webgl2 {
        entries.push(super::nearest_sampler_entry(super::NEAREST_DEPTH_BINDING.1));
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trino-atmosphere-bgl"),
        entries: &entries,
    })
}

/// The composite over a scene of linear light, for an [`AtmosPass`] of this
/// kind.
pub(super) fn over(
    device: &wgpu::Device,
    multisampled: bool,
    webgl2: bool,
    format: wgpu::TextureFormat,
) -> super::blend::Over {
    let bgl = layout_entries(device, multisampled, webgl2);
    let source = over_wgsl(multisampled, webgl2);
    let shader = super::blend::module(device, "trino-atmosphere (linear scene)", source);
    super::blend::Over::new(device, &shader, "fs_over_composite", &bgl, format)
}

pub(super) struct AtmosPass {
    bgl: wgpu::BindGroupLayout,
    /// WebGL2's nearest sampler for the depth (`super::depth_as_float`).
    nearest: Option<wgpu::Sampler>,
    linear: wgpu::Sampler,
    params: wgpu::Buffer,
    composite: wgpu::RenderPipeline,
    mask: wgpu::RenderPipeline,
    coarse: wgpu::RenderPipeline,
    fine: wgpu::RenderPipeline,
    /// What the composite reads without shafts (1 × 1, black).
    blank: wgpu::TextureView,
    shaft_format: wgpu::TextureFormat,
    targets: Option<ShaftTargets>,
    /// The depth's kind ([`wgsl`]), and the composite over a scene of
    /// linear light, built with the first one.
    kind: (bool, bool),
    /// The scene color it writes.
    format: wgpu::TextureFormat,
    pub over: Option<super::blend::Over>,
}

impl AtmosPass {
    /// Its shaft targets' video memory.
    pub(super) fn bytes(&self) -> u64 {
        let of = super::memory::view_bytes;
        self.targets.as_ref().map_or(0, |t| of(&t.a) + of(&t.b))
    }
}

/// What [`AtmosPass::encode`] did.
pub(super) struct AtmosWork {
    pub upload: u32,
    pub shafts: bool,
}

impl AtmosPass {
    /// Let go of the shafts' targets, which the next frame makes again.
    pub(super) fn release(&mut self) {
        self.targets = None;
    }

    /// `color_format`: the scene color it blends over; `multisampled`: the
    /// depth it reads is the MSAA depth target (each pixel's first
    /// sample); `hdr`: the adapter renders half floats (the shafts' format).
    pub(super) fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        multisampled: bool,
        webgl2: bool,
        hdr: bool,
    ) -> AtmosPass {
        let kind = (multisampled, webgl2);
        let shader = super::blend::module(device, "trino-atmosphere", wgsl(multisampled, webgl2));
        let bgl = layout_entries(device, multisampled, webgl2);
        let webgl2 = webgl2 && !multisampled;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-atmosphere-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = |label: &str, entry: &str, format, blend| {
            crate::renderer::pipes::render(
                device,
                wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_full"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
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
        };
        // fog · a + shafts over the frame: premultiplied; the frame's alpha
        // stays.
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let shaft_format = shaft_format(hdr);
        let blank = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("trino-atmosphere-blank"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        AtmosPass {
            nearest: webgl2.then(|| super::nearest_sampler(device)),
            linear: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("trino-atmosphere-linear"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trino-atmosphere-params"),
                size: 144,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            composite: pipeline(
                "trino-atmosphere-composite",
                "fs_composite",
                color_format,
                Some(over),
            ),
            mask: pipeline("trino-atmosphere-mask", "fs_mask", shaft_format, None),
            coarse: pipeline("trino-atmosphere-coarse", "fs_coarse", shaft_format, None),
            fine: pipeline("trino-atmosphere-fine", "fs_fine", shaft_format, None),
            blank,
            shaft_format,
            bgl,
            targets: None,
            kind,
            over: None,
            format: color_format,
        }
    }

    /// The shaft targets, at least `size`: grown, never shrunk.
    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32)) -> (u32, u32) {
        if let Some(t) = &self.targets
            && t.size.0 >= size.0
            && t.size.1 >= size.1
        {
            return t.size;
        }
        let size = self
            .targets
            .as_ref()
            .map_or(size, |t| (t.size.0.max(size.0), t.size.1.max(size.1)));
        let target = |label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0.max(1),
                        height: size.1.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.shaft_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        self.targets = Some(ShaftTargets {
            size,
            a: target("trino-atmosphere-shaft-a"),
            b: target("trino-atmosphere-shaft-b"),
        });
        size
    }

    fn group(
        &self,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
        input: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: self.params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(input),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(&self.linear),
            },
        ];
        if let Some(s) = &self.nearest {
            entries.push(wgpu::BindGroupEntry {
                binding: super::NEAREST_DEPTH_BINDING.1,
                resource: wgpu::BindingResource::Sampler(s),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("trino-atmosphere-bg"),
            layout: &self.bgl,
            entries: &entries,
        })
    }

    /// Record the passes: the shafts (when `params.shafts > 0`) at their
    /// reduced size, then the composite over `color` (`under`: the scene
    /// holds linear light; read there, `color` is written whole). `zone` marks where
    /// each starts (the trace's GPU zones: `sun shafts`, `atmosphere`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        under: Option<&wgpu::TextureView>,
        params: &AtmosUniform,
        mut zone: impl FnMut(&mut wgpu::CommandEncoder, &'static str),
    ) -> AtmosWork {
        let shafts = params.shafts > 0.0;
        let mut params = *params;
        if shafts {
            params.shaft_alloc = self.targets(device, params.shaft_size());
        }
        let bytes = params.bytes();
        queue.write_buffer(&self.params, 0, &bytes);
        let run = |encoder: &mut wgpu::CommandEncoder,
                   pipeline: &wgpu::RenderPipeline,
                   bg: &wgpu::BindGroup,
                   target: &wgpu::TextureView,
                   load: wgpu::LoadOp<wgpu::Color>,
                   area: (u32, u32)| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("trino-atmosphere-pass"),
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
        let composite_bg = if shafts {
            let t = self.targets.as_ref().expect("built above");
            let plain = self.group(device, depth, &self.blank);
            let from_a = self.group(device, depth, &t.a);
            let from_b = self.group(device, depth, &t.b);
            let area = params.shaft_size();
            let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
            zone(encoder, "sun shafts");
            run(encoder, &self.mask, &plain, &t.a, clear, area);
            run(encoder, &self.coarse, &from_a, &t.b, clear, area);
            run(encoder, &self.fine, &from_b, &t.a, clear, area);
            from_a
        } else {
            self.group(device, depth, &self.blank)
        };
        zone(encoder, "atmosphere");
        if let Some(from) = under {
            let (ms, webgl2) = self.kind;
            let format = self.format;
            let over = self
                .over
                .get_or_insert_with(|| over(device, ms, webgl2, format));
            over.encode(device, encoder, &composite_bg, (from, color), params.size);
        } else {
            run(
                encoder,
                &self.composite,
                &composite_bg,
                color,
                wgpu::LoadOp::Load,
                params.size,
            );
        }
        AtmosWork {
            upload: bytes.len() as u32,
            shafts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        let air = Atmosphere {
            base_height: 2.0,
            ..Atmosphere::DUSK
        };
        let u = AtmosUniform {
            size: (641, 360),
            focal: 312.0,
            near: 0.05,
            air,
            eye_height: 12.0,
            up_view: [0.0, 1.0, 0.0],
            sun_view: [0.1, 0.2, 0.97],
            sun_px: [400.0, 100.0],
            shafts: 0.25,
            shaft_alloc: (400, 200),
            shaft_scale: 2,
        };
        let b = u.bytes();
        let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        // size, center
        assert_eq!((f(0), f(1), f(2), f(3)), (641.0, 360.0, 320.5, 180.0));
        // focal, near, start, sky_distance
        assert_eq!(
            (f(4), f(5), f(6), f(7)),
            (312.0, 0.05, air.start, air.sky_distance)
        );
        // density, falloff, eye height above the base, max opacity
        assert_eq!(
            (f(8), f(9), f(10), f(11)),
            (air.density, air.falloff, 10.0, air.max_opacity)
        );
        // up (offset 48) + sun power, sun (64) + strength
        assert_eq!((f(12), f(13), f(14), f(15)), (0.0, 1.0, 0.0, air.sun_power));
        assert_eq!((f(16), f(17), f(18), f(19)), (0.1, 0.2, 0.97, 0.25));
        // color (80), sun color (96)
        assert_eq!(f(20), air.color.r as f32 / 255.0);
        assert_eq!(f(26), air.sun_color.b as f32 / 255.0);
        // sun_px (112): position, allocated size; shaft (128): size in use,
        // scale
        assert_eq!((f(28), f(29), f(30), f(31)), (400.0, 100.0, 400.0, 200.0));
        assert_eq!((f(32), f(33), f(34)), (321.0, 180.0, 2.0));
        assert_eq!(u.shaft_size(), (321, 180));
        let quarter = AtmosUniform {
            shaft_scale: 4,
            ..u
        };
        assert_eq!(quarter.shaft_size(), (161, 90));
        assert_eq!(
            f32::from_le_bytes(quarter.bytes()[136..140].try_into().unwrap()),
            4.0
        );
        // Never a NaN into the shader.
        let bad = AtmosUniform {
            eye_height: f32::NAN,
            sun_view: [f32::NAN, 0.0, 1.0],
            sun_px: [f32::INFINITY, 0.0],
            shafts: f32::NAN,
            ..u
        };
        assert!(
            bad.bytes()
                .chunks(4)
                .all(|w| f32::from_le_bytes(w.try_into().unwrap()).is_finite())
        );
    }

    #[test]
    fn the_shafts_go_to_a_quarter_above_540_lines() {
        assert_eq!(shaft_scale(180), 2);
        assert_eq!(shaft_scale(540), 2);
        assert_eq!(shaft_scale(541), 4);
        assert_eq!(shaft_scale(2160), 4);
    }
}
