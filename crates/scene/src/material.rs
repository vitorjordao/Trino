//! Material files: `assets/materials/<name>.material.ron`, referenced as
//! `materials/<name>`. A material is a named, reusable **surface** —
//! everything in it maps onto `trino_core::ModelParams`, which the engine's
//! software T&L evaluates identically on PC, N64 and 3DS. Nothing here can
//! exceed what the N64 can draw: there is no shader to write.
//!
//! ```ron
//! (
//!     version: 1,
//!     tint: (180, 120, 80, 255),
//!     shading: Flat,
//!     emissive: (0, 0, 0),
//!     emissive_strength: 1.0,
//!     gloss: 0,
//!     metal: 0,
//!     double_sided: false,
//!     texture: Some("sprites/brick"),
//!     uv_scroll: (0.0, 0.5),
//!     wrap: Repeat,
//!     decal: false,
//! )
//! ```
//!
//! `liquid: Some((..))` makes it a stylized liquid ([`crate::liquid`]);
//! `maps: (..)` and `layers: (..)` shade every pixel of it
//! ([`crate::surface`]).
//!
//! `texture` is a sprite (logical path) sampled by meshes that carry UVs —
//! one texture per draw, power-of-two sized; on the N64 it must fit TMEM
//! (4 KB: 32x32 RGBA16, 64x64 CI4, ...).

use serde::{Deserialize, Serialize};
use trino_core::{Color, LiquidSurface, ModelParams, Shading, Surface, ToonSurface};

pub const MATERIAL_VERSION: u32 = 1;

/// Mirror of `trino_core::Shading` (serde lives here, not in the core).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShadingDef {
    /// Smooth per-vertex lighting.
    #[default]
    Gouraud,
    /// Faceted: one light value per triangle.
    Flat,
    /// Ignores light (full bright).
    Unlit,
}

impl ShadingDef {
    pub const ALL: [ShadingDef; 3] = [ShadingDef::Gouraud, ShadingDef::Flat, ShadingDef::Unlit];

    pub fn core(self) -> Shading {
        match self {
            ShadingDef::Gouraud => Shading::Gouraud,
            ShadingDef::Flat => Shading::Flat,
            ShadingDef::Unlit => Shading::Unlit,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShadingDef::Gouraud => "Gouraud (smooth)",
            ShadingDef::Flat => "Flat (faceted)",
            ShadingDef::Unlit => "Unlit (full bright)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MaterialDef {
    pub version: u32,
    /// Multiplies the mesh's vertex colors (alpha too).
    #[serde(default = "crate::white")]
    pub tint: [u8; 4],
    #[serde(default)]
    pub shading: ShadingDef,
    /// Added after lighting: glow.
    #[serde(default)]
    pub emissive: [u8; 3],
    /// How many times `emissive` shines, 0 to 15.9375 in steps of 1/16: past
    /// 1 it feeds the bloom (PC and Web; the consoles draw the color alone).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub emissive_strength: f32,
    #[serde(default)]
    pub double_sided: bool,
    /// Texture (sprite logical path) for meshes with UVs; overrides the
    /// model's baked default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    /// Shininess 0..=255 for specular highlights (PC's per-pixel lighting
    /// only; consoles ignore it).
    #[serde(default, skip_serializing_if = "crate::is_zero_u8")]
    pub gloss: u8,
    /// How metallic, 0..=255: highlights in the surface's color, less diffuse
    /// (PC and Web; the consoles ignore it). Goes with some `gloss`.
    #[serde(default, skip_serializing_if = "crate::is_zero_u8")]
    pub metal: u8,
    /// Texture sampling (`Default` = the target's own).
    #[serde(default, skip_serializing_if = "FilterDef::is_default")]
    pub filter: FilterDef,
    /// A detail texture multiplied over `texture` (see
    /// `trino_core::DetailTexture` for the N64's TMEM budget).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<DetailDef>,
    /// A water surface: swell, ripples, the two layers flowing (see
    /// `trino_core::water`, ADR 0015). Translucency comes from the mesh's
    /// vertex alpha and `tint`'s alpha.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<WaterDef>,
    /// A stylized liquid: slime, lava, cartoon water, a fall (ADR 0073). The
    /// PC and the Web draw it; the consoles its mean color. `texture`,
    /// `detail` and `uv_scroll` do nothing with it. A whole model's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid: Option<Box<crate::LiquidDef>>,
    /// Stylized bands of light (`ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03,
    /// bias: Vertex)`, issue #400, ADR 0115). PC and Web only; consoles draw
    /// plain vertex shading.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub ramp: Option<crate::RampDef>,
    /// Stylized inverted-hull outline along smooth normals (`outline: (color:
    /// "#2a1c20", px: 1.5, width: Vertex)`, issue #400, ADR 0115). PC and Web
    /// only; consoles can bake `[models.*] outline_hull`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub outline: Option<crate::HullOutlineDef>,
    /// A normal map, a packed occlusion / roughness / metalness map and a
    /// height over `texture` (`maps: (normal: "sprites/wall_n")`, issue #365,
    /// ADR 0121). PC and Web only; the consoles draw `texture` with the
    /// material's own `gloss` and `metal`. A submesh may have its own.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub maps: Option<crate::MapsDef>,
    /// Up to three pictures over `texture`, weighed by a control picture or
    /// by the mesh's vertex colors (ADR 0047). PC and Web only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub layers: Option<crate::LayersDef>,
    /// The surface palette the model's `SURF` picks from
    /// (`palette: (set: "surfaces/old_town")`, issue #367, ADR 0123): PC and
    /// Web draw its surfaces over the material's maps; the consoles have the
    /// mean colors their bake wrote.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub palette: Option<crate::PaletteUse>,
    /// The pictures are read where the view ray meets the height
    /// (`parallax: (depth_mm: 40)` over `maps.height` or `layers`, issue
    /// #366, ADR 0122). PC and Web only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub parallax: Option<crate::ParallaxDef>,
    /// `Add`: light added to the frame (sparks, flames, glows; ADR 0043
    /// §2); `Alpha` (the default) blends by alpha where it isn't opaque.
    #[serde(default, skip_serializing_if = "BlendDef::is_default")]
    pub blend: BlendDef,
    /// How fast the texture moves, in repeats per second along u and v
    /// (belts, waterfalls): within ±31.99, in steps of 1/1024. The game's
    /// clock for it is `Renderer::set_water`'s. A whole model's: ignored
    /// on a submesh, and on water, which has its own flow.
    #[serde(default, skip_serializing_if = "is_still")]
    pub uv_scroll: (f32, f32),
    /// What the texture does past its edges. `Clamp` with a `uv_scroll`
    /// jumps every repeat (`scene check` says so).
    #[serde(default, skip_serializing_if = "WrapDef::is_default")]
    pub wrap: WrapDef,
    /// A mark lying on another surface, in its plane (a skid mark, a
    /// poster): drawn over it, never fighting it for the depth buffer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decal: bool,
    /// Per-draw alpha cutoff for opaque textured draws (hair cards, foliage;
    /// ADR 0085 §6), 0.0..=1.0, written bare (`alpha_cutoff: 0.5`). Texels
    /// below the cutoff are discarded, kept ones write depth and cast cutout
    /// shadows on the PC and the Web; the consoles ignore it. A whole
    /// model's: ignored on a submesh, water and liquids.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub alpha_cutoff: Option<f32>,
    /// The draw's place in its batch, -8 to 7 (`order: 1`; 0 unless set,
    /// [`ModelParams::with_order`]). Lower is drawn first. Among opaque draws
    /// it changes the cost and not the picture: give 1 to what surrounds the
    /// camera and is mostly hidden (a sky, a far ring, the ground), so that
    /// it is shaded only where nothing covers it. Translucent and additive
    /// draws go by it before their distance. The PC's native picture and the
    /// Web; the consoles ignore it ([`trino_core::Caps::draw_order`]). A
    /// whole model's: ignored on a submesh and on water.
    #[serde(
        default,
        skip_serializing_if = "is_unordered",
        deserialize_with = "order_in_range"
    )]
    pub order: i8,
}

fn is_unordered(v: &i8) -> bool {
    *v == 0
}

fn order_in_range<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i8, D::Error> {
    let v = i64::deserialize(d)?;
    let (lo, hi) = MaterialDef::ORDER_RANGE;
    if (i64::from(lo)..=i64::from(hi)).contains(&v) {
        Ok(v as i8)
    } else {
        Err(serde::de::Error::custom(format!(
            "`order` {v} is outside {lo}..={hi}"
        )))
    }
}

fn is_still(v: &(f32, f32)) -> bool {
    *v == (0.0, 0.0)
}

/// What a material's texture does past its edges
/// (`trino_core::DrawFlags::CLAMP`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WrapDef {
    /// Tiles.
    #[default]
    Repeat,
    /// The edge texel goes on: no line of the opposite edge on a picture
    /// that fills its quad.
    Clamp,
}

impl WrapDef {
    pub const ALL: [WrapDef; 2] = [WrapDef::Repeat, WrapDef::Clamp];

    fn is_default(&self) -> bool {
        *self == WrapDef::Repeat
    }

    pub fn label(self) -> &'static str {
        match self {
            WrapDef::Repeat => "Repeat",
            WrapDef::Clamp => "Clamp",
        }
    }
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

/// Mirror of `trino_core::Blend`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlendDef {
    #[default]
    Alpha,
    Add,
}

impl BlendDef {
    pub const ALL: [BlendDef; 2] = [BlendDef::Alpha, BlendDef::Add];

    pub fn core(self) -> trino_core::Blend {
        match self {
            BlendDef::Alpha => trino_core::Blend::Alpha,
            BlendDef::Add => trino_core::Blend::Add,
        }
    }

    fn is_default(&self) -> bool {
        *self == BlendDef::Alpha
    }

    pub fn label(self) -> &'static str {
        match self {
            BlendDef::Alpha => "Alpha",
            BlendDef::Add => "Additive",
        }
    }
}

/// Mirror of `trino_core::Water` (serde lives here, not in the core).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WaterDef {
    /// Texture scroll, repeats per second (u, v).
    #[serde(default = "WaterDef::default_flow")]
    pub flow_speed: (f32, f32),
    /// The detail layer's scroll, its repeats per second.
    #[serde(default = "WaterDef::default_detail_flow")]
    pub detail_flow: (f32, f32),
    /// Swell height, world units.
    #[serde(default = "WaterDef::default_amplitude")]
    pub wave_amplitude: f32,
    /// Swell crests per world unit.
    #[serde(default = "WaterDef::default_frequency")]
    pub wave_frequency: f32,
    /// How far ripples push the surface (0 = ignore them).
    #[serde(default = "WaterDef::default_response")]
    pub ripple_responsiveness: f32,
}

impl WaterDef {
    fn default_flow() -> (f32, f32) {
        let f = trino_core::Water::DEFAULT.flow_speed;
        (f.x, f.y)
    }
    fn default_detail_flow() -> (f32, f32) {
        let f = trino_core::Water::DEFAULT.detail_flow;
        (f.x, f.y)
    }
    fn default_amplitude() -> f32 {
        trino_core::Water::DEFAULT.wave_amplitude
    }
    fn default_frequency() -> f32 {
        trino_core::Water::DEFAULT.wave_frequency
    }
    fn default_response() -> f32 {
        trino_core::Water::DEFAULT.ripple_responsiveness
    }

    /// The editor's slider ranges (and `scene check`'s): (min, max).
    pub const FLOW_RANGE: (f32, f32) = (-2.0, 2.0);
    pub const AMPLITUDE_RANGE: (f32, f32) = (0.0, 0.5);
    pub const FREQUENCY_RANGE: (f32, f32) = (0.05, 4.0);
    pub const RESPONSE_RANGE: (f32, f32) = (0.0, 3.0);

    pub fn core(&self) -> trino_core::Water {
        trino_core::Water {
            flow_speed: trino_core::Vec2::new(self.flow_speed.0, self.flow_speed.1),
            detail_flow: trino_core::Vec2::new(self.detail_flow.0, self.detail_flow.1),
            wave_amplitude: self.wave_amplitude,
            wave_frequency: self.wave_frequency,
            ripple_responsiveness: self.ripple_responsiveness,
        }
    }

    /// What's out of range, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut check = |name: &str, v: f32, (lo, hi): (f32, f32)| {
            if !v.is_finite() || v < lo || v > hi {
                out.push(format!("water {name} {v} is outside {lo}..={hi}"));
            }
        };
        check("flow_speed.u", self.flow_speed.0, Self::FLOW_RANGE);
        check("flow_speed.v", self.flow_speed.1, Self::FLOW_RANGE);
        check("detail_flow.u", self.detail_flow.0, Self::FLOW_RANGE);
        check("detail_flow.v", self.detail_flow.1, Self::FLOW_RANGE);
        check("wave_amplitude", self.wave_amplitude, Self::AMPLITUDE_RANGE);
        check("wave_frequency", self.wave_frequency, Self::FREQUENCY_RANGE);
        check(
            "ripple_responsiveness",
            self.ripple_responsiveness,
            Self::RESPONSE_RANGE,
        );
        out
    }
}

impl Default for WaterDef {
    fn default() -> Self {
        WaterDef {
            flow_speed: Self::default_flow(),
            detail_flow: Self::default_detail_flow(),
            wave_amplitude: Self::default_amplitude(),
            wave_frequency: Self::default_frequency(),
            ripple_responsiveness: Self::default_response(),
        }
    }
}

/// Mirror of `trino_core::TexFilter`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FilterDef {
    #[default]
    Default,
    Point,
    Bilinear,
}

impl FilterDef {
    pub const ALL: [FilterDef; 3] = [FilterDef::Default, FilterDef::Point, FilterDef::Bilinear];

    pub fn core(self) -> trino_core::TexFilter {
        match self {
            FilterDef::Default => trino_core::TexFilter::Default,
            FilterDef::Point => trino_core::TexFilter::Point,
            FilterDef::Bilinear => trino_core::TexFilter::Bilinear,
        }
    }

    fn is_default(&self) -> bool {
        *self == FilterDef::Default
    }

    pub fn label(self) -> &'static str {
        match self {
            FilterDef::Default => "Default",
            FilterDef::Point => "Point",
            FilterDef::Bilinear => "Bilinear",
        }
    }
}

/// A detail texture: a sprite (logical path) tiling `2^scale_log2` times
/// per repeat of the base texture.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DetailDef {
    pub texture: String,
    #[serde(default)]
    pub scale_log2: u8,
}

impl Default for MaterialDef {
    fn default() -> Self {
        MaterialDef {
            version: MATERIAL_VERSION,
            tint: crate::white(),
            shading: ShadingDef::Gouraud,
            emissive: [0; 3],
            emissive_strength: 1.0,
            double_sided: false,
            texture: None,
            gloss: 0,
            metal: 0,
            filter: FilterDef::Default,
            detail: None,
            water: None,
            liquid: None,
            ramp: None,
            outline: None,
            maps: None,
            layers: None,
            palette: None,
            parallax: None,
            blend: BlendDef::Alpha,
            uv_scroll: (0.0, 0.0),
            wrap: WrapDef::Repeat,
            decal: false,
            alpha_cutoff: None,
            order: 0,
        }
    }
}

impl MaterialDef {
    pub fn from_ron(text: &str) -> Result<MaterialDef, String> {
        let m: MaterialDef =
            ron::from_str(text).map_err(|e| format!("material parse error: {e}"))?;
        if m.version > MATERIAL_VERSION {
            return Err(format!(
                "material version {} is newer than this engine understands ({MATERIAL_VERSION}) \
                 — update Trino",
                m.version
            ));
        }
        Ok(m)
    }

    /// The strongest `emissive_strength`.
    pub const STRENGTH_MAX: f32 = trino_core::EmissiveStrength::MAX.get();
    /// What `order` takes: (min, max).
    pub const ORDER_RANGE: (i8, i8) = (
        trino_core::DrawFlags::ORDER_MIN,
        trino_core::DrawFlags::ORDER_MAX,
    );
    /// The fastest `uv_scroll`, repeats per second.
    pub const SCROLL_MAX: f32 = trino_core::UvScroll::MAX;

    /// What's out of range, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = self.water.map_or_else(Vec::new, |w| w.problems());
        if let Some(l) = &self.liquid {
            out.extend(l.problems());
            if self.water.is_some() {
                out.push("water and liquid on one material: it is drawn as the liquid".into());
            }
            if self.ramp.is_some() || self.outline.is_some() {
                out.push(
                    "liquid with ramp or outline on one material: it is drawn as the liquid".into(),
                );
            }
            // (A decal does: a puddle lies on its floor as any decal.)
            if self.texture.is_some()
                || self.detail.is_some()
                || !is_still(&self.uv_scroll)
                || !self.wrap.is_default()
            {
                out.push("texture, detail, uv_scroll and wrap do nothing on a liquid".into());
            }
        }
        if let Some(r) = &self.ramp {
            out.extend(r.problems());
            if self.water.is_some() {
                out.push("ramp does nothing on a water surface".into());
            }
        }
        if let Some(o) = &self.outline {
            out.extend(o.problems());
            if self.water.is_some() {
                out.push("outline does nothing on a water surface".into());
            }
        }
        let maps = self.maps.iter().flat_map(|m| m.problems());
        out.extend(maps.chain(self.layers.iter().flat_map(|l| l.problems())));
        if let Some(p) = &self.parallax {
            out.extend(p.problems());
            let height = self.maps.as_ref().is_some_and(|m| !m.height.is_empty());
            // (A palette's surfaces bring their own height.)
            if !height && self.layers.is_none() && self.palette.is_none() {
                out.push("parallax without maps.height or layers: nothing to march".into());
            }
            // The march reads three slots by the mesh's UVs.
            let slots = self.layers.iter().flat_map(|l| l.slots.iter().enumerate());
            if slots
                .filter(|(_, s)| !s.texture.is_empty())
                .any(|(i, s)| i >= 3 || !s.projection.is_uv())
            {
                out.push(
                    "parallax with a fourth or a projected layer slot: it is drawn without \
                     the parallax (keep three slots by UVs, or drop parallax)"
                        .into(),
                );
            }
        }
        if self.maps.is_some() || self.layers.is_some() || self.parallax.is_some() {
            let other = [
                (self.liquid.is_some(), "a liquid"),
                (self.water.is_some(), "a water surface"),
                (self.toon_surface().is_some(), "a toon material"),
            ];
            for (_, what) in other.iter().filter(|(is, _)| *is) {
                out.push(format!("maps, layers and parallax do nothing on {what}"));
            }
            if self.maps.is_some() && self.shading == ShadingDef::Unlit {
                out.push("maps do nothing under shading Unlit: there is no light to turn".into());
            }
            if self.parallax.is_some() && self.shading == ShadingDef::Unlit {
                out.push("parallax does nothing under shading Unlit".into());
            }
        }
        if let Some(p) = &self.palette {
            out.extend(p.problem());
            let other = [
                (self.liquid.is_some(), "a liquid"),
                (self.water.is_some(), "a water surface"),
                (self.toon_surface().is_some(), "a toon material"),
            ];
            for (_, what) in other.iter().filter(|(is, _)| *is) {
                out.push(format!("palette does nothing on {what}"));
            }
            if self.detail.is_some() || self.alpha_cutoff.is_some() || self.emissive != [0; 3] {
                out.push(
                    "palette with detail, alpha_cutoff or emissive: a palette draw has none".into(),
                );
            }
            if self.maps.is_some() || self.layers.is_some() || self.gloss != 0 {
                out.push(
                    "palette with maps, layers or gloss: the palette's surfaces bring their own"
                        .into(),
                );
            }
        }
        let (lo, hi) = Self::ORDER_RANGE;
        if !(lo..=hi).contains(&self.order) {
            out.push(format!("order {} is outside {lo}..={hi}", self.order));
        }
        if self.order != 0 && self.water.is_some() {
            out.push("order does nothing on a water surface".into());
        }
        let s = self.emissive_strength;
        // (A NaN is in no range.)
        if !(0.0..=Self::STRENGTH_MAX).contains(&s) {
            out.push(format!(
                "emissive_strength {s} is outside 0..={}",
                Self::STRENGTH_MAX
            ));
        }
        for (axis, v) in [("u", self.uv_scroll.0), ("v", self.uv_scroll.1)] {
            if !(-Self::SCROLL_MAX..=Self::SCROLL_MAX).contains(&v) {
                out.push(format!(
                    "uv_scroll {axis} {v} is outside ±{} repeats per second",
                    Self::SCROLL_MAX
                ));
            }
        }
        if self.water.is_some()
            && (!is_still(&self.uv_scroll) || self.decal || !self.wrap.is_default())
        {
            out.push("uv_scroll, wrap and decal do nothing on a water surface".into());
        } else if !is_still(&self.uv_scroll) && self.wrap == WrapDef::Clamp {
            out.push(
                "uv_scroll with wrap Clamp: the picture runs off its edge and jumps back \
                 every repeat (wrap Repeat goes round without a seam)"
                    .into(),
            );
        }
        if let Some(c) = self.alpha_cutoff {
            if !(0.0..=1.0).contains(&c) {
                out.push(format!("alpha_cutoff {c} is outside 0..=1"));
            }
            if self.liquid.is_some() {
                out.push("alpha_cutoff does nothing on a liquid".into());
            } else if self.water.is_some() {
                out.push("alpha_cutoff does nothing on a water surface".into());
            }
        }
        out
    }

    /// Quantized alpha cutoff byte (`0..=255`) for `Renderer::set_alpha_cutoff`
    /// (ADR 0085 §6), `None` when unset or on a water/liquid surface.
    pub fn alpha_cutoff_byte(&self) -> Option<u8> {
        if self.liquid.is_some() || self.water.is_some() {
            return None;
        }
        self.alpha_cutoff
            .map(trino_core::surface::alpha_cutoff_byte)
    }

    pub fn to_ron(&self) -> String {
        crate::to_ron_pretty(self)
    }

    pub fn load(path: &std::path::Path) -> Result<MaterialDef, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        crate::write_text(path, &self.to_ron())
    }

    /// The stylized liquid it is, with an optional per-entity tint on top.
    pub fn liquid_surface(&self, extra_tint: Option<[u8; 4]>) -> Option<LiquidSurface> {
        let p = self.own_params(extra_tint);
        Some(LiquidSurface {
            liquid: self.liquid.as_ref()?.core(),
            tint: p.tint,
            emissive: p.emissive,
        })
    }

    /// The stylized toon surface (`ramp` and/or `outline`, ADR 0115), `None`
    /// when neither is set or when the material is a liquid or water.
    pub fn toon_surface(&self) -> Option<ToonSurface> {
        if self.liquid.is_some() || self.water.is_some() {
            return None;
        }
        let s = ToonSurface {
            ramp: self.ramp.map(crate::RampDef::core),
            outline: self.outline.map(crate::HullOutlineDef::core),
        };
        (!s.is_empty()).then_some(s)
    }

    /// Its maps and layers as one surface (ADR 0121), `None` without any or
    /// on a liquid, water or a toon material. The detail layer stays in
    /// [`params`](Self::params).
    pub fn surface(&self) -> Option<Surface> {
        if self.liquid.is_some() || self.water.is_some() || self.toon_surface().is_some() {
            return None;
        }
        let s = Surface {
            maps: self
                .maps
                .as_ref()
                .map_or(trino_core::SurfaceMaps::NONE, crate::MapsDef::core),
            layers: self.layers.as_ref().map(crate::LayersDef::core),
            palette: self.palette.as_ref().map(crate::PaletteUse::core),
            parallax: self.parallax.as_ref().map(crate::ParallaxDef::core),
            ..Surface::NONE
        };
        (!s.is_none()).then_some(s)
    }

    /// The sprites it reads, each with the name of its field: `texture`,
    /// `detail.texture`, `maps.normal`, `layers.slots[0].texture`...
    pub fn sprites(&self) -> Vec<(String, &str)> {
        let mut out: Vec<(String, &str)> = Vec::new();
        out.extend(
            self.texture
                .iter()
                .map(|t| ("texture".to_string(), t.as_str())),
        );
        let detail = self.detail.iter();
        out.extend(detail.map(|d| ("detail.texture".to_string(), d.texture.as_str())));
        for (name, path) in self.maps.iter().flat_map(|m| m.slots()) {
            if !path.is_empty() {
                out.push((format!("maps.{name}"), path));
            }
        }
        for (name, path) in self.layers.iter().flat_map(|l| l.sprites()) {
            out.push((format!("layers.{name}"), path));
        }
        out
    }

    /// The engine-side surface, with an optional per-entity tint on top. A
    /// liquid's is its plain form ([`LiquidSurface::flat`]):
    /// [`liquid_surface`](Self::liquid_surface) has the rest.
    pub fn params(&self, extra_tint: Option<[u8; 4]>) -> ModelParams {
        let p = self.own_params(extra_tint);
        match self.liquid_surface(extra_tint) {
            Some(l) => l.flat(&p),
            None => p,
        }
    }

    fn own_params(&self, extra_tint: Option<[u8; 4]>) -> ModelParams {
        let mul = |a: u8, b: u8| ((a as u16 * b as u16 + 127) / 255) as u8;
        let t = match extra_tint {
            Some(e) => std::array::from_fn(|i| mul(self.tint[i], e[i])),
            None => self.tint,
        };
        ModelParams {
            tint: Color::rgba(t[0], t[1], t[2], t[3]),
            emissive: Color::rgb(self.emissive[0], self.emissive[1], self.emissive[2]),
            emissive_strength: trino_core::EmissiveStrength::new(self.emissive_strength),
            shading: self.shading.core(),
            double_sided: self.double_sided,
            anim: None,
            texture: self.texture.as_deref().map(trino_core::SpriteId::from_path),
            gloss: self.gloss,
            metal: self.metal,
            filter: self.filter.core(),
            detail: self.detail.as_ref().map(|d| {
                trino_core::DetailTexture::new(
                    trino_core::SpriteId::from_path(&d.texture),
                    d.scale_log2,
                )
            }),
            water: self.water.map(|w| w.core()),
            blend: self.blend.core(),
            flags: trino_core::DrawFlags::NONE
                .when(self.decal, trino_core::DrawFlags::DECAL)
                .when(self.wrap == WrapDef::Clamp, trino_core::DrawFlags::CLAMP)
                .with_order(self.order),
            uv_scroll: trino_core::UvScroll::new(self.uv_scroll.0, self.uv_scroll.1),
            ..ModelParams::DEFAULT
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let m = MaterialDef {
            tint: [10, 20, 30, 255],
            shading: ShadingDef::Flat,
            emissive: [1, 2, 3],
            double_sided: true,
            ..MaterialDef::default()
        };
        assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
        let min = MaterialDef::from_ron("(version: 1)").unwrap();
        assert_eq!(min, MaterialDef::default());
        assert!(
            MaterialDef::from_ron("(version: 9)")
                .unwrap_err()
                .contains("update")
        );
    }

    /// `order` written bare, left out at 0, refused outside -8..=7.
    #[test]
    fn order_round_trips_bare_and_keeps_its_range() {
        for order in [-8, -1, 1, 7] {
            let m = MaterialDef {
                order,
                decal: true,
                ..MaterialDef::default()
            };
            let text = m.to_ron();
            assert!(text.contains(&format!("order: {order}")), "{text}");
            let back = MaterialDef::from_ron(&text).unwrap();
            assert_eq!(back, m);
            assert_eq!(back.params(None).order(), order);
            assert!(back.params(None).flags.decal(), "the marks stay");
        }
        let plain = MaterialDef::from_ron("(version: 1, order: 0)").unwrap();
        assert_eq!(plain, MaterialDef::default());
        assert!(!plain.to_ron().contains("order"), "{}", plain.to_ron());
        assert_eq!(plain.params(None), MaterialDef::default().params(None));
        for bad in ["8", "-9", "200"] {
            let text = format!("(version: 1, order: {bad})");
            let err = MaterialDef::from_ron(&text).unwrap_err();
            assert!(
                err.contains(&format!("`order` {bad} is outside -8..=7")),
                "{err}"
            );
        }
        let wet = MaterialDef::from_ron("(version: 1, order: 1, water: Some(()))").unwrap();
        assert_eq!(wet.problems(), ["order does nothing on a water surface"]);
    }

    #[test]
    fn blend_round_trips_and_defaults_to_alpha() {
        let m = MaterialDef {
            blend: BlendDef::Add,
            ..MaterialDef::default()
        };
        let text = m.to_ron();
        assert!(text.contains("blend: Add"), "{text}");
        let back = MaterialDef::from_ron(&text).unwrap();
        assert_eq!(back.params(None).blend, trino_core::Blend::Add);
        assert!(!MaterialDef::default().to_ron().contains("blend"));
        assert_eq!(
            MaterialDef::default().params(None).blend,
            trino_core::Blend::Alpha
        );
    }

    #[test]
    fn gloss_round_trips_and_defaults_to_matte() {
        let m = MaterialDef {
            gloss: 120,
            ..MaterialDef::default()
        };
        let text = m.to_ron();
        assert!(text.contains("gloss: 120"), "{text}");
        assert_eq!(MaterialDef::from_ron(&text).unwrap(), m);
        assert_eq!(m.params(None).gloss, 120);
        // Matte materials don't write the field (files stay as they were).
        assert!(!MaterialDef::default().to_ron().contains("gloss"));
        assert_eq!(MaterialDef::default().params(None).gloss, 0);
    }

    #[test]
    fn strength_and_metal_round_trip_check_their_range_and_stay_out_of_old_files() {
        let m = MaterialDef {
            emissive: [255, 128, 0],
            emissive_strength: 4.0,
            gloss: 180,
            metal: 230,
            ..MaterialDef::default()
        };
        let text = m.to_ron();
        assert!(text.contains("emissive_strength: 4.0"), "{text}");
        assert!(text.contains("metal: 230"), "{text}");
        assert_eq!(MaterialDef::from_ron(&text).unwrap(), m);
        let p = m.params(None);
        assert_eq!((p.emissive_strength.get(), p.metal), (4.0, 230));
        assert!(m.problems().is_empty());
        for bad in [-0.5, 16.0, f32::NAN, f32::INFINITY] {
            let m = MaterialDef {
                emissive_strength: bad,
                ..m.clone()
            };
            assert_eq!(m.problems().len(), 1, "{bad}: {:?}", m.problems());
        }
        let plain = MaterialDef::default().to_ron();
        assert!(
            !plain.contains("strength") && !plain.contains("metal"),
            "{plain}"
        );
    }

    #[test]
    fn filter_and_detail_round_trip_and_map_onto_the_core() {
        let m = MaterialDef {
            texture: Some("sprites/bricks".into()),
            filter: FilterDef::Point,
            detail: Some(DetailDef {
                texture: "sprites/grain".into(),
                scale_log2: 9,
            }),
            ..MaterialDef::default()
        };
        assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
        let p = m.params(None);
        assert_eq!(p.filter, trino_core::TexFilter::Point);
        let d = p.detail.unwrap();
        assert_eq!(d.sprite, trino_core::SpriteId::from_path("sprites/grain"));
        assert_eq!(
            d.scale_log2,
            trino_core::DetailTexture::MAX_SCALE_LOG2,
            "clamped"
        );
        let plain = MaterialDef::default().to_ron();
        assert!(
            !plain.contains("filter") && !plain.contains("detail"),
            "{plain}"
        );
    }

    #[test]
    fn water_round_trips_with_defaults_and_maps_onto_the_core() {
        let text = "(version: 1, tint: (255, 255, 255, 200), water: Some((wave_amplitude: 0.1)))";
        let m = MaterialDef::from_ron(text).unwrap();
        let w = m.water.unwrap();
        assert_eq!(w.wave_amplitude, 0.1);
        assert_eq!(w.flow_speed, WaterDef::default().flow_speed);
        assert_eq!(MaterialDef::from_ron(&m.to_ron()).unwrap(), m);
        let p = m.params(None).water.unwrap();
        assert_eq!(p.wave_amplitude, 0.1);
        assert_eq!(
            p.ripple_responsiveness,
            trino_core::Water::DEFAULT.ripple_responsiveness
        );
        assert!(w.problems().is_empty());
        let bad = WaterDef {
            wave_amplitude: 3.0,
            ..w
        };
        assert_eq!(bad.problems().len(), 1, "{:?}", bad.problems());
        assert!(!MaterialDef::default().to_ron().contains("water"));
    }

    #[test]
    fn params_map_onto_the_core_surface() {
        let m = MaterialDef {
            tint: [255, 128, 0, 255],
            shading: ShadingDef::Unlit,
            emissive: [0, 0, 50],
            double_sided: true,
            ..MaterialDef::default()
        };
        let p = m.params(Some([128, 255, 255, 255]));
        assert_eq!(p.tint, Color::rgba(128, 128, 0, 255));
        assert_eq!(p.shading, Shading::Unlit);
        assert_eq!(p.emissive, Color::rgb(0, 0, 50));
        assert!(p.double_sided);
        assert_eq!(MaterialDef::default().params(None), ModelParams::DEFAULT);
    }
}
