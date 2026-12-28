//! Typed game data on scene entities (`props`, issue #174, ADR 0053).
//!
//! An entity (and a prefab's) can carry a `kind` and a list of typed fields
//! the game reads at run time: a patrol's speed, a door's target, a vine's
//! length. It is data only: no behaviour. The editor shows and edits it, the
//! bake writes it as the TSCN's props section and `scene export` as a Rust
//! table (the same bytes, [`trino_core::props`] reads both).
//!
//! ```ron
//! props: Some((
//!     kind: "patrol",
//!     fields: [
//!         (key: "speed", value: F32(1.1)),
//!         (key: "end", value: Entity("patrol-end")),
//!         (key: "waits", value: F32s([0.0, 1.5])),
//!     ],
//! )),
//! ```
//!
//! ## Several blocks
//!
//! An entity may have several (issue #325, ADR 0097), in order, a kind more
//! than once, each on or off:
//!
//! ```ron
//! blocks: [
//!     (kind: "mover", fields: [(key: "speed", value: F32(1.5))]),
//!     (kind: "trigger", enabled: false),
//!     (kind: "trigger", fields: [(key: "opens", value: Entity("gate"))]),
//! ],
//! ```
//!
//! One block is written as `props`, as it always was, and several as
//! `blocks`; a file with both has `props` first. [`crate::Entity::blocks`]
//! reads them whichever way they were written.
//!
//! ## Types that need the schema (issue #326, ADR 0098)
//!
//! | In the file | What it is |
//! |---|---|
//! | `Enum("walk")` | one of the field's `options` in the schema |
//! | `Flags(["fire", "ice"])` | any of them |
//! | `Struct([(key: "speed", value: F32(1.0))])` | fields of its own, the schema's `fields` |
//! | `Structs([[(key: ..)], [..]])` | a list of those |
//! | `Block((entity: "gate", nth: 1))` | the second block of the schema's `block` kind of an entity |
//! | `Curve((keys: [(time: 0.0, value: 1.0)]))` | a curve, its keys as in a `.curve.ron` file |
//!
//! The first five are held to `assets/props.schema.ron` ([`crate::schema`]):
//! without it an enumeration has no index to bake.
//!
//! ## Entity references
//!
//! `Entity("...")` is a name path, resolved at bake time to the node's index
//! (`BakedScene::node(i)`, the exported `NODES[i]`):
//!
//! - `"gameplay/patrol-end"`: from the scene root, each name between `/`,
//!   an exact match. A prefab instance's parts continue the path with the
//!   prefab's **root name**: instance `lamp-1` of a prefab whose root is
//!   `lamp` has the parts `lamp-1/lamp` and `lamp-1/lamp/bulb`.
//! - `"./bulb"` (or `"."` for the root itself), only **inside a prefab**:
//!   relative to the root of the prefab instance the entity belongs to, so
//!   one prefab points at its own parts whichever instance it is.
//! - `""`: no target (a reference left unset on purpose).
//!
//! A reference that matches no entity, matches several, names a sprite-only
//! entity (not a scene node), or is relative outside a prefab, is a `scene
//! check` error that names the entity and the field. Platform variants apply:
//! a reference to an entity a platform leaves out is broken **on that
//! platform** (`[n64] ...`).
//!
//! ## Checks
//!
//! `scene check` (through [`crate::resolve`]'s warnings) reports, naming the
//! entity: an empty kind or key, a key written twice, a number that is not
//! finite, a reference as above, and a **wrong type**: a key whose type
//! differs from the same key of the same `kind` on another entity (a game
//! that reads `get_f32("speed")` would see `None` on the `i32` one), or a
//! prefab instance's override that changes a field's type.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trino_core::PropKind;
use trino_core::props::{
    NO_NODE, PROP_LIST, PROPS_DISABLED, PROPS_ENTRY_BYTES, PROPS_FIELD_BYTES, PROPS_HEADER,
    PROPS_MAX_DEPTH, PROPS_MAX_FIELDS, PROPS_MAX_NAME,
};

use crate::curve::{CURVE_VERSION, CurveDef, KeyDef, WrapDef};

/// Longest key or kind, in bytes (the format's limit).
pub const MAX_NAME_BYTES: usize = PROPS_MAX_NAME;
/// Most fields one block may have (the format's limit).
pub const MAX_FIELDS: usize = PROPS_MAX_FIELDS;

/// A block of an entity's props: what the game switches on (`kind`) and its
/// fields.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PropsComponent {
    /// `"patrol"`, `"door"`: what the game switches on. Required.
    pub kind: String,
    /// `false` is baked like the rest and reads as such
    /// (`Props::enabled`): what it means is the game's.
    #[serde(default = "crate::yes", skip_serializing_if = "crate::is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<PropField>,
}

impl Default for PropsComponent {
    fn default() -> Self {
        PropsComponent::new("")
    }
}

/// `door` for the only block of its kind or the first, `door #2` for the
/// second: how messages and tools name a block.
pub fn block_label(kind: &str, nth: usize) -> String {
    match nth {
        0 => kind.to_string(),
        n => format!("{kind} #{}", n + 1),
    }
}

/// Where a message about a block is: the entity, and the block when it has
/// several (`post`, `post [door #2]`).
pub fn at_block(entity: &str, many: bool, kind: &str, nth: usize) -> String {
    match many {
        true => format!("{entity} [{}]", block_label(kind, nth)),
        false => entity.to_string(),
    }
}

/// `blocks` with which of its kind each one is, from 0.
pub fn numbered<'a>(
    blocks: impl Iterator<Item = &'a PropsComponent>,
) -> impl Iterator<Item = (usize, &'a PropsComponent)> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    blocks.map(move |p| {
        let n = seen.entry(p.kind.as_str()).or_default();
        *n += 1;
        (*n - 1, p)
    })
}

/// Most structures one inside another, the outer one counted.
pub const MAX_STRUCT_DEPTH: usize = PROPS_MAX_DEPTH;
/// Most values a `Flags` field can choose from: a bit each.
pub const MAX_FLAGS: usize = 32;

/// One field: a key and a typed value. `R` is how an entity reference is
/// held: the authored name path (`String`) or the baked node index (`u32`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PropField<R = String> {
    pub key: String,
    pub value: PropValue<R>,
}

impl PropField {
    pub fn new(key: impl Into<String>, value: PropValue) -> Self {
        PropField {
            key: key.into(),
            value,
        }
    }

    /// The values it holds, a structure's being those of its fields, each with
    /// the path of its key as messages write it (`stops[1].wait`).
    pub fn leaves(&self) -> Vec<(Cow<'_, str>, &PropValue)> {
        let groups = self.value.groups();
        if groups.is_empty() {
            return vec![(Cow::Borrowed(self.key.as_str()), &self.value)];
        }
        let mut out = Vec::new();
        for (i, group) in groups.iter().enumerate() {
            let at = match self.value {
                PropValue::Structs(_) => format!("{}[{i}]", self.key),
                _ => self.key.clone(),
            };
            let inside = group.iter().flat_map(PropField::leaves);
            out.extend(inside.map(|(k, v)| (Cow::Owned(format!("{at}.{k}")), v)));
        }
        out
    }

    /// Its key and type, then those of the fields of its structures by their
    /// path (`stops.wait`), each once for each structure that has it.
    pub(crate) fn types(&self) -> Vec<(Cow<'_, str>, PropType)> {
        let mut out = vec![(Cow::Borrowed(self.key.as_str()), self.value.ty())];
        for f in self.value.groups().iter().flatten() {
            let inner = f.types().into_iter();
            out.extend(inner.map(|(k, ty)| (Cow::Owned(format!("{}.{k}", self.key)), ty)));
        }
        out
    }
}

/// A field's value. Lists are one variant per element type, so a list of
/// mixed types cannot be written.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum PropValue<R = String> {
    I32(i32),
    F32(f32),
    Bool(bool),
    Text(String),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    /// `(r, g, b, a)`.
    Color([u8; 4]),
    /// An asset's logical path (`models/boar`); the game gets its handle.
    Asset(String),
    /// Another entity: see the module docs for the name path.
    Entity(R),
    /// One of the schema's `options`: by name, and baked its index.
    Enum(R),
    /// Any of the schema's `options`: by name, and baked their indices, a
    /// bit each.
    Flags(Vec<R>),
    /// Fields of its own.
    Struct(Vec<PropField<R>>),
    /// A block of an entity, of the kind the schema says.
    Block(BlockRef<R>),
    Curve(CurveProp),
    I32s(Vec<i32>),
    F32s(Vec<f32>),
    Bools(Vec<bool>),
    Texts(Vec<String>),
    Vec2s(Vec<[f32; 2]>),
    Vec3s(Vec<[f32; 3]>),
    Colors(Vec<[u8; 4]>),
    Assets(Vec<String>),
    Entities(Vec<R>),
    Enums(Vec<R>),
    Structs(Vec<Vec<PropField<R>>>),
    Blocks(Vec<BlockRef<R>>),
}

/// A reference to a block: `(entity: "gate", nth: 1)` is the second of its
/// kind there. Baked, `entity` is the index of the block's entry in the props
/// section and `nth` 0.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct BlockRef<R = String> {
    /// A name path, as in [`PropValue::Entity`].
    pub entity: R,
    #[serde(default, skip_serializing_if = "crate::prefab::is_zero")]
    pub nth: usize,
}

/// A curve written in a field: what a `.curve.ron` file has, but for its
/// version.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct CurveProp {
    #[serde(default, skip_serializing_if = "clamps")]
    pub pre: WrapDef,
    #[serde(default, skip_serializing_if = "clamps")]
    pub post: WrapDef,
    pub keys: Vec<KeyDef>,
}

fn clamps(w: &WrapDef) -> bool {
    *w == WrapDef::Clamp
}

impl CurveProp {
    /// The core's keys, every tangent worked out, or what is wrong
    /// ([`CurveDef::keys`]).
    pub fn keys(&self) -> Result<Vec<trino_core::curve::CurveKey>, String> {
        let def = CurveDef {
            version: CURVE_VERSION,
            pre: self.pre,
            post: self.post,
            keys: self.keys.clone(),
        };
        def.keys()
    }
}

/// A field's type: the element type and whether it is a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PropType {
    pub kind: PropKind,
    pub list: bool,
}

impl PropType {
    /// `f32`, `entity list`: for messages and the editor.
    pub fn label(self) -> String {
        if self.list {
            format!("{} list", self.kind.label())
        } else {
            self.kind.label().to_string()
        }
    }
}

impl<R> PropValue<R> {
    pub fn ty(&self) -> PropType {
        use PropValue::*;
        let (kind, list) = match self {
            I32(_) => (PropKind::I32, false),
            F32(_) => (PropKind::F32, false),
            Bool(_) => (PropKind::Bool, false),
            Text(_) => (PropKind::Str, false),
            Vec2(_) => (PropKind::Vec2, false),
            Vec3(_) => (PropKind::Vec3, false),
            Color(_) => (PropKind::Color, false),
            Asset(_) => (PropKind::Asset, false),
            Entity(_) => (PropKind::Entity, false),
            Enum(_) => (PropKind::Enum, false),
            Flags(_) => (PropKind::Flags, false),
            Struct(_) => (PropKind::Struct, false),
            Block(_) => (PropKind::Block, false),
            Curve(_) => (PropKind::Curve, false),
            I32s(_) => (PropKind::I32, true),
            F32s(_) => (PropKind::F32, true),
            Bools(_) => (PropKind::Bool, true),
            Texts(_) => (PropKind::Str, true),
            Vec2s(_) => (PropKind::Vec2, true),
            Vec3s(_) => (PropKind::Vec3, true),
            Colors(_) => (PropKind::Color, true),
            Assets(_) => (PropKind::Asset, true),
            Entities(_) => (PropKind::Entity, true),
            Enums(_) => (PropKind::Enum, true),
            Structs(_) => (PropKind::Struct, true),
            Blocks(_) => (PropKind::Block, true),
        };
        PropType { kind, list }
    }

    /// The fields of its structures: one group, or a list's.
    pub fn groups(&self) -> &[Vec<PropField<R>>] {
        match self {
            PropValue::Struct(f) => std::slice::from_ref(f),
            PropValue::Structs(l) => l,
            _ => &[],
        }
    }

    /// The asset paths it names (the scene's asset list).
    pub fn assets(&self) -> Vec<&str> {
        match self {
            PropValue::Asset(a) => vec![a.as_str()],
            PropValue::Assets(a) => a.iter().map(String::as_str).collect(),
            _ => {
                let inside = self.groups().iter().flatten();
                inside.flat_map(|f| f.value.assets()).collect()
            }
        }
    }

    /// The entity references it holds: one, a list's, those of the blocks it
    /// points at and of the structures in it.
    pub fn refs(&self) -> Vec<&R> {
        match self {
            PropValue::Entity(r) => vec![r],
            PropValue::Entities(rs) => rs.iter().collect(),
            PropValue::Block(b) => vec![&b.entity],
            PropValue::Blocks(bs) => bs.iter().map(|b| &b.entity).collect(),
            _ => {
                let inside = self.groups().iter().flatten();
                inside.flat_map(|f| f.value.refs()).collect()
            }
        }
    }

    /// Change every entity reference it holds ([`refs`](Self::refs)). `at` is
    /// the value's key; `f` gets the path of each reference's, as messages
    /// write it (`stops[1].to`).
    pub fn each_ref_mut(&mut self, at: &str, f: &mut dyn FnMut(&str, &mut R)) {
        let mut group = |at: &str, fields: &mut Vec<PropField<R>>| {
            for x in fields {
                x.value.each_ref_mut(&format!("{at}.{}", x.key), f);
            }
        };
        match self {
            PropValue::Struct(fields) => group(at, fields),
            PropValue::Structs(l) => {
                let each = l.iter_mut().enumerate();
                each.for_each(|(i, fields)| group(&format!("{at}[{i}]"), fields));
            }
            PropValue::Entity(r) => f(at, r),
            PropValue::Entities(rs) => rs.iter_mut().for_each(|r| f(at, r)),
            PropValue::Block(b) => f(at, &mut b.entity),
            PropValue::Blocks(bs) => bs.iter_mut().for_each(|b| f(at, &mut b.entity)),
            _ => {}
        }
    }

    /// Does the section need a TSCN v18 for it
    /// ([`trino_core::scene::TSCN_TYPES_VERSION`])?
    pub fn is_new_type(&self) -> bool {
        self.ty().kind as u8 >= PropKind::Enum as u8
    }

    /// A number that is NaN or infinite (a scene must bake the same bits on
    /// every target). A structure's fields and a curve's keys say it
    /// themselves.
    fn has_non_finite(&self) -> bool {
        match self {
            PropValue::F32(v) => !v.is_finite(),
            PropValue::Vec2(v) => v.iter().any(|x| !x.is_finite()),
            PropValue::Vec3(v) => v.iter().any(|x| !x.is_finite()),
            PropValue::F32s(v) => v.iter().any(|x| !x.is_finite()),
            PropValue::Vec2s(v) => v.iter().flatten().any(|x| !x.is_finite()),
            PropValue::Vec3s(v) => v.iter().flatten().any(|x| !x.is_finite()),
            _ => false,
        }
    }
}

/// What stands for a name of the file in the baked value: an entity's node, a
/// block's entry, an option's index.
pub(crate) enum Name<'a> {
    Entity(&'a str),
    Block(&'a BlockRef),
    Option(&'a str),
}

impl PropValue {
    /// The value as the section has it, `link` giving a number for each name.
    /// `at` is the value's key and `schema` its field, the ones of what is
    /// inside a structure worked out from them.
    pub(crate) fn bake(
        &self,
        at: &str,
        schema: Option<&crate::schema::FieldSchema>,
        link: &mut dyn FnMut(&str, Option<&crate::schema::FieldSchema>, Name) -> u32,
    ) -> PropValue<u32> {
        use PropValue::*;
        let mut block = |b: &BlockRef| BlockRef {
            entity: link(at, schema, Name::Block(b)),
            nth: 0,
        };
        match self {
            Block(b) => return Block(block(b)),
            Blocks(bs) => return Blocks(bs.iter().map(block).collect()),
            _ => {}
        }
        let mut group = |at: &str, fields: &[PropField]| -> Vec<PropField<u32>> {
            let inside = |f: &PropField| PropField {
                key: f.key.clone(),
                value: f.value.bake(
                    &format!("{at}.{}", f.key),
                    schema.and_then(|s| s.field(&f.key)),
                    link,
                ),
            };
            fields.iter().map(inside).collect()
        };
        match self {
            Struct(f) => return Struct(group(at, f)),
            Structs(l) => {
                let each = l.iter().enumerate();
                return Structs(each.map(|(i, f)| group(&format!("{at}[{i}]"), f)).collect());
            }
            _ => {}
        }
        let mut entity = |r: &String| link(at, schema, Name::Entity(r));
        match self {
            Entity(r) => return Entity(entity(r)),
            Entities(rs) => return Entities(rs.iter().map(entity).collect()),
            _ => {}
        }
        let mut option = |r: &String| link(at, schema, Name::Option(r));
        match self {
            Enum(r) => Enum(option(r)),
            Enums(rs) => Enums(rs.iter().map(option).collect()),
            // (One the schema does not have is said, and is not on.)
            Flags(rs) => Flags(rs.iter().map(option).filter(|i| *i != NO_NODE).collect()),
            I32(v) => I32(*v),
            F32(v) => F32(*v),
            Bool(v) => Bool(*v),
            Text(v) => Text(v.clone()),
            Vec2(v) => Vec2(*v),
            Vec3(v) => Vec3(*v),
            Color(v) => Color(*v),
            Asset(v) => Asset(v.clone()),
            Curve(v) => Curve(v.clone()),
            I32s(v) => I32s(v.clone()),
            F32s(v) => F32s(v.clone()),
            Bools(v) => Bools(v.clone()),
            Texts(v) => Texts(v.clone()),
            Vec2s(v) => Vec2s(v.clone()),
            Vec3s(v) => Vec3s(v.clone()),
            Colors(v) => Colors(v.clone()),
            Assets(v) => Assets(v.clone()),
            Entity(_) | Entities(_) | Struct(_) | Structs(_) | Block(_) | Blocks(_) => {
                unreachable!("returned above")
            }
        }
    }
}

/// Not a mistake in a schema's default: the asset is one to pick.
pub(crate) const NO_ASSET: &str = "names an empty asset path";

/// [`PropsComponent::problems`] of the fields of a block (`at` empty) or of
/// the structure at the key `at`, `depth` structures deep.
pub(crate) fn field_problems(fields: &[PropField], at: &str, depth: usize, out: &mut Vec<String>) {
    let whose = if at.is_empty() {
        "props".to_string()
    } else {
        format!("props `{at}`")
    };
    if depth > MAX_STRUCT_DEPTH {
        out.push(format!(
            "{whose} is over {MAX_STRUCT_DEPTH} structures one inside another"
        ));
        return;
    }
    if fields.len() > MAX_FIELDS {
        let of = if at.is_empty() {
            "a block"
        } else {
            "a structure"
        };
        out.push(format!(
            "{whose} has {} fields, more than the {MAX_FIELDS} {of} may have",
            fields.len()
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for f in fields {
        if f.key.is_empty() {
            out.push(format!("{whose} has a field with an empty key"));
        } else if f.key.len() > MAX_NAME_BYTES {
            out.push(format!(
                "props key `{}...` is over {MAX_NAME_BYTES} bytes",
                f.key.chars().take(16).collect::<String>()
            ));
        }
        if seen.contains(&f.key.as_str()) {
            out.push(format!("{whose} has the key `{}` twice", f.key));
        }
        seen.push(&f.key);
        let key = if at.is_empty() {
            f.key.clone()
        } else {
            format!("{at}.{}", f.key)
        };
        if f.value.has_non_finite() {
            out.push(format!(
                "props `{key}` is not a finite number (NaN or infinity)"
            ));
        }
        match &f.value {
            PropValue::Struct(g) => field_problems(g, &key, depth + 1, out),
            PropValue::Structs(l) => {
                for (i, g) in l.iter().enumerate() {
                    field_problems(g, &format!("{key}[{i}]"), depth + 1, out);
                }
            }
            PropValue::Curve(c) => {
                if let Err(e) = c.keys() {
                    out.push(format!("props `{key}`: {e}"));
                }
            }
            v if v.assets().iter().any(|a| a.is_empty()) => {
                out.push(format!("props `{key}` {NO_ASSET}"));
            }
            _ => {}
        }
    }
}

impl PropsComponent {
    pub fn new(kind: impl Into<String>) -> Self {
        PropsComponent {
            kind: kind.into(),
            enabled: true,
            fields: Vec::new(),
        }
    }

    /// Builder: one more field.
    pub fn with(mut self, key: impl Into<String>, value: PropValue) -> Self {
        self.fields.push(PropField::new(key, value));
        self
    }

    pub fn get(&self, key: &str) -> Option<&PropValue> {
        self.fields.iter().find(|f| f.key == key).map(|f| &f.value)
    }

    /// What is wrong with it by itself (no scene needed): an empty or long
    /// kind or key, a key twice, a number that is not finite, an empty
    /// asset path. Each message starts with the field, for the caller to
    /// put the entity before it.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.kind.is_empty() {
            out.push("props need a kind".to_string());
        }
        if self.kind.len() > MAX_NAME_BYTES {
            out.push(format!("props kind is over {MAX_NAME_BYTES} bytes"));
        }
        field_problems(&self.fields, "", 0, &mut out);
        out
    }
}

/// The fields an entity's file gives a block: all of them, or the ones an
/// instance changes in a part of its prefab.
pub(crate) enum Given<'a> {
    Block(&'a PropsComponent),
    Changes(&'a str, Vec<&'a PropField>),
}

/// What the file of `e` gives blocks: its own, then those of the parts of its
/// prefab and of what the instance adds, each with where a message about it is
/// (`name` is `e`'s name path). Not of what is below `e`, nor of what the
/// prefab has.
pub(crate) fn each_given(
    e: &crate::Entity,
    name: &str,
    prefabs: &BTreeMap<String, crate::Prefab>,
    f: &mut dyn FnMut(&str, Given),
) {
    let many = e.blocks().count() > 1;
    for (nth, block) in numbered(e.blocks()) {
        f(&at_block(name, many, &block.kind, nth), Given::Block(block));
    }
    let instance = e.prefab.as_ref();
    let Some((inst, prefab)) = instance.and_then(|i| Some((i, prefabs.get(&i.path)?))) else {
        return;
    };
    for o in &inst.overrides {
        let Some(part) = crate::prefab::find_by_name_path_ref(&prefab.root, &o.target) else {
            continue;
        };
        let at = crate::prefab::part_path(name, &prefab.root.name, &o.target);
        let many = part.blocks().count() > 1;
        for (i, (nth, block)) in numbered(part.blocks()).enumerate() {
            let at = at_block(&at, many, &block.kind, nth);
            let changes = o.fields_of(i == 0, &block.kind, nth).collect();
            f(&at, Given::Changes(&block.kind, changes));
        }
    }
    for (at, added) in inst.added_at(name, &prefab.root.name) {
        tree_given(added, &at, prefabs, f);
    }
}

/// [`each_given`] of `e`, below `parent`, and of everything below it.
fn tree_given(
    e: &crate::Entity,
    parent: &str,
    prefabs: &BTreeMap<String, crate::Prefab>,
    f: &mut dyn FnMut(&str, Given),
) {
    let name = format!("{parent}/{}", e.name);
    each_given(e, &name, prefabs, f);
    for c in &e.children {
        tree_given(c, &name, prefabs, f);
    }
}

/// What a name needs that a project with no schema does not have.
pub(crate) fn needs_schema(key: &str) -> String {
    let file = crate::schema::PROPS_SCHEMA_FILE;
    format!("props `{key}` needs {file}, which says what it can be")
}

/// Everything wrong with the blocks in the file of `e`, its own and what its
/// instance changes in the parts of its prefab, drawn or not: each by itself
/// ([`PropsComponent::problems`]), then against the project's schema
/// ([`check_entity`](crate::PropsSchema::check_entity)). The messages are the
/// ones [`crate::resolve`] has, `name` being `e`'s name path. Not of what is
/// below `e`, nor of where a reference goes.
pub fn entity_problems(e: &crate::Entity, name: &str, lib: &crate::Library, out: &mut Vec<String>) {
    each_given(e, name, &lib.prefabs, &mut |at, given| {
        let mut own = Vec::new();
        let fields = match given {
            Given::Block(p) => {
                own = p.problems();
                p.fields.iter().collect()
            }
            Given::Changes(_, fields) => {
                for f in &fields {
                    field_problems(std::slice::from_ref(f), "", 0, &mut own);
                }
                fields
            }
        };
        if lib.props_schema.is_none() {
            for f in fields {
                f.value.bake(&f.key, None, &mut |key, _, name| {
                    let needs = needs_schema(key);
                    if !matches!(name, Name::Entity(_)) && !own.contains(&needs) {
                        own.push(needs);
                    }
                    0
                });
            }
        }
        out.extend(own.into_iter().map(|p| format!("{at}: {p}")));
    });
    if let Some(s) = &lib.props_schema {
        s.check_entity(e, name, &lib.prefabs, out);
    }
}

/// The type each key of each kind has, over the scenes of a project: a kind's
/// key has one, or the reader's `get_f32` would see `None` in the other scene.
/// (One scene is held to it by [`crate::resolve`].)
#[derive(Clone, Debug, Default)]
pub struct KindTypes {
    /// (kind, key) -> (type, file, where in it).
    seen: BTreeMap<(String, String), (PropType, PathBuf, String)>,
}

impl KindTypes {
    /// What of `item`, of the scene `file`, another file has with another
    /// type, after that file. A key the project's schema has is held to the
    /// schema instead.
    pub fn check(
        &mut self,
        file: &Path,
        item: &crate::DrawItem,
        schema: Option<&crate::schema::PropsSchema>,
    ) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for (at, p) in item.blocks_at() {
            for f in &p.fields {
                if schema.is_some_and(|s| s.declares(&p.kind, &f.key)) {
                    continue;
                }
                for (key, ty) in f.types() {
                    let first = || (ty, file.to_path_buf(), at.clone());
                    let seen = self.seen.entry((p.kind.clone(), key.to_string()));
                    let (known, scene, entity) = seen.or_insert_with(first);
                    if *known != ty && scene != file {
                        let message = format!(
                            "{at}: props `{key}` is {}, but `{entity}` in {} has it as {} in \
                             kind `{}` (a kind's key has one type in the project)",
                            ty.label(),
                            scene.display(),
                            known.label(),
                            p.kind
                        );
                        out.push((scene.clone(), message));
                    }
                }
            }
        }
        out
    }
}

/// One block of a node after the bake resolved its references: the node's
/// index in the exported list and entity fields as node indices
/// ([`NO_NODE`] when unset).
#[derive(Clone, Debug, PartialEq)]
pub struct NodeProps {
    pub node: u32,
    pub kind: String,
    pub enabled: bool,
    pub fields: Vec<PropField<u32>>,
}

/// Does the props section of these need a TSCN v17: several blocks on a node,
/// or a disabled one ([`trino_core::scene::TSCN_BLOCKS_VERSION`])?
pub fn needs_blocks(nodes: &[NodeProps]) -> bool {
    nodes.iter().any(|n| !n.enabled) || nodes.windows(2).any(|w| w[0].node == w[1].node)
}

/// Why a section cannot be written.
fn too_big(what: &str) -> String {
    format!("the props section is too big: {what} does not fit the format's 32-bit counts")
}

/// Does the props section of these need a TSCN v18
/// ([`trino_core::scene::TSCN_TYPES_VERSION`])?
pub fn needs_types(nodes: &[NodeProps]) -> bool {
    let fields = nodes.iter().flat_map(|n| &n.fields);
    fields.into_iter().any(|f| f.value.is_new_type())
}

/// What the writer refuses in the fields of a block or of a structure.
fn unwritable(fields: &[PropField<u32>], depth: usize) -> Option<String> {
    if fields.len() > MAX_FIELDS {
        return Some(format!("{} fields, more than {MAX_FIELDS}", fields.len()));
    }
    if depth > MAX_STRUCT_DEPTH {
        return Some(format!(
            "over {MAX_STRUCT_DEPTH} structures one inside another"
        ));
    }
    for (i, f) in fields.iter().enumerate() {
        if f.key.is_empty() || f.key.len() > MAX_NAME_BYTES {
            return Some(format!("a key must be 1 to {MAX_NAME_BYTES} bytes"));
        }
        if fields[..i].iter().any(|g| g.key == f.key) {
            return Some(format!("the key `{}` twice", f.key));
        }
        if f.value.has_non_finite() {
            return Some(format!("`{}` is not a finite number", f.key));
        }
        match &f.value {
            PropValue::Flags(bits) if bits.iter().any(|b| *b as usize >= MAX_FLAGS) => {
                return Some(format!("`{}` has a flag past {MAX_FLAGS}", f.key));
            }
            PropValue::Curve(c) => {
                if let Err(e) = c.keys() {
                    return Some(format!("`{}`: {e}", f.key));
                }
            }
            v => {
                let mut inside = v.groups().iter();
                if let Some(e) = inside.find_map(|g| unwritable(g, depth + 1)) {
                    return Some(format!("`{}`: {e}", f.key));
                }
            }
        }
    }
    None
}

/// The props section's bytes ([`trino_core::props`]) for `nodes`, ascending
/// by node, a node's blocks in their order. Strings are written once. Deterministic.
///
/// It writes only what `PropsSection::parse` accepts, and that is what keeps
/// the validator linear (ADR 0053 §7): the pool is whole strings appended
/// one after another (valid UTF-8 as a whole), each list's words are
/// appended when its field is written (lists follow one another in field
/// order and never overlap), unused payload words are zero, and it refuses
/// an empty or too long kind or key, a key twice in one block, more than
/// [`MAX_FIELDS`] fields and a non-finite float (all of them `scene check`
/// errors first).
pub fn write_section(nodes: &[NodeProps]) -> Result<Vec<u8>, String> {
    let mut pool: Vec<u8> = Vec::new();
    let mut entries: Vec<[u32; 5]> = Vec::new();
    let mut fields: Vec<[u32; 5]> = Vec::new();
    let mut words: Vec<u32> = Vec::new();
    let mut strs: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let mut put = |s: &str, pool: &mut Vec<u8>| -> Result<(u32, u32), String> {
        if let Some(r) = strs.get(s) {
            return Ok(*r);
        }
        let at = u32::try_from(pool.len()).map_err(|_| too_big("the text"))?;
        let len = u32::try_from(s.len()).map_err(|_| too_big("a text"))?;
        pool.extend_from_slice(s.as_bytes());
        strs.insert(s.to_string(), (at, len));
        Ok((at, len))
    };
    let mut prev: Option<u32> = None;
    for n in nodes {
        if prev.is_some_and(|p| n.node < p) || n.node == NO_NODE {
            return Err("props entries must ascend by node".into());
        }
        prev = Some(n.node);
        if n.kind.is_empty() || n.kind.len() > MAX_NAME_BYTES {
            return Err(format!(
                "props of node {}: the kind must be 1 to {MAX_NAME_BYTES} bytes",
                n.node
            ));
        }
        if let Some(e) = unwritable(&n.fields, 0) {
            return Err(format!("props of node {}: {e}", n.node));
        }
        let (ko, kl) = put(&n.kind, &mut pool)?;
        entries.push([
            n.node,
            ko,
            if n.enabled { kl } else { kl | PROPS_DISABLED },
            u32::try_from(fields.len()).map_err(|_| too_big("the fields"))?,
            u32::try_from(n.fields.len()).map_err(|_| too_big("the fields"))?,
        ]);
        // The block's fields, then its structures', one after another in the
        // order they are met: `free` is where the next one goes.
        let mut free = fields.len() + n.fields.len();
        let mut groups = std::collections::VecDeque::from([&n.fields]);
        let mut top = true;
        while let Some(group) = groups.pop_front() {
            let inner = !std::mem::take(&mut top);
            for (k, f) in group.iter().enumerate() {
                let (o, l) = put(&f.key, &mut pool)?;
                let last = u32::from(inner && k + 1 == group.len());
                let kt = |tag: u8| l | (u32::from(tag) << 16) | (last << 24);
                let mut claim = |g: &'_ Vec<PropField<u32>>| -> Result<[u32; 2], String> {
                    let at = u32::try_from(free).map_err(|_| too_big("the fields"))?;
                    free += g.len();
                    Ok([at, g.len() as u32])
                };
                let ty = f.value.ty();
                let list_tag = if ty.list { PROP_LIST } else { 0 };
                let tag = list_tag | ty.kind as u8;
                use PropValue::*;
                let mut elems: Vec<[u32; 3]> = Vec::new();
                let rec = match &f.value {
                    I32(v) => [o, kt(tag), *v as u32, 0, 0],
                    F32(v) => [o, kt(tag), v.to_bits(), 0, 0],
                    Bool(v) => [o, kt(tag), u32::from(*v), 0, 0],
                    Text(s) => {
                        let (so, sl) = put(s, &mut pool)?;
                        [o, kt(tag), so, sl, 0]
                    }
                    Vec2(v) => [o, kt(tag), v[0].to_bits(), v[1].to_bits(), 0],
                    Vec3(v) => [o, kt(tag), v[0].to_bits(), v[1].to_bits(), v[2].to_bits()],
                    Color(c) => [o, kt(tag), u32::from_le_bytes(*c), 0, 0],
                    Asset(a) => [o, kt(tag), trino_core::asset_id(a), 0, 0],
                    Entity(e) | Enum(e) => [o, kt(tag), *e, 0, 0],
                    Block(b) => [o, kt(tag), b.entity, 0, 0],
                    Flags(on) => {
                        let bits = on.iter().fold(0u32, |bits, i| bits | (1 << i));
                        [o, kt(tag), bits, 0, 0]
                    }
                    Struct(g) => {
                        let [at, n] = claim(g)?;
                        groups.push_back(g);
                        [o, kt(tag), at, n, 0]
                    }
                    Curve(c) => {
                        let at = u32::try_from(words.len()).map_err(|_| too_big("the curves"))?;
                        let keys = c.keys()?;
                        for k in &keys {
                            let k = [k.time, k.value, k.in_tangent, k.out_tangent];
                            words.extend(k.map(f32::to_bits));
                        }
                        let wrap = |w: WrapDef| trino_core::curve::Wrap::from(w) as u32;
                        let n = u32::try_from(keys.len()).map_err(|_| too_big("a curve"))?;
                        [o, kt(tag), at, n, wrap(c.pre) | (wrap(c.post) << 8)]
                    }
                    I32s(v) => {
                        elems.extend(v.iter().map(|x| [*x as u32, 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    F32s(v) => {
                        elems.extend(v.iter().map(|x| [x.to_bits(), 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Bools(v) => {
                        elems.extend(v.iter().map(|x| [u32::from(*x), 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Texts(v) => {
                        for s in v {
                            let (so, sl) = put(s, &mut pool)?;
                            elems.push([so, sl, 0]);
                        }
                        [o, kt(tag), 0, 0, 0]
                    }
                    Vec2s(v) => {
                        elems.extend(v.iter().map(|x| [x[0].to_bits(), x[1].to_bits(), 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Vec3s(v) => {
                        elems.extend(
                            v.iter()
                                .map(|x| [x[0].to_bits(), x[1].to_bits(), x[2].to_bits()]),
                        );
                        [o, kt(tag), 0, 0, 0]
                    }
                    Colors(v) => {
                        elems.extend(v.iter().map(|x| [u32::from_le_bytes(*x), 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Assets(v) => {
                        elems.extend(v.iter().map(|x| [trino_core::asset_id(x), 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Blocks(v) => {
                        elems.extend(v.iter().map(|x| [x.entity, 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                    Structs(l) => {
                        for g in l {
                            let [at, n] = claim(g)?;
                            groups.push_back(g);
                            elems.push([at, n, 0]);
                        }
                        [o, kt(tag), 0, 0, 0]
                    }
                    Entities(v) | Enums(v) => {
                        elems.extend(v.iter().map(|x| [*x, 0, 0]));
                        [o, kt(tag), 0, 0, 0]
                    }
                };
                let mut rec = rec;
                if ty.list {
                    rec[2] = u32::try_from(words.len()).map_err(|_| too_big("the lists"))?;
                    rec[3] = u32::try_from(elems.len()).map_err(|_| too_big("a list"))?;
                    for e in &elems {
                        words.extend_from_slice(&e[..ty.kind.words()]);
                    }
                }
                fields.push(rec);
            }
        }
    }
    let count = |n: usize| u32::try_from(n).map_err(|_| too_big("the section"));
    let mut out = Vec::with_capacity(
        PROPS_HEADER
            + entries.len() * PROPS_ENTRY_BYTES
            + fields.len() * PROPS_FIELD_BYTES
            + words.len() * 4
            + pool.len(),
    );
    for v in [entries.len(), fields.len(), words.len(), pool.len()] {
        out.extend_from_slice(&count(v)?.to_le_bytes());
    }
    for rec in entries.iter().chain(fields.iter()) {
        for v in rec {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    for w in &words {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&pool);
    Ok(out)
}

/// A one-line summary of a field's value for tools and the generated code's
/// comments: `1.5`, `"gate"`, `-> 12`, `[3 x vec3]`.
pub fn describe(v: &PropValue<u32>) -> String {
    use PropValue::*;
    let list = |n: usize, what: &str| format!("[{n} x {what}]");
    match v {
        I32(x) => x.to_string(),
        F32(x) => format!("{x:?}"),
        Bool(x) => x.to_string(),
        Text(s) => format!("{s:?}"),
        Vec2(x) => format!("({:?}, {:?})", x[0], x[1]),
        Vec3(x) => format!("({:?}, {:?}, {:?})", x[0], x[1], x[2]),
        Color(c) => format!("rgba({}, {}, {}, {})", c[0], c[1], c[2], c[3]),
        Asset(a) => format!("{a:?}"),
        Entity(e) if *e == NO_NODE => "unset".to_string(),
        Entity(e) => format!("-> node {e}"),
        Enum(i) => format!("option {i}"),
        Flags(on) => format!("flags {on:?}"),
        Struct(f) => format!("{{{}}}", describe_fields(f)),
        Block(b) if b.entity == NO_NODE => "unset".to_string(),
        Block(b) => format!("-> block {}", b.entity),
        Curve(c) => format!("curve of {} keys", c.keys.len()),
        I32s(x) => list(x.len(), "i32"),
        F32s(x) => list(x.len(), "f32"),
        Bools(x) => list(x.len(), "bool"),
        Texts(x) => list(x.len(), "text"),
        Vec2s(x) => list(x.len(), "vec2"),
        Vec3s(x) => list(x.len(), "vec3"),
        Colors(x) => list(x.len(), "color"),
        Assets(x) => list(x.len(), "asset"),
        Entities(x) => list(x.len(), "entity"),
        Enums(x) => list(x.len(), "enum"),
        Structs(x) => {
            let each: Vec<String> = x.iter().map(|f| describe_fields(f)).collect();
            format!("[{{{}}}]", each.join("}, {"))
        }
        Blocks(x) => list(x.len(), "block"),
    }
}

/// `speed: 1.5, open: true`.
pub fn describe_fields(fields: &[PropField<u32>]) -> String {
    let one = |f: &PropField<u32>| format!("{}: {}", f.key, describe(&f.value));
    fields.iter().map(one).collect::<Vec<_>>().join(", ")
}
