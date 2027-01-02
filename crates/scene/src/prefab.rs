//! Prefabs: `prefabs/<name>.prefab.ron`, referenced as `prefabs/<name>`.
//!
//! The model is Blender's *linked collection instance*: a prefab is an
//! entity tree saved on its own; a scene entity with a [`PrefabInstance`]
//! draws that tree under its transform. Editing the prefab file updates every
//! instance (live, in the editor). Instances stay linked while carrying small
//! per-instance [`Override`]s keyed by child path; `Library::unpack` copies
//! the tree into the scene for one-off edits ("make instances real").
//! A **variant** is a prefab that is another one plus overrides (issue #334,
//! ADR 0103): its file has a `base` where others have a `root`.
//! Prefabs may instance other prefabs; cycles are rejected at resolve time.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::anim::{bare, bare_ser};
use crate::changes::target_path;
use crate::{
    ColliderComponent, Entity, LightComponent, ModelComponent, ShadowComponent, Transform,
};

/// v14: variants (`base`), and what an instance changes grows: a part's model
/// and light, parts it removes and adds (issue #334, ADR 0103). v13: a particle effect and a camera on an entity (issue #339, ADR 0107).
/// v12: more types of field in the blocks (issue #326, ADR 0098).
/// v11: several blocks of props on an entity, and what an instance changes in
/// each (`blocks`, issue #325, ADR 0097). v10: an exact rotation beside the angles (`transform.quat`, issue #327,
/// ADR 0096). v9: what a nested instance can change in a part grows (issue #175, ADR
/// 0092). v8: a `light` on an entity (issue #176, ADR 0088). v7: an entity's `props` (issue #174, ADR 0053), and an instance's override
/// of a prop's value. v6: a model's semantic slot colors (`palette`) and an entity's
/// high-contrast `outline` (issue #96). v5: an entity's `shadow` (issue
/// #57, ADR 0025: what it casts, whether it receives). v4: the consoles'
/// hardware tiers' variants and LOD starts (`n64_expanded`, `n3ds_new`,
/// issue #54). v3: the Web's (`web`, issue #47). v2: entities may carry
/// per-platform variants (`platforms`, see [`crate::platform`]). Files of every
/// version load unchanged, and are written with the lowest one that holds
/// them, from [`PREFAB_BASE_VERSION`] up, as scenes are.
pub const PREFAB_VERSION: u32 = 15;

/// The version of a prefab that uses nothing a later one added.
pub const PREFAB_BASE_VERSION: u32 = 9;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(try_from = "PrefabFile", into = "PrefabFile")]
pub struct Prefab {
    pub version: u32,
    /// A variant: the prefab it is, and what it changes in it (issue #334).
    pub base: Option<PrefabInstance>,
    /// The prefab's root entity (its transform is the prefab's pivot
    /// offset; children are the parts). A variant's is worked out from its
    /// base ([`crate::Library::derive_variants`]) and is not in its file.
    pub root: Entity,
}

/// What a prefab's file has: a `root`, or a variant's `base`.
#[derive(Serialize, Deserialize)]
struct PrefabFile {
    version: u32,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    base: Option<PrefabInstance>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    root: Option<Entity>,
}

impl TryFrom<PrefabFile> for Prefab {
    type Error = &'static str;

    fn try_from(f: PrefabFile) -> Result<Prefab, Self::Error> {
        let root = match (&f.base, f.root) {
            (None, Some(root)) => root,
            (Some(_), None) => Entity::new(""),
            (None, None) => return Err("no `root`, and no `base` that would make it a variant"),
            (Some(_), Some(_)) => {
                return Err("a `root` and a `base`: a variant's root is its base's");
            }
        };
        Ok(Prefab {
            version: f.version,
            base: f.base,
            root,
        })
    }
}

impl From<Prefab> for PrefabFile {
    fn from(p: Prefab) -> PrefabFile {
        PrefabFile {
            version: p.version,
            root: p.base.is_none().then_some(p.root),
            base: p.base,
        }
    }
}

impl Prefab {
    pub fn new(mut root: Entity) -> Self {
        // (One taken from a level belongs to none of its files now.)
        crate::level::clear(&mut root);
        Prefab {
            version: PREFAB_VERSION,
            base: None,
            root,
        }
    }

    /// A variant of the prefab `base` names, with these overrides. Its tree is
    /// empty until it is in a library ([`crate::Library::insert_prefab`]).
    pub fn variant(base: PrefabInstance) -> Self {
        Prefab {
            base: Some(base),
            ..Prefab::new(Entity::new(""))
        }
    }

    /// What its file says, as an entity: its root, and for a variant an
    /// instance of its base called `name`. (A check of a variant's tree would
    /// say what is wrong with its base once more.)
    pub fn as_written(&self, name: &str) -> Cow<'_, Entity> {
        match &self.base {
            None => Cow::Borrowed(&self.root),
            Some(base) => Cow::Owned(Entity {
                prefab: Some(base.clone()),
                ..Entity::new(name)
            }),
        }
    }

    /// Entity references written in the prefab (its parts' `props` and its
    /// nested instances' overrides) that are a path from the scene root
    /// instead of relative to the prefab's root (`./x`, `.`) or unset
    /// (`""`): such a path names one entity of the scene, so every instance
    /// would point at the same one, usually the first instance's part
    /// (issue #174, ADR 0053 §3). Each message names the part and the key.
    pub fn absolute_refs(&self) -> Vec<String> {
        fn relative(r: &str) -> bool {
            r.is_empty() || r == "." || r.starts_with("./")
        }
        // `lamp-1/lamp/bulb` in a prefab whose root is `lamp`: `./bulb`.
        fn suggest(r: &str, root: &str) -> String {
            if let Some(i) = r.find(&format!("/{root}/")) {
                return format!("./{}", &r[i + root.len() + 2..]);
            }
            if r.ends_with(&format!("/{root}")) {
                return ".".to_string();
            }
            "./<path below the prefab's root>".to_string()
        }
        fn walk(e: &Entity, path: &str, root: &str, out: &mut Vec<String>) {
            let mut fields: Vec<(&str, &crate::PropField)> = Vec::new();
            for p in e.blocks() {
                fields.extend(p.fields.iter().map(|f| ("", f)));
            }
            if let Some(inst) = &e.prefab {
                for o in &inst.overrides {
                    let blocks = o.blocks.iter().flat_map(|b| &b.fields);
                    let all = o.props.iter().chain(blocks);
                    fields.extend(all.map(|f| (o.target.as_str(), f)));
                    let at = [path, &o.target].join("/");
                    let at = at.trim_end_matches('/');
                    for a in &o.added {
                        walk(a, &format!("{at}/{}", a.name), root, out);
                    }
                }
            }
            for (target, f) in fields {
                for (key, v) in f.leaves() {
                    for r in v.refs() {
                        if relative(r) {
                            continue;
                        }
                        let what = if target.is_empty() {
                            format!("part `{path}`")
                        } else {
                            format!("part `{path}`'s override of `{target}`")
                        };
                        out.push(format!(
                            "{what}: props `{key}` refers to `{r}`, a path from the scene root \
                             inside a prefab, which would point every instance at that one \
                             entity: write it relative to the prefab's root (`{}`)",
                            suggest(r, root)
                        ));
                    }
                }
            }
            for c in &e.children {
                walk(c, &format!("{path}/{}", c.name), root, out);
            }
        }
        let mut out = Vec::new();
        let root = &self.root.name;
        walk(&self.as_written(root), root, root, &mut out);
        out
    }

    pub fn from_ron(text: &str) -> Result<Prefab, String> {
        let mut p: Prefab = ron::from_str(text)
            .map_err(|e| format!("prefab parse error: {}", crate::art::at_the_lods_line(e)))?;
        if p.version > PREFAB_VERSION {
            return Err(format!(
                "prefab version {} is newer than this engine understands ({PREFAB_VERSION}) — \
                 update Trino",
                p.version
            ));
        }
        // v1 is v2 without variants, v2 is v3 without the Web, v3 is v4
        // without the tiers, v4 is v5 without shadows.
        p.version = PREFAB_VERSION;
        Ok(p)
    }

    /// The version its file is written with: the lowest that holds it.
    pub fn file_version(&self) -> u32 {
        // (Of a variant, what its own file writes: its tree is the base's.)
        let art = match &self.base {
            Some(base) => base.overrides.iter().any(crate::art::uses_override),
            None => crate::art::uses(&self.root),
        };
        if art {
            15
        } else if self.base.is_some() || crate::uses_parts(&self.root) {
            14
        } else if crate::carried::uses(&self.root) {
            13
        } else if crate::uses_types(&self.root) {
            12
        } else if crate::uses_blocks(&self.root) {
            11
        } else if crate::uses_quat(&self.root) {
            10
        } else {
            PREFAB_BASE_VERSION
        }
    }

    pub fn to_ron(&self) -> String {
        crate::with_version(crate::to_ron_pretty(self), self.file_version())
    }

    /// The prefab as text over its file's text (`Scene::to_ron_over`).
    pub fn to_ron_over(&self, disk: &str) -> String {
        let versions = 1..=PREFAB_VERSION;
        // (A variant's tree is not in the text: without it the two compare.)
        let variant = self.base.clone().map(Prefab::variant);
        let new = variant.as_ref().unwrap_or(self);
        crate::rewrite(disk, versions, new, Prefab::from_ron, Prefab::to_ron)
    }

    pub fn load(path: &std::path::Path) -> Result<Prefab, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        crate::write_text(path, &self.to_ron())
    }
}

/// A linked copy of a prefab.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PrefabInstance {
    /// Logical path, e.g. `"prefabs/tree"`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
}

impl PrefabInstance {
    pub fn new(path: impl Into<String>) -> Self {
        PrefabInstance {
            path: path.into(),
            overrides: Vec::new(),
        }
    }

    /// The entities it adds, each after the name path of the part it is under
    /// (`name` is the instance's name path, `root` its prefab's root).
    pub fn added_at<'a>(
        &'a self,
        name: &'a str,
        root: &'a str,
    ) -> impl Iterator<Item = (String, &'a Entity)> {
        let with = self.overrides.iter().filter(|o| !o.added.is_empty());
        with.flat_map(move |o| {
            let at = part_path(name, root, &o.target);
            o.added.iter().map(move |a| (at.clone(), a))
        })
    }
}

/// The name path `resolve` gives a part: of the instance at `name`, whose
/// prefab's root is `root`, the part `target`.
pub(crate) fn part_path(name: &str, root: &str, target: &str) -> String {
    let mut at = format!("{name}/{root}");
    for below in target.split('/').filter(|s| !s.is_empty()) {
        at = format!("{at}/{below}");
    }
    at
}

/// Per-instance tweak of one entity inside the prefab, addressed by the
/// `/`-joined names below the prefab root (`""` = the root itself,
/// `"trunk/leaves"` = child `leaves` of child `trunk`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Override {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[u8; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// New values for fields of the target's `props` (issue #174): each key
    /// must exist there with the same type, or `scene check` says so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<crate::PropField>,
    /// What the instance changes in a part with several blocks, block by
    /// block (issue #325, ADR 0097). (`props` is the part's first block,
    /// whichever it is: [`first_block_overrides`].)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<BlockOverride>,
    /// Where the part is in this instance; what is left out follows the
    /// prefab.
    #[serde(default, skip_serializing_if = "TransformOverride::is_empty")]
    pub transform: TransformOverride,
    /// The part's shadow in this instance, whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowComponent>,
    /// Another collider for the part, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collider: Option<ColliderOverride>,
    /// Another model for the part, whole (its material, LODs and clip go with
    /// it), or none. `material` and `tint` go over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Swap<ModelComponent>>,
    /// Another light for the part, whole, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<Swap<LightComponent>>,
    /// The part's `static` in this instance (issue #381).
    #[serde(
        rename = "static",
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub fixed: Option<bool>,
    /// The part's `merge` in this instance.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub merge: Option<crate::art::MergeDef>,
    /// Another decal for the part, whole, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decal: Option<Swap<crate::art::DecalDef>>,
    /// The part's paint in this instance.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::art::paint_path"
    )]
    pub paint: Option<String>,
    /// The model's `palette_tint` in this instance, the whole list in place of
    /// the prefab's (issue #367). `model` goes under it, as under `tint`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette_tint: Vec<crate::PaletteTintDef>,
    /// The part, with everything under it, is not in this instance. (Not the
    /// root: that is an instance to delete or hide.)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    /// Entities this instance has under the part, after the prefab's own.
    /// `./x` in their data is from the prefab's root, as in its parts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<Entity>,
}

/// What an instance changes in one block of a part, named by its kind and
/// which of that kind it is: `(kind: "trigger", nth: 1, enabled: false)` is
/// the second `trigger`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct BlockOverride {
    pub kind: String,
    /// From 0, among the part's blocks of this kind.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nth: usize,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub enabled: Option<bool>,
    /// Each key must be in the block, with the same type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<crate::PropField>,
}

pub(crate) fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl BlockOverride {
    /// Does it change nothing?
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none() && self.fields.is_empty()
    }
}

/// Take the values of `fields` for the keys `block` has with the same type
/// (another type or a new key is left out, and reported by
/// [`Override::props_problems`]).
fn set_fields(block: &mut crate::PropsComponent, fields: &[crate::PropField]) {
    for f in fields {
        let mut slots = block.fields.iter_mut();
        if let Some(slot) = slots.find(|x| x.key == f.key && x.value.ty() == f.value.ty()) {
            slot.value = f.value.clone();
        }
    }
}

/// The place of a prefab's part in one instance (`transform: (pos: (0.0,
/// 1.0, 0.0))`), each of the three on its own.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct TransformOverride {
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub pos: Option<[f32; 3]>,
    /// Degrees, as in [`Transform`].
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub rot: Option<[f32; 3]>,
    /// The exact rotation, as in [`Transform`]. The two are one override:
    /// `rot` without it turns the part to the angles, whatever the prefab
    /// has, and with only this the angles are worked out from it.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub quat: Option<[f32; 4]>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub scale: Option<[f32; 3]>,
}

impl TransformOverride {
    pub fn is_empty(&self) -> bool {
        *self == TransformOverride::default()
    }

    pub fn over(&self, t: Transform) -> Transform {
        let (rot, quat) = match (self.rot, self.quat) {
            (None, None) => (t.rot, t.quat),
            (Some(rot), quat) => (rot, quat),
            (None, quat) => {
                let q = Transform { quat, ..t }.rotation();
                let e = q.to_euler(trino_core::EulerOrder::Xyz);
                ([e.x, e.y, e.z].map(f32::to_degrees), quat)
            }
        };
        Transform {
            pos: self.pos.unwrap_or(t.pos),
            rot,
            quat,
            scale: self.scale.unwrap_or(t.scale),
        }
    }

    /// Take the rotation of `t`, both forms.
    pub fn set_rotation(&mut self, t: &Transform) {
        (self.rot, self.quat) = (Some(t.rot), t.quat);
    }
}

/// What an instance does with a component of a part.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Swap<T> {
    /// This one instead (or where the part has none).
    Replace(T),
    /// The part has none.
    Remove,
}

impl<T: Clone> Swap<T> {
    fn over(change: &Option<Self>, own: &mut Option<T>) {
        match change {
            Some(Swap::Replace(new)) => *own = Some(new.clone()),
            Some(Swap::Remove) => *own = None,
            None => {}
        }
    }
}

/// What an instance does with a part's collider.
pub type ColliderOverride = Swap<ColliderComponent>;

impl Override {
    /// Does it change nothing?
    pub fn is_empty(&self) -> bool {
        *self
            == Override {
                target: self.target.clone(),
                ..Override::default()
            }
    }

    /// Apply this override to `entity` (already located by `target`): all of it
    /// but `removed` and `added`, which are [`apply_overrides`]'s.
    pub fn apply(&self, entity: &mut Entity) {
        Swap::over(&self.model, &mut entity.model);
        if let Some(model) = entity.model.as_mut() {
            if let Some(m) = &self.material {
                model.material = Some(m.clone());
            }
            if let Some(t) = self.tint {
                model.tint = Some(t);
            }
            if !self.palette_tint.is_empty() {
                model.palette_tint.clone_from(&self.palette_tint);
            }
        }
        if let Some(v) = self.visible {
            entity.visible = v;
        }
        entity.transform = self.transform.over(entity.transform);
        if let Some(s) = &self.shadow {
            entity.shadow = Some(*s);
        }
        Swap::over(&self.collider, &mut entity.collider);
        Swap::over(&self.light, &mut entity.light);
        Swap::over(&self.decal, &mut entity.decal);
        entity.fixed = self.fixed.or(entity.fixed);
        entity.merge = self.merge.or(entity.merge);
        if let Some(paint) = &self.paint {
            entity.paint = Some(paint.clone());
        }
        if let Some(first) = entity.blocks_mut().next() {
            set_fields(first, &self.props);
        }
        for o in &self.blocks {
            let mut same = entity.blocks_mut().filter(|p| p.kind == o.kind);
            if let Some(block) = same.nth(o.nth) {
                set_fields(block, &o.fields);
                block.enabled = o.enabled.unwrap_or(block.enabled);
            }
        }
    }

    /// The fields it gives a block of its target: the `nth` of `kind`,
    /// `first` when that is the part's first block.
    pub fn fields_of<'a>(
        &'a self,
        first: bool,
        kind: &'a str,
        nth: usize,
    ) -> impl Iterator<Item = &'a crate::PropField> {
        let named = self
            .blocks
            .iter()
            .filter(move |b| b.kind == kind && b.nth == nth);
        let props = self.props.iter().filter(move |_| first);
        props.chain(named.flat_map(|b| &b.fields))
    }

    /// Everything wrong with it against the prefab, its target aside.
    pub fn problems(&self, prefab_root: &Entity) -> Vec<String> {
        let mut out = self.props_problems(prefab_root);
        out.extend(self.part_problems(prefab_root));
        out.extend(self.look_problems(prefab_root));
        out
    }

    /// A material, a tint or a palette tint, that it gives to a part without a model. Every
    /// version could write that, and bakes it as nothing: a check says it, and
    /// no bake stops for it (ADR 0103 §5).
    pub fn look_problems(&self, prefab_root: &Entity) -> Vec<String> {
        let Some(part) = find_by_name_path_ref(prefab_root, &self.target) else {
            return Vec::new(); // a stale target: reported on its own
        };
        let has_model = match &self.model {
            Some(Swap::Replace(_)) => true,
            Some(Swap::Remove) => false,
            None => part.model.is_some(),
        };
        let given = [
            ("a material", self.material.is_some()),
            ("a tint", self.tint.is_some()),
            ("a palette tint", !self.palette_tint.is_empty()),
        ];
        let given = given.into_iter().filter(|(_, is)| *is && !has_model);
        let say = |(what, _)| {
            format!(
                "override of `{}` gives {what} to a part without a model",
                self.target
            )
        };
        given.map(say).collect()
    }

    /// What of it removes nothing: a component the part does not have (any
    /// more), or the root.
    pub fn part_problems(&self, prefab_root: &Entity) -> Vec<String> {
        let Some(part) = find_by_name_path_ref(prefab_root, &self.target) else {
            return Vec::new(); // a stale target: reported on its own
        };
        let gone = [
            (
                "model",
                self.model == Some(Swap::Remove) && part.model.is_none(),
            ),
            (
                "collider",
                self.collider == Some(Swap::Remove) && part.collider.is_none(),
            ),
            (
                "light",
                self.light == Some(Swap::Remove) && part.light.is_none(),
            ),
            (
                "decal",
                self.decal == Some(Swap::Remove) && part.decal.is_none(),
            ),
        ];
        let gone = gone
            .into_iter()
            .filter(|(_, stale)| *stale)
            .map(|(what, _)| {
                format!(
                    "override of `{}` removes its {what}, but it has none in the prefab",
                    self.target
                )
            });
        let root = self.removed && std::ptr::eq(part, prefab_root);
        let root = root.then(|| {
            "an override removes the prefab's root, which does nothing: delete the instance, or \
             hide it"
                .to_string()
        });
        gone.chain(root).collect()
    }

    /// What is wrong with this override's props against the entity it
    /// targets in the prefab (`target` as in [`find_by_name_path_ref`]): no
    /// props there, a key the prefab does not have, a different type.
    pub fn props_problems(&self, prefab_root: &Entity) -> Vec<String> {
        if self.props.is_empty() && self.blocks.is_empty() {
            return Vec::new();
        }
        let Some(target) = find_by_name_path_ref(prefab_root, &self.target) else {
            return Vec::new(); // a stale target: reported on its own
        };
        let mut out = Vec::new();
        let mut check = |base: &crate::PropsComponent, fields: &[crate::PropField], of: &str| {
            for f in fields {
                match base.get(&f.key) {
                    None => out.push(format!(
                        "override of `{}` sets the prop `{}`{of}, which the prefab does not have",
                        self.target, f.key
                    )),
                    Some(v) if v.ty() != f.value.ty() => out.push(format!(
                        "override of `{}` sets the prop `{}`{of} as {}, but it is {} in the prefab",
                        self.target,
                        f.key,
                        f.value.ty().label(),
                        v.ty().label()
                    )),
                    Some(_) => {}
                }
            }
        };
        let mut missing = Vec::new();
        match target.blocks().next() {
            Some(first) => check(first, &self.props, ""),
            None if self.props.is_empty() => {}
            None => missing.push(format!(
                "override of `{}` sets props, but it has none in the prefab",
                self.target
            )),
        }
        for (i, o) in self.blocks.iter().enumerate() {
            let label = crate::props::block_label(&o.kind, o.nth);
            match target.block(&o.kind, o.nth) {
                Some(block) => check(block, &o.fields, &format!(" of its block `{label}`")),
                None => missing.push(format!(
                    "override of `{}` changes its block `{label}`, which the prefab does not have",
                    self.target
                )),
            }
            let twice = |p: &BlockOverride| (&p.kind, p.nth) == (&o.kind, o.nth);
            if self.blocks[..i].iter().any(twice) {
                missing.push(format!(
                    "override of `{}` changes its block `{label}` twice",
                    self.target
                ));
            }
        }
        out.extend(missing);
        out
    }
}

/// The overrides of the instances in `e` and below it whose target names more
/// than one part: they change the first, and the others can't be reached.
/// Each message has the entity's name path (`parent` is what comes before).
pub fn ambiguous_overrides(
    e: &Entity,
    parent: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let name = path_below(parent, e);
    own_ambiguous_overrides(e, &name, prefabs, out);
    for c in &e.children {
        ambiguous_overrides(c, &name, prefabs, out);
    }
}

fn path_below(parent: &str, e: &Entity) -> String {
    match parent {
        "" => e.name.clone(),
        _ => format!("{parent}/{}", e.name),
    }
}

/// [`ambiguous_overrides`] of `e`, whose name path is `name`, and of what its
/// instance adds; not of what is below it.
pub(crate) fn own_ambiguous_overrides(
    e: &Entity,
    name: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    if let Some(inst) = &e.prefab
        && let Some(prefab) = prefabs.get(&inst.path)
    {
        for (at, a) in inst.added_at(name, &prefab.root.name) {
            ambiguous_overrides(a, &at, prefabs, out);
        }
        for o in &inst.overrides {
            let mut at = &prefab.root;
            for part in o.target.split('/').filter(|s| !s.is_empty()) {
                let mut same = at.children.iter().filter(|c| c.name == part);
                let Some(first) = same.next() else { break };
                let others = same.count();
                if others > 0 {
                    out.push(format!(
                        "{name}: the override of `{}` changes the first of {} parts named \
                         `{part}` in `{}`: give each its own name",
                        o.target,
                        others + 1,
                        inst.path
                    ));
                    break;
                }
                at = first;
            }
        }
    }
}

/// The materials and the tints that the instances in `e` and below it give to
/// parts without a model ([`Override::look_problems`]). Messages as in
/// [`ambiguous_overrides`].
pub fn looks_of_nothing(
    e: &Entity,
    parent: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let name = path_below(parent, e);
    own_looks_of_nothing(e, &name, prefabs, out);
    for c in &e.children {
        looks_of_nothing(c, &name, prefabs, out);
    }
}

/// [`looks_of_nothing`] of `e`, whose name path is `name`, and of what its
/// instance adds; not of what is below it.
pub(crate) fn own_looks_of_nothing(
    e: &Entity,
    name: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    if let Some(inst) = &e.prefab
        && let Some(prefab) = prefabs.get(&inst.path)
    {
        for (at, a) in inst.added_at(name, &prefab.root.name) {
            looks_of_nothing(a, &at, prefabs, out);
        }
        for o in &inst.overrides {
            // (Two overrides of one part: the other may give it the model.)
            let gives = |other: &Override| {
                let model = matches!(other.model, Some(Swap::Replace(_)));
                model && target_path(&other.target) == target_path(&o.target)
            };
            let wrong = o.look_problems(&prefab.root);
            if !wrong.is_empty() && !inst.overrides.iter().any(gives) {
                out.extend(wrong.into_iter().map(|p| format!("{name}: {p}")));
            }
        }
    }
}

/// The overrides of the instances in `e` and below it that set `props` in a
/// part with several blocks: they change the first, which is another one once
/// somebody reorders the prefab's. Messages as in [`ambiguous_overrides`].
pub fn first_block_overrides(
    e: &Entity,
    parent: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    let name = path_below(parent, e);
    own_first_block_overrides(e, &name, prefabs, out);
    for c in &e.children {
        first_block_overrides(c, &name, prefabs, out);
    }
}

/// [`first_block_overrides`] of `e`, whose name path is `name`, and of what its
/// instance adds; not of what is below it.
pub(crate) fn own_first_block_overrides(
    e: &Entity,
    name: &str,
    prefabs: &BTreeMap<String, Prefab>,
    out: &mut Vec<String>,
) {
    if let Some(inst) = &e.prefab
        && let Some(prefab) = prefabs.get(&inst.path)
    {
        for (at, a) in inst.added_at(name, &prefab.root.name) {
            first_block_overrides(a, &at, prefabs, out);
        }
        for o in inst.overrides.iter().filter(|o| !o.props.is_empty()) {
            let Some(part) = find_by_name_path_ref(&prefab.root, &o.target) else {
                continue;
            };
            let mut blocks = part.blocks();
            if let (Some(first), true) = (blocks.next(), blocks.next().is_some()) {
                out.push(format!(
                    "{name}: the `props` of the override of `{}` change the first of its {} \
                     blocks, whichever that is: say `blocks: [(kind: \"{}\", fields: ..)]`",
                    o.target,
                    part.blocks().count(),
                    first.kind
                ));
            }
        }
    }
}

/// [`find_by_name_path`] without changing the tree.
pub fn find_by_name_path_ref<'a>(root: &'a Entity, target: &str) -> Option<&'a Entity> {
    let mut e = root;
    for name in target.split('/').filter(|s| !s.is_empty()) {
        e = e.children.iter().find(|c| c.name == name)?;
    }
    Some(e)
}

/// Find the entity addressed by a `/`-joined name path below `root`.
pub fn find_by_name_path<'a>(root: &'a mut Entity, target: &str) -> Option<&'a mut Entity> {
    let mut e = root;
    for name in target.split('/').filter(|s| !s.is_empty()) {
        e = e.children.iter_mut().find(|c| c.name == name)?;
    }
    Some(e)
}

/// Finds the parts a list of names addresses, as [`find_by_name_path_ref`]
/// does: with many of them the names of each part's children are read once.
struct Names<'a> {
    root: &'a Entity,
    many: bool,
    /// By the index path of their parent.
    children: HashMap<Vec<usize>, HashMap<&'a str, usize>>,
}

impl<'a> Names<'a> {
    fn new(root: &'a Entity, lookups: usize) -> Names<'a> {
        Names {
            root,
            many: lookups > 8,
            children: HashMap::new(),
        }
    }

    /// The index path (as [`crate::Scene::get`] takes, below the root) of the
    /// part `target`.
    fn find(&mut self, target: &str) -> Option<Vec<usize>> {
        let (mut e, mut at) = (self.root, Vec::new());
        for name in target.split('/').filter(|s| !s.is_empty()) {
            let i = if self.many {
                let names = self.children.entry(at.clone()).or_insert_with(|| {
                    // (The first of a name: from the last to the first.)
                    let all = e.children.iter().enumerate().rev();
                    all.map(|(i, c)| (c.name.as_str(), i)).collect()
                });
                *names.get(name)?
            } else {
                e.children.iter().position(|c| c.name == name)?
            };
            at.push(i);
            e = &e.children[i];
        }
        Some(at)
    }
}

/// Where the target of each of `overrides` is in the prefab with the tree
/// `root`: its index path, `None` for a stale one.
pub(crate) fn places(root: &Entity, overrides: &[Override]) -> Vec<Option<Vec<usize>>> {
    let mut names = Names::new(root, overrides.len());
    overrides.iter().map(|o| names.find(&o.target)).collect()
}

fn below<'a>(root: &'a mut Entity, at: &[usize]) -> &'a mut Entity {
    at.iter().fold(root, |e, i| &mut e.children[*i])
}

/// Apply all overrides of an instance to a copy of the prefab tree.
/// Returns the targets that matched nothing (stale overrides after a
/// rename in the prefab) so tools can warn.
///
/// Every target is a part of the prefab as it is: the order of the overrides
/// does not matter, and what one adds is not another's target.
pub fn apply_overrides(root: &mut Entity, overrides: &[Override]) -> Vec<String> {
    let mut stale = Vec::new();
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for (o, at) in overrides.iter().zip(places(root, overrides)) {
        let Some(at) = at else {
            stale.push(o.target.clone());
            continue;
        };
        o.apply(below(root, &at));
        if !o.added.is_empty() {
            added.push((at.clone(), &o.added));
        }
        if o.removed {
            removed.push(at);
        }
    }
    // New parts go after the others, which keep their places; the ones to
    // remove go from the last to the first, a part before what it is under.
    for (at, new) in added {
        below(root, &at).children.extend(new.iter().cloned());
    }
    removed.sort();
    removed.dedup();
    for at in removed.iter().rev() {
        if let Some((last, up)) = at.split_last() {
            below(root, up).children.remove(*last);
        }
    }
    stale
}

/// The prefabs around what is being opened, the outermost first. The one rule
/// of what is a prefab inside itself, for all that opens instances: the
/// resolver, [`crate::authored`], copies and the search.
///
/// An instance is of the file it is written in, so what an instance adds to its
/// prefab is not inside that prefab: with [`Around::go`] only the prefabs
/// around that file are around it.
#[derive(Default)]
pub(crate) struct Around {
    prefabs: Vec<String>,
    /// What the instances being opened add, with how many of those prefabs
    /// are around the file it is written in. (By address, see [`added_in`].)
    added: HashMap<*const Entity, usize>,
}

impl Around {
    /// Would an instance of `prefab` here be inside itself, or deeper than
    /// prefabs are opened? A scene draws nothing there.
    pub fn is_circle(&self, prefab: &str) -> bool {
        self.prefabs.len() >= crate::resolve::MAX_PREFAB_DEPTH
            || self.prefabs.iter().any(|p| p == prefab)
    }

    /// The prefabs, for a message.
    pub fn trail(&self) -> String {
        self.prefabs.join(" → ")
    }

    /// Go into `inst`, `root` being what it expands to and `prefab` the tree of
    /// its prefab. `root` keeps its place until [`Around::leave`], which gets
    /// what this returns; or each entity of it does until it is asked about
    /// with [`Around::file_of_last`].
    pub fn enter(
        &mut self,
        inst: &PrefabInstance,
        prefab: &Entity,
        root: &Entity,
    ) -> HashSet<*const Entity> {
        let added = added_in(prefab, &inst.overrides, root);
        let file = self.prefabs.len();
        self.added.extend(added.iter().map(|e| (*e, file)));
        self.prefabs.push(inst.path.clone());
        added
    }

    pub fn leave(&mut self, added: HashSet<*const Entity>) {
        self.prefabs.pop();
        for e in added {
            self.added.remove(&e);
        }
    }

    /// For `e`, one that an instance adds: how many of the prefabs are around
    /// the file it is written in.
    pub fn file_of(&self, e: &Entity) -> Option<usize> {
        self.added.get(&std::ptr::from_ref(e)).copied()
    }

    /// The same for one that moves now, asked once: another entity may come to
    /// where it was.
    pub fn file_of_last(&mut self, e: &Entity) -> Option<usize> {
        self.added.remove(&std::ptr::from_ref(e))
    }

    /// Go to an entity of that file, from the one that holds it. The prefabs
    /// that are not around it are returned, for [`Around::back`].
    pub fn go(&mut self, file: Option<usize>) -> Vec<String> {
        file.map_or_else(Vec::new, |at| self.prefabs.split_off(at))
    }

    pub fn back(&mut self, out: Vec<String>) {
        self.prefabs.extend(out);
    }
}

/// The entities of `tree` that an instance with `overrides` added to its
/// prefab, `prefab` being the prefab's own tree and `tree` that with the
/// overrides over it ([`apply_overrides`]).
///
/// They are of the file that has the instance, not of the prefab's: an
/// instance of the same prefab among them is no circle. By address: good
/// while the children of `tree` stay where they are.
fn added_in(prefab: &Entity, overrides: &[Override], tree: &Entity) -> HashSet<*const Entity> {
    fn instances(e: &Entity) -> bool {
        e.prefab.is_some() || e.children.iter().any(instances)
    }
    let mut out = HashSet::new();
    // (Only an instance asks whose file it is in.)
    if !overrides.iter().flat_map(|o| &o.added).any(instances) {
        return out;
    }
    let places = places(prefab, overrides);
    let of = overrides.iter().zip(&places);
    let of = of.filter_map(|(o, at)| Some((o, at.as_ref()?)));
    let gone: BTreeSet<&Vec<usize>> = of.clone().filter(|(o, _)| o.removed).map(|x| x.1).collect();
    let mut new: BTreeMap<&Vec<usize>, usize> = BTreeMap::new();
    for (o, at) in of {
        *new.entry(at).or_default() += o.added.len();
    }
    'part: for (at, n) in new {
        // Down to the part, past the siblings that are gone.
        let mut e = tree;
        for depth in 0..at.len() {
            let here = at[..=depth].to_vec();
            if gone.contains(&here) {
                continue 'part;
            }
            let first = [&at[..depth], &[0]].concat();
            let before = gone
                .range::<Vec<usize>, _>(&first..&here)
                .filter(|g| g.len() == depth + 1);
            e = &e.children[at[depth] - before.count()];
        }
        let own = e.children.len() - n;
        out.extend(e.children[own..].iter().map(std::ptr::from_ref));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is known of an entity goes by its address, where another may come
    /// to be: nothing is kept of one that is gone.
    #[test]
    fn nothing_is_known_of_an_instance_that_was_left() {
        let mut inst = PrefabInstance::new("a");
        let mut more = Entity::new("more");
        more.prefab = Some(PrefabInstance::new("b"));
        inst.overrides.push(Override {
            added: vec![more; 2],
            ..Default::default()
        });
        let prefab = Entity::new("a");
        let mut tree = prefab.clone();
        apply_overrides(&mut tree, &inst.overrides);

        let mut around = Around::default();
        let added = around.enter(&inst, &prefab, &tree);
        let [one, other] = &tree.children[..] else {
            panic!("two were added");
        };
        assert_eq!(around.file_of(one), Some(0));
        assert_eq!(around.file_of_last(one), Some(0));
        assert_eq!(
            (around.file_of(one), around.file_of(other)),
            (None, Some(0))
        );
        around.leave(added);
        assert_eq!(around.file_of(other), None);
        assert!(around.added.is_empty() && around.prefabs.is_empty());
    }
}
