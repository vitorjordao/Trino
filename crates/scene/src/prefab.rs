//! Prefabs: `prefabs/<name>.prefab.ron`, referenced as `prefabs/<name>`.
//!
//! The model is Blender's *linked collection instance*: a prefab is an
//! entity tree saved on its own; a scene entity with a [`PrefabInstance`]
//! draws that tree under its transform. Editing the prefab file updates every
//! instance (live, in the editor). Instances stay linked while carrying small
//! per-instance [`Override`]s keyed by child path; `Library::unpack` copies
//! the tree into the scene for one-off edits ("make instances real").
//! Prefabs may instance other prefabs; cycles are rejected at resolve time.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::anim::{bare, bare_ser};
use crate::{ColliderComponent, Entity, ShadowComponent, Transform};

/// v13: a particle effect and a camera on an entity (issue #339, ADR 0107).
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
pub const PREFAB_VERSION: u32 = 13;

/// The version of a prefab that uses nothing a later one added.
pub const PREFAB_BASE_VERSION: u32 = 9;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Prefab {
    pub version: u32,
    /// The prefab's root entity (its transform is the prefab's pivot
    /// offset; children are the parts).
    pub root: Entity,
}

impl Prefab {
    pub fn new(root: Entity) -> Self {
        Prefab {
            version: PREFAB_VERSION,
            root,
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
        walk(&self.root, &self.root.name, &self.root.name, &mut out);
        out
    }

    pub fn from_ron(text: &str) -> Result<Prefab, String> {
        let mut p: Prefab = ron::from_str(text).map_err(|e| format!("prefab parse error: {e}"))?;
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
        if crate::carried::uses(&self.root) {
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
        crate::rewrite(disk, versions, self, Prefab::from_ron, Prefab::to_ron)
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

/// What an instance does with a part's collider.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ColliderOverride {
    /// This one instead (or where the part has none).
    Replace(ColliderComponent),
    /// The part collides with nothing.
    Remove,
}

impl Override {
    /// Does it change nothing?
    pub fn is_empty(&self) -> bool {
        *self
            == Override {
                target: self.target.clone(),
                ..Override::default()
            }
    }

    /// Apply this override to `entity` (already located by `target`).
    pub fn apply(&self, entity: &mut Entity) {
        if let Some(model) = entity.model.as_mut() {
            if let Some(m) = &self.material {
                model.material = Some(m.clone());
            }
            if let Some(t) = self.tint {
                model.tint = Some(t);
            }
        }
        if let Some(v) = self.visible {
            entity.visible = v;
        }
        entity.transform = self.transform.over(entity.transform);
        if let Some(s) = &self.shadow {
            entity.shadow = Some(*s);
        }
        match &self.collider {
            Some(ColliderOverride::Replace(c)) => entity.collider = Some(c.clone()),
            Some(ColliderOverride::Remove) => entity.collider = None,
            None => {}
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

    /// The blocks of its target that it names and the prefab does not have
    /// (`bell [trigger #3]`; `bell [props]` when the part has none at all):
    /// [`apply`](Self::apply) leaves them out.
    pub fn stale_blocks(&self, prefab_root: &Entity) -> Vec<String> {
        let Some(target) = find_by_name_path_ref(prefab_root, &self.target) else {
            return Vec::new();
        };
        let at = match self.target.as_str() {
            "" => &prefab_root.name,
            path => path,
        };
        let named = self.blocks.iter().map(|b| (b.kind.as_str(), b.nth));
        let mut gone: Vec<_> = named
            .filter(|(k, n)| target.block(k, *n).is_none())
            .collect();
        if !self.props.is_empty() && target.blocks().next().is_none() {
            gone.push(("props", 0));
        }
        let say = |(kind, nth)| crate::props::at_block(at, true, kind, nth);
        gone.into_iter().map(say).collect()
    }

    /// Everything wrong with it against the prefab, its target aside.
    pub fn problems(&self, prefab_root: &Entity) -> Vec<String> {
        let mut out = self.props_problems(prefab_root);
        out.extend(self.collider_problem(prefab_root));
        out
    }

    /// It removes a collider the part does not have (any more).
    pub fn collider_problem(&self, prefab_root: &Entity) -> Option<String> {
        let target = find_by_name_path_ref(prefab_root, &self.target)?;
        let stale = self.collider == Some(ColliderOverride::Remove) && target.collider.is_none();
        stale.then(|| {
            format!(
                "override of `{}` removes its collider, but it has none in the prefab",
                self.target
            )
        })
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
    let name = if parent.is_empty() {
        e.name.clone()
    } else {
        format!("{parent}/{}", e.name)
    };
    if let Some(inst) = &e.prefab
        && let Some(prefab) = prefabs.get(&inst.path)
    {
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
    for c in &e.children {
        ambiguous_overrides(c, &name, prefabs, out);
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
    let name = if parent.is_empty() {
        e.name.clone()
    } else {
        format!("{parent}/{}", e.name)
    };
    if let Some(inst) = &e.prefab
        && let Some(prefab) = prefabs.get(&inst.path)
    {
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
    for c in &e.children {
        first_block_overrides(c, &name, prefabs, out);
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

/// Apply all overrides of an instance to a copy of the prefab tree.
/// Returns the targets that matched nothing (stale overrides after a
/// rename in the prefab) so tools can warn.
pub fn apply_overrides(root: &mut Entity, overrides: &[Override]) -> Vec<String> {
    let mut stale = Vec::new();
    for o in overrides {
        match find_by_name_path(root, &o.target) {
            Some(e) => o.apply(e),
            None => stale.push(o.target.clone()),
        }
    }
    stale
}
