//! Surface layers: up to three textures over a draw's texture, weighed by a
//! control texture and blended by height (Bongo-Kart #82, ADR 0047).
//!
//! One texture tiled over a big floor reads as one material repeated every
//! few meters: the road, the grass and the rock of a level all look like
//! wallpaper. Terrain renderers since the 2000s paint a surface from several
//! materials instead — asphalt with patches and cracks, grass with dirt and
//! stones — and blend them by a control map, with each material's height
//! deciding where it shows first (a crack fills before the asphalt around
//! it, sand settles between the stones). [`SurfaceLayers`] is that, sized
//! for this engine:
//!
//! - **The base** is the draw's own texture ([`crate::ModelParams::texture`]),
//!   as always. Its height is its luma.
//! - **A control texture** ([`SurfaceLayers::mask`]) tiles at its own, larger
//!   scale: its R, G and B weigh layers 1, 2 and 3; its A says where the base
//!   is drawn a second time, rotated and scaled ([`SurfaceLayers::untile`]),
//!   which hides the base's repetition.
//! - **The mesh's vertex colors** can weigh the layers too
//!   ([`SurfaceLayers::vertex_weighted`]): each vertex's R, G and B multiply
//!   the control's, so an artist paints where the sand meets the rock in the
//!   modeling tool. [`SurfaceLayers::painted`] needs no control at all.
//! - **Up to three layers** ([`SurfaceLayer`]), each a texture with its own
//!   UV scale and rotation and a [`LayerBlend`]: by height (the layer's alpha
//!   is its height), overlay (128 = unchanged) or multiply.
//! - **Relief** ([`SurfaceLayers::relief_mm`]): on the per-pixel tier the
//!   blended height tilts the normal, so the sun at a grazing angle picks out
//!   cracks and stones.
//!
//! The layers change the texel before the vertex color, the detail layer and
//! the light multiply it: a draw lit, fogged, tinted and shadowed as before,
//! with a richer texture.
//!
//! **Tiers** ([`crate::Caps::surface_layers`]): the PC's native profile and
//! the Web blend them on both T&L paths (the same shader function, so the
//! GPU path's oracle holds); the N64, the 3DS and the PC's console profiles
//! draw the base alone. A game keeps its look by authoring the base as the
//! dominant material, exactly what those targets show.
//!
//! **A draw names its layers by a [`LayersId`]** that the renderer hands
//! out ([`crate::Renderer::surface_layers`], interned by value): the set is
//! 48 bytes, and every draw carries `ModelParams` (an entity store holds one
//! per entity, the consoles' batches a texture binding per triangle), so a
//! draw pays two bytes that fit `ModelParams`'s padding, and nothing on the
//! targets that don't blend layers (they hand out [`LayersId::NONE`]). The
//! builders are `const`: a game keeps its sets in `static`s.
//!
//! ```
//! use trino_core::{LayerBlend, ModelParams, Renderer, SpriteId, SurfaceLayer, SurfaceLayers};
//! static ROAD: SurfaceLayers = SurfaceLayers::new(SpriteId::from_path("sprites/road_ctl"), 16.0)
//!     .with(0, SurfaceLayer::new(SpriteId::from_path("sprites/cracks"), 0.5, LayerBlend::Overlay))
//!     .untiled();
//! fn road(r: &mut dyn Renderer) -> ModelParams {
//!     ModelParams { layers: r.surface_layers(&ROAD), ..ModelParams::DEFAULT }
//! }
//! # let _ = road;
//! ```
//!
//! [`shade`] is the CPU reference of the shader's blend: the renderer's tests
//! hold the GPU to it.

use crate::SpriteId;
use crate::math::{Vec2, Vec3};

/// Most layers over one draw's texture (and the control texture's R, G, B).
pub const MAX_LAYERS: usize = 3;

/// A draw's surface layers ([`crate::ModelParams::layers`]): a set the
/// renderer interned ([`crate::Renderer::surface_layers`]), a stylized liquid
/// it interned ([`crate::Renderer::liquid`], ADR 0073), a toon surface
/// ([`crate::Renderer::toon`]), a surface with maps
/// ([`crate::Renderer::surface`], ADR 0121), or [`LayersId::NONE`]. Valid for the renderer that handed it out, as long
/// as it lives (a renderer never forgets a set): asking every frame is
/// cheap, and keeping it is fine.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct LayersId(pub u16);

impl LayersId {
    /// No layers: the draw shows its texture alone.
    pub const NONE: LayersId = LayersId(0);

    /// The id of a surface its scene's table was not there to name: what
    /// [`crate::scene::draw_nodes`] and [`crate::Entity::from_node`] give a
    /// node whose material has maps. It draws as [`NONE`](Self::NONE), and a
    /// renderer that could have drawn the maps says so once.
    pub const UNNAMED: LayersId = LayersId(0xFFFF);

    /// The bit that tells a toon surface's id from a set of layers'.
    const TOON: u16 = 0x4000;

    /// The bit that tells a liquid's id from a set of layers'.
    const LIQUID: u16 = 0x8000;

    /// The two bits that tell a surface with maps' id from the others'.
    const SURFACE: u16 = 0xC000;

    /// Tag mask (top two bits).
    const TAG: u16 = 0xC000;

    /// How many sets of layers, liquids, toon surfaces or surfaces with maps a
    /// renderer can name.
    pub const MAX: usize = 0x3FFF;

    /// The id of the liquid in place `i` of a renderer's table
    /// ([`NONE`](Self::NONE) from [`MAX`](Self::MAX) on).
    pub const fn of_liquid(i: usize) -> LayersId {
        if i >= Self::MAX {
            return Self::NONE;
        }
        LayersId(Self::LIQUID | i as u16)
    }

    /// The place [`of_liquid`](Self::of_liquid) took; `None` for layers or toon.
    pub const fn liquid(self) -> Option<usize> {
        if self.0 & Self::TAG != Self::LIQUID {
            None
        } else {
            Some((self.0 & !Self::TAG) as usize)
        }
    }

    /// The id of the toon surface in place `i` of a renderer's table
    /// ([`NONE`](Self::NONE) from [`MAX`](Self::MAX) on).
    pub const fn of_toon(i: usize) -> LayersId {
        if i >= Self::MAX {
            return Self::NONE;
        }
        LayersId(Self::TOON | i as u16)
    }

    /// The place [`of_toon`](Self::of_toon) took; `None` for layers or liquids.
    pub const fn toon(self) -> Option<usize> {
        if self.0 & Self::TAG != Self::TOON {
            None
        } else {
            Some((self.0 & !Self::TAG) as usize)
        }
    }

    /// The id of the surface with maps ([`crate::Surface`]) in place `i` of a
    /// renderer's table ([`NONE`](Self::NONE) from [`MAX`](Self::MAX) on).
    pub const fn of_surface(i: usize) -> LayersId {
        if i >= Self::MAX {
            return Self::NONE;
        }
        LayersId(Self::SURFACE | i as u16)
    }

    /// The place [`of_surface`](Self::of_surface) took; `None` for the others.
    pub const fn surface(self) -> Option<usize> {
        if self.0 & Self::TAG != Self::SURFACE {
            None
        } else {
            Some((self.0 & !Self::TAG) as usize)
        }
    }

    /// The 0-based place of a surface-layers set; `None` for [`NONE`](Self::NONE),
    /// liquids, toon surfaces and surfaces with maps.
    pub const fn layer(self) -> Option<usize> {
        if self.0 == 0 || self.0 & Self::TAG != 0 {
            None
        } else {
            Some(self.0 as usize - 1)
        }
    }

    /// This is [`LayersId::NONE`].
    pub const fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// How a layer meets what is under it ([`SurfaceLayer::blend`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum LayerBlend {
    /// Covers what is under it where the control's weight and the heights
    /// say: at weight 0 never, at weight 1 always, in between first where
    /// the layer stands higher (its alpha) than the surface under it.
    /// `sharpness` 0 blends over the whole height range, 255 cuts a crisp
    /// edge. The layer's height replaces the surface's where it covers.
    Height { sharpness: u8 },
    /// Brightens or darkens by the layer's color doubled (128 = unchanged),
    /// in proportion to the weight: dirt, wear, stains. Adds the layer's
    /// height (centered on 0.5) to the surface's, so it shows in the relief.
    #[default]
    Overlay,
    /// Multiplies by the layer's color in proportion to the weight.
    Multiply,
}

impl LayerBlend {
    /// The shader's mode number (`LayerParams.a[i].w`): 1 height, 2 overlay,
    /// 3 multiply (0 = an empty slot).
    pub const fn code(self) -> u32 {
        match self {
            LayerBlend::Height { .. } => 1,
            LayerBlend::Overlay => 2,
            LayerBlend::Multiply => 3,
        }
    }

    /// The height blend's sharpness, 0..=1 (0 for the other modes).
    pub fn sharpness(self) -> f32 {
        match self {
            LayerBlend::Height { sharpness } => sharpness as f32 / 255.0,
            _ => 0.0,
        }
    }
}

/// One texture over the base ([`SurfaceLayers::layers`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SurfaceLayer {
    pub sprite: SpriteId,
    /// The layer's repeats per base repeat, in 1/256 (256 = the base's own
    /// scale). Non-power-of-two ratios keep the layer's seams off the
    /// base's. Use [`SurfaceLayer::new`] and [`SurfaceLayer::scale`].
    pub scale_256: u16,
    /// The layer's UVs turned around the origin, in 1/256 of a turn: the
    /// layer's grain doesn't line up with the base's.
    pub turn_256: u8,
    pub blend: LayerBlend,
    /// Where the picture lies; not the UVs only on the surface path
    /// ([`SurfaceLayers::is_extended`]).
    pub projection: Projection,
}

impl SurfaceLayer {
    /// `sprite` repeating `scale` times per base repeat (clamped to
    /// 1/256..=255), not turned, blended by `blend`.
    pub const fn new(sprite: SpriteId, scale: f32, blend: LayerBlend) -> SurfaceLayer {
        SurfaceLayer {
            sprite,
            scale_256: quantize_scale(scale),
            turn_256: 0,
            blend,
            projection: Projection::Uv,
        }
    }

    /// This layer seen from above, one repeat every `tile_m` metres.
    pub const fn world(self, tile_m: f32) -> SurfaceLayer {
        self.projected(Projection::World, tile_m)
    }

    /// This layer seen from three sides, one repeat every `tile_m` metres.
    pub const fn triplanar(self, tile_m: f32) -> SurfaceLayer {
        self.projected(Projection::Triplanar, tile_m)
    }

    const fn projected(self, projection: Projection, tile_m: f32) -> SurfaceLayer {
        SurfaceLayer {
            scale_256: quantize_scale(1.0 / if tile_m > 0.0 { tile_m } else { 1.0 }),
            projection,
            ..self
        }
    }

    /// Where this slot is read at a point: three places in its picture, each
    /// with the weight of its sample. A slot on the UVs or seen from above
    /// has one; a triplanar one weighs the three planes by the fourth power
    /// of the normal.
    pub fn samples(&self, uv: Vec2, world: Vec3, normal: Vec3) -> [(Vec2, f32); 3] {
        let none = (Vec2::new(0.0, 0.0), 0.0);
        match self.projection {
            Projection::Uv => [(self.uv(uv), 1.0), none, none],
            Projection::World => [(self.uv(Vec2::new(world.x, world.z)), 1.0), none, none],
            Projection::Triplanar => {
                let pow4 = |v: f32| v * v * v * v;
                let w = [pow4(normal.x), pow4(normal.y), pow4(normal.z)];
                let sum = w[0] + w[1] + w[2];
                // No direction (an unlit mesh): the view from above.
                let w = if sum > 1e-12 {
                    w.map(|v| v / sum)
                } else {
                    [0.0, 1.0, 0.0]
                };
                // The pictures of the walls stand upright: v grows downward.
                [
                    (self.uv(Vec2::new(world.z, -world.y)), w[0]),
                    (self.uv(Vec2::new(world.x, world.z)), w[1]),
                    (self.uv(Vec2::new(world.x, -world.y)), w[2]),
                ]
            }
        }
    }

    /// This layer turned by `turns` of a full turn (wraps).
    pub const fn turned(self, turns: f32) -> SurfaceLayer {
        let t = if turns.is_finite() {
            turns - floor(turns)
        } else {
            0.0
        };
        SurfaceLayer {
            turn_256: (t * 256.0 + 0.5) as u32 as u8,
            ..self
        }
    }

    /// Repeats per base repeat.
    pub fn scale(&self) -> f32 {
        self.scale_256.max(1) as f32 / 256.0
    }

    /// The rotation's cosine and sine.
    pub fn rotation(&self) -> (f32, f32) {
        turn_cos_sin(self.turn_256)
    }

    /// The layer's UV at the base's `uv`: scaled, then turned.
    pub fn uv(&self, uv: Vec2) -> Vec2 {
        let s = self.scale();
        let (c, n) = self.rotation();
        let (x, y) = (uv.x * s, uv.y * s);
        Vec2::new(c * x - n * y, n * x + c * y)
    }
}

/// The most slots a set holds: the [`MAX_LAYERS`] every layered draw has and
/// a fourth ([`SurfaceLayers::fourth`]) that only the surface path draws.
pub const MAX_SLOTS: usize = MAX_LAYERS + 1;

/// Where a slot's picture lies ([`SurfaceLayer::projection`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Projection {
    /// On the mesh's UVs, [`SurfaceLayer::scale`] repeats per base repeat.
    #[default]
    Uv,
    /// Seen from above: the world's x and z, whatever the mesh's UVs. The
    /// slot's scale is repeats per metre.
    World,
    /// Three such views, one per axis, weighed by the normal: for cliffs and
    /// walls. The slot's scale is repeats per metre.
    Triplanar,
}

impl Projection {
    /// The byte the shader and a packed set read.
    pub const fn code(self) -> u8 {
        match self {
            Projection::Uv => 0,
            Projection::World => 1,
            Projection::Triplanar => 2,
        }
    }

    /// The projection of a byte (an unknown one reads the UVs).
    pub const fn from_code(code: u8) -> Projection {
        match code {
            1 => Projection::World,
            2 => Projection::Triplanar,
            _ => Projection::Uv,
        }
    }
}

/// A draw's layers ([`crate::ModelParams::layers`]). Every field is an
/// integer, so the whole set hashes as the renderers' texture key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SurfaceLayers {
    /// The control texture: R, G and B weigh layers 1, 2 and 3; A says where
    /// the base's second sample shows ([`untile`](Self::untile)). A soft,
    /// low-frequency texture (blotches, streaks), sampled bilinearly.
    pub mask: SpriteId,
    /// The control's repeats per base repeat, in 1/256 (16 = the control
    /// spans 16 base repeats: one blotch pattern every 16 tiles).
    pub mask_scale_256: u16,
    pub layers: [Option<SurfaceLayer>; MAX_LAYERS],
    /// A fourth layer over the three (#188). It is weighed by the control's
    /// alpha (1 where `untile` takes that channel, or without a control),
    /// times the vertex alpha with
    /// [`vertex_weights`](Self::vertex_weights); that alpha is then no
    /// opacity and the surface is solid.
    pub fourth: Option<SurfaceLayer>,
    /// The surface darkens and shines below the waterline of the frame
    /// ([`crate::Renderer::set_waterline`]).
    pub wets: bool,
    /// The span of the blended height in the world, millimeters: how deep
    /// a crack between height 0 and 1 is. The per-pixel tier tilts the
    /// normal by it ([`crate::LightTier::PerPixel`], and a draw with relief
    /// takes that tier); 0 = flat (and per-vertex shading as before).
    pub relief_mm: u8,
    /// Draw the base a second time where the control's alpha is high:
    /// turned by 0.37 of a turn and scaled by 0.62, so neighbouring tiles of
    /// a floor stop matching. Needs a control ([`has_mask`](Self::has_mask)).
    pub untile: bool,
    /// The mesh's vertex colors are weights: a vertex's R, G and B multiply
    /// the control's R, G and B (white = the control alone, black = the
    /// base alone), interpolated over the triangle. They stop being a
    /// color: the draw shows as if its vertices were white, and a palette
    /// recolors nothing. The vertex alpha stays the surface's opacity.
    /// Where layers aren't drawn ([`crate::Caps::surface_layers`]) the
    /// vertex colors tint the base as ever: give those targets a mesh with
    /// its own colors (a platform variant).
    pub vertex_weights: bool,
}

/// The untiled base sample's scale and turn ([`SurfaceLayers::untile`]).
pub const UNTILE_SCALE: f32 = 0.618;
pub const UNTILE_TURN: f32 = 0.37;

impl SurfaceLayers {
    /// A control texture `mask` spanning `mask_repeats` base repeats, no
    /// layers yet, no relief, no untiling. `SpriteId(0)` is
    /// [`NO_MASK`](Self::NO_MASK): every layer at full weight, not the base
    /// alone.
    pub const fn new(mask: SpriteId, mask_repeats: f32) -> SurfaceLayers {
        SurfaceLayers {
            mask,
            // The control's scale is the inverse of its span.
            mask_scale_256: quantize_scale(
                1.0 / if mask_repeats > 0.0 {
                    mask_repeats
                } else {
                    1.0
                },
            ),
            layers: [None; MAX_LAYERS],
            fourth: None,
            wets: false,
            relief_mm: 0,
            untile: false,
            vertex_weights: false,
        }
    }

    /// Weighed by the mesh's vertex colors alone, with no control texture:
    /// no layers yet, no relief. (No control, no untiling.)
    pub const fn painted() -> SurfaceLayers {
        SurfaceLayers::new(SurfaceLayers::NO_MASK, 1.0).vertex_weighted()
    }

    /// With the mesh's vertex colors weighing the layers
    /// ([`vertex_weights`](Self::vertex_weights)), times the control.
    pub const fn vertex_weighted(self) -> SurfaceLayers {
        SurfaceLayers {
            vertex_weights: true,
            ..self
        }
    }

    /// [`mask`](Self::mask) of a set without a control texture: every
    /// weight reads 1.
    pub const NO_MASK: SpriteId = SpriteId(0);

    /// The set has a control texture.
    pub const fn has_mask(&self) -> bool {
        self.mask.0 != SurfaceLayers::NO_MASK.0
    }

    /// These layers with `layer` in slot `i` (0..4: the control's R, G, B
    /// and A).
    pub const fn with(mut self, i: usize, layer: SurfaceLayer) -> SurfaceLayers {
        if i < MAX_LAYERS {
            self.layers[i] = Some(layer);
        } else if i < MAX_SLOTS {
            self.fourth = Some(layer);
        }
        self
    }

    /// Darkened below the waterline ([`wets`](Self::wets)).
    pub const fn wetting(self) -> SurfaceLayers {
        SurfaceLayers { wets: true, ..self }
    }

    /// The set asks for what only the surface path draws: a fourth slot, a
    /// projected one or the waterline.
    pub const fn is_extended(&self) -> bool {
        let mut i = 0;
        while i < MAX_LAYERS {
            if let Some(l) = self.layers[i]
                && l.projection.code() != 0
            {
                return true;
            }
            i += 1;
        }
        self.fourth.is_some() || self.wets
    }

    /// With relief `mm` millimeters deep.
    pub const fn with_relief(self, mm: u8) -> SurfaceLayers {
        SurfaceLayers {
            relief_mm: mm,
            ..self
        }
    }

    /// With the base's second sample on.
    pub const fn untiled(self) -> SurfaceLayers {
        SurfaceLayers {
            untile: true,
            ..self
        }
    }

    /// The control's repeats per base repeat.
    pub fn mask_scale(&self) -> f32 {
        self.mask_scale_256.max(1) as f32 / 256.0
    }

    /// The relief's height span in world units (meters at 1 unit = 1 m).
    pub fn relief(&self) -> f32 {
        self.relief_mm as f32 / 1000.0
    }

    /// The untiled base's UV at the base's `uv`.
    pub fn untile_uv(uv: Vec2) -> Vec2 {
        let (c, n) = turn_cos_sin((UNTILE_TURN * 256.0 + 0.5) as u32 as u8);
        let (x, y) = (uv.x * UNTILE_SCALE, uv.y * UNTILE_SCALE);
        Vec2::new(c * x - n * y + 0.5, n * x + c * y + 0.25)
    }

    /// Every sprite these layers sample (control first).
    pub fn sprites(&self) -> impl Iterator<Item = SpriteId> + '_ {
        let mask = self.has_mask().then_some(self.mask);
        let slots = self.layers.iter().chain(core::iter::once(&self.fourth));
        mask.into_iter().chain(slots.flatten().map(|l| l.sprite))
    }

    /// How many slots hold a layer.
    pub fn count(&self) -> usize {
        self.layers.iter().flatten().count() + usize::from(self.fourth.is_some())
    }
}

/// A color as 0..=1 floats and its height (the alpha channel of a layer,
/// the luma of the base).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Texel {
    pub rgb: [f32; 3],
    pub a: f32,
}

impl Texel {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Texel {
        Texel { rgb: [r, g, b], a }
    }

    /// From 8-bit channels.
    pub fn from_bytes(c: [u8; 4]) -> Texel {
        let f = |v: u8| v as f32 / 255.0;
        Texel::new(f(c[0]), f(c[1]), f(c[2]), f(c[3]))
    }
}

/// The shader's luma (Rec. 601 weights): the base's height.
pub fn luma(rgb: [f32; 3]) -> f32 {
    rgb[0] * 0.299 + rgb[1] * 0.587 + rgb[2] * 0.114
}

/// A blended surface: its color and its height, both 0..=1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Blended {
    pub rgb: [f32; 3],
    pub height: f32,
}

/// One layer over `under` with weight `w` (the control's channel) — the
/// shader's `layer_over`. NaN weights count as 0.
pub fn layer_over(under: Blended, layer: Texel, w: f32, blend: LayerBlend) -> Blended {
    let w = if w.is_nan() { 0.0 } else { w.clamp(0.0, 1.0) };
    match blend {
        LayerBlend::Height { .. } => {
            let s = 2.0 * w - 1.0;
            let e = layer.a - under.height;
            let k = (1.0 - blend.sharpness()).max(0.02);
            let f = smoothstep(-k, k, s + e * (1.0 - s.abs()));
            Blended {
                rgb: core::array::from_fn(|i| under.rgb[i] + (layer.rgb[i] - under.rgb[i]) * f),
                height: under.height + (layer.a - under.height) * f,
            }
        }
        LayerBlend::Overlay => Blended {
            rgb: core::array::from_fn(|i| under.rgb[i] * (1.0 + (2.0 * layer.rgb[i] - 1.0) * w)),
            height: under.height + (layer.a - 0.5) * w,
        },
        LayerBlend::Multiply => Blended {
            rgb: core::array::from_fn(|i| under.rgb[i] * (1.0 + (layer.rgb[i] - 1.0) * w)),
            height: under.height,
        },
    }
}

/// The shader's blend of a texel: the base (and its untiled second sample,
/// mixed by the control's alpha), then each layer in slot order by the
/// control's R, G, B. `layer_texels[i]` is slot `i`'s sample (ignored for
/// an empty slot). The CPU reference the renderer's tests compare against;
/// [`shade_weighted`] with white vertices.
pub fn shade(
    layers: &SurfaceLayers,
    base: Texel,
    untiled_base: Texel,
    control: Texel,
    layer_texels: [Texel; MAX_LAYERS],
) -> Blended {
    shade_weighted(
        layers,
        base,
        untiled_base,
        control,
        [1.0; MAX_LAYERS],
        layer_texels,
    )
}

/// [`shade`] at a point whose interpolated vertex color is `vertex` (R, G,
/// B, 0..=1): where the set reads it ([`SurfaceLayers::vertex_weights`])
/// slot `i` weighs `control.rgb[i] * vertex[i]`. A set without a control
/// ([`SurfaceLayers::has_mask`]) ignores `control`: the vertices weigh
/// alone and nothing is untiled.
pub fn shade_weighted(
    layers: &SurfaceLayers,
    base: Texel,
    untiled_base: Texel,
    control: Texel,
    vertex: [f32; MAX_LAYERS],
    layer_texels: [Texel; MAX_LAYERS],
) -> Blended {
    let mut weights = if layers.has_mask() {
        control.rgb
    } else {
        [1.0; MAX_LAYERS]
    };
    if layers.vertex_weights {
        weights = core::array::from_fn(|i| weights[i] * vertex[i]);
    }
    let mut rgb = base.rgb;
    if layers.untile && layers.has_mask() {
        let t = smoothstep(0.35, 0.65, control.a);
        rgb = core::array::from_fn(|i| rgb[i] + (untiled_base.rgb[i] - rgb[i]) * t);
    }
    let mut out = Blended {
        rgb,
        height: luma(rgb),
    };
    for (i, slot) in layers.layers.iter().enumerate() {
        if let Some(l) = slot {
            out = layer_over(out, layer_texels[i], weights[i], l.blend);
        }
    }
    out
}

/// [`shade_weighted`] of a set with a fourth slot: `vertex` is the whole
/// vertex color and `layer_texels[3]` the fourth slot's sample.
pub fn shade4(
    layers: &SurfaceLayers,
    base: Texel,
    untiled_base: Texel,
    control: Texel,
    vertex: [f32; MAX_SLOTS],
    layer_texels: [Texel; MAX_SLOTS],
) -> Blended {
    let [r, g, b, a] = vertex;
    let [t0, t1, t2, t3] = layer_texels;
    let out = shade_weighted(layers, base, untiled_base, control, [r, g, b], [t0, t1, t2]);
    let Some(l) = layers.fourth else {
        return out;
    };
    let mut w = if layers.has_mask() && !layers.untile {
        control.a
    } else {
        1.0
    };
    if layers.vertex_weights {
        w *= a;
    }
    layer_over(out, t3, w, l.blend)
}

/// The width of a waterline's soft edge, metres.
pub const WATERLINE_EDGE_M: f32 = 0.05;
/// What is left of a wet surface's color.
pub const WET_COLOR: f32 = 0.55;
/// The least a wet surface shines.
pub const WET_GLOSS: f32 = 0.8;

/// How wet a point at height `y` is with the water at `line`: 0 above the
/// edge, 1 below it.
pub fn wetness(y: f32, line: f32) -> f32 {
    let half = WATERLINE_EDGE_M * 0.5;
    smoothstep(-half, half, line - y)
}

/// A surface's color at wetness `wet`.
pub fn wet_color(rgb: [f32; 3], wet: f32) -> [f32; 3] {
    let k = 1.0 - (1.0 - WET_COLOR) * wet;
    [rgb[0] * k, rgb[1] * k, rgb[2] * k]
}

/// A surface's gloss at wetness `wet`.
pub fn wet_gloss(gloss: f32, wet: f32) -> f32 {
    let shine = if gloss > WET_GLOSS { gloss } else { WET_GLOSS };
    gloss + (shine - gloss) * wet
}

/// GLSL/WGSL `smoothstep` (edges may be in either order, as WGSL allows
/// `e0 > e1`; equal edges step at the edge).
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e0 == e1 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

const fn quantize_scale(scale: f32) -> u16 {
    let s = if scale.is_finite() { scale } else { 1.0 };
    (s * 256.0 + 0.5).clamp(1.0, u16::MAX as f32) as u16
}

/// (`as` rather than `math3d::to_i32`: the builders are `const`, and only
/// the targets that draw layers call them at run time.)
const fn floor(x: f32) -> f32 {
    let i = x as i32 as f32;
    if i > x { i - 1.0 } else { i }
}

/// Cosine and sine of `turn_256` / 256 of a turn (the core's own sine,
/// identical on every target).
fn turn_cos_sin(turn_256: u8) -> (f32, f32) {
    let t = turn_256 as f32 / 256.0;
    (
        crate::water::sin_turns(t + 0.25),
        crate::water::sin_turns(t),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: Texel = Texel::new(0.5, 0.5, 0.5, 1.0);

    fn plain(rgb: [f32; 3]) -> Blended {
        Blended {
            rgb,
            height: luma(rgb),
        }
    }

    #[test]
    fn a_height_layer_covers_at_weight_one_and_never_at_zero() {
        let under = plain([0.2, 0.2, 0.2]);
        let red = Texel::new(1.0, 0.0, 0.0, 0.5);
        let b = LayerBlend::Height { sharpness: 128 };
        let none = layer_over(under, red, 0.0, b);
        let all = layer_over(under, red, 1.0, b);
        assert_eq!(none.rgb, under.rgb);
        assert_eq!(all.rgb, red.rgb);
        assert_eq!(all.height, 0.5);
    }

    #[test]
    fn the_fourth_slot_lies_over_the_three() {
        let sand = SurfaceLayer::new(SpriteId(4), 1.0, LayerBlend::Multiply);
        let set = SurfaceLayers::painted().with(3, sand);
        assert_eq!((set.count(), set.is_extended()), (1, true));
        let black = Texel::new(0.0, 0.0, 0.0, 1.0);
        let texels = [GREY, GREY, GREY, black];
        let at = |a| shade4(&set, GREY, GREY, GREY, [0.0, 0.0, 0.0, a], texels).rgb;
        assert_eq!(at(0.0), GREY.rgb);
        assert_eq!(at(1.0), [0.0; 3]);
        // Three slots keep the three-slot reference.
        let three = SurfaceLayers::painted().with(0, sand);
        assert_eq!(
            shade4(&three, GREY, GREY, GREY, [1.0; 4], texels),
            shade_weighted(&three, GREY, GREY, GREY, [1.0; 3], [GREY, GREY, GREY]),
        );
    }

    #[test]
    fn a_projected_slot_lies_in_the_world() {
        let l = SurfaceLayer::new(SpriteId(1), 1.0, LayerBlend::Overlay);
        let (uv, at) = (Vec2::new(0.25, 0.5), Vec3::new(2.0, 3.0, 5.0));
        let up = Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(l.samples(uv, at, up)[0].0, uv);
        let world = l.world(4.0).samples(uv, at, up);
        assert_eq!((world[0].0, world[0].1), (Vec2::new(0.5, 1.25), 1.0));
        let floor = l.triplanar(1.0).samples(uv, at, up);
        assert_eq!([floor[0].1, floor[1].1, floor[2].1], [0.0, 1.0, 0.0]);
        let wall = l.triplanar(1.0).samples(uv, at, Vec3::new(0.0, 0.0, -1.0));
        assert_eq!((wall[2].0, wall[2].1), (Vec2::new(2.0, -3.0), 1.0));
        let none = l.triplanar(1.0).samples(uv, at, Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(none[1].1, 1.0);
    }

    #[test]
    fn below_the_waterline_is_darker_and_shines() {
        assert_eq!(wetness(1.0, 0.0), 0.0);
        assert_eq!(wetness(-1.0, 0.0), 1.0);
        assert!((wetness(0.0, 0.0) - 0.5).abs() < 1e-6);
        assert_eq!(wet_color([1.0; 3], 0.0), [1.0; 3]);
        assert_eq!(wet_color([1.0; 3], 1.0), [WET_COLOR; 3]);
        assert_eq!(wet_gloss(0.25, 1.0), WET_GLOSS);
        assert_eq!(wet_gloss(0.9, 1.0), 0.9);
        assert_eq!(wet_gloss(0.25, 0.0), 0.25);
    }

    #[test]
    fn at_half_weight_the_higher_surface_shows() {
        let under = plain([0.5, 0.5, 0.5]);
        let b = LayerBlend::Height { sharpness: 200 };
        let high = layer_over(under, Texel::new(1.0, 0.0, 0.0, 0.95), 0.5, b);
        let low = layer_over(under, Texel::new(1.0, 0.0, 0.0, 0.05), 0.5, b);
        assert!(high.rgb[0] > 0.95, "{high:?}");
        assert!(low.rgb[0] < 0.55, "{low:?}");
    }

    #[test]
    fn overlay_at_middle_grey_and_multiply_at_white_change_nothing() {
        let under = plain([0.3, 0.6, 0.9]);
        for w in [0.0, 0.4, 1.0] {
            let o = layer_over(under, GREY, w, LayerBlend::Overlay);
            for i in 0..3 {
                assert!((o.rgb[i] - under.rgb[i]).abs() < 1e-6);
            }
            let m = layer_over(
                under,
                Texel::new(1.0, 1.0, 1.0, 1.0),
                w,
                LayerBlend::Multiply,
            );
            assert_eq!(m.rgb, under.rgb);
        }
    }

    #[test]
    fn nan_weights_and_scales_fall_back_safely() {
        let under = plain([0.3, 0.3, 0.3]);
        let o = layer_over(
            under,
            Texel::new(0.0, 0.0, 0.0, 0.0),
            f32::NAN,
            LayerBlend::Multiply,
        );
        assert_eq!(o.rgb, under.rgb);
        let l = SurfaceLayer::new(SpriteId(1), f32::NAN, LayerBlend::Overlay).turned(f32::NAN);
        assert_eq!(l.scale(), 1.0);
        assert_eq!(l.turn_256, 0);
        let s = SurfaceLayers::new(SpriteId(2), f32::NAN);
        assert!(s.mask_scale().is_finite());
    }

    #[test]
    fn scales_and_turns_quantize_and_round_trip() {
        let l = SurfaceLayer::new(SpriteId(1), 2.5, LayerBlend::Overlay).turned(0.25);
        assert_eq!(l.scale(), 2.5);
        let (c, s) = l.rotation();
        assert!(c.abs() < 1e-3 && (s - 1.0).abs() < 1e-3, "{c} {s}");
        let p = l.uv(Vec2::new(1.0, 0.0));
        assert!((p.x).abs() < 1e-2 && (p.y - 2.5).abs() < 1e-2, "{p:?}");
        let m = SurfaceLayers::new(SpriteId(2), 16.0);
        assert_eq!(m.mask_scale(), 1.0 / 16.0);
    }

    #[test]
    fn shade_blends_the_slots_in_order_and_untiles_by_the_alpha() {
        let layers = SurfaceLayers::new(SpriteId(9), 8.0)
            .with(0, SurfaceLayer::new(SpriteId(1), 1.0, LayerBlend::Multiply))
            .with(
                2,
                SurfaceLayer::new(SpriteId(3), 1.0, LayerBlend::Height { sharpness: 255 }),
            )
            .untiled();
        let base = Texel::new(1.0, 1.0, 1.0, 1.0);
        let second = Texel::new(0.0, 0.0, 0.0, 1.0);
        let half = Texel::new(0.5, 0.5, 0.5, 1.0);
        // Control: layer 1 at weight 1, layer 3 at 0, alpha 0 (no untile).
        let c = Texel::new(1.0, 0.0, 0.0, 0.0);
        let out = shade(
            &layers,
            base,
            second,
            c,
            [half, GREY, Texel::new(1.0, 0.0, 0.0, 1.0)],
        );
        assert_eq!(out.rgb, [0.5, 0.5, 0.5]);
        // Alpha 1: the second sample replaces the base.
        let c = Texel::new(0.0, 0.0, 0.0, 1.0);
        let out = shade(&layers, base, second, c, [half, GREY, GREY]);
        assert_eq!(out.rgb, [0.0, 0.0, 0.0]);
        // Layer 3 at weight 1 covers everything.
        let c = Texel::new(0.0, 0.0, 1.0, 0.0);
        let red = Texel::new(1.0, 0.0, 0.0, 0.7);
        let out = shade(&layers, base, second, c, [half, GREY, red]);
        assert_eq!(out.rgb, red.rgb);
        assert_eq!(out.height, 0.7);
        assert_eq!(layers.count(), 2);
        assert_eq!(layers.sprites().count(), 3);
    }

    #[test]
    fn vertex_colors_multiply_the_controls_weights() {
        let t = |v: f32| Texel::new(v, v, v, 0.5);
        let multiply = |i| SurfaceLayer::new(SpriteId(i), 1.0, LayerBlend::Multiply);
        let masked = SurfaceLayers::new(SpriteId(9), 8.0)
            .with(0, multiply(1))
            .with(1, multiply(2));
        let (base, control) = (t(1.0), Texel::new(0.5, 1.0, 0.0, 1.0));
        let texels = [t(0.0), t(0.5), GREY];
        let at = |l: &SurfaceLayers, v| shade_weighted(l, base, t(0.0), control, v, texels);
        // Off: the vertices weigh nothing, whatever their color.
        assert_eq!(
            at(&masked, [0.0; 3]),
            shade(&masked, base, t(0.0), control, texels)
        );
        // On: white leaves the control alone, black the base alone.
        let on = masked.vertex_weighted();
        assert_eq!(at(&on, [1.0; 3]), at(&masked, [1.0; 3]));
        assert_eq!(at(&on, [0.0; 3]).rgb, base.rgb);
        // Channel by channel: half of the control's half, then its whole.
        assert_eq!(at(&on, [0.5, 0.0, 1.0]).rgb, [0.75; 3]);
        assert_eq!(at(&on, [0.5, 1.0, 1.0]).rgb, [0.375; 3]);
    }

    #[test]
    fn a_painted_set_needs_no_control() {
        let set = SurfaceLayers::painted()
            .with(1, SurfaceLayer::new(SpriteId(4), 1.0, LayerBlend::Multiply))
            .untiled();
        assert!(set.vertex_weights && !set.has_mask());
        assert!(set.sprites().eq([SpriteId(4)]), "no control to sample");
        let white = Texel::new(1.0, 1.0, 1.0, 1.0);
        let black = Texel::new(0.0, 0.0, 0.0, 0.0);
        // The control given is ignored (black here) and nothing is untiled.
        let at = |v| shade_weighted(&set, white, black, black, v, [black; 3]).rgb;
        assert_eq!(at([0.0, 0.0, 0.0]), [1.0; 3]);
        assert_eq!(at([1.0, 0.25, 1.0]), [0.75; 3]);
        assert_eq!(at([0.0, 1.0, 0.0]), [0.0; 3]);
    }

    /// A draw pays two bytes for its layers (they fit `ModelParams`'s
    /// padding, 144 bytes in all, pinned in `tests/props.rs`; games keep a
    /// `ModelParams` per entity), and the core's texture binding nothing
    /// (the consoles keep one per batch triangle): ADR 0047, "the data". The
    /// builders are `const`: a set fits a `static`.
    #[test]
    fn the_layers_cost_a_draw_two_bytes() {
        use core::mem::size_of;
        static SET: SurfaceLayers = SurfaceLayers::new(SpriteId(3), 16.0)
            .with(
                1,
                SurfaceLayer::new(SpriteId(4), 0.5, LayerBlend::Overlay).turned(0.25),
            )
            .untiled()
            .with_relief(30);
        assert_eq!(size_of::<LayersId>(), 2);
        assert!(LayersId::NONE.is_none() && LayersId::default().is_none());
        // The core's texture binding (the consoles keep one per batch
        // triangle) knows nothing of layers: the PC's key adds the slot
        // (`render-wgpu`'s `batch::TexKey`).
        #[allow(dead_code)]
        struct Before {
            id: u32,
            clamp: bool,
            filter: crate::TexFilter,
            detail: Option<crate::DetailTexture>,
            water: Option<[u16; 2]>,
        }
        assert_eq!(size_of::<crate::render3d::TexBind>(), size_of::<Before>());
        assert_eq!(SET.layers[1].map(|l| l.turn_256), Some(64));
        assert_eq!(SET.mask_scale_256, 16);
        assert!(SET.untile && SET.relief_mm == 30);
    }

    #[test]
    fn layers_hash_as_a_texture_key() {
        use core::hash::{Hash, Hasher};
        struct H(u64);
        impl Hasher for H {
            fn finish(&self) -> u64 {
                self.0
            }
            fn write(&mut self, b: &[u8]) {
                for x in b {
                    self.0 = self.0.wrapping_mul(31).wrapping_add(*x as u64);
                }
            }
        }
        let a = SurfaceLayers::new(SpriteId(1), 4.0)
            .with(0, SurfaceLayer::new(SpriteId(2), 3.0, LayerBlend::Overlay));
        let mut b = a;
        assert_eq!(a, b);
        let (mut ha, mut hb) = (H(0), H(0));
        a.hash(&mut ha);
        b.hash(&mut hb);
        assert_eq!(ha.finish(), hb.finish());
        b.relief_mm = 3;
        assert_ne!(a, b);
    }
}
