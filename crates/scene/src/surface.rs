//! Surfaces with maps in a material file (`maps:`, `layers:` and `parallax:`
//! in `assets/materials/*.material.ron`, issue #365, ADR 0121; issue #366,
//! ADR 0122): serde mirrors of [`trino_core::SurfaceMaps`],
//! [`trino_core::SurfaceLayers`] and [`trino_core::Parallax`].
//!
//! ```ron
//! (
//!     version: 1,
//!     texture: Some("sprites/plaster"),
//!     maps: (normal: "sprites/plaster_n", orm: "sprites/plaster_orm", height: "sprites/plaster_h"),
//!     parallax: (depth_mm: 40, steps: 24, fade: (12.0, 18.0), shadow: true),
//!     layers: (
//!         mask: "sprites/wall_ctl",
//!         mask_repeats: 16.0,
//!         untile: true,
//!         relief_mm: 20,
//!         slots: [
//!             (texture: "sprites/cracks", scale: 0.5),
//!             (texture: "sprites/sand", turn: 0.1, blend: Height(sharpness: 0.8)),
//!             (texture: "sprites/moss", projection: Triplanar(tile_m: 2.0)),
//!         ],
//!         waterline: true,
//!     ),
//! )
//! ```
//!
//! The PC and the Web draw them. The consoles draw `texture` with the
//! material's own `gloss` and `metal`, and load none of these pictures.

use serde::{Deserialize, Serialize};
use trino_core::layers::MAX_SLOTS;
use trino_core::surface_set::NO_MAP;
use trino_core::{LayerBlend, Parallax, SpriteId, SurfaceLayer, SurfaceLayers, SurfaceMaps};

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// What is outside `range`, as a problem. (A NaN is in no range.)
fn within(out: &mut Vec<String>, name: &str, v: f32, (lo, hi): (f32, f32)) {
    if !(lo..=hi).contains(&v) {
        out.push(format!("{name} {v} is outside {lo}..={hi}"));
    }
}

fn sprite(path: &str) -> SpriteId {
    match path.is_empty() {
        true => NO_MAP,
        false => SpriteId::from_path(path),
    }
}

/// Mirror of [`trino_core::SurfaceMaps`]: each map a sprite (logical path),
/// empty for none.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MapsDef {
    /// Directions (`kind = "normal"` in the manifest): red to the right,
    /// green up the picture.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub normal: String,
    /// How strong the normal map is: 1 as painted, 0 flat.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub normal_scale: f32,
    /// Occlusion, roughness and metalness in red, green and blue
    /// (`kind = "orm"`): they replace the material's `gloss` and `metal`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub orm: String,
    /// What the map's shine (1 - roughness) is multiplied by.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub gloss: f32,
    /// What the map's metalness is multiplied by.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub metal: f32,
    /// A height (`kind = "height"`), white the highest.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub height: String,
    /// How far white stands over black in `height`, in millimetres: it tilts
    /// the light. Does nothing with a normal map, which holds that slope.
    #[serde(default, skip_serializing_if = "crate::is_zero_u8")]
    pub relief_mm: u8,
}

impl Default for MapsDef {
    fn default() -> Self {
        MapsDef {
            normal: String::new(),
            normal_scale: 1.0,
            orm: String::new(),
            gloss: 1.0,
            metal: 1.0,
            height: String::new(),
            relief_mm: 0,
        }
    }
}

impl MapsDef {
    /// What `scene check` says of [`relief_beside_normal`](Self::relief_beside_normal)
    /// when no model's `relief_edges` reads the material: not one of
    /// [`problems`](Self::problems), which a material alone can't tell.
    pub const RELIEF_BESIDE_NORMAL: &'static str =
        "maps.relief_mm does nothing with maps.normal: the normal map holds that slope already";

    /// The editor's slider ranges (and `scene check`'s).
    pub const SCALE_RANGE: (f32, f32) = (0.0, 255.0 / 64.0);
    pub const SHARE_RANGE: (f32, f32) = (0.0, 1.0);

    /// The suffixes of a set's pictures (`plaster_n`, `plaster_orm`,
    /// `plaster_h`), each with what its map is called here and the `kind` its
    /// sprite is in the manifest.
    pub const SUFFIXES: [(&'static str, &'static str, &'static str); 3] = [
        ("_n", "normal", "normal"),
        ("_orm", "orm", "orm"),
        ("_h", "height", "height"),
    ];

    /// The map called `name` (`normal`, `orm`, `height`).
    pub fn slot(&mut self, name: &str) -> Option<&mut String> {
        match name {
            "normal" => Some(&mut self.normal),
            "orm" => Some(&mut self.orm),
            "height" => Some(&mut self.height),
            _ => None,
        }
    }

    /// Its maps, each with its name here and the `kind` it must have.
    pub fn slots(&self) -> [(&'static str, &str); 3] {
        [
            ("normal", &self.normal),
            ("orm", &self.orm),
            ("height", &self.height),
        ]
    }

    /// There is no map in it.
    pub fn is_empty(&self) -> bool {
        self.slots().iter().all(|(_, path)| path.is_empty())
    }

    pub fn core(&self) -> SurfaceMaps {
        let share = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        SurfaceMaps {
            normal: sprite(&self.normal),
            orm: sprite(&self.orm),
            height: sprite(&self.height),
            gloss: share(self.gloss),
            metal: share(self.metal),
            relief_mm: self.relief_mm,
            ..SurfaceMaps::NONE.scaled(self.normal_scale)
        }
    }

    /// `relief_mm` with a normal map: no light reads it, only a model's
    /// `relief_edges`, as its depth (ADR 0124).
    pub fn relief_beside_normal(&self) -> bool {
        self.relief_mm != 0 && !self.height.is_empty() && !self.normal.is_empty()
    }

    /// What is out of range or does nothing, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.is_empty() {
            out.push("maps without a picture: give it a normal, an orm or a height".into());
        }
        let scale = self.normal_scale;
        within(&mut out, "maps.normal_scale", scale, Self::SCALE_RANGE);
        within(&mut out, "maps.gloss", self.gloss, Self::SHARE_RANGE);
        within(&mut out, "maps.metal", self.metal, Self::SHARE_RANGE);
        if self.relief_mm != 0 && self.height.is_empty() {
            out.push("maps.relief_mm without maps.height: nothing stands out".into());
        }
        out
    }
}

fn default_steps() -> u8 {
    24
}

fn default_fade() -> (f32, f32) {
    (12.0, 18.0)
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// Mirror of [`trino_core::Parallax`]: the material's pictures are read where
/// the view ray meets the height (`maps.height`, or the layers' heights), so
/// that what stands out hides what lies behind it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParallaxDef {
    /// How far black lies under white, in millimetres of the real surface
    /// (one world unit is a metre), whatever the tiling.
    pub depth_mm: u16,
    /// The most samples of the march: all at a grazing angle, a quarter
    /// facing the surface.
    #[serde(default = "default_steps")]
    pub steps: u8,
    /// Where the depth starts to shrink and where it is gone, in metres from
    /// the eye. Past the end the draw is a normal-mapped one.
    #[serde(default = "default_fade")]
    pub fade: (f32, f32),
    /// The relief shades itself from the sun (the `High` surface level).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub shadow: bool,
    /// Write the depth of the point shown, so that what stands on the surface
    /// sits in its hollows. Costs the early depth test.
    #[serde(default, skip_serializing_if = "is_false")]
    pub write_depth: bool,
}

impl ParallaxDef {
    /// What a material starts with in the editor.
    pub const DEFAULT: ParallaxDef = ParallaxDef {
        depth_mm: 30,
        steps: 24,
        fade: (12.0, 18.0),
        shadow: true,
        write_depth: false,
    };
    /// The editor's slider ranges (and `scene check`'s).
    pub const DEPTH_RANGE: (u16, u16) = (1, 500);
    pub const STEPS_RANGE: (u8, u8) = (Parallax::MIN_STEPS, Parallax::MAX_STEPS);
    /// The farthest a fade ends, in metres (kept in decimetres).
    pub const FADE_MAX: f32 = 1000.0;

    pub fn core(&self) -> Parallax {
        let dm = Self::decimetres;
        Parallax {
            depth_mm: self.depth_mm,
            steps: self.steps,
            fade_dm: [dm(self.fade.0), dm(self.fade.1)],
            flags: (self.shadow as u8 * Parallax::SHADOW)
                | (self.write_depth as u8 * Parallax::WRITE_DEPTH),
        }
    }

    /// A fade's distance as a blob keeps it.
    fn decimetres(metres: f32) -> u16 {
        (metres.clamp(0.0, Self::FADE_MAX) * 10.0 + 0.5) as u16
    }

    /// What is out of range, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let (lo, hi) = Self::DEPTH_RANGE;
        if !(lo..=hi).contains(&self.depth_mm) {
            out.push(format!(
                "parallax.depth_mm {} is outside {lo}..={hi}",
                self.depth_mm
            ));
        }
        let (lo, hi) = Self::STEPS_RANGE;
        if !(lo..=hi).contains(&self.steps) {
            out.push(format!(
                "parallax.steps {} is outside {lo}..={hi}",
                self.steps
            ));
        }
        let (start, end) = self.fade;
        // (A NaN is in no order. The ends are compared as they are kept:
        // `5.1 - 5.0` is under 0.1 in floats.)
        let apart = Self::decimetres(end) > Self::decimetres(start);
        if !(start >= 0.0 && end <= Self::FADE_MAX && apart) {
            out.push(format!(
                "parallax.fade ({start}, {end}) must start at 0 or more and end at least \
                 0.1 m further, at most {} m",
                Self::FADE_MAX
            ));
        }
        out
    }
}

/// Mirror of [`trino_core::LayerBlend`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum LayerBlendDef {
    /// Covers what is under it, first where the layer stands higher (its
    /// alpha). `sharpness` 0 blends softly, 1 cuts a crisp edge.
    Height {
        sharpness: f32,
    },
    /// Brightens or darkens: dirt, wear, stains.
    #[default]
    Overlay,
    Multiply,
}

impl LayerBlendDef {
    pub const ALL: [LayerBlendDef; 3] = [
        LayerBlendDef::Height { sharpness: 0.5 },
        LayerBlendDef::Overlay,
        LayerBlendDef::Multiply,
    ];

    pub fn core(self) -> LayerBlend {
        match self {
            LayerBlendDef::Height { sharpness } => LayerBlend::Height {
                sharpness: (sharpness.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            },
            LayerBlendDef::Overlay => LayerBlend::Overlay,
            LayerBlendDef::Multiply => LayerBlend::Multiply,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LayerBlendDef::Height { .. } => "Height",
            LayerBlendDef::Overlay => "Overlay",
            LayerBlendDef::Multiply => "Multiply",
        }
    }
}

/// Mirror of [`trino_core::Projection`]: where a slot's picture lies.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub enum ProjectionDef {
    /// On the mesh's UVs.
    #[default]
    Uv,
    /// Seen from above, one repeat every `tile_m` metres.
    World { tile_m: f32 },
    /// Seen from three sides, one repeat every `tile_m` metres.
    Triplanar { tile_m: f32 },
}

impl ProjectionDef {
    /// `World` and `Triplanar`'s metres per repeat.
    pub const TILE_RANGE: (f32, f32) = (1.0 / 128.0, 256.0);

    pub(crate) fn is_uv(&self) -> bool {
        *self == ProjectionDef::Uv
    }

    pub fn label(self) -> &'static str {
        match self {
            ProjectionDef::Uv => "UVs",
            ProjectionDef::World { .. } => "From above",
            ProjectionDef::Triplanar { .. } => "Triplanar",
        }
    }
}

/// Mirror of [`trino_core::SurfaceLayer`]: one picture over the base.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayerDef {
    /// A sprite (logical path); its alpha is its height.
    pub texture: String,
    /// Its repeats per repeat of the base.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub scale: f32,
    /// How far it is turned, in full turns.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub turn: f32,
    #[serde(default)]
    pub blend: LayerBlendDef,
    /// The mesh's UVs (the default), or the world: `World(tile_m: 2.0)` from
    /// above, `Triplanar(tile_m: 2.0)` from three sides. A projected slot's
    /// size is `tile_m`, not `scale`.
    #[serde(default, skip_serializing_if = "ProjectionDef::is_uv")]
    pub projection: ProjectionDef,
}

impl Default for LayerDef {
    fn default() -> Self {
        LayerDef {
            texture: String::new(),
            scale: 1.0,
            turn: 0.0,
            blend: LayerBlendDef::Overlay,
            projection: ProjectionDef::Uv,
        }
    }
}

/// Mirror of [`trino_core::SurfaceLayers`] (ADR 0047).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayersDef {
    /// The control picture: its red, green and blue weigh the first, second
    /// and third slot; its alpha says where `untile` shows, or without
    /// `untile` weighs the fourth. Empty: every slot at full weight.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mask: String,
    /// How many repeats of the base the control spans.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub mask_repeats: f32,
    /// A second, turned sample of the base where the control's alpha is high.
    #[serde(default, skip_serializing_if = "is_false")]
    pub untile: bool,
    /// The mesh's vertex colors weigh the slots and tint nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertex_weights: bool,
    /// How far height 1 stands over height 0, in millimetres, for the light.
    #[serde(default, skip_serializing_if = "crate::is_zero_u8")]
    pub relief_mm: u8,
    /// Darken and shine below the waterline the game sets
    /// (`Renderer::set_waterline`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub waterline: bool,
    #[serde(default)]
    pub slots: Vec<LayerDef>,
}

impl Default for LayersDef {
    fn default() -> Self {
        LayersDef {
            mask: String::new(),
            mask_repeats: 1.0,
            untile: false,
            vertex_weights: false,
            relief_mm: 0,
            waterline: false,
            slots: Vec::new(),
        }
    }
}

impl LayersDef {
    pub const SCALE_RANGE: (f32, f32) = (1.0 / 256.0, 255.0);
    pub const REPEATS_RANGE: (f32, f32) = (1.0 / 255.0, 256.0);

    /// The pictures it reads, each with what it is called here.
    pub fn sprites(&self) -> Vec<(String, &str)> {
        let slots = self.slots.iter().enumerate();
        std::iter::once(("mask".to_string(), self.mask.as_str()))
            .chain(slots.map(|(i, s)| (format!("slots[{i}].texture"), s.texture.as_str())))
            .filter(|(_, path)| !path.is_empty())
            .collect()
    }

    pub fn core(&self) -> SurfaceLayers {
        let mut out = SurfaceLayers {
            relief_mm: self.relief_mm,
            untile: self.untile,
            vertex_weights: self.vertex_weights,
            wets: self.waterline,
            ..SurfaceLayers::new(sprite(&self.mask), self.mask_repeats)
        };
        let slots = self.slots.iter().take(MAX_SLOTS).enumerate();
        for (i, s) in slots.filter(|(_, s)| !s.texture.is_empty()) {
            let layer = SurfaceLayer::new(SpriteId::from_path(&s.texture), s.scale, s.blend.core());
            let layer = layer.turned(s.turn);
            out = out.with(
                i,
                match s.projection {
                    ProjectionDef::Uv => layer,
                    ProjectionDef::World { tile_m } => layer.world(tile_m),
                    ProjectionDef::Triplanar { tile_m } => layer.triplanar(tile_m),
                },
            );
        }
        out
    }

    /// What is out of range or does nothing, if anything (`scene check`).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.slots.len() > MAX_SLOTS {
            out.push(format!(
                "layers.slots has {} entries: at most {MAX_SLOTS}",
                self.slots.len()
            ));
        }
        if self.slots.is_empty() && !self.untile && !self.waterline {
            out.push("layers without slots or untile: nothing lies over the base".into());
        }
        if self.untile && self.mask.is_empty() {
            out.push("layers.untile without layers.mask: its alpha says where it shows".into());
        }
        let repeats = self.mask_repeats;
        within(
            &mut out,
            "layers.mask_repeats",
            repeats,
            Self::REPEATS_RANGE,
        );
        for (i, s) in self.slots.iter().enumerate() {
            if s.texture.is_empty() {
                out.push(format!("layers.slots[{i}] without a texture: it is empty"));
            }
            let name = |what: &str| format!("layers.slots[{i}].{what}");
            within(&mut out, &name("scale"), s.scale, Self::SCALE_RANGE);
            within(&mut out, &name("turn"), s.turn, (-1.0, 1.0));
            if let ProjectionDef::World { tile_m } | ProjectionDef::Triplanar { tile_m } =
                s.projection
            {
                within(
                    &mut out,
                    &name("projection tile_m"),
                    tile_m,
                    ProjectionDef::TILE_RANGE,
                );
                // (The set keeps repeats per metre in steps of 1/256.)
                let (lo, hi) = ProjectionDef::TILE_RANGE;
                let kept = 256.0 / (256.0 / tile_m).round().max(1.0);
                if (lo..=hi).contains(&tile_m) && (kept - tile_m).abs() > tile_m * 0.01 {
                    out.push(format!(
                        "{} {tile_m} is drawn as {kept:.2}: repeats per metre are kept in \
                         steps of 1/256",
                        name("projection tile_m")
                    ));
                }
                if s.scale != 1.0 {
                    out.push(format!(
                        "{} with a projection: tile_m says the size",
                        name("scale")
                    ));
                }
            }
            if let LayerBlendDef::Height { sharpness } = s.blend {
                within(&mut out, &name("blend sharpness"), sharpness, (0.0, 1.0));
            }
        }
        out
    }
}
