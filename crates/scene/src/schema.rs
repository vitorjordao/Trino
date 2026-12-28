//! What a project's `props` hold (issue #175, ADR 0092):
//! `assets/props.schema.ron` lists each `kind` with its fields.
//!
//! ```ron
//! (
//!     version: 1,
//!     kinds: [
//!         (kind: "patrol", help: "Walks to and fro.", fields: [
//!             (key: "speed", default: F32(1.1), min: 0.0, max: 6.0, unit: "m/s"),
//!             (key: "sight", default: F32(4.0), min: 0.5, unit: "m", gizmo: Sphere),
//!             (key: "path", default: Vec3s([]), gizmo: Path, help: "Where it walks"),
//!         ]),
//!         (kind: "zone", fields: [
//!             (key: "size", default: Vec3((2.0, 2.0, 2.0)), min: 0.0,
//!              gizmo: Box(offset: "center", color: (255, 120, 60), label: "Pushes")),
//!             (key: "center", default: Vec3((0.0, 1.0, 0.0))),
//!         ]),
//!     ],
//! )
//! ```
//!
//! A field's type is its default's: the notation is the one scenes use
//! ([`PropValue`]). With the file, `scene check`, the bake and `scene export`
//! refuse an unknown kind or key, another type and a number out of range, and
//! the editor has fields and gizmos for them. The runtime never sees it: the
//! default is what the editor writes for a new field, not a value the bake
//! fills in.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use trino_core::PropKind;

use crate::anim::{bare, bare_ser};
use crate::prefab::{Prefab, find_by_name_path_ref};
use crate::props::PropType;
use crate::{Entity, PropField, PropValue, PropsComponent};

pub const PROPS_SCHEMA_FILE: &str = "assets/props.schema.ron";
pub const PROPS_SCHEMA_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PropsSchema {
    pub version: u32,
    pub kinds: Vec<KindSchema>,
}

/// One `kind` of props.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KindSchema {
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    #[serde(default)]
    pub fields: Vec<FieldSchema>,
}

/// One field of a kind.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FieldSchema {
    pub key: String,
    /// The field's type, and the value the editor gives a new one.
    pub default: PropValue,
    /// Least and greatest value of a number, of each part of a vector and of
    /// each element of a list.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub min: Option<f64>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub max: Option<f64>,
    /// `m`, `s`, `m/s`: for people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub gizmo: Option<PropGizmo>,
}

/// How the Scene view shows a field of the selected entity (ADR 0102), and
/// what its Shape tool drags: `gizmo: Sphere`, or with options
/// `gizmo: Box(offset: "center", color: (255, 120, 60), label: "Pushes")`.
///
/// It moves and turns with its entity. Lengths are the world's: the entity's
/// scale does not change them unless `scaled` says so. What is the same for
/// every entity is written here; what is not is another field of the block,
/// named by its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropGizmo {
    pub shape: GizmoShape,
    /// The key of the `Vec3` that says where its center is from the entity.
    pub offset: Option<String>,
    /// It takes the entity's scale, as a collider does.
    pub scaled: bool,
    pub color: Option<[u8; 3]>,
    /// Which way it goes: along a `Path`, to a `Point`, out of a `Sphere` or
    /// a `Box` along the entity's +Z.
    pub arrow: bool,
    /// Shown beside it, instead of the field's key.
    pub label: String,
    /// A `Path` goes on from its last point to the first (ADR 0108).
    pub closed: GizmoSwitch,
    /// A `Path` is the smooth curve through its points, not straight lines.
    pub smooth: GizmoSwitch,
}

/// A yes or no of a gizmo: the same for every entity (`closed: true`), or
/// what a `Bool` field of the block says, named by its key (`closed: "loop"`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(
    untagged,
    expecting = "expected true, false or the key of a Bool field"
)]
pub enum GizmoSwitch {
    Always(bool),
    Field(String),
}

impl Default for GizmoSwitch {
    fn default() -> Self {
        GizmoSwitch::Always(false)
    }
}

impl GizmoSwitch {
    /// What it is for an entity with this block: no when the block lacks the
    /// field, which is what a game reads.
    pub fn of(&self, block: &[PropField]) -> bool {
        match self {
            GizmoSwitch::Always(on) => *on,
            GizmoSwitch::Field(key) => block
                .iter()
                .any(|f| f.key == *key && f.value == PropValue::Bool(true)),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoShape {
    /// An `F32`: a radius around the entity.
    Sphere,
    /// A `Vec3`: the full size of a box centered on the entity.
    Box,
    /// A `Vec3`: a place, from the entity.
    Point,
    /// A `Vec3s`: places joined in order, from the entity.
    Path,
}

impl GizmoShape {
    /// The type of field it can show.
    pub fn ty(self) -> PropType {
        let (kind, list) = match self {
            GizmoShape::Sphere => (PropKind::F32, false),
            GizmoShape::Box | GizmoShape::Point => (PropKind::Vec3, false),
            GizmoShape::Path => (PropKind::Vec3, true),
        };
        PropType { kind, list }
    }
}

impl From<GizmoShape> for PropGizmo {
    fn from(shape: GizmoShape) -> Self {
        PropGizmo {
            shape,
            offset: None,
            scaled: false,
            color: None,
            arrow: false,
            label: String::new(),
            closed: GizmoSwitch::default(),
            smooth: GizmoSwitch::default(),
        }
    }
}

/// The options of a [`PropGizmo`], as they are written.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct GizmoOptions {
    #[serde(deserialize_with = "bare")]
    offset: Option<String>,
    scaled: bool,
    #[serde(deserialize_with = "bare")]
    color: Option<[u8; 3]>,
    arrow: bool,
    label: String,
    #[serde(deserialize_with = "bare")]
    closed: Option<GizmoSwitch>,
    #[serde(deserialize_with = "bare")]
    smooth: Option<GizmoSwitch>,
}

/// A [`GizmoShape`] with its options.
#[derive(Deserialize)]
enum WithOptions {
    Sphere(GizmoOptions),
    Box(GizmoOptions),
    Point(GizmoOptions),
    Path(GizmoOptions),
}

impl PropGizmo {
    fn parse(text: &str) -> Result<Self, String> {
        // (An enum's variant is written with its options or without, never
        // both: the shape alone is another type.)
        if let Ok(shape) = ron::from_str::<GizmoShape>(text) {
            return Ok(shape.into());
        }
        let (shape, o) = match ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::UNWRAP_VARIANT_NEWTYPES)
            .from_str(text)
            .map_err(|e| format!("gizmo: {}", e.code))?
        {
            WithOptions::Sphere(o) => (GizmoShape::Sphere, o),
            WithOptions::Box(o) => (GizmoShape::Box, o),
            WithOptions::Point(o) => (GizmoShape::Point, o),
            WithOptions::Path(o) => (GizmoShape::Path, o),
        };
        if shape != GizmoShape::Path && (o.closed.is_some() || o.smooth.is_some()) {
            return Err(format!(
                "gizmo: `closed` and `smooth` are a Path's, not a {shape:?}'s"
            ));
        }
        Ok(PropGizmo {
            shape,
            offset: o.offset,
            scaled: o.scaled,
            color: o.color,
            arrow: o.arrow,
            label: o.label,
            closed: o.closed.unwrap_or_default(),
            smooth: o.smooth.unwrap_or_default(),
        })
    }
}

impl<'de> Deserialize<'de> for PropGizmo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <Box<ron::value::RawValue>>::deserialize(d)?;
        PropGizmo::parse(text.get_ron()).map_err(serde::de::Error::custom)
    }
}

impl Serialize for PropGizmo {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStructVariant;
        if *self == PropGizmo::from(self.shape) {
            return self.shape.serialize(s);
        }
        let name = match self.shape {
            GizmoShape::Sphere => "Sphere",
            GizmoShape::Box => "Box",
            GizmoShape::Point => "Point",
            GizmoShape::Path => "Path",
        };
        let mut v = s.serialize_struct_variant("PropGizmo", self.shape as u32, name, 7)?;
        if let Some(offset) = &self.offset {
            v.serialize_field("offset", offset)?;
        }
        if self.scaled {
            v.serialize_field("scaled", &true)?;
        }
        if let Some(color) = &self.color {
            v.serialize_field("color", color)?;
        }
        if self.arrow {
            v.serialize_field("arrow", &true)?;
        }
        if !self.label.is_empty() {
            v.serialize_field("label", &self.label)?;
        }
        for (name, on) in [("closed", &self.closed), ("smooth", &self.smooth)] {
            if *on != GizmoSwitch::default() {
                v.serialize_field(name, on)?;
            }
        }
        v.end()
    }
}

/// The numbers a value holds, as (value, is an `f32`).
fn numbers(v: &PropValue) -> Vec<(f64, bool)> {
    let f = |x: &f32| (f64::from(*x), true);
    let i = |x: &i32| (f64::from(*x), false);
    match v {
        PropValue::I32(x) => vec![i(x)],
        PropValue::F32(x) => vec![f(x)],
        PropValue::Vec2(x) => x.iter().map(f).collect(),
        PropValue::Vec3(x) => x.iter().map(f).collect(),
        PropValue::I32s(x) => x.iter().map(i).collect(),
        PropValue::F32s(x) => x.iter().map(f).collect(),
        PropValue::Vec2s(x) => x.iter().flatten().map(f).collect(),
        PropValue::Vec3s(x) => x.iter().flatten().map(f).collect(),
        _ => Vec::new(),
    }
}

impl FieldSchema {
    pub fn ty(&self) -> PropType {
        self.default.ty()
    }

    /// `0.5 to 8 m`, `at least 0 s`; `None` with no limit.
    pub fn range_text(&self) -> Option<String> {
        let text = match (self.min, self.max) {
            (Some(a), Some(b)) => format!("{a} to {b}"),
            (Some(a), None) => format!("at least {a}"),
            (None, Some(b)) => format!("at most {b}"),
            (None, None) => return None,
        };
        Some(self.with_unit(text))
    }

    fn with_unit(&self, mut text: String) -> String {
        if !self.unit.is_empty() {
            text.push(' ');
            text.push_str(&self.unit);
        }
        text
    }

    /// Is `n` between the limits? An `f32` is compared with the limits as
    /// `f32`s: 0.1 in a scene is the 0.1 of the schema.
    fn holds(&self, (n, single): (f64, bool)) -> bool {
        let limit = |l: f64| if single { f64::from(l as f32) } else { l };
        self.min.is_none_or(|l| n >= limit(l)) && self.max.is_none_or(|l| n <= limit(l))
    }

    /// The first number of `v` out of range, in words.
    pub fn range_problem(&self, v: &PropValue) -> Option<String> {
        let range = self.range_text()?;
        let (n, single) = numbers(v)
            .into_iter()
            .find(|n| n.0.is_finite() && !self.holds(*n))?;
        let n = if single {
            (n as f32).to_string()
        } else {
            n.to_string()
        };
        Some(format!(
            "{}, out of the schema's range ({range})",
            self.with_unit(n)
        ))
    }
}

impl KindSchema {
    pub fn field(&self, key: &str) -> Option<&FieldSchema> {
        self.fields.iter().find(|f| f.key == key)
    }

    /// Props of this kind with every field at its default.
    pub fn new_props(&self) -> PropsComponent {
        PropsComponent {
            kind: self.kind.clone(),
            fields: self
                .fields
                .iter()
                .map(|f| PropField::new(f.key.clone(), f.default.clone()))
                .collect(),
        }
    }

    /// What is wrong with a field of this kind.
    pub fn check(&self, f: &PropField) -> Option<String> {
        let Some(s) = self.field(&f.key) else {
            return Some(format!(
                "props `{}` is not a field of kind `{}` in {PROPS_SCHEMA_FILE}",
                f.key, self.kind
            ));
        };
        if s.ty() != f.value.ty() {
            return Some(format!(
                "props `{}` is {}, but the schema has it as {} in kind `{}`",
                f.key,
                f.value.ty().label(),
                s.ty().label(),
                self.kind
            ));
        }
        let p = s.range_problem(&f.value)?;
        Some(format!("props `{}` is {p}", f.key))
    }
}

impl PropsSchema {
    /// The project's schema, `None` without the file.
    pub fn load(root: &Path) -> Result<Option<Self>, String> {
        let path = root.join(PROPS_SCHEMA_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::from_ron(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        let s: PropsSchema = ron::from_str(text).map_err(|e| format!("parse error: {e}"))?;
        if s.version != PROPS_SCHEMA_VERSION {
            return Err(format!(
                "props schema version {} (this engine reads {PROPS_SCHEMA_VERSION})",
                s.version
            ));
        }
        let problems = s.problems();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        Ok(s)
    }

    pub fn to_ron(&self) -> String {
        crate::to_ron_pretty(self)
    }

    pub fn kind(&self, kind: &str) -> Option<&KindSchema> {
        self.kinds.iter().find(|k| k.kind == kind)
    }

    /// Does the schema say what type `key` of `kind` has?
    pub fn declares(&self, kind: &str, key: &str) -> bool {
        self.kind(kind).is_some_and(|k| k.field(key).is_some())
    }

    /// What is wrong with the schema itself (empty when nothing).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, k) in self.kinds.iter().enumerate() {
            if self.kinds[..i].iter().any(|o| o.kind == k.kind) {
                out.push(format!("kind `{}` is declared twice", k.kind));
            }
            // The scene's own rules: names, keys twice, finite numbers. (An
            // asset with no default is one to pick.)
            let own = k.new_props().problems();
            let own = own.iter().filter(|p| !p.ends_with("empty asset path"));
            out.extend(own.map(|p| format!("kind `{}`: {p}", k.kind)));
            for f in &k.fields {
                let at = format!("kind `{}`: `{}`", k.kind, f.key);
                let ty = f.ty();
                let number = matches!(
                    ty.kind,
                    PropKind::I32 | PropKind::F32 | PropKind::Vec2 | PropKind::Vec3
                );
                let limits = [f.min, f.max];
                if limits.iter().any(Option::is_some) && !number {
                    out.push(format!("{at} is {}, which has no range", ty.label()));
                } else if limits.iter().flatten().any(|l| !l.is_finite())
                    || matches!(limits, [Some(a), Some(b)] if a > b)
                {
                    out.push(format!("{at}: min and max are not a range"));
                } else if ty.kind == PropKind::I32
                    && limits.iter().flatten().any(|l| l.fract() != 0.0)
                {
                    out.push(format!("{at} is {}: min and max must be whole", ty.label()));
                } else if let Some(p) = f.range_problem(&f.default) {
                    out.push(format!("{at}: its default is {p}"));
                }
                let Some(g) = &f.gizmo else { continue };
                if g.shape.ty() != ty {
                    out.push(format!(
                        "{at} is {}: a {:?} gizmo shows {}",
                        ty.label(),
                        g.shape,
                        g.shape.ty().label()
                    ));
                }
                if let Some(key) = &g.offset {
                    let place = k.field(key).map(FieldSchema::ty);
                    if *key == f.key || place != Some(GizmoShape::Point.ty()) {
                        out.push(format!(
                            "{at}: its gizmo's offset is `{key}`, which is not another \
                             field of the kind with a vec3"
                        ));
                    }
                }
                for (name, on) in [("closed", &g.closed), ("smooth", &g.smooth)] {
                    let GizmoSwitch::Field(key) = on else {
                        continue;
                    };
                    let is = k.field(key).map(FieldSchema::ty);
                    if is.is_none_or(|t| t.kind != PropKind::Bool || t.list) {
                        out.push(format!(
                            "{at}: its gizmo's {name} is `{key}`, which is not a field of the \
                             kind with a bool"
                        ));
                    }
                }
            }
        }
        out
    }

    /// What is wrong with `p` against the schema: an unknown kind or key,
    /// another type, a number out of range. A field left out is not: the game
    /// reads none.
    pub fn check(&self, p: &PropsComponent) -> Vec<String> {
        match self.kind(&p.kind) {
            Some(k) => p.fields.iter().filter_map(|f| k.check(f)).collect(),
            // (An empty kind is an error of its own.)
            None if p.kind.is_empty() => Vec::new(),
            None => vec![format!(
                "props kind `{}` is not in {PROPS_SCHEMA_FILE}",
                p.kind
            )],
        }
    }

    /// [`check`](Self::check) over `e` and everything below it, hidden or
    /// not, each message with the entity's name path (`parent` is what comes
    /// before it). A prefab instance is not expanded: what it gives the parts
    /// of its prefab (from `prefabs`) is checked, the prefab on its own.
    pub fn check_tree(
        &self,
        e: &Entity,
        parent: &str,
        prefabs: &BTreeMap<String, Prefab>,
        out: &mut Vec<String>,
    ) {
        let name = if parent.is_empty() {
            e.name.clone()
        } else {
            format!("{parent}/{}", e.name)
        };
        let own = e.props.iter().flat_map(|p| self.check(p));
        out.extend(own.map(|p| format!("{name}: {p}")));
        if let Some(inst) = &e.prefab
            && let Some(prefab) = prefabs.get(&inst.path)
        {
            for o in &inst.overrides {
                let part = find_by_name_path_ref(&prefab.root, &o.target);
                let kind = part.and_then(|p| self.kind(&p.props.as_ref()?.kind));
                let Some(kind) = kind else { continue };
                // The part's name path, as `resolve` gives it.
                let mut at = format!("{name}/{}", prefab.root.name);
                for below in o.target.split('/').filter(|s| !s.is_empty()) {
                    at = format!("{at}/{below}");
                }
                let wrong = o.props.iter().filter_map(|f| kind.check(f));
                out.extend(wrong.map(|p| format!("{at}: {p}")));
            }
        }
        for c in &e.children {
            self.check_tree(c, &name, prefabs, out);
        }
    }
}
