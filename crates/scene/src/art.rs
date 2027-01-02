//! What the environment epic (#381) adds to a scene: the fields an entity says
//! about how it is built and drawn (scene v18, prefab v15). All optional; a
//! file without one is written with the version it had.
//!
//! ```ron
//! (name: "house", static: true, proxy: At(60.0), children: [
//!     (name: "wall", model: Some((path: "models/wall_a", lod: Auto))),
//!     (name: "leak", decal: Some((material: "materials/leak", size: (0.6, 1.8, 0.4)))),
//! ])
//! ```

use serde::{Deserialize, Serialize};

use crate::{Entity, Library, LodDef, Override, PropValue, Swap, VisComponent};

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn sixty() -> f32 {
    60.0
}

fn is_sixty(v: &f32) -> bool {
    *v == 60.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_zero_order(v: &i8) -> bool {
    *v == 0
}

fn is_zero_seed(v: &u32) -> bool {
    *v == 0
}

fn points() -> String {
    "points".to_string()
}

fn is_points(v: &str) -> bool {
    v == "points"
}

/// Whether a part may share a draw with others (inherited).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeDef {
    #[default]
    Auto,
    Never,
    Always,
}

/// The stand-in a building is drawn as from far away.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ProxyDef {
    Auto,
    /// Made by the engine, drawn past this distance.
    At(f32),
    /// An authored model, and the distance it takes over at.
    Model(String, f32),
}

/// A material projected on what is behind the entity.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DecalDef {
    pub material: String,
    /// The full box. It projects along local -Z; its depth is `size[2]`.
    pub size: [f32; 3],
    /// Degrees: a face turned further from the projector is left alone.
    #[serde(default = "sixty", skip_serializing_if = "is_sixty")]
    pub angle: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade: f32,
    /// Which lies on which: the higher on top.
    #[serde(default, skip_serializing_if = "is_zero_order")]
    pub order: i8,
    /// Tags or collision layers of what it lands on; empty is everything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<String>,
    /// `(u0, v0, u1, v1)`: the part of the material's texture it shows, a
    /// strip of a sheet of marks. The whole of it when not written.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::anim::bare",
        serialize_with = "crate::anim::bare_ser"
    )]
    pub rect: Option<[f32; 4]>,
}

/// What a platform does with a decal.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecalOn {
    /// Its own geometry, as written.
    Cut,
    /// Painted into the receiver's colors.
    Burn,
    Off,
}

/// The surface channel an automatic mask writes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskChannel {
    Dirt,
    Occlusion,
    Wet,
}

/// A mask computed at the bake from the placed scene. `channel` defaults to
/// the one its kind stands for; `strength` scales what it writes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub enum AutoMask {
    /// Dirt rising from the ground under the entity.
    Ground {
        height: f32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::anim::bare",
            serialize_with = "crate::anim::bare_ser"
        )]
        channel: Option<MaskChannel>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        strength: f32,
    },
    /// Occlusion against neighbours within `distance`.
    Occlusion {
        distance: f32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::anim::bare",
            serialize_with = "crate::anim::bare_ser"
        )]
        channel: Option<MaskChannel>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        strength: f32,
    },
    /// Wet below this world height.
    Wet {
        below: f32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::anim::bare",
            serialize_with = "crate::anim::bare_ser"
        )]
        channel: Option<MaskChannel>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        strength: f32,
    },
    /// On faces that look up (`up`, the least of the normal's Y) and north
    /// (`north`, the least of its -Z).
    Moss {
        up: f32,
        north: f32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::anim::bare",
            serialize_with = "crate::anim::bare_ser"
        )]
        channel: Option<MaskChannel>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        strength: f32,
    },
}

/// The part of a kit an entity was placed from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KitRef {
    pub kit: String,
    pub part: String,
}

/// How a run follows the ground.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunGround {
    #[default]
    None,
    Step,
    Slope,
}

fn is_no_ground(g: &RunGround) -> bool {
    *g == RunGround::None
}

/// A kit's run placed along a path of the entity's own props.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RunDef {
    pub kit: String,
    pub name: String,
    /// The `Vec3s` prop of this entity it follows.
    #[serde(default = "points", skip_serializing_if = "is_points")]
    pub points: String,
    #[serde(default, skip_serializing_if = "is_zero_seed")]
    pub seed: u32,
    #[serde(default, skip_serializing_if = "is_no_ground")]
    pub ground: RunGround,
}

/// *Arrange › Loosen*: a seeded turn, offset and scale over the authored
/// transform, which stays as it is.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LoosenDef {
    #[serde(default)]
    pub seed: u32,
    /// Degrees about Y.
    #[serde(default)]
    pub turn: f32,
    /// Metres, x and z.
    #[serde(default)]
    pub offset: f32,
    /// A share.
    #[serde(default)]
    pub scale: f32,
}

/// Where a scatter grows.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum FoliageArea {
    Box([f32; 3]),
    /// The top of a model.
    Mesh(String),
    /// A painted density, an 8-bit PNG under `assets/foliage/`.
    Map {
        file: String,
        size: [f32; 2],
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FoliageDef {
    pub rules: String,
    pub area: FoliageArea,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub density: f32,
    #[serde(default)]
    pub seed: Option<u32>,
    /// `paint/<scene>/<entity>`: the density painted over the area and the
    /// plants taken out by hand, `<this>.plants.ron`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "paint_path"
    )]
    pub paint: Option<String>,
}

/// A `paint:` line as it is read, a lawn's, a mask's and an instance's
/// alike. The brush and `xtask` write where it says, so one that leaves the
/// project is refused before anything sees it.
pub(crate) fn paint_path<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let path = Option::<String>::deserialize(d)?;
    match &path {
        Some(p) if p.contains('\\') || p.split('/').any(|part| part == "..") => {
            Err(serde::de::Error::custom(format!(
                "`paint` may not leave the project: no `..` and no `\\` in `{p}`"
            )))
        }
        _ => Ok(path),
    }
}

/// Levels made by the engine.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AutoLod {
    /// The error allowed on screen.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub pixels: f32,
    /// Not drawn past this distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cull: Option<f32>,
    /// An impostor for the last level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impostor: Option<String>,
}

impl Default for AutoLod {
    fn default() -> Self {
        AutoLod {
            pixels: 1.0,
            cull: None,
            impostor: None,
        }
    }
}

/// A model's distance LOD: a list of levels written by hand, or `Auto`.
///
/// It reads as the list of the authored levels (none for `Auto`, which lane
/// lods' resolve fills in), so what only reads levels takes it as a slice.
#[derive(Clone, Debug, PartialEq)]
pub enum LodChain {
    Levels(Vec<LodDef>),
    Auto(AutoLod),
}

impl LodChain {
    /// No levels and not `Auto`: what a file leaves out.
    pub fn is_default(&self) -> bool {
        matches!(self, LodChain::Levels(l) if l.is_empty())
    }

    /// The authored levels to change. `Auto` becomes an empty list first.
    pub fn levels_mut(&mut self) -> &mut Vec<LodDef> {
        if let LodChain::Auto(_) = self {
            *self = LodChain::default();
        }
        match self {
            LodChain::Levels(l) => l,
            LodChain::Auto(_) => unreachable!("turned into levels above"),
        }
    }
}

impl Default for LodChain {
    fn default() -> Self {
        LodChain::Levels(Vec::new())
    }
}

impl std::ops::Deref for LodChain {
    type Target = [LodDef];

    fn deref(&self) -> &[LodDef] {
        match self {
            LodChain::Levels(l) => l,
            LodChain::Auto(_) => &[],
        }
    }
}

impl std::ops::DerefMut for LodChain {
    fn deref_mut(&mut self) -> &mut [LodDef] {
        match self {
            LodChain::Levels(l) => l,
            LodChain::Auto(_) => &mut [],
        }
    }
}

impl From<Vec<LodDef>> for LodChain {
    fn from(levels: Vec<LodDef>) -> Self {
        LodChain::Levels(levels)
    }
}

impl<'a> IntoIterator for &'a LodChain {
    type Item = &'a LodDef;
    type IntoIter = std::slice::Iter<'a, LodDef>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// `Auto(..)` as a file writes it with arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
enum AutoRead {
    Auto {
        #[serde(default = "one")]
        pixels: f32,
        #[serde(default)]
        cull: Option<f32>,
        #[serde(default)]
        impostor: Option<String>,
    },
}

#[derive(Deserialize)]
enum AutoName {
    Auto,
}

impl LodChain {
    /// The field's own text. (Which of the two it is, a list or a name, is not
    /// something serde can ask RON and keep the errors of either.) An error
    /// says the line of the text it is at.
    fn parse(text: &str) -> Result<LodChain, (String, usize)> {
        use ron::extensions::Extensions;
        // Whatever the file enables for itself, the field's text still reads.
        let options = ron::Options::default().with_default_extension(
            Extensions::IMPLICIT_SOME
                | Extensions::UNWRAP_NEWTYPES
                | Extensions::UNWRAP_VARIANT_NEWTYPES,
        );
        // (`RawValue::trim` also drops the comments around it.)
        if text.starts_with('[') {
            return options
                .from_str(text)
                .map(LodChain::Levels)
                .map_err(|e| (format!("lod: {}", e.code), e.span.start.line));
        }
        if let Ok(AutoName::Auto) = options.from_str(text) {
            return Ok(LodChain::Auto(AutoLod::default()));
        }
        let AutoRead::Auto {
            pixels,
            cull,
            impostor,
        } = options.from_str(text).map_err(|e| {
            let said = format!(
                "lod: expected a list of levels, `Auto` or `Auto(..)`: {}",
                e.code
            );
            (said, e.span.start.line)
        })?;
        Ok(LodChain::Auto(AutoLod {
            pixels,
            cull,
            impostor,
        }))
    }
}

impl<'de> Deserialize<'de> for LodChain {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <Box<ron::value::RawValue>>::deserialize(d)?;
        let (whole, own) = (text.get_ron(), text.trim().get_ron());
        LodChain::parse(own).map_err(|(said, line)| {
            // The file's position of this error is the end of the field:
            // count the lines from the bad one to there.
            let before = own.as_ptr() as usize - whole.as_ptr() as usize;
            let lines = |s: &str| s.bytes().filter(|&b| b == b'\n').count();
            let bad = lines(&whole[..before]) + line.saturating_sub(1);
            let up = lines(whole).saturating_sub(bad);
            serde::de::Error::custom(format!("{said}{LINES_UP}{up}"))
        })
    }
}

/// Between a `lod` error and how many lines above its file position it is.
const LINES_UP: &str = " #lines-up ";

/// A file's parse error at the line of the bad `lod` level, not at the end of
/// the field.
pub(crate) fn at_the_lods_line(mut e: ron::error::SpannedError) -> ron::error::SpannedError {
    if let ron::Error::Message(m) = &e.code
        && let Some((said, up)) = m.rsplit_once(LINES_UP)
        && let Ok(up) = up.parse::<usize>()
    {
        let said = said.to_string();
        if up > 0 {
            let line = e.span.end.line.saturating_sub(up);
            e.span.start = ron::error::Position { line, col: 1 };
            e.span.end = e.span.start;
        }
        e.code = ron::Error::Message(said);
    }
    e
}

impl Serialize for LodChain {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStructVariant;
        let auto = match self {
            LodChain::Levels(levels) => return levels.serialize(s),
            LodChain::Auto(auto) => auto,
        };
        if *auto == AutoLod::default() {
            return s.serialize_unit_variant("LodChain", 1, "Auto");
        }
        let mut v = s.serialize_struct_variant("LodChain", 1, "Auto", 3)?;
        if auto.pixels != 1.0 {
            v.serialize_field("pixels", &auto.pixels)?;
        }
        if auto.cull.is_some() {
            v.serialize_field("cull", &auto.cull)?;
        }
        if let Some(impostor) = &auto.impostor {
            v.serialize_field("impostor", &Some(impostor))?;
        }
        v.end()
    }
}

/// What a resolved item says about how it is built (`DrawItem::art`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtItem {
    /// `static`, inherited.
    pub fixed: bool,
    /// Inherited; the platform variant's wins.
    pub merge: MergeDef,
    /// `None` when the variant says `Off`.
    pub decal: Option<DecalDef>,
    /// The variant says `Burn`.
    pub burn: bool,
    /// `paint/<scene>/<entity>`; `None` when the variant's `masks` is false.
    pub paint: Option<String>,
    pub auto_masks: Vec<AutoMask>,
    /// Its density already multiplied by the variant's.
    pub foliage: Option<FoliageDef>,
    /// On the proxy's root only.
    pub proxy: Option<ProxyDef>,
    /// Item index of the root this item is under (itself for the root).
    pub proxy_root: Option<u32>,
    /// A cell's own size under a proxy, metres: what is inside it, turned as
    /// the cell is, is no outside of the building.
    pub room: Option<[f32; 3]>,
    /// Item index of the run entity this piece came from.
    pub run: Option<u32>,
    pub kit: Option<KitRef>,
}

/// Does the instance's change use a field of this module?
pub(crate) fn uses_override(o: &Override) -> bool {
    o.fixed.is_some()
        || o.merge.is_some()
        || o.decal.is_some()
        || o.paint.is_some()
        || matches!(&o.model, Some(Swap::Replace(m))
            if matches!(m.lod, LodChain::Auto(_)) || !m.palette_tint.is_empty())
        || !o.palette_tint.is_empty()
        || o.added.iter().any(uses)
}

/// Does it, or something under it, use a field that v18 added?
pub fn uses(e: &Entity) -> bool {
    e.vis.as_ref().is_some_and(VisComponent::is_v18)
        || e.fixed.is_some()
        || e.merge.is_some()
        || e.proxy.is_some()
        || e.decal.is_some()
        || e.paint.is_some()
        || !e.auto_masks.is_empty()
        || e.kit.is_some()
        || e.run.is_some()
        || e.loosen.is_some()
        || e.foliage.is_some()
        || e.ground.is_some()
        || e.model
            .as_ref()
            .is_some_and(|m| matches!(m.lod, LodChain::Auto(_)) || !m.palette_tint.is_empty())
        || e.platforms.uses_art()
        || e.prefab
            .iter()
            .flat_map(|i| &i.overrides)
            .any(uses_override)
        || e.children.iter().any(uses)
}

/// The block that holds the points of the entity's `run`: the bake reads it,
/// not the game, so it does not keep the entity from being `static`.
fn holds_run_points(e: &Entity, block: &crate::PropsComponent) -> bool {
    e.run
        .as_ref()
        .is_some_and(|run| matches!(block.get(&run.points), Some(crate::PropValue::Vec3s(_))))
}

/// What `static` may not be said of: what of it moves or is the game's.
pub(crate) fn moving(e: &Entity) -> Vec<&'static str> {
    let platforms_show = e.platforms.any_visible();
    [
        (e.model.as_ref().is_some_and(|m| m.anim.is_some()), "`anim`"),
        (e.anim_graph.is_some(), "`anim_graph`"),
        (e.character.is_some(), "`character`"),
        (e.blocks().any(|b| !holds_run_points(e, b)), "`props`"),
        (platforms_show, "`platforms` with `visible`"),
    ]
    .into_iter()
    .filter_map(|(is, what)| is.then_some(what))
    .collect()
}

/// What is wrong with the entity's own fields of this module, without any
/// geometry. Each message starts with the entity's name. What hangs on its
/// ancestors (`static` inherited, a proxy in a proxy, foliage in a room) is
/// the resolve's to say.
pub fn problems(e: &Entity, lib: &Library) -> Vec<String> {
    problems_at(e, lib, &e.name)
}

/// [`problems`], of an entity whose name path is `name`.
pub(crate) fn problems_at(e: &Entity, lib: &Library, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut say = |what: String| out.push(format!("{name}: {what}"));
    // A positive, finite number.
    let positive = |v: f32| v.is_finite() && v > 0.0;
    // Zero or more.
    let limit = |v: f32| v.is_finite() && v >= 0.0;

    if e.fixed == Some(true) {
        for what in moving(e) {
            say(format!("`static` with {what}"));
        }
    }
    if e.proxy.is_some() && e.fixed == Some(false) {
        say("`proxy` on an entity that is not `static`".into());
    }
    match &e.proxy {
        Some(ProxyDef::At(d)) if !positive(*d) => {
            say(format!("`proxy` distance {d} is not above 0"))
        }
        Some(ProxyDef::Model(path, d)) => {
            if path.is_empty() {
                say("`proxy` names no model".into());
            }
            if !positive(*d) {
                say(format!("`proxy` distance {d} is not above 0"));
            }
        }
        _ => {}
    }

    if let Some(d) = &e.decal {
        if e.model.is_some() {
            say("`decal` with a `model` on the same entity".into());
        }
        if !lib.materials.contains_key(&d.material) {
            say(format!("`decal`: unknown material `{}`", d.material));
        }
        if !d.size.iter().all(|v| positive(*v)) {
            say(format!("`decal` size {:?} has a side not above 0", d.size));
        }
        if !(1.0..=90.0).contains(&d.angle) {
            say(format!("`decal` angle {} is outside 1..=90", d.angle));
        }
        if !limit(d.fade) {
            say(format!("`decal` fade {} is below 0", d.fade));
        }
        if let Some([u0, v0, u1, v1]) = d.rect
            && !(0.0 <= u0 && u0 < u1 && u1 <= 1.0 && 0.0 <= v0 && v0 < v1 && v1 <= 1.0)
        {
            say(format!(
                "`decal` rect {:?} is not (u0, v0, u1, v1) inside the texture",
                [u0, v0, u1, v1]
            ));
        }
    }

    if let Some(path) = &e.paint {
        if e.model.is_none() {
            say("`paint` on an entity with no `model`".into());
        }
        if path.is_empty() {
            say("`paint` names no file".into());
        } else if path.ends_with(".tpnt") {
            say(format!("`paint` is written without `.tpnt`: `{path}`"));
        } else if !["paint/", "assets/"].iter().any(|d| path.starts_with(d)) {
            say(format!(
                "`paint` is not under `paint/` or `assets/`, which the bake watches: `{path}`"
            ));
        }
    }
    if !e.auto_masks.is_empty() && e.model.is_none() {
        say(match e.run {
            Some(_) => "`auto_masks` on a run's entity: its pieces take none".into(),
            None => "`auto_masks` on an entity with no `model` does nothing: it is not handed \
                     to what is under it"
                .into(),
        });
    }
    for m in &e.auto_masks {
        let (numbers, strength) = match *m {
            AutoMask::Ground {
                height, strength, ..
            } => (
                (!limit(height)).then_some(("Ground height", height)),
                strength,
            ),
            AutoMask::Occlusion {
                distance, strength, ..
            } => (
                (!positive(distance)).then_some(("Occlusion distance", distance)),
                strength,
            ),
            AutoMask::Wet {
                below, strength, ..
            } => (
                (!below.is_finite()).then_some(("Wet below", below)),
                strength,
            ),
            AutoMask::Moss {
                up,
                north,
                strength,
                ..
            } => (
                [("Moss up", up), ("Moss north", north)]
                    .into_iter()
                    .find(|(_, v)| !(-1.0..=1.0).contains(v)),
                strength,
            ),
        };
        if let Some((what, v)) = numbers {
            say(format!("`auto_masks`: {what} {v} is out of range"));
        }
        if !(0.0..=1.0).contains(&strength) {
            say(format!(
                "`auto_masks`: strength {strength} is outside 0..=1"
            ));
        }
    }

    if let Some(k) = &e.kit
        && (k.kit.is_empty() || k.part.is_empty())
    {
        say("`kit` needs a `kit` and a `part`".into());
    }
    if let Some(run) = &e.run {
        if run.kit.is_empty() || run.name.is_empty() {
            say("`run` needs a `kit` and a `name`".into());
        }
        let prop = e
            .blocks()
            .flat_map(|b| &b.fields)
            .find(|f| f.key == run.points);
        match prop.map(|f| &f.value) {
            None => say(format!(
                "`run` follows the prop `{}`, which it has not",
                run.points
            )),
            Some(PropValue::Vec3s(_)) => {}
            Some(_) => say(format!(
                "`run` follows the prop `{}`, which is not Vec3s",
                run.points
            )),
        }
    }
    if let Some(l) = &e.loosen {
        for (what, v) in [("turn", l.turn), ("offset", l.offset), ("scale", l.scale)] {
            if !limit(v) {
                say(format!("`loosen` {what} {v} is not 0 or above"));
            }
        }
    }

    if let Some(f) = &e.foliage {
        if f.rules.is_empty() {
            say("`foliage` names no rules".into());
        }
        if !limit(f.density) {
            say(format!("`foliage` density {} is below 0", f.density));
        }
        let size: &[f32] = match &f.area {
            FoliageArea::Box(size) => size,
            FoliageArea::Map { size, .. } => size,
            FoliageArea::Mesh(_) => &[],
        };
        if !size.iter().all(|v| positive(*v)) {
            say(format!("`foliage` area {size:?} has a side not above 0"));
        }
        if let Some(path) = &f.paint {
            if path.is_empty() {
                say("`foliage` `paint` names no file".into());
            } else if path.ends_with(".ron") {
                say(format!(
                    "`foliage` `paint` is written without `.plants.ron`: `{path}`"
                ));
            } else if !["paint/", "assets/"].iter().any(|d| path.starts_with(d)) {
                say(format!(
                    "`foliage` `paint` is not under `paint/` or `assets/`, which the bake \
                     watches: `{path}`"
                ));
            }
        }
    }
    if e.ground.as_ref().is_some_and(String::is_empty) {
        say("`ground` names no ground".into());
    }

    if let Some(LodChain::Auto(a)) = e.model.as_ref().map(|m| &m.lod) {
        if !positive(a.pixels) {
            say(format!("`lod` pixels {} is not above 0", a.pixels));
        }
        if let Some(cull) = a.cull.filter(|c| !positive(*c)) {
            say(format!("`lod` cull {cull} is not above 0"));
        }
    }
    for (key, v) in e.platforms.named() {
        if let Some(f) = v.foliage.filter(|f| !limit(*f)) {
            say(format!("`platforms.{key}.foliage` {f} is below 0"));
        }
    }
    out
}

impl crate::Entity {
    /// Name `path` as the paint of the drawn item `item` (issue #372), where
    /// this entity (`own`, its name path) is what the scene writes: its own
    /// `paint:`, or, for an instance, its override of that part of the prefab
    /// (in `lib`), which the draw names under the prefab's root
    /// (`cottage-1/cottage/shell`) and the override without it (`shell`).
    pub fn set_paint(
        &mut self,
        own: &str,
        item: &str,
        path: &str,
        lib: &Library,
    ) -> Result<(), String> {
        if item == own {
            self.paint = Some(path.to_string());
            return Ok(());
        }
        let part = (item.strip_prefix(own))
            .and_then(|rest| rest.strip_prefix('/'))
            .ok_or_else(|| format!("`{item}` is no part of `{own}`"))?;
        let Some(instance) = &mut self.prefab else {
            return Err(format!(
                "`{item}` is not written in the scene: add `paint: Some(\"{path}\")` where it is"
            ));
        };
        let (root, _) = lib.expand(instance)?;
        let target = match part.strip_prefix(root.name.as_str()) {
            Some("") => "",
            Some(rest) => rest.strip_prefix('/').unwrap_or(part),
            None => part,
        };
        // (A part of a prefab inside this one is not this one's.)
        if crate::prefab::find_by_name_path_ref(&root, target).is_none() {
            return Err(format!(
                "`{item}` is not a part `{}` writes: add `paint: Some(\"{path}\")` in the prefab \
                 that writes it",
                instance.path
            ));
        }
        match instance.overrides.iter_mut().find(|o| o.target == target) {
            Some(o) => o.paint = Some(path.to_string()),
            None => instance.overrides.push(crate::Override {
                target: target.to_string(),
                paint: Some(path.to_string()),
                ..crate::Override::default()
            }),
        }
        Ok(())
    }
}

impl crate::Scene {
    /// Every `paint:` line written in the scene, on entities and on their
    /// prefab overrides, with the entity's index path.
    pub fn paint_lines(&self) -> Vec<(Vec<usize>, &str)> {
        fn walk<'a>(
            entities: &'a [crate::Entity],
            at: &mut Vec<usize>,
            out: &mut Vec<(Vec<usize>, &'a str)>,
        ) {
            for (i, e) in entities.iter().enumerate() {
                at.push(i);
                let overrides = e.prefab.iter().flat_map(|p| &p.overrides);
                for path in e
                    .paint
                    .iter()
                    .chain(overrides.filter_map(|o| o.paint.as_ref()))
                {
                    out.push((at.clone(), path.as_str()));
                }
                walk(&e.children, at, out);
                at.pop();
            }
        }
        let mut out = Vec::new();
        walk(&self.entities, &mut Vec::new(), &mut out);
        out
    }
}
