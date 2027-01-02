//! Surface palettes (`assets/surfaces/<name>.palette.ron`, issue #367,
//! ADR 0123): up to [`MAX_ENTRIES`] named surfaces one material holds, and
//! the values the runtime reads from the baked `TPAL`
//! (`trino_core::palette`).
//!
//! ```ron
//! (
//!     version: 1,
//!     span_m: 2.0,        // world meters one repeat covers under a projection
//!     blend: 0.2,         // how wide the height blend between two surfaces is
//!     entries: [
//!         (index: 0, name: "plaster", color: "sprites/plaster", maps: "sprites/plaster_nrh",
//!          tint: "walls"),
//!         (index: 1, name: "timber", color: "sprites/timber", normal: "sprites/timber_n",
//!          orm: "sprites/timber_orm", height: "sprites/timber_h", uv_scale: 2.0,
//!          untile: true),
//!     ],
//!     tints: [(name: "walls", color: "#e8d9b0")],
//!     dirt: "sprites/dirt",
//!     dirt_scale: 0.25,
//!     vary: (scale_m: 6.0, brightness: 0.08, hue: 0.03),
//!     dirt_project: true,
//! )
//! ```
//!
//! Every surface's textures have the size of the lowest index's color (a
//! power of two, 4 or more). A vertex names its surface by its `index`
//! (0..=15), which the file gives each one: reordering or renaming entries
//! changes nothing, and an index may be left unused. Removing an entry that a
//! model's vertex names fails that model's bake.

use serde::{Deserialize, Serialize};
use trino_core::Color;
use trino_core::PaletteRef;
use trino_core::palette::{MAX_ENTRIES, MAX_TINTS, PaletteId, range};

use crate::toon::parse_hex_rgb;

/// The version of the palette file this engine reads.
pub const PALETTE_FILE_VERSION: u32 = 1;

/// How the color layers are stored. The maps are always `BC7`.
pub const COLOR_FORMATS: [&str; 2] = ["BC7", "BC1"];

fn default_span() -> f32 {
    2.0
}

fn default_blend() -> f32 {
    0.2
}

fn default_dirt_scale() -> f32 {
    0.25
}

fn one() -> f32 {
    1.0
}

fn default_color_format() -> String {
    COLOR_FORMATS[0].into()
}

fn is_default_format(f: &str) -> bool {
    f == COLOR_FORMATS[0]
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaletteDef {
    pub version: u32,
    /// World meters one repeat of a surface covers where a projection (not
    /// the model's UVs) reads it.
    #[serde(default = "default_span")]
    pub span_m: f32,
    #[serde(default = "default_blend")]
    pub blend: f32,
    /// The surfaces. The vertices name them by `index`, not by place.
    pub entries: Vec<PaletteEntryDef>,
    /// Named tint colors; an instance may give its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tints: Vec<TintDef>,
    /// The texture the vertex's dirt fades in: its color multiplies the
    /// surface where its alpha is above what the vertex asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirt: Option<String>,
    #[serde(default = "default_dirt_scale")]
    pub dirt_scale: f32,
    /// Read the dirt on the world plane the normal is nearest, not by the
    /// model's UVs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dirt_project: bool,
    #[serde(default)]
    pub vary: VaryDef,
    /// `BC7` (default) or `BC1`: half the memory, no smooth gradients. On
    /// the Web, KTX2 UASTC or ETC1S.
    #[serde(
        default = "default_color_format",
        skip_serializing_if = "is_default_format"
    )]
    pub color_format: String,
}

/// One surface.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaletteEntryDef {
    /// What a vertex names the surface by, 0..=15; one surface each.
    pub index: u8,
    pub name: String,
    /// `sprites/<name>`.
    pub color: String,
    /// One texture with normal x and y in red and green, roughness in blue
    /// and height in alpha. Or name the parts apart:
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps: Option<String>,
    /// A tangent-space normal map (missing: flat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<String>,
    /// Occlusion, roughness, metal; the palette keeps the roughness
    /// (missing: matte).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orm: Option<String>,
    /// Height in red (missing: level).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
    /// The tint group (a name of `tints`) that colors the surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<String>,
    /// Multiplies the model's UVs for this surface.
    #[serde(default = "one")]
    pub uv_scale: f32,
    /// Multiplies the gloss the maps give.
    #[serde(default = "one")]
    pub gloss: f32,
    /// Offset the tiles by a hash, so the repeat doesn't show.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untile: bool,
    /// Sample on the world plane the normal is nearest, one repeat per
    /// `span_m / uv_scale` meters, not by the model's UVs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub project: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TintDef {
    pub name: String,
    /// `#rrggbb`.
    pub color: String,
}

/// A material's palette (`palette: (set: "surfaces/old_town")`): its tint
/// groups' colors come from the palette file and the entity.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaletteUse {
    pub set: String,
}

impl PaletteUse {
    /// The engine-side reference. Its colors are transparent, "the file's
    /// own", until [`crate::Library::material_surface`] reads the file.
    pub fn core(&self) -> PaletteRef {
        PaletteRef {
            id: PaletteId::from_name(&self.set),
            tints: [Color::rgba(0, 0, 0, 0); MAX_TINTS],
        }
    }

    pub fn problem(&self) -> Option<String> {
        (!self.set.starts_with("surfaces/")).then(|| {
            format!(
                "palette.set \"{}\" names no palette: write \"surfaces/<name>\"",
                self.set
            )
        })
    }
}

/// One tint group's color for one entity (`palette_tint`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaletteTintDef {
    /// A name of the palette's `tints`.
    pub tint: String,
    /// `#rrggbb`.
    pub color: String,
}

/// Slow changes of brightness and hue over the world.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct VaryDef {
    pub scale_m: f32,
    pub brightness: f32,
    pub hue: f32,
}

impl Default for VaryDef {
    fn default() -> Self {
        VaryDef {
            scale_m: 6.0,
            brightness: 0.0,
            hue: 0.0,
        }
    }
}

impl PaletteDef {
    /// Parse and validate. The error names every field that is wrong.
    pub fn from_ron(text: &str) -> Result<PaletteDef, String> {
        let def: PaletteDef = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| format!("parse error: {e}"))?;
        if def.version != PALETTE_FILE_VERSION {
            return Err(format!(
                "palette version {} (this engine reads {PALETTE_FILE_VERSION})",
                def.version
            ));
        }
        let problems = def.problems();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        Ok(def)
    }

    /// The file's text, as a tool writes it.
    pub fn to_ron(&self) -> String {
        let options = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME);
        options
            .to_string_pretty(self, crate::pretty_config().struct_names(false))
            .expect("serialization cannot fail")
    }

    /// [`to_ron`](Self::to_ron) over `disk`, the file as it is: its comments
    /// and layout are kept around what changed. A file that does not read, or
    /// that the change can't be spliced into, is written whole
    /// ([`crate::lost_comments`] names what that loses).
    pub fn to_ron_over(&self, disk: &str) -> String {
        crate::rewrite(
            disk,
            PALETTE_FILE_VERSION..=PALETTE_FILE_VERSION,
            self,
            PaletteDef::from_ron,
            PaletteDef::to_ron,
        )
    }

    /// Everything wrong with the values, each naming its field.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut within = |what: String, v: f32, (lo, hi): (f32, f32)| {
            if !(v >= lo && v <= hi) {
                out.push(format!("{what} is {v}: expected {lo} to {hi}"));
            }
        };
        within("span_m".into(), self.span_m, range::METERS);
        within("blend".into(), self.blend, range::BLEND);
        within("dirt_scale".into(), self.dirt_scale, range::SCALE);
        within("vary.scale_m".into(), self.vary.scale_m, range::METERS);
        within("vary.brightness".into(), self.vary.brightness, range::SHARE);
        within("vary.hue".into(), self.vary.hue, range::SHARE);
        for (i, e) in self.entries.iter().enumerate() {
            within(format!("entries[{i}].uv_scale"), e.uv_scale, range::SCALE);
            within(format!("entries[{i}].gloss"), e.gloss, range::GLOSS);
        }
        if self.entries.is_empty() || self.entries.len() > MAX_ENTRIES {
            out.push(format!(
                "entries has {} surfaces: 1 to {MAX_ENTRIES}",
                self.entries.len()
            ));
        }
        for (i, e) in self.entries.iter().enumerate() {
            if e.index as usize >= MAX_ENTRIES {
                out.push(format!(
                    "entries[{i}] `{}` index is {}: 0 to {}",
                    e.name,
                    e.index,
                    MAX_ENTRIES - 1
                ));
            } else if let Some(o) = self.entries[..i].iter().find(|o| o.index == e.index) {
                out.push(format!(
                    "index {} is used by `{}` and `{}`: one surface each",
                    e.index, o.name, e.name
                ));
            }
        }
        if self.dirt_project && self.dirt.is_none() {
            out.push("dirt_project without dirt".into());
        }
        if self.tints.len() > MAX_TINTS {
            out.push(format!(
                "tints has {} groups: at most {MAX_TINTS} (the draw's color slots)",
                self.tints.len()
            ));
        }
        for (i, t) in self.tints.iter().enumerate() {
            if t.name.is_empty() {
                out.push(format!("tints[{i}].name is empty"));
            } else if self.tints[..i].iter().any(|o| o.name == t.name) {
                out.push(format!("tints[{i}].name `{}` is used twice", t.name));
            }
            if let Err(e) = parse_hex_rgb(&t.color) {
                out.push(format!("tints[{i}].color: {e}"));
            }
        }
        if !COLOR_FORMATS.contains(&self.color_format.as_str()) {
            out.push(format!(
                "color_format is `{}`: expected {}",
                self.color_format,
                COLOR_FORMATS.join(" or ")
            ));
        }
        let mut sprite = |what: String, path: &str| {
            if path.strip_prefix("sprites/").is_none_or(str::is_empty) {
                out.push(format!("{what} is `{path}`: expected `sprites/<name>`"));
            }
        };
        for (i, e) in self.entries.iter().enumerate() {
            sprite(format!("entries[{i}].color"), &e.color);
            for (field, path) in [
                ("maps", &e.maps),
                ("normal", &e.normal),
                ("orm", &e.orm),
                ("height", &e.height),
            ] {
                if let Some(path) = path {
                    sprite(format!("entries[{i}].{field}"), path);
                }
            }
        }
        if let Some(path) = &self.dirt {
            sprite("dirt".into(), path);
        }
        for (i, e) in self.entries.iter().enumerate() {
            if e.name.is_empty() {
                out.push(format!("entries[{i}].name is empty"));
            } else if self.entries[..i].iter().any(|o| o.name == e.name) {
                out.push(format!("entries[{i}].name `{}` is used twice", e.name));
            }
            if e.maps.is_some() && (e.normal.is_some() || e.orm.is_some() || e.height.is_some()) {
                out.push(format!(
                    "entries[{i}] `{}` has `maps` and `normal`, `orm` or `height`: one or the other",
                    e.name
                ));
            }
            if let Some(t) = &e.tint
                && self.tint_group(t) == 0
            {
                out.push(format!(
                    "entries[{i}].tint `{t}` is not one of `tints` ({})",
                    if self.tints.is_empty() {
                        "there are none".into()
                    } else {
                        self.tints
                            .iter()
                            .map(|t| t.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                ));
            }
        }
        out
    }

    /// The surfaces in index order: what every bake walks, so that the file's
    /// order changes no byte.
    pub fn by_index(&self) -> Vec<&PaletteEntryDef> {
        let mut out: Vec<&PaletteEntryDef> = self.entries.iter().collect();
        out.sort_by_key(|e| e.index);
        out
    }

    /// The highest index + 1.
    pub fn slots(&self) -> usize {
        self.entries
            .iter()
            .map(|e| e.index as usize + 1)
            .max()
            .unwrap_or(0)
    }

    /// The color slot (1..=4) of a tint group; 0 when there is none of that
    /// name.
    pub fn tint_group(&self, name: &str) -> u8 {
        self.tints
            .iter()
            .take(MAX_TINTS)
            .position(|t| t.name == name)
            .map_or(0, |i| i as u8 + 1)
    }

    /// The file's own tint colors by slot (white past the groups it has).
    pub fn default_tints(&self) -> [Color; MAX_TINTS] {
        core::array::from_fn(|i| {
            self.tints
                .get(i)
                .and_then(|t| parse_hex_rgb(&t.color).ok())
                .map_or(Color::WHITE, |[r, g, b]| Color::rgb(r, g, b))
        })
    }

    /// The four color slots of a draw with `tints` over the file's colors,
    /// and what is wrong with `tints`, each by name.
    pub fn tinted(&self, tints: &[PaletteTintDef]) -> ([Color; MAX_TINTS], Vec<String>) {
        let (mut out, mut problems) = (self.default_tints(), Vec::new());
        for t in tints {
            let group = self.tint_group(&t.tint);
            if group == 0 {
                let names: Vec<_> = self.tints.iter().map(|t| t.name.as_str()).collect();
                problems.push(format!(
                    "palette_tint `{}` is not a tint group of the palette ({})",
                    t.tint,
                    names.join(", ")
                ));
                continue;
            }
            match parse_hex_rgb(&t.color) {
                Ok([r, g, b]) => out[group as usize - 1] = Color::rgb(r, g, b),
                Err(e) => problems.push(format!("palette_tint `{}`: {e}", t.tint)),
            }
        }
        (out, problems)
    }

    /// Every sprite an entry names (not the dirt), with its field.
    pub fn entry_sprites(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().flat_map(|e| {
            std::iter::once(e.color.as_str()).chain(
                [&e.maps, &e.normal, &e.orm, &e.height]
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_both_forms_of_an_optional_field() {
        let def = PaletteDef::from_ron(
            r##"(version: 1, entries: [
                (index: 3, name: "plaster", color: "sprites/a", tint: "walls"),
                (index: 1, name: "brick", color: "sprites/b", maps: Some("sprites/c"), untile: true),
            ], tints: [(name: "walls", color: "#102030")])"##,
        )
        .unwrap();
        assert_eq!((def.span_m, def.blend, def.dirt_scale), (2.0, 0.2, 0.25));
        assert_eq!(def.color_format, "BC7");
        assert_eq!((def.entries[0].uv_scale, def.entries[0].gloss), (1.0, 1.0));
        assert_eq!(def.entries[1].maps.as_deref(), Some("sprites/c"));
        assert_eq!(def.slots(), 4);
        assert_eq!(def.by_index()[0].name, "brick");
        assert!(def.entries[1].untile && !def.entries[1].project);
        assert_eq!((def.tint_group("walls"), def.tint_group("roof")), (1, 0));
        let tints = def.default_tints();
        assert_eq!(tints[0], Color::rgb(0x10, 0x20, 0x30));
        assert_eq!(tints[1], Color::WHITE);
    }

    #[test]
    fn a_change_is_written_over_the_files_own_text() {
        let disk = r##"// The town.
(
    version: 1,
    entries: [
        // Lime, old.
        (index: 0, name: "plaster", color: "sprites/a", tint: "walls"), // front
        (index: 3, name: "brick", color: "sprites/b"),
    ],
    tints: [(name: "walls", color: "#102030")],
)
"##;
        let mut def = PaletteDef::from_ron(disk).unwrap();
        assert_eq!(PaletteDef::from_ron(&def.to_ron()).unwrap(), def);
        assert_eq!(def.to_ron_over(disk), disk);
        def.entries[0].uv_scale = 2.0;
        def.entries[1].maps = Some("sprites/c".into());
        def.blend = 0.5;
        let text = def.to_ron_over(disk);
        assert_eq!(PaletteDef::from_ron(&text).unwrap(), def);
        assert!(crate::lost_comments(disk, &text).is_empty(), "{text}");
        assert!(
            text.contains(r#"maps: "sprites/c""#),
            "bare, as typed: {text}"
        );
        // A surface removed takes its line with it, and no other's comment.
        def.entries.remove(1);
        let text = def.to_ron_over(disk);
        assert_eq!(PaletteDef::from_ron(&text).unwrap(), def);
        assert!(text.contains("// Lime, old.") && text.contains("// front"));
        assert!(!text.contains("brick"), "{text}");
    }

    #[test]
    fn every_problem_names_its_field() {
        let error = PaletteDef::from_ron(
            r##"(version: 1, span_m: 0.0, blend: 2.0, color_format: "RGBA8", dirt_project: true,
                entries: [
                    (index: 2, name: "a", color: "a", tint: "roof"),
                    (index: 2, name: "a", color: "sprites/a", maps: "sprites/m", orm: "sprites/o"),
                    (index: 16, name: "b", color: "sprites/a"),
                ],
                tints: [(name: "t", color: "red")])"##,
        )
        .unwrap_err();
        for said in [
            "span_m is 0",
            "blend is 2",
            "color_format is `RGBA8`",
            "entries[0].color is `a`",
            "entries[0].tint `roof`",
            "index 2 is used by `a` and `a`",
            "index is 16",
            "dirt_project without dirt",
            "entries[1].name `a` is used twice",
            "entries[1] `a` has `maps`",
            "tints[0].color",
        ] {
            assert!(error.contains(said), "{said}: {error}");
        }
        let error = PaletteDef::from_ron("(version: 2, entries: [])").unwrap_err();
        assert!(error.contains("version 2"), "{error}");
        let error = PaletteDef::from_ron("(version: 1, entries: [])").unwrap_err();
        assert!(error.contains("0 surfaces"), "{error}");
        let error =
            PaletteDef::from_ron(r##"(version: 1, entries: [(name: "a", color: "sprites/a")])"##)
                .unwrap_err();
        assert!(error.contains("index"), "{error}");
        let error = PaletteDef::from_ron("(version: 1, entries: [], span: 1.0)").unwrap_err();
        assert!(error.contains("span"), "{error}");
    }
}
