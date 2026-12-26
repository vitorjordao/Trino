//! What is drawn once per pixel, over a scene without an alpha channel
//! (`ScenePrecision::Bits32`, ADR 0090).
//!
//! Planar shadows (`shadow.rs`: `mark` + `apply`) and translucent outlined
//! text (`fs_fade_mark` + `fs_fade_paint`) keep, in the scene's alpha, what
//! each pixel still shows of what is behind. `Rg11b10Ufloat` has none, so
//! there each such group of draws goes into an 8-bit texture of its own
//! instead: its color, and in its alpha how much of it lands (the strongest
//! of the overlapping shadows, the last of the overlapping glyphs, as the
//! marks do). The scene's pass ends before the group and the next one begins
//! with the layer over it.
//!
//! Only a frame with such a group makes the texture, and only the pipelines
//! of the 32-bit format hold these.

use super::batch::{Segment, SpriteMode, TriKind};
use super::blend::{self, module};
use super::{INSTANCE_STRIDE, MSAA_SAMPLES, SceneSources, TRI_VERTEX_STRIDE, tri_attributes};

pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What a layer holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LayerKind {
    Shadow,
    Text,
}

/// A segment's part in a layer: its kind, and whether it is the mark (else
/// the paint, which the layer has no use for).
fn part(s: &Segment) -> Option<(LayerKind, bool)> {
    match s {
        Segment::Tris { kind, .. } => match kind {
            TriKind::ShadowMark => Some((LayerKind::Shadow, true)),
            TriKind::ShadowApply => Some((LayerKind::Shadow, false)),
            _ => None,
        },
        Segment::Sprites { mode, .. } => match mode {
            SpriteMode::FadeMark => Some((LayerKind::Text, true)),
            SpriteMode::FadePaint => Some((LayerKind::Text, false)),
            SpriteMode::Blend => None,
        },
        _ => None,
    }
}

/// Whether `segments` hold a group drawn once per pixel.
pub(super) fn any(segments: &[Segment]) -> bool {
    segments.iter().any(|s| part(s).is_some())
}

/// Segments drawn as usual, then a group that goes through a layer.
pub(super) type Part<'a> = (&'a [Segment], Option<(LayerKind, &'a [Segment])>);

/// `segments` cut at those groups: what is drawn before each, and the group
/// (its marks, then its paints). What follows the last one has no group.
pub(super) fn split(segments: &[Segment]) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while at < segments.len() {
        let Some((kind, _)) = part(&segments[at]) else {
            at += 1;
            continue;
        };
        let start = at;
        let mut painted = false;
        while at < segments.len() {
            match part(&segments[at]) {
                Some((k, mark)) if k == kind && !(mark && painted) => painted |= !mark,
                // (A change of space between them moves no pixel.)
                None if matches!(segments[at], Segment::Space(_)) && !painted => {}
                _ => break,
            }
            at += 1;
        }
        out.push((&segments[from..start], Some((kind, &segments[start..at]))));
        from = at;
    }
    out.push((&segments[from..], None));
    out
}

/// The pipelines that fill a layer and put it over the scene, for one
/// format of scene and sample count.
pub(super) struct LayerPipes {
    pub shadow: wgpu::RenderPipeline,
    pub text: wgpu::RenderPipeline,
    /// Over encoded values; text and shadows over linear light.
    over: [wgpu::RenderPipeline; 3],
    bgl: wgpu::BindGroupLayout,
}

/// The composites' module (`ms`: each sample by itself).
pub(super) fn wgsl(ms: bool) -> String {
    let source = include_str!("once.wgsl").to_string() + blend::DECODE + blend::SHADOW_SHARE;
    if ms {
        blend::per_sample(&source)
    } else {
        source
    }
}

impl LayerPipes {
    pub fn new(
        device: &wgpu::Device,
        src: &SceneSources,
        ms: bool,
        scene: wgpu::TextureFormat,
    ) -> LayerPipes {
        let samples = if ms { MSAA_SAMPLES } else { 1 };
        let depth = |compare| {
            Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        };
        let multisample = wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        };
        let attrs = tri_attributes();
        let shadow = super::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-layer-shadow"),
                layout: Some(&src.tri_layout),
                vertex: wgpu::VertexState {
                    module: &src.shader,
                    entry_point: Some("vs_tri"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: TRI_VERTEX_STRIDE,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attrs,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &src.shader,
                    entry_point: Some("fs_shadow"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent::REPLACE,
                            // Max takes factors of one (WebGPU's rule).
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Max,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth(wgpu::CompareFunction::LessEqual),
                multisample,
                multiview_mask: None,
                cache: None,
            },
        );
        let instance = super::instance_attributes();
        let text = super::pipes::render(
            device,
            wgpu::RenderPipelineDescriptor {
                label: Some("trino-layer-text"),
                layout: Some(&src.sprite_layout),
                vertex: wgpu::VertexState {
                    module: &src.shader,
                    entry_point: Some("vs_sprite"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_STRIDE,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &instance,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &src.shader,
                    entry_point: Some("fs_fade_layer"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: depth(wgpu::CompareFunction::Always),
                multisample,
                multiview_mask: None,
                cache: None,
            },
        );
        let bgl = blend::copy_layout(device, ms);
        let shader = module(device, "once.wgsl", wgsl(ms));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trino-layer-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let over = [
            ("fs_layer", wgpu::BlendState::ALPHA_BLENDING),
            ("fs_layer_text", wgpu::BlendState::ALPHA_BLENDING),
            (
                "fs_layer_shadow",
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            ),
        ]
        .map(|(fs, blend)| {
            blend::full_pipeline(
                device,
                &layout,
                (&shader, "vs_layer", fs),
                (scene, Some(blend)),
                ms,
            )
        });
        LayerPipes {
            shadow,
            text,
            over,
            bgl,
        }
    }

    /// The draw that puts `layer` over the scene (`linear`: it holds linear
    /// light).
    pub fn composite(
        &self,
        device: &wgpu::Device,
        kind: LayerKind,
        linear: bool,
        layer: &wgpu::TextureView,
    ) -> (wgpu::RenderPipeline, wgpu::BindGroup) {
        let pipe = match (linear, kind) {
            (false, _) => 0,
            (true, LayerKind::Text) => 1,
            (true, LayerKind::Shadow) => 2,
        };
        (
            self.over[pipe].clone(),
            blend::texture_group(device, &self.bgl, layer),
        )
    }
}

/// The layer's texture, kept while frames use it.
pub(super) struct LayerTarget {
    size: (u32, u32),
    ms: bool,
    pub view: wgpu::TextureView,
    /// Frames since one drew in it.
    pub idle: u32,
}

impl LayerTarget {
    pub fn new(device: &wgpu::Device, size: (u32, u32), ms: bool) -> LayerTarget {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("trino-layer"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: if ms { MSAA_SAMPLES } else { 1 },
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        LayerTarget {
            size,
            ms,
            view: tex.create_view(&wgpu::TextureViewDescriptor::default()),
            idle: 0,
        }
    }

    pub fn fits(&self, size: (u32, u32), ms: bool) -> bool {
        (self.size, self.ms) == (size, ms)
    }

    pub fn bytes(&self) -> u64 {
        let samples = if self.ms { u64::from(MSAA_SAMPLES) } else { 1 };
        u64::from(self.size.0) * u64::from(self.size.1) * 4 * samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tris(kind: TriKind) -> Segment {
        Segment::Tris {
            first: 0,
            count: 3,
            texture: None,
            kind,
        }
    }

    fn text(mode: SpriteMode) -> Segment {
        Segment::Sprites {
            sprite: 1,
            instances: 0..1,
            clip: None,
            mode,
            bilinear: false,
        }
    }

    /// Two texts over each other are two layers (the second blends over the
    /// first), a shadow right after a text another; every segment lands in
    /// one place.
    #[test]
    fn each_group_is_a_layer_of_its_own() {
        use SpriteMode::{Blend, FadeMark, FadePaint};
        use TriKind::{Plain, ShadowApply, ShadowMark};
        let s = [
            tris(Plain),
            Segment::Space(true),
            text(FadeMark),
            text(FadeMark),
            text(FadePaint),
            text(FadeMark),
            text(FadePaint),
            Segment::Space(false),
            tris(ShadowMark),
            tris(ShadowApply),
            tris(ShadowMark),
            tris(ShadowApply),
            text(Blend),
        ];
        let parts = split(&s);
        let shape: Vec<_> = parts
            .iter()
            .map(|(before, g)| (before.len(), g.map(|(k, d)| (k, d.len()))))
            .collect();
        assert_eq!(
            shape,
            [
                (2, Some((LayerKind::Text, 3))),
                (0, Some((LayerKind::Text, 2))),
                (1, Some((LayerKind::Shadow, 2))),
                (0, Some((LayerKind::Shadow, 2))),
                (1, None),
            ]
        );
        assert!(any(&s) && !any(&s[..2]));
        assert_eq!(split(&s[..2]).len(), 1);
    }
}
