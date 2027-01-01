//! CPU side of the sprite renderer: turning draw calls into GPU instances
//! and grouping consecutive same-texture draws into batch runs.
//!
//! Pure code — everything here is unit-testable without a GPU.

use core::ops::Range;
use trino_core::{Rect, SpriteParams, TexFilter, Vec2};

/// A 2D draw's scissor: the edges `[x0, y0, x1, y1]` in screen pixels,
/// whole.
pub type Clip = [i32; 4];

/// `rect`'s edges to the nearest pixel (the edges, not the size: rectangles
/// that touch stay seamless). A rectangle with no area, a negative size or
/// a NaN is empty.
pub fn clip_of(rect: Rect) -> Clip {
    // The float-to-int cast saturates and maps NaN to 0.
    let edge = |v: f32| (v + 0.5).floor() as i32;
    let (x0, y0) = (edge(rect.pos.x), edge(rect.pos.y));
    [
        x0,
        y0,
        edge(rect.pos.x + rect.size.x).max(x0),
        edge(rect.pos.y + rect.size.y).max(y0),
    ]
}

/// The scissor rectangle `(x, y, width, height)` of a pass whose viewport
/// has `physical` pixels for a screen of `logical` pixels (a render scale),
/// cut to the viewport; `None` when nothing is left to draw.
pub fn scissor_pixels(
    clip: Option<Clip>,
    logical: (u32, u32),
    physical: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let Some([x0, y0, x1, y1]) = clip else {
        return Some((0, 0, physical.0, physical.1));
    };
    let map = |v: i32, from: u32, to: u32| {
        let v = v as f64 * to as f64 / from.max(1) as f64;
        (v + 0.5).floor().clamp(0.0, to as f64) as u32
    };
    let (px0, px1) = (
        map(x0, logical.0, physical.0),
        map(x1, logical.0, physical.0),
    );
    let (py0, py1) = (
        map(y0, logical.1, physical.1),
        map(y1, logical.1, physical.1),
    );
    (px1 > px0 && py1 > py0).then(|| (px0, py0, px1 - px0, py1 - py0))
}

/// One recorded `draw_sprite` call, resolved against the sprite's pixel size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawCommand {
    pub sprite: u32,
    pub pos: Vec2,
    pub size: Vec2,
    pub rotation: f32,
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub tint: [f32; 4],
    /// The scissor this draw was recorded under.
    pub clip: Option<Clip>,
    pub mode: SpriteMode,
    /// Read between texels, inside `uv0..uv1` only
    /// ([`SpriteParams::filter`]).
    pub bilinear: bool,
}

/// How a sprite instance lands on the picture.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum SpriteMode {
    /// Alpha-blended, as every sprite draw is.
    #[default]
    Blend,
    /// Translucent outlined text, first pass: only the destination's alpha is
    /// written, with how much of what is behind the pixel keeps (`tint.a`).
    FadeMark,
    /// Second pass: each marked pixel is painted once, by the first draw
    /// that reaches it.
    FadePaint,
}

/// Turn the copies of an outlined text (`text::draw_fx` with the text
/// opaque: eight outline copies of every glyph, then the glyphs) into the
/// passes that blend it as one at `alpha`: mark the outline, then the glyphs
/// over it, then paint the glyphs and then what is left of the outline.
pub fn push_fade(commands: &mut Vec<Cmd>, copies: &[Cmd], alpha: f32) {
    let (outline, glyphs) = copies.split_at(copies.len() / 9 * 8);
    let pass = |commands: &mut Vec<Cmd>, run: &[Cmd], mode: SpriteMode| {
        commands.extend(run.iter().filter_map(|c| match c {
            Cmd::Sprite(c) => {
                let mut c = *c;
                c.mode = mode;
                if mode == SpriteMode::FadeMark {
                    // What is left of what is behind.
                    c.tint[3] = 1.0 - alpha * c.tint[3];
                }
                Some(Cmd::Sprite(c))
            }
            _ => None,
        }));
    };
    pass(commands, outline, SpriteMode::FadeMark);
    pass(commands, glyphs, SpriteMode::FadeMark);
    pass(commands, glyphs, SpriteMode::FadePaint);
    pass(commands, outline, SpriteMode::FadePaint);
}

/// GPU instance layout. Must match `shaders.wgsl` (`VsIn`) and
/// [`instance_layout`].
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub rotation: f32,
    /// 1 = [`DrawCommand::bilinear`]: the shader keeps the reads inside
    /// `uv0..uv1`.
    pub bilinear: f32,
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub tint: [f32; 4],
}

pub const INSTANCE_STRIDE: u64 = core::mem::size_of::<Instance>() as u64;

use trino_core::render3d::TexBind;

/// Texture state of a triangle run: the sprite, tiled (models) or clamped
/// (billboards), its filter and detail layer (`trino_core`'s backend helper,
/// [`TexBind`], read through `Deref`), and the slot of its surface layers in
/// the renderer's table (ADR 0047; 0 = none). The slot lives here and not
/// in the core's binding: the consoles keep a `TexBind` per batch triangle
/// and draw no layers, so theirs stays as it was.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TexKey {
    pub bind: TexBind,
    pub layers: u16,
    /// The slot of what a scrolling draw's layers add to their coordinates
    /// (`layers::LayerPhases`; 0 = nothing).
    pub phase: u16,
    /// The draw's surface palette (`Palettes::slot`); 0: none.
    pub palette: u16,
}

impl core::ops::Deref for TexKey {
    type Target = TexBind;
    fn deref(&self) -> &TexBind {
        &self.bind
    }
}

impl TexKey {
    /// [`TexBind::model`] and the draw's layers
    /// ([`trino_core::ModelParams::layers`]).
    pub fn model(
        id: u32,
        params: &trino_core::ModelParams,
        default: trino_core::TexFilter,
    ) -> TexKey {
        TexKey {
            bind: TexBind::model(id, params, default),
            layers: params.layers.0,
            phase: 0,
            palette: 0,
        }
    }

    /// The draw reads a surface's maps or a palette (`surface.rs`): its
    /// slot is a surface's or it names a palette, which only a draw lit per
    /// pixel keeps.
    pub fn has_maps(&self) -> bool {
        self.palette != 0 || trino_core::LayersId(self.layers).surface().is_some()
    }

    /// Which of `surface.rs`'s two fills reads it: 0 maps, 1 a palette.
    pub fn fill(&self) -> usize {
        usize::from(self.palette != 0)
    }

    /// This key drawn with the palette `slot`, instead of any layers.
    /// `march`: the id of the material's surface where its parallax marches
    /// the palette's heights, else 0.
    pub fn with_palette(self, slot: u16, march: u16) -> TexKey {
        TexKey {
            layers: march,
            palette: slot,
            ..self
        }
    }

    /// This key with its layers' `phase`.
    pub fn scrolled(self, phase: u16) -> TexKey {
        TexKey { phase, ..self }
    }

    /// [`TexBind::billboard`].
    pub fn billboard(id: u32, default: trino_core::TexFilter) -> TexKey {
        TexKey {
            bind: TexBind::billboard(id, default),
            layers: 0,
            phase: 0,
            palette: 0,
        }
    }

    /// [`TexBind::group`] with the layers' slots folded in (non-zero; equal
    /// keys share it, unequal ones may collide).
    pub fn group(&self) -> u64 {
        let layers = (self.layers as u64) << 16 ^ (self.palette as u64) << 32;
        (self.bind.group() ^ layers ^ (self.phase as u64) << 48).max(1)
    }
}

/// Which triangle pipeline a run of 3D triangles takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TriKind {
    /// Vertex colors × the texture.
    Plain,
    /// Shaded per pixel (local lights, specular, wetness).
    Lit,
    /// Opaque alpha-cutout triangles (`SpriteAlpha::Cutout` or
    /// `Renderer::set_alpha_cutoff`, ADR 0085).
    PlainCut,
    LitCut,
    /// [`Plain`](Self::Plain) and [`Lit`](Self::Lit) triangles that blend
    /// (vertex alpha, a model texture with alpha): after the batch's opaque
    /// triangles, back to front, depth tested but never written.
    PlainBlend,
    LitBlend,
    /// Triangles of an additive draw (`Blend::Add`): added to the frame,
    /// sorted with the blended ones, depth tested but never written.
    PlainAdd,
    LitAdd,
    /// Triangles of a multiply draw (`Blend::Multiply`, ADR 0085): multiplies
    /// the frame, sorted with the blended ones, depth tested, never written.
    PlainMultiply,
    LitMultiply,
    /// [`Lit`](Self::Lit), [`LitCut`](Self::LitCut),
    /// [`LitBlend`](Self::LitBlend), [`LitAdd`](Self::LitAdd) and
    /// [`LitMultiply`](Self::LitMultiply) triangles of the linear-light tier
    /// (ADR 0067, `linear.rs`): their set is one of this block of linear ones.
    Linear(u8),
    LinearCut(u8),
    LinearBlend(u8),
    LinearAdd(u8),
    LinearMultiply(u8),
    /// Base-tier toon ramp triangles (`toon.rs`, issue #400, ADR 0115).
    Toon,
    ToonCut,
    ToonBlend,
    ToonAdd,
    ToonMultiply,
    /// Linear-light-tier toon ramp triangles (`toon.rs`).
    ToonLinear(u8),
    ToonLinearCut(u8),
    ToonLinearBlend(u8),
    ToonLinearAdd(u8),
    ToonLinearMultiply(u8),
    /// A water surface (ADR 0015): translucent, after the batch's others.
    Water,
    /// Blob and planar shadows (ADR 0025, `shadow.rs`): blended over the
    /// batch's opaque triangles, before its water.
    Shadow,
    /// Planar shadows drawn once per pixel: the alpha mark, then the blend
    /// over the same vertices.
    ShadowMark,
    ShadowApply,
}

impl TriKind {
    /// Drawn in bands of light (`toon.rs`), and whether by the linear tier.
    pub fn toon(self) -> Option<bool> {
        use TriKind as K;
        match self {
            K::Toon | K::ToonCut | K::ToonBlend | K::ToonAdd | K::ToonMultiply => Some(false),
            K::ToonLinear(_)
            | K::ToonLinearCut(_)
            | K::ToonLinearBlend(_)
            | K::ToonLinearAdd(_)
            | K::ToonLinearMultiply(_) => Some(true),
            _ => None,
        }
    }

    /// Lit per pixel by one light, without bands: the base tier's (`false`) or
    /// the linear one's. What a surface with maps draws as (`surface.rs`).
    pub fn per_pixel(self) -> Option<bool> {
        use TriKind as K;
        match self {
            K::Lit | K::LitCut | K::LitBlend | K::LitAdd | K::LitMultiply => Some(false),
            K::Linear(_)
            | K::LinearCut(_)
            | K::LinearBlend(_)
            | K::LinearAdd(_)
            | K::LinearMultiply(_) => Some(true),
            _ => None,
        }
    }

    /// The block of sets a linear draw without bands reads.
    pub fn linear_block(self) -> Option<u8> {
        use TriKind as K;
        match self {
            K::Linear(b)
            | K::LinearCut(b)
            | K::LinearBlend(b)
            | K::LinearAdd(b)
            | K::LinearMultiply(b) => Some(b),
            _ => None,
        }
    }

    /// The slot of its pipeline in `surface::SurfacePipes::tri`.
    pub fn surface_slot(self) -> usize {
        use TriKind as K;
        match self {
            K::LitBlend | K::LinearBlend(_) => 1,
            K::LitAdd | K::LinearAdd(_) => 2,
            K::LitCut | K::LinearCut(_) => 3,
            K::LitMultiply | K::LinearMultiply(_) => 4,
            _ => 0,
        }
    }

    /// The slot of its pipeline in `toon::ToonPipes::tri`.
    pub fn toon_slot(self) -> usize {
        use TriKind as K;
        match self {
            K::ToonBlend | K::ToonLinearBlend(_) => 1,
            K::ToonAdd | K::ToonLinearAdd(_) => 2,
            K::ToonCut | K::ToonLinearCut(_) => 3,
            K::ToonMultiply | K::ToonLinearMultiply(_) => 4,
            _ => 0,
        }
    }
}

/// One recorded draw call: a sprite quad or a run of 3D triangle vertices
/// (already transformed/lit by `trino_core::render3d`; the vertices live in
/// the renderer's triangle vertex list).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Sprite(DrawCommand),
    /// A run of free-form 2D triangle vertices (`tri2d::Tri2dVertex`, in the
    /// renderer's 2D list) over one sprite.
    Triangles2d {
        first: u32,
        count: u32,
        sprite: u32,
        clip: Option<Clip>,
    },
    /// `texture`: sprite handle sampled by these triangles (None = vertex
    /// colors only). `kind`: the pipeline.
    Tris {
        first: u32,
        count: u32,
        texture: Option<TexKey>,
        kind: TriKind,
    },
    /// Instanced draw calls of the GPU T&L path (`gpu_tnl::GpuBatch`
    /// indices): a batch's opaque GPU draws, ahead of its CPU triangles,
    /// its translucent and additive ones among the CPU path's blended
    /// triangles, and
    /// (`water`) its water surfaces, last.
    Meshes {
        first: u32,
        count: u32,
        water: bool,
    },
    /// The draws after it blend in linear light (`true`, `blend.rs`) or on
    /// the encoded values again. A frame starts on the encoded ones, and
    /// one that never blends in linear light holds none.
    Space(bool),
}

/// GPU triangle vertex. Must match `shaders.wgsl` (`TriIn`).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TriVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
    /// Normalized depth (0 = near) written to the depth buffer — real
    /// per-pixel occlusion; the painter batch sort is only a tie-break.
    pub depth: f32,
    /// Clip-space w: the view depth for textured triangles (perspective-
    /// correct UVs), 1.0 for vertex-color-only ones (affine, as always).
    pub w: f32,
    pub uv: [f32; 2],
    /// Per-pixel lighting inputs (the lit pipeline only; zero elsewhere):
    /// world position, world normal (zero = leave unlit), the unlit color
    /// (`SurfaceVert::base`), gloss 0..1, and the light set index plus 8 ×
    /// the mask of the local lights that reach the draw plus 2048 × its
    /// metal (0..=255: 19 bits, exact in an f32).
    pub world: [f32; 3],
    pub normal: [f32; 3],
    pub base: [f32; 4],
    pub gloss: f32,
    pub set: f32,
    /// Texture sampling: bit 0 = point filter (the N64 look's 3-point
    /// otherwise), bit 1 = clamped at the edges in that look; and the detail layer's UV scale (0 = no detail, else a
    /// power of two up to 16). Two bytes each: with `weights` they take the
    /// eight bytes of two floats, so the weights cost no draw any upload.
    pub tex: [u16; 2],
    /// What the vertex weighs its draw's surface layers with
    /// (`SurfaceLayers::vertex_weights`; white elsewhere).
    pub weights: [u8; 4],
}

pub const TRI_VERTEX_STRIDE: u64 = core::mem::size_of::<TriVertex>() as u64;

/// A contiguous stretch of same-pipeline work, in draw order.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    /// Sprite instances sharing one texture, scissor, mode and filter (one
    /// instanced draw call).
    Sprites {
        sprite: u32,
        instances: Range<u32>,
        clip: Option<Clip>,
        mode: SpriteMode,
        bilinear: bool,
    },
    /// Vertex range into the 2D triangle buffer, one texture and scissor.
    Triangles2d {
        first: u32,
        count: u32,
        sprite: u32,
        clip: Option<Clip>,
    },
    /// Vertex range into the triangle vertex buffer, one texture.
    Tris {
        first: u32,
        count: u32,
        texture: Option<TexKey>,
        kind: TriKind,
    },
    /// GPU T&L draw calls (`gpu_tnl::GpuBatch` indices). Water calls
    /// never share a segment with others: the per-pixel water's depth copy
    /// is taken between segments.
    Meshes { first: u32, count: u32, water: bool },
    /// [`Cmd::Space`].
    Space(bool),
}

/// The stretches of `segments` that blend in one space each, in order:
/// whether in linear light, and their segments. `space` is what the
/// segments before left, and becomes what these leave.
pub fn spaces<'a>(segments: &'a [Segment], space: &mut bool) -> Vec<(bool, &'a [Segment])> {
    let mut out = Vec::new();
    for run in segments.split_inclusive(|s| matches!(s, Segment::Space(_))) {
        let (draws, next) = match run.split_last() {
            Some((Segment::Space(l), draws)) => (draws, Some(*l)),
            _ => (run, None),
        };
        if !draws.is_empty() {
            out.push((*space, draws));
        }
        *space = next.unwrap_or(*space);
    }
    out
}

/// Resolve a `draw_sprite` call into a command: apply scale to the sprite's
/// native pixel size, encode flips as swapped UVs, normalize tint.
pub fn make_command(
    sprite: u32,
    pos: Vec2,
    sprite_size: (u32, u32),
    params: &SpriteParams,
) -> DrawCommand {
    let (tw, th) = (sprite_size.0 as f32, sprite_size.1 as f32);
    // Region in sprite pixels (clamped to the texture), else the whole sprite.
    let (rx, ry, rw, rh) = match params.region {
        Some(r) => {
            let x0 = r.pos.x.clamp(0.0, tw);
            let y0 = r.pos.y.clamp(0.0, th);
            let x1 = (r.pos.x + r.size.x).clamp(x0, tw);
            let y1 = (r.pos.y + r.size.y).clamp(y0, th);
            (x0, y0, x1 - x0, y1 - y0)
        }
        None => (0.0, 0.0, tw, th),
    };
    let size = Vec2::new(rw * params.scale.x, rh * params.scale.y);
    let (mut u0, mut u1) = (rx / tw.max(1.0), (rx + rw) / tw.max(1.0));
    let (mut v0, mut v1) = (ry / th.max(1.0), (ry + rh) / th.max(1.0));
    if params.flip_x {
        core::mem::swap(&mut u0, &mut u1);
    }
    if params.flip_y {
        core::mem::swap(&mut v0, &mut v1);
    }
    DrawCommand {
        sprite,
        pos,
        size,
        rotation: params.rotation,
        uv0: [u0, v0],
        uv1: [u1, v1],
        clip: None,
        mode: SpriteMode::Blend,
        bilinear: params.filter == TexFilter::Bilinear,
        tint: [
            params.tint.r as f32 / 255.0,
            params.tint.g as f32 / 255.0,
            params.tint.b as f32 / 255.0,
            params.tint.a as f32 / 255.0,
        ],
    }
}

/// Pack commands into sprite instances plus draw segments. Consecutive
/// same-texture sprite draws share an instanced call; consecutive triangle
/// runs merge; draw order is preserved across pipeline switches.
pub fn build_segments(commands: &[Cmd]) -> (Vec<Instance>, Vec<Segment>) {
    let mut instances = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();

    for cmd in commands {
        match cmd {
            Cmd::Sprite(cmd) => {
                let index = instances.len() as u32;
                instances.push(Instance {
                    pos: [cmd.pos.x, cmd.pos.y],
                    size: [cmd.size.x, cmd.size.y],
                    rotation: cmd.rotation,
                    bilinear: cmd.bilinear as u32 as f32,
                    uv0: cmd.uv0,
                    uv1: cmd.uv1,
                    tint: cmd.tint,
                });
                match segments.last_mut() {
                    Some(Segment::Sprites {
                        sprite,
                        instances,
                        clip,
                        mode,
                        bilinear,
                    }) if *sprite == cmd.sprite
                        && *clip == cmd.clip
                        && *mode == cmd.mode
                        && *bilinear == cmd.bilinear =>
                    {
                        instances.end = index + 1;
                    }
                    _ => segments.push(Segment::Sprites {
                        sprite: cmd.sprite,
                        instances: index..index + 1,
                        clip: cmd.clip,
                        mode: cmd.mode,
                        bilinear: cmd.bilinear,
                    }),
                }
            }
            &Cmd::Triangles2d {
                first,
                count,
                sprite,
                clip,
            } => match segments.last_mut() {
                Some(Segment::Triangles2d {
                    first: seg_first,
                    count: seg_count,
                    sprite: seg_sprite,
                    clip: seg_clip,
                }) if *seg_first + *seg_count == first
                    && *seg_sprite == sprite
                    && *seg_clip == clip =>
                {
                    *seg_count += count;
                }
                _ => segments.push(Segment::Triangles2d {
                    first,
                    count,
                    sprite,
                    clip,
                }),
            },
            Cmd::Tris {
                first,
                count,
                texture,
                kind,
            } => match segments.last_mut() {
                Some(Segment::Tris {
                    first: seg_first,
                    count: seg_count,
                    texture: seg_tex,
                    kind: seg_kind,
                }) if *seg_first + *seg_count == *first
                    && seg_tex == texture
                    && seg_kind == kind =>
                {
                    *seg_count += count;
                }
                _ => segments.push(Segment::Tris {
                    first: *first,
                    count: *count,
                    texture: *texture,
                    kind: *kind,
                }),
            },
            Cmd::Meshes {
                first,
                count,
                water,
            } => match segments.last_mut() {
                Some(Segment::Meshes {
                    first: seg_first,
                    count: seg_count,
                    water: seg_water,
                }) if *seg_first + *seg_count == *first && seg_water == water => {
                    *seg_count += count
                }
                _ => segments.push(Segment::Meshes {
                    first: *first,
                    count: *count,
                    water: *water,
                }),
            },
            Cmd::Space(linear) => segments.push(Segment::Space(*linear)),
        }
    }
    (instances, segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_core::Color;

    fn cmd(sprite: u32) -> Cmd {
        Cmd::Sprite(make_command(
            sprite,
            Vec2::ZERO,
            (16, 16),
            &SpriteParams::default(),
        ))
    }

    #[test]
    fn consecutive_same_sprite_draws_share_a_run() {
        let (instances, segments) = build_segments(&[cmd(1), cmd(1), cmd(2), cmd(1)]);
        assert_eq!(instances.len(), 4);
        assert_eq!(
            segments,
            vec![
                Segment::Sprites {
                    sprite: 1,
                    instances: 0..2,
                    clip: None,
                    mode: SpriteMode::Blend,
                    bilinear: false,
                },
                Segment::Sprites {
                    sprite: 2,
                    instances: 2..3,
                    clip: None,
                    mode: SpriteMode::Blend,
                    bilinear: false,
                },
                Segment::Sprites {
                    sprite: 1,
                    instances: 3..4,
                    clip: None,
                    mode: SpriteMode::Blend,
                    bilinear: false,
                },
            ]
        );
    }

    /// The runs of one blend space, the space carried from a slice of the
    /// frame to the next; a marker with no draw after it makes no run.
    #[test]
    fn spaces_cut_the_segments_where_the_blend_changes() {
        let at = |s: &[(bool, &[Segment])]| -> Vec<(bool, usize)> {
            s.iter().map(|(l, d)| (*l, d.len())).collect()
        };
        let mut space = false;
        let (_, s) = build_segments(&[cmd(1), cmd(2)]);
        assert_eq!(at(&spaces(&s, &mut space)), [(false, 2)]);
        let on = Cmd::Space(true);
        let off = Cmd::Space(false);
        let (_, s) = build_segments(&[cmd(1), on, cmd(1), cmd(2), off, cmd(2), on]);
        assert_eq!(
            at(&spaces(&s, &mut space)),
            [(false, 1), (true, 2), (false, 1)]
        );
        assert!(space, "the last marker holds for the next slice");
        let (_, s) = build_segments(&[cmd(1), off, on, cmd(2)]);
        assert_eq!(at(&spaces(&s, &mut space)), [(true, 1), (true, 1)]);
        assert!(spaces(&[], &mut space).is_empty());
    }

    fn tex5() -> TexKey {
        TexKey::model(
            5,
            &trino_core::ModelParams::DEFAULT,
            trino_core::TexFilter::Point,
        )
    }

    #[test]
    fn tris_interleave_and_merge_with_order_preserved() {
        let tris = |first, count| Cmd::Tris {
            first,
            count,
            texture: None,
            kind: TriKind::Plain,
        };
        let (instances, segments) = build_segments(&[
            cmd(1),
            tris(0, 3),
            tris(3, 6),
            cmd(1),
            tris(9, 3),
            // Same vertex run continues but with a texture: new segment.
            Cmd::Tris {
                first: 12,
                count: 3,
                texture: Some(tex5()),
                kind: TriKind::Plain,
            },
            // Per-pixel lit: another pipeline, another segment.
            Cmd::Tris {
                first: 15,
                count: 3,
                texture: Some(tex5()),
                kind: TriKind::Lit,
            },
        ]);
        assert_eq!(instances.len(), 2);
        assert_eq!(
            segments,
            vec![
                Segment::Sprites {
                    sprite: 1,
                    instances: 0..1,
                    clip: None,
                    mode: SpriteMode::Blend,
                    bilinear: false,
                },
                Segment::Tris {
                    first: 0,
                    count: 9,
                    texture: None,
                    kind: TriKind::Plain
                },
                Segment::Sprites {
                    sprite: 1,
                    instances: 1..2,
                    clip: None,
                    mode: SpriteMode::Blend,
                    bilinear: false,
                },
                Segment::Tris {
                    first: 9,
                    count: 3,
                    texture: None,
                    kind: TriKind::Plain
                },
                Segment::Tris {
                    first: 12,
                    count: 3,
                    texture: Some(tex5()),
                    kind: TriKind::Plain
                },
                Segment::Tris {
                    first: 15,
                    count: 3,
                    texture: Some(tex5()),
                    kind: TriKind::Lit
                },
            ]
        );
    }

    #[test]
    fn a_scissor_change_splits_sprite_and_triangle_runs() {
        let clipped = |clip| {
            let Cmd::Sprite(c) = cmd(1) else {
                unreachable!()
            };
            Cmd::Sprite(DrawCommand { clip, ..c })
        };
        let tris = |first, sprite, clip| Cmd::Triangles2d {
            first,
            count: 3,
            sprite,
            clip,
        };
        let a = Some([0, 0, 4, 4]);
        let (_, segments) = build_segments(&[
            clipped(None),
            clipped(a),
            clipped(a),
            tris(0, 7, a),
            tris(3, 7, a),
            tris(6, 7, None),
            tris(9, 8, None),
        ]);
        let sprites = |instances, clip| Segment::Sprites {
            sprite: 1,
            instances,
            clip,
            mode: SpriteMode::Blend,
            bilinear: false,
        };
        let run = |first, count, sprite, clip| Segment::Triangles2d {
            first,
            count,
            sprite,
            clip,
        };
        assert_eq!(
            segments,
            vec![
                sprites(0..1, None),
                sprites(1..3, a),
                run(0, 6, 7, a),
                run(6, 3, 7, None),
                run(9, 3, 8, None),
            ]
        );
    }

    #[test]
    fn a_scissor_rounds_to_edges_and_follows_the_render_scale() {
        let clip = |x, y, w, h| clip_of(Rect::new(x, y, w, h));
        assert_eq!(clip(1.0, 2.0, 3.0, 4.0), [1, 2, 4, 6]);
        // Edges round, so neighbours share one.
        assert_eq!(clip(0.4, 0.6, 10.2, 1.0), [0, 1, 11, 2]);
        for empty in [
            clip(3.0, 3.0, 0.0, 5.0),
            clip(3.0, 3.0, -2.0, 5.0),
            clip(f32::NAN, 3.0, 5.0, 5.0),
        ] {
            assert!(empty[2] <= empty[0] || empty[3] <= empty[1], "{empty:?}");
            assert_eq!(scissor_pixels(Some(empty), (64, 64), (64, 64)), None);
        }
        let screen = (640, 480);
        let at = |c, to| scissor_pixels(c, screen, to);
        assert_eq!(at(None, screen), Some((0, 0, 640, 480)));
        assert_eq!(
            at(Some([-10, 470, 30, 999]), screen),
            Some((0, 470, 30, 10))
        );
        assert_eq!(at(Some([700, 0, 800, 10]), screen), None);
        assert_eq!(
            at(Some([100, 100, 300, 200]), (320, 240)),
            Some((50, 50, 100, 50))
        );
        assert_eq!(
            at(Some([10, 10, 20, 20]), (1280, 960)),
            Some((20, 20, 20, 20))
        );
        let huge = clip_of(Rect::new(-1e30, -1e30, f32::INFINITY, f32::INFINITY));
        assert_eq!(at(Some(huge), screen), Some((0, 0, 640, 480)));
    }

    /// GPU draw calls merge into one segment, except water ones: the
    /// per-pixel water's depth copy goes between segments, after the
    /// opaque draws.
    #[test]
    fn gpu_water_calls_get_their_own_segment() {
        let meshes = |first, count, water| Cmd::Meshes {
            first,
            count,
            water,
        };
        let (_, segments) = build_segments(&[
            meshes(0, 2, false),
            meshes(2, 1, false),
            meshes(3, 1, true),
            meshes(4, 1, false),
        ]);
        assert_eq!(
            segments,
            vec![
                Segment::Meshes {
                    first: 0,
                    count: 3,
                    water: false
                },
                Segment::Meshes {
                    first: 3,
                    count: 1,
                    water: true
                },
                Segment::Meshes {
                    first: 4,
                    count: 1,
                    water: false
                },
            ]
        );
    }

    #[test]
    fn a_filter_change_cuts_the_run_and_keeps_the_order() {
        let with = |filter| {
            Cmd::Sprite(make_command(
                1,
                Vec2::ZERO,
                (16, 16),
                &SpriteParams {
                    filter,
                    ..Default::default()
                },
            ))
        };
        let (d, p, b) = (
            with(TexFilter::Default),
            with(TexFilter::Point),
            with(TexFilter::Bilinear),
        );
        let (instances, segments) = build_segments(&[d, p, b, b, d]);
        let seen: Vec<_> = segments
            .iter()
            .map(|s| match s {
                Segment::Sprites {
                    instances,
                    bilinear,
                    ..
                } => (instances.clone(), *bilinear),
                other => panic!("{other:?}"),
            })
            .collect();
        // Point is what Default already reads: they share a run.
        assert_eq!(seen, [(0..2, false), (2..4, true), (4..5, false)]);
        let flags: Vec<f32> = instances.iter().map(|i| i.bilinear).collect();
        assert_eq!(flags, [0.0, 0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn scale_multiplies_native_size() {
        let params = SpriteParams {
            scale: Vec2::new(2.0, 0.5),
            ..Default::default()
        };
        let c = make_command(1, Vec2::ZERO, (16, 32), &params);
        assert_eq!(c.size, Vec2::new(32.0, 16.0));
    }

    #[test]
    fn region_selects_uvs_and_size() {
        let params = SpriteParams {
            region: Some(trino_core::Rect::new(8.0, 4.0, 8.0, 12.0)),
            scale: Vec2::new(2.0, 1.0),
            ..Default::default()
        };
        let c = make_command(1, Vec2::ZERO, (32, 16), &params);
        assert_eq!(c.size, Vec2::new(16.0, 12.0));
        assert_eq!(c.uv0, [0.25, 0.25]);
        assert_eq!(c.uv1, [0.5, 1.0]);
        // Regions past the texture edge clamp instead of sampling garbage.
        let params = SpriteParams {
            region: Some(trino_core::Rect::new(24.0, 0.0, 16.0, 16.0)),
            ..Default::default()
        };
        let c = make_command(1, Vec2::ZERO, (32, 16), &params);
        assert_eq!(c.size, Vec2::new(8.0, 16.0));
        assert_eq!(c.uv1, [1.0, 1.0]);
    }

    #[test]
    fn flips_swap_uvs() {
        let params = SpriteParams {
            flip_x: true,
            flip_y: true,
            ..Default::default()
        };
        let c = make_command(1, Vec2::ZERO, (16, 16), &params);
        assert_eq!(c.uv0, [1.0, 1.0]);
        assert_eq!(c.uv1, [0.0, 0.0]);
    }

    #[test]
    fn tint_is_normalized() {
        let params = SpriteParams {
            tint: Color::rgba(255, 0, 128, 51),
            ..Default::default()
        };
        let c = make_command(1, Vec2::ZERO, (1, 1), &params);
        assert_eq!(c.tint[0], 1.0);
        assert_eq!(c.tint[1], 0.0);
        assert!((c.tint[2] - 128.0 / 255.0).abs() < 1e-6);
        assert!((c.tint[3] - 0.2).abs() < 0.01);
    }

    #[test]
    fn tri_vertex_layout_matches_the_pipelines() {
        // shaders.wgsl TriIn/LitIn locations: pos@0, color@8, depth@24,
        // w@28, uv@32, world@40, normal@52, base@64, gloss@80, set@84,
        // tex@88, weights@92.
        assert_eq!(TRI_VERTEX_STRIDE, 96);
        assert_eq!(core::mem::offset_of!(TriVertex, tex), 88);
        assert_eq!(core::mem::offset_of!(TriVertex, weights), 92);
        assert_eq!(core::mem::offset_of!(TriVertex, world), 40);
        assert_eq!(core::mem::offset_of!(TriVertex, normal), 52);
        assert_eq!(core::mem::offset_of!(TriVertex, base), 64);
        assert_eq!(core::mem::offset_of!(TriVertex, gloss), 80);
        assert_eq!(core::mem::offset_of!(TriVertex, set), 84);
    }

    #[test]
    fn instance_layout_matches_wgsl_expectations() {
        // The WGSL shader reads: pos@0, size@8, rotation@16, bilinear@20,
        // uv0@24, uv1@32, tint@40, stride 56. Guard against accidental reordering.
        assert_eq!(INSTANCE_STRIDE, 56);
        assert_eq!(core::mem::offset_of!(Instance, bilinear), 20);
        assert_eq!(core::mem::offset_of!(Instance, uv0), 24);
        assert_eq!(core::mem::offset_of!(Instance, tint), 40);
    }
}
