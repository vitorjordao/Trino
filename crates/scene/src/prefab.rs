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

/// v10: an exact rotation beside the angles (`transform.quat`, issue #327,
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
pub const PREFAB_VERSION: u32 = 10;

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
            if let Some(p) = &e.props {
                fields.extend(p.fields.iter().map(|f| ("", f)));
            }
            if let Some(inst) = &e.prefab {
                for o in &inst.overrides {
                    fields.extend(o.props.iter().map(|f| (o.target.as_str(), f)));
                }
            }
            for (target, f) in fields {
                for r in f.value.refs() {
                    if relative(r) {
                        continue;
                    }
                    let what = if target.is_empty() {
                        format!("part `{path}`")
                    } else {
                        format!("part `{path}`'s override of `{target}`")
                    };
                    out.push(format!(
                        "{what}: props `{}` refers to `{r}`, a path from the scene root inside \
                         a prefab, which would point every instance at that one entity: write \
                         it relative to the prefab's root (`{}`)",
                        f.key,
                        suggest(r, root)
                    ));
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
        match crate::uses_quat(&self.root) {
            true => 10,
            false => PREFAB_BASE_VERSION,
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
        // A key the target has, with the same type: a different type or a
        // new key is left out here, and reported by `props_problems`.
        if let Some(props) = entity.props.as_mut() {
            for f in &self.props {
                if let Some(slot) = props
                    .fields
                    .iter_mut()
                    .find(|x| x.key == f.key && x.value.ty() == f.value.ty())
                {
                    slot.value = f.value.clone();
                }
            }
        }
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
        if self.props.is_empty() {
            return Vec::new();
        }
        let Some(target) = find_by_name_path_ref(prefab_root, &self.target) else {
            return Vec::new(); // a stale target: reported on its own
        };
        let Some(base) = target.props.as_ref() else {
            return vec![format!(
                "override of `{}` sets props, but it has none in the prefab",
                self.target
            )];
        };
        let mut out = Vec::new();
        for f in &self.props {
            match base.get(&f.key) {
                None => out.push(format!(
                    "override of `{}` sets the prop `{}`, which the prefab does not have",
                    self.target, f.key
                )),
                Some(v) if v.ty() != f.value.ty() => out.push(format!(
                    "override of `{}` sets the prop `{}` as {}, but it is {} in the prefab",
                    self.target,
                    f.key,
                    f.value.ty().label(),
                    v.ty().label()
                )),
                Some(_) => {}
            }
        }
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
